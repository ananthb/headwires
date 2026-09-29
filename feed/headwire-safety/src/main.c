#define _GNU_SOURCE
#include <fcntl.h>
#include <stdio.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <syslog.h>
#include <time.h>
#include <unistd.h>

#include <libubox/uloop.h>
#include <libubus.h>

#include "safety.h"

static struct ubus_auto_conn conn;
static struct uloop_timeout confirm_timeout;
static struct uloop_timeout stable_timeout;
static bool pending;

bool safety_confirm_pending(void)
{
	return pending;
}

/*
 * §6.4 step 6. Nothing told us the HEAD acked, so the config we applied is
 * assumed to have severed the path it would have arrived over. Restore
 * lastgood; if even that will not reload, the device is better off rebooting
 * into it than sitting in a half-applied state nobody can reach.
 */
static void confirm_expired(struct uloop_timeout *t)
{
	(void)t;

	syslog(LOG_CRIT, "commit-confirm window expired with no confirm, rolling back");
	pending = false;
	unlink(HW_PENDING);

	if (store_revert_lastgood() != 0)
		hw_reboot("lastgood reload failed after rollback");
}

static void stable_expired(struct uloop_timeout *t)
{
	(void)t;

	bootcount_clear();
}

void safety_arm_confirm(void)
{
	int fd = open(HW_PENDING, O_WRONLY | O_CREAT | O_TRUNC, 0600);

	if (fd >= 0)
		close(fd);
	else
		syslog(LOG_ERR, "could not create %s", HW_PENDING);

	pending = true;
	uloop_timeout_set(&confirm_timeout, HW_CONFIRM_TIMEOUT_MS);
	syslog(LOG_INFO, "commit-confirm armed, %d ms", HW_CONFIRM_TIMEOUT_MS);
}

void safety_disarm_confirm(void)
{
	uloop_timeout_cancel(&confirm_timeout);
	unlink(HW_PENDING);
	pending = false;
}

/*
 * The one thing the agent is allowed to tell us. It carries no payload on
 * purpose: the only fact being communicated is that the HEAD acked, and
 * anything richer would be state this daemon is not permitted to depend on.
 */
void safety_note_confirm(void)
{
	if (pending) {
		syslog(LOG_INFO, "confirmed, disarming");
		safety_disarm_confirm();
		store_promote_bootstrap();
		store_prune();
	}
}

/*
 * §6.4 boot-loop recovery: five minutes of uptime clears the counter. What is
 * measured is that the device did not reboot, so it needs nothing from the
 * HEAD — a counter that waited for a confirm would walk a site with its HEAD
 * down to bootstrap-only config one power blip at a time (invariant 1).
 * Uptime rather than a timer from our own start, so a respawn inside the
 * window does not restart it.
 */
static void arm_stable(void)
{
	struct timespec ts;
	int64_t up_ms, left_ms;

	if (bootcount_read() == 0)
		return;

	clock_gettime(CLOCK_BOOTTIME, &ts);
	up_ms = (int64_t)ts.tv_sec * 1000 + ts.tv_nsec / 1000000;
	left_ms = HW_STABLE_TIMEOUT_MS - up_ms;

	if (left_ms <= 0)
		bootcount_clear();
	else
		uloop_timeout_set(&stable_timeout, (int)left_ms);
}

/*
 * Both markers live on tmpfs, which is what makes them mean different things.
 *
 * HW_PENDING surviving means the *process* died and came back inside a confirm
 * window — a reboot would have cleared it. Nothing confirmed that config, so it
 * rolls back, same as any other silence.
 *
 * HW_BOOTED is how the counter distinguishes a boot from a procd respawn. It is
 * absent exactly once per boot. Counting respawns would drive a crash-looping
 * daemon straight through the 3- and 5-strike thresholds and revert a config
 * that was never at fault.
 */
static void boot_sequence(void)
{
	bool first_start = access(HW_BOOTED, F_OK) != 0;
	int count;

	if (access(HW_PENDING, F_OK) == 0) {
		syslog(LOG_CRIT, "restarted with a confirm pending, rolling back");
		unlink(HW_PENDING);
		if (store_revert_lastgood() != 0)
			syslog(LOG_CRIT, "lastgood reload failed during restart rollback");
	}

	if (!first_start)
		return;

	int fd = open(HW_BOOTED, O_WRONLY | O_CREAT | O_TRUNC, 0600);
	if (fd >= 0)
		close(fd);

	count = bootcount_increment();
	if (count < 0)
		return;

	if (count > HW_BOOTCOUNT_BOOTSTRAP) {
		syslog(LOG_CRIT, "boot %d exceeds %d, bootstrap-only config",
		       count, HW_BOOTCOUNT_BOOTSTRAP);
		store_revert_bootstrap();
	} else if (count > HW_BOOTCOUNT_LASTGOOD) {
		syslog(LOG_CRIT, "boot %d exceeds %d, reverting to lastgood",
		       count, HW_BOOTCOUNT_LASTGOOD);
		store_revert_lastgood();
	}
}

static void conn_established(struct ubus_context *ctx)
{
	if (safety_ubus_init(ctx) < 0)
		syslog(LOG_ERR, "could not register ubus object");
}

int main(void)
{
	openlog("headwire-safety", LOG_PID, LOG_DAEMON);

	if (store_init() < 0) {
		syslog(LOG_CRIT, "config store unusable, refusing to start");
		return 1;
	}

	uloop_init();

	confirm_timeout.cb = confirm_expired;
	stable_timeout.cb = stable_expired;

	boot_sequence();
	arm_stable();

	/*
	 * ubus_auto_connect retries on its own, so a ubusd that is slow or
	 * restarts does not need handling here. Note the direction: while
	 * there is no ubus there are no confirms, and no confirms means
	 * rollback. A broken ubusd therefore looks exactly like a broken
	 * config, which is the behaviour §6.4 asks for.
	 */
	if (HW_PREFIX[0])
		conn.path = HW_PREFIX "/var/run/ubus/ubus.sock";
	conn.cb = conn_established;
	ubus_auto_connect(&conn);

	uloop_run();

	ubus_auto_shutdown(&conn);
	uloop_done();
	closelog();
	return 0;
}
