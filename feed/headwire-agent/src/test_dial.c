/*
 * Interop proof: dial a real gateway (head/internal/gateway) and run the
 * whole §6.1 surface against it — XX handshake, HEAD pinning, data frames,
 * ping/pong, and a client-initiated rekey. This binary passing against the
 * Go server is what "the C agent matches Dial byte for byte" means.
 *
 * Test harness only; the agent daemon proper carries the production loop.
 *
 * Environment: HW_HOST, HW_PORT, HW_SITE, HW_PRIV (hex 32B), HW_HEAD_PUB
 * (hex 32B).
 */

#include <arpa/inet.h>
#include <netdb.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <unistd.h>
#if defined(__APPLE__)
#include <sys/random.h>
#endif

#include <monocypher.h>

#include "hwnoise.h"

static int fail(const char *msg)
{
	fprintf(stderr, "test_dial: %s\n", msg);
	return 1;
}

static int hex32(uint8_t out[32], const char *hex)
{
	unsigned int b;
	int i;

	if (!hex || strlen(hex) != 64)
		return -1;
	for (i = 0; i < 32; i++) {
		if (sscanf(hex + 2 * i, "%2x", &b) != 1)
			return -1;
		out[i] = (uint8_t)b;
	}
	return 0;
}

static int send_frame(int fd, const uint8_t *msg, size_t len)
{
	uint8_t hdr[2] = { (uint8_t)(len >> 8), (uint8_t)len };

	if (write(fd, hdr, 2) != 2)
		return -1;
	if (write(fd, msg, len) != (ssize_t)len)
		return -1;
	return 0;
}

static ssize_t recv_frame(int fd, uint8_t *buf, size_t cap)
{
	uint8_t hdr[2];
	size_t len, got = 0;

	if (read(fd, hdr, 1) != 1 || read(fd, hdr + 1, 1) != 1)
		return -1;
	len = ((size_t)hdr[0] << 8) | hdr[1];
	if (len > cap)
		return -1;
	while (got < len) {
		ssize_t n = read(fd, buf + got, len - got);
		if (n <= 0)
			return -1;
		got += (size_t)n;
	}
	return (ssize_t)len;
}

static int send_typed(int fd, hwn_cipher *tx, uint8_t typ,
		      const void *payload, size_t len)
{
	uint8_t pt[512], ct[512 + HWN_TAG_LEN];
	int ct_len;

	if (len + 1 > sizeof(pt))
		return -1;
	pt[0] = typ;
	if (len)
		memcpy(pt + 1, payload, len);
	ct_len = hwn_encrypt(tx, ct, pt, len + 1);
	return send_frame(fd, ct, (size_t)ct_len);
}

static int recv_typed(int fd, hwn_cipher *rx, uint8_t *typ,
		      uint8_t *payload, size_t cap)
{
	uint8_t ct[1024], pt[1024];
	ssize_t ct_len;
	int pt_len;

	ct_len = recv_frame(fd, ct, sizeof(ct));
	if (ct_len < 0)
		return -1;
	pt_len = hwn_decrypt(rx, pt, ct, (size_t)ct_len);
	if (pt_len < 1)
		return -1;
	*typ = pt[0];
	if ((size_t)(pt_len - 1) > cap)
		return -1;
	memcpy(payload, pt + 1, (size_t)pt_len - 1);
	return pt_len - 1;
}

int main(void)
{
	uint8_t s_priv[32], head_pub[32], e_priv[32];
	uint8_t site8[8], prologue[24];
	uint8_t msg1[HWN_MSG1_LEN], msg2[HWN_MSG2_LEN], msg3[HWN_MSG3_LEN];
	uint8_t payload[512], typ;
	hwn_handshake hs;
	hwn_cipher tx, rx;
	struct addrinfo hints = { 0 }, *res;
	const char *host = getenv("HW_HOST"), *port = getenv("HW_PORT");
	const char *site = getenv("HW_SITE");
	int fd, n;

	if (!host || !port || !site)
		return fail("HW_HOST/HW_PORT/HW_SITE unset");
	if (hex32(s_priv, getenv("HW_PRIV")) != 0)
		return fail("HW_PRIV is not 32 hex bytes");
	if (hex32(head_pub, getenv("HW_HEAD_PUB")) != 0)
		return fail("HW_HEAD_PUB is not 32 hex bytes");
	if (getentropy(e_priv, sizeof(e_priv)) != 0)
		return fail("getentropy");

	hints.ai_socktype = SOCK_STREAM;
	if (getaddrinfo(host, port, &hints, &res) != 0)
		return fail("resolve");
	fd = socket(res->ai_family, res->ai_socktype, res->ai_protocol);
	if (fd < 0 || connect(fd, res->ai_addr, res->ai_addrlen) != 0)
		return fail("connect");
	freeaddrinfo(res);

	/* Prologue per §6.1: "headwire-mgmt-1:" ‖ site_id8. */
	memcpy(prologue, "headwire-mgmt-1:", 16);
	hw_site_id8(site8, site);
	memcpy(prologue + 16, site8, 8);

	hwn_xx_init(&hs, 1, s_priv, e_priv, prologue, sizeof(prologue));

	hwn_xx_msg1_write(&hs, msg1);
	if (send_frame(fd, msg1, sizeof(msg1)) != 0)
		return fail("send msg1");

	if (recv_frame(fd, msg2, sizeof(msg2)) != HWN_MSG2_LEN)
		return fail("recv msg2");
	if (hwn_xx_msg2_read(&hs, msg2) != 0)
		return fail("msg2 rejected");

	/* Pin check before revealing our static (§6.1). */
	if (crypto_verify32(hs.rs, head_pub) != 0)
		return fail("responder is not the pinned HEAD");

	hwn_xx_msg3_write(&hs, msg3, &tx, &rx);
	if (send_frame(fd, msg3, sizeof(msg3)) != 0)
		return fail("send msg3");

	/* Data echo. */
	if (send_typed(fd, &tx, 0x00, "hello from c", 12) != 0)
		return fail("send data");
	n = recv_typed(fd, &rx, &typ, payload, sizeof(payload));
	if (n < 0 || typ != 0x00 || n != 16 || memcmp(payload, "re: hello from c", 16) != 0)
		return fail("echo mismatch");

	/* Ping answered with pong. */
	if (send_typed(fd, &tx, 0x01, NULL, 0) != 0)
		return fail("send ping");
	if (recv_typed(fd, &rx, &typ, payload, sizeof(payload)) < 0 || typ != 0x02)
		return fail("no pong");

	/* Client-initiated rekey, then traffic must continue (§6.1). */
	if (send_typed(fd, &tx, 0x03, NULL, 0) != 0)
		return fail("send rekey");
	hwn_rekey(&tx);
	if (send_typed(fd, &tx, 0x00, "after rekey", 11) != 0)
		return fail("send post-rekey data");
	n = recv_typed(fd, &rx, &typ, payload, sizeof(payload));
	if (n < 0 || typ != 0x00 || n != 15 || memcmp(payload, "re: after rekey", 15) != 0)
		return fail("post-rekey echo mismatch");

	close(fd);
	printf("interop ok: handshake, pin, data, ping, rekey\n");
	return 0;
}
