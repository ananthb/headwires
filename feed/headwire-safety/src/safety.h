/*
 * headwire-safety — commit-confirm watchdog and boot counter (design §6.4)
 *
 * This daemon is deliberately self-contained. It does not link headwire-agent,
 * share its process, or read its state; the only thing it accepts from the
 * agent is a one-way `confirm` over ubus, and the only thing it does with the
 * absence of one is roll back. See invariant 2 in CLAUDE.md.
 */

#ifndef HEADWIRE_SAFETY_H
#define HEADWIRE_SAFETY_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <sys/types.h>

/*
 * Every threshold here is from design §6.4. None of them are tunable and none
 * of them were invented; if a new one seems necessary, the spec is missing it
 * and that is a design question, not a coding one.
 */
#define HW_CONFIRM_TIMEOUT_MS	(90 * 1000)	/* commit-confirm window */
#define HW_STABLE_TIMEOUT_MS	(300 * 1000)	/* this much uptime clears bootcount */
#define HW_BOOTCOUNT_LASTGOOD	3		/* above this, revert to lastgood */
#define HW_BOOTCOUNT_BOOTSTRAP	5		/* above this, bootstrap-only */
#define HW_TARBALL_MAX		(512 * 1024)	/* cap on decoded inline tarball */

/*
 * HW_PREFIX is empty on a WIRE. test/safety/run.sh builds with a scratch
 * directory here, so the real binary runs on a dev host against a fake root;
 * every path this daemon touches or executes is under it.
 */
#ifndef HW_PREFIX
#define HW_PREFIX	""
#endif

#define HW_ROOT		HW_PREFIX "/etc/headwire"
#define HW_CONFIG_DIR	HW_ROOT "/config"
#define HW_GEN_DIR	HW_CONFIG_DIR "/gen"
#define HW_RUNNING	HW_CONFIG_DIR "/running"
#define HW_LASTGOOD	HW_CONFIG_DIR "/lastgood"
#define HW_CANDIDATE	HW_CONFIG_DIR "/candidate"
#define HW_BOOTSTRAP	HW_CONFIG_DIR "/bootstrap"
#define HW_BOOTCOUNT	HW_ROOT "/bootcount"
#define HW_VAR_RUN	HW_PREFIX "/var/run"
#define HW_PENDING	HW_VAR_RUN "/headwire.pending"
#define HW_BOOTED	HW_VAR_RUN "/headwire.booted"
#define HW_APPLY_TMP	HW_VAR_RUN "/headwire-apply.tar.gz"
#define HW_APPLY	HW_PREFIX "/sbin/headwire-apply"
#define HW_REBOOT	HW_PREFIX "/sbin/reboot"
#define HW_TAR		HW_PREFIX "/bin/tar"
#define HW_RM		HW_PREFIX "/bin/rm"

/* store.c — the generation store and the atomic pointer swap */

int store_init(void);

/* §6.4 step 1: unpack a HEAD-rendered tarball and point candidate at it. */
int store_stage(const char *tarball);

/* §6.4 steps 2-3: lastgood := running, then running := candidate. */
int store_commit(void);

/* §6.4 step 6, and the >3 boot path: running := lastgood. */
int store_revert_lastgood(void);

/* The >5 boot path: fabric formation and tunnel, nothing else. */
int store_revert_bootstrap(void);

/* On confirm: hold the running generation's bootstrap subtree, if it has one. */
void store_promote_bootstrap(void);

/*
 * Copy the current running generation over /etc/config and reload services.
 * Returns 0 on success. A non-zero return from the reload is what §6.4 means
 * by "reboot if reload fails" — the caller decides, this only reports.
 */
int store_apply(void);

/* Drop generations nothing points at. No retention count, so no tunable. */
void store_prune(void);

bool store_has_candidate(void);

/* bootcount.c — persistent across reboots, so it survives the loop it detects */

int bootcount_read(void);
int bootcount_increment(void);
int bootcount_clear(void);

/* ubus.c — the one-way confirm interface */

struct ubus_context;
int safety_ubus_init(struct ubus_context *ctx);

/* main.c — state owned by the event loop */

void safety_arm_confirm(void);
void safety_disarm_confirm(void);
void safety_note_confirm(void);
bool safety_confirm_pending(void);

/* util.c */

/* fork/exec argv, wait, return exit status. -1 if the child could not run. */
int run(char *const argv[]);
int write_int(const char *path, int v);
int read_int(const char *path, int *out);
int link_set(const char *link, const char *target);
int link_target(const char *link, char *buf, size_t len);
ssize_t hw_b64_decode(const char *src, unsigned char *dst, size_t dst_cap);
int write_file(const char *path, const void *buf, size_t len);
int manifest_read_generation(const char *path, uint64_t *out);
void hw_reboot(const char *why);

#endif /* HEADWIRE_SAFETY_H */
