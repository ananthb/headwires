#define _GNU_SOURCE
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <syslog.h>

#include <libubox/blobmsg.h>
#include <libubus.h>

#include "agent.h"

/*
 * §6.5 device side: browse _headwire._tcp through umdns over ubus and merge
 * candidates into the dial list. Everything here is a hint — a discovered
 * endpoint is dialled like a seeded one and authenticated by the same pins,
 * so parsing is tolerant and failure is silent-but-logged: a site with no
 * umdns still dials its seed, and a forged advertisement buys a failed
 * handshake.
 *
 * The browse output shape is umdns's, observed not specified; §12 carries
 * verifying it against the deployed umdns version.
 */

static bool txt_site_matches(struct blob_attr *txt, const uint8_t site8[8])
{
	char want[32];
	struct blob_attr *cur;
	size_t rem;
	int i;

	snprintf(want, sizeof(want), "site=");
	for (i = 0; i < 8; i++)
		snprintf(want + 5 + 2 * i, 3, "%02x", site8[i]);

	if (blobmsg_type(txt) == BLOBMSG_TYPE_STRING)
		return strstr(blobmsg_get_string(txt), want) != NULL;

	if (blobmsg_type(txt) == BLOBMSG_TYPE_ARRAY) {
		blobmsg_for_each_attr(cur, txt, rem) {
			if (blobmsg_type(cur) == BLOBMSG_TYPE_STRING &&
			    strcmp(blobmsg_get_string(cur), want) == 0)
				return true;
		}
	}
	return false;
}

static void browse_instance(struct agent *a, struct blob_attr *inst)
{
	struct blob_attr *cur;
	size_t rem;
	const char *host = NULL;
	int port = 0;
	bool site_ok = false;

	blobmsg_for_each_attr(cur, inst, rem) {
		const char *name = blobmsg_name(cur);

		if (!strcmp(name, "port") && blobmsg_type(cur) == BLOBMSG_TYPE_INT32)
			port = (int)blobmsg_get_u32(cur);
		else if (!strcmp(name, "txt"))
			site_ok = txt_site_matches(cur, a->site8);
		else if ((!strcmp(name, "ipv6") || !strcmp(name, "address")) &&
			 blobmsg_type(cur) == BLOBMSG_TYPE_STRING && !host)
			host = blobmsg_get_string(cur);
	}

	if (site_ok && host && port > 0 && port <= 65535)
		agent_add_endpoint(a, host, (uint16_t)port, true);
}

static void browse_cb(struct ubus_request *req, int type, struct blob_attr *msg)
{
	struct agent *a = req->priv;
	struct blob_attr *svc, *inst;
	size_t rem, rem2;

	(void)type;
	if (!msg)
		return;

	blobmsg_for_each_attr(svc, msg, rem) {
		if (strncmp(blobmsg_name(svc), "_headwire._tcp", 14) != 0)
			continue;
		if (blobmsg_type(svc) != BLOBMSG_TYPE_TABLE)
			continue;
		blobmsg_for_each_attr(inst, svc, rem2) {
			if (blobmsg_type(inst) == BLOBMSG_TYPE_TABLE)
				browse_instance(a, inst);
		}
	}
}

void umdns_browse(struct agent *a)
{
	struct ubus_context *ctx;
	static struct blob_buf req;
	uint32_t id;

	ctx = ubus_connect(a->ubus_path);
	if (!ctx)
		return; /* no bus, no discovery; the seed still dials */

	if (ubus_lookup_id(ctx, "umdns", &id) == 0) {
		blob_buf_init(&req, 0);
		blobmsg_add_u8(&req, "array", true);
		ubus_invoke(ctx, id, "browse", req.head, browse_cb, a, 3000);
	}

	ubus_free(ctx);
}
