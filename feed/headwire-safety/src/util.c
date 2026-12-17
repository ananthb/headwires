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

static int b64_val(unsigned char c)
{
	if (c >= 'A' && c <= 'Z')
		return c - 'A';
	if (c >= 'a' && c <= 'z')
		return c - 'a' + 26;
	if (c >= '0' && c <= '9')
		return c - '0' + 52;
	if (c == '+')
		return 62;
	if (c == '/')
		return 63;
	return -1;
}

/* Strict RFC 4648 base64 decoder. Rejects whitespace, bad chars and non-canonical padding. */
ssize_t hw_b64_decode(const char *src, unsigned char *dst, size_t dst_cap)
{
	size_t len = strlen(src);
	size_t out = 0;

	if (len == 0 || (len & 3) != 0)
		return -1;

	for (size_t i = 0; i < len; i += 4) {
		unsigned char c0 = (unsigned char)src[i];
		unsigned char c1 = (unsigned char)src[i + 1];
		unsigned char c2 = (unsigned char)src[i + 2];
		unsigned char c3 = (unsigned char)src[i + 3];
		bool last = (i + 4 == len);
		int v0 = b64_val(c0);
		int v1 = b64_val(c1);

		if (v0 < 0 || v1 < 0)
			return -1;

		if (c2 == '=') {
			if (!last || c3 != '=' || (v1 & 0x0f) != 0)
				return -1;
			if (out + 1 > dst_cap)
				return -1;
			dst[out++] = (unsigned char)((v0 << 2) | (v1 >> 4));
		} else if (c3 == '=') {
			int v2 = b64_val(c2);

			if (!last || v2 < 0 || (v2 & 0x03) != 0)
				return -1;
			if (out + 2 > dst_cap)
				return -1;
			dst[out++] = (unsigned char)((v0 << 2) | (v1 >> 4));
			dst[out++] = (unsigned char)(((v1 & 0x0f) << 4) | (v2 >> 2));
		} else {
			int v2 = b64_val(c2);
			int v3 = b64_val(c3);

			if (v2 < 0 || v3 < 0)
				return -1;
			if (out + 3 > dst_cap)
				return -1;
			dst[out++] = (unsigned char)((v0 << 2) | (v1 >> 4));
			dst[out++] = (unsigned char)(((v1 & 0x0f) << 4) | (v2 >> 2));
			dst[out++] = (unsigned char)(((v2 & 0x03) << 6) | v3);
		}
	}

	return (ssize_t)out;
}

int write_file(const char *path, const void *buf, size_t len)
{
	const unsigned char *p = buf;
	int fd = open(path, O_WRONLY | O_CREAT | O_TRUNC, 0600);

	if (fd < 0) {
		syslog(LOG_ERR, "open %s: %s", path, strerror(errno));
		return -1;
	}

	while (len > 0) {
		ssize_t n = write(fd, p, len);

		if (n < 0) {
			if (errno == EINTR)
				continue;
			syslog(LOG_ERR, "write %s: %s", path, strerror(errno));
			close(fd);
			unlink(path);
			return -1;
		}
		p += (size_t)n;
		len -= (size_t)n;
	}

	if (close(fd) < 0) {
		syslog(LOG_ERR, "close %s: %s", path, strerror(errno));
		unlink(path);
		return -1;
	}

	return 0;
}

static bool is_json_ws(char c)
{
	return c == ' ' || c == '\t' || c == '\r' || c == '\n';
}

/*
 * Read the top-level positive integer "generation" from a rendered
 * manifest.json (§6.3). Avoids pulling json-c into headwire-safety.
 */
int manifest_read_generation(const char *path, uint64_t *out)
{
	char buf[8192];
	size_t total = 0;
	int fd, depth = 0;
	const char *p;

	fd = open(path, O_RDONLY);
	if (fd < 0)
		return -1;

	while (total < sizeof(buf) - 1) {
		ssize_t n = read(fd, buf + total, sizeof(buf) - 1 - total);

		if (n < 0) {
			if (errno == EINTR)
				continue;
			close(fd);
			return -1;
		}
		if (n == 0)
			break;
		total += (size_t)n;
	}
	close(fd);

	buf[total] = '\0';
	p = buf;

	while (*p) {
		if (*p == '{' || *p == '[') {
			depth++;
			p++;
		} else if (*p == '}' || *p == ']') {
			if (depth > 0)
				depth--;
			p++;
		} else if (*p == '"') {
			const char *start = ++p;
			const char *end_str;

			while (*p && *p != '"') {
				if (*p == '\\' && p[1])
					p += 2;
				else
					p++;
			}
			if (*p != '"')
				return -1;
			end_str = p++;

			if (depth == 1 && (size_t)(end_str - start) == 10 &&
			    memcmp(start, "generation", 10) == 0) {
				const char *q = p;

				while (is_json_ws(*q))
					q++;
				if (*q == ':') {
					char *num_end = NULL;
					unsigned long long val;

					q++;
					while (is_json_ws(*q))
						q++;
					if (*q < '0' || *q > '9')
						return -1;
					errno = 0;
					val = strtoull(q, &num_end, 10);
					if (errno != 0 || num_end == q || val == 0)
						return -1;
					if (*num_end != '\0' && *num_end != ',' &&
					    *num_end != '}' && !is_json_ws(*num_end))
						return -1;
					*out = (uint64_t)val;
					return 0;
				}
			}
		} else {
			p++;
		}
	}

	return -1;
}

void hw_reboot(const char *why)
{
	char *const argv[] = { (char *)HW_REBOOT, NULL };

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
