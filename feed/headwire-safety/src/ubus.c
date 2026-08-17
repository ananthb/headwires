#define _GNU_SOURCE
#include <stdio.h>
#include <string.h>
#include <syslog.h>

#include <libubox/blobmsg_json.h>
#include <libubus.h>

#include "safety.h"

static struct blob_buf b;

enum {
	APPLY_TARBALL,
	__APPLY_MAX,
};

static const struct blobmsg_policy apply_policy[__APPLY_MAX] = {
	[APPLY_TARBALL] = { .name = "tarball", .type = BLOBMSG_TYPE_STRING },
};

/*
 * §6.4 steps 1-4, in one call. The agent hands over a tarball and is finished;
 * staging, the swap, the reload and arming the timer all happen here, so the
 * rollback path never depends on the process that pushed the config still
 * being alive to drive it.
 */
static int safety_apply(struct ubus_context *ctx, struct ubus_object *obj,
			struct ubus_request_data *req, const char *method,
			struct blob_attr *msg)
{
	struct blob_attr *tb[__APPLY_MAX];
	const char *tarball;

	(void)ctx;
	(void)obj;
	(void)req;
	(void)method;

	blobmsg_parse(apply_policy, __APPLY_MAX, tb, blob_data(msg), blob_len(msg));

	if (!tb[APPLY_TARBALL])
		return UBUS_STATUS_INVALID_ARGUMENT;

	tarball = blobmsg_get_string(tb[APPLY_TARBALL]);

	if (safety_confirm_pending()) {
		/*
		 * An apply while a window is still open would leave the first
		 * config unconfirmed and unrollbackable — lastgood would have
		 * already moved on to it. One at a time.
		 */
		syslog(LOG_WARNING, "apply refused, a confirm is still pending");
		return UBUS_STATUS_NOT_SUPPORTED;
	}

	if (store_stage(tarball) < 0)
		return UBUS_STATUS_UNKNOWN_ERROR;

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

	if (link_target(HW_RUNNING, buf, sizeof(buf)) == 0)
		blobmsg_add_string(&b, "running", buf);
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
