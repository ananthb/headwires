#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <syslog.h>
#include <unistd.h>

#include "safety.h"

int run(char *const argv[])
{
	pid_t pid = fork();
	int status;

	if (pid < 0) {
		syslog(LOG_ERR, "fork failed: %s", strerror(errno));
		return -1;
	}

	if (pid == 0) {
		execv(argv[0], argv);
		_exit(127);
	}

	while (waitpid(pid, &status, 0) < 0) {
		if (errno != EINTR)
			return -1;
	}

	if (!WIFEXITED(status))
		return -1;

	return WEXITSTATUS(status);
}

int write_int(const char *path, int v)
{
	char tmp[256];
	char buf[32];
	int len, fd, ret = -1;

	/*
	 * bootcount is the one piece of state that has to survive a reboot we
	 * did not choose, so it is written whole and renamed into place. A
	 * partially written counter would read as a low number, which is the
	 * one direction that fails unsafely: it would keep a reboot loop going
	 * rather than escaping it.
	 */
	if (snprintf(tmp, sizeof(tmp), "%s.tmp", path) >= (int)sizeof(tmp))
		return -1;

	len = snprintf(buf, sizeof(buf), "%d\n", v);
	if (len < 0 || len >= (int)sizeof(buf))
		return -1;

	fd = open(tmp, O_WRONLY | O_CREAT | O_TRUNC, 0600);
	if (fd < 0) {
		syslog(LOG_ERR, "open %s: %s", tmp, strerror(errno));
		return -1;
	}

	if (write(fd, buf, len) == len && fsync(fd) == 0)
		ret = 0;

	if (close(fd) < 0)
		ret = -1;

	if (ret == 0 && rename(tmp, path) < 0) {
		syslog(LOG_ERR, "rename %s -> %s: %s", tmp, path, strerror(errno));
		ret = -1;
	}

	if (ret < 0)
		unlink(tmp);

	return ret;
}

int read_int(const char *path, int *out)
{
	char buf[32];
	ssize_t n;
	int fd;

	fd = open(path, O_RDONLY);
	if (fd < 0)
		return -1;

	n = read(fd, buf, sizeof(buf) - 1);
	close(fd);

	if (n <= 0)
		return -1;

	buf[n] = '\0';
	*out = (int)strtol(buf, NULL, 10);
	return 0;
}

/*
 * Repoint a symlink atomically. rename(2) over an existing symlink replaces it
 * in one step, so a reader either sees the old generation or the new one and
 * never an absent path. This is what §6.3's "swaps atomically" costs: the
 * documented running/ lastgood/ candidate/ names are symlinks into gen/, not
 * directories that get moved around, because a three-way directory rename has
 * no atomic form and a power cut in the middle of one leaves no config at all.
 */
int link_set(const char *link, const char *target)
{
	char tmp[256];

	if (snprintf(tmp, sizeof(tmp), "%s.tmp", link) >= (int)sizeof(tmp))
		return -1;

	unlink(tmp);

	if (symlink(target, tmp) < 0) {
		syslog(LOG_ERR, "symlink %s -> %s: %s", tmp, target, strerror(errno));
		return -1;
	}

	if (rename(tmp, link) < 0) {
		syslog(LOG_ERR, "rename %s -> %s: %s", tmp, link, strerror(errno));
		unlink(tmp);
		return -1;
	}

	return 0;
}

int link_target(const char *link, char *buf, size_t len)
{
	ssize_t n = readlink(link, buf, len - 1);

	if (n < 0)
		return -1;

	buf[n] = '\0';
	return 0;
}

void hw_reboot(const char *why)
{
	char *const argv[] = { (char *)"/sbin/reboot", NULL };

	/*
	 * Rollbacks are a hard error in §9's observability list, so this is
	 * logged at LOG_CRIT rather than swallowed. sync(2) first: the reason
	 * we are rebooting is that a reload failed, and the bootcount write
	 * that got us here is the state the next boot depends on.
	 */
	syslog(LOG_CRIT, "rebooting: %s", why);
	sync();
	run(argv);
}
