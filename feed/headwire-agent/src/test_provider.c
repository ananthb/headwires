/*
 * Interop fixture: a real ubus object served over a real ubusd, standing in
 * for headwire-safety's ubus surface. The Go client calling this through
 * the Noise tunnel and the agent's relay is the §6.2 proof — the same path
 * a config apply and the §6.4 confirm will take.
 *
 * Test harness only; never installed on devices.
 *
 * usage: hwtest-provider <ubus socket path>
 */

#include <stdio.h>

#include <libubox/blobmsg.h>
#include <libubox/uloop.h>
#include <libubus.h>

static struct blob_buf b;

enum {
	ECHO_MSG,
	__ECHO_MAX,
};

static const struct blobmsg_policy echo_policy[__ECHO_MAX] = {
	[ECHO_MSG] = { .name = "msg", .type = BLOBMSG_TYPE_STRING },
};

static int echo_method(struct ubus_context *ctx, struct ubus_object *obj,
		       struct ubus_request_data *req, const char *method,
		       struct blob_attr *msg)
{
	struct blob_attr *tb[__ECHO_MAX];

	(void)obj;
	(void)method;

	blobmsg_parse(echo_policy, __ECHO_MAX, tb, blob_data(msg), blob_len(msg));

	blob_buf_init(&b, 0);
	if (tb[ECHO_MSG])
		blobmsg_add_string(&b, "msg", blobmsg_get_string(tb[ECHO_MSG]));
	blobmsg_add_string(&b, "from", "c-provider");
	ubus_send_reply(ctx, req, b.head);
	return UBUS_STATUS_OK;
}

static const struct ubus_method hwtest_methods[] = {
	UBUS_METHOD("echo", echo_method, echo_policy),
};

static struct ubus_object_type hwtest_type =
	UBUS_OBJECT_TYPE("hwtest", hwtest_methods);

static struct ubus_object hwtest_object = {
	.name = "hwtest",
	.type = &hwtest_type,
	.methods = hwtest_methods,
	.n_methods = ARRAY_SIZE(hwtest_methods),
};

int main(int argc, char **argv)
{
	struct ubus_context *ctx;

	if (argc != 2) {
		fprintf(stderr, "usage: hwtest-provider <ubus socket>\n");
		return 2;
	}

	uloop_init();

	ctx = ubus_connect(argv[1]);
	if (!ctx) {
		fprintf(stderr, "hwtest-provider: cannot connect to %s\n", argv[1]);
		return 1;
	}
	ubus_add_uloop(ctx);

	if (ubus_add_object(ctx, &hwtest_object) != 0) {
		fprintf(stderr, "hwtest-provider: object registration failed\n");
		return 1;
	}

	printf("hwtest-provider ready\n");
	fflush(stdout);
	uloop_run();
	return 0;
}
