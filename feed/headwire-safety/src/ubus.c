#define _GNU_SOURCE
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <syslog.h>
#include <unistd.h>

#include <libubox/blobmsg_json.h>
#include <libubus.h>

#include "safety.h"

static struct blob_buf b;

enum {
	APPLY_TARBALL,
	APPLY_TARBALL_B64,
	__APPLY_MAX,
};

static const struct blobmsg_policy apply_policy[__APPLY_MAX] = {
	[APPLY_TARBALL]     = { .name = "tarball",     .type = BLOBMSG_TYPE_STRING },
	[APPLY_TARBALL_B64] = { .name = "tarball_b64", .type = BLOBMSG_TYPE_STRING },
};

/*
 * §6.4 steps 1-4, in one call. The agent hands over a tarball (either a local
 * path or base64-encoded inline for remote HEAD pushes over ubus, §6.2/§6.3)
 * and is finished; staging, the swap, the reload and arming the timer all
 * happen here, so the rollback path never depends on the process that pushed
 * the config still being alive to drive it.
 */
static int safety_apply(struct ubus_context *ctx, struct ubus_object *obj,
			struct ubus_request_data *req, const char *method,
			struct blob_attr *msg)
{
	struct blob_attr *tb[__APPLY_MAX];

	(void)ctx;
	(void)obj;
	(void)req;
	(void)method;

	blobmsg_parse(apply_policy, __APPLY_MAX, tb, blob_data(msg), blob_len(msg));

	if (!!tb[APPLY_TARBALL] == !!tb[APPLY_TARBALL_B64])
		return UBUS_STATUS_INVALID_ARGUMENT;

	if (safety_confirm_pending()) {
		/*
		 * An apply while a window is still open would leave the first
		 * config unconfirmed and unrollbackable — lastgood would have
		 * already moved on to it. One at a time.
		 */
		syslog(LOG_WARNING, "apply refused, a confirm is still pending");
		return UBUS_STATUS_NOT_SUPPORTED;
	}

	if (tb[APPLY_TARBALL_B64]) {
		const char *b64 = blobmsg_get_string(tb[APPLY_TARBALL_B64]);
		size_t b64_len = strlen(b64);
		size_t max_out;
		unsigned char *buf;
		ssize_t dec_len;
		int rc;

		if (b64_len == 0 || (b64_len & 3) != 0)
			return UBUS_STATUS_INVALID_ARGUMENT;

		max_out = (b64_len / 4) * 3;
		if (max_out > HW_TARBALL_MAX) {
			size_t pad = (b64[b64_len - 1] == '=') +
				     (b64[b64_len - 2] == '=');

			if (max_out - pad > HW_TARBALL_MAX) {
				syslog(LOG_WARNING, "tarball_b64 exceeds %d bytes",
				       HW_TARBALL_MAX);
				return UBUS_STATUS_INVALID_ARGUMENT;
			}
			max_out = HW_TARBALL_MAX;
		}

		buf = malloc(max_out);
		if (!buf)
			return UBUS_STATUS_UNKNOWN_ERROR;

		dec_len = hw_b64_decode(b64, buf, max_out);
		if (dec_len < 0) {
			free(buf);
			syslog(LOG_WARNING, "invalid base64 in tarball_b64");
			return UBUS_STATUS_INVALID_ARGUMENT;
		}

		if (write_file(HW_APPLY_TMP, buf, (size_t)dec_len) < 0) {
			free(buf);
			return UBUS_STATUS_UNKNOWN_ERROR;
		}
		free(buf);

		rc = store_stage(HW_APPLY_TMP);
		unlink(HW_APPLY_TMP);
		if (rc < 0)
			return UBUS_STATUS_UNKNOWN_ERROR;
	} else {
		const char *tarball = blobmsg_get_string(tb[APPLY_TARBALL]);

		if (store_stage(tarball) < 0)
			return UBUS_STATUS_UNKNOWN_ERROR;
	}

	if (store_commit() < 0)
		return UBUS_STATUS_UNKNOWN_ERROR;

	/*
	 * Arm before applying, not after. Applying is what may sever the path
	 * the confirm has to arrive over, so a window opened afterwards is a
	 * window that might never be opened at all.
	 */
	safety_arm_confirm();

	if (store_apply() != 0) {
		syslog(LOG_ERR, "apply of new running config failed, rolling back now");
		safety_disarm_confirm();
		if (store_revert_lastgood() != 0)
			hw_reboot("lastgood reload failed after a failed apply");
		return UBUS_STATUS_UNKNOWN_ERROR;
	}

	return UBUS_STATUS_OK;
}

static int safety_confirm(struct ubus_context *ctx, struct ubus_object *obj,
			  struct ubus_request_data *req, const char *method,
			  struct blob_attr *msg)
{
	(void)ctx;
	(void)obj;
	(void)req;
	(void)method;
	(void)msg;

	safety_note_confirm();
	return UBUS_STATUS_OK;
}

static int safety_status(struct ubus_context *ctx, struct ubus_object *obj,
			 struct ubus_request_data *req, const char *method,
			 struct blob_attr *msg)
{
	char buf[256];

	(void)obj;
	(void)method;
	(void)msg;

	blob_buf_init(&b, 0);

	blobmsg_add_u8(&b, "confirm_pending", safety_confirm_pending());
	blobmsg_add_u32(&b, "bootcount", bootcount_read());
	blobmsg_add_u8(&b, "candidate_staged", store_has_candidate());

	if (link_target(HW_RUNNING, buf, sizeof(buf)) == 0) {
		char mpath[512];
		uint64_t gen;

		blobmsg_add_string(&b, "running", buf);
		if (snprintf(mpath, sizeof(mpath), "%s/%s/manifest.json",
			     HW_CONFIG_DIR, buf) < (int)sizeof(mpath) &&
		    manifest_read_generation(mpath, &gen) == 0)
			blobmsg_add_u64(&b, "generation", gen);
	}
	if (link_target(HW_LASTGOOD, buf, sizeof(buf)) == 0)
		blobmsg_add_string(&b, "lastgood", buf);

	ubus_send_reply(ctx, req, b.head);
	return UBUS_STATUS_OK;
}

static const struct ubus_method safety_methods[] = {
	UBUS_METHOD("apply", safety_apply, apply_policy),
	UBUS_METHOD_NOARG("confirm", safety_confirm),
	UBUS_METHOD_NOARG("status", safety_status),
};

static struct ubus_object_type safety_object_type =
	UBUS_OBJECT_TYPE("headwire_safety", safety_methods);

static struct ubus_object safety_object = {
	.name = "headwire.safety",
	.type = &safety_object_type,
	.methods = safety_methods,
	.n_methods = ARRAY_SIZE(safety_methods),
};

int safety_ubus_init(struct ubus_context *ctx)
{
	return ubus_add_object(ctx, &safety_object) ? -1 : 0;
}
