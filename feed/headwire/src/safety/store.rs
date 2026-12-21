//! Generation store, atomic pointer swaps, tarball decoding, and manifest parsing (§6.4).

use std::fs::{self, DirBuilder, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{symlink, DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{bail, Context, Result};
use base64::engine::general_purpose::STANDARD as B64_STANDARD;
use base64::Engine;
use serde::{Deserialize, Serialize};

/// Cap on decoded inline tarball size (design §6.4).
pub const HW_TARBALL_MAX: usize = 512 * 1024;

/// All filesystem paths owned or invoked by `headwire`, rooted at `HW_PREFIX`.
#[derive(Debug, Clone)]
pub struct Paths {
    pub prefix: String,
    pub root: PathBuf,
    pub config_dir: PathBuf,
    pub gen_dir: PathBuf,
    pub running: PathBuf,
    pub lastgood: PathBuf,
    pub candidate: PathBuf,
    pub bootstrap: PathBuf,
    pub bootcount: PathBuf,
    pub cosign_pub: PathBuf,
    pub heads_signed: PathBuf,
    pub rollback_json: PathBuf,
    pub pending: PathBuf,
    pub booted: PathBuf,
    pub apply_tmp: PathBuf,
    pub upgrade_stage_part: PathBuf,
    pub upgrade_stage_final: PathBuf,
    pub apply_bin: PathBuf,
    pub reboot_bin: PathBuf,
    pub sysupgrade_bin: PathBuf,
    pub board_name: PathBuf,
    pub board_json: PathBuf,
    pub openwrt_release: PathBuf,
    pub os_release: PathBuf,
    pub meminfo: PathBuf,
    pub vmstat: PathBuf,
    pub oom_log: PathBuf,
    pub rstp_tc: PathBuf,
    pub bridge_tc: PathBuf,
    pub etc_config_dir: PathBuf,
    pub wireless_config: PathBuf,
    pub ieee80211_dir: PathBuf,
    pub tar_bin: PathBuf,
    pub dmesg_bin: PathBuf,
    pub tailscale_bin: PathBuf,
    pub ip_bin: PathBuf,
    pub ubus_sock: PathBuf,
}

impl Paths {
    /// Resolve `HW_PREFIX` from the runtime environment, falling back to a
    /// compile-time `HW_PREFIX` if set, or empty string on a real WIRE.
    pub fn from_env() -> Self {
        let prefix = std::env::var("HW_PREFIX")
            .ok()
            .or_else(|| option_env!("HW_PREFIX").map(str::to_string))
            .unwrap_or_default();
        Self::new(&prefix)
    }

    pub fn new(prefix: &str) -> Self {
        let p = prefix.trim_end_matches('/').to_string();
        let join = |rel: &str| PathBuf::from(format!("{p}{rel}"));
        Self {
            prefix: p.clone(),
            root: join("/etc/headwire"),
            config_dir: join("/etc/headwire/config"),
            gen_dir: join("/etc/headwire/config/gen"),
            running: join("/etc/headwire/config/running"),
            lastgood: join("/etc/headwire/config/lastgood"),
            candidate: join("/etc/headwire/config/candidate"),
            bootstrap: join("/etc/headwire/config/bootstrap"),
            bootcount: join("/etc/headwire/bootcount"),
            cosign_pub: join("/etc/headwire/cosign.pub"),
            heads_signed: join("/etc/headwire/heads.signed"),
            rollback_json: join("/etc/headwire/rollback.json"),
            pending: join("/var/run/headwire.pending"),
            booted: join("/var/run/headwire.booted"),
            apply_tmp: join("/var/run/headwire-apply.tar.gz"),
            upgrade_stage_part: join("/tmp/headwire-upgrade.bin.part"),
            upgrade_stage_final: join("/tmp/headwire-upgrade.bin"),
            apply_bin: join("/sbin/headwire-apply"),
            reboot_bin: join("/sbin/reboot"),
            sysupgrade_bin: join("/sbin/sysupgrade"),
            board_name: join("/tmp/sysinfo/board_name"),
            board_json: join("/etc/board.json"),
            openwrt_release: join("/etc/openwrt_release"),
            os_release: join("/etc/os-release"),
            meminfo: join("/proc/meminfo"),
            vmstat: join("/proc/vmstat"),
            oom_log: join("/var/run/headwire.oom_log"),
            rstp_tc: join("/var/run/headwire.rstp_tc"),
            bridge_tc: join("/sys/class/net/br-fabric/bridge/topology_change_detected"),
            etc_config_dir: join("/etc/config"),
            wireless_config: join("/etc/config/wireless"),
            ieee80211_dir: join("/sys/class/ieee80211"),
            tar_bin: join("/bin/tar"),
            dmesg_bin: if p.is_empty() {
                PathBuf::from("dmesg")
            } else {
                join("/bin/dmesg")
            },
            tailscale_bin: if p.is_empty() {
                PathBuf::from("tailscale")
            } else {
                join("/usr/bin/tailscale")
            },
            ip_bin: if p.is_empty() {
                PathBuf::from("ip")
            } else {
                join("/sbin/ip")
            },
            ubus_sock: join("/var/run/ubus/ubus.sock"),
        }
    }

    /// True when running under a non-empty `HW_PREFIX` sandbox/test root.
    pub fn is_prefixed(&self) -> bool {
        !self.prefix.is_empty()
    }
}

fn mkdir_p_0700(path: &Path) -> Result<()> {
    match DirBuilder::new().mode(0o700).create(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(e) => {
            eprintln!("headwire: mkdir {}: {e}", path.display());
            Err(e).with_context(|| format!("mkdir {}", path.display()))
        }
    }
}

fn is_generation(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|b| b.is_ascii_digit())
}

/// True if `rel` (a symlink target under `config_dir`) holds a `config/` directory.
fn has_config(paths: &Paths, rel: &str) -> bool {
    let p = paths.config_dir.join(rel).join("config");
    fs::metadata(p).map(|m| m.is_dir()).unwrap_or(false)
}

/// True if `target` is generation `rel` itself or something inside it.
fn within(target: &str, rel: &str) -> bool {
    target == rel
        || target
            .strip_prefix(rel)
            .is_some_and(|rest| rest.starts_with('/'))
}

fn next_generation(paths: &Paths) -> u64 {
    let Ok(entries) = fs::read_dir(&paths.gen_dir) else {
        return 1;
    };
    let mut highest: u64 = 0;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(s) = name.to_str() else {
            continue;
        };
        if !is_generation(s) {
            continue;
        }
        if let Ok(n) = s.parse::<u64>() {
            if n > highest {
                highest = n;
            }
        }
    }
    highest + 1
}

/// Repoint a symlink atomically via `symlink` + `rename(2)`.
pub fn link_set(link: &Path, target: &str) -> Result<()> {
    let tmp = PathBuf::from(format!("{}.tmp", link.display()));
    let _ = fs::remove_file(&tmp);

    if let Err(e) = symlink(target, &tmp) {
        eprintln!("headwire: symlink {} -> {}: {e}", tmp.display(), target);
        return Err(e.into());
    }

    if let Err(e) = fs::rename(&tmp, link) {
        eprintln!(
            "headwire: rename {} -> {}: {e}",
            tmp.display(),
            link.display()
        );
        let _ = fs::remove_file(&tmp);
        return Err(e.into());
    }

    Ok(())
}

/// Read the target of a symlink, returning `None` if absent or unreadable.
pub fn link_target(link: &Path) -> Option<String> {
    fs::read_link(link)
        .ok()
        .and_then(|p| p.into_os_string().into_string().ok())
}

/// Write `data` to `path` with mode 0600, unlinking on error.
pub fn write_file_0600(path: &Path, data: &[u8]) -> Result<()> {
    let mut f = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
        .with_context(|| format!("open {}", path.display()))?;

    if let Err(e) = f.write_all(data) {
        drop(f);
        let _ = fs::remove_file(path);
        return Err(e).with_context(|| format!("write {}", path.display()));
    }
    Ok(())
}

/// Strict RFC 4648 base64 decoder: rejects empty input, whitespace, invalid
/// chars, non-canonical padding, and decoded payloads exceeding `max_bytes`.
pub fn decode_b64_capped(b64: &str, max_bytes: usize, label: &str) -> Result<Vec<u8>> {
    if b64.is_empty() || (b64.len() & 3) != 0 {
        bail!("invalid base64 length");
    }

    let max_out = (b64.len() / 4) * 3;
    let pad = b64
        .as_bytes()
        .iter()
        .rev()
        .take(2)
        .filter(|&&c| c == b'=')
        .count();
    if max_out - pad > max_bytes {
        bail!("{label} exceeds {max_bytes} bytes");
    }

    let decoded = B64_STANDARD
        .decode(b64)
        .with_context(|| format!("invalid base64 in {label}"))?;
    if decoded.len() > max_bytes {
        bail!("{label} exceeds {max_bytes} bytes");
    }
    Ok(decoded)
}

/// Strict RFC 4648 base64 decoder matching `hw_b64_decode` semantics:
/// rejects empty input, whitespace, invalid chars, non-canonical padding,
/// and decoded payloads exceeding `HW_TARBALL_MAX`.
pub fn decode_tarball_b64(b64: &str) -> Result<Vec<u8>> {
    decode_b64_capped(b64, HW_TARBALL_MAX, "tarball_b64")
}

/// Read the top-level positive integer `"generation"` from a rendered `manifest.json` (§6.3).
pub fn manifest_read_generation(path: &Path) -> Option<u64> {
    let bytes = fs::read(path).ok()?;
    let val: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    val.as_object()?
        .get("generation")?
        .as_u64()
        .filter(|&g| g > 0)
}

/// Ensure the generation store directory hierarchy exists.
pub fn store_init(paths: &Paths) -> Result<()> {
    mkdir_p_0700(&paths.root)?;
    mkdir_p_0700(&paths.config_dir)?;
    mkdir_p_0700(&paths.gen_dir)?;
    Ok(())
}

/// §6.4 step 1: unpack a HEAD-rendered tarball into a fresh generation and point `candidate` at it.
pub fn store_stage(paths: &Paths, tarball: &str) -> Result<()> {
    let gen = next_generation(paths);
    let rel = format!("gen/{gen}");
    let dir = paths.gen_dir.join(gen.to_string());

    mkdir_p_0700(&dir)?;

    let status = Command::new(&paths.tar_bin)
        .arg("-xzf")
        .arg(tarball)
        .arg("-C")
        .arg(&dir)
        .status();

    let ok = matches!(status, Ok(s) if s.success());
    if !ok {
        eprintln!("headwire: unpack of {tarball} into generation {gen} failed");
        let _ = fs::remove_dir_all(&dir);
        bail!("unpack failed");
    }

    if let Err(e) = link_set(&paths.candidate, &rel) {
        let _ = fs::remove_dir_all(&dir);
        return Err(e);
    }

    eprintln!("headwire: staged generation {gen}");
    Ok(())
}

/// §6.4 steps 2-3: `lastgood := running`, then `running := candidate`.
pub fn store_commit(paths: &Paths) -> Result<()> {
    let Some(candidate) = link_target(&paths.candidate) else {
        eprintln!("headwire: commit with no candidate staged");
        bail!("no candidate staged");
    };

    // §6.4 step 2. On the very first apply there is no running generation to
    // preserve, so lastgood is the bootstrap config: the one held from an
    // earlier confirm, or else the candidate's own. A generation without one,
    // with nothing held, is refused — applying it would leave a rollback with
    // nowhere to go.
    let running = match link_target(&paths.running).or_else(|| link_target(&paths.bootstrap)) {
        Some(r) => r,
        None => {
            let cand_boot = format!("{candidate}/bootstrap");
            if !has_config(paths, &cand_boot) {
                eprintln!("headwire: refusing {candidate}: no bootstrap config to roll back to");
                bail!("no bootstrap config to roll back to");
            }
            link_set(&paths.bootstrap, &cand_boot)?;
            cand_boot
        }
    };

    link_set(&paths.lastgood, &running)?;
    link_set(&paths.running, &candidate)?;
    let _ = fs::remove_file(&paths.candidate);

    eprintln!("headwire: running is now {candidate}, lastgood {running}");
    Ok(())
}

/// §6.4 step 6, and the >3 boot path: `running := lastgood` and apply.
pub fn store_revert_lastgood(paths: &Paths) -> Result<()> {
    let Some(lastgood) = link_target(&paths.lastgood) else {
        eprintln!("headwire: no lastgood to revert to, falling through to bootstrap");
        return store_revert_bootstrap(paths);
    };

    link_set(&paths.running, &lastgood)?;
    eprintln!("headwire: reverted to lastgood {lastgood}");
    store_apply(paths)
}

/// The >5 boot path: fabric formation and tunnel, nothing else.
pub fn store_revert_bootstrap(paths: &Paths) -> Result<()> {
    let Some(bootstrap) = link_target(&paths.bootstrap) else {
        eprintln!("headwire: no bootstrap config held, nothing to revert to");
        bail!("no bootstrap config held");
    };

    link_set(&paths.running, &bootstrap)?;
    eprintln!("headwire: reverted to bootstrap-only config {bootstrap}");
    store_apply(paths)
}

/// On confirm: hold the running generation's bootstrap subtree, if it has one.
pub fn store_promote_bootstrap(paths: &Paths) {
    let Some(running) = link_target(&paths.running) else {
        return;
    };

    let bootstrap = format!("{running}/bootstrap");
    if !has_config(paths, &bootstrap) {
        return;
    }

    if link_set(&paths.bootstrap, &bootstrap).is_ok() {
        eprintln!("headwire: bootstrap config is now {bootstrap}");
    }
}

/// Copy the current running generation over `/etc/config` and reload services.
pub fn store_apply(paths: &Paths) -> Result<()> {
    let status = Command::new(&paths.apply_bin)
        .status()
        .with_context(|| format!("exec {}", paths.apply_bin.display()))?;

    if !status.success() {
        let code = status.code().unwrap_or(-1);
        eprintln!("headwire: {} exited {code}", paths.apply_bin.display());
        bail!("headwire-apply exited {code}");
    }

    Ok(())
}

/// Drop generations nothing points at. No retention count, so no tunable.
pub fn store_prune(paths: &Paths) {
    let targets: [Option<String>; 4] = [
        link_target(&paths.running),
        link_target(&paths.lastgood),
        link_target(&paths.candidate),
        link_target(&paths.bootstrap),
    ];

    let Ok(entries) = fs::read_dir(&paths.gen_dir) else {
        return;
    };

    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(s) = name.to_str() else {
            continue;
        };
        if !is_generation(s) {
            continue;
        }

        let rel = format!("gen/{s}");
        let referenced = targets
            .iter()
            .any(|t| t.as_deref().is_some_and(|tgt| within(tgt, &rel)));
        if referenced {
            continue;
        }

        eprintln!("headwire: pruning unreferenced generation {s}");
        let _ = fs::remove_dir_all(entry.path());
    }
}

pub fn store_has_candidate(paths: &Paths) -> bool {
    link_target(&paths.candidate).is_some()
}

/// Persistent rollback counter and metadata stored at `<HW_PREFIX>/etc/headwire/rollback.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RollbackRecord {
    #[serde(default)]
    pub count: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_at_epoch_s: Option<u64>,
}

fn now_epoch_s() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Read `<HW_PREFIX>/etc/headwire/rollback.json`, returning default zeros if absent or invalid.
pub fn rollback_read(paths: &Paths) -> RollbackRecord {
    let Ok(bytes) = fs::read(&paths.rollback_json) else {
        return RollbackRecord::default();
    };
    serde_json::from_slice(&bytes).unwrap_or_default()
}

/// Atomically increment and persist `<HW_PREFIX>/etc/headwire/rollback.json`.
pub fn rollback_record(paths: &Paths, reason: &str) -> Result<RollbackRecord> {
    mkdir_p_0700(&paths.root)?;
    let prev = rollback_read(paths);
    let rec = RollbackRecord {
        count: prev.count.saturating_add(1),
        last_reason: Some(reason.to_string()),
        last_at_epoch_s: Some(now_epoch_s()),
    };

    let mut payload = serde_json::to_vec(&rec).context("serialize rollback record")?;
    payload.push(b'\n');

    let tmp = PathBuf::from(format!("{}.tmp", paths.rollback_json.display()));
    let mut f = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)
        .with_context(|| format!("open {}", tmp.display()))?;
    let write_res = f.write_all(&payload).and_then(|()| f.sync_all());
    drop(f);
    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(e).with_context(|| format!("write/fsync {}", tmp.display()));
    }
    if let Err(e) = fs::rename(&tmp, &paths.rollback_json) {
        let _ = fs::remove_file(&tmp);
        return Err(e).with_context(|| {
            format!(
                "rename {} -> {}",
                tmp.display(),
                paths.rollback_json.display()
            )
        });
    }
    Ok(rec)
}

/// Sync filesystems and invoke reboot when a rollback reload itself fails.
pub fn hw_reboot(paths: &Paths, why: &str) {
    eprintln!("headwire: rebooting: {why}");
    unsafe {
        libc::sync();
    }
    let _ = Command::new(&paths.reboot_bin).status();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn make_test_env() -> (tempfile::TempDir, Paths) {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path();
        fs::create_dir_all(p.join("etc/headwire")).unwrap();
        fs::create_dir_all(p.join("var/run")).unwrap();
        fs::create_dir_all(p.join("sbin")).unwrap();
        fs::create_dir_all(p.join("bin")).unwrap();

        let tar_path = Command::new("sh")
            .args(["-c", "command -v tar"])
            .output()
            .unwrap();
        let real_tar = String::from_utf8(tar_path.stdout).unwrap();
        symlink(real_tar.trim(), p.join("bin/tar")).unwrap();

        let cfg = p.join("etc/headwire/config");
        let apply_script = format!(
            "#!/bin/sh\nt=$(readlink \"{cfg}/running\")\n[ ! -e \"{cfg}/$t/config/fail\" ]\n",
            cfg = cfg.display()
        );
        fs::write(p.join("sbin/headwire-apply"), apply_script).unwrap();
        fs::set_permissions(
            p.join("sbin/headwire-apply"),
            fs::Permissions::from_mode(0o755),
        )
        .unwrap();

        let paths = Paths::new(p.to_str().unwrap());
        store_init(&paths).unwrap();
        (dir, paths)
    }

    fn make_tarball(dir: &Path, name: &str, with_bootstrap: bool, gen: Option<u64>) -> String {
        let src = dir.join(format!("src_{name}"));
        fs::create_dir_all(src.join("config")).unwrap();
        fs::write(src.join("config/network"), name).unwrap();
        if with_bootstrap {
            fs::create_dir_all(src.join("bootstrap/config")).unwrap();
            fs::write(src.join("bootstrap/config/network"), format!("{name}-boot")).unwrap();
        }
        if let Some(g) = gen {
            fs::write(
                src.join("manifest.json"),
                format!(r#"{{"generation": {g}, "wire_id": "test"}}"#),
            )
            .unwrap();
        }
        let tb = dir.join(format!("{name}.tar.gz"));
        let status = Command::new("tar")
            .args(["-czf"])
            .arg(&tb)
            .arg("-C")
            .arg(&src)
            .arg(".")
            .status()
            .unwrap();
        assert!(status.success());
        tb.to_str().unwrap().to_string()
    }

    #[test]
    fn store_commit_refuses_fresh_without_bootstrap() {
        let (dir, paths) = make_test_env();
        let tb = make_tarball(dir.path(), "noboot", false, None);
        store_stage(&paths, &tb).unwrap();
        assert!(store_has_candidate(&paths));
        assert!(store_commit(&paths).is_err());
        assert!(link_target(&paths.running).is_none());
    }

    #[test]
    fn store_lifecycle_commit_promote_prune_and_revert() {
        let (dir, paths) = make_test_env();

        let tb_a = make_tarball(dir.path(), "a", true, Some(10));
        store_stage(&paths, &tb_a).unwrap();
        store_commit(&paths).unwrap();
        assert!(!store_has_candidate(&paths));
        assert_eq!(link_target(&paths.running).as_deref(), Some("gen/1"));
        assert_eq!(
            link_target(&paths.lastgood).as_deref(),
            Some("gen/1/bootstrap")
        );
        assert_eq!(
            link_target(&paths.bootstrap).as_deref(),
            Some("gen/1/bootstrap")
        );
        let mpath = paths.config_dir.join("gen/1/manifest.json");
        assert_eq!(manifest_read_generation(&mpath), Some(10));

        let tb_b = make_tarball(dir.path(), "b", true, Some(20));
        store_stage(&paths, &tb_b).unwrap();
        store_commit(&paths).unwrap();
        store_promote_bootstrap(&paths);
        assert_eq!(link_target(&paths.running).as_deref(), Some("gen/2"));
        assert_eq!(link_target(&paths.lastgood).as_deref(), Some("gen/1"));
        assert_eq!(
            link_target(&paths.bootstrap).as_deref(),
            Some("gen/2/bootstrap")
        );

        let tb_c = make_tarball(dir.path(), "c", true, Some(30));
        store_stage(&paths, &tb_c).unwrap();
        store_commit(&paths).unwrap();
        store_promote_bootstrap(&paths);
        store_prune(&paths);
        assert!(!paths.gen_dir.join("1").exists());
        assert!(paths.gen_dir.join("2").exists());
        assert!(paths.gen_dir.join("3").exists());

        store_revert_lastgood(&paths).unwrap();
        assert_eq!(link_target(&paths.running).as_deref(), Some("gen/2"));

        store_revert_bootstrap(&paths).unwrap();
        assert_eq!(
            link_target(&paths.running).as_deref(),
            Some("gen/3/bootstrap")
        );
    }

    #[test]
    fn base64_decode_strict_and_capped() {
        let encoded = B64_STANDARD.encode(b"hello world");
        assert_eq!(decode_tarball_b64(&encoded).unwrap(), b"hello world");

        assert!(decode_tarball_b64("").is_err());
        assert!(decode_tarball_b64("abc").is_err());
        assert!(decode_tarball_b64("not!valid!b64!").is_err());
        assert!(decode_tarball_b64("aGVs bG8=").is_err());

        let big = B64_STANDARD.encode(vec![0u8; HW_TARBALL_MAX + 1]);
        assert!(decode_tarball_b64(&big).is_err());

        let exact = B64_STANDARD.encode(vec![42u8; HW_TARBALL_MAX]);
        assert_eq!(decode_tarball_b64(&exact).unwrap().len(), HW_TARBALL_MAX);
    }

    #[test]
    fn manifest_generation_parsing() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("manifest.json");

        fs::write(&p, r#"{"generation": 42, "wire_id": "w1"}"#).unwrap();
        assert_eq!(manifest_read_generation(&p), Some(42));

        fs::write(&p, r#"{"generation": 0}"#).unwrap();
        assert_eq!(manifest_read_generation(&p), None);

        fs::write(&p, r#"{"nested": {"generation": 7}}"#).unwrap();
        assert_eq!(manifest_read_generation(&p), None);

        fs::write(&p, r#"{"generation": "42"}"#).unwrap();
        assert_eq!(manifest_read_generation(&p), None);
    }

    #[test]
    fn rollback_record_persists_and_increments() {
        let (_dir, paths) = make_test_env();
        let initial = rollback_read(&paths);
        assert_eq!(initial, RollbackRecord::default());

        let r1 = rollback_record(&paths, "confirm_timeout").unwrap();
        assert_eq!(r1.count, 1);
        assert_eq!(r1.last_reason.as_deref(), Some("confirm_timeout"));
        assert!(r1.last_at_epoch_s.is_some());
        assert_eq!(rollback_read(&paths), r1);

        let r2 = rollback_record(&paths, "pending_crash").unwrap();
        assert_eq!(r2.count, 2);
        assert_eq!(r2.last_reason.as_deref(), Some("pending_crash"));
        assert!(r2.last_at_epoch_s >= r1.last_at_epoch_s);
        assert_eq!(rollback_read(&paths), r2);
    }
}
