//! Persistent boot counter and boot-loop recovery (§6.4).

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};

use super::store::{rollback_record, store_revert_bootstrap, store_revert_lastgood, Paths};

/// Above this boot count, revert to `lastgood` (design §6.4).
pub const HW_BOOTCOUNT_LASTGOOD: u32 = 3;
/// Above this boot count, revert to `bootstrap`-only config (design §6.4).
pub const HW_BOOTCOUNT_BOOTSTRAP: u32 = 5;
/// Uptime required before clearing the boot counter (design §6.4).
pub const HW_STABLE_TIMEOUT_MS: i64 = 300 * 1000;

/// Read the persistent boot counter, returning `0` if absent, invalid, or negative.
pub fn bootcount_read(paths: &Paths) -> u32 {
    let Ok(s) = fs::read_to_string(&paths.bootcount) else {
        return 0;
    };
    match s.trim().parse::<i32>() {
        Ok(v) if v >= 0 => v as u32,
        _ => 0,
    }
}

/// Atomically persist the boot counter (write + fsync + rename).
pub fn bootcount_write(paths: &Paths, v: u32) -> Result<()> {
    let tmp = PathBuf::from(format!("{}.tmp", paths.bootcount.display()));
    let content = format!("{v}\n");

    let mut f = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)
        .with_context(|| format!("open {}", tmp.display()))?;

    let write_res = f.write_all(content.as_bytes()).and_then(|()| f.sync_all());
    drop(f);

    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(e).with_context(|| format!("write/fsync {}", tmp.display()));
    }

    if let Err(e) = fs::rename(&tmp, &paths.bootcount) {
        let _ = fs::remove_file(&tmp);
        eprintln!(
            "headwire: rename {} -> {}: {e}",
            tmp.display(),
            paths.bootcount.display()
        );
        return Err(e)
            .with_context(|| format!("rename {} -> {}", tmp.display(), paths.bootcount.display()));
    }

    Ok(())
}

/// Increment and persist the boot counter.
pub fn bootcount_increment(paths: &Paths) -> Result<u32> {
    let v = bootcount_read(paths).saturating_add(1);
    if let Err(e) = bootcount_write(paths, v) {
        eprintln!("headwire: could not persist bootcount {v}: {e}");
        return Err(e);
    }
    eprintln!("headwire: boot {v}");
    Ok(v)
}

/// Clear the boot counter back to `0` after 5 minutes of uptime.
pub fn bootcount_clear(paths: &Paths) -> Result<()> {
    if bootcount_read(paths) == 0 {
        return Ok(());
    }
    bootcount_write(paths, 0)?;
    eprintln!("headwire: bootcount cleared after five minutes up");
    Ok(())
}

/// Read `CLOCK_BOOTTIME` in milliseconds.
pub fn boottime_ms() -> i64 {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    unsafe {
        libc::clock_gettime(libc::CLOCK_BOOTTIME, &mut ts);
    }
    #[allow(clippy::unnecessary_cast)]
    let ms = (ts.tv_sec as i64) * 1000 + (ts.tv_nsec as i64) / 1_000_000;
    ms
}

fn resolve_stable_timeout_ms(paths: &Paths, override_ms: Option<&str>) -> i64 {
    // Allow tests running under HW_PREFIX to override the 5-minute uptime threshold
    // so fresh CI VMs do not skip the immediate clear.
    if paths.root != Path::new("/etc/headwire") {
        if let Some(val) = override_ms {
            if let Ok(ms) = val.parse::<i64>() {
                if ms >= 0 {
                    return ms;
                }
            }
        }
    }
    HW_STABLE_TIMEOUT_MS
}

fn stable_timeout_ms(paths: &Paths) -> i64 {
    resolve_stable_timeout_ms(paths, std::env::var("HW_STABLE_UPTIME_MS").ok().as_deref())
}

/// §6.4 boot-loop recovery: five minutes of uptime clears the counter.
///
/// Returns `Some(deadline)` if a timer must fire later, or `None` if the
/// counter is already zero or was cleared immediately.
pub fn arm_stable(paths: &Paths) -> Option<Instant> {
    if bootcount_read(paths) == 0 {
        return None;
    }

    let up_ms = boottime_ms();
    let left_ms = stable_timeout_ms(paths) - up_ms;

    if left_ms <= 0 {
        let _ = bootcount_clear(paths);
        None
    } else {
        Some(Instant::now() + Duration::from_millis(left_ms as u64))
    }
}

/// Run the startup boot / respawn sequence:
///
/// - If `HW_PENDING` exists, the process died inside a confirm window -> roll back to `lastgood`.
/// - If `HW_BOOTED` is absent, this is the first start after a boot -> create `HW_BOOTED`,
///   increment `bootcount`, and revert to `lastgood` (>3) or `bootstrap` (>5).
pub fn boot_sequence(paths: &Paths) {
    let first_start = !paths.booted.exists();

    if paths.pending.exists() {
        eprintln!("headwire: restarted with a confirm pending, rolling back");
        let _ = fs::remove_file(&paths.pending);
        if let Err(e) = rollback_record(paths, "pending_crash") {
            eprintln!("headwire: failed to record rollback: {e}");
        }
        if store_revert_lastgood(paths).is_err() {
            eprintln!("headwire: lastgood reload failed during restart rollback");
        }
    }

    if !first_start {
        return;
    }

    let _ = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&paths.booted);

    let Ok(count) = bootcount_increment(paths) else {
        return;
    };

    if count > HW_BOOTCOUNT_BOOTSTRAP {
        eprintln!("headwire: boot {count} exceeds {HW_BOOTCOUNT_BOOTSTRAP}, bootstrap-only config");
        if let Err(e) = rollback_record(paths, "bootcount_bootstrap") {
            eprintln!("headwire: failed to record rollback: {e}");
        }
        let _ = store_revert_bootstrap(paths);
    } else if count > HW_BOOTCOUNT_LASTGOOD {
        eprintln!("headwire: boot {count} exceeds {HW_BOOTCOUNT_LASTGOOD}, reverting to lastgood");
        if let Err(e) = rollback_record(paths, "bootcount_lastgood") {
            eprintln!("headwire: failed to record rollback: {e}");
        }
        let _ = store_revert_lastgood(paths);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::safety::store::{link_set, link_target, store_init};
    use std::os::unix::fs::PermissionsExt;

    fn make_boot_env() -> (tempfile::TempDir, Paths) {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path();
        fs::create_dir_all(p.join("etc/headwire/config/gen/1/bootstrap/config")).unwrap();
        fs::create_dir_all(p.join("etc/headwire/config/gen/2/config")).unwrap();
        fs::create_dir_all(p.join("var/run")).unwrap();
        fs::create_dir_all(p.join("sbin")).unwrap();

        fs::write(p.join("sbin/headwire-apply"), "#!/bin/sh\nexit 0\n").unwrap();
        fs::set_permissions(
            p.join("sbin/headwire-apply"),
            fs::Permissions::from_mode(0o755),
        )
        .unwrap();

        let paths = Paths::new(p.to_str().unwrap());
        store_init(&paths).unwrap();
        link_set(&paths.bootstrap, "gen/1/bootstrap").unwrap();
        link_set(&paths.lastgood, "gen/1").unwrap();
        link_set(&paths.running, "gen/2").unwrap();
        (dir, paths)
    }

    #[test]
    fn bootcount_read_write_increment_clear() {
        let (_dir, paths) = make_boot_env();
        assert_eq!(bootcount_read(&paths), 0);

        bootcount_write(&paths, 2).unwrap();
        assert_eq!(bootcount_read(&paths), 2);

        assert_eq!(bootcount_increment(&paths).unwrap(), 3);
        assert_eq!(bootcount_read(&paths), 3);

        bootcount_clear(&paths).unwrap();
        assert_eq!(bootcount_read(&paths), 0);
    }

    #[test]
    fn boot_sequence_pending_rolls_back_and_respawn_does_not_increment() {
        let (_dir, paths) = make_boot_env();

        boot_sequence(&paths);
        assert_eq!(bootcount_read(&paths), 1);
        assert!(paths.booted.exists());
        assert_eq!(link_target(&paths.running).as_deref(), Some("gen/2"));

        fs::write(&paths.pending, b"").unwrap();
        boot_sequence(&paths);
        assert_eq!(bootcount_read(&paths), 1);
        assert!(!paths.pending.exists());
        assert_eq!(link_target(&paths.running).as_deref(), Some("gen/1"));
        let rb = crate::safety::store::rollback_read(&paths);
        assert_eq!(rb.count, 1);
        assert_eq!(rb.last_reason.as_deref(), Some("pending_crash"));
        assert!(rb.last_at_epoch_s.is_some());
    }

    #[test]
    fn boot_sequence_thresholds_lastgood_and_bootstrap() {
        let (_dir, paths) = make_boot_env();

        bootcount_write(&paths, 3).unwrap();
        boot_sequence(&paths);
        assert_eq!(bootcount_read(&paths), 4);
        assert_eq!(link_target(&paths.running).as_deref(), Some("gen/1"));
        let rb1 = crate::safety::store::rollback_read(&paths);
        assert_eq!(rb1.count, 1);
        assert_eq!(rb1.last_reason.as_deref(), Some("bootcount_lastgood"));

        fs::remove_file(&paths.booted).unwrap();
        bootcount_write(&paths, 5).unwrap();
        boot_sequence(&paths);
        assert_eq!(bootcount_read(&paths), 6);
        assert_eq!(
            link_target(&paths.running).as_deref(),
            Some("gen/1/bootstrap")
        );
        let rb2 = crate::safety::store::rollback_read(&paths);
        assert_eq!(rb2.count, 2);
        assert_eq!(rb2.last_reason.as_deref(), Some("bootcount_bootstrap"));
    }

    #[test]
    fn stable_timeout_override_only_applies_under_prefix() {
        let real_paths = Paths::new("");
        assert_eq!(
            resolve_stable_timeout_ms(&real_paths, Some("1")),
            HW_STABLE_TIMEOUT_MS
        );

        let (_dir, test_paths) = make_boot_env();
        assert_eq!(resolve_stable_timeout_ms(&test_paths, Some("1")), 1);
        assert_eq!(
            resolve_stable_timeout_ms(&test_paths, None),
            HW_STABLE_TIMEOUT_MS
        );
        assert_eq!(
            resolve_stable_timeout_ms(&test_paths, Some("-5")),
            HW_STABLE_TIMEOUT_MS
        );
        assert_eq!(
            resolve_stable_timeout_ms(&test_paths, Some("bad")),
            HW_STABLE_TIMEOUT_MS
        );
    }
}
