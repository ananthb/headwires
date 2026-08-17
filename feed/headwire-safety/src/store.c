#define _GNU_SOURCE
#include <dirent.h>
#include <errno.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <syslog.h>
#include <unistd.h>

#include "safety.h"

static int mkdir_p(const char *path)
{
	if (mkdir(path, 0700) == 0 || errno == EEXIST)
		return 0;

	syslog(LOG_ERR, "mkdir %s: %s", path, strerror(errno));
	return -1;
}

static void rm_rf(const char *path)
{
	char *const argv[] = { (char *)"/bin/rm", (char *)"-rf", (char *)path, NULL };

	run(argv);
}

static bool is_generation(const char *name)
{
	if (*name < '0' || *name > '9')
		return false;

	for (const char *p = name; *p; p++) {
		if (*p < '0' || *p > '9')
			return false;
	}

	return true;
}

static int next_generation(void)
{
	struct dirent *e;
	int highest = 0;
	DIR *d;

	d = opendir(HW_GEN_DIR);
	if (!d)
		return 1;

	while ((e = readdir(d))) {
		int n;

		if (!is_generation(e->d_name))
			continue;

		n = atoi(e->d_name);
		if (n > highest)
			highest = n;
	}

	closedir(d);
	return highest + 1;
}

int store_init(void)
{
	if (mkdir_p(HW_ROOT) < 0 || mkdir_p(HW_CONFIG_DIR) < 0 ||
	    mkdir_p(HW_GEN_DIR) < 0)
		return -1;

	return 0;
}

int store_stage(const char *tarball)
{
	char dir[256], rel[64];
	int gen = next_generation();

	if (snprintf(rel, sizeof(rel), "gen/%d", gen) >= (int)sizeof(rel))
		return -1;
	if (snprintf(dir, sizeof(dir), "%s/%d", HW_GEN_DIR, gen) >= (int)sizeof(dir))
		return -1;

	if (mkdir_p(dir) < 0)
		return -1;

	/*
	 * The tarball arrives over an authenticated session from a pinned HEAD
	 * key (§6.1), so this is not the trust boundary. It is still unpacked
	 * into a fresh empty generation rather than over anything live, and
	 * headwire-apply copies out only the filenames it expects — an unpack
	 * that escapes into the generation directory therefore reaches nothing.
	 */
	char *const argv[] = {
		(char *)"/bin/tar", (char *)"-xzf", (char *)tarball,
		(char *)"-C", dir, NULL
	};

	if (run(argv) != 0) {
		syslog(LOG_ERR, "unpack of %s into generation %d failed", tarball, gen);
		rm_rf(dir);
		return -1;
	}

	if (link_set(HW_CANDIDATE, rel) < 0) {
		rm_rf(dir);
		return -1;
	}

	syslog(LOG_INFO, "staged generation %d", gen);
	return 0;
}

int store_commit(void)
{
	char candidate[256], running[256];

	if (link_target(HW_CANDIDATE, candidate, sizeof(candidate)) < 0) {
		syslog(LOG_ERR, "commit with no candidate staged");
		return -1;
	}

	/*
	 * §6.4 step 2. On the very first apply there is no running generation
	 * to preserve, so lastgood points at the bootstrap config — which is
	 * the correct thing to fall back to, and means the rollback path is
	 * never the one discovering that lastgood is missing.
	 */
	if (link_target(HW_RUNNING, running, sizeof(running)) < 0)
		strcpy(running, HW_BOOTSTRAP);

	if (link_set(HW_LASTGOOD, running) < 0)
		return -1;

	/* §6.4 step 3. */
	if (link_set(HW_RUNNING, candidate) < 0)
		return -1;

	unlink(HW_CANDIDATE);
	syslog(LOG_INFO, "running is now %s, lastgood %s", candidate, running);
	return 0;
}

int store_revert_lastgood(void)
{
	char lastgood[256];

	if (link_target(HW_LASTGOOD, lastgood, sizeof(lastgood)) < 0) {
		syslog(LOG_ERR, "no lastgood to revert to, falling through to bootstrap");
		return store_revert_bootstrap();
	}

	if (link_set(HW_RUNNING, lastgood) < 0)
		return -1;

	syslog(LOG_WARNING, "reverted to lastgood %s", lastgood);
	return store_apply();
}

int store_revert_bootstrap(void)
{
	if (link_set(HW_RUNNING, HW_BOOTSTRAP) < 0)
		return -1;

	syslog(LOG_WARNING, "reverted to bootstrap-only config");
	return store_apply();
}

int store_apply(void)
{
	char *const argv[] = { (char *)HW_APPLY, NULL };
	int ret = run(argv);

	if (ret != 0)
		syslog(LOG_ERR, "%s exited %d", HW_APPLY, ret);

	return ret;
}

void store_prune(void)
{
	char running[256], lastgood[256], candidate[256];
	struct dirent *e;
	DIR *d;

	if (link_target(HW_RUNNING, running, sizeof(running)) < 0)
		running[0] = '\0';
	if (link_target(HW_LASTGOOD, lastgood, sizeof(lastgood)) < 0)
		lastgood[0] = '\0';
	if (link_target(HW_CANDIDATE, candidate, sizeof(candidate)) < 0)
		candidate[0] = '\0';

	d = opendir(HW_GEN_DIR);
	if (!d)
		return;

	while ((e = readdir(d))) {
		char rel[64], path[256];

		if (!is_generation(e->d_name))
			continue;

		if (snprintf(rel, sizeof(rel), "gen/%s", e->d_name) >= (int)sizeof(rel))
			continue;

		/*
		 * Nothing points at it, so nothing can roll back to it. There is
		 * no retention count here on purpose: a "keep N generations"
		 * knob would be a tunable nobody can pick a defensible value for
		 * (invariant 5), and reachability answers the question exactly.
		 */
		if (!strcmp(rel, running) || !strcmp(rel, lastgood) ||
		    !strcmp(rel, candidate))
			continue;

		if (snprintf(path, sizeof(path), "%s/%s", HW_GEN_DIR, e->d_name) >= (int)sizeof(path))
			continue;

		syslog(LOG_INFO, "pruning unreferenced generation %s", e->d_name);
		rm_rf(path);
	}

	closedir(d);
}

bool store_has_candidate(void)
{
	char buf[256];

	return link_target(HW_CANDIDATE, buf, sizeof(buf)) == 0;
}
