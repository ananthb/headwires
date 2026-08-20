#define _GNU_SOURCE
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <syslog.h>
#include <unistd.h>

#include <libubox/uloop.h>

#include "agent.h"

/*
 * Flags are test seams, not tunables: production runs with the defaults and
 * the init script passes nothing. The harness (test/interop) points the
 * agent at a scratch state dir, a scratch seed, and a mock ubus socket.
 */
static void usage(void)
{
	fprintf(stderr,
		"usage: headwire-agent [-d state_dir] [-b bootstrap.json] [-u ubus_socket] [-B]\n");
	exit(2);
}

static void browse_cb(struct uloop_timeout *t)
{
	struct agent *a = container_of(t, struct agent, browse);
	int i, up = 0;

	for (i = 0; i < a->n_eps; i++)
		if (a->eps[i].state == EP_UP)
			up++;

	/* Sessions to fewer HEADs than we hold pins for means someone may be
	 * findable that we are not dialling (§6.5, §7.4). */
	if (up < a->n_pins)
		umdns_browse(a);

	uloop_timeout_set(&a->browse, HW_BROWSE_INTERVAL_MS);
}

int main(int argc, char **argv)
{
	static struct agent a = {
		.state_dir = "/etc/headwire",
		.ubus_path = NULL, /* libubus default socket */
	};
	const char *seed_path = NULL;
	bool no_browse = false;
	char default_seed[512];
	int ch;

	while ((ch = getopt(argc, argv, "d:b:u:B")) != -1) {
		switch (ch) {
		case 'd':
			a.state_dir = optarg;
			break;
		case 'b':
			seed_path = optarg;
			break;
		case 'u':
			a.ubus_path = optarg;
			break;
		case 'B':
			/* Test seam: the harness's mock ubus socket is not a real
			 * ubusd, and browsing against it would hang. */
			no_browse = true;
			break;
		default:
			usage();
		}
	}

	if (!seed_path) {
		snprintf(default_seed, sizeof(default_seed), "%s/bootstrap.json", a.state_dir);
		seed_path = default_seed;
	}
	if (!a.ubus_path)
		a.ubus_path = "/var/run/ubus/ubus.sock";

	openlog("headwire-agent", LOG_PID, LOG_DAEMON);

	if (identity_load_or_create(&a) != 0)
		return 1;
	if (seed_load(&a, seed_path) != 0)
		return 1;

	uloop_init();

	/* Every seeded endpoint is already dialling (seed_load). Discovery
	 * fills the gaps, once now and then periodically (§6.5). */
	if (!no_browse) {
		umdns_browse(&a);
		a.browse.cb = browse_cb;
		uloop_timeout_set(&a.browse, HW_BROWSE_INTERVAL_MS);
	}

	if (a.n_eps == 0)
		syslog(LOG_WARNING, "no endpoints seeded or discovered yet; will keep browsing");

	uloop_run();
	uloop_done();
	closelog();
	return 0;
}
