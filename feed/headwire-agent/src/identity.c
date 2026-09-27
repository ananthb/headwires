#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <string.h>
#include <syslog.h>
#include <unistd.h>
#if defined(__APPLE__)
#include <sys/random.h>
#endif
#if defined(__linux__)
#include <sys/random.h>
#endif

#include <monocypher.h>

#include "agent.h"

/*
 * The device's X25519 static: generated at first boot, never leaves (§3).
 * The private key is written before the public one, atomically, 0600 — a
 * crash between the two regenerates on next start, which is harmless
 * because nothing has been enrolled yet: enrollment is what makes a key
 * matter, and enrollment reads the pub file.
 */

static int read_exact(const char *path, uint8_t *buf, size_t len)
{
	/* One byte of headroom so an overlong file reads as wrong, not truncated. */
	uint8_t tmp[64];
	int fd;
	ssize_t n;

	if (len >= sizeof(tmp))
		return -1;
	fd = open(path, O_RDONLY);
	if (fd < 0)
		return -1;
	n = read(fd, tmp, len + 1);
	close(fd);
	if ((size_t)n != len)
		return -1;
	memcpy(buf, tmp, len);
	return 0;
}

static int write_atomic(const char *path, const uint8_t *buf, size_t len, mode_t mode)
{
	char tmp[512];
	int fd, ret = -1;

	if (snprintf(tmp, sizeof(tmp), "%s.tmp", path) >= (int)sizeof(tmp))
		return -1;

	fd = open(tmp, O_WRONLY | O_CREAT | O_TRUNC, mode);
	if (fd < 0)
		return -1;
	if (write(fd, buf, len) == (ssize_t)len && fsync(fd) == 0)
		ret = 0;
	if (close(fd) != 0)
		ret = -1;
	if (ret == 0 && rename(tmp, path) != 0)
		ret = -1;
	if (ret != 0)
		unlink(tmp);
	return ret;
}

int identity_load_or_create(struct agent *a)
{
	char key_path[512], pub_path[512];

	snprintf(key_path, sizeof(key_path), "%s/identity/static.key", a->state_dir);
	snprintf(pub_path, sizeof(pub_path), "%s/identity/static.pub", a->state_dir);

	if (read_exact(key_path, a->static_priv, 32) != 0) {
		if (getentropy(a->static_priv, 32) != 0) {
			syslog(LOG_CRIT, "no entropy for identity generation: %s", strerror(errno));
			return -1;
		}
		if (write_atomic(key_path, a->static_priv, 32, 0600) != 0) {
			syslog(LOG_CRIT, "cannot persist identity at %s: %s", key_path, strerror(errno));
			return -1;
		}
		syslog(LOG_INFO, "generated device identity");
	}

	crypto_x25519_public_key(a->static_pub, a->static_priv);
	hw_wire_id(a->wire_id, a->static_pub);

	/* The pub file is what adoption tooling reads; rewrite unconditionally
	 * so it can never disagree with the private half. */
	if (write_atomic(pub_path, a->static_pub, 32, 0644) != 0)
		syslog(LOG_WARNING, "could not write %s", pub_path);

	syslog(LOG_INFO, "wire_id %02x%02x%02x%02x%02x%02x",
	       a->wire_id[0], a->wire_id[1], a->wire_id[2],
	       a->wire_id[3], a->wire_id[4], a->wire_id[5]);
	return 0;
}
