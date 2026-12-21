//! On-device hardware discovery and health telemetry provider (`headwire.device`) (design §4, §5).
//!
//! Exposed on ubus as `headwire.device` with `info`, `install_dpp`, `telemetry`,
//! `update_heads`, and `heads_status` methods. `info` reads `<HW_PREFIX>/etc/board.json`,
//! `<HW_PREFIX>/etc/config/wireless`, `<HW_PREFIX>/etc/openwrt_release` (or
//! `/etc/os-release`), and falls back to `<HW_PREFIX>/sys/class/ieee80211/phy*`
//! when no UCI wireless devices are present. Output matches `head::render::Device`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::Result;
use headwire_proto::ubus::{
    ArgSpec, BlobMsgType, InvokeRequest, MethodSpec, UbusConn, STATUS_INVALID_ARGUMENT,
    STATUS_METHOD_NOT_FOUND, STATUS_OK,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use crate::agent::{self, identity, AgentControl};
use crate::safety::{decode_b64_capped, rollback_read, Paths};

/// Cap on decoded inline `heads.signed` blob size (64 KiB).
pub const HW_HEADS_BLOB_MAX: usize = 64 * 1024;

const UPDATE_HEADS_ARGS: &[ArgSpec] = &[ArgSpec {
    name: "blob_b64",
    typ: BlobMsgType::String,
}];

const INSTALL_DPP_ARGS: &[ArgSpec] = &[
    ArgSpec {
        name: "connector",
        typ: BlobMsgType::String,
    },
    ArgSpec {
        name: "csign",
        typ: BlobMsgType::String,
    },
    ArgSpec {
        name: "site_id",
        typ: BlobMsgType::String,
    },
];

pub const DEVICE_METHODS: &[MethodSpec] = &[
    MethodSpec {
        name: "info",
        args: &[],
    },
    MethodSpec {
        name: "install_dpp",
        args: INSTALL_DPP_ARGS,
    },
    MethodSpec {
        name: "telemetry",
        args: &[],
    },
    MethodSpec {
        name: "update_heads",
        args: UPDATE_HEADS_ARGS,
    },
    MethodSpec {
        name: "heads_status",
        args: &[],
    },
];

/// One physical Ethernet port reported by `board.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PortInfo {
    pub name: String,
    pub role: String,
}

/// One physical wireless radio discovered from UCI or sysfs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RadioInfo {
    pub name: String,
    pub path: String,
    pub band: String,
}

/// §2.3 RAM threshold in KiB (64 MiB) below which a WIRE runs in degraded mode.
pub const DEGRADED_MEM_THRESHOLD_KB: u64 = 65_536;

/// Minimum RAM in KiB (128 MiB) required to advertise a co-hosted HEAD.
pub const MIN_HEAD_MEMTOTAL_KB: u64 = 128 * 1024;

/// Config files whose `/etc/config/<name>` may hold the `gateway/<name>` variant
/// on a promoted gateway without counting as drift.
const GATEWAY_OVERLAID_FILES: &[&str] = &["dhcp", "firewall", "mwan3", "sqm", "https-dns-proxy"];

/// Hardware summary returned by `headwire.device.info` (matches `render::Device`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceInfo {
    pub board: String,
    pub ports: Vec<PortInfo>,
    pub radios: Vec<RadioInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dpp_netaccesskey_pub: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memtotal_kb: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub degraded: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub firmware_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_capable: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_node_id: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_pubkey: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_raft_addr: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_mgmt_endpoint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_http_addr: Option<String>,
}

/// Aggregated OOM kill count for a single process name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OomKillEntry {
    pub process: String,
    pub count: u64,
}

/// On-device health, drift, OOM, and RSTP telemetry returned by `headwire.device.telemetry`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceTelemetry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memtotal_kb: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memavailable_kb: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub degraded: Option<bool>,
    pub oom_kill_count: u64,
    pub oom_kills: Vec<OomKillEntry>,
    pub rstp_tc_count: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_generation: Option<u64>,
    pub config_drifted: bool,
    pub drifted_files: Vec<String>,
    pub rollback_count: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_rollback_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub firmware_version: Option<String>,
}

#[derive(Debug, Default, PartialEq, Eq)]
struct ReleaseInfo {
    target: Option<String>,
    firmware_version: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct RunningManifest {
    #[serde(default)]
    generation: Option<u64>,
    #[serde(default)]
    files: BTreeMap<String, String>,
}

#[derive(Debug, Default, Deserialize)]
struct BoardJson {
    #[serde(default)]
    model: Option<BoardModel>,
    #[serde(default)]
    network: Option<BoardNetwork>,
}

#[derive(Debug, Default, Deserialize)]
struct BoardModel {
    #[serde(default)]
    id: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct BoardNetwork {
    #[serde(default)]
    wan: Option<BoardNetEntry>,
    #[serde(default)]
    lan: Option<BoardNetEntry>,
}

#[derive(Debug, Default, Deserialize)]
struct BoardNetEntry {
    #[serde(default)]
    device: Option<String>,
    #[serde(default)]
    ports: Vec<String>,
}

fn parse_meminfo_field_kb(raw: &str, field: &str) -> Option<u64> {
    for line in raw.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix(field) {
            let num = rest.split_whitespace().next()?;
            return num.parse::<u64>().ok();
        }
    }
    None
}

/// Parses `MemTotal:` (in KiB) from `/proc/meminfo` text.
pub fn parse_meminfo_total_kb(raw: &str) -> Option<u64> {
    parse_meminfo_field_kb(raw, "MemTotal:")
}

/// Parses `MemAvailable:` (in KiB) from `/proc/meminfo` text.
pub fn parse_meminfo_available_kb(raw: &str) -> Option<u64> {
    parse_meminfo_field_kb(raw, "MemAvailable:")
}

/// Reads `MemTotal` from `<HW_PREFIX>/proc/meminfo`, allowing `HW_MEMTOTAL_KB`
/// override strictly when `HW_PREFIX` is non-empty (tests only).
fn read_memtotal_kb(paths: &Paths) -> Option<u64> {
    if paths.is_prefixed() {
        if let Ok(val) = std::env::var("HW_MEMTOTAL_KB") {
            if let Ok(kb) = val.trim().parse::<u64>() {
                return Some(kb);
            }
        }
    }
    fs::read_to_string(&paths.meminfo)
        .ok()
        .and_then(|raw| parse_meminfo_total_kb(&raw))
}

/// Reads `MemAvailable` from `<HW_PREFIX>/proc/meminfo`, allowing
/// `HW_MEMAVAILABLE_KB` override strictly when `HW_PREFIX` is non-empty.
fn read_memavailable_kb(paths: &Paths) -> Option<u64> {
    if paths.is_prefixed() {
        if let Ok(val) = std::env::var("HW_MEMAVAILABLE_KB") {
            if let Ok(kb) = val.trim().parse::<u64>() {
                return Some(kb);
            }
        }
    }
    fs::read_to_string(&paths.meminfo)
        .ok()
        .and_then(|raw| parse_meminfo_available_kb(&raw))
}

fn parse_kv_file(raw: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some((k, v)) = trimmed.split_once('=') else {
            continue;
        };
        let key = k.trim();
        if key.is_empty() {
            continue;
        }
        let val = v.trim();
        let unquoted = if val.len() >= 2 && val.starts_with('\'') && val.ends_with('\'') {
            val[1..val.len() - 1].to_string()
        } else if val.len() >= 2 && val.starts_with('"') && val.ends_with('"') {
            let inner = &val[1..val.len() - 1];
            let mut out = String::with_capacity(inner.len());
            let mut chars = inner.chars();
            while let Some(c) = chars.next() {
                if c == '\\' {
                    if let Some(esc) = chars.next() {
                        out.push(esc);
                    }
                } else {
                    out.push(c);
                }
            }
            out
        } else {
            val.to_string()
        };
        map.insert(key.to_string(), unquoted);
    }
    map
}

fn format_firmware_version(release: Option<&str>, revision: Option<&str>) -> Option<String> {
    let rel = release.map(str::trim).filter(|s| !s.is_empty());
    let rev = revision.map(str::trim).filter(|s| !s.is_empty());
    match (rel, rev) {
        (Some(r), Some(v)) => Some(format!("{r} ({v})")),
        (Some(r), None) => Some(r.to_string()),
        (None, Some(v)) => Some(v.to_string()),
        (None, None) => None,
    }
}

fn parse_release_info(raw: &str, is_openwrt_release: bool) -> ReleaseInfo {
    let kv = parse_kv_file(raw);
    if is_openwrt_release {
        let target = kv
            .get("DISTRIB_TARGET")
            .map(String::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let firmware_version = format_firmware_version(
            kv.get("DISTRIB_RELEASE").map(String::as_str),
            kv.get("DISTRIB_REVISION").map(String::as_str),
        );
        ReleaseInfo {
            target,
            firmware_version,
        }
    } else {
        let target = kv
            .get("OPENWRT_BOARD")
            .map(String::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let firmware_version = format_firmware_version(
            kv.get("VERSION_ID").map(String::as_str),
            kv.get("BUILD_ID").map(String::as_str),
        );
        ReleaseInfo {
            target,
            firmware_version,
        }
    }
}

fn read_release_info(paths: &Paths) -> Option<ReleaseInfo> {
    if let Ok(raw) = fs::read_to_string(&paths.openwrt_release) {
        return Some(parse_release_info(&raw, true));
    }
    if let Ok(raw) = fs::read_to_string(&paths.os_release) {
        return Some(parse_release_info(&raw, false));
    }
    None
}

#[derive(Default)]
struct HeadInfo {
    head_capable: Option<bool>,
    head_node_id: Option<u64>,
    head_pubkey: Option<String>,
    head_raft_addr: Option<String>,
    head_mgmt_endpoint: Option<String>,
    head_http_addr: Option<String>,
}

fn env_non_empty(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn read_head_pubkey(path: &Path) -> Option<String> {
    let raw = fs::read_to_string(path).ok()?;
    let trimmed = raw.trim();
    if trimmed.len() == 64 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(trimmed.to_ascii_lowercase())
    } else {
        None
    }
}

fn derive_head_node_id(paths: &Paths) -> Option<u64> {
    if paths.is_prefixed() {
        if let Some(val) = env_non_empty("HW_HEAD_NODE_ID") {
            if let Ok(id) = val.parse::<u64>() {
                if id >= 1 {
                    return Some(id);
                }
            }
        }
    }
    let pub_bytes = fs::read(paths.root.join("identity/static.pub")).ok()?;
    if pub_bytes.len() != 32 {
        return None;
    }
    Some(headwire_proto::id::node_id_from_pubkey(&pub_bytes))
}

fn discover_head_info(paths: &Paths, memtotal_kb: Option<u64>) -> HeadInfo {
    let env_state_dir = if paths.is_prefixed() {
        env_non_empty("HW_HEAD_STATE_DIR")
    } else {
        None
    };
    let head_state_dir = env_state_dir
        .as_deref()
        .map(PathBuf::from)
        .unwrap_or_else(|| paths.root.join("head"));
    let head_pub_path = head_state_dir.join("head.pub");
    let head_bin = PathBuf::from(format!("{}/usr/sbin/head", paths.prefix));
    let has_mem = memtotal_kb.is_some_and(|kb| kb >= MIN_HEAD_MEMTOTAL_KB);

    let capable = if paths.is_prefixed() && env_state_dir.is_some() {
        head_pub_path.is_file()
    } else {
        head_bin.is_file() && head_pub_path.is_file() && has_mem
    };
    if !capable {
        return HeadInfo::default();
    }

    let Some(head_pubkey) = read_head_pubkey(&head_pub_path) else {
        return HeadInfo::default();
    };
    let head_node_id = derive_head_node_id(paths);
    let (head_raft_addr, head_mgmt_endpoint, head_http_addr) = if paths.is_prefixed() {
        (
            env_non_empty("HW_HEAD_RAFT_ADDR"),
            env_non_empty("HW_HEAD_MGMT_ENDPOINT"),
            env_non_empty("HW_HEAD_HTTP_ADDR"),
        )
    } else {
        (None, None, None)
    };

    HeadInfo {
        head_capable: Some(true),
        head_node_id,
        head_pubkey: Some(head_pubkey),
        head_raft_addr,
        head_mgmt_endpoint,
        head_http_addr,
    }
}

/// Discover board ID, Ethernet ports, wireless radios, and release info under `paths`.
pub fn discover(paths: &Paths) -> DeviceInfo {
    let (board, ports) = read_board_json(&paths.board_json);
    let mut radios = read_wireless_uci(&paths.wireless_config);
    if radios.is_empty() {
        radios = discover_sysfs_radios(&paths.ieee80211_dir);
    }
    let dpp_netaccesskey_pub = identity::load_dpp_pub_hex(&paths.root);
    let memtotal_kb = read_memtotal_kb(paths);
    let degraded = memtotal_kb.map(|kb| kb < DEGRADED_MEM_THRESHOLD_KB);
    let head_info = discover_head_info(paths, memtotal_kb);
    let (target, profile, firmware_version) = match read_release_info(paths) {
        Some(rel) => {
            let prof = if !board.is_empty() && board != "unknown" {
                Some(board.replace(',', "_"))
            } else {
                None
            };
            (rel.target, prof, rel.firmware_version)
        }
        None => (None, None, None),
    };
    DeviceInfo {
        board,
        ports,
        radios,
        dpp_netaccesskey_pub,
        memtotal_kb,
        degraded,
        target,
        profile,
        firmware_version,
        head_capable: head_info.head_capable,
        head_node_id: head_info.head_node_id,
        head_pubkey: head_info.head_pubkey,
        head_raft_addr: head_info.head_raft_addr,
        head_mgmt_endpoint: head_info.head_mgmt_endpoint,
        head_http_addr: head_info.head_http_addr,
    }
}

/// Parse kernel OOM killer lines (`Killed process <pid> (<comm>)`) into sorted per-process counts.
pub fn parse_oom_kills(raw: &str) -> Vec<OomKillEntry> {
    let mut counts: BTreeMap<String, u64> = BTreeMap::new();
    for line in raw.lines() {
        let Some((_, after)) = line.split_once("Killed process ") else {
            continue;
        };
        let Some((pid_str, rest)) = after.split_once(' ') else {
            continue;
        };
        if pid_str.is_empty() || !pid_str.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        if let Some(inner) = rest.strip_prefix('(') {
            if let Some((comm, _)) = inner.split_once(')') {
                let name = comm.trim();
                if !name.is_empty() {
                    *counts.entry(name.to_string()).or_insert(0) += 1;
                }
            }
        }
    }
    counts
        .into_iter()
        .map(|(process, count)| OomKillEntry { process, count })
        .collect()
}

fn read_oom_kills(paths: &Paths) -> Vec<OomKillEntry> {
    if let Ok(raw) = fs::read_to_string(&paths.oom_log) {
        return parse_oom_kills(&raw);
    }
    let dmesg_bin = if paths.is_prefixed() {
        std::env::var("HW_DMESG_BIN")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| paths.dmesg_bin.clone())
    } else {
        paths.dmesg_bin.clone()
    };
    let Ok(out) = Command::new(dmesg_bin).output() else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    parse_oom_kills(&String::from_utf8_lossy(&out.stdout))
}

fn parse_vmstat_oom_kill(raw: &str) -> Option<u64> {
    for line in raw.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("oom_kill ") {
            return rest.trim().parse::<u64>().ok();
        }
    }
    None
}

fn read_oom_kill_count(paths: &Paths, oom_kills: &[OomKillEntry]) -> u64 {
    if let Ok(raw) = fs::read_to_string(&paths.vmstat) {
        if let Some(n) = parse_vmstat_oom_kill(&raw) {
            return n;
        }
    }
    oom_kills.iter().map(|e| e.count).sum()
}

fn read_rstp_tc_count(paths: &Paths) -> u64 {
    if let Ok(raw) = fs::read_to_string(&paths.rstp_tc) {
        if let Ok(n) = raw.trim().parse::<u64>() {
            return n;
        }
    }
    if let Ok(raw) = fs::read_to_string(&paths.bridge_tc) {
        if let Ok(n) = raw.trim().parse::<u64>() {
            return n;
        }
    }
    0
}

fn sha256_file_hex(path: &Path) -> Result<String> {
    let bytes = fs::read(path)?;
    Ok(hex::encode(Sha256::digest(&bytes)))
}

fn check_config_drift(paths: &Paths) -> (Option<u64>, bool, Vec<String>) {
    let mpath = paths.running.join("manifest.json");
    let Ok(raw) = fs::read(&mpath) else {
        return (None, false, Vec::new());
    };
    let Ok(manifest) = serde_json::from_slice::<RunningManifest>(&raw) else {
        return (None, false, Vec::new());
    };
    let generation = manifest.generation.filter(|&g| g > 0);
    let mut drifted_files = Vec::new();
    for (key, expected_sha) in &manifest.files {
        let Some(name) = key.strip_prefix("config/") else {
            continue;
        };
        if name.is_empty() || name.contains('/') || name == "." || name == ".." {
            continue;
        }
        let target_path = paths.etc_config_dir.join(name);
        let Ok(actual_sha) = sha256_file_hex(&target_path) else {
            drifted_files.push(key.clone());
            continue;
        };
        let matches_primary = actual_sha.eq_ignore_ascii_case(expected_sha);
        let matches_gateway = !matches_primary
            && GATEWAY_OVERLAID_FILES.contains(&name)
            && manifest
                .files
                .get(&format!("gateway/{name}"))
                .is_some_and(|gw_sha| actual_sha.eq_ignore_ascii_case(gw_sha));
        if !matches_primary && !matches_gateway {
            drifted_files.push(key.clone());
        }
    }
    let config_drifted = !drifted_files.is_empty();
    (generation, config_drifted, drifted_files)
}

/// Collect on-device health, drift, OOM, RSTP, and rollback telemetry under `paths`.
pub fn collect_telemetry(paths: &Paths) -> DeviceTelemetry {
    let memtotal_kb = read_memtotal_kb(paths);
    let memavailable_kb = read_memavailable_kb(paths);
    let degraded = memtotal_kb.map(|kb| kb < DEGRADED_MEM_THRESHOLD_KB);
    let oom_kills = read_oom_kills(paths);
    let oom_kill_count = read_oom_kill_count(paths, &oom_kills);
    let rstp_tc_count = read_rstp_tc_count(paths);
    let (config_generation, config_drifted, drifted_files) = check_config_drift(paths);
    let rb = rollback_read(paths);
    let firmware_version = read_release_info(paths).and_then(|r| r.firmware_version);
    DeviceTelemetry {
        memtotal_kb,
        memavailable_kb,
        degraded,
        oom_kill_count,
        oom_kills,
        rstp_tc_count,
        config_generation,
        config_drifted,
        drifted_files,
        rollback_count: rb.count,
        last_rollback_reason: rb.last_reason,
        firmware_version,
    }
}

/// Dispatch an incoming ubus invoke for `headwire.device`.
pub fn handle_invoke(
    paths: &Paths,
    agent_ctrl: Option<&AgentControl>,
    conn: &mut UbusConn,
    req: &InvokeRequest,
) -> Result<()> {
    match req.method.as_str() {
        "info" => {
            let info = discover(paths);
            let out = match serde_json::to_value(info) {
                Ok(Value::Object(m)) => m,
                _ => Map::new(),
            };
            conn.reply_data(req, &out)?;
            conn.reply_status(req, STATUS_OK)?;
        }
        "telemetry" => {
            let tel = collect_telemetry(paths);
            let out = match serde_json::to_value(tel) {
                Ok(Value::Object(m)) => m,
                _ => Map::new(),
            };
            conn.reply_data(req, &out)?;
            conn.reply_status(req, STATUS_OK)?;
        }
        "install_dpp" => {
            let Some(connector) = req.args.get("connector").and_then(Value::as_str) else {
                conn.reply_status(req, STATUS_INVALID_ARGUMENT)?;
                return Ok(());
            };
            let Some(csign) = req.args.get("csign").and_then(Value::as_str) else {
                conn.reply_status(req, STATUS_INVALID_ARGUMENT)?;
                return Ok(());
            };
            let Some(site_id) = req.args.get("site_id").and_then(Value::as_str) else {
                conn.reply_status(req, STATUS_INVALID_ARGUMENT)?;
                return Ok(());
            };
            if connector.trim().is_empty() || csign.trim().is_empty() || site_id.trim().is_empty() {
                conn.reply_status(req, STATUS_INVALID_ARGUMENT)?;
                return Ok(());
            }
            match identity::install_dpp_connector(&paths.root, connector, csign, site_id) {
                Ok(verified) => {
                    let mut out = Map::new();
                    out.insert("installed".to_string(), json!(true));
                    out.insert("site_id".to_string(), json!(verified.site_id));
                    out.insert("roles".to_string(), json!(verified.roles));
                    out.insert(
                        "dpp_netaccesskey_pub".to_string(),
                        json!(verified.pub_spki_hex),
                    );
                    conn.reply_data(req, &out)?;
                    conn.reply_status(req, STATUS_OK)?;
                }
                Err(e) => {
                    eprintln!("headwire: install_dpp rejected: {e:#}");
                    conn.reply_status(req, STATUS_INVALID_ARGUMENT)?;
                }
            }
        }
        "update_heads" => {
            let Some(blob_b64) = req.args.get("blob_b64").and_then(Value::as_str) else {
                conn.reply_status(req, STATUS_INVALID_ARGUMENT)?;
                return Ok(());
            };
            let bytes = match decode_b64_capped(blob_b64, HW_HEADS_BLOB_MAX, "blob_b64") {
                Ok(b) => b,
                Err(e) => {
                    eprintln!("headwire: update_heads rejected: {e:#}");
                    conn.reply_status(req, STATUS_INVALID_ARGUMENT)?;
                    return Ok(());
                }
            };
            let res = match agent_ctrl {
                Some(ctrl) => ctrl.apply_heads_blob(&bytes),
                None => agent::apply_heads_blob_offline(
                    &paths.root.join("bootstrap.json"),
                    &paths.heads_signed,
                    &bytes,
                ),
            };
            match res {
                Ok(updated) => {
                    let mut out = Map::new();
                    out.insert("updated".to_string(), json!(updated.updated));
                    out.insert("version".to_string(), json!(updated.version));
                    out.insert("count".to_string(), json!(updated.count));
                    conn.reply_data(req, &out)?;
                    conn.reply_status(req, STATUS_OK)?;
                }
                Err(e) => {
                    eprintln!("headwire: update_heads rejected: {e:#}");
                    conn.reply_status(req, STATUS_INVALID_ARGUMENT)?;
                }
            }
        }
        "heads_status" => {
            let status = match agent_ctrl {
                Some(ctrl) => ctrl.status(),
                None => agent::heads_status_offline(
                    &paths.root.join("bootstrap.json"),
                    &paths.heads_signed,
                ),
            };
            let mut out = Map::new();
            out.insert("version".to_string(), json!(status.version));
            out.insert("count".to_string(), json!(status.count));
            out.insert("endpoints".to_string(), json!(status.endpoints));
            conn.reply_data(req, &out)?;
            conn.reply_status(req, STATUS_OK)?;
        }
        _ => {
            conn.reply_status(req, STATUS_METHOD_NOT_FOUND)?;
        }
    }
    Ok(())
}

fn read_board_json(path: &Path) -> (String, Vec<PortInfo>) {
    let Ok(raw) = fs::read_to_string(path) else {
        return ("unknown".to_string(), Vec::new());
    };
    parse_board_json(&raw)
}

pub fn parse_board_json(raw: &str) -> (String, Vec<PortInfo>) {
    let Ok(parsed) = serde_json::from_str::<BoardJson>(raw) else {
        return ("unknown".to_string(), Vec::new());
    };

    let board = parsed
        .model
        .and_then(|m| m.id)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".to_string());

    let mut wan_ports = BTreeSet::new();
    let mut lan_ports = BTreeSet::new();

    if let Some(net) = parsed.network {
        if let Some(wan) = net.wan {
            // Prefer network.wan.device, fall back to network.wan.ports.
            let dev = wan
                .device
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            if let Some(d) = dev {
                wan_ports.insert(d.to_string());
            } else {
                for p in wan.ports {
                    let trimmed = p.trim();
                    if !trimmed.is_empty() {
                        wan_ports.insert(trimmed.to_string());
                    }
                }
            }
        }
        if let Some(lan) = net.lan {
            // Prefer network.lan.ports array, fall back to network.lan.device.
            for p in lan.ports {
                let trimmed = p.trim();
                if !trimmed.is_empty() {
                    lan_ports.insert(trimmed.to_string());
                }
            }
            if lan_ports.is_empty() {
                if let Some(d) = lan
                    .device
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    lan_ports.insert(d.to_string());
                }
            }
        }
    }

    let mut ports = Vec::with_capacity(wan_ports.len() + lan_ports.len());
    for name in &wan_ports {
        ports.push(PortInfo {
            name: name.clone(),
            role: "wan".to_string(),
        });
    }
    for name in lan_ports {
        if !wan_ports.contains(&name) {
            ports.push(PortInfo {
                name,
                role: "lan".to_string(),
            });
        }
    }

    (board, ports)
}

#[derive(Default)]
struct RawRadio {
    name: String,
    path: String,
    band: Option<String>,
    channel: Option<u32>,
    hwmode: Option<String>,
}

impl RawRadio {
    fn into_info(self) -> RadioInfo {
        let band = resolve_band(self.band.as_deref(), self.channel, self.hwmode.as_deref());
        RadioInfo {
            name: self.name,
            path: self.path,
            band,
        }
    }
}

fn read_wireless_uci(path: &Path) -> Vec<RadioInfo> {
    let Ok(raw) = fs::read_to_string(path) else {
        return Vec::new();
    };
    parse_wireless_uci(&raw)
}

pub fn parse_wireless_uci(raw: &str) -> Vec<RadioInfo> {
    let mut radios = Vec::new();
    let mut current: Option<RawRadio> = None;
    let mut anon_idx = 0usize;

    for line in raw.lines() {
        let tokens = tokenize_uci_line(line);
        if tokens.is_empty() {
            continue;
        }
        match tokens[0].as_str() {
            "config" => {
                if let Some(r) = current.take() {
                    radios.push(r.into_info());
                }
                if tokens.get(1).map(String::as_str) == Some("wifi-device") {
                    let name = tokens
                        .get(2)
                        .filter(|s| !s.is_empty())
                        .cloned()
                        .unwrap_or_else(|| {
                            let n = format!("radio{anon_idx}");
                            anon_idx += 1;
                            n
                        });
                    current = Some(RawRadio {
                        name,
                        ..Default::default()
                    });
                }
            }
            "option" => {
                let Some(r) = current.as_mut() else {
                    continue;
                };
                if tokens.len() < 3 {
                    continue;
                }
                let val = tokens[2].as_str();
                match tokens[1].as_str() {
                    "path" => r.path = val.to_string(),
                    "band" => r.band = Some(val.to_string()),
                    "channel" => r.channel = val.parse::<u32>().ok(),
                    "hwmode" => r.hwmode = Some(val.to_string()),
                    _ => {}
                }
            }
            _ => {}
        }
    }

    if let Some(r) = current.take() {
        radios.push(r.into_info());
    }

    radios.sort_by(|a, b| a.name.cmp(&b.name));
    radios
}

fn tokenize_uci_line(line: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut chars = line.chars().peekable();

    while let Some(&ch) = chars.peek() {
        if ch.is_whitespace() {
            chars.next();
            continue;
        }
        if ch == '#' {
            break;
        }
        let mut tok = String::new();
        while let Some(&c) = chars.peek() {
            if c.is_whitespace() || c == '#' {
                break;
            }
            if c == '\'' {
                chars.next();
                for sc in chars.by_ref() {
                    if sc == '\'' {
                        break;
                    }
                    tok.push(sc);
                }
            } else if c == '"' {
                chars.next();
                while let Some(dc) = chars.next() {
                    if dc == '"' {
                        break;
                    }
                    if dc == '\\' {
                        if let Some(esc) = chars.next() {
                            tok.push(esc);
                        }
                    } else {
                        tok.push(dc);
                    }
                }
            } else {
                tok.push(c);
                chars.next();
            }
        }
        tokens.push(tok);
    }

    tokens
}

fn resolve_band(band: Option<&str>, channel: Option<u32>, hwmode: Option<&str>) -> String {
    if let Some(b) = band.map(str::trim).filter(|s| !s.is_empty()) {
        let lower = b.to_ascii_lowercase();
        return match lower.as_str() {
            "2g" | "2.4g" | "2g4" => "2g".to_string(),
            "5g" => "5g".to_string(),
            "6g" => "6g".to_string(),
            _ => lower,
        };
    }

    if let Some(ch) = channel {
        if (1..=14).contains(&ch) {
            return "2g".to_string();
        }
        if (15..=177).contains(&ch) {
            return "5g".to_string();
        }
        if ch >= 178 {
            return "6g".to_string();
        }
    }

    if let Some(mode) = hwmode.map(str::trim).filter(|s| !s.is_empty()) {
        let lower = mode.to_ascii_lowercase();
        if lower.contains('a') && !lower.contains("ax") {
            return "5g".to_string();
        }
        if lower.contains('b') || lower.contains('g') {
            return "2g".to_string();
        }
    }

    String::new()
}

fn discover_sysfs_radios(ieee80211_dir: &Path) -> Vec<RadioInfo> {
    let Ok(entries) = fs::read_dir(ieee80211_dir) else {
        return Vec::new();
    };
    let mut phys = Vec::new();
    for entry in entries.flatten() {
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if let Some(suffix) = name.strip_prefix("phy") {
            if !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit()) {
                let idx = suffix.parse::<usize>().ok();
                let path = read_phy_device_path(&entry.path());
                phys.push((idx, name, path));
            }
        }
    }
    phys.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

    phys.into_iter()
        .enumerate()
        .map(|(i, (_, _, path))| RadioInfo {
            name: format!("radio{i}"),
            path,
            band: String::new(),
        })
        .collect()
}

fn read_phy_device_path(phy_dir: &Path) -> String {
    let dev_link = phy_dir.join("device");
    let Ok(target) = fs::read_link(&dev_link) else {
        return String::new();
    };
    let target_str = target.to_string_lossy();
    if let Some((_, rest)) = target_str.split_once("devices/") {
        return rest.trim_matches('/').to_string();
    }
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn mt7981_dual_band_board_json_and_uci_wireless() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::new(dir.path().to_str().unwrap());
        fs::create_dir_all(paths.board_json.parent().unwrap()).unwrap();
        fs::create_dir_all(paths.wireless_config.parent().unwrap()).unwrap();

        fs::write(
            &paths.board_json,
            r#"{
                "model": { "id": "glinet,gl-mt3000", "name": "GL.iNet GL-MT3000" },
                "network": {
                    "lan": { "ports": ["lan1"], "protocol": "static" },
                    "wan": { "device": "eth0", "protocol": "dhcp" }
                }
            }"#,
        )
        .unwrap();

        fs::write(
            &paths.wireless_config,
            r#"
config wifi-device 'radio1'
	option type 'mac80211'
	option path 'platform/soc/18000000.wifi+1'
	option band '5g'
	option channel '36'
	option htmode 'HE80'
	option disabled '1'

config wifi-iface 'default_radio1'
	option device 'radio1'
	option mode 'ap'
	option ssid 'OpenWrt'

config wifi-device 'radio0'
	option type 'mac80211'
	option path 'platform/soc/18000000.wifi'
	option band '2g'
	option channel '1'
	option htmode 'HE20'
	option disabled '1'
"#,
        )
        .unwrap();

        let info = discover(&paths);
        assert_eq!(info.board, "glinet,gl-mt3000");
        assert_eq!(
            info.ports,
            vec![
                PortInfo {
                    name: "eth0".to_string(),
                    role: "wan".to_string(),
                },
                PortInfo {
                    name: "lan1".to_string(),
                    role: "lan".to_string(),
                },
            ]
        );
        // Sorted deterministically by radio name.
        assert_eq!(
            info.radios,
            vec![
                RadioInfo {
                    name: "radio0".to_string(),
                    path: "platform/soc/18000000.wifi".to_string(),
                    band: "2g".to_string(),
                },
                RadioInfo {
                    name: "radio1".to_string(),
                    path: "platform/soc/18000000.wifi+1".to_string(),
                    band: "5g".to_string(),
                },
            ]
        );
    }

    #[test]
    fn multi_port_router_eth1_wan_and_lan1_to_lan5_deduped() {
        let raw = r#"{
            "model": { "id": "glinet,gl-mt6000", "name": "GL.iNet GL-MT6000" },
            "network": {
                "lan": {
                    "ports": ["lan5", "lan2", "lan1", "lan4", "lan3", "lan2", "eth1"],
                    "device": "br-lan"
                },
                "wan": {
                    "device": "eth1",
                    "ports": ["eth2"]
                }
            }
        }"#;

        let (board, ports) = parse_board_json(raw);
        assert_eq!(board, "glinet,gl-mt6000");
        assert_eq!(
            ports,
            vec![
                PortInfo {
                    name: "eth1".to_string(),
                    role: "wan".to_string(),
                },
                PortInfo {
                    name: "lan1".to_string(),
                    role: "lan".to_string(),
                },
                PortInfo {
                    name: "lan2".to_string(),
                    role: "lan".to_string(),
                },
                PortInfo {
                    name: "lan3".to_string(),
                    role: "lan".to_string(),
                },
                PortInfo {
                    name: "lan4".to_string(),
                    role: "lan".to_string(),
                },
                PortInfo {
                    name: "lan5".to_string(),
                    role: "lan".to_string(),
                },
            ]
        );
    }

    #[test]
    fn board_json_wan_ports_and_lan_device_fallbacks() {
        let raw = r#"{
            "model": {},
            "network": {
                "lan": { "device": "eth1" },
                "wan": { "ports": ["wan2", "wan1", "wan1"] }
            }
        }"#;

        let (board, ports) = parse_board_json(raw);
        assert_eq!(board, "unknown");
        assert_eq!(
            ports,
            vec![
                PortInfo {
                    name: "wan1".to_string(),
                    role: "wan".to_string(),
                },
                PortInfo {
                    name: "wan2".to_string(),
                    role: "wan".to_string(),
                },
                PortInfo {
                    name: "eth1".to_string(),
                    role: "lan".to_string(),
                },
            ]
        );
    }

    #[test]
    fn wireless_uci_band_fallbacks_and_quoting() {
        let raw = r#"
# comment line
config wifi-device "radio0"
    option path "platform/soc/wifi0" # inline comment
    option channel 6

config wifi-device radio1
    option path pci0000:00/0000:00:00.0
    option channel 'auto'
    option hwmode '11a'

config wifi-device 'radio2'
    option path 'platform/soc/wifi2'
    option band '6g'
    option channel '5'

config wifi-device 'radio3'
    option path 'platform/soc/wifi3'
    option channel 149

config wifi-device 'radio4'
    option path 'platform/soc/wifi4'
    option hwmode '11ng'
"#;
        let radios = parse_wireless_uci(raw);
        assert_eq!(radios.len(), 5);
        assert_eq!(radios[0].band, "2g");
        assert_eq!(radios[0].path, "platform/soc/wifi0");
        assert_eq!(radios[1].band, "5g");
        assert_eq!(radios[1].path, "pci0000:00/0000:00:00.0");
        assert_eq!(radios[2].band, "6g");
        assert_eq!(radios[3].band, "5g");
        assert_eq!(radios[4].band, "2g");
    }

    #[test]
    fn sysfs_fallback_when_wireless_missing_or_empty() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::new(dir.path().to_str().unwrap());
        let phy0 = paths.ieee80211_dir.join("phy0");
        let phy1 = paths.ieee80211_dir.join("phy1");
        let phy10 = paths.ieee80211_dir.join("phy10");
        fs::create_dir_all(&phy0).unwrap();
        fs::create_dir_all(&phy1).unwrap();
        fs::create_dir_all(&phy10).unwrap();
        fs::create_dir_all(paths.ieee80211_dir.join("notphy")).unwrap();
        symlink(
            "../../../devices/platform/soc/18000000.wifi",
            phy0.join("device"),
        )
        .unwrap();
        symlink(
            "../../../devices/pci0000:00/0000:00:00.0",
            phy1.join("device"),
        )
        .unwrap();

        // Missing wireless config and missing board.json.
        let info = discover(&paths);
        assert_eq!(info.board, "unknown");
        assert!(info.ports.is_empty());
        assert_eq!(
            info.radios,
            vec![
                RadioInfo {
                    name: "radio0".to_string(),
                    path: "platform/soc/18000000.wifi".to_string(),
                    band: String::new(),
                },
                RadioInfo {
                    name: "radio1".to_string(),
                    path: "pci0000:00/0000:00:00.0".to_string(),
                    band: String::new(),
                },
                RadioInfo {
                    name: "radio2".to_string(),
                    path: String::new(),
                    band: String::new(),
                },
            ]
        );

        // Empty wireless config also triggers sysfs fallback.
        fs::create_dir_all(paths.wireless_config.parent().unwrap()).unwrap();
        fs::write(&paths.wireless_config, "# empty\n").unwrap();
        assert_eq!(discover(&paths).radios, info.radios);
    }

    #[test]
    fn info_json_schema_matches_render_device() {
        let info = DeviceInfo {
            board: "glinet,gl-mt3000".to_string(),
            ports: vec![PortInfo {
                name: "eth0".to_string(),
                role: "wan".to_string(),
            }],
            radios: vec![RadioInfo {
                name: "radio0".to_string(),
                path: "platform/soc/18000000.wifi".to_string(),
                band: "2g".to_string(),
            }],
            dpp_netaccesskey_pub: None,
            memtotal_kb: None,
            degraded: None,
            target: None,
            profile: None,
            firmware_version: None,
            head_capable: None,
            head_node_id: None,
            head_pubkey: None,
            head_raft_addr: None,
            head_mgmt_endpoint: None,
            head_http_addr: None,
        };
        let val = serde_json::to_value(&info).unwrap();
        assert_eq!(
            val,
            serde_json::json!({
                "board": "glinet,gl-mt3000",
                "ports": [{"name": "eth0", "role": "wan"}],
                "radios": [{"name": "radio0", "path": "platform/soc/18000000.wifi", "band": "2g"}]
            })
        );
    }

    static HEAD_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    struct HeadEnvGuard;

    impl HeadEnvGuard {
        fn clear_all() -> Self {
            for key in [
                "HW_HEAD_STATE_DIR",
                "HW_HEAD_NODE_ID",
                "HW_HEAD_RAFT_ADDR",
                "HW_HEAD_MGMT_ENDPOINT",
                "HW_HEAD_HTTP_ADDR",
            ] {
                std::env::remove_var(key);
            }
            Self
        }
    }

    impl Drop for HeadEnvGuard {
        fn drop(&mut self) {
            for key in [
                "HW_HEAD_STATE_DIR",
                "HW_HEAD_NODE_ID",
                "HW_HEAD_RAFT_ADDR",
                "HW_HEAD_MGMT_ENDPOINT",
                "HW_HEAD_HTTP_ADDR",
            ] {
                std::env::remove_var(key);
            }
        }
    }

    fn assert_no_head_info(info: &DeviceInfo) {
        assert_eq!(info.head_capable, None);
        assert_eq!(info.head_node_id, None);
        assert_eq!(info.head_pubkey, None);
        assert_eq!(info.head_raft_addr, None);
        assert_eq!(info.head_mgmt_endpoint, None);
        assert_eq!(info.head_http_addr, None);
        let val = serde_json::to_value(info).unwrap();
        for key in [
            "head_capable",
            "head_node_id",
            "head_pubkey",
            "head_raft_addr",
            "head_mgmt_endpoint",
            "head_http_addr",
        ] {
            assert!(val.get(key).is_none(), "expected {key} to be omitted");
        }
    }

    #[test]
    fn discover_plain_wire_leaves_head_fields_none() {
        let _lock = HEAD_ENV_LOCK.lock().unwrap();
        let _guard = HeadEnvGuard::clear_all();

        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::new(dir.path().to_str().unwrap());
        fs::create_dir_all(paths.meminfo.parent().unwrap()).unwrap();
        fs::write(&paths.meminfo, "MemTotal:         262144 kB\n").unwrap();

        let info = discover(&paths);
        assert_no_head_info(&info);
    }

    #[test]
    fn discover_cohosted_head_with_env_overrides() {
        let _lock = HEAD_ENV_LOCK.lock().unwrap();
        let _guard = HeadEnvGuard::clear_all();

        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::new(dir.path().to_str().unwrap());
        let id_dir = paths.root.join("identity");
        fs::create_dir_all(&id_dir).unwrap();
        let static_pub = [0x42u8; 32];
        fs::write(id_dir.join("static.pub"), static_pub).unwrap();
        let expected_node_id = headwire_proto::id::node_id_from_pubkey(&static_pub);

        let head_dir = dir.path().join("custom-head");
        fs::create_dir_all(&head_dir).unwrap();
        let pub_hex_lower = "ab".repeat(32);
        fs::write(
            head_dir.join("head.pub"),
            format!("{}\n", pub_hex_lower.to_ascii_uppercase()),
        )
        .unwrap();

        std::env::set_var("HW_HEAD_STATE_DIR", &head_dir);
        std::env::set_var("HW_HEAD_RAFT_ADDR", "127.0.0.1:17790");
        std::env::set_var("HW_HEAD_MGMT_ENDPOINT", "127.0.0.1:17788");
        std::env::set_var("HW_HEAD_HTTP_ADDR", "127.0.0.1:18080");

        let info = discover(&paths);
        assert_eq!(info.head_capable, Some(true));
        assert_eq!(info.head_node_id, Some(expected_node_id));
        assert_eq!(info.head_pubkey.as_deref(), Some(pub_hex_lower.as_str()));
        assert_eq!(info.head_raft_addr.as_deref(), Some("127.0.0.1:17790"));
        assert_eq!(info.head_mgmt_endpoint.as_deref(), Some("127.0.0.1:17788"));
        assert_eq!(info.head_http_addr.as_deref(), Some("127.0.0.1:18080"));

        // Explicit HW_HEAD_NODE_ID >= 1 overrides static.pub derivation.
        std::env::set_var("HW_HEAD_NODE_ID", "99");
        let overridden = discover(&paths);
        assert_eq!(overridden.head_node_id, Some(99));

        // Invalid HW_HEAD_NODE_ID (0) falls back to static.pub derivation.
        std::env::set_var("HW_HEAD_NODE_ID", "0");
        let fallback = discover(&paths);
        assert_eq!(fallback.head_node_id, Some(expected_node_id));

        // Corrupt head.pub leaves all head_* fields None.
        fs::write(head_dir.join("head.pub"), "not-valid-hex\n").unwrap();
        let corrupt = discover(&paths);
        assert_no_head_info(&corrupt);
    }

    #[test]
    fn discover_head_requires_128mib_ram_without_state_dir_override() {
        let _lock = HEAD_ENV_LOCK.lock().unwrap();
        let _guard = HeadEnvGuard::clear_all();

        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::new(dir.path().to_str().unwrap());
        let head_bin = dir.path().join("usr/sbin/head");
        fs::create_dir_all(head_bin.parent().unwrap()).unwrap();
        fs::write(&head_bin, b"stub").unwrap();

        let head_dir = paths.root.join("head");
        fs::create_dir_all(&head_dir).unwrap();
        let pub_hex = "cd".repeat(32);
        fs::write(head_dir.join("head.pub"), format!("{pub_hex}\n")).unwrap();

        let id_dir = paths.root.join("identity");
        fs::create_dir_all(&id_dir).unwrap();
        let static_pub = [0x24u8; 32];
        fs::write(id_dir.join("static.pub"), static_pub).unwrap();
        let expected_node_id = headwire_proto::id::node_id_from_pubkey(&static_pub);

        fs::create_dir_all(paths.meminfo.parent().unwrap()).unwrap();
        fs::write(&paths.meminfo, "MemTotal:         131071 kB\n").unwrap();
        let low_ram = discover(&paths);
        assert_no_head_info(&low_ram);

        fs::write(&paths.meminfo, "MemTotal:         131072 kB\n").unwrap();
        let enough_ram = discover(&paths);
        assert_eq!(enough_ram.head_capable, Some(true));
        assert_eq!(enough_ram.head_node_id, Some(expected_node_id));
        assert_eq!(enough_ram.head_pubkey.as_deref(), Some(pub_hex.as_str()));
        assert_eq!(enough_ram.head_raft_addr, None);
        assert_eq!(enough_ram.head_mgmt_endpoint, None);
        assert_eq!(enough_ram.head_http_addr, None);
    }

    #[test]
    fn discover_includes_dpp_pub_when_present() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::new(dir.path().to_str().unwrap());
        let id = identity::load_or_create(&paths.root).unwrap();
        let info = discover(&paths);
        assert_eq!(info.dpp_netaccesskey_pub, Some(id.dpp_pub_hex.clone()));
        let val = serde_json::to_value(&info).unwrap();
        assert_eq!(val["dpp_netaccesskey_pub"], id.dpp_pub_hex);
    }

    #[test]
    fn discover_reads_meminfo_and_marks_degraded_below_64mib() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::new(dir.path().to_str().unwrap());

        // Without /proc/meminfo, fields are omitted.
        let empty = discover(&paths);
        assert_eq!(empty.memtotal_kb, None);
        assert_eq!(empty.degraded, None);
        let val = serde_json::to_value(&empty).unwrap();
        assert!(val.get("memtotal_kb").is_none());
        assert!(val.get("degraded").is_none());

        // Below 65536 KiB -> degraded = true.
        fs::create_dir_all(paths.meminfo.parent().unwrap()).unwrap();
        fs::write(
            &paths.meminfo,
            "MemTotal:          65535 kB\nMemFree:           12345 kB\n",
        )
        .unwrap();
        let low = discover(&paths);
        assert_eq!(low.memtotal_kb, Some(65_535));
        assert_eq!(low.degraded, Some(true));

        // Exactly 65536 KiB -> degraded = false.
        fs::write(&paths.meminfo, "MemTotal:          65536 kB\n").unwrap();
        let ok = discover(&paths);
        assert_eq!(ok.memtotal_kb, Some(65_536));
        assert_eq!(ok.degraded, Some(false));
    }

    #[test]
    fn discover_parses_openwrt_release_and_os_release_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::new(dir.path().to_str().unwrap());
        fs::create_dir_all(paths.board_json.parent().unwrap()).unwrap();
        fs::write(
            &paths.board_json,
            r#"{ "model": { "id": "glinet,gl-mt3000" } }"#,
        )
        .unwrap();

        // /etc/openwrt_release preferred.
        fs::write(
            &paths.openwrt_release,
            "DISTRIB_ID='OpenWrt'\nDISTRIB_RELEASE='25.12.6'\nDISTRIB_REVISION='r28000-abcdef'\nDISTRIB_TARGET='mediatek/filogic'\n",
        )
        .unwrap();
        let info = discover(&paths);
        assert_eq!(info.target.as_deref(), Some("mediatek/filogic"));
        assert_eq!(info.profile.as_deref(), Some("glinet_gl-mt3000"));
        assert_eq!(
            info.firmware_version.as_deref(),
            Some("25.12.6 (r28000-abcdef)")
        );

        // Fallback to /etc/os-release when openwrt_release is absent.
        fs::remove_file(&paths.openwrt_release).unwrap();
        fs::write(
            &paths.os_release,
            "NAME=\"OpenWrt\"\nVERSION_ID=\"25.12.5\"\nOPENWRT_BOARD=\"mediatek/filogic\"\n",
        )
        .unwrap();
        let info2 = discover(&paths);
        assert_eq!(info2.target.as_deref(), Some("mediatek/filogic"));
        assert_eq!(info2.profile.as_deref(), Some("glinet_gl-mt3000"));
        assert_eq!(info2.firmware_version.as_deref(), Some("25.12.5"));
    }

    #[test]
    fn parse_oom_kills_and_rstp_tc_and_rollback_in_telemetry() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::new(dir.path().to_str().unwrap());
        fs::create_dir_all(paths.meminfo.parent().unwrap()).unwrap();
        fs::create_dir_all(paths.oom_log.parent().unwrap()).unwrap();
        fs::create_dir_all(paths.bridge_tc.parent().unwrap()).unwrap();

        fs::write(
            &paths.meminfo,
            "MemTotal:         131072 kB\nMemAvailable:      65536 kB\n",
        )
        .unwrap();
        fs::write(
            &paths.oom_log,
            "[12.3] Out of memory: Killed process 421 (hostapd) total-vm:12000kB\n\
             [15.0] Killed process 999 (dnsmasq) anon-rss:4096kB\n\
             [18.1] Out of memory: Killed process 1234 (hostapd) total-vm:13000kB\n\
             [19.0] unrelated kernel line\n",
        )
        .unwrap();
        fs::write(&paths.bridge_tc, "3\n").unwrap();
        fs::create_dir_all(&paths.root).unwrap();
        crate::safety::rollback_record(&paths, "confirm_timeout").unwrap();

        let tel = collect_telemetry(&paths);
        assert_eq!(tel.memtotal_kb, Some(131_072));
        assert_eq!(tel.memavailable_kb, Some(65_536));
        assert_eq!(tel.degraded, Some(false));
        assert_eq!(tel.oom_kill_count, 3);
        assert_eq!(
            tel.oom_kills,
            vec![
                OomKillEntry {
                    process: "dnsmasq".to_string(),
                    count: 1,
                },
                OomKillEntry {
                    process: "hostapd".to_string(),
                    count: 2,
                },
            ]
        );
        assert_eq!(tel.rstp_tc_count, 3);
        assert_eq!(tel.rollback_count, 1);
        assert_eq!(tel.last_rollback_reason.as_deref(), Some("confirm_timeout"));

        // vmstat overrides OOM total count and headwire.rstp_tc overrides bridge sysfs.
        fs::write(&paths.vmstat, "nr_free_pages 100\noom_kill 9\n").unwrap();
        fs::write(&paths.rstp_tc, "7\n").unwrap();
        let tel2 = collect_telemetry(&paths);
        assert_eq!(tel2.oom_kill_count, 9);
        assert_eq!(tel2.rstp_tc_count, 7);
    }

    #[test]
    fn telemetry_drift_detection_clean_gateway_modified_and_missing() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::new(dir.path().to_str().unwrap());
        fs::create_dir_all(&paths.etc_config_dir).unwrap();
        fs::create_dir_all(paths.running.as_path()).unwrap();

        let net_base = b"config interface loopback\n";
        let dhcp_base = b"config dnsmasq\n\toption ignore 1\n";
        let dhcp_gw = b"config dnsmasq\n\toption authoritative 1\n";
        let fw_base = b"config defaults\n";
        let fw_gw = b"config defaults\n\toption masq 1\n";

        let mut files = BTreeMap::new();
        files.insert(
            "config/network".to_string(),
            hex::encode(Sha256::digest(net_base)),
        );
        files.insert(
            "config/dhcp".to_string(),
            hex::encode(Sha256::digest(dhcp_base)),
        );
        files.insert(
            "gateway/dhcp".to_string(),
            hex::encode(Sha256::digest(dhcp_gw)),
        );
        files.insert(
            "config/firewall".to_string(),
            hex::encode(Sha256::digest(fw_base)),
        );
        files.insert(
            "gateway/firewall".to_string(),
            hex::encode(Sha256::digest(fw_gw)),
        );
        let manifest = serde_json::json!({
            "generation": 42,
            "wire_id": "010203040506",
            "files": files,
        });
        fs::write(
            paths.running.join("manifest.json"),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();

        // Clean non-gateway node.
        fs::write(paths.etc_config_dir.join("network"), net_base).unwrap();
        fs::write(paths.etc_config_dir.join("dhcp"), dhcp_base).unwrap();
        fs::write(paths.etc_config_dir.join("firewall"), fw_base).unwrap();
        let clean = collect_telemetry(&paths);
        assert_eq!(clean.config_generation, Some(42));
        assert!(!clean.config_drifted);
        assert!(clean.drifted_files.is_empty());

        // Promoted gateway using gateway/dhcp and gateway/firewall is NOT drifted.
        fs::write(paths.etc_config_dir.join("dhcp"), dhcp_gw).unwrap();
        fs::write(paths.etc_config_dir.join("firewall"), fw_gw).unwrap();
        let gw = collect_telemetry(&paths);
        assert!(!gw.config_drifted);
        assert!(gw.drifted_files.is_empty());

        // Modified network and missing firewall are reported as drifted.
        fs::write(paths.etc_config_dir.join("network"), b"tampered\n").unwrap();
        fs::remove_file(paths.etc_config_dir.join("firewall")).unwrap();
        let drifted = collect_telemetry(&paths);
        assert!(drifted.config_drifted);
        assert_eq!(
            drifted.drifted_files,
            vec!["config/firewall".to_string(), "config/network".to_string()]
        );
    }

    fn mock_ubus_pair() -> (UbusConn, std::os::unix::net::UnixStream) {
        use headwire_proto::ubus::{encode_wire_msg, UBUS_MSG_HELLO};
        use std::io::Write;
        let (a, mut b) = std::os::unix::net::UnixStream::pair().unwrap();
        let hello = encode_wire_msg(UBUS_MSG_HELLO, 0, 42, &[]);
        b.write_all(&hello).unwrap();
        let conn = UbusConn::from_stream(a).unwrap();
        (conn, b)
    }

    fn read_ubus_reply(peer: &mut std::os::unix::net::UnixStream) -> (Option<Value>, i32) {
        use headwire_proto::ubus::{
            decode_msg, read_wire_msg, UBUS_ATTR_DATA, UBUS_ATTR_STATUS, UBUS_MSG_DATA,
            UBUS_MSG_STATUS,
        };
        let mut data = None;
        loop {
            let msg = read_wire_msg(peer).unwrap();
            match msg.hdr.typ {
                UBUS_MSG_DATA => {
                    let attr = msg.attrs.iter().find(|a| a.id == UBUS_ATTR_DATA).unwrap();
                    let map = decode_msg(&attr.payload).unwrap();
                    data = Some(Value::Object(map));
                }
                UBUS_MSG_STATUS => {
                    let attr = msg.attrs.iter().find(|a| a.id == UBUS_ATTR_STATUS).unwrap();
                    let code = i32::from_be_bytes(attr.payload[..4].try_into().unwrap());
                    return (data, code);
                }
                other => panic!("unexpected ubus msg type {other}"),
            }
        }
    }

    fn write_test_seed(paths: &Paths, site_id: &str, head_verify: [u8; 32], pin: [u8; 32]) {
        fs::create_dir_all(&paths.root).unwrap();
        let seed_json = serde_json::json!({
            "site_id": site_id,
            "head_endpoints": ["10.0.0.1:7788"],
            "head_statics": [hex::encode(pin)],
            "head_verify": hex::encode(head_verify),
        });
        fs::write(
            paths.root.join("bootstrap.json"),
            serde_json::to_vec(&seed_json).unwrap(),
        )
        .unwrap();
    }

    #[test]
    fn ubus_update_heads_and_heads_status_handlers() {
        use base64::engine::general_purpose::STANDARD as B64_STANDARD;
        use base64::Engine;
        use ed25519_dalek::SigningKey;
        use headwire_proto::id::site_id8;
        use headwire_proto::signed_list::{serialize_heads, sign, HeadEntry};

        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::new(dir.path().to_str().unwrap());
        let sk = SigningKey::from_bytes(&[0x55; 32]);
        write_test_seed(
            &paths,
            "site-ubus",
            sk.verifying_key().to_bytes(),
            [0x11; 32],
        );

        let seed = agent::seed::load(&paths.root.join("bootstrap.json")).unwrap();
        let ctrl = AgentControl::new(paths.heads_signed.clone());
        ctrl.initialize_from_seed(&seed);

        let (mut conn, mut peer) = mock_ubus_pair();

        // Initial heads_status reflects bootstrap.json (version 0).
        let req = InvokeRequest {
            seq: 1,
            peer: 99,
            obj_id: 7,
            method: "heads_status".to_string(),
            args: Map::new(),
            no_reply: false,
            user: None,
            group: None,
        };
        handle_invoke(&paths, Some(&ctrl), &mut conn, &req).unwrap();
        let (data, status) = read_ubus_reply(&mut peer);
        assert_eq!(status, STATUS_OK);
        assert_eq!(
            data.unwrap(),
            json!({
                "version": 0,
                "count": 1,
                "endpoints": ["10.0.0.1:7788"],
            })
        );

        // Oversized base64 payload (> 64 KiB) is rejected.
        let mut big_args = Map::new();
        big_args.insert(
            "blob_b64".to_string(),
            json!(B64_STANDARD.encode(vec![0u8; HW_HEADS_BLOB_MAX + 1])),
        );
        let req_big = InvokeRequest {
            seq: 2,
            peer: 99,
            obj_id: 7,
            method: "update_heads".to_string(),
            args: big_args,
            no_reply: false,
            user: None,
            group: None,
        };
        handle_invoke(&paths, Some(&ctrl), &mut conn, &req_big).unwrap();
        let (data, status) = read_ubus_reply(&mut peer);
        assert!(data.is_none());
        assert_eq!(status, STATUS_INVALID_ARGUMENT);

        // Valid signed v3 update succeeds and updates heads_status.
        let entries = vec![
            HeadEntry {
                head_id: [1; 6],
                pub_key: [0x22; 32],
                endpoint: "10.0.0.2:7788".to_string(),
            },
            HeadEntry {
                head_id: [2; 6],
                pub_key: [0x33; 32],
                endpoint: "[fd00::3]:7789".to_string(),
            },
        ];
        let blob = sign(&sk, serialize_heads(site_id8("site-ubus"), 3, &entries));
        let mut args = Map::new();
        args.insert("blob_b64".to_string(), json!(B64_STANDARD.encode(&blob)));
        let req_upd = InvokeRequest {
            seq: 3,
            peer: 99,
            obj_id: 7,
            method: "update_heads".to_string(),
            args: args.clone(),
            no_reply: false,
            user: None,
            group: None,
        };
        handle_invoke(&paths, Some(&ctrl), &mut conn, &req_upd).unwrap();
        let (data, status) = read_ubus_reply(&mut peer);
        assert_eq!(status, STATUS_OK);
        assert_eq!(
            data.unwrap(),
            json!({
                "updated": true,
                "version": 3,
                "count": 2,
            })
        );

        // Re-sending identical blob returns updated=false.
        let req_idem = InvokeRequest {
            seq: 4,
            peer: 99,
            obj_id: 7,
            method: "update_heads".to_string(),
            args,
            no_reply: false,
            user: None,
            group: None,
        };
        handle_invoke(&paths, Some(&ctrl), &mut conn, &req_idem).unwrap();
        let (data, status) = read_ubus_reply(&mut peer);
        assert_eq!(status, STATUS_OK);
        assert_eq!(
            data.unwrap(),
            json!({
                "updated": false,
                "version": 3,
                "count": 2,
            })
        );

        // Offline (--safety-only) path sees persisted v3 and rejects rollback v2.
        handle_invoke(&paths, None, &mut conn, &req).unwrap();
        let (data, status) = read_ubus_reply(&mut peer);
        assert_eq!(status, STATUS_OK);
        assert_eq!(
            data.unwrap(),
            json!({
                "version": 3,
                "count": 2,
                "endpoints": ["10.0.0.2:7788", "[fd00::3]:7789"],
            })
        );

        let v2 = sign(&sk, serialize_heads(site_id8("site-ubus"), 2, &entries));
        let mut v2_args = Map::new();
        v2_args.insert("blob_b64".to_string(), json!(B64_STANDARD.encode(&v2)));
        let req_rb = InvokeRequest {
            seq: 5,
            peer: 99,
            obj_id: 7,
            method: "update_heads".to_string(),
            args: v2_args,
            no_reply: false,
            user: None,
            group: None,
        };
        handle_invoke(&paths, None, &mut conn, &req_rb).unwrap();
        let (data, status) = read_ubus_reply(&mut peer);
        assert!(data.is_none());
        assert_eq!(status, STATUS_INVALID_ARGUMENT);
    }
}
