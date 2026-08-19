/*
 * Noise_XX_25519_ChaChaPoly_BLAKE2s for headwires (design §5.10, §6.1).
 *
 * A hand-written state machine over Monocypher primitives plus the vendored
 * BLAKE2s. One pattern, one suite, no negotiation and no allocation — the
 * fabric handshake and the management transport are this and nothing else.
 * noise-c was rejected on maintenance and footprint; the counterparty
 * reference is head/internal/gateway (flynn/noise), and test_dial.c proves
 * the two agree byte for byte.
 *
 * Both roles are here: the agent initiates toward the HEAD (§6.1), the
 * fabric daemon responds on quarantined ports (§5.10).
 */

#ifndef HW_NOISE_H
#define HW_NOISE_H

#include <stddef.h>
#include <stdint.h>

/* Transport cipher state: one direction of an established session. */
typedef struct {
	uint8_t  k[32];
	uint64_t n;
} hwn_cipher;

typedef struct {
	uint8_t ck[32];
	uint8_t h[32];
	uint8_t k[32];
	uint64_t n;
	int     has_key;

	uint8_t s_priv[32], s_pub[32];   /* our static */
	uint8_t e_priv[32], e_pub[32];   /* our ephemeral */
	uint8_t rs[32];                  /* their static, valid after msg 2 (initiator) / msg 3 (responder) */
	uint8_t re[32];                  /* their ephemeral */
	int     initiator;
} hwn_handshake;

/* Message sizes for empty payloads, which is all this protocol uses. */
#define HWN_MSG1_LEN 32
#define HWN_MSG2_LEN 96
#define HWN_MSG3_LEN 64
#define HWN_TAG_LEN  16

/*
 * ephemeral_priv must be 32 bytes of fresh randomness from the caller —
 * this code has no entropy source of its own, and the device knows best
 * where its randomness comes from (getrandom(2)).
 */
void hwn_xx_init(hwn_handshake *hs, int initiator,
		 const uint8_t s_priv[32],
		 const uint8_t ephemeral_priv[32],
		 const uint8_t *prologue, size_t prologue_len);

/* Initiator: write msg1, read msg2 (rs becomes valid — check the pin
 * BEFORE msg3, §6.1), write msg3 and split. */
void hwn_xx_msg1_write(hwn_handshake *hs, uint8_t out[HWN_MSG1_LEN]);
int  hwn_xx_msg2_read(hwn_handshake *hs, const uint8_t in[HWN_MSG2_LEN]);
void hwn_xx_msg3_write(hwn_handshake *hs, uint8_t out[HWN_MSG3_LEN],
		       hwn_cipher *send, hwn_cipher *recv);

/* Responder mirror. */
void hwn_xx_msg1_read(hwn_handshake *hs, const uint8_t in[HWN_MSG1_LEN]);
void hwn_xx_msg2_write(hwn_handshake *hs, uint8_t out[HWN_MSG2_LEN]);
int  hwn_xx_msg3_read(hwn_handshake *hs, const uint8_t in[HWN_MSG3_LEN],
		      hwn_cipher *send, hwn_cipher *recv);

/*
 * Transport. Encrypt writes pt_len + 16 bytes; decrypt returns the payload
 * length or -1 on authentication failure — and a failure means the session
 * is over (§6.1), never skip-and-continue.
 */
int hwn_encrypt(hwn_cipher *c, uint8_t *out, const uint8_t *pt, size_t pt_len);
int hwn_decrypt(hwn_cipher *c, uint8_t *out, const uint8_t *ct, size_t ct_len);

/* Rekey per the Noise spec; §6.1 runs it hourly per direction. */
void hwn_rekey(hwn_cipher *c);

/* Identity derivations (§3, §5.2). */
void hw_wire_id(uint8_t out[6], const uint8_t pub[32]);
void hw_site_id8(uint8_t out[8], const char *site_id);

#endif
