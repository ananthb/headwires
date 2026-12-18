//! Rust `sysupgrade` verification and trigger control plane (design §8).
//!
//! Exposed on ubus as `headwire.upgrade` with `check` and `flash` methods.
//! Verifies SHA-256, OpenWrt `fwtool` metadata trailer (`FWx0`), and board
//! compatibility against `/tmp/sysinfo/board_name` before invoking `sysupgrade`.

use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::process::Command;

use anyhow::{bail, Context, Result};
use headwire_proto::ubus::{
    ArgSpec, BlobMsgType, InvokeRequest, MethodSpec, UbusConn, STATUS_INVALID_ARGUMENT,
    STATUS_METHOD_NOT_FOUND, STATUS_NOT_SUPPORTED, STATUS_OK, STATUS_UNKNOWN_ERROR,
};
use serde::Deserialize;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use crate::safety::Paths;

/// OpenWrt `fwimage.h`: `#define FWIMAGE_MAGIC 0x46577830` ("FWx0").
pub const FWIMAGE_MAGIC: u32 = 0x4657_7830;
/// `enum fwimage_type`: digital signature block.
#[allow(dead_code)]
pub const FWIMAGE_SIGNATURE: u8 = 0;
/// `enum fwimage_type`: JSON metadata block.
pub const FWIMAGE_INFO: u8 = 1;
/// Size of `struct fwimage_trailer` in bytes.
pub const FWIMAGE_TRAILER_LEN: u64 = 16;
/// Upper bound on JSON metadata payload size.
const MAX_METADATA_BYTES: u64 = 64 * 1024;
/// Maximum stacked trailers to walk backwards from EOF.
const MAX_TRAILERS: usize = 8;

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct FwVersion {
    #[serde(default)]
    pub dist: Option<String>,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub revision: Option<String>,
    #[serde(default)]
    pub target: Option<String>,
    #[serde(default)]
    pub board: Option<String>,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct FwMetadata {
    #[serde(default)]
    pub metadata_version: Option<u32>,
    #[serde(default)]
    pub compat_version: Option<String>,
    #[serde(default)]
    pub supported_devices: Vec<String>,
    #[serde(default)]
    pub version: Option<FwVersion>,
}

impl FwMetadata {
    /// Human-readable version string extracted from `fwtool` metadata.
    pub fn version_string(&self) -> String {
        if let Some(ref v) = self.version {
            match (&v.version, &v.revision) {
                (Some(ver), Some(rev)) if !ver.is_empty() && !rev.is_empty() => {
                    return format!("{ver} ({rev})");
                }
                (Some(ver), _) if !ver.is_empty() => return ver.clone(),
                (_, Some(rev)) if !rev.is_empty() => return rev.clone(),
                _ => {}
            }
        }
        "unknown".to_string()
    }
}

const CHECK_ARGS: &[ArgSpec] = &[
    ArgSpec {
        name: "path",
        typ: BlobMsgType::String,
    },
    ArgSpec {
        name: "sha256",
        typ: BlobMsgType::String,
    },
];

const FLASH_ARGS: &[ArgSpec] = &[
    ArgSpec {
        name: "path",
        typ: BlobMsgType::String,
    },
    ArgSpec {
        name: "sha256",
        typ: BlobMsgType::String,
    },
    ArgSpec {
        name: "keep_config",
        typ: BlobMsgType::BOOL,
    },
];

pub const UPGRADE_METHODS: &[MethodSpec] = &[
    MethodSpec {
        name: "check",
        args: CHECK_ARGS,
    },
    MethodSpec {
        name: "flash",
        args: FLASH_ARGS,
    },
];

fn constant_time_eq_32(a: &[u8; 32], b: &[u8; 32]) -> bool {
    let mut diff: u8 = 0;
    for i in 0..32 {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}

/// Stream-hash `path` with SHA-256 and compare in constant time against
/// `expected_hex` (case-insensitive 64-char hex digest).
pub fn verify_sha256(path: &Path, expected_hex: &str) -> Result<()> {
    let trimmed = expected_hex.trim();
    if trimmed.len() != 64 {
        bail!("expected sha256 must be 64 hex characters");
    }
    let expected_vec = hex::decode(trimmed).context("expected sha256 is not valid hex")?;
    let mut expected = [0u8; 32];
    expected.copy_from_slice(&expected_vec);

    let mut file = File::open(path).with_context(|| format!("open {}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 8192];
    loop {
        let n = file
            .read(&mut buf)
            .with_context(|| format!("read {}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let actual: [u8; 32] = hasher.finalize().into();

    if !constant_time_eq_32(&actual, &expected) {
        bail!(
            "sha256 mismatch: expected {}, got {}",
            trimmed.to_ascii_lowercase(),
            hex::encode(actual)
        );
    }
    Ok(())
}

/// Parse OpenWrt `fwtool` JSON metadata (`FWIMAGE_INFO`) from the trailer
/// chain at the end of a `*-sysupgrade.bin` image.
pub fn parse_fwtool_metadata(path: &Path) -> Result<FwMetadata> {
    let mut file = File::open(path).with_context(|| format!("open {}", path.display()))?;
    let mut end = file
        .metadata()
        .with_context(|| format!("stat {}", path.display()))?
        .len();

    for _ in 0..MAX_TRAILERS {
        if end < FWIMAGE_TRAILER_LEN {
            break;
        }
        file.seek(SeekFrom::Start(end - FWIMAGE_TRAILER_LEN))
            .with_context(|| format!("seek trailer in {}", path.display()))?;

        let mut tr = [0u8; 16];
        file.read_exact(&mut tr)
            .with_context(|| format!("read trailer in {}", path.display()))?;

        let magic = u32::from_be_bytes([tr[0], tr[1], tr[2], tr[3]]);
        if magic != FWIMAGE_MAGIC {
            break;
        }

        let typ = tr[8];
        let total_size = u32::from_be_bytes([tr[12], tr[13], tr[14], tr[15]]) as u64;
        if total_size < FWIMAGE_TRAILER_LEN || total_size > end {
            bail!("corrupt fwtool trailer size {total_size}");
        }

        let payload_len = total_size - FWIMAGE_TRAILER_LEN;
        let block_start = end - total_size;

        if typ == FWIMAGE_INFO {
            if payload_len == 0 || payload_len > MAX_METADATA_BYTES {
                bail!("fwtool metadata length {payload_len} out of bounds");
            }
            file.seek(SeekFrom::Start(block_start))
                .with_context(|| format!("seek metadata in {}", path.display()))?;
            let mut payload = vec![0u8; payload_len as usize];
            file.read_exact(&mut payload)
                .with_context(|| format!("read metadata in {}", path.display()))?;

            // fwtool sometimes NUL-pads metadata; trim trailing NULs.
            while payload.last() == Some(&0) {
                payload.pop();
            }

            let meta: FwMetadata =
                serde_json::from_slice(&payload).context("parse fwtool metadata JSON")?;
            return Ok(meta);
        }

        end = block_start;
    }

    bail!(
        "no fwtool FWIMAGE_INFO metadata trailer found in {}",
        path.display()
    )
}

/// Read the local OpenWrt board name from `<HW_PREFIX>/tmp/sysinfo/board_name`.
pub fn read_board_name(paths: &Paths) -> Result<String> {
    let raw = fs::read_to_string(&paths.board_name)
        .with_context(|| format!("read {}", paths.board_name.display()))?;
    let name = raw.trim().to_string();
    if name.is_empty() {
        bail!("board_name at {} is empty", paths.board_name.display());
    }
    Ok(name)
}

/// Verify that `meta.supported_devices` includes `board_name`.
pub fn check_board_compat(meta: &FwMetadata, board_name: &str) -> Result<()> {
    if meta.supported_devices.iter().any(|d| d == board_name) {
        Ok(())
    } else {
        bail!(
            "board '{board_name}' not in image supported_devices ({:?})",
            meta.supported_devices
        )
    }
}

/// Run the full pre-flash verification pipeline: SHA-256, `fwtool` metadata,
/// and board compatibility.
pub fn verify_image(
    paths: &Paths,
    image_path: &Path,
    sha256_hex: &str,
) -> Result<(String, FwMetadata)> {
    verify_sha256(image_path, sha256_hex)?;
    let meta = parse_fwtool_metadata(image_path)?;
    let board = read_board_name(paths)?;
    check_board_compat(&meta, &board)?;
    Ok((board, meta))
}

/// Invoke `<HW_PREFIX>/sbin/sysupgrade` after verifying the image.
pub fn run_sysupgrade(
    paths: &Paths,
    confirm_pending: bool,
    image_path: &Path,
    sha256_hex: &str,
    keep_config: bool,
) -> std::result::Result<(), i32> {
    if confirm_pending {
        eprintln!("headwire: upgrade flash refused, a config confirm is still pending");
        return Err(STATUS_NOT_SUPPORTED);
    }

    if let Err(e) = verify_image(paths, image_path, sha256_hex) {
        eprintln!("headwire: upgrade verification failed: {e:#}");
        return Err(STATUS_INVALID_ARGUMENT);
    }

    let mut cmd = Command::new(&paths.sysupgrade_bin);
    if !keep_config {
        cmd.arg("-n");
    }
    cmd.arg(image_path);

    let status = match cmd.status() {
        Ok(s) => s,
        Err(e) => {
            eprintln!(
                "headwire: exec {} failed: {e}",
                paths.sysupgrade_bin.display()
            );
            return Err(STATUS_UNKNOWN_ERROR);
        }
    };

    if !status.success() {
        let code = status.code().unwrap_or(-1);
        eprintln!("headwire: {} exited {code}", paths.sysupgrade_bin.display());
        return Err(STATUS_UNKNOWN_ERROR);
    }

    Ok(())
}

/// Dispatch an incoming ubus invoke for `headwire.upgrade`.
pub fn handle_invoke(
    paths: &Paths,
    confirm_pending: bool,
    conn: &mut UbusConn,
    req: &InvokeRequest,
) -> Result<()> {
    match req.method.as_str() {
        "check" => {
            let Some(path_str) = req.args.get("path").and_then(Value::as_str) else {
                conn.reply_status(req, STATUS_INVALID_ARGUMENT)?;
                return Ok(());
            };
            let Some(sha256) = req.args.get("sha256").and_then(Value::as_str) else {
                conn.reply_status(req, STATUS_INVALID_ARGUMENT)?;
                return Ok(());
            };

            match verify_image(paths, Path::new(path_str), sha256) {
                Ok((board, meta)) => {
                    let mut out = Map::new();
                    out.insert("compatible".to_string(), Value::Bool(true));
                    out.insert("board".to_string(), Value::String(board));
                    out.insert("version".to_string(), Value::String(meta.version_string()));
                    conn.reply_data(req, &out)?;
                    conn.reply_status(req, STATUS_OK)?;
                }
                Err(e) => {
                    eprintln!("headwire: upgrade check failed: {e:#}");
                    conn.reply_status(req, STATUS_INVALID_ARGUMENT)?;
                }
            }
        }
        "flash" => {
            let Some(path_str) = req.args.get("path").and_then(Value::as_str) else {
                conn.reply_status(req, STATUS_INVALID_ARGUMENT)?;
                return Ok(());
            };
            let Some(sha256) = req.args.get("sha256").and_then(Value::as_str) else {
                conn.reply_status(req, STATUS_INVALID_ARGUMENT)?;
                return Ok(());
            };
            let keep_config = req
                .args
                .get("keep_config")
                .and_then(Value::as_bool)
                .unwrap_or(true);

            let status = match run_sysupgrade(
                paths,
                confirm_pending,
                Path::new(path_str),
                sha256,
                keep_config,
            ) {
                Ok(()) => STATUS_OK,
                Err(code) => code,
            };
            conn.reply_status(req, status)?;
        }
        _ => {
            conn.reply_status(req, STATUS_METHOD_NOT_FOUND)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn append_trailer(buf: &mut Vec<u8>, typ: u8, payload: &[u8]) {
        buf.extend_from_slice(payload);
        let total_size = (payload.len() as u32) + (FWIMAGE_TRAILER_LEN as u32);
        buf.extend_from_slice(&FWIMAGE_MAGIC.to_be_bytes());
        buf.extend_from_slice(&0u32.to_be_bytes()); // crc32 placeholder
        buf.push(typ);
        buf.extend_from_slice(&[0u8; 3]);
        buf.extend_from_slice(&total_size.to_be_bytes());
    }

    fn build_fake_sysupgrade(
        dir: &Path,
        name: &str,
        json_meta: &str,
        with_sig: bool,
    ) -> (std::path::PathBuf, String) {
        let mut image = b"FAKE-OPENWRT-SQUASHFS-IMAGE-BODY".to_vec();
        append_trailer(&mut image, FWIMAGE_INFO, json_meta.as_bytes());
        if with_sig {
            append_trailer(&mut image, FWIMAGE_SIGNATURE, b"dummy-usign-signature");
        }
        let path = dir.join(name);
        fs::write(&path, &image).unwrap();
        let digest = hex::encode(Sha256::digest(&image));
        (path, digest)
    }

    #[test]
    fn verify_sha256_pass_and_fail() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("img.bin");
        fs::write(&p, b"headwires firmware payload").unwrap();
        let digest = hex::encode(Sha256::digest(b"headwires firmware payload"));

        verify_sha256(&p, &digest).unwrap();
        verify_sha256(&p, &digest.to_ascii_uppercase()).unwrap();

        let wrong = "00".repeat(32);
        assert!(verify_sha256(&p, &wrong).is_err());
        assert!(verify_sha256(&p, "not-hex").is_err());
        assert!(verify_sha256(&p, "abcd").is_err());
    }

    #[test]
    fn parse_fwtool_metadata_standalone_and_signed() {
        let dir = tempfile::tempdir().unwrap();
        let meta_json = r#"{
            "metadata_version": "1.1",
            "compat_version": "1.0",
            "supported_devices": ["glinet,gl-mt3000", "glinet,gl-mt6000"],
            "version": {
                "dist": "OpenWrt",
                "version": "25.12.5",
                "revision": "r28000-abcdef",
                "target": "mediatek/filogic",
                "board": "glinet_gl-mt3000"
            }
        }"#;

        // Note: OpenWrt emits metadata_version as integer 1 in real images; test integer form.
        let real_json = meta_json.replace(r#""1.1""#, "1");

        let (p1, _) = build_fake_sysupgrade(dir.path(), "unsigned.bin", &real_json, false);
        let m1 = parse_fwtool_metadata(&p1).unwrap();
        assert_eq!(m1.metadata_version, Some(1));
        assert_eq!(
            m1.supported_devices,
            vec!["glinet,gl-mt3000", "glinet,gl-mt6000"]
        );
        assert_eq!(m1.version_string(), "25.12.5 (r28000-abcdef)");

        let (p2, _) = build_fake_sysupgrade(dir.path(), "signed.bin", &real_json, true);
        let m2 = parse_fwtool_metadata(&p2).unwrap();
        assert_eq!(m1, m2);

        // Missing trailer fails cleanly.
        let p3 = dir.path().join("plain.bin");
        fs::write(&p3, b"no trailer here at all").unwrap();
        assert!(parse_fwtool_metadata(&p3).is_err());
    }

    #[test]
    fn board_compat_pass_and_fail() {
        let meta = FwMetadata {
            metadata_version: Some(1),
            compat_version: Some("1.0".into()),
            supported_devices: vec!["glinet,gl-mt3000".into()],
            version: None,
        };
        check_board_compat(&meta, "glinet,gl-mt3000").unwrap();
        assert!(check_board_compat(&meta, "openwrt,other-board").is_err());
    }

    #[test]
    fn mock_sysupgrade_invocation_and_confirm_pending_guard() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path();
        fs::create_dir_all(p.join("tmp/sysinfo")).unwrap();
        fs::create_dir_all(p.join("sbin")).unwrap();
        fs::write(p.join("tmp/sysinfo/board_name"), "glinet,gl-mt3000\n").unwrap();

        let log_file = p.join("sysupgrade.log");
        let script = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"{}\"\n",
            log_file.display()
        );
        fs::write(p.join("sbin/sysupgrade"), script).unwrap();
        fs::set_permissions(p.join("sbin/sysupgrade"), fs::Permissions::from_mode(0o755)).unwrap();

        let paths = Paths::new(p.to_str().unwrap());
        let meta_json = r#"{
            "metadata_version": 1,
            "supported_devices": ["glinet,gl-mt3000"],
            "version": {"version": "25.12.5", "revision": "r1"}
        }"#;
        let (img, sha) = build_fake_sysupgrade(p, "fw-sysupgrade.bin", meta_json, true);

        // Refused when confirm_pending is true.
        assert_eq!(
            run_sysupgrade(&paths, true, &img, &sha, true),
            Err(STATUS_NOT_SUPPORTED)
        );
        assert!(!log_file.exists());

        // Succeeds with keep_config = true (no -n).
        run_sysupgrade(&paths, false, &img, &sha, true).unwrap();
        // Succeeds with keep_config = false (passes -n).
        run_sysupgrade(&paths, false, &img, &sha, false).unwrap();

        let logged = fs::read_to_string(&log_file).unwrap();
        let lines: Vec<&str> = logged.lines().collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0], img.to_str().unwrap());
        assert_eq!(lines[1], format!("-n {}", img.display()));
    }
}
