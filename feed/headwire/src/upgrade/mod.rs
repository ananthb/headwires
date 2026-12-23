//! Rust `sysupgrade` verification, chunked staging, and trigger control plane (design §8).
//!
//! Exposed on ubus as `headwire.upgrade` with `check`, `flash`, `stage_begin`,
//! `stage_chunk`, `stage_finish`, and `stage_abort` methods.
//! Verifies SHA-256, Sigstore cosign P-384 signature, OpenWrt `fwtool` metadata
//! trailer (`FWx0`), and board compatibility against `/tmp/sysinfo/board_name`
//! before invoking `sysupgrade`.

use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

use anyhow::{bail, Context, Result};
use base64::engine::general_purpose::STANDARD as B64_STANDARD;
use base64::Engine;
use headwire_proto::cosign::{
    verify_cosign_bundle_file, CosignVerified, DEFAULT_COSIGN_PUB_PEM, MAX_COSIGN_BUNDLE_BYTES,
};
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
/// Maximum firmware image size accepted for chunked staging (128 MiB).
pub const MAX_STAGE_SIZE_BYTES: u64 = 128 * 1024 * 1024;
/// Maximum raw decoded chunk size per `stage_chunk` call (256 KiB).
pub const MAX_STAGE_CHUNK_BYTES: usize = 256 * 1024;
/// Upper bound on base64-encoded Sigstore bundle parameter size (~1.34 MiB).
const MAX_COSIGN_BUNDLE_B64_BYTES: usize = (MAX_COSIGN_BUNDLE_BYTES / 3 + 1) * 4;

struct ActiveStage {
    expected_sha256: [u8; 32],
    expected_sha256_hex: String,
    total_size: u64,
    written: u64,
    hasher: Sha256,
    file: File,
    part_path: PathBuf,
    final_path: PathBuf,
}

/// Active on-device chunked firmware staging session held in `headwire`.
#[derive(Default)]
pub struct UpgradeStagingState {
    active: Option<ActiveStage>,
}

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
    ArgSpec {
        name: "bundle_b64",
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
    ArgSpec {
        name: "bundle_b64",
        typ: BlobMsgType::String,
    },
];

const STAGE_BEGIN_ARGS: &[ArgSpec] = &[
    ArgSpec {
        name: "sha256",
        typ: BlobMsgType::String,
    },
    ArgSpec {
        name: "total_size",
        typ: BlobMsgType::Int32,
    },
];

const STAGE_CHUNK_ARGS: &[ArgSpec] = &[
    ArgSpec {
        name: "offset",
        typ: BlobMsgType::Int32,
    },
    ArgSpec {
        name: "data_b64",
        typ: BlobMsgType::String,
    },
];

const STAGE_FINISH_ARGS: &[ArgSpec] = &[ArgSpec {
    name: "bundle_b64",
    typ: BlobMsgType::String,
}];

pub const UPGRADE_METHODS: &[MethodSpec] = &[
    MethodSpec {
        name: "check",
        args: CHECK_ARGS,
    },
    MethodSpec {
        name: "flash",
        args: FLASH_ARGS,
    },
    MethodSpec {
        name: "stage_begin",
        args: STAGE_BEGIN_ARGS,
    },
    MethodSpec {
        name: "stage_chunk",
        args: STAGE_CHUNK_ARGS,
    },
    MethodSpec {
        name: "stage_finish",
        args: STAGE_FINISH_ARGS,
    },
    MethodSpec {
        name: "stage_abort",
        args: &[],
    },
];

fn constant_time_eq_32(a: &[u8; 32], b: &[u8; 32]) -> bool {
    let mut diff: u8 = 0;
    for i in 0..32 {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}

fn parse_sha256_hex(expected_hex: &str) -> Result<([u8; 32], String)> {
    let trimmed = expected_hex.trim();
    if trimmed.len() != 64 {
        bail!("expected sha256 must be 64 hex characters");
    }
    let expected_vec = hex::decode(trimmed).context("expected sha256 is not valid hex")?;
    let mut expected = [0u8; 32];
    expected.copy_from_slice(&expected_vec);
    Ok((expected, trimmed.to_ascii_lowercase()))
}

fn decode_chunk_b64(b64: &str) -> Result<Vec<u8>> {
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
    if max_out - pad > MAX_STAGE_CHUNK_BYTES {
        bail!("chunk exceeds {MAX_STAGE_CHUNK_BYTES} bytes");
    }
    let decoded = B64_STANDARD
        .decode(b64)
        .context("invalid base64 in data_b64")?;
    if decoded.len() > MAX_STAGE_CHUNK_BYTES {
        bail!("chunk exceeds {MAX_STAGE_CHUNK_BYTES} bytes");
    }
    Ok(decoded)
}

/// Stream-hash `path` with SHA-256 and compare in constant time against
/// `expected_hex` (case-insensitive 64-char hex digest).
#[cfg(test)]
pub fn verify_sha256(path: &Path, expected_hex: &str) -> Result<()> {
    let (expected, expected_lower) = parse_sha256_hex(expected_hex)?;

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
            "sha256 mismatch: expected {expected_lower}, got {}",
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

/// Load the cosign P-384 SPKI PEM from `<HW_PREFIX>/etc/headwire/cosign.pub`,
/// falling back to the pinned [`DEFAULT_COSIGN_PUB_PEM`] only when that file does not exist.
pub fn load_cosign_pub_pem(paths: &Paths) -> Result<String> {
    match fs::read_to_string(&paths.cosign_pub) {
        Ok(pem) => Ok(pem),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(DEFAULT_COSIGN_PUB_PEM.to_string()),
        Err(e) => Err(e).with_context(|| format!("read {}", paths.cosign_pub.display())),
    }
}

/// Return the sidecar Sigstore bundle path `<image_path>.sigstore.json`.
pub fn bundle_sidecar_path(image_path: &Path) -> PathBuf {
    let mut os = image_path.as_os_str().to_os_string();
    os.push(".sigstore.json");
    PathBuf::from(os)
}

/// Resolve raw Sigstore bundle JSON bytes from an optional base64 parameter or
/// the sidecar file `<image_path>.sigstore.json`.
pub fn resolve_bundle_bytes(image_path: &Path, bundle_b64: Option<&str>) -> Result<Vec<u8>> {
    if let Some(b64) = bundle_b64 {
        let trimmed = b64.trim();
        if trimmed.is_empty() {
            bail!("missing or invalid cosign signature: empty bundle_b64");
        }
        if trimmed.len() > MAX_COSIGN_BUNDLE_B64_BYTES {
            bail!("missing or invalid cosign signature: bundle_b64 exceeds maximum size");
        }
        let decoded = B64_STANDARD
            .decode(trimmed)
            .context("missing or invalid cosign signature: invalid bundle_b64")?;
        if decoded.is_empty() {
            bail!("missing or invalid cosign signature: decoded bundle is empty");
        }
        return Ok(decoded);
    }

    let sidecar = bundle_sidecar_path(image_path);
    match fs::read(&sidecar) {
        Ok(bytes) if !bytes.is_empty() => Ok(bytes),
        Ok(_) => bail!(
            "missing or invalid cosign signature: empty {}",
            sidecar.display()
        ),
        Err(e) => bail!(
            "missing or invalid cosign signature: read {}: {e}",
            sidecar.display()
        ),
    }
}

fn validate_image_path(path: &Path) -> Result<()> {
    use std::os::unix::ffi::OsStrExt;

    let raw = path.as_os_str().as_bytes();
    if raw.is_empty() {
        bail!("image path must not be empty");
    }
    if raw.starts_with(b"-") {
        bail!("image path must not start with '-'");
    }
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        bail!("image path must not contain '..'");
    }
    let meta = fs::symlink_metadata(path).with_context(|| format!("lstat {}", path.display()))?;
    if !meta.file_type().is_file() {
        bail!("image path {} is not a regular file", path.display());
    }
    Ok(())
}

fn remove_if_symlink(path: &Path) -> std::io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => fs::remove_file(path),
        Ok(_) => Ok(()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

fn open_part_file_nofollow(path: &Path) -> std::io::Result<File> {
    remove_if_symlink(path)?;
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
}

fn write_bundle_sidecar_atomic(image_path: &Path, bundle_bytes: &[u8]) -> Result<PathBuf> {
    let sidecar = bundle_sidecar_path(image_path);
    let mut tmp_os = sidecar.as_os_str().to_os_string();
    tmp_os.push(".part");
    let tmp = PathBuf::from(tmp_os);

    let write_res = (|| -> Result<()> {
        let mut f =
            open_part_file_nofollow(&tmp).with_context(|| format!("open {}", tmp.display()))?;
        f.write_all(bundle_bytes)
            .with_context(|| format!("write {}", tmp.display()))?;
        f.sync_all()
            .with_context(|| format!("sync {}", tmp.display()))?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }

    if let Err(err) = fs::rename(&tmp, &sidecar) {
        let _ = fs::remove_file(&tmp);
        return Err(err)
            .with_context(|| format!("rename {} -> {}", tmp.display(), sidecar.display()));
    }
    Ok(sidecar)
}

fn extract_optional_bundle_b64(
    args: &Map<String, Value>,
) -> std::result::Result<Option<&str>, i32> {
    match args.get("bundle_b64") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.as_str())),
        Some(_) => Err(STATUS_INVALID_ARGUMENT),
    }
}

/// Run the full pre-flash verification pipeline in a single streaming hash pass:
/// Sigstore cosign P-384 signature, SHA-256 digest match, `fwtool` metadata,
/// and board compatibility.
pub fn verify_image_with_cosign(
    paths: &Paths,
    image_path: &Path,
    sha256_hex: &str,
    bundle_b64: Option<&str>,
) -> Result<(String, FwMetadata, CosignVerified)> {
    validate_image_path(image_path)?;
    let (expected_sha256, expected_lower) = parse_sha256_hex(sha256_hex)?;
    let bundle_bytes = resolve_bundle_bytes(image_path, bundle_b64)?;
    let pub_pem = load_cosign_pub_pem(paths)
        .context("missing or invalid cosign signature: failed to load cosign public key")?;
    let verified = verify_cosign_bundle_file(image_path, &bundle_bytes, &pub_pem)
        .context("missing or invalid cosign signature")?;

    let actual_vec = hex::decode(&verified.sha256_hex).context("decode computed sha256 hex")?;
    let mut actual_sha256 = [0u8; 32];
    actual_sha256.copy_from_slice(&actual_vec);
    if !constant_time_eq_32(&actual_sha256, &expected_sha256) {
        bail!(
            "sha256 mismatch: expected {expected_lower}, got {}",
            verified.sha256_hex
        );
    }

    let meta = parse_fwtool_metadata(image_path)?;
    let board = read_board_name(paths)?;
    check_board_compat(&meta, &board)?;
    Ok((board, meta, verified))
}

/// Invoke `<HW_PREFIX>/sbin/sysupgrade` after verifying SHA-256, Sigstore
/// cosign P-384 signature, `fwtool` metadata, and board compatibility.
pub fn run_sysupgrade(
    paths: &Paths,
    confirm_pending: bool,
    image_path: &Path,
    sha256_hex: &str,
    keep_config: bool,
    bundle_b64: Option<&str>,
) -> std::result::Result<(), i32> {
    if confirm_pending {
        eprintln!("headwire: upgrade flash refused, a config confirm is still pending");
        return Err(STATUS_NOT_SUPPORTED);
    }

    if let Err(e) = verify_image_with_cosign(paths, image_path, sha256_hex, bundle_b64) {
        eprintln!("headwire: upgrade verification failed: {e:#}");
        return Err(STATUS_INVALID_ARGUMENT);
    }

    if let Err(e) = validate_image_path(image_path) {
        eprintln!("headwire: upgrade image path rejected before sysupgrade: {e:#}");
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

/// Begin a chunked firmware staging session writing to `<HW_PREFIX>/tmp/headwire-upgrade.bin.part`.
pub fn stage_begin(
    paths: &Paths,
    confirm_pending: bool,
    staging: &mut UpgradeStagingState,
    sha256_hex: &str,
    total_size: u64,
) -> std::result::Result<Map<String, Value>, i32> {
    if confirm_pending {
        eprintln!("headwire: upgrade stage_begin refused, a config confirm is still pending");
        return Err(STATUS_NOT_SUPPORTED);
    }

    let (expected_sha256, expected_sha256_hex) = match parse_sha256_hex(sha256_hex) {
        Ok(pair) => pair,
        Err(e) => {
            eprintln!("headwire: stage_begin invalid sha256: {e:#}");
            return Err(STATUS_INVALID_ARGUMENT);
        }
    };

    if total_size == 0 || total_size > MAX_STAGE_SIZE_BYTES {
        eprintln!("headwire: stage_begin invalid total_size {total_size}");
        return Err(STATUS_INVALID_ARGUMENT);
    }

    // Clear any previous active session before truncating `.part`.
    staging.active = None;

    if let Some(parent) = paths.upgrade_stage_part.parent() {
        if let Err(e) = fs::create_dir_all(parent) {
            eprintln!("headwire: mkdir {} failed: {e}", parent.display());
            return Err(STATUS_UNKNOWN_ERROR);
        }
    }

    let file = match open_part_file_nofollow(&paths.upgrade_stage_part) {
        Ok(f) => f,
        Err(e) => {
            eprintln!(
                "headwire: open {} failed: {e}",
                paths.upgrade_stage_part.display()
            );
            return Err(STATUS_UNKNOWN_ERROR);
        }
    };

    let final_path = paths.upgrade_stage_final.clone();
    let final_str = final_path.to_string_lossy().into_owned();
    staging.active = Some(ActiveStage {
        expected_sha256,
        expected_sha256_hex,
        total_size,
        written: 0,
        hasher: Sha256::new(),
        file,
        part_path: paths.upgrade_stage_part.clone(),
        final_path,
    });

    let mut out = Map::new();
    out.insert("path".to_string(), Value::String(final_str));
    out.insert(
        "max_chunk_bytes".to_string(),
        Value::Number((MAX_STAGE_CHUNK_BYTES as u64).into()),
    );
    Ok(out)
}

/// Append one sequential base64-encoded chunk to the active firmware staging session.
pub fn stage_chunk(
    staging: &mut UpgradeStagingState,
    offset: u64,
    data_b64: &str,
) -> std::result::Result<Map<String, Value>, i32> {
    let Some(active) = staging.active.as_mut() else {
        eprintln!("headwire: stage_chunk with no active staging session");
        return Err(STATUS_INVALID_ARGUMENT);
    };

    if offset != active.written {
        eprintln!(
            "headwire: stage_chunk offset mismatch: expected {}, got {offset}",
            active.written
        );
        return Err(STATUS_INVALID_ARGUMENT);
    }

    let decoded = match decode_chunk_b64(data_b64) {
        Ok(buf) => buf,
        Err(e) => {
            eprintln!("headwire: stage_chunk bad payload: {e:#}");
            return Err(STATUS_INVALID_ARGUMENT);
        }
    };

    let next_written = match active.written.checked_add(decoded.len() as u64) {
        Some(n) if n <= active.total_size => n,
        _ => {
            eprintln!(
                "headwire: stage_chunk exceeds declared total_size {}",
                active.total_size
            );
            return Err(STATUS_INVALID_ARGUMENT);
        }
    };

    if let Err(e) = active.file.write_all(&decoded) {
        eprintln!(
            "headwire: stage_chunk write {} failed: {e}",
            active.part_path.display()
        );
        if let Some(failed) = staging.active.take() {
            drop(failed.file);
            let _ = fs::remove_file(&failed.part_path);
        }
        return Err(STATUS_UNKNOWN_ERROR);
    }

    active.hasher.update(&decoded);
    active.written = next_written;

    let mut out = Map::new();
    out.insert("written".to_string(), Value::Number(active.written.into()));
    Ok(out)
}

/// Finalize the active staging session: verify size, streaming SHA-256,
/// Sigstore cosign P-384 signature, `fwtool` metadata, and board compatibility,
/// then atomically write `<final_path>.sigstore.json` and rename `.part` into place.
pub fn stage_finish(
    paths: &Paths,
    staging: &mut UpgradeStagingState,
    bundle_b64: Option<&str>,
) -> std::result::Result<Map<String, Value>, i32> {
    let Some(active) = staging.active.take() else {
        eprintln!("headwire: stage_finish with no active staging session");
        return Err(STATUS_INVALID_ARGUMENT);
    };

    let ActiveStage {
        expected_sha256,
        expected_sha256_hex,
        total_size,
        written,
        hasher,
        file,
        part_path,
        final_path,
    } = active;

    if written != total_size {
        drop(file);
        let _ = fs::remove_file(&part_path);
        eprintln!("headwire: stage_finish size mismatch: expected {total_size}, got {written}");
        return Err(STATUS_INVALID_ARGUMENT);
    }

    if let Err(e) = file.sync_all() {
        drop(file);
        let _ = fs::remove_file(&part_path);
        eprintln!(
            "headwire: stage_finish sync {} failed: {e}",
            part_path.display()
        );
        return Err(STATUS_UNKNOWN_ERROR);
    }
    drop(file);

    let actual: [u8; 32] = hasher.finalize().into();
    if !constant_time_eq_32(&actual, &expected_sha256) {
        let _ = fs::remove_file(&part_path);
        eprintln!(
            "headwire: stage_finish sha256 mismatch: expected {expected_sha256_hex}, got {}",
            hex::encode(actual)
        );
        return Err(STATUS_INVALID_ARGUMENT);
    }

    let bundle_bytes = match resolve_bundle_bytes(&final_path, bundle_b64) {
        Ok(b) => b,
        Err(e) => {
            let _ = fs::remove_file(&part_path);
            eprintln!("headwire: stage_finish {e:#}");
            return Err(STATUS_INVALID_ARGUMENT);
        }
    };

    let pub_pem = match load_cosign_pub_pem(paths) {
        Ok(pem) => pem,
        Err(e) => {
            let _ = fs::remove_file(&part_path);
            eprintln!("headwire: stage_finish missing or invalid cosign signature: {e:#}");
            return Err(STATUS_INVALID_ARGUMENT);
        }
    };

    let verified = match verify_cosign_bundle_file(&part_path, &bundle_bytes, &pub_pem) {
        Ok(v) => v,
        Err(e) => {
            let _ = fs::remove_file(&part_path);
            eprintln!("headwire: stage_finish missing or invalid cosign signature: {e:#}");
            return Err(STATUS_INVALID_ARGUMENT);
        }
    };

    let (board, meta) = match (|| -> Result<(String, FwMetadata)> {
        let meta = parse_fwtool_metadata(&part_path)?;
        let board = read_board_name(paths)?;
        check_board_compat(&meta, &board)?;
        Ok((board, meta))
    })() {
        Ok(res) => res,
        Err(e) => {
            let _ = fs::remove_file(&part_path);
            eprintln!("headwire: stage_finish image verification failed: {e:#}");
            return Err(STATUS_INVALID_ARGUMENT);
        }
    };

    let sidecar_path = match write_bundle_sidecar_atomic(&final_path, &bundle_bytes) {
        Ok(p) => p,
        Err(e) => {
            let _ = fs::remove_file(&part_path);
            eprintln!("headwire: stage_finish write cosign sidecar failed: {e:#}");
            return Err(STATUS_UNKNOWN_ERROR);
        }
    };

    if let Err(e) = fs::rename(&part_path, &final_path) {
        let _ = fs::remove_file(&part_path);
        let _ = fs::remove_file(&sidecar_path);
        eprintln!(
            "headwire: stage_finish rename {} -> {} failed: {e}",
            part_path.display(),
            final_path.display()
        );
        return Err(STATUS_UNKNOWN_ERROR);
    }

    let mut out = Map::new();
    out.insert(
        "path".to_string(),
        Value::String(final_path.to_string_lossy().into_owned()),
    );
    out.insert("compatible".to_string(), Value::Bool(true));
    out.insert("board".to_string(), Value::String(board));
    out.insert("version".to_string(), Value::String(meta.version_string()));
    out.insert(
        "cosign_digest_alg".to_string(),
        Value::String(verified.digest_alg),
    );
    Ok(out)
}

/// Abort any active staging session and remove `.part` (best-effort).
pub fn stage_abort(paths: &Paths, staging: &mut UpgradeStagingState) -> Map<String, Value> {
    if let Some(active) = staging.active.take() {
        drop(active.file);
        let _ = fs::remove_file(&active.part_path);
    }
    let _ = fs::remove_file(&paths.upgrade_stage_part);
    let mut out = Map::new();
    out.insert("aborted".to_string(), Value::Bool(true));
    out
}

/// Dispatch an incoming ubus invoke for `headwire.upgrade`.
pub fn handle_invoke(
    paths: &Paths,
    confirm_pending: bool,
    staging: &mut UpgradeStagingState,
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
            let bundle_b64 = match extract_optional_bundle_b64(&req.args) {
                Ok(b) => b,
                Err(code) => {
                    conn.reply_status(req, code)?;
                    return Ok(());
                }
            };

            match verify_image_with_cosign(paths, Path::new(path_str), sha256, bundle_b64) {
                Ok((board, meta, verified)) => {
                    let mut out = Map::new();
                    out.insert("compatible".to_string(), Value::Bool(true));
                    out.insert("board".to_string(), Value::String(board));
                    out.insert("version".to_string(), Value::String(meta.version_string()));
                    out.insert(
                        "cosign_digest_alg".to_string(),
                        Value::String(verified.digest_alg),
                    );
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
            let bundle_b64 = match extract_optional_bundle_b64(&req.args) {
                Ok(b) => b,
                Err(code) => {
                    conn.reply_status(req, code)?;
                    return Ok(());
                }
            };

            let status = match run_sysupgrade(
                paths,
                confirm_pending,
                Path::new(path_str),
                sha256,
                keep_config,
                bundle_b64,
            ) {
                Ok(()) => STATUS_OK,
                Err(code) => code,
            };
            conn.reply_status(req, status)?;
        }
        "stage_begin" => {
            let Some(sha256) = req.args.get("sha256").and_then(Value::as_str) else {
                conn.reply_status(req, STATUS_INVALID_ARGUMENT)?;
                return Ok(());
            };
            let Some(total_size) = req.args.get("total_size").and_then(Value::as_u64) else {
                conn.reply_status(req, STATUS_INVALID_ARGUMENT)?;
                return Ok(());
            };
            match stage_begin(paths, confirm_pending, staging, sha256, total_size) {
                Ok(out) => {
                    conn.reply_data(req, &out)?;
                    conn.reply_status(req, STATUS_OK)?;
                }
                Err(code) => {
                    conn.reply_status(req, code)?;
                }
            }
        }
        "stage_chunk" => {
            let Some(offset) = req.args.get("offset").and_then(Value::as_u64) else {
                conn.reply_status(req, STATUS_INVALID_ARGUMENT)?;
                return Ok(());
            };
            let Some(data_b64) = req.args.get("data_b64").and_then(Value::as_str) else {
                conn.reply_status(req, STATUS_INVALID_ARGUMENT)?;
                return Ok(());
            };
            match stage_chunk(staging, offset, data_b64) {
                Ok(out) => {
                    conn.reply_data(req, &out)?;
                    conn.reply_status(req, STATUS_OK)?;
                }
                Err(code) => {
                    conn.reply_status(req, code)?;
                }
            }
        }
        "stage_finish" => {
            let bundle_b64 = match extract_optional_bundle_b64(&req.args) {
                Ok(b) => b,
                Err(code) => {
                    conn.reply_status(req, code)?;
                    return Ok(());
                }
            };
            match stage_finish(paths, staging, bundle_b64) {
                Ok(out) => {
                    conn.reply_data(req, &out)?;
                    conn.reply_status(req, STATUS_OK)?;
                }
                Err(code) => {
                    conn.reply_status(req, code)?;
                }
            }
        }
        "stage_abort" => {
            let out = stage_abort(paths, staging);
            conn.reply_data(req, &out)?;
            conn.reply_status(req, STATUS_OK)?;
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
    use headwire_proto::cosign::{generate_test_cosign_keypair, sign_cosign_bundle};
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

    fn install_test_cosign_key(paths: &Paths) -> headwire_proto::cosign::SigningKey {
        let (sk, pub_pem) = generate_test_cosign_keypair();
        fs::create_dir_all(paths.cosign_pub.parent().unwrap()).unwrap();
        fs::write(&paths.cosign_pub, pub_pem).unwrap();
        sk
    }

    fn sign_fixture(sk: &headwire_proto::cosign::SigningKey, img_path: &Path) -> (String, String) {
        let bytes = fs::read(img_path).unwrap();
        let bundle = sign_cosign_bundle(sk, &bytes).unwrap();
        let b64 = B64_STANDARD.encode(bundle.as_bytes());
        (bundle, b64)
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
        let sk = install_test_cosign_key(&paths);
        let meta_json = r#"{
            "metadata_version": 1,
            "supported_devices": ["glinet,gl-mt3000"],
            "version": {"version": "25.12.5", "revision": "r1"}
        }"#;
        let (img, sha) = build_fake_sysupgrade(p, "fw-sysupgrade.bin", meta_json, true);

        // Missing cosign bundle is refused.
        assert_eq!(
            run_sysupgrade(&paths, false, &img, &sha, true, None),
            Err(STATUS_INVALID_ARGUMENT)
        );
        assert!(!log_file.exists());

        let (bundle, bundle_b64) = sign_fixture(&sk, &img);
        fs::write(bundle_sidecar_path(&img), bundle.as_bytes()).unwrap();

        // Refused when confirm_pending is true.
        assert_eq!(
            run_sysupgrade(&paths, true, &img, &sha, true, None),
            Err(STATUS_NOT_SUPPORTED)
        );
        assert!(!log_file.exists());

        // Succeeds with keep_config = true (no -n) using sidecar.
        run_sysupgrade(&paths, false, &img, &sha, true, None).unwrap();
        // Succeeds with keep_config = false (passes -n) using explicit bundle_b64.
        fs::remove_file(bundle_sidecar_path(&img)).unwrap();
        run_sysupgrade(&paths, false, &img, &sha, false, Some(&bundle_b64)).unwrap();

        let logged = fs::read_to_string(&log_file).unwrap();
        let lines: Vec<&str> = logged.lines().collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0], img.to_str().unwrap());
        assert_eq!(lines[1], format!("-n {}", img.display()));
    }

    #[test]
    fn cosign_enforcement_rejects_missing_tampered_and_wrong_key() {
        let (dir, paths, log_file) = setup_stage_env();
        let sk = install_test_cosign_key(&paths);
        let (other_sk, _) = generate_test_cosign_keypair();
        let meta_json = r#"{
            "metadata_version": 1,
            "supported_devices": ["glinet,gl-mt3000"],
            "version": {"version": "25.12.6"}
        }"#;
        let (img, sha) = build_fake_sysupgrade(dir.path(), "fw.bin", meta_json, true);

        // Missing bundle rejected.
        let err = verify_image_with_cosign(&paths, &img, &sha, None).unwrap_err();
        assert!(format!("{err:#}").contains("missing or invalid cosign signature"));

        // Valid bundle accepted.
        let (_bundle, bundle_b64) = sign_fixture(&sk, &img);
        let (_board, _meta, verified) =
            verify_image_with_cosign(&paths, &img, &sha, Some(&bundle_b64)).unwrap();
        assert_eq!(verified.digest_alg, "SHA2_384");

        // Wrong signing key rejected.
        let (_wrong_bundle, wrong_b64) = sign_fixture(&other_sk, &img);
        let err = verify_image_with_cosign(&paths, &img, &sha, Some(&wrong_b64)).unwrap_err();
        assert!(format!("{err:#}").contains("missing or invalid cosign signature"));

        // Tampered image rejected even if sha256 matches tampered bytes.
        let mut tampered = fs::read(&img).unwrap();
        tampered[0] ^= 0x01;
        let tampered_path = dir.path().join("tampered.bin");
        fs::write(&tampered_path, &tampered).unwrap();
        let tampered_sha = hex::encode(Sha256::digest(&tampered));
        let err =
            verify_image_with_cosign(&paths, &tampered_path, &tampered_sha, Some(&bundle_b64))
                .unwrap_err();
        assert!(format!("{err:#}").contains("missing or invalid cosign signature"));
        assert_eq!(
            run_sysupgrade(
                &paths,
                false,
                &tampered_path,
                &tampered_sha,
                true,
                Some(&bundle_b64)
            ),
            Err(STATUS_INVALID_ARGUMENT)
        );
        assert!(!log_file.exists());
    }

    fn setup_stage_env() -> (tempfile::TempDir, Paths, std::path::PathBuf) {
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
        (dir, paths, log_file)
    }

    #[test]
    fn chunked_stage_verify_and_flash() {
        let (dir, paths, log_file) = setup_stage_env();
        let sk = install_test_cosign_key(&paths);
        let meta_json = r#"{
            "metadata_version": 1,
            "supported_devices": ["glinet,gl-mt3000"],
            "version": {"version": "25.12.6", "revision": "r28000-abcdef"}
        }"#;
        let (src_img, sha) = build_fake_sysupgrade(dir.path(), "src.bin", meta_json, true);
        let (_bundle, bundle_b64) = sign_fixture(&sk, &src_img);
        let bytes = fs::read(&src_img).unwrap();
        let mid = bytes.len() / 2;

        // First confirm stage_finish without a cosign bundle refuses and removes .part.
        let mut unsigned_staging = UpgradeStagingState::default();
        stage_begin(
            &paths,
            false,
            &mut unsigned_staging,
            &sha,
            bytes.len() as u64,
        )
        .unwrap();
        stage_chunk(&mut unsigned_staging, 0, &B64_STANDARD.encode(&bytes)).unwrap();
        assert_eq!(
            stage_finish(&paths, &mut unsigned_staging, None),
            Err(STATUS_INVALID_ARGUMENT)
        );
        assert!(!paths.upgrade_stage_part.exists());
        assert!(!paths.upgrade_stage_final.exists());

        // Now stage with valid bundle_b64 -> writes verified sidecar atomically -> flash succeeds.
        let mut staging = UpgradeStagingState::default();
        let begin = stage_begin(&paths, false, &mut staging, &sha, bytes.len() as u64).unwrap();
        assert_eq!(
            begin["path"],
            paths.upgrade_stage_final.to_string_lossy().into_owned()
        );
        assert_eq!(begin["max_chunk_bytes"], MAX_STAGE_CHUNK_BYTES as u64);

        let c1 = stage_chunk(&mut staging, 0, &B64_STANDARD.encode(&bytes[..mid])).unwrap();
        assert_eq!(c1["written"], mid as u64);

        let c2 = stage_chunk(
            &mut staging,
            mid as u64,
            &B64_STANDARD.encode(&bytes[mid..]),
        )
        .unwrap();
        assert_eq!(c2["written"], bytes.len() as u64);

        let finished = stage_finish(&paths, &mut staging, Some(&bundle_b64)).unwrap();
        assert_eq!(finished["compatible"], true);
        assert_eq!(finished["board"], "glinet,gl-mt3000");
        assert_eq!(finished["version"], "25.12.6 (r28000-abcdef)");
        assert_eq!(finished["cosign_digest_alg"], "SHA2_384");
        assert!(!paths.upgrade_stage_part.exists());
        assert!(paths.upgrade_stage_final.exists());
        assert!(bundle_sidecar_path(&paths.upgrade_stage_final).exists());

        run_sysupgrade(&paths, false, &paths.upgrade_stage_final, &sha, true, None).unwrap();
        let logged = fs::read_to_string(&log_file).unwrap();
        assert_eq!(logged.trim(), paths.upgrade_stage_final.to_str().unwrap());
    }

    #[test]
    fn stage_rejects_out_of_order_offset_and_sha_mismatch_and_confirm_pending() {
        let (dir, paths, _log_file) = setup_stage_env();
        let meta_json = r#"{
            "metadata_version": 1,
            "supported_devices": ["glinet,gl-mt3000"],
            "version": {"version": "25.12.6"}
        }"#;
        let (src_img, sha) = build_fake_sysupgrade(dir.path(), "src.bin", meta_json, false);
        let bytes = fs::read(&src_img).unwrap();

        let mut staging = UpgradeStagingState::default();
        // Confirm pending guard.
        assert_eq!(
            stage_begin(&paths, true, &mut staging, &sha, bytes.len() as u64),
            Err(STATUS_NOT_SUPPORTED)
        );
        // Invalid size / sha256 rejected.
        assert_eq!(
            stage_begin(&paths, false, &mut staging, &sha, 0),
            Err(STATUS_INVALID_ARGUMENT)
        );
        assert_eq!(
            stage_begin(&paths, false, &mut staging, &sha, MAX_STAGE_SIZE_BYTES + 1),
            Err(STATUS_INVALID_ARGUMENT)
        );
        assert_eq!(
            stage_begin(&paths, false, &mut staging, "bad", bytes.len() as u64),
            Err(STATUS_INVALID_ARGUMENT)
        );

        // Out-of-order offset rejected without corrupting session.
        let wrong_sha = "11".repeat(32);
        stage_begin(&paths, false, &mut staging, &wrong_sha, bytes.len() as u64).unwrap();
        assert_eq!(
            stage_chunk(&mut staging, 1, &B64_STANDARD.encode(&bytes)),
            Err(STATUS_INVALID_ARGUMENT)
        );
        stage_chunk(&mut staging, 0, &B64_STANDARD.encode(&bytes)).unwrap();

        // SHA-256 mismatch clears session and removes .part file.
        assert_eq!(
            stage_finish(&paths, &mut staging, None),
            Err(STATUS_INVALID_ARGUMENT)
        );
        assert!(!paths.upgrade_stage_part.exists());
        assert!(!paths.upgrade_stage_final.exists());
        assert_eq!(
            stage_finish(&paths, &mut staging, None),
            Err(STATUS_INVALID_ARGUMENT)
        );
    }

    #[test]
    fn stage_abort_removes_part_and_clears_state() {
        let (_dir, paths, _log_file) = setup_stage_env();
        let sha = "22".repeat(32);
        let mut staging = UpgradeStagingState::default();
        stage_begin(&paths, false, &mut staging, &sha, 100).unwrap();
        stage_chunk(&mut staging, 0, &B64_STANDARD.encode(b"partial")).unwrap();
        assert!(paths.upgrade_stage_part.exists());

        let res = stage_abort(&paths, &mut staging);
        assert_eq!(res["aborted"], true);
        assert!(!paths.upgrade_stage_part.exists());
        assert_eq!(
            stage_chunk(&mut staging, 7, &B64_STANDARD.encode(b"more")),
            Err(STATUS_INVALID_ARGUMENT)
        );
    }

    #[test]
    fn rejects_flag_injection_parent_dir_and_symlinks() {
        use std::os::unix::fs::symlink;

        let (dir, paths, log_file) = setup_stage_env();
        let sk = install_test_cosign_key(&paths);
        let meta_json = r#"{
            "metadata_version": 1,
            "supported_devices": ["glinet,gl-mt3000"],
            "version": {"version": "25.12.7"}
        }"#;
        let (real_img, sha) = build_fake_sysupgrade(dir.path(), "real.bin", meta_json, true);
        let (bundle, bundle_b64) = sign_fixture(&sk, &real_img);

        // Leading '-' path rejected (prevents sysupgrade flag injection).
        let flag_path = Path::new("-n");
        assert!(verify_image_with_cosign(&paths, flag_path, &sha, Some(&bundle_b64)).is_err());
        assert_eq!(
            run_sysupgrade(&paths, false, flag_path, &sha, true, Some(&bundle_b64)),
            Err(STATUS_INVALID_ARGUMENT)
        );

        // '..' path traversal rejected even when resolving to a valid file.
        let sub = dir.path().join("sub");
        fs::create_dir_all(&sub).unwrap();
        let traversal = sub.join("../real.bin");
        assert!(verify_image_with_cosign(&paths, &traversal, &sha, Some(&bundle_b64)).is_err());
        assert_eq!(
            run_sysupgrade(&paths, false, &traversal, &sha, true, Some(&bundle_b64)),
            Err(STATUS_INVALID_ARGUMENT)
        );

        // Symlink image target rejected by both verify_image_with_cosign and run_sysupgrade.
        let link_img = dir.path().join("link.bin");
        symlink(&real_img, &link_img).unwrap();
        fs::write(bundle_sidecar_path(&link_img), bundle.as_bytes()).unwrap();
        assert!(verify_image_with_cosign(&paths, &link_img, &sha, None).is_err());
        assert_eq!(
            run_sysupgrade(&paths, false, &link_img, &sha, true, None),
            Err(STATUS_INVALID_ARGUMENT)
        );
        assert!(!log_file.exists());

        // Pre-existing symlink at stage .part path is unlinked instead of followed.
        let victim = dir.path().join("victim.txt");
        fs::write(&victim, b"do-not-overwrite").unwrap();
        fs::create_dir_all(paths.upgrade_stage_part.parent().unwrap()).unwrap();
        symlink(&victim, &paths.upgrade_stage_part).unwrap();

        let mut staging = UpgradeStagingState::default();
        stage_begin(&paths, false, &mut staging, &sha, 64).unwrap();
        stage_chunk(&mut staging, 0, &B64_STANDARD.encode(b"staged-data")).unwrap();
        assert_eq!(fs::read(&victim).unwrap(), b"do-not-overwrite");
        let part_meta = fs::symlink_metadata(&paths.upgrade_stage_part).unwrap();
        assert!(part_meta.file_type().is_file());
        stage_abort(&paths, &mut staging);

        // Pre-existing symlink at bundle sidecar .part path is unlinked instead of followed.
        let sidecar_tmp =
            PathBuf::from(format!("{}.part", bundle_sidecar_path(&real_img).display()));
        symlink(&victim, &sidecar_tmp).unwrap();
        write_bundle_sidecar_atomic(&real_img, bundle.as_bytes()).unwrap();
        assert_eq!(fs::read(&victim).unwrap(), b"do-not-overwrite");
        assert_eq!(
            fs::read(bundle_sidecar_path(&real_img)).unwrap(),
            bundle.as_bytes()
        );
    }
}
