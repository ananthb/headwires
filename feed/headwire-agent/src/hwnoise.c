/* See hwnoise.h. Every construction here is from the Noise spec (revision
 * 34) or RFC 8439, and the gateway's flynn/noise is the reference it must
 * match — when in doubt, the interop test is the authority. */

#include <string.h>

#include <monocypher.h>

#include "blake2s.h"
#include "hwnoise.h"

static const char protocol_name[] = "Noise_XX_25519_ChaChaPoly_BLAKE2s";

/* HMAC-BLAKE2s, block size 64 (RFC 7693 §3.1 / Noise spec §4.3). */
static void hmac(uint8_t out[32], const uint8_t key[32],
		 const uint8_t *m1, size_t l1, const uint8_t *m2, size_t l2)
{
	uint8_t pad[64], inner[32];
	blake2s_ctx ctx;
	int i;

	memset(pad, 0x36, sizeof(pad));
	for (i = 0; i < 32; i++)
		pad[i] ^= key[i];
	blake2s_init(&ctx);
	blake2s_update(&ctx, pad, sizeof(pad));
	if (l1)
		blake2s_update(&ctx, m1, l1);
	if (l2)
		blake2s_update(&ctx, m2, l2);
	blake2s_final(&ctx, inner);

	memset(pad, 0x5c, sizeof(pad));
	for (i = 0; i < 32; i++)
		pad[i] ^= key[i];
	blake2s_init(&ctx);
	blake2s_update(&ctx, pad, sizeof(pad));
	blake2s_update(&ctx, inner, sizeof(inner));
	blake2s_final(&ctx, out);

	crypto_wipe(pad, sizeof(pad));
	crypto_wipe(inner, sizeof(inner));
}

/* HKDF with two outputs (Noise spec §4.3). */
static void hkdf2(uint8_t out1[32], uint8_t out2[32],
		  const uint8_t ck[32], const uint8_t *ikm, size_t ikm_len)
{
	uint8_t temp[32];
	uint8_t one = 0x01, two = 0x02;

	hmac(temp, ck, ikm, ikm_len, NULL, 0);
	hmac(out1, temp, &one, 1, NULL, 0);
	hmac(out2, temp, out1, 32, &two, 1);
	crypto_wipe(temp, sizeof(temp));
}

/*
 * RFC 8439 ChaCha20-Poly1305, built from Monocypher's chacha20_ietf and
 * poly1305 because Monocypher's own AEAD is the XChaCha variant. Nonce is
 * the Noise form: four zero bytes then the counter, little-endian.
 */
static void aead_nonce(uint8_t nonce[12], uint64_t n)
{
	int i;

	memset(nonce, 0, 4);
	for (i = 0; i < 8; i++)
		nonce[4 + i] = (uint8_t)(n >> (8 * i));
}

static void poly_pad(crypto_poly1305_ctx *ctx, size_t len)
{
	static const uint8_t zero[15];

	if (len % 16)
		crypto_poly1305_update(ctx, zero, 16 - (len % 16));
}

static void poly_len(crypto_poly1305_ctx *ctx, uint64_t len)
{
	uint8_t le[8];
	int i;

	for (i = 0; i < 8; i++)
		le[i] = (uint8_t)(len >> (8 * i));
	crypto_poly1305_update(ctx, le, 8);
}

static void aead_mac(uint8_t mac[16], const uint8_t otk[32],
		     const uint8_t *ad, size_t ad_len,
		     const uint8_t *ct, size_t ct_len)
{
	crypto_poly1305_ctx ctx;

	crypto_poly1305_init(&ctx, otk);
	if (ad_len)
		crypto_poly1305_update(&ctx, ad, ad_len);
	poly_pad(&ctx, ad_len);
	if (ct_len)
		crypto_poly1305_update(&ctx, ct, ct_len);
	poly_pad(&ctx, ct_len);
	poly_len(&ctx, ad_len);
	poly_len(&ctx, ct_len);
	crypto_poly1305_final(&ctx, mac);
}

static void aead_encrypt(uint8_t *ct, uint8_t mac[16],
			 const uint8_t key[32], uint64_t n,
			 const uint8_t *ad, size_t ad_len,
			 const uint8_t *pt, size_t pt_len)
{
	uint8_t nonce[12], otk[32];

	aead_nonce(nonce, n);
	crypto_chacha20_ietf(otk, NULL, 32, key, nonce, 0);
	crypto_chacha20_ietf(ct, pt, pt_len, key, nonce, 1);
	aead_mac(mac, otk, ad, ad_len, ct, pt_len);
	crypto_wipe(otk, sizeof(otk));
}

static int aead_decrypt(uint8_t *pt,
			const uint8_t key[32], uint64_t n,
			const uint8_t *ad, size_t ad_len,
			const uint8_t *ct, size_t ct_len,
			const uint8_t mac[16])
{
	uint8_t nonce[12], otk[32], want[16];
	int ok;

	aead_nonce(nonce, n);
	crypto_chacha20_ietf(otk, NULL, 32, key, nonce, 0);
	aead_mac(want, otk, ad, ad_len, ct, ct_len);
	crypto_wipe(otk, sizeof(otk));

	ok = crypto_verify16(want, mac);
	if (ok != 0)
		return -1;

	crypto_chacha20_ietf(pt, ct, ct_len, key, nonce, 1);
	return 0;
}

/* SymmetricState (Noise spec §5.2). */

static void mix_hash(hwn_handshake *hs, const uint8_t *data, size_t len)
{
	blake2s_ctx ctx;

	blake2s_init(&ctx);
	blake2s_update(&ctx, hs->h, 32);
	blake2s_update(&ctx, data, len);
	blake2s_final(&ctx, hs->h);
}

static void mix_key(hwn_handshake *hs, const uint8_t *ikm, size_t len)
{
	hkdf2(hs->ck, hs->k, hs->ck, ikm, len);
	hs->n = 0;
	hs->has_key = 1;
}

static void mix_key_dh(hwn_handshake *hs, const uint8_t priv[32], const uint8_t pub[32])
{
	uint8_t dh[32];

	crypto_x25519(dh, priv, pub);
	mix_key(hs, dh, sizeof(dh));
	crypto_wipe(dh, sizeof(dh));
}

/* EncryptAndHash / DecryptAndHash for the fixed 32-byte static payloads and
 * the empty handshake payloads — the only two shapes XX needs here. */

static void enc_and_hash(hwn_handshake *hs, uint8_t *out,
			 const uint8_t *pt, size_t pt_len)
{
	if (!hs->has_key) {
		memcpy(out, pt, pt_len);
		mix_hash(hs, out, pt_len);
		return;
	}
	aead_encrypt(out, out + pt_len, hs->k, hs->n++, hs->h, 32, pt, pt_len);
	mix_hash(hs, out, pt_len + HWN_TAG_LEN);
}

static int dec_and_hash(hwn_handshake *hs, uint8_t *out,
			const uint8_t *ct, size_t ct_len)
{
	if (!hs->has_key) {
		memcpy(out, ct, ct_len);
		mix_hash(hs, ct, ct_len);
		return 0;
	}
	if (ct_len < HWN_TAG_LEN)
		return -1;
	if (aead_decrypt(out, hs->k, hs->n, hs->h, 32,
			 ct, ct_len - HWN_TAG_LEN, ct + ct_len - HWN_TAG_LEN) != 0)
		return -1;
	hs->n++;
	mix_hash(hs, ct, ct_len);
	return 0;
}

static void split(hwn_handshake *hs, hwn_cipher *send, hwn_cipher *recv)
{
	uint8_t k1[32], k2[32];

	hkdf2(k1, k2, hs->ck, NULL, 0);
	/* Initiator sends with the first key; responder mirrors. */
	memcpy(hs->initiator ? send->k : recv->k, k1, 32);
	memcpy(hs->initiator ? recv->k : send->k, k2, 32);
	send->n = 0;
	recv->n = 0;
	crypto_wipe(k1, sizeof(k1));
	crypto_wipe(k2, sizeof(k2));
	crypto_wipe(hs->e_priv, sizeof(hs->e_priv));
	crypto_wipe(hs->k, sizeof(hs->k));
	crypto_wipe(hs->ck, sizeof(hs->ck));
}

void hwn_xx_init(hwn_handshake *hs, int initiator,
		 const uint8_t s_priv[32],
		 const uint8_t ephemeral_priv[32],
		 const uint8_t *prologue, size_t prologue_len)
{
	memset(hs, 0, sizeof(*hs));
	hs->initiator = initiator;

	/* Name is longer than 32 bytes, so h = HASH(name) (spec §5.2). */
	blake2s(hs->h, protocol_name, sizeof(protocol_name) - 1);
	memcpy(hs->ck, hs->h, 32);
	mix_hash(hs, prologue, prologue_len);

	memcpy(hs->s_priv, s_priv, 32);
	crypto_x25519_public_key(hs->s_pub, hs->s_priv);
	memcpy(hs->e_priv, ephemeral_priv, 32);
	crypto_x25519_public_key(hs->e_pub, hs->e_priv);
}

/* -> e */
void hwn_xx_msg1_write(hwn_handshake *hs, uint8_t out[HWN_MSG1_LEN])
{
	memcpy(out, hs->e_pub, 32);
	mix_hash(hs, hs->e_pub, 32);
	/* Empty payload, no key yet: EncryptAndHash of nothing still mixes. */
	mix_hash(hs, NULL, 0);
}

void hwn_xx_msg1_read(hwn_handshake *hs, const uint8_t in[HWN_MSG1_LEN])
{
	memcpy(hs->re, in, 32);
	mix_hash(hs, hs->re, 32);
	mix_hash(hs, NULL, 0);
}

/* <- e, ee, s, es */
void hwn_xx_msg2_write(hwn_handshake *hs, uint8_t out[HWN_MSG2_LEN])
{
	memcpy(out, hs->e_pub, 32);
	mix_hash(hs, hs->e_pub, 32);
	mix_key_dh(hs, hs->e_priv, hs->re);           /* ee */
	enc_and_hash(hs, out + 32, hs->s_pub, 32);    /* s  */
	mix_key_dh(hs, hs->s_priv, hs->re);           /* es */
	enc_and_hash(hs, out + 80, NULL, 0);          /* payload */
}

int hwn_xx_msg2_read(hwn_handshake *hs, const uint8_t in[HWN_MSG2_LEN])
{
	memcpy(hs->re, in, 32);
	mix_hash(hs, hs->re, 32);
	mix_key_dh(hs, hs->e_priv, hs->re);           /* ee */
	if (dec_and_hash(hs, hs->rs, in + 32, 48) != 0) /* s */
		return -1;
	mix_key_dh(hs, hs->e_priv, hs->rs);           /* es */
	if (dec_and_hash(hs, NULL, in + 80, 16) != 0) /* payload */
		return -1;
	return 0;
}

/* -> s, se */
void hwn_xx_msg3_write(hwn_handshake *hs, uint8_t out[HWN_MSG3_LEN],
		       hwn_cipher *send, hwn_cipher *recv)
{
	enc_and_hash(hs, out, hs->s_pub, 32);         /* s  */
	mix_key_dh(hs, hs->s_priv, hs->re);           /* se */
	enc_and_hash(hs, out + 48, NULL, 0);          /* payload */
	split(hs, send, recv);
}

int hwn_xx_msg3_read(hwn_handshake *hs, const uint8_t in[HWN_MSG3_LEN],
		     hwn_cipher *send, hwn_cipher *recv)
{
	if (dec_and_hash(hs, hs->rs, in, 48) != 0)    /* s */
		return -1;
	mix_key_dh(hs, hs->e_priv, hs->rs);           /* se */
	if (dec_and_hash(hs, NULL, in + 48, 16) != 0) /* payload */
		return -1;
	split(hs, send, recv);
	return 0;
}

int hwn_encrypt(hwn_cipher *c, uint8_t *out, const uint8_t *pt, size_t pt_len)
{
	aead_encrypt(out, out + pt_len, c->k, c->n++, NULL, 0, pt, pt_len);
	return (int)(pt_len + HWN_TAG_LEN);
}

int hwn_decrypt(hwn_cipher *c, uint8_t *out, const uint8_t *ct, size_t ct_len)
{
	if (ct_len < HWN_TAG_LEN)
		return -1;
	if (aead_decrypt(out, c->k, c->n, NULL, 0,
			 ct, ct_len - HWN_TAG_LEN, ct + ct_len - HWN_TAG_LEN) != 0)
		return -1;
	c->n++;
	return (int)(ct_len - HWN_TAG_LEN);
}

void hwn_rekey(hwn_cipher *c)
{
	/* Noise spec §4.2: k = first 32 bytes of ENCRYPT(k, 2^64-1, "", zeros[32]). */
	uint8_t zeros[32] = { 0 };
	uint8_t out[48];

	aead_encrypt(out, out + 32, c->k, ~(uint64_t)0, NULL, 0, zeros, 32);
	memcpy(c->k, out, 32);
	crypto_wipe(out, sizeof(out));
}

void hw_wire_id(uint8_t out[6], const uint8_t pub[32])
{
	uint8_t sum[32];

	blake2s(sum, pub, 32);
	memcpy(out, sum, 6);
}

void hw_site_id8(uint8_t out[8], const char *site_id)
{
	blake2s_ctx ctx;
	uint8_t sum[32];

	blake2s_init(&ctx);
	blake2s_update(&ctx, "hw-site:", 8);
	blake2s_update(&ctx, site_id, strlen(site_id));
	blake2s_final(&ctx, sum);
	memcpy(out, sum, 8);
}
