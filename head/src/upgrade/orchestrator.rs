//! Depth-ordered upgrade wave orchestrator with mandatory P-384 cosign verification (design §8).
//!
//! Resolves images for every participating WIRE, verifies every image's P-384
//! Sigstore cosign signature on HEAD *before* staging or flashing any WIRE,
//! executes waves strictly deepest-first (gateway last), and enforces a
//! continuous stability health gate between waves. Any failure halts the run
//! immediately without starting subsequent waves.

use std::collections::{BTreeMap, HashMap};
use std::fs::{self, OpenOptions};
use std::future::Future;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use headwire_proto::cosign::{
    parse_cosign_pub_pem, verify_cosign_bundle_file, DEFAULT_COSIGN_PUB_PEM,
    MAX_COSIGN_BUNDLE_BYTES,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::watch;
use tokio::time::Instant;

use crate::asu::client::path_escape;
use crate::asu::{self, BuildRequest, BuildResult, Cache, Client};

use super::store::{UpgradeRun, UpgradeStore};
use super::waves::{compute_waves, verify_wave_order, WireNode};

/// Default continuous stability window required between upgrade waves (§8).
pub const DEFAULT_HEALTH_GATE_SECS: u64 = 60;
/// Default maximum time to wait for a flashed WIRE to reconnect on the target release.
pub const DEFAULT_RECONNECT_TIMEOUT_SECS: u64 = 300;
/// Chunk size used by callers streaming firmware over `headwire.upgrade` (256 KiB).
pub const STAGE_CHUNK_BYTES: usize = 256 * 1024;

/// Pre-staged local firmware image and its Sigstore cosign bundle sidecar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalUpgradeImage {
    pub path: PathBuf,
    pub sha256: String,
    pub bundle_path: PathBuf,
}

/// Parameters controlling an upgrade run.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpgradeRequest {
    pub target_release: String,
    #[serde(default)]
    pub asu_url: Option<String>,
    #[serde(default)]
    pub packages: Vec<String>,
    #[serde(default)]
    pub cosign_pub_pem: Option<String>,
    #[serde(default)]
    pub health_gate_secs: Option<u64>,
    #[serde(default)]
    pub reconnect_timeout_secs: Option<u64>,
    #[serde(default)]
    pub local_images: BTreeMap<String, LocalUpgradeImage>,
    #[serde(default)]
    pub local_wire_id: Option<String>,
}

/// Point-in-time health snapshot for a WIRE checked during a wave's health gate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireHealth {
    pub connected: bool,
    pub session_seq: u64,
    pub firmware_version: Option<String>,
    pub uplink_finite: bool,
    pub confirm_pending: bool,
}

/// Abstraction over talking to WIREs during an upgrade run.
///
/// Production callers implement `stage_and_flash` by chunking `image_path` into
/// [`STAGE_CHUNK_BYTES`] base64 segments via `stage_begin` -> `stage_chunk` ->
/// `stage_finish(bundle_b64)` -> `flash(path, sha256, keep_config=true)`.
pub trait UpgradeWireOps: Send + Sync {
    fn stage_and_flash(
        &self,
        wire_id: &str,
        image_path: &Path,
        sha256: &str,
        bundle_bytes: &[u8],
    ) -> impl Future<Output = Result<()>> + Send;

    fn check_wire_health(&self, wire_id: &str) -> impl Future<Output = Result<WireHealth>> + Send;

    fn check_cluster_quorum(&self) -> impl Future<Output = Result<()>> + Send {
        async { Ok(()) }
    }

    fn check_head_caught_up(&self, _node_id: u64) -> impl Future<Output = Result<bool>> + Send {
        async { Ok(true) }
    }

    fn step_down_leader(&self) -> impl Future<Output = Result<()>> + Send {
        async { Ok(()) }
    }
}

#[derive(Debug, Clone)]
struct ResolvedImage {
    path: PathBuf,
    sha256: String,
    bundle_bytes: Vec<u8>,
}

#[derive(Debug, Deserialize)]
struct CacheEntryMeta {
    result: BuildResult,
}

/// Returns true when `actual` firmware version matches `target_release`
/// (e.g. `"25.12.6"` matches `"25.12.6"`, `"25.12.6 (r28000-abcdef)"`,
/// `"OpenWrt 25.12.6 (r28000-abcdef)"`, and `"25.12.6-r28000"`, while rejecting
/// `"25.12.60"` and `"25.12.6-rc1"`).
pub fn version_matches(actual: Option<&str>, target_release: &str) -> bool {
    let target = target_release.trim();
    if target.is_empty() {
        return false;
    }
    let Some(actual) = actual.map(str::trim).filter(|s| !s.is_empty()) else {
        return false;
    };
    if actual == target {
        return true;
    }
    if let Some(rest) = actual.strip_prefix(target) {
        return is_version_boundary(rest);
    }
    actual
        .split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | ',' | ';'))
        .any(|tok| tok == target || tok.strip_prefix(target).is_some_and(is_version_boundary))
}

fn is_version_boundary(rest: &str) -> bool {
    let mut chars = rest.chars();
    match chars.next() {
        Some(' ' | '(' | '+' | '_' | ',') => true,
        Some('-') => {
            // Allow OpenWrt revision suffixes like "-r28000", reject pre-release "-rc1".
            matches!(chars.next(), Some('r')) && chars.next().is_some_and(|c| c.is_ascii_digit())
        }
        _ => false,
    }
}

fn sidecar_bundle_path(image_path: &Path) -> PathBuf {
    let mut os = image_path.as_os_str().to_os_string();
    os.push(".sigstore.json");
    PathBuf::from(os)
}

fn write_file_atomic_0600(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut tmp_os = path.as_os_str().to_os_string();
    tmp_os.push(".part");
    let tmp = PathBuf::from(tmp_os);

    let write_res = (|| -> Result<()> {
        let mut opts = OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts
            .open(&tmp)
            .with_context(|| format!("open {}", tmp.display()))?;
        f.write_all(bytes)
            .with_context(|| format!("write {}", tmp.display()))?;
        f.sync_all()
            .with_context(|| format!("sync {}", tmp.display()))?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }

    if let Err(err) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(err).with_context(|| format!("rename {} -> {}", tmp.display(), path.display()));
    }
    Ok(())
}

async fn fetch_or_load_asu_bundle(
    client: &Client,
    cache: &Cache,
    build_req: &BuildRequest,
    image_path: &Path,
    image_name: &str,
) -> Result<Vec<u8>> {
    let sidecar = sidecar_bundle_path(image_path);
    if let Ok(bytes) = fs::read(&sidecar) {
        if !bytes.is_empty() {
            return Ok(bytes);
        }
    }

    let key = asu::cache_key(build_req);
    let meta_path = cache.dir.join(format!("{key}.json"));
    let meta_raw = fs::read(&meta_path)
        .with_context(|| format!("read ASU cache metadata {}", meta_path.display()))?;
    let meta: CacheEntryMeta =
        serde_json::from_slice(&meta_raw).context("parse ASU cache metadata")?;
    if meta.result.bin_dir.is_empty() {
        bail!("ASU build result has no bin_dir for {image_name}");
    }

    let base = client.base_url.trim_end_matches('/');
    let url = format!(
        "{base}/store/{}/{}.sigstore.json",
        path_escape(&meta.result.bin_dir),
        path_escape(image_name)
    );
    let mut resp = client
        .http
        .get(&url)
        .send()
        .await
        .with_context(|| format!("fetch cosign bundle {url}"))?;
    let status = resp.status().as_u16();
    if status != 200 {
        bail!("fetch cosign bundle {url}: HTTP {status}");
    }
    if let Some(len) = resp.content_length() {
        if len > MAX_COSIGN_BUNDLE_BYTES as u64 {
            bail!(
                "cosign bundle from {url} too large: {len} bytes (max {MAX_COSIGN_BUNDLE_BYTES})"
            );
        }
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .with_context(|| format!("read cosign bundle {url}"))?
    {
        if bytes.len().saturating_add(chunk.len()) > MAX_COSIGN_BUNDLE_BYTES {
            bail!("cosign bundle from {url} exceeds max size ({MAX_COSIGN_BUNDLE_BYTES} bytes)");
        }
        bytes.extend_from_slice(&chunk);
    }
    if bytes.is_empty() {
        bail!("empty cosign bundle from {url}");
    }

    write_file_atomic_0600(&sidecar, &bytes)?;
    Ok(bytes)
}

fn validate_local_file_path(path: &Path, label: &str) -> Result<fs::Metadata> {
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        bail!("{label} path {} must not contain '..'", path.display());
    }
    let meta = fs::metadata(path).with_context(|| format!("stat {label} {}", path.display()))?;
    if !meta.is_file() {
        bail!("{label} path {} must be a regular file", path.display());
    }
    Ok(meta)
}

async fn resolve_images(
    cache_dir: &Path,
    nodes: &[WireNode],
    req: &UpgradeRequest,
) -> Result<HashMap<String, ResolvedImage>> {
    let cache = Cache::new(cache_dir);
    let asu_client = req
        .asu_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(Client::new);

    let mut asu_memo: HashMap<(String, String), ResolvedImage> = HashMap::new();
    let mut resolved: HashMap<String, ResolvedImage> = HashMap::with_capacity(nodes.len());

    for node in nodes {
        let local = req
            .local_images
            .get(&node.wire_id)
            .or_else(|| {
                node.profile
                    .as_deref()
                    .and_then(|p| req.local_images.get(p))
            })
            .or_else(|| req.local_images.get("default"));

        let img = if let Some(local_img) = local {
            validate_local_file_path(&local_img.path, "local image")?;
            let bundle_meta =
                validate_local_file_path(&local_img.bundle_path, "local cosign bundle")?;
            if bundle_meta.len() > MAX_COSIGN_BUNDLE_BYTES as u64 {
                bail!(
                    "local cosign bundle {} too large: {} bytes (max {MAX_COSIGN_BUNDLE_BYTES})",
                    local_img.bundle_path.display(),
                    bundle_meta.len()
                );
            }
            let bundle_bytes = fs::read(&local_img.bundle_path).with_context(|| {
                format!(
                    "missing or invalid cosign signature for {}: read {}",
                    node.wire_id,
                    local_img.bundle_path.display()
                )
            })?;
            ResolvedImage {
                path: local_img.path.clone(),
                sha256: local_img.sha256.clone(),
                bundle_bytes,
            }
        } else if let Some(client) = asu_client.as_ref() {
            let target = node
                .target
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| anyhow!("wire {} missing target for ASU build", node.wire_id))?;
            let profile = node
                .profile
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| anyhow!("wire {} missing profile for ASU build", node.wire_id))?;

            let memo_key = (target.to_string(), profile.to_string());
            if let Some(cached) = asu_memo.get(&memo_key) {
                cached.clone()
            } else {
                let build_req = BuildRequest {
                    version: req.target_release.clone(),
                    target: target.to_string(),
                    profile: profile.to_string(),
                    packages: req.packages.clone(),
                };
                let cached = client
                    .build_cached_with_meta(&cache, &build_req)
                    .await
                    .with_context(|| {
                        format!(
                            "build image for {} ({target}/{profile} {})",
                            node.wire_id, req.target_release
                        )
                    })?;
                let bundle_bytes = fetch_or_load_asu_bundle(
                    client,
                    &cache,
                    &build_req,
                    &cached.path,
                    &cached.image.name,
                )
                .await
                .with_context(|| {
                    format!(
                        "missing or invalid cosign signature for {} ({target}/{profile})",
                        node.wire_id
                    )
                })?;
                let img = ResolvedImage {
                    path: cached.path,
                    sha256: cached.image.sha256,
                    bundle_bytes,
                };
                asu_memo.insert(memo_key, img.clone());
                img
            }
        } else {
            bail!(
                "no firmware image configured for wire {} (no local_image match and no asu_url)",
                node.wire_id
            );
        };

        resolved.insert(node.wire_id.clone(), img);
    }

    Ok(resolved)
}

fn verify_all_images(
    nodes: &[WireNode],
    images: &HashMap<String, ResolvedImage>,
    pub_pem: &str,
) -> std::result::Result<(), (Option<String>, String)> {
    if let Err(e) = parse_cosign_pub_pem(pub_pem) {
        return Err((None, format!("missing or invalid cosign public key: {e:#}")));
    }

    let mut verified_cache: HashMap<(PathBuf, String, [u8; 32]), std::result::Result<(), String>> =
        HashMap::new();

    for node in nodes {
        let Some(img) = images.get(&node.wire_id) else {
            return Err((
                Some(node.wire_id.clone()),
                format!("no resolved image for wire {}", node.wire_id),
            ));
        };
        let bundle_hash: [u8; 32] = Sha256::digest(&img.bundle_bytes).into();
        let cache_key = (
            img.path.clone(),
            img.sha256.to_ascii_lowercase(),
            bundle_hash,
        );
        let entry = verified_cache.entry(cache_key).or_insert_with(|| {
            let verified = verify_cosign_bundle_file(&img.path, &img.bundle_bytes, pub_pem)
                .map_err(|e| format!("missing or invalid cosign signature: {e:#}"))?;
            if !verified.sha256_hex.eq_ignore_ascii_case(&img.sha256) {
                return Err(format!(
                    "image sha256 mismatch: expected {}, got {}",
                    img.sha256, verified.sha256_hex
                ));
            }
            Ok(())
        });

        if let Err(reason) = entry {
            return Err((
                Some(node.wire_id.clone()),
                format!(
                    "pre-flight verification failed for {}: {reason}",
                    node.wire_id
                ),
            ));
        }
    }

    Ok(())
}

fn halt_run(
    store: &UpgradeStore,
    run_id: &str,
    current_wave: usize,
    failed_wire: Option<&str>,
    reason: &str,
) -> Result<UpgradeRun> {
    if let Some(wid) = failed_wire {
        store.update_wire_state(run_id, wid, "failed", Some(reason), false, true)?;
    }
    store.update_run_state(run_id, "halted", current_wave, Some(reason), true)?;
    store
        .get_run(run_id)?
        .ok_or_else(|| anyhow!("upgrade run {run_id} disappeared after halting"))
}

fn abort_run(
    store: &UpgradeStore,
    run_id: &str,
    current_wave: usize,
    remaining_wires: &[String],
) -> Result<UpgradeRun> {
    for wid in remaining_wires {
        store.update_wire_state(run_id, wid, "aborted", Some("run aborted"), false, true)?;
    }
    store.update_run_state(run_id, "aborted", current_wave, Some("aborted"), true)?;
    store
        .get_run(run_id)?
        .ok_or_else(|| anyhow!("upgrade run {run_id} disappeared after abort"))
}

fn remaining_wire_ids(waves: &[super::waves::UpgradeWave], start_wave_idx: usize) -> Vec<String> {
    waves[start_wave_idx..]
        .iter()
        .flat_map(|w| w.wire_ids.iter().cloned())
        .collect()
}

/// Runs a complete §8 depth-ordered upgrade using a 1-second health-gate poll interval.
///
/// Invalid wave topology or store errors return `Err`. Runtime upgrade failures
/// (missing/invalid cosign signature, flash failure, health-gate timeout) persist
/// `state = "halted"` with the reason and return `Ok(UpgradeRun)` so callers can
/// inspect the full persisted record directly.
pub async fn execute_upgrade_run<W: UpgradeWireOps>(
    store: &UpgradeStore,
    cache_dir: &Path,
    ops: &W,
    run_id: &str,
    nodes: &[WireNode],
    req: &UpgradeRequest,
    abort_rx: &mut watch::Receiver<bool>,
) -> Result<UpgradeRun> {
    execute_upgrade_run_with_poll(
        store,
        cache_dir,
        ops,
        run_id,
        nodes,
        req,
        abort_rx,
        Duration::from_secs(1),
    )
    .await
}

/// Runs a complete §8 depth-ordered upgrade using a 1-second health-gate poll interval
/// for a run that has already been persisted in `store` via [`UpgradeStore::create_run`].
#[allow(clippy::too_many_arguments)]
pub async fn execute_prepared_upgrade_run<W: UpgradeWireOps>(
    store: &UpgradeStore,
    cache_dir: &Path,
    ops: &W,
    run_id: &str,
    nodes: &[WireNode],
    waves: &[super::waves::UpgradeWave],
    req: &UpgradeRequest,
    abort_rx: &mut watch::Receiver<bool>,
) -> Result<UpgradeRun> {
    execute_prepared_upgrade_run_with_poll(
        store,
        cache_dir,
        ops,
        run_id,
        nodes,
        waves,
        req,
        abort_rx,
        Duration::from_secs(1),
    )
    .await
}

/// Runs a complete §8 depth-ordered upgrade with a configurable health-gate poll interval.
#[allow(clippy::too_many_arguments)]
pub async fn execute_upgrade_run_with_poll<W: UpgradeWireOps>(
    store: &UpgradeStore,
    cache_dir: &Path,
    ops: &W,
    run_id: &str,
    nodes: &[WireNode],
    req: &UpgradeRequest,
    abort_rx: &mut watch::Receiver<bool>,
    poll_interval: Duration,
) -> Result<UpgradeRun> {
    let waves = compute_waves(nodes);
    verify_wave_order(&waves, nodes)?;

    store.create_run(run_id, &req.target_release, &waves, nodes)?;
    execute_prepared_upgrade_run_with_poll(
        store,
        cache_dir,
        ops,
        run_id,
        nodes,
        &waves,
        req,
        abort_rx,
        poll_interval,
    )
    .await
}

/// Runs a complete §8 depth-ordered upgrade with a configurable health-gate poll interval
/// for a run already persisted in `store`.
#[allow(clippy::too_many_arguments)]
pub async fn execute_prepared_upgrade_run_with_poll<W: UpgradeWireOps>(
    store: &UpgradeStore,
    cache_dir: &Path,
    ops: &W,
    run_id: &str,
    nodes: &[WireNode],
    waves: &[super::waves::UpgradeWave],
    req: &UpgradeRequest,
    abort_rx: &mut watch::Receiver<bool>,
    poll_interval: Duration,
) -> Result<UpgradeRun> {
    if waves.is_empty() {
        store.update_run_state(run_id, "completed", 0, None, true)?;
        return store
            .get_run(run_id)?
            .ok_or_else(|| anyhow!("upgrade run {run_id} disappeared"));
    }

    if *abort_rx.borrow() {
        let all = remaining_wire_ids(waves, 0);
        return abort_run(store, run_id, 0, &all);
    }

    // 1. Resolve images for all nodes.
    let images = match resolve_images(cache_dir, nodes, req).await {
        Ok(map) => map,
        Err(e) => {
            let reason = format!("image resolution failed: {e:#}");
            return halt_run(store, run_id, 0, None, &reason);
        }
    };

    // 2. Mandatory P-384 cosign verification on HEAD BEFORE touching any WIRE.
    let pub_pem = req
        .cosign_pub_pem
        .as_deref()
        .unwrap_or(DEFAULT_COSIGN_PUB_PEM);
    if let Err((wire_id, reason)) = verify_all_images(nodes, &images, pub_pem) {
        return halt_run(store, run_id, 0, wire_id.as_deref(), &reason);
    }

    let health_gate = Duration::from_secs(req.health_gate_secs.unwrap_or(DEFAULT_HEALTH_GATE_SECS));
    let reconnect_timeout = Duration::from_secs(
        req.reconnect_timeout_secs
            .unwrap_or(DEFAULT_RECONNECT_TIMEOUT_SECS),
    );
    let poll = if poll_interval.is_zero() {
        Duration::from_millis(1)
    } else {
        poll_interval
    };

    let node_by_id: HashMap<&str, &WireNode> =
        nodes.iter().map(|n| (n.wire_id.as_str(), n)).collect();

    // 3. Execute waves strictly deepest-first, gateway/HEADs last.
    for wave in waves {
        if *abort_rx.borrow() {
            let rem = remaining_wire_ids(waves, wave.wave);
            return abort_run(store, run_id, wave.wave, &rem);
        }

        store.update_run_state(run_id, "running", wave.wave, None, false)?;

        if wave.head_role.is_some() {
            if let Err(e) = ops.check_cluster_quorum().await {
                let reason = format!("cluster quorum pre-flight failed: {e:#}");
                return halt_run(
                    store,
                    run_id,
                    wave.wave,
                    wave.wire_ids.first().map(String::as_str),
                    &reason,
                );
            }
        }

        if wave.head_role.as_deref() == Some("leader") {
            if let Err(e) = ops.step_down_leader().await {
                let reason = format!("leader step-down failed: {e:#}");
                return halt_run(
                    store,
                    run_id,
                    wave.wave,
                    wave.wire_ids.first().map(String::as_str),
                    &reason,
                );
            }
        }

        // Stage & flash every WIRE in this wave.
        for wid in &wave.wire_ids {
            if *abort_rx.borrow() {
                let rem = remaining_wire_ids(waves, wave.wave);
                return abort_run(store, run_id, wave.wave, &rem);
            }

            let img = &images[wid];
            let is_self = req.local_wire_id.as_deref() == Some(wid.as_str());
            if is_self {
                store.update_wire_state(run_id, wid, "self_upgrading", None, true, false)?;
                store.update_run_state(run_id, "self_upgrading", wave.wave, None, false)?;
            } else {
                store.update_wire_state(run_id, wid, "staging", None, true, false)?;
            }

            if let Err(e) = ops
                .stage_and_flash(wid, &img.path, &img.sha256, &img.bundle_bytes)
                .await
            {
                let reason = format!("wave {} wire {wid} stage/flash failed: {e:#}", wave.wave);
                return halt_run(store, run_id, wave.wave, Some(wid), &reason);
            }

            if !is_self {
                store.update_wire_state(run_id, wid, "waiting_health", None, false, false)?;
            }
        }

        // Enforce continuous health gate across the entire wave.
        let wave_start = Instant::now();
        let wave_deadline = wave_start + reconnect_timeout + health_gate;
        let mut stable_since: HashMap<String, Option<Instant>> = wave
            .wire_ids
            .iter()
            .map(|wid| (wid.clone(), None))
            .collect();
        let mut last_seq: HashMap<String, Option<u64>> = wave
            .wire_ids
            .iter()
            .map(|wid| (wid.clone(), None))
            .collect();
        let mut last_unhealthy: HashMap<String, Instant> = wave
            .wire_ids
            .iter()
            .map(|wid| (wid.clone(), wave_start))
            .collect();
        let mut last_reason: HashMap<String, String> = HashMap::new();

        loop {
            if *abort_rx.borrow() {
                let rem = remaining_wire_ids(waves, wave.wave);
                return abort_run(store, run_id, wave.wave, &rem);
            }

            let now = Instant::now();
            let mut all_stable = true;

            for wid in &wave.wire_ids {
                let health_res = ops.check_wire_health(wid).await;
                let (mut healthy, seq_opt, mut reason) = match health_res {
                    Ok(h) if !h.connected => (false, None, "wire disconnected".to_string()),
                    Ok(h)
                        if !version_matches(h.firmware_version.as_deref(), &req.target_release) =>
                    {
                        (
                            false,
                            Some(h.session_seq),
                            format!(
                                "version {:?} does not match target {}",
                                h.firmware_version, req.target_release
                            ),
                        )
                    }
                    Ok(h) if h.confirm_pending => (
                        false,
                        Some(h.session_seq),
                        "config confirm pending".to_string(),
                    ),
                    Ok(h) if !h.uplink_finite => (
                        false,
                        Some(h.session_seq),
                        "uplink not finite/stable".to_string(),
                    ),
                    Ok(h) => (true, Some(h.session_seq), String::new()),
                    Err(e) => (false, None, format!("health check error: {e:#}")),
                };

                if healthy && wave.head_role.as_deref() == Some("follower") {
                    if let Some(nid) = node_by_id.get(wid.as_str()).and_then(|n| n.head_node_id) {
                        if !ops.check_head_caught_up(nid).await.unwrap_or(false) {
                            healthy = false;
                            reason = format!("HEAD node {nid} has not rejoined Raft and caught up");
                        }
                    }
                }

                if healthy {
                    let seq = seq_opt.expect("healthy wire has session_seq");
                    let prev = last_seq.get(wid).copied().flatten();
                    if prev != Some(seq) {
                        // New connection session: restart continuous stability timer.
                        last_seq.insert(wid.clone(), Some(seq));
                        stable_since.insert(wid.clone(), Some(now));
                    } else if stable_since.get(wid).copied().flatten().is_none() {
                        stable_since.insert(wid.clone(), Some(now));
                    }
                    last_reason.remove(wid);
                    let elapsed = stable_since
                        .get(wid)
                        .copied()
                        .flatten()
                        .map(|t| now.saturating_duration_since(t))
                        .unwrap_or(Duration::ZERO);
                    if elapsed < health_gate {
                        all_stable = false;
                    }
                } else {
                    all_stable = false;
                    if stable_since.get(wid).copied().flatten().is_some() {
                        last_unhealthy.insert(wid.clone(), now);
                    }
                    stable_since.insert(wid.clone(), None);
                    last_seq.insert(wid.clone(), seq_opt);
                    last_reason.insert(wid.clone(), reason.clone());

                    let down_for = now.saturating_duration_since(
                        last_unhealthy.get(wid).copied().unwrap_or(wave_start),
                    );
                    if down_for >= reconnect_timeout {
                        let msg = format!(
                            "wave {} health gate failed for {wid}: {reason} (reconnect timeout)",
                            wave.wave
                        );
                        return halt_run(store, run_id, wave.wave, Some(wid), &msg);
                    }
                }
            }

            if all_stable {
                for wid in &wave.wire_ids {
                    store.update_wire_state(run_id, wid, "completed", None, false, true)?;
                }
                break;
            }

            if now >= wave_deadline {
                let (failing_wid, detail) =
                    wave.wire_ids
                        .iter()
                        .find_map(|wid| {
                            let elapsed = stable_since
                                .get(wid)
                                .copied()
                                .flatten()
                                .map(|t| now.saturating_duration_since(t));
                            if elapsed.is_none_or(|e| e < health_gate) {
                                let r = last_reason.get(wid).cloned().unwrap_or_else(|| {
                                    "health gate stability window not met".into()
                                });
                                Some((wid.clone(), r))
                            } else {
                                None
                            }
                        })
                        .unwrap_or_else(|| {
                            (
                                wave.wire_ids[0].clone(),
                                "health gate deadline exceeded".into(),
                            )
                        });
                let msg = format!(
                    "wave {} health gate timed out for {failing_wid}: {detail}",
                    wave.wave
                );
                return halt_run(store, run_id, wave.wave, Some(&failing_wid), &msg);
            }

            let remaining = wave_deadline.saturating_duration_since(now);
            let sleep_for = poll.min(remaining);
            tokio::select! {
                _ = tokio::time::sleep(sleep_for) => {}
                changed = abort_rx.changed() => {
                    if changed.is_ok() && *abort_rx.borrow() {
                        let rem = remaining_wire_ids(waves, wave.wave);
                        return abort_run(store, run_id, wave.wave, &rem);
                    }
                }
            }
        }
    }

    let last_wave = waves.len() - 1;
    store.update_run_state(run_id, "completed", last_wave, None, true)?;
    store
        .get_run(run_id)?
        .ok_or_else(|| anyhow!("upgrade run {run_id} disappeared after completion"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    use headwire_proto::cosign::{generate_test_cosign_keypair, sign_cosign_bundle};

    struct MockWireOps {
        flashed: Mutex<Vec<String>>,
        events: Mutex<Vec<String>>,
        health_script: Mutex<HashMap<String, Vec<Result<WireHealth>>>>,
        default_health: Mutex<HashMap<String, WireHealth>>,
        fail_flash: Mutex<HashMap<String, String>>,
        quorum_error: Mutex<Option<String>>,
        caught_up_script: Mutex<HashMap<u64, Vec<bool>>>,
        default_caught_up: Mutex<HashMap<u64, bool>>,
        step_down_error: Mutex<Option<String>>,
        abort_on_flash: Option<(String, watch::Sender<bool>)>,
    }

    impl MockWireOps {
        fn new() -> Self {
            Self {
                flashed: Mutex::new(Vec::new()),
                events: Mutex::new(Vec::new()),
                health_script: Mutex::new(HashMap::new()),
                default_health: Mutex::new(HashMap::new()),
                fail_flash: Mutex::new(HashMap::new()),
                quorum_error: Mutex::new(None),
                caught_up_script: Mutex::new(HashMap::new()),
                default_caught_up: Mutex::new(HashMap::new()),
                step_down_error: Mutex::new(None),
                abort_on_flash: None,
            }
        }

        fn set_default_health(&self, wire_id: &str, h: WireHealth) {
            self.default_health
                .lock()
                .unwrap()
                .insert(wire_id.to_string(), h);
        }

        fn set_health_sequence(&self, wire_id: &str, seq: Vec<Result<WireHealth>>) {
            self.health_script
                .lock()
                .unwrap()
                .insert(wire_id.to_string(), seq);
        }

        fn set_flash_error(&self, wire_id: &str, msg: &str) {
            self.fail_flash
                .lock()
                .unwrap()
                .insert(wire_id.to_string(), msg.to_string());
        }

        fn set_quorum_error(&self, msg: &str) {
            *self.quorum_error.lock().unwrap() = Some(msg.to_string());
        }

        fn set_caught_up_sequence(&self, node_id: u64, seq: Vec<bool>) {
            self.caught_up_script.lock().unwrap().insert(node_id, seq);
        }

        fn set_default_caught_up(&self, node_id: u64, caught_up: bool) {
            self.default_caught_up
                .lock()
                .unwrap()
                .insert(node_id, caught_up);
        }

        fn set_step_down_error(&self, msg: &str) {
            *self.step_down_error.lock().unwrap() = Some(msg.to_string());
        }

        fn flashed(&self) -> Vec<String> {
            self.flashed.lock().unwrap().clone()
        }

        fn events(&self) -> Vec<String> {
            self.events.lock().unwrap().clone()
        }
    }

    impl UpgradeWireOps for MockWireOps {
        async fn stage_and_flash(
            &self,
            wire_id: &str,
            _image_path: &Path,
            _sha256: &str,
            _bundle_bytes: &[u8],
        ) -> Result<()> {
            if let Some(msg) = self.fail_flash.lock().unwrap().get(wire_id).cloned() {
                bail!("{msg}");
            }
            self.flashed.lock().unwrap().push(wire_id.to_string());
            self.events.lock().unwrap().push(format!("flash:{wire_id}"));
            if let Some((ref target, ref tx)) = self.abort_on_flash {
                if target == wire_id {
                    let _ = tx.send(true);
                }
            }
            Ok(())
        }

        async fn check_wire_health(&self, wire_id: &str) -> Result<WireHealth> {
            let scripted = {
                let mut map = self.health_script.lock().unwrap();
                map.get_mut(wire_id).and_then(|v| {
                    if v.is_empty() {
                        None
                    } else {
                        Some(v.remove(0))
                    }
                })
            };
            if let Some(res) = scripted {
                return res;
            }
            self.default_health
                .lock()
                .unwrap()
                .get(wire_id)
                .cloned()
                .ok_or_else(|| anyhow!("no health configured for {wire_id}"))
        }

        async fn check_cluster_quorum(&self) -> Result<()> {
            self.events.lock().unwrap().push("quorum".to_string());
            if let Some(msg) = self.quorum_error.lock().unwrap().clone() {
                bail!("{msg}");
            }
            Ok(())
        }

        async fn check_head_caught_up(&self, node_id: u64) -> Result<bool> {
            let scripted = {
                let mut map = self.caught_up_script.lock().unwrap();
                map.get_mut(&node_id).and_then(|v| {
                    if v.is_empty() {
                        None
                    } else {
                        Some(v.remove(0))
                    }
                })
            };
            let ok = scripted.unwrap_or_else(|| {
                self.default_caught_up
                    .lock()
                    .unwrap()
                    .get(&node_id)
                    .copied()
                    .unwrap_or(true)
            });
            self.events
                .lock()
                .unwrap()
                .push(format!("caught_up:{node_id}:{ok}"));
            Ok(ok)
        }

        async fn step_down_leader(&self) -> Result<()> {
            self.events.lock().unwrap().push("step_down".to_string());
            if let Some(msg) = self.step_down_error.lock().unwrap().clone() {
                bail!("{msg}");
            }
            Ok(())
        }
    }

    fn healthy(version: &str, seq: u64) -> WireHealth {
        WireHealth {
            connected: true,
            session_seq: seq,
            firmware_version: Some(version.to_string()),
            uplink_finite: true,
            confirm_pending: false,
        }
    }

    fn make_signed_fixture(dir: &Path) -> (LocalUpgradeImage, String) {
        let (sk, pub_pem) = generate_test_cosign_keypair();
        let data = b"signed-openwrt-sysupgrade-image-25.12.6";
        let img_path = dir.join("fw.bin");
        fs::write(&img_path, data).unwrap();
        let sha = hex::encode(Sha256::digest(data));
        let bundle = sign_cosign_bundle(&sk, data).unwrap();
        let bundle_path = dir.join("fw.bin.sigstore.json");
        fs::write(&bundle_path, bundle.as_bytes()).unwrap();
        (
            LocalUpgradeImage {
                path: img_path,
                sha256: sha,
                bundle_path,
            },
            pub_pem,
        )
    }

    fn three_wave_nodes() -> Vec<WireNode> {
        vec![
            WireNode {
                wire_id: "gw".into(),
                parent_id: None,
                is_root: true,
                hop_count: 0,
                target: Some("mediatek/filogic".into()),
                profile: Some("glinet_gl-mt3000".into()),
                current_version: Some("25.12.5".into()),
                head_node_id: None,
                is_head: false,
                is_raft_leader: false,
            },
            WireNode {
                wire_id: "mid".into(),
                parent_id: Some("gw".into()),
                is_root: false,
                hop_count: 1,
                target: Some("mediatek/filogic".into()),
                profile: Some("glinet_gl-mt3000".into()),
                current_version: Some("25.12.5".into()),
                head_node_id: None,
                is_head: false,
                is_raft_leader: false,
            },
            WireNode {
                wire_id: "leaf".into(),
                parent_id: Some("mid".into()),
                is_root: false,
                hop_count: 2,
                target: Some("mediatek/filogic".into()),
                profile: Some("glinet_gl-mt3000".into()),
                current_version: Some("25.12.5".into()),
                head_node_id: None,
                is_head: false,
                is_raft_leader: false,
            },
        ]
    }

    fn three_head_cluster_nodes() -> Vec<WireNode> {
        vec![
            WireNode {
                wire_id: "head-1".into(),
                parent_id: None,
                is_root: true,
                hop_count: 0,
                target: Some("mediatek/filogic".into()),
                profile: Some("glinet_gl-mt3000".into()),
                current_version: Some("25.12.5".into()),
                head_node_id: Some(1),
                is_head: true,
                is_raft_leader: true,
            },
            WireNode {
                wire_id: "head-2".into(),
                parent_id: Some("head-1".into()),
                is_root: false,
                hop_count: 1,
                target: Some("mediatek/filogic".into()),
                profile: Some("glinet_gl-mt3000".into()),
                current_version: Some("25.12.5".into()),
                head_node_id: Some(2),
                is_head: true,
                is_raft_leader: false,
            },
            WireNode {
                wire_id: "head-3".into(),
                parent_id: Some("head-1".into()),
                is_root: false,
                hop_count: 1,
                target: Some("mediatek/filogic".into()),
                profile: Some("glinet_gl-mt3000".into()),
                current_version: Some("25.12.5".into()),
                head_node_id: Some(3),
                is_head: true,
                is_raft_leader: false,
            },
            WireNode {
                wire_id: "leaf-a".into(),
                parent_id: Some("head-2".into()),
                is_root: false,
                hop_count: 2,
                target: Some("mediatek/filogic".into()),
                profile: Some("glinet_gl-mt3000".into()),
                current_version: Some("25.12.5".into()),
                head_node_id: None,
                is_head: false,
                is_raft_leader: false,
            },
            WireNode {
                wire_id: "leaf-b".into(),
                parent_id: Some("head-3".into()),
                is_root: false,
                hop_count: 2,
                target: Some("mediatek/filogic".into()),
                profile: Some("glinet_gl-mt3000".into()),
                current_version: Some("25.12.5".into()),
                head_node_id: None,
                is_head: false,
                is_raft_leader: false,
            },
        ]
    }

    #[test]
    fn version_matches_openwrt_formats() {
        assert!(version_matches(Some("25.12.6"), "25.12.6"));
        assert!(version_matches(Some("25.12.6 (r28000-abcdef)"), "25.12.6"));
        assert!(version_matches(
            Some("OpenWrt 25.12.6 (r28000-abcdef)"),
            "25.12.6"
        ));
        assert!(version_matches(Some("25.12.6-r28000"), "25.12.6"));
        assert!(!version_matches(Some("25.12.60"), "25.12.6"));
        assert!(!version_matches(Some("25.12.6-rc1"), "25.12.6"));
        assert!(!version_matches(Some("25.12.5 (r27999)"), "25.12.6"));
        assert!(!version_matches(None, "25.12.6"));
    }

    #[tokio::test]
    async fn cosign_failure_halts_before_wave_0() {
        let dir = tempfile::tempdir().unwrap();
        let store = UpgradeStore::open(dir.path()).unwrap();
        let (img, _pub_pem) = make_signed_fixture(dir.path());
        let (_other_sk, wrong_pub_pem) = generate_test_cosign_keypair();
        let nodes = three_wave_nodes();

        let mut local_images = BTreeMap::new();
        local_images.insert("default".to_string(), img);
        let req = UpgradeRequest {
            target_release: "25.12.6".into(),
            asu_url: None,
            packages: vec![],
            cosign_pub_pem: Some(wrong_pub_pem),
            health_gate_secs: Some(0),
            reconnect_timeout_secs: Some(2),
            local_images,
            local_wire_id: None,
        };

        let ops = MockWireOps::new();
        let (_tx, mut rx) = watch::channel(false);
        let run = execute_upgrade_run_with_poll(
            &store,
            &dir.path().join("cache"),
            &ops,
            "run-bad-cosign",
            &nodes,
            &req,
            &mut rx,
            Duration::from_millis(10),
        )
        .await
        .unwrap();

        assert_eq!(run.state, "halted");
        assert!(run
            .error
            .as_deref()
            .unwrap()
            .contains("missing or invalid cosign signature"));
        assert!(ops.flashed().is_empty());
    }

    #[tokio::test]
    async fn three_wave_deepest_first_run_with_self_upgrading_gateway() {
        let dir = tempfile::tempdir().unwrap();
        let store = UpgradeStore::open(dir.path()).unwrap();
        let (img, pub_pem) = make_signed_fixture(dir.path());
        let nodes = three_wave_nodes();

        let mut local_images = BTreeMap::new();
        local_images.insert("default".to_string(), img);
        let req = UpgradeRequest {
            target_release: "25.12.6".into(),
            asu_url: None,
            packages: vec![],
            cosign_pub_pem: Some(pub_pem),
            health_gate_secs: Some(0),
            reconnect_timeout_secs: Some(2),
            local_images,
            local_wire_id: Some("gw".into()),
        };

        let ops = MockWireOps::new();
        ops.set_default_health("leaf", healthy("25.12.6 (r28123-abc)", 10));
        ops.set_default_health("mid", healthy("25.12.6 (r28123-abc)", 11));
        ops.set_default_health("gw", healthy("25.12.6 (r28123-abc)", 12));

        let (_tx, mut rx) = watch::channel(false);
        let run = execute_upgrade_run_with_poll(
            &store,
            &dir.path().join("cache"),
            &ops,
            "run-ok",
            &nodes,
            &req,
            &mut rx,
            Duration::from_millis(10),
        )
        .await
        .unwrap();

        assert_eq!(run.state, "completed");
        assert_eq!(ops.flashed(), vec!["leaf", "mid", "gw"]);
        assert!(run.wires.iter().all(|w| w.state == "completed"));
    }

    #[tokio::test]
    async fn failure_in_wave_0_halts_before_wave_1() {
        let dir = tempfile::tempdir().unwrap();
        let store = UpgradeStore::open(dir.path()).unwrap();
        let (img, pub_pem) = make_signed_fixture(dir.path());
        let nodes = three_wave_nodes();

        let mut local_images = BTreeMap::new();
        local_images.insert("default".to_string(), img);
        let req = UpgradeRequest {
            target_release: "25.12.6".into(),
            asu_url: None,
            packages: vec![],
            cosign_pub_pem: Some(pub_pem),
            health_gate_secs: Some(0),
            reconnect_timeout_secs: Some(2),
            local_images,
            local_wire_id: None,
        };

        let ops = MockWireOps::new();
        ops.set_flash_error("leaf", "sysupgrade rejected image");
        ops.set_default_health("mid", healthy("25.12.6", 2));
        ops.set_default_health("gw", healthy("25.12.6", 3));

        let (_tx, mut rx) = watch::channel(false);
        let run = execute_upgrade_run_with_poll(
            &store,
            &dir.path().join("cache"),
            &ops,
            "run-fail-w0",
            &nodes,
            &req,
            &mut rx,
            Duration::from_millis(10),
        )
        .await
        .unwrap();

        assert_eq!(run.state, "halted");
        assert_eq!(run.current_wave, 0);
        assert!(ops.flashed().is_empty());
        let leaf = run.wires.iter().find(|w| w.wire_id == "leaf").unwrap();
        let mid = run.wires.iter().find(|w| w.wire_id == "mid").unwrap();
        assert_eq!(leaf.state, "failed");
        assert_eq!(mid.state, "pending");
    }

    #[tokio::test]
    async fn uplink_drop_resets_health_gate_timer() {
        let dir = tempfile::tempdir().unwrap();
        let store = UpgradeStore::open(dir.path()).unwrap();
        let (img, pub_pem) = make_signed_fixture(dir.path());
        let nodes = vec![WireNode {
            wire_id: "gw".into(),
            parent_id: None,
            is_root: true,
            hop_count: 0,
            target: Some("mediatek/filogic".into()),
            profile: Some("glinet_gl-mt3000".into()),
            current_version: Some("25.12.5".into()),
            head_node_id: None,
            is_head: false,
            is_raft_leader: false,
        }];

        let mut local_images = BTreeMap::new();
        local_images.insert("default".to_string(), img);
        let req = UpgradeRequest {
            target_release: "25.12.6".into(),
            asu_url: None,
            packages: vec![],
            cosign_pub_pem: Some(pub_pem),
            health_gate_secs: Some(1),
            reconnect_timeout_secs: Some(4),
            local_images,
            local_wire_id: None,
        };

        let ops = MockWireOps::new();
        // Healthy initially, then drops uplink after ~300ms (3 polls of 100ms), then recovers.
        ops.set_health_sequence(
            "gw",
            vec![
                Ok(healthy("25.12.6 (r1)", 1)),
                Ok(healthy("25.12.6 (r1)", 1)),
                Ok(WireHealth {
                    uplink_finite: false,
                    ..healthy("25.12.6 (r1)", 1)
                }),
                Ok(healthy("25.12.6 (r1)", 1)),
            ],
        );
        ops.set_default_health("gw", healthy("25.12.6 (r1)", 1));

        let started = Instant::now();
        let (_tx, mut rx) = watch::channel(false);
        let run = execute_upgrade_run_with_poll(
            &store,
            &dir.path().join("cache"),
            &ops,
            "run-reset-gate",
            &nodes,
            &req,
            &mut rx,
            Duration::from_millis(100),
        )
        .await
        .unwrap();
        let elapsed = started.elapsed();

        assert_eq!(run.state, "completed");
        // Must take at least the 3 polls before drop + a fresh full 1s stability window.
        assert!(
            elapsed >= Duration::from_millis(1250),
            "health gate did not reset on uplink drop (elapsed {elapsed:?})"
        );
    }

    #[tokio::test]
    async fn abort_stops_before_next_wave() {
        let dir = tempfile::tempdir().unwrap();
        let store = UpgradeStore::open(dir.path()).unwrap();
        let (img, pub_pem) = make_signed_fixture(dir.path());
        let nodes = three_wave_nodes();

        let mut local_images = BTreeMap::new();
        local_images.insert("default".to_string(), img);
        let req = UpgradeRequest {
            target_release: "25.12.6".into(),
            asu_url: None,
            packages: vec![],
            cosign_pub_pem: Some(pub_pem),
            health_gate_secs: Some(0),
            reconnect_timeout_secs: Some(2),
            local_images,
            local_wire_id: None,
        };

        let (tx, mut rx) = watch::channel(false);
        let ops = Arc::new(MockWireOps {
            flashed: Mutex::new(Vec::new()),
            events: Mutex::new(Vec::new()),
            health_script: Mutex::new(HashMap::new()),
            default_health: Mutex::new(HashMap::from([
                ("leaf".into(), healthy("25.12.6", 1)),
                ("mid".into(), healthy("25.12.6", 2)),
                ("gw".into(), healthy("25.12.6", 3)),
            ])),
            fail_flash: Mutex::new(HashMap::new()),
            quorum_error: Mutex::new(None),
            caught_up_script: Mutex::new(HashMap::new()),
            default_caught_up: Mutex::new(HashMap::new()),
            step_down_error: Mutex::new(None),
            abort_on_flash: Some(("leaf".into(), tx)),
        });

        let run = execute_upgrade_run_with_poll(
            &store,
            &dir.path().join("cache"),
            ops.as_ref(),
            "run-abort",
            &nodes,
            &req,
            &mut rx,
            Duration::from_millis(10),
        )
        .await
        .unwrap();

        assert_eq!(run.state, "aborted");
        assert_eq!(ops.flashed(), vec!["leaf"]);
        let mid = run.wires.iter().find(|w| w.wire_id == "mid").unwrap();
        assert_eq!(mid.state, "aborted");
    }

    #[tokio::test]
    async fn cluster_three_head_rolling_upgrade_happy_path() {
        let dir = tempfile::tempdir().unwrap();
        let store = UpgradeStore::open(dir.path()).unwrap();
        let (img, pub_pem) = make_signed_fixture(dir.path());
        let nodes = three_head_cluster_nodes();

        let mut local_images = BTreeMap::new();
        local_images.insert("default".to_string(), img);
        let req = UpgradeRequest {
            target_release: "25.12.6".into(),
            asu_url: None,
            packages: vec![],
            cosign_pub_pem: Some(pub_pem),
            health_gate_secs: Some(0),
            reconnect_timeout_secs: Some(2),
            local_images,
            local_wire_id: Some("head-1".into()),
        };

        let ops = MockWireOps::new();
        ops.set_default_health("leaf-a", healthy("25.12.6", 1));
        ops.set_default_health("leaf-b", healthy("25.12.6", 2));
        ops.set_default_health("head-2", healthy("25.12.6", 3));
        ops.set_default_health("head-3", healthy("25.12.6", 4));
        ops.set_default_health("head-1", healthy("25.12.6", 5));
        ops.set_caught_up_sequence(2, vec![false, true]);
        ops.set_caught_up_sequence(3, vec![false, true]);

        let (_tx, mut rx) = watch::channel(false);
        let run = execute_upgrade_run_with_poll(
            &store,
            &dir.path().join("cache"),
            &ops,
            "run-cluster-ok",
            &nodes,
            &req,
            &mut rx,
            Duration::from_millis(10),
        )
        .await
        .unwrap();

        assert_eq!(run.state, "completed");
        assert!(run.wires.iter().all(|w| w.state == "completed"));
        assert_eq!(
            ops.events(),
            vec![
                "flash:leaf-a",
                "flash:leaf-b",
                "quorum",
                "flash:head-2",
                "caught_up:2:false",
                "caught_up:2:true",
                "quorum",
                "flash:head-3",
                "caught_up:3:false",
                "caught_up:3:true",
                "quorum",
                "step_down",
                "flash:head-1",
            ]
        );
    }

    #[tokio::test]
    async fn cluster_follower_not_caught_up_halts_before_next_head() {
        let dir = tempfile::tempdir().unwrap();
        let store = UpgradeStore::open(dir.path()).unwrap();
        let (img, pub_pem) = make_signed_fixture(dir.path());
        let nodes = three_head_cluster_nodes();

        let mut local_images = BTreeMap::new();
        local_images.insert("default".to_string(), img);
        let req = UpgradeRequest {
            target_release: "25.12.6".into(),
            asu_url: None,
            packages: vec![],
            cosign_pub_pem: Some(pub_pem),
            health_gate_secs: Some(0),
            reconnect_timeout_secs: Some(1),
            local_images,
            local_wire_id: Some("head-1".into()),
        };

        let ops = MockWireOps::new();
        ops.set_default_health("leaf-a", healthy("25.12.6", 1));
        ops.set_default_health("leaf-b", healthy("25.12.6", 2));
        ops.set_default_health("head-2", healthy("25.12.6", 3));
        ops.set_default_health("head-3", healthy("25.12.6", 4));
        ops.set_default_health("head-1", healthy("25.12.6", 5));
        ops.set_default_caught_up(2, false);

        let (_tx, mut rx) = watch::channel(false);
        let run = execute_upgrade_run_with_poll(
            &store,
            &dir.path().join("cache"),
            &ops,
            "run-follower-stuck",
            &nodes,
            &req,
            &mut rx,
            Duration::from_millis(50),
        )
        .await
        .unwrap();

        assert_eq!(run.state, "halted");
        assert!(run
            .error
            .as_deref()
            .unwrap()
            .contains("has not rejoined Raft and caught up"));
        assert_eq!(ops.flashed(), vec!["leaf-a", "leaf-b", "head-2"]);
        assert!(!ops.events().iter().any(|e| e == "step_down"));
        assert_eq!(
            run.wires
                .iter()
                .find(|w| w.wire_id == "head-2")
                .unwrap()
                .state,
            "failed"
        );
        assert_eq!(
            run.wires
                .iter()
                .find(|w| w.wire_id == "head-3")
                .unwrap()
                .state,
            "pending"
        );
        assert_eq!(
            run.wires
                .iter()
                .find(|w| w.wire_id == "head-1")
                .unwrap()
                .state,
            "pending"
        );
    }

    #[tokio::test]
    async fn cluster_degraded_quorum_halts_before_touching_any_head() {
        let dir = tempfile::tempdir().unwrap();
        let store = UpgradeStore::open(dir.path()).unwrap();
        let (img, pub_pem) = make_signed_fixture(dir.path());
        let nodes = three_head_cluster_nodes();

        let mut local_images = BTreeMap::new();
        local_images.insert("default".to_string(), img);
        let req = UpgradeRequest {
            target_release: "25.12.6".into(),
            asu_url: None,
            packages: vec![],
            cosign_pub_pem: Some(pub_pem),
            health_gate_secs: Some(0),
            reconnect_timeout_secs: Some(2),
            local_images,
            local_wire_id: Some("head-1".into()),
        };

        let ops = MockWireOps::new();
        ops.set_default_health("leaf-a", healthy("25.12.6", 1));
        ops.set_default_health("leaf-b", healthy("25.12.6", 2));
        ops.set_default_health("head-2", healthy("25.12.6", 3));
        ops.set_default_health("head-3", healthy("25.12.6", 4));
        ops.set_default_health("head-1", healthy("25.12.6", 5));
        ops.set_quorum_error("2/3 voters caught up");

        let (_tx, mut rx) = watch::channel(false);
        let run = execute_upgrade_run_with_poll(
            &store,
            &dir.path().join("cache"),
            &ops,
            "run-degraded-quorum",
            &nodes,
            &req,
            &mut rx,
            Duration::from_millis(10),
        )
        .await
        .unwrap();

        assert_eq!(run.state, "halted");
        assert!(run
            .error
            .as_deref()
            .unwrap()
            .contains("cluster quorum pre-flight failed"));
        assert_eq!(ops.flashed(), vec!["leaf-a", "leaf-b"]);
        assert!(!ops.events().iter().any(|e| e == "step_down"));
        for wid in ["head-2", "head-3", "head-1"] {
            assert_eq!(
                run.wires.iter().find(|w| w.wire_id == wid).unwrap().state,
                if wid == "head-2" { "failed" } else { "pending" }
            );
        }
    }

    #[tokio::test]
    async fn cluster_step_down_failure_halts_without_flashing_leader() {
        let dir = tempfile::tempdir().unwrap();
        let store = UpgradeStore::open(dir.path()).unwrap();
        let (img, pub_pem) = make_signed_fixture(dir.path());
        let nodes = three_head_cluster_nodes();

        let mut local_images = BTreeMap::new();
        local_images.insert("default".to_string(), img);
        let req = UpgradeRequest {
            target_release: "25.12.6".into(),
            asu_url: None,
            packages: vec![],
            cosign_pub_pem: Some(pub_pem),
            health_gate_secs: Some(0),
            reconnect_timeout_secs: Some(2),
            local_images,
            local_wire_id: Some("head-1".into()),
        };

        let ops = MockWireOps::new();
        ops.set_default_health("leaf-a", healthy("25.12.6", 1));
        ops.set_default_health("leaf-b", healthy("25.12.6", 2));
        ops.set_default_health("head-2", healthy("25.12.6", 3));
        ops.set_default_health("head-3", healthy("25.12.6", 4));
        ops.set_default_health("head-1", healthy("25.12.6", 5));
        ops.set_step_down_error("no caught-up peer voter");

        let (_tx, mut rx) = watch::channel(false);
        let run = execute_upgrade_run_with_poll(
            &store,
            &dir.path().join("cache"),
            &ops,
            "run-step-down-fail",
            &nodes,
            &req,
            &mut rx,
            Duration::from_millis(10),
        )
        .await
        .unwrap();

        assert_eq!(run.state, "halted");
        assert!(run
            .error
            .as_deref()
            .unwrap()
            .contains("leader step-down failed"));
        assert_eq!(ops.flashed(), vec!["leaf-a", "leaf-b", "head-2", "head-3"]);
        assert_eq!(
            run.wires
                .iter()
                .find(|w| w.wire_id == "head-1")
                .unwrap()
                .state,
            "failed"
        );
    }

    #[tokio::test]
    async fn resolve_images_rejects_parent_dir_and_non_regular_files() {
        let dir = tempfile::tempdir().unwrap();
        let (valid_img, _pub_pem) = make_signed_fixture(dir.path());
        let node = vec![WireNode {
            wire_id: "leaf-a".into(),
            parent_id: None,
            is_root: false,
            hop_count: 1,
            target: None,
            profile: None,
            current_version: None,
            head_node_id: None,
            is_head: false,
            is_raft_leader: false,
        }];

        // Reject `..` traversal in image path and bundle path.
        for (path, bundle_path) in [
            (
                dir.path().join("sub/../img.bin"),
                valid_img.bundle_path.clone(),
            ),
            (valid_img.path.clone(), dir.path().join("sub/../b.json")),
        ] {
            let mut local_images = BTreeMap::new();
            local_images.insert(
                "default".to_string(),
                LocalUpgradeImage {
                    path,
                    sha256: valid_img.sha256.clone(),
                    bundle_path,
                },
            );
            let req = UpgradeRequest {
                target_release: "25.12.6".into(),
                asu_url: None,
                packages: vec![],
                cosign_pub_pem: None,
                health_gate_secs: Some(0),
                reconnect_timeout_secs: Some(1),
                local_images,
                local_wire_id: None,
            };
            let err = resolve_images(dir.path(), &node, &req).await.unwrap_err();
            assert!(
                err.to_string().contains("must not contain '..'"),
                "unexpected error: {err}"
            );
        }

        // Reject directory (non-regular file).
        let mut local_images = BTreeMap::new();
        local_images.insert(
            "default".to_string(),
            LocalUpgradeImage {
                path: dir.path().to_path_buf(),
                sha256: valid_img.sha256.clone(),
                bundle_path: valid_img.bundle_path.clone(),
            },
        );
        let req = UpgradeRequest {
            target_release: "25.12.6".into(),
            asu_url: None,
            packages: vec![],
            cosign_pub_pem: None,
            health_gate_secs: Some(0),
            reconnect_timeout_secs: Some(1),
            local_images,
            local_wire_id: None,
        };
        let err = resolve_images(dir.path(), &node, &req).await.unwrap_err();
        assert!(
            err.to_string().contains("must be a regular file"),
            "unexpected error: {err}"
        );
    }

    #[tokio::test]
    async fn fetch_or_load_asu_bundle_caps_oversized_response() {
        use tokio::io::AsyncWriteExt as _;

        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path());
        let build_req = BuildRequest {
            version: "25.12.6".into(),
            target: "mediatek/filogic".into(),
            profile: "test".into(),
            packages: vec![],
        };
        let key = asu::cache_key(&build_req);
        fs::write(
            dir.path().join(format!("{key}.json")),
            r#"{"result":{"bin_dir":"bin","images":[]}}"#,
        )
        .unwrap();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let oversized_len = MAX_COSIGN_BUNDLE_BYTES + 1;
        tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {oversized_len}\r\nConnection: close\r\n\r\n"
            );
            let _ = sock.write_all(header.as_bytes()).await;
        });

        let client = Client::new(format!("http://{addr}"));
        let image_path = dir.path().join("fw.bin");
        let err = fetch_or_load_asu_bundle(&client, &cache, &build_req, &image_path, "fw.bin")
            .await
            .unwrap_err();
        assert!(
            err.to_string().contains("too large"),
            "unexpected error: {err}"
        );
    }
}
