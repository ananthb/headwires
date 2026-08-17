#define _GNU_SOURCE
#include <stdio.h>
#include <syslog.h>
#include <unistd.h>

#include "safety.h"

/*
 * §6.4 boot-loop recovery. The counter lives on the overlay rather than in
 * /var, because the failure it exists to detect is a reboot — state that does
 * not survive one cannot count them.
 */

int bootcount_read(void)
{
	int v;

	if (read_int(HW_BOOTCOUNT, &v) < 0)
		return 0;

	return v < 0 ? 0 : v;
}

int bootcount_increment(void)
{
	int v = bootcount_read() + 1;

	if (write_int(HW_BOOTCOUNT, v) < 0) {
		/*
		 * Failing to persist the increment means the next boot repeats
		 * this one's decision. Loud, because a silently stuck counter
		 * turns the 3- and 5-strike escapes into no-ops and the device
		 * loops forever.
		 */
		syslog(LOG_CRIT, "could not persist bootcount %d", v);
		return -1;
	}

	syslog(LOG_INFO, "boot %d", v);
	return v;
}

int bootcount_clear(void)
{
	if (bootcount_read() == 0)
		return 0;

	if (write_int(HW_BOOTCOUNT, 0) < 0)
		return -1;

	syslog(LOG_INFO, "bootcount cleared after sustained confirm");
	return 0;
}
