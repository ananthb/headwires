//! Configuration, paths, identity, signed peer list, and role eligibility
//! for `headwire-fabric` (design §2.2, §3, §5.2, §5.10, §5.12).

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::net::Ipv6Addr;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use blake2::{Blake2s256, Digest};
use headwire_proto::id::{site_id8, wire_id};
use headwire_proto::noise::{bytes_equal_32, generate_keypair, keypair_from_private, Keypair};
use headwire_proto::signed_list::verify_wires_bytes;
use serde::{Deserialize, Serialize};
use zeroize::Zeroize;

/// §2.2 RAM eligibility thresholds in KiB (exact binary MiB).
pub const GATEWAY_MIN_MEM_KB: u64 = 131_072; // 128 MiB
pub const PARENT_MIN_MEM_KB: u64 = 65_536; // 64 MiB

/// Default management VLAN used only if omitted from both UCI and `bootstrap.json`.
const DEFAULT_MGMT_VLAN: u16 = 99;

/// All filesystem paths owned or read by `headwire-fabric`, rooted at `HW_PREFIX`.
#[derive(Debug, Clone)]
pub struct FabricPaths {
    pub prefix: String,
    pub root: PathBuf,
    pub bootstrap: PathBuf,
    pub identity_dir: PathBuf,
    pub static_key: PathBuf,
    pub static_pub: PathBuf,
    pub wires_signed: PathBuf,
    pub headwire_uci: PathBuf,
    pub network_uci: PathBuf,
    pub board_json: PathBuf,
    pub meminfo: PathBuf,
    pub gateway_active: PathBuf,
    pub gateway_running_active: PathBuf,
    pub run_dir: PathBuf,
    pub dns_servers: PathBuf,
    pub bridge_state: PathBuf,
    pub wan_up_file: PathBuf,
    pub promote_bin: PathBuf,
    pub demote_bin: PathBuf,
    pub degrade_bin: PathBuf,
    pub ip_bin: PathBuf,
    pub bridge_bin: PathBuf,
    pub ubus_sock: PathBuf,
    pub sys_class_net: PathBuf,
}

impl FabricPaths {
    /// Resolves `HW_PREFIX` from the runtime environment, falling back to a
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
        let ip_bin = std::env::var("HW_IP_BIN")
            .ok()
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                if p.is_empty() {
                    PathBuf::from("ip")
                } else {
                    join("/sbin/ip")
                }
            });
        let bridge_bin = std::env::var("HW_BRIDGE_BIN")
            .ok()
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                if p.is_empty() {
                    PathBuf::from("bridge")
                } else {
                    join("/sbin/bridge")
                }
            });

        Self {
            prefix: p.clone(),
            root: join("/etc/headwire"),
            bootstrap: join("/etc/headwire/bootstrap.json"),
            identity_dir: join("/etc/headwire/identity"),
            static_key: join("/etc/headwire/identity/static.key"),
            static_pub: join("/etc/headwire/identity/static.pub"),
            wires_signed: join("/etc/headwire/wires.signed"),
            headwire_uci: join("/etc/config/headwire"),
            network_uci: join("/etc/config/network"),
            board_json: join("/etc/board.json"),
            meminfo: join("/proc/meminfo"),
            gateway_active: join("/etc/headwire/gateway/active"),
            gateway_running_active: join("/etc/headwire/config/running/gateway/active"),
            run_dir: join("/var/run/headwire"),
            dns_servers: join("/var/run/headwire/dns.servers"),
            bridge_state: join("/var/run/headwire-fabric.bridge.json"),
            wan_up_file: join("/var/run/headwire.wan_up"),
            promote_bin: join("/sbin/headwire-promote"),
            demote_bin: join("/sbin/headwire-demote"),
            degrade_bin: join("/sbin/headwire-degrade"),
            ip_bin,
            bridge_bin,
            ubus_sock: join("/var/run/ubus/ubus.sock"),
            sys_class_net: join("/sys/class/net"),
        }
    }

    /// Overrides the state directory (equivalent to `-d <state_dir>`).
    pub fn with_state_dir(mut self, dir: &Path) -> Self {
        self.root = dir.to_path_buf();
        self.bootstrap = dir.join("bootstrap.json");
        self.identity_dir = dir.join("identity");
        self.static_key = self.identity_dir.join("static.key");
        self.static_pub = self.identity_dir.join("static.pub");
        self.wires_signed = dir.join("wires.signed");
        self.gateway_active = dir.join("gateway/active");
        self.gateway_running_active = dir.join("config/running/gateway/active");
        self
    }

    /// True when running under a non-empty `HW_PREFIX` sandbox/test root.
    pub fn is_prefixed(&self) -> bool {
        !self.prefix.is_empty()
    }

    /// Returns true if the sole-gateway marker (`gateway/active`, §5.9) is present.
    pub fn sole_gateway_active(&self) -> bool {
        self.gateway_active.exists() || self.gateway_running_active.exists()
    }
}

/// Atomically writes `data` to `path` via `<path>.tmp`, `sync_all`, and `rename(2)`.
pub fn write_atomic(path: &Path, data: &[u8], mode: u32) -> Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .with_context(|| format!("create directory {}", parent.display()))?;
        }
    }
    let tmp = PathBuf::from(format!("{}.tmp", path.display()));
    let res = (|| -> Result<()> {
        let mut f = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(mode)
            .open(&tmp)
            .with_context(|| format!("open {}", tmp.display()))?;
        f.write_all(data)
            .with_context(|| format!("write {}", tmp.display()))?;
        f.sync_all()
            .with_context(|| format!("sync {}", tmp.display()))?;
        drop(f);
        fs::rename(&tmp, path)
            .with_context(|| format!("rename {} -> {}", tmp.display(), path.display()))?;
        Ok(())
    })();
    if res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    res
}

/// Public fields read from `bootstrap.json` by `headwire-fabric`.
#[derive(Debug, Clone)]
pub struct FabricBootstrap {
    pub site_id: String,
    pub site8: [u8; 8],
    pub head_verify: [u8; 32],
    pub mgmt_vlan: Option<u16>,
}

#[derive(Deserialize)]
struct RawBootstrap {
    site_id: Option<String>,
    head_verify: Option<String>,
    mgmt_vlan: Option<i32>,
}

fn decode_hex_32(s: &str) -> Option<[u8; 32]> {
    if s.len() != 64 {
        return None;
    }
    let bytes = hex::decode(s).ok()?;
    let mut out = [0u8; 32];
    out.copy_from_slice(&bytes);
    Some(out)
}

pub fn load_bootstrap(path: &Path) -> Result<FabricBootstrap> {
    let raw_bytes = fs::read(path)
        .with_context(|| format!("bootstrap {} missing or unreadable", path.display()))?;
    let raw: RawBootstrap = serde_json::from_slice(&raw_bytes)
        .with_context(|| format!("bootstrap {} is not valid JSON", path.display()))?;

    let site_id = raw
        .site_id
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow::anyhow!("bootstrap lacks site_id"))?;
    let raw_verify = raw
        .head_verify
        .ok_or_else(|| anyhow::anyhow!("bootstrap lacks head_verify"))?;
    let head_verify = decode_hex_32(raw_verify.trim())
        .ok_or_else(|| anyhow::anyhow!("head_verify is not 32 hex bytes"))?;
    let mgmt_vlan = match raw.mgmt_vlan {
        Some(v) => {
            if !(2..=4094).contains(&v) {
                bail!("bootstrap mgmt_vlan {v} out of range (2-4094)");
            }
            Some(v as u16)
        }
        None => None,
    };

    let site8 = site_id8(&site_id);
    Ok(FabricBootstrap {
        site_id,
        site8,
        head_verify,
        mgmt_vlan,
    })
}

/// Device X25519 static identity loaded from `/etc/headwire/identity/`.
#[derive(Clone)]
pub struct FabricIdentity {
    pub keypair: Keypair,
    pub wire_id: [u8; 6],
}

fn read_exact_32(path: &Path) -> Option<[u8; 32]> {
    let data = fs::read(path).ok()?;
    if data.len() != 32 {
        return None;
    }
    let mut out = [0u8; 32];
    out.copy_from_slice(&data);
    Some(out)
}

/// Loads `static.key` / `static.pub`, generating and persisting a fresh pair
/// if `static.key` is absent or malformed (invariant 8).
pub fn load_or_create_identity(paths: &FabricPaths) -> Result<FabricIdentity> {
    let keypair = match read_exact_32(&paths.static_key) {
        Some(mut priv_bytes) => {
            let kp = keypair_from_private(priv_bytes);
            priv_bytes.zeroize();
            kp
        }
        None => {
            let kp = generate_keypair();
            write_atomic(&paths.static_key, &kp.private, 0o600).with_context(|| {
                format!("cannot persist identity at {}", paths.static_key.display())
            })?;
            kp
        }
    };

    let matches_pub = read_exact_32(&paths.static_pub)
        .is_some_and(|existing| bytes_equal_32(&existing, &keypair.public));
    if !matches_pub {
        write_atomic(&paths.static_pub, &keypair.public, 0o644)
            .with_context(|| format!("cannot persist {}", paths.static_pub.display()))?;
    }

    let wid = wire_id(&keypair.public);
    Ok(FabricIdentity {
        keypair,
        wire_id: wid,
    })
}

/// Role eligibility flags derived solely from `MemTotal` (§2.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoleEligibility {
    pub memtotal_kb: u64,
    pub gateway_eligible: bool,
    pub parent_eligible: bool,
    pub degraded: bool,
}

impl RoleEligibility {
    pub fn from_memtotal_kb(memtotal_kb: u64) -> Self {
        Self {
            memtotal_kb,
            gateway_eligible: memtotal_kb >= GATEWAY_MIN_MEM_KB,
            parent_eligible: memtotal_kb >= PARENT_MIN_MEM_KB,
            degraded: memtotal_kb < PARENT_MIN_MEM_KB,
        }
    }
}

/// Parses `MemTotal:` (in KiB) from `/proc/meminfo` text.
pub fn parse_meminfo_total_kb(raw: &str) -> Option<u64> {
    for line in raw.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("MemTotal:") {
            let num = rest.split_whitespace().next()?;
            return num.parse::<u64>().ok();
        }
    }
    None
}

/// Reads `MemTotal` from `<HW_PREFIX>/proc/meminfo`, allowing `HW_MEMTOTAL_KB`
/// override strictly when `HW_PREFIX` is non-empty (tests only).
pub fn read_role_eligibility(paths: &FabricPaths) -> RoleEligibility {
    if paths.is_prefixed() {
        if let Ok(val) = std::env::var("HW_MEMTOTAL_KB") {
            if let Ok(kb) = val.trim().parse::<u64>() {
                return RoleEligibility::from_memtotal_kb(kb);
            }
        }
    }
    let kb = fs::read_to_string(&paths.meminfo)
        .ok()
        .and_then(|raw| parse_meminfo_total_kb(&raw))
        .unwrap_or_else(|| {
            eprintln!(
                "headwire-fabric: warning: could not read MemTotal from {}; defaulting ineligible",
                paths.meminfo.display()
            );
            0
        });
    RoleEligibility::from_memtotal_kb(kb)
}

/// Adoption policy for unknown peers on wired/wireless fabric links (§5.11).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AdoptionPolicy {
    #[default]
    Open,
    Strict,
}

impl AdoptionPolicy {
    pub fn as_str(self) -> &'static str {
        match self {
            AdoptionPolicy::Open => "open",
            AdoptionPolicy::Strict => "strict",
        }
    }
}

/// Parsed `/etc/config/headwire` settings consumed by `headwire-fabric`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FabricUciConfig {
    pub site_id: Option<String>,
    pub mgmt_vlan: Option<u16>,
    pub meshing: bool,
    pub adoption: AdoptionPolicy,
    pub wan_port: Option<String>,
    pub uplinks: Vec<String>,
    pub vlans: Vec<u16>,
    pub port_profiles: BTreeMap<String, String>,
    pub profiles: BTreeMap<String, u16>,
}

impl FabricUciConfig {
    /// Returns the untagged PVID for an access port (defaults to implicit VLAN 1, §5.12).
    pub fn pvid_for_port(&self, port: &str) -> u16 {
        self.port_profiles
            .get(port)
            .and_then(|profile| self.profiles.get(profile))
            .copied()
            .filter(|&v| (1..=4094).contains(&v))
            .unwrap_or(1)
    }
}

fn parse_bool_uci(val: &str) -> bool {
    matches!(
        val.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

fn parse_vlan_id(val: &str) -> Option<u16> {
    let v = val.trim().parse::<u16>().ok()?;
    (1..=4094).contains(&v).then_some(v)
}

/// Tokenizes one UCI line, matching `'\''` shell escaping and `#` comments.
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
            } else if c == '\\' {
                chars.next();
                if let Some(esc) = chars.next() {
                    tok.push(esc);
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

enum UciSection {
    Main,
    Port { name: String, profile: String },
    Profile { name: String, pvid: Option<u16> },
    Other,
}

/// Parses `/etc/config/headwire` UCI text.
pub fn parse_headwire_uci(raw: &str) -> FabricUciConfig {
    let mut cfg = FabricUciConfig::default();
    let mut cur = UciSection::Other;
    let mut vlans = BTreeSet::new();

    let flush = |sec: UciSection, cfg: &mut FabricUciConfig| match sec {
        UciSection::Port { name, profile } => {
            if !name.is_empty() && !profile.is_empty() {
                cfg.port_profiles.insert(name, profile);
            }
        }
        UciSection::Profile { name, pvid } => {
            if !name.is_empty() {
                if let Some(p) = pvid {
                    cfg.profiles.insert(name, p);
                }
            }
        }
        UciSection::Main | UciSection::Other => {}
    };

    for line in raw.lines() {
        let tokens = tokenize_uci_line(line);
        if tokens.is_empty() {
            continue;
        }
        match tokens[0].as_str() {
            "config" => {
                flush(std::mem::replace(&mut cur, UciSection::Other), &mut cfg);
                let stype = tokens.get(1).map(String::as_str).unwrap_or("");
                let sname = tokens.get(2).cloned().unwrap_or_default();
                cur = match stype {
                    "headwire" => UciSection::Main,
                    "port" => UciSection::Port {
                        name: String::new(),
                        profile: String::new(),
                    },
                    "profile" => UciSection::Profile {
                        name: sname,
                        pvid: None,
                    },
                    _ => UciSection::Other,
                };
            }
            "option" if tokens.len() >= 3 => {
                let key = tokens[1].as_str();
                let val = tokens[2].as_str();
                match &mut cur {
                    UciSection::Main => match key {
                        "site_id" if !val.is_empty() => cfg.site_id = Some(val.to_string()),
                        "mgmt_vlan" => {
                            if let Some(v) = parse_vlan_id(val).filter(|&v| v >= 2) {
                                cfg.mgmt_vlan = Some(v);
                            }
                        }
                        "meshing" => cfg.meshing = parse_bool_uci(val),
                        "adoption" => {
                            cfg.adoption = if val.eq_ignore_ascii_case("strict") {
                                AdoptionPolicy::Strict
                            } else {
                                AdoptionPolicy::Open
                            };
                        }
                        "wan_port" if !val.is_empty() => cfg.wan_port = Some(val.to_string()),
                        _ => {}
                    },
                    UciSection::Port { name, profile } => match key {
                        "name" => *name = val.to_string(),
                        "profile" => *profile = val.to_string(),
                        _ => {}
                    },
                    UciSection::Profile { pvid, .. } => {
                        if key == "pvid" {
                            *pvid = parse_vlan_id(val);
                        }
                    }
                    UciSection::Other => {}
                }
            }
            "list" if tokens.len() >= 3 => {
                let key = tokens[1].as_str();
                let val = tokens[2].as_str();
                if let UciSection::Main = cur {
                    match key {
                        "uplink" if !val.is_empty() => cfg.uplinks.push(val.to_string()),
                        "vlan" => {
                            if let Some(v) = parse_vlan_id(val) {
                                vlans.insert(v);
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    flush(cur, &mut cfg);
    cfg.vlans = vlans.into_iter().collect();
    cfg
}

/// Parses `config bridge-vlan` sections belonging to `br-fabric` from `/etc/config/network`.
pub fn parse_network_bridge_vlans(raw: &str) -> Vec<u16> {
    let mut vlans = BTreeSet::new();
    let mut in_bv = false;
    let mut device: Option<String> = None;
    let mut vlan: Option<u16> = None;

    let flush =
        |in_bv: bool, device: &Option<String>, vlan: Option<u16>, out: &mut BTreeSet<u16>| {
            if in_bv && device.as_deref() == Some("br-fabric") {
                if let Some(v) = vlan {
                    out.insert(v);
                }
            }
        };

    for line in raw.lines() {
        let tokens = tokenize_uci_line(line);
        if tokens.is_empty() {
            continue;
        }
        match tokens[0].as_str() {
            "config" => {
                flush(in_bv, &device, vlan, &mut vlans);
                in_bv = tokens.get(1).map(String::as_str) == Some("bridge-vlan");
                device = None;
                vlan = None;
            }
            "option" if in_bv && tokens.len() >= 3 => match tokens[1].as_str() {
                "device" => device = Some(tokens[2].clone()),
                "vlan" => vlan = parse_vlan_id(&tokens[2]),
                _ => {}
            },
            _ => {}
        }
    }
    flush(in_bv, &device, vlan, &mut vlans);
    vlans.into_iter().collect()
}

#[derive(Debug, Default, Deserialize)]
struct BoardJson {
    #[serde(default)]
    network: Option<BoardNetwork>,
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

/// Parses LAN port names from `/etc/board.json`, excluding `wan_port` and any
/// ports explicitly listed under `network.wan`.
pub fn parse_board_lan_ports(raw: &str, wan_port: Option<&str>) -> Vec<String> {
    let Ok(parsed) = serde_json::from_str::<BoardJson>(raw) else {
        return Vec::new();
    };
    let Some(net) = parsed.network else {
        return Vec::new();
    };

    let mut excluded = BTreeSet::new();
    if let Some(w) = wan_port.map(str::trim).filter(|s| !s.is_empty()) {
        excluded.insert(w.to_string());
    }
    if let Some(wan) = net.wan {
        if let Some(d) = wan
            .device
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            excluded.insert(d.to_string());
        } else {
            for p in wan.ports {
                let t = p.trim();
                if !t.is_empty() {
                    excluded.insert(t.to_string());
                }
            }
        }
    }

    let mut lan_ports = BTreeSet::new();
    if let Some(lan) = net.lan {
        for p in lan.ports {
            let t = p.trim();
            if !t.is_empty() && !excluded.contains(t) {
                lan_ports.insert(t.to_string());
            }
        }
        if lan_ports.is_empty() {
            if let Some(d) = lan
                .device
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                if !excluded.contains(d) {
                    lan_ports.insert(d.to_string());
                }
            }
        }
    }

    lan_ports.into_iter().collect()
}

/// Map of approved `wire_id` -> X25519 static public key from `wires.signed`.
pub type WireKeyMap = BTreeMap<[u8; 6], [u8; 32]>;

/// Verified, monotonically versioned `wires.signed` store (§5.10).
#[derive(Debug, Clone, Default)]
pub struct WiresStore {
    pub raw: Vec<u8>,
    pub version: u64,
    pub entries: WireKeyMap,
}

impl WiresStore {
    /// Loads and verifies `wires.signed` from disk. Missing or invalid files
    /// fail closed to an empty store (version 0).
    pub fn load(path: &Path, head_verify: &[u8; 32], site8: [u8; 8]) -> Self {
        let Ok(raw) = fs::read(path) else {
            return Self::default();
        };
        match verify_wires_bytes(&raw, head_verify, site8, 0) {
            Ok((_, 0)) => {
                eprintln!(
                    "headwire-fabric: ignoring invalid {}: version must be > 0",
                    path.display()
                );
                Self::default()
            }
            Ok((list, version)) => {
                let entries = list.into_iter().map(|e| (e.wire_id, e.pub_key)).collect();
                Self {
                    raw,
                    version,
                    entries,
                }
            }
            Err(e) => {
                eprintln!(
                    "headwire-fabric: ignoring invalid {}: {e:#}",
                    path.display()
                );
                Self::default()
            }
        }
    }

    /// Returns true iff `(peer_id, peer_pub)` matches an authorised entry in `wires.signed`.
    pub fn is_authorized(&self, peer_id: &[u8; 6], peer_pub: &[u8; 32]) -> bool {
        self.entries
            .get(peer_id)
            .is_some_and(|pk| bytes_equal_32(pk, peer_pub))
    }

    /// Verifies a candidate `wires.signed` blob against `head_verify`, `site8`,
    /// and the currently held version.
    ///
    /// Returns `Ok(None)` if the blob is byte-identical to the currently held
    /// verified blob, `Ok(Some((version, entries)))` if strictly newer and valid,
    /// or `Err` on signature/site/format/rollback rejection.
    pub fn verify_candidate(
        &self,
        blob: &[u8],
        head_verify: &[u8; 32],
        site8: [u8; 8],
    ) -> Result<Option<(u64, WireKeyMap)>> {
        if self.version > 0 && blob == self.raw.as_slice() {
            return Ok(None);
        }
        let (list, version) = verify_wires_bytes(blob, head_verify, site8, self.version)?;
        if version == 0 {
            bail!("wires.signed version must be > 0");
        }
        let entries = list.into_iter().map(|e| (e.wire_id, e.pub_key)).collect();
        Ok(Some((version, entries)))
    }

    /// Atomically replaces the in-memory store after verification succeeds.
    pub fn commit(&mut self, blob: Vec<u8>, version: u64, entries: WireKeyMap) {
        self.raw = blob;
        self.version = version;
        self.entries = entries;
    }

    /// Verifies, persists atomically to `path`, and commits `blob`.
    /// Returns `Ok(Some(version))` when updated, `Ok(None)` if identical to held blob.
    pub fn verify_persist_commit(
        &mut self,
        blob: &[u8],
        head_verify: &[u8; 32],
        site8: [u8; 8],
        path: &Path,
    ) -> Result<Option<u64>> {
        let Some((version, entries)) = self.verify_candidate(blob, head_verify, site8)? else {
            return Ok(None);
        };
        write_atomic(path, blob, 0o644)?;
        self.commit(blob.to_vec(), version, entries);
        Ok(Some(version))
    }
}

/// Derives the site's RFC 4193 `/48` prefix from `site_id` (§5.12), matching
/// `head::render::ula_prefix`: `fd` || `BLAKE2s("hw-ula:" || site_id)[..5]`.
pub fn ula_prefix_octets(site_id: &str) -> [u8; 16] {
    let mut hasher = Blake2s256::new();
    hasher.update(b"hw-ula:");
    hasher.update(site_id.as_bytes());
    let sum = hasher.finalize();
    let mut a = [0u8; 16];
    a[0] = 0xfd;
    a[1..6].copy_from_slice(&sum[..5]);
    a
}

/// Computes a WIRE's deterministic management IPv6 address (§5.12), matching
/// `head::render::mgmt_addr`: `<site-prefix>:<mgmt-vlan>::<wire_id>`.
pub fn mgmt_addr_for_wire(site_id: &str, mgmt_vlan: u16, id: &[u8; 6]) -> Ipv6Addr {
    let mut a = ula_prefix_octets(site_id);
    a[6..8].copy_from_slice(&mgmt_vlan.to_be_bytes());
    a[10..16].copy_from_slice(id);
    Ipv6Addr::from(a)
}

/// Resolved runtime configuration for `FabricEngine`.
#[derive(Clone)]
pub struct FabricConfig {
    pub site_id: String,
    pub site8: [u8; 8],
    pub head_verify: [u8; 32],
    pub mgmt_vlan: u16,
    pub meshing: bool,
    pub adoption: AdoptionPolicy,
    pub wan_port: Option<String>,
    pub uplinks: Vec<String>,
    pub vlans: Vec<u16>,
    pub ports: Vec<String>,
    pub port_profiles: BTreeMap<String, String>,
    pub profiles: BTreeMap<String, u16>,
    pub eligibility: RoleEligibility,
    pub identity: FabricIdentity,
    pub sole_gateway_active: bool,
}

impl FabricConfig {
    /// Loads bootstrap, identity, UCI config, `network` fallback, `board.json`,
    /// and `MemTotal` eligibility under `paths`.
    pub fn load(paths: &FabricPaths, cli_ports: Option<&[String]>) -> Result<Self> {
        let boot = load_bootstrap(&paths.bootstrap)?;
        let identity = load_or_create_identity(paths)?;
        let eligibility = read_role_eligibility(paths);
        let mut cfg = Self {
            site_id: boot.site_id,
            site8: boot.site8,
            head_verify: boot.head_verify,
            mgmt_vlan: boot.mgmt_vlan.unwrap_or(DEFAULT_MGMT_VLAN),
            meshing: false,
            adoption: AdoptionPolicy::Open,
            wan_port: None,
            uplinks: Vec::new(),
            vlans: vec![1],
            ports: Vec::new(),
            port_profiles: BTreeMap::new(),
            profiles: BTreeMap::new(),
            eligibility,
            identity,
            sole_gateway_active: paths.sole_gateway_active(),
        };
        cfg.reload_from_disk(paths, boot.mgmt_vlan, cli_ports);
        Ok(cfg)
    }

    /// Reloads `/etc/config/headwire`, `/etc/config/network`, and `/etc/board.json`.
    pub fn reload(&mut self, paths: &FabricPaths, cli_ports: Option<&[String]>) {
        let boot_mgmt = load_bootstrap(&paths.bootstrap)
            .ok()
            .and_then(|b| b.mgmt_vlan);
        self.reload_from_disk(paths, boot_mgmt, cli_ports);
    }

    fn reload_from_disk(
        &mut self,
        paths: &FabricPaths,
        boot_mgmt_vlan: Option<u16>,
        cli_ports: Option<&[String]>,
    ) {
        let uci = fs::read_to_string(&paths.headwire_uci)
            .map(|raw| parse_headwire_uci(&raw))
            .unwrap_or_default();

        self.mgmt_vlan = uci
            .mgmt_vlan
            .or(boot_mgmt_vlan)
            .unwrap_or(DEFAULT_MGMT_VLAN);
        self.meshing = uci.meshing;
        self.adoption = uci.adoption;
        self.wan_port = uci.wan_port.clone();
        self.uplinks = uci.uplinks.clone();
        self.port_profiles = uci.port_profiles.clone();
        self.profiles = uci.profiles.clone();
        self.sole_gateway_active = paths.sole_gateway_active();

        let mut vlans = uci.vlans;
        if vlans.is_empty() {
            if let Ok(net_raw) = fs::read_to_string(&paths.network_uci) {
                vlans = parse_network_bridge_vlans(&net_raw)
                    .into_iter()
                    .filter(|&v| v != self.mgmt_vlan)
                    .collect();
            }
        }
        if vlans.is_empty() {
            vlans.push(1);
        }
        vlans.sort_unstable();
        vlans.dedup();
        self.vlans = vlans;

        let wan_ref = self.wan_port.as_deref();
        let mut ports: Vec<String> = if let Some(explicit) = cli_ports {
            explicit
                .iter()
                .map(|p| p.trim().to_string())
                .filter(|p| !p.is_empty() && wan_ref != Some(p.as_str()))
                .collect()
        } else {
            let from_board = fs::read_to_string(&paths.board_json)
                .map(|raw| parse_board_lan_ports(&raw, wan_ref))
                .unwrap_or_default();
            if !from_board.is_empty() {
                from_board
            } else {
                self.port_profiles
                    .keys()
                    .filter(|p| wan_ref != Some(p.as_str()))
                    .cloned()
                    .collect()
            }
        };
        ports.sort();
        ports.dedup();
        self.ports = ports;
    }

    pub fn pvid_for_port(&self, port: &str) -> u16 {
        self.port_profiles
            .get(port)
            .and_then(|profile| self.profiles.get(profile))
            .copied()
            .filter(|&v| (1..=4094).contains(&v))
            .unwrap_or(1)
    }
}

/// Evaluates whether WAN is currently up:
/// 1. If `<HW_PREFIX>/var/run/headwire.wan_up` exists, read it (`0`/`false`/`down` -> false).
/// 2. Else if `--wan-up` CLI flag was passed -> true.
/// 3. Else if `wan_port` is configured in UCI -> check carrier on `wan_port`.
/// 4. Else false (WAN designation is explicit, never inferred, §5.9).
pub fn read_wan_up<F>(
    paths: &FabricPaths,
    cli_wan_up: bool,
    wan_port: Option<&str>,
    carrier: F,
) -> bool
where
    F: FnOnce(&str) -> bool,
{
    if let Ok(raw) = fs::read_to_string(&paths.wan_up_file) {
        let t = raw.trim().to_ascii_lowercase();
        return !matches!(t.as_str(), "0" | "false" | "down");
    }
    if cli_wan_up {
        return true;
    }
    match wan_port {
        Some(p) if !p.is_empty() => carrier(p),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::SigningKey;
    use headwire_proto::signed_list::{serialize_wires, sign, WireEntry};
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn eligibility_thresholds_match_spec() {
        let small = RoleEligibility::from_memtotal_kb(65_535);
        assert!(!small.gateway_eligible);
        assert!(!small.parent_eligible);
        assert!(small.degraded);

        let mid_low = RoleEligibility::from_memtotal_kb(65_536);
        assert!(!mid_low.gateway_eligible);
        assert!(mid_low.parent_eligible);
        assert!(!mid_low.degraded);

        let mid_high = RoleEligibility::from_memtotal_kb(131_071);
        assert!(!mid_high.gateway_eligible);
        assert!(mid_high.parent_eligible);
        assert!(!mid_high.degraded);

        let big = RoleEligibility::from_memtotal_kb(131_072);
        assert!(big.gateway_eligible);
        assert!(big.parent_eligible);
        assert!(!big.degraded);

        let meminfo = "MemTotal:       262144 kB\nMemFree:        123456 kB\n";
        assert_eq!(parse_meminfo_total_kb(meminfo), Some(262_144));
    }

    #[test]
    fn parses_headwire_uci_network_vlans_and_board_json() {
        let hw_uci = r#"
config headwire 'main'
	option generation '3'
	option site_id 'alpha'
	option mgmt_vlan '99'
	option meshing '1'
	option adoption 'strict'
	option wan_port 'eth1'
	list uplink 'wan'
	list uplink 'wwan'

config port
	option name 'lan1'
	option profile 'iot'

config port
	option name 'lan2'
	option profile 'corp'

config profile 'iot'
	option pvid '20'

config profile 'corp'
	option pvid '10'
"#;
        let parsed = parse_headwire_uci(hw_uci);
        assert_eq!(parsed.site_id.as_deref(), Some("alpha"));
        assert_eq!(parsed.mgmt_vlan, Some(99));
        assert!(parsed.meshing);
        assert_eq!(parsed.adoption, AdoptionPolicy::Strict);
        assert_eq!(parsed.wan_port.as_deref(), Some("eth1"));
        assert_eq!(parsed.uplinks, vec!["wan", "wwan"]);
        assert_eq!(parsed.pvid_for_port("lan1"), 20);
        assert_eq!(parsed.pvid_for_port("lan2"), 10);
        assert_eq!(parsed.pvid_for_port("lan3"), 1);

        let net_uci = r#"
config bridge-vlan
	option device 'br-fabric'
	option vlan '10'

config bridge-vlan
	option device 'br-fabric'
	option vlan '20'

config bridge-vlan
	option device 'br-other'
	option vlan '30'

config bridge-vlan
	option device 'br-fabric'
	option vlan '99'
"#;
        assert_eq!(parse_network_bridge_vlans(net_uci), vec![10, 20, 99]);

        let board = r#"{
            "network": {
                "lan": { "ports": ["lan1", "lan2", "eth1"] },
                "wan": { "device": "eth0" }
            }
        }"#;
        assert_eq!(
            parse_board_lan_ports(board, Some("eth1")),
            vec!["lan1", "lan2"]
        );
    }

    #[test]
    fn uci_shell_single_quote_escaping() {
        let raw = "config headwire 'main'\n\toption site_id 'o'\\''connor'\n";
        let cfg = parse_headwire_uci(raw);
        assert_eq!(cfg.site_id.as_deref(), Some("o'connor"));
    }

    #[test]
    fn wires_store_verifies_persists_and_prevents_rollback() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wires.signed");
        let sk = SigningKey::from_bytes(&[0x31; 32]);
        let vk = sk.verifying_key().to_bytes();
        let site = site_id8("store-test");

        let kp_pk = [0xaa; 32];
        let wid = wire_id(&kp_pk);
        let e = WireEntry {
            wire_id: wid,
            flags: 0,
            pub_key: kp_pk,
        };

        let v2 = sign(&sk, serialize_wires(site, 2, std::slice::from_ref(&e)));
        let v1 = sign(&sk, serialize_wires(site, 1, std::slice::from_ref(&e)));
        let v3_empty = sign(&sk, serialize_wires(site, 3, &[]));

        let mut store = WiresStore::load(&path, &vk, site);
        assert_eq!(store.version, 0);

        assert_eq!(
            store.verify_persist_commit(&v2, &vk, site, &path).unwrap(),
            Some(2)
        );
        assert!(store.is_authorized(&wid, &kp_pk));
        assert!(!store.is_authorized(&wid, &[0xbb; 32]));
        assert_eq!(fs::read(&path).unwrap(), v2);

        // Identical blob is an idempotent no-op.
        assert_eq!(
            store.verify_persist_commit(&v2, &vk, site, &path).unwrap(),
            None
        );

        // Rollback rejected.
        assert!(store.verify_persist_commit(&v1, &vk, site, &path).is_err());

        // Revocation (v3 empty) accepted and persisted.
        assert_eq!(
            store
                .verify_persist_commit(&v3_empty, &vk, site, &path)
                .unwrap(),
            Some(3)
        );
        assert!(!store.is_authorized(&wid, &kp_pk));

        // Reload matches persisted blob.
        let reloaded = WiresStore::load(&path, &vk, site);
        assert_eq!(reloaded.version, 3);
        assert!(reloaded.entries.is_empty());

        // Corrupted file on disk fails closed.
        fs::write(&path, b"corrupt").unwrap();
        let bad = WiresStore::load(&path, &vk, site);
        assert_eq!(bad.version, 0);
    }

    #[test]
    fn wires_store_rejects_version_zero() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wires.signed");
        let sk = SigningKey::from_bytes(&[0x32; 32]);
        let vk = sk.verifying_key().to_bytes();
        let site = site_id8("store-v0");

        let kp_pk = [0xcc; 32];
        let wid = wire_id(&kp_pk);
        let e = WireEntry {
            wire_id: wid,
            flags: 0,
            pub_key: kp_pk,
        };

        let v0 = sign(&sk, serialize_wires(site, 0, std::slice::from_ref(&e)));

        // Loading a signed version-0 blob from disk fails closed.
        fs::write(&path, &v0).unwrap();
        let loaded = WiresStore::load(&path, &vk, site);
        assert_eq!(loaded.version, 0);
        assert!(loaded.entries.is_empty());

        // verify_candidate / verify_persist_commit rejects version 0 even when held version is 0.
        let mut store = WiresStore::default();
        let err = store.verify_candidate(&v0, &vk, site).unwrap_err();
        assert!(format!("{err:#}").contains("version must be > 0"));
        assert!(store.verify_persist_commit(&v0, &vk, site, &path).is_err());
    }

    #[test]
    fn fabric_config_load_and_wan_file() {
        let dir = tempfile::tempdir().unwrap();
        let paths = FabricPaths::new(dir.path().to_str().unwrap());
        let sk = SigningKey::from_bytes(&[0x55; 32]);
        let vk_hex = hex::encode(sk.verifying_key().to_bytes());

        fs::create_dir_all(&paths.root).unwrap();
        fs::create_dir_all(paths.headwire_uci.parent().unwrap()).unwrap();
        fs::create_dir_all(paths.meminfo.parent().unwrap()).unwrap();
        fs::create_dir_all(paths.wan_up_file.parent().unwrap()).unwrap();

        fs::write(
            &paths.bootstrap,
            format!(r#"{{"site_id":"s1","head_verify":"{vk_hex}","mgmt_vlan":99}}"#),
        )
        .unwrap();
        fs::write(
            &paths.network_uci,
            "config bridge-vlan\n\toption device 'br-fabric'\n\toption vlan '10'\n\t\nconfig bridge-vlan\n\toption device 'br-fabric'\n\toption vlan '99'\n",
        )
        .unwrap();
        fs::write(
            &paths.board_json,
            r#"{"network":{"lan":{"ports":["lan1","lan2"]},"wan":{"device":"eth1"}}}"#,
        )
        .unwrap();
        fs::write(&paths.meminfo, "MemTotal: 262144 kB\n").unwrap();

        let cfg = FabricConfig::load(&paths, None).unwrap();
        assert_eq!(cfg.site_id, "s1");
        assert_eq!(cfg.mgmt_vlan, 99);
        assert_eq!(cfg.vlans, vec![10]);
        assert_eq!(cfg.ports, vec!["lan1", "lan2"]);
        assert!(cfg.eligibility.gateway_eligible);
        let key_mode = fs::metadata(&paths.static_key)
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(key_mode, 0o600);

        // mgmt_addr_for_wire matches RFC 4193 shape fdXX:XXXX:XXXX:0063::wid.
        let addr = mgmt_addr_for_wire("s1", 99, &[0x01, 0x02, 0x03, 0x04, 0x05, 0x06]);
        let oct = addr.octets();
        assert_eq!(oct[0], 0xfd);
        assert_eq!(&oct[6..8], &99u16.to_be_bytes());
        assert_eq!(&oct[10..16], &[0x01, 0x02, 0x03, 0x04, 0x05, 0x06]);

        // Dynamic wan_up file overrides CLI flag.
        assert!(read_wan_up(&paths, true, None, |_| false));
        fs::write(&paths.wan_up_file, "0\n").unwrap();
        assert!(!read_wan_up(&paths, true, None, |_| true));
        fs::write(&paths.wan_up_file, "1\n").unwrap();
        assert!(read_wan_up(&paths, false, None, |_| false));
    }
}
