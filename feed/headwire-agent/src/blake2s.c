/* BLAKE2s per RFC 7693, unkeyed, 32-byte digest. See blake2s.h. */

#include <string.h>

#include "blake2s.h"

static const uint32_t iv[8] = {
	0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
	0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
};

static const uint8_t sigma[10][16] = {
	{ 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15 },
	{ 14, 10, 4, 8, 9, 15, 13, 6, 1, 12, 0, 2, 11, 7, 5, 3 },
	{ 11, 8, 12, 0, 5, 2, 15, 13, 10, 14, 3, 6, 7, 1, 9, 4 },
	{ 7, 9, 3, 1, 13, 12, 11, 14, 2, 6, 5, 10, 4, 0, 15, 8 },
	{ 9, 0, 5, 7, 2, 4, 10, 15, 14, 1, 11, 12, 6, 8, 3, 13 },
	{ 2, 12, 6, 10, 0, 11, 8, 3, 4, 13, 7, 5, 15, 14, 1, 9 },
	{ 12, 5, 1, 15, 14, 13, 4, 10, 0, 7, 6, 3, 9, 2, 8, 11 },
	{ 13, 11, 7, 14, 12, 1, 3, 9, 5, 0, 15, 4, 8, 6, 2, 10 },
	{ 6, 15, 14, 9, 11, 3, 0, 8, 12, 2, 13, 7, 1, 4, 10, 5 },
	{ 10, 2, 8, 4, 7, 6, 1, 5, 15, 11, 9, 14, 3, 12, 13, 0 },
};

static uint32_t rotr32(uint32_t x, int n)
{
	return (x >> n) | (x << (32 - n));
}

static uint32_t load32(const uint8_t *p)
{
	return (uint32_t)p[0] | ((uint32_t)p[1] << 8) |
	       ((uint32_t)p[2] << 16) | ((uint32_t)p[3] << 24);
}

static void compress(blake2s_ctx *ctx, const uint8_t block[64], int last)
{
	uint32_t v[16], m[16];
	int i, r;

	for (i = 0; i < 16; i++)
		m[i] = load32(block + 4 * i);

	for (i = 0; i < 8; i++)
		v[i] = ctx->h[i];
	for (i = 0; i < 8; i++)
		v[i + 8] = iv[i];

	v[12] ^= ctx->t[0];
	v[13] ^= ctx->t[1];
	if (last)
		v[14] = ~v[14];

#define G(a, b, c, d, x, y)                          \
	do {                                         \
		v[a] += v[b] + (x);                  \
		v[d] = rotr32(v[d] ^ v[a], 16);      \
		v[c] += v[d];                        \
		v[b] = rotr32(v[b] ^ v[c], 12);      \
		v[a] += v[b] + (y);                  \
		v[d] = rotr32(v[d] ^ v[a], 8);       \
		v[c] += v[d];                        \
		v[b] = rotr32(v[b] ^ v[c], 7);       \
	} while (0)

	for (r = 0; r < 10; r++) {
		const uint8_t *s = sigma[r];

		G(0, 4, 8, 12, m[s[0]], m[s[1]]);
		G(1, 5, 9, 13, m[s[2]], m[s[3]]);
		G(2, 6, 10, 14, m[s[4]], m[s[5]]);
		G(3, 7, 11, 15, m[s[6]], m[s[7]]);
		G(0, 5, 10, 15, m[s[8]], m[s[9]]);
		G(1, 6, 11, 12, m[s[10]], m[s[11]]);
		G(2, 7, 8, 13, m[s[12]], m[s[13]]);
		G(3, 4, 9, 14, m[s[14]], m[s[15]]);
	}
#undef G

	for (i = 0; i < 8; i++)
		ctx->h[i] ^= v[i] ^ v[i + 8];
}

void blake2s_init(blake2s_ctx *ctx)
{
	memset(ctx, 0, sizeof(*ctx));
	memcpy(ctx->h, iv, sizeof(iv));
	/* Parameter block: digest 32, no key, fanout 1, depth 1. */
	ctx->h[0] ^= 0x01010020;
}

void blake2s_update(blake2s_ctx *ctx, const void *data, size_t len)
{
	const uint8_t *p = data;

	while (len > 0) {
		/*
		 * A full buffer is compressed only once more data arrives, so
		 * the final block — full or not — is always compressed by
		 * blake2s_final with the last flag.
		 */
		if (ctx->buflen == 64) {
			ctx->t[0] += 64;
			if (ctx->t[0] < 64)
				ctx->t[1]++;
			compress(ctx, ctx->buf, 0);
			ctx->buflen = 0;
		}

		size_t take = 64 - ctx->buflen;
		if (take > len)
			take = len;
		memcpy(ctx->buf + ctx->buflen, p, take);
		ctx->buflen += take;
		p += take;
		len -= take;
	}
}

void blake2s_final(blake2s_ctx *ctx, uint8_t out[32])
{
	size_t i;

	ctx->t[0] += (uint32_t)ctx->buflen;
	if (ctx->t[0] < ctx->buflen)
		ctx->t[1]++;

	memset(ctx->buf + ctx->buflen, 0, 64 - ctx->buflen);
	compress(ctx, ctx->buf, 1);

	for (i = 0; i < 32; i++)
		out[i] = (uint8_t)(ctx->h[i / 4] >> (8 * (i % 4)));
}

void blake2s(uint8_t out[32], const void *data, size_t len)
{
	blake2s_ctx ctx;

	blake2s_init(&ctx);
	blake2s_update(&ctx, data, len);
	blake2s_final(&ctx, out);
}
