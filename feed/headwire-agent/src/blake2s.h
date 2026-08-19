/*
 * BLAKE2s, RFC 7693. Vendored because Monocypher ships BLAKE2b only, and
 * everything identity-shaped in this design is BLAKE2s: wire_id (§3),
 * site_id8 (§5.2), the Noise hash (§5.10, §6.1), and every derived name
 * (§5.4, §5.12). Unkeyed, 32-byte digest — the only mode used anywhere.
 */

#ifndef HW_BLAKE2S_H
#define HW_BLAKE2S_H

#include <stddef.h>
#include <stdint.h>

typedef struct {
	uint32_t h[8];
	uint32_t t[2];
	uint8_t  buf[64];
	size_t   buflen;
} blake2s_ctx;

void blake2s_init(blake2s_ctx *ctx);
void blake2s_update(blake2s_ctx *ctx, const void *data, size_t len);
void blake2s_final(blake2s_ctx *ctx, uint8_t out[32]);
void blake2s(uint8_t out[32], const void *data, size_t len);

#endif
