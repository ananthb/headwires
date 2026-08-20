#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <netdb.h>
#include <stdio.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/time.h>
#include <sys/un.h>
#include <syslog.h>
#include <time.h>
#include <unistd.h>
#if defined(__APPLE__) || defined(__linux__)
#include <sys/random.h>
#endif

#include <monocypher.h>

#include "agent.h"

/*
 * One endpoint's lifecycle: BACKOFF → CONNECT → HANDSHAKE → UP → (loss) →
 * BACKOFF. Exponential backoff, base 1 s, capped at 60 s (§6.1). While UP,
 * the session is one ubusd client connection relayed byte-for-byte (§6.2);
 * frame types beyond data are session plumbing only.
 *
 * Writes are blocking with a send timeout: the agent is single-purpose and
 * a peer that stalls a write for 10 s is a peer whose session should die.
 * Reads are uloop-driven and never block.
 */

#define FRAME_DATA  0x00
#define FRAME_PING  0x01
#define FRAME_PONG  0x02
#define FRAME_REKEY 0x03

static void ep_fail(struct endpoint *ep, const char *why);

static int64_t now_ms(void)
{
	struct timespec ts;

	clock_gettime(CLOCK_MONOTONIC, &ts);
	return (int64_t)ts.tv_sec * 1000 + ts.tv_nsec / 1000000;
}

static int set_blocking_with_timeout(int fd)
{
	struct timeval tv = { .tv_sec = 10 };
	int fl = fcntl(fd, F_GETFL);

	if (fl < 0 || fcntl(fd, F_SETFL, fl & ~O_NONBLOCK) < 0)
		return -1;
	return setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &tv, sizeof(tv));
}

static int write_all(int fd, const uint8_t *buf, size_t len)
{
	while (len > 0) {
		ssize_t n = write(fd, buf, len);
		if (n <= 0)
			return -1;
		buf += n;
		len -= (size_t)n;
	}
	return 0;
}

static int send_raw_frame(struct endpoint *ep, const uint8_t *msg, size_t len)
{
	uint8_t hdr[2] = { (uint8_t)(len >> 8), (uint8_t)len };

	if (write_all(ep->fd, hdr, 2) != 0 || write_all(ep->fd, msg, len) != 0)
		return -1;
	return 0;
}

static int send_typed(struct endpoint *ep, uint8_t typ, const uint8_t *payload, size_t len)
{
	uint8_t pt[1 + HW_CHUNK], ct[sizeof(pt) + HWN_TAG_LEN];
	int ct_len;

	if (len > HW_CHUNK)
		return -1;
	pt[0] = typ;
	if (len)
		memcpy(pt + 1, payload, len);
	ct_len = hwn_encrypt(&ep->tx, ct, pt, len + 1);
	return send_raw_frame(ep, ct, (size_t)ct_len);
}

/* ---- relay: ubusd side ---- */

static void ubus_readable(struct uloop_fd *ufd, unsigned int events)
{
	struct endpoint *ep = container_of(ufd, struct endpoint, ubus_ufd);
	uint8_t buf[HW_CHUNK];
	ssize_t n;

	(void)events;

	n = read(ep->ubus_fd, buf, sizeof(buf));
	if (n <= 0) {
		/* ubusd hung up on our proxied client. The HEAD's view of the
		 * bus is gone, so the session restarts to get a fresh one. */
		ep_fail(ep, "ubus connection closed");
		return;
	}
	if (send_typed(ep, FRAME_DATA, buf, (size_t)n) != 0)
		ep_fail(ep, "send to HEAD failed");
}

static int relay_open(struct endpoint *ep)
{
	struct sockaddr_un sun = { .sun_family = AF_UNIX };
	int fd;

	if (strlen(ep->agent->ubus_path) >= sizeof(sun.sun_path))
		return -1;
	strcpy(sun.sun_path, ep->agent->ubus_path);

	fd = socket(AF_UNIX, SOCK_STREAM, 0);
	if (fd < 0)
		return -1;
	if (connect(fd, (struct sockaddr *)&sun, sizeof(sun)) != 0) {
		close(fd);
		return -1;
	}
	set_blocking_with_timeout(fd);

	ep->ubus_fd = fd;
	ep->ubus_ufd.fd = fd;
	ep->ubus_ufd.cb = ubus_readable;
	uloop_fd_add(&ep->ubus_ufd, ULOOP_READ);
	return 0;
}

/* ---- session plumbing timers ---- */

static void keepalive_cb(struct uloop_timeout *t)
{
	struct endpoint *ep = container_of(t, struct endpoint, keepalive);

	if (now_ms() - ep->last_heard_ms > (int64_t)HW_MISSED_LIMIT * HW_KEEPALIVE_MS) {
		ep_fail(ep, "no traffic for 3 keepalive intervals");
		return;
	}
	if (send_typed(ep, FRAME_PING, NULL, 0) != 0) {
		ep_fail(ep, "keepalive send failed");
		return;
	}
	uloop_timeout_set(&ep->keepalive, HW_KEEPALIVE_MS);
}

static void rekey_cb(struct uloop_timeout *t)
{
	struct endpoint *ep = container_of(t, struct endpoint, rekey);

	/* Announce, then rotate our sending key (§6.1). */
	if (send_typed(ep, FRAME_REKEY, NULL, 0) != 0) {
		ep_fail(ep, "rekey send failed");
		return;
	}
	hwn_rekey(&ep->tx);
	uloop_timeout_set(&ep->rekey, HW_REKEY_MS);
}

/* ---- inbound frames ---- */

static void handle_frame(struct endpoint *ep, const uint8_t *ct, size_t ct_len)
{
	uint8_t pt[1 + HW_CHUNK];
	int n;

	n = hwn_decrypt(&ep->rx, pt, ct, ct_len);
	if (n < 1) {
		/* A frame that does not decrypt ends the session (§6.1). */
		ep_fail(ep, "frame failed to decrypt");
		return;
	}

	ep->last_heard_ms = now_ms();

	switch (pt[0]) {
	case FRAME_DATA:
		if (write_all(ep->ubus_fd, pt + 1, (size_t)n - 1) != 0)
			ep_fail(ep, "write to ubus failed");
		break;
	case FRAME_PING:
		if (send_typed(ep, FRAME_PONG, NULL, 0) != 0)
			ep_fail(ep, "pong send failed");
		break;
	case FRAME_PONG:
		break;
	case FRAME_REKEY:
		hwn_rekey(&ep->rx);
		break;
	default:
		ep_fail(ep, "unknown frame type");
	}
}

/* ---- TCP side: reassembly and the handshake state machine ---- */

static void tcp_readable(struct uloop_fd *ufd, unsigned int events);

static void ep_watch_tcp(struct endpoint *ep, unsigned int flags)
{
	ep->tcp_ufd.fd = ep->fd;
	ep->tcp_ufd.cb = tcp_readable;
	uloop_fd_add(&ep->tcp_ufd, flags);
}

static void handshake_send_msg1(struct endpoint *ep)
{
	uint8_t e_priv[32], msg1[HWN_MSG1_LEN];
	uint8_t prologue[24];

	if (getentropy(e_priv, sizeof(e_priv)) != 0) {
		ep_fail(ep, "no entropy for ephemeral");
		return;
	}

	memcpy(prologue, "headwire-mgmt-1:", 16);
	memcpy(prologue + 16, ep->agent->site8, 8);

	hwn_xx_init(&ep->hs, 1, ep->agent->static_priv, e_priv, prologue, sizeof(prologue));
	crypto_wipe(e_priv, sizeof(e_priv));

	hwn_xx_msg1_write(&ep->hs, msg1);
	if (send_raw_frame(ep, msg1, sizeof(msg1)) != 0) {
		ep_fail(ep, "msg1 send failed");
		return;
	}

	ep->state = EP_HANDSHAKE;
	ep->rlen = 0;
	uloop_timeout_set(&ep->retry, HW_HANDSHAKE_TIMEOUT_MS);
}

static void handshake_msg2(struct endpoint *ep, const uint8_t *msg2, size_t len)
{
	uint8_t msg3[HWN_MSG3_LEN];
	int i, pinned = 0;

	if (len != HWN_MSG2_LEN) {
		ep_fail(ep, "message 2 has the wrong length");
		return;
	}
	if (hwn_xx_msg2_read(&ep->hs, msg2) != 0) {
		ep_fail(ep, "message 2 rejected");
		return;
	}

	/* The pin check, before message 3 reveals our identity (§6.1). Any
	 * pinned static authenticates any endpoint — the cluster shares no
	 * keys but the device trusts all its members equally (§7.4). */
	for (i = 0; i < ep->agent->n_pins; i++)
		if (crypto_verify32(ep->hs.rs, ep->agent->pins[i]) == 0)
			pinned = 1;
	if (!pinned) {
		ep_fail(ep, "responder static is not a pinned HEAD key");
		return;
	}

	hwn_xx_msg3_write(&ep->hs, msg3, &ep->tx, &ep->rx);
	if (send_raw_frame(ep, msg3, sizeof(msg3)) != 0) {
		ep_fail(ep, "msg3 send failed");
		return;
	}

	if (relay_open(ep) != 0) {
		/* No ubusd is a device problem, not a HEAD problem — but the
		 * session is useless without the bus, so treat it the same
		 * and let backoff retry. */
		ep_fail(ep, "cannot reach ubusd");
		return;
	}

	ep->state = EP_UP;
	ep->backoff_ms = 0;
	ep->last_heard_ms = now_ms();
	uloop_timeout_cancel(&ep->retry);
	ep->keepalive.cb = keepalive_cb;
	uloop_timeout_set(&ep->keepalive, HW_KEEPALIVE_MS);
	ep->rekey.cb = rekey_cb;
	uloop_timeout_set(&ep->rekey, HW_REKEY_MS);

	syslog(LOG_INFO, "session up with %s%s", ep->host,
	       ep->from_discovery ? " (discovered)" : "");
}

static void tcp_readable(struct uloop_fd *ufd, unsigned int events)
{
	struct endpoint *ep = container_of(ufd, struct endpoint, tcp_ufd);

	(void)events;

	if (ep->state == EP_CONNECTING) {
		int err = 0;
		socklen_t elen = sizeof(err);

		if (getsockopt(ep->fd, SOL_SOCKET, SO_ERROR, &err, &elen) != 0 || err != 0) {
			ep_fail(ep, "connect failed");
			return;
		}
		set_blocking_with_timeout(ep->fd);
		uloop_fd_delete(&ep->tcp_ufd);
		ep_watch_tcp(ep, ULOOP_READ);
		handshake_send_msg1(ep);
		return;
	}

	while (1) {
		ssize_t n = read(ep->fd, ep->rbuf + ep->rlen, sizeof(ep->rbuf) - ep->rlen);
		size_t frame_len;

		if (n == 0) {
			ep_fail(ep, "HEAD closed the connection");
			return;
		}
		if (n < 0) {
			if (errno == EAGAIN || errno == EWOULDBLOCK)
				return;
			ep_fail(ep, "read error");
			return;
		}
		ep->rlen += (size_t)n;

		while (ep->rlen >= 2) {
			frame_len = ((size_t)ep->rbuf[0] << 8) | ep->rbuf[1];
			if (frame_len + 2 > sizeof(ep->rbuf)) {
				ep_fail(ep, "oversized frame");
				return;
			}
			if (ep->rlen < frame_len + 2)
				break;

			if (ep->state == EP_HANDSHAKE)
				handshake_msg2(ep, ep->rbuf + 2, frame_len);
			else
				handle_frame(ep, ep->rbuf + 2, frame_len);

			if (ep->state == EP_IDLE)
				return; /* ep_fail reset us mid-buffer */

			memmove(ep->rbuf, ep->rbuf + 2 + frame_len, ep->rlen - 2 - frame_len);
			ep->rlen -= 2 + frame_len;
		}

		if (ep->state == EP_UP && ep->rlen == 0)
			return; /* drained; wait for uloop */
	}
}

/* ---- connect and backoff ---- */

static void ep_connect(struct endpoint *ep)
{
	struct addrinfo hints = { .ai_socktype = SOCK_STREAM }, *res = NULL, *ai;
	char portstr[8];
	int fd = -1;

	snprintf(portstr, sizeof(portstr), "%u", ep->port);
	if (getaddrinfo(ep->host, portstr, &hints, &res) != 0 || !res) {
		ep_fail(ep, "resolve failed");
		return;
	}

	for (ai = res; ai; ai = ai->ai_next) {
		fd = socket(ai->ai_family, ai->ai_socktype, ai->ai_protocol);
		if (fd < 0)
			continue;
		/* fcntl rather than SOCK_NONBLOCK: the latter is missing on the
		 * darwin host the compile-check runs on; the target has both. */
		fcntl(fd, F_SETFL, fcntl(fd, F_GETFL) | O_NONBLOCK);
		if (connect(fd, ai->ai_addr, ai->ai_addrlen) == 0 || errno == EINPROGRESS)
			break;
		close(fd);
		fd = -1;
	}
	freeaddrinfo(res);

	if (fd < 0) {
		ep_fail(ep, "connect failed");
		return;
	}

	ep->fd = fd;
	ep->state = EP_CONNECTING;
	ep_watch_tcp(ep, ULOOP_WRITE);
	uloop_timeout_set(&ep->retry, HW_HANDSHAKE_TIMEOUT_MS);
}

static void retry_cb(struct uloop_timeout *t)
{
	struct endpoint *ep = container_of(t, struct endpoint, retry);

	switch (ep->state) {
	case EP_IDLE:
		ep_connect(ep);
		break;
	default:
		/* The handshake deadline fired mid-attempt. */
		ep_fail(ep, "handshake timeout");
	}
}

static void ep_teardown(struct endpoint *ep)
{
	if (ep->tcp_ufd.registered)
		uloop_fd_delete(&ep->tcp_ufd);
	if (ep->ubus_ufd.registered)
		uloop_fd_delete(&ep->ubus_ufd);
	if (ep->fd >= 0) {
		close(ep->fd);
		ep->fd = -1;
	}
	if (ep->ubus_fd >= 0) {
		close(ep->ubus_fd);
		ep->ubus_fd = -1;
	}
	uloop_timeout_cancel(&ep->keepalive);
	uloop_timeout_cancel(&ep->rekey);
	uloop_timeout_cancel(&ep->retry);
	crypto_wipe(&ep->tx, sizeof(ep->tx));
	crypto_wipe(&ep->rx, sizeof(ep->rx));
	crypto_wipe(&ep->hs, sizeof(ep->hs));
	ep->rlen = 0;
}

static void ep_fail(struct endpoint *ep, const char *why)
{
	if (ep->state == EP_UP)
		syslog(LOG_WARNING, "session with %s down: %s", ep->host, why);
	else
		syslog(LOG_DEBUG, "%s: %s", ep->host, why);

	ep_teardown(ep);
	ep->state = EP_IDLE;

	ep->backoff_ms = ep->backoff_ms ? ep->backoff_ms * 2 : HW_BACKOFF_BASE_MS;
	if (ep->backoff_ms > HW_BACKOFF_CAP_MS)
		ep->backoff_ms = HW_BACKOFF_CAP_MS;

	ep->retry.cb = retry_cb;
	uloop_timeout_set(&ep->retry, ep->backoff_ms);
}

void endpoint_start(struct endpoint *ep)
{
	ep->fd = -1;
	ep->ubus_fd = -1;
	ep->state = EP_IDLE;
	ep->retry.cb = retry_cb;
	/* First attempt immediately; failures back off from there. */
	uloop_timeout_set(&ep->retry, 1);
}

int agent_add_endpoint(struct agent *a, const char *host, uint16_t port, bool discovered)
{
	int i;

	for (i = 0; i < a->n_eps; i++)
		if (strcmp(a->eps[i].host, host) == 0 && a->eps[i].port == port)
			return 0; /* already dialling it */

	if (a->n_eps >= HW_MAX_HEADS) {
		syslog(LOG_WARNING, "endpoint %s dropped: already dialling %d", host, HW_MAX_HEADS);
		return -1;
	}

	struct endpoint *ep = &a->eps[a->n_eps++];
	memset(ep, 0, sizeof(*ep));
	ep->agent = a;
	snprintf(ep->host, sizeof(ep->host), "%s", host);
	ep->port = port;
	ep->from_discovery = discovered;
	endpoint_start(ep);

	syslog(LOG_INFO, "dialling %s:%u%s", host, port, discovered ? " (discovered)" : "");
	return 0;
}
