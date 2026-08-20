#define _GNU_SOURCE
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <syslog.h>

#include <libubox/blobmsg.h>
#include <libubox/blobmsg_json.h>

#include "agent.h"

/*
 * bootstrap.json (§3): the seed. Everything in it is public; endpoints are
 * optional when the HEAD is on-site (§6.5), pins are not — a device with no
 * pinned HEAD statics has nobody it can trust and refuses to start rather
 * than trusting whoever answers first.
 */

enum {
	SEED_SITE_ID,
	SEED_HEAD_ENDPOINTS,
	SEED_HEAD_STATICS,
	SEED_HEAD_VERIFY,
	SEED_MGMT_VLAN,
	__SEED_MAX,
};

static const struct blobmsg_policy seed_policy[__SEED_MAX] = {
	[SEED_SITE_ID]        = { .name = "site_id", .type = BLOBMSG_TYPE_STRING },
	[SEED_HEAD_ENDPOINTS] = { .name = "head_endpoints", .type = BLOBMSG_TYPE_ARRAY },
	[SEED_HEAD_STATICS]   = { .name = "head_statics", .type = BLOBMSG_TYPE_ARRAY },
	[SEED_HEAD_VERIFY]    = { .name = "head_verify", .type = BLOBMSG_TYPE_STRING },
	[SEED_MGMT_VLAN]      = { .name = "mgmt_vlan", .type = BLOBMSG_TYPE_INT32 },
};

static int hex_bytes(uint8_t *out, size_t out_len, const char *hex)
{
	size_t i;
	unsigned int b;

	if (!hex || strlen(hex) != out_len * 2)
		return -1;
	for (i = 0; i < out_len; i++) {
		if (sscanf(hex + 2 * i, "%2x", &b) != 1)
			return -1;
		out[i] = (uint8_t)b;
	}
	return 0;
}

/* "host", "host:port", or "[v6addr]:port" — §6.1's port is the default. */
static int parse_endpoint(const char *s, char *host, size_t host_len, uint16_t *port)
{
	const char *p;

	*port = HW_MGMT_PORT;

	if (s[0] == '[') {
		p = strchr(s, ']');
		if (!p || (size_t)(p - s - 1) >= host_len)
			return -1;
		memcpy(host, s + 1, (size_t)(p - s - 1));
		host[p - s - 1] = '\0';
		if (p[1] == ':')
			*port = (uint16_t)atoi(p + 2);
		return *port ? 0 : -1;
	}

	p = strchr(s, ':');
	/* A second colon means a bare IPv6 address, no port. */
	if (p && strchr(p + 1, ':'))
		p = NULL;

	if (!p) {
		if (strlen(s) >= host_len)
			return -1;
		strcpy(host, s);
		return 0;
	}

	if ((size_t)(p - s) >= host_len)
		return -1;
	memcpy(host, s, (size_t)(p - s));
	host[p - s] = '\0';
	*port = (uint16_t)atoi(p + 1);
	return *port ? 0 : -1;
}

int seed_load(struct agent *a, const char *path)
{
	struct blob_attr *tb[__SEED_MAX], *cur;
	static struct blob_buf b;
	size_t rem;

	blob_buf_init(&b, 0);
	if (!blobmsg_add_json_from_file(&b, path)) {
		syslog(LOG_CRIT, "seed %s missing or not JSON", path);
		return -1;
	}

	blobmsg_parse(seed_policy, __SEED_MAX, tb, blob_data(b.head), blob_len(b.head));

	if (!tb[SEED_SITE_ID] || !tb[SEED_HEAD_STATICS] || !tb[SEED_HEAD_VERIFY]) {
		syslog(LOG_CRIT, "seed lacks site_id, head_statics or head_verify");
		return -1;
	}

	snprintf(a->site_id, sizeof(a->site_id), "%s", blobmsg_get_string(tb[SEED_SITE_ID]));
	hw_site_id8(a->site8, a->site_id);

	if (hex_bytes(a->head_verify, 32, blobmsg_get_string(tb[SEED_HEAD_VERIFY])) != 0) {
		syslog(LOG_CRIT, "head_verify is not 32 hex bytes");
		return -1;
	}

	a->n_pins = 0;
	blobmsg_for_each_attr(cur, tb[SEED_HEAD_STATICS], rem) {
		if (blobmsg_type(cur) != BLOBMSG_TYPE_STRING)
			continue;
		if (a->n_pins >= HW_MAX_PINS) {
			syslog(LOG_WARNING, "more than %d head_statics; ignoring the rest", HW_MAX_PINS);
			break;
		}
		if (hex_bytes(a->pins[a->n_pins], 32, blobmsg_get_string(cur)) != 0) {
			syslog(LOG_CRIT, "head_statics[%d] is not 32 hex bytes", a->n_pins);
			return -1;
		}
		a->n_pins++;
	}
	if (a->n_pins == 0) {
		syslog(LOG_CRIT, "seed pins no HEAD statics; refusing to trust on first use");
		return -1;
	}

	/* Endpoints are optional (§6.5); every one present is dialled (§7.4). */
	if (tb[SEED_HEAD_ENDPOINTS]) {
		blobmsg_for_each_attr(cur, tb[SEED_HEAD_ENDPOINTS], rem) {
			char host[128];
			uint16_t port;

			if (blobmsg_type(cur) != BLOBMSG_TYPE_STRING)
				continue;
			if (parse_endpoint(blobmsg_get_string(cur), host, sizeof(host), &port) != 0) {
				syslog(LOG_WARNING, "unparseable endpoint '%s' dropped",
				       blobmsg_get_string(cur));
				continue;
			}
			agent_add_endpoint(a, host, port, false);
		}
	}

	return 0;
}
