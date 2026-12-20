//! Wireless backend abstraction for `headwire-wifi` (§5.4, §5.8, §5.10, §5.11):
//! - [`LinuxWifiBackend`]: renders `hostapd` / `wpa_supplicant` configs and invokes
//!   `hostapd_cli` / `wpa_cli` / `iw`.
//! - [`SimWifiBackend`]: directory-backed RF simulator (`--sim-air <dir>`) that
//!   publishes beacon JSONs, verifies real DPP connectors on association, enforces
//!   `deny_macs`, reads `air.json` links/events/DPP frames, and writes atomic
//!   `<HW_PREFIX>/var/run/headwire-wifi.state.json`.

use std::collections::{BTreeSet, HashSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{bail, Context, Result};
use headwire_proto::dpp::{
    decode_vendor_ie, extract_announce_from_ies, verify_connector, DppRelayFrame,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::config::{write_atomic, WifiPaths};
use crate::parent::{ScanCandidate, SelectedParent};

/// Configuration for the hidden 4-address DPP backhaul AP (`bh-ap`, §5.4, §5.10).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackhaulApConfig {
    pub ifname: String,
    pub wire_id_hex: String,
    pub ssid: String,
    pub bssid: String,
    pub freq_mhz: u32,
    pub channel: u32,
    pub vendor_ie_hex: String,
    pub dpp_connector: String,
    pub dpp_csign: String,
    pub dpp_netaccesskey: String,
    pub deny_macs: Vec<String>,
    pub downstream_count: u32,
}

/// Configuration for the hot-standby 4-address DPP backhaul STA (`bh-sta`, §5.4, §5.10).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackhaulStaConfig {
    pub ifname: String,
    pub ssid: String,
    pub bssid: String,
    pub freq_mhz: u32,
    pub target_wire_id: Option<String>,
    pub local_mac: String,
    pub dpp_connector: String,
    pub dpp_csign: String,
    pub dpp_netaccesskey: String,
}

/// Per-STA netdev and OTA DPP relay events observed by a [`WifiBackend`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StaNetdevEvent {
    StaConnected { ifname: String, mac: String },
    StaDisconnected { ifname: String, mac: String },
    DppEnrolleeFrame(DppRelayFrame),
}

/// Snapshot persisted atomically to `<HW_PREFIX>/var/run/headwire-wifi.state.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackhaulStateSnapshot {
    pub wire_id: String,
    pub site_id: String,
    pub radio: String,
    pub meshing: bool,
    pub ssid: String,
    #[serde(default)]
    pub backhaul_channel: Option<u32>,
    pub vendor_ie_hex: String,
    pub incumbent_parent: Option<SelectedParent>,
    pub standby_parents: Vec<SelectedParent>,
    pub deny_macs: Vec<String>,
    #[serde(rename = "bh-ap")]
    pub bh_ap: Option<Value>,
    #[serde(rename = "bh-sta")]
    pub bh_sta: Option<Value>,
}

/// Abstraction over `hostapd`/`wpa_supplicant`/`iw` vs. `--sim-air`.
pub trait WifiBackend {
    fn apply_ap(&mut self, cfg: Option<&BackhaulApConfig>) -> Result<()>;
    fn update_vendor_ie(&mut self, vendor_ie_hex: &str) -> Result<()>;
    fn update_deny_macs(&mut self, macs: &[String]) -> Result<()>;
    fn apply_sta(&mut self, cfg: Option<&BackhaulStaConfig>) -> Result<()>;
    fn scan(&mut self) -> Result<Vec<ScanCandidate>>;
    fn poll_sta_events(&mut self) -> Result<Vec<StaNetdevEvent>>;
    fn send_dpp_relay(
        &mut self,
        enrollee_mac: &str,
        freq_mhz: u32,
        frame_type: u8,
        payload_b64: &str,
    ) -> Result<()>;
    fn write_state(&self, snap: &BackhaulStateSnapshot) -> Result<()>;
}

/// Normalizes and deduplicates a list of MAC addresses to sorted lowercase form.
pub fn normalize_macs(macs: &[String]) -> Vec<String> {
    let mut set = BTreeSet::new();
    for m in macs {
        let trimmed = m.trim().to_ascii_lowercase();
        if !trimmed.is_empty() {
            set.insert(trimmed);
        }
    }
    set.into_iter().collect()
}

/// Renders `hostapd` runtime config for `bh-ap`.
///
/// Explicitly omits `bridge=` and `wds_bridge=` so `headwire-fabric` owns
/// quarantine-before-bridging on every per-STA 4-address netdev (§5.3, §5.10).
// §12 UNVERIFIED: DPP with 4-addr and a hidden SSID (ignore_broadcast_ssid=1, wpa_key_mgmt=DPP, wds_sta=1)
// §12 UNVERIFIED: wds_sta=1 with no bridge= or wds_bridge= leaves hostapd_set_wds_sta() passing NULL bridge to nl80211
// §12 UNVERIFIED: beacon IE size headroom ~68 bytes alongside RSN/FT/WPS
// §12 UNVERIFIED: mbedtls EC coverage for DPP at runtime; build against wpad-openssl until measured
pub fn render_hostapd_conf(
    cfg: &BackhaulApConfig,
    deny_mac_file: &Path,
    ctrl_dir: &Path,
) -> String {
    let hw_mode = if cfg.freq_mhz >= 5000 { "a" } else { "g" };
    let mut lines = vec![
        format!("interface={}", cfg.ifname),
        format!("ctrl_interface={}", ctrl_dir.display()),
        "driver=nl80211".to_string(),
        format!("hw_mode={hw_mode}"),
        format!("channel={}", cfg.channel),
        format!("ssid={}", cfg.ssid),
        "ignore_broadcast_ssid=1".to_string(),
        "wpa=2".to_string(),
        "wpa_key_mgmt=DPP".to_string(),
        "rsn_pairwise=CCMP".to_string(),
        "ieee80211w=2".to_string(),
        format!("dpp_connector={}", cfg.dpp_connector),
        format!("dpp_csign={}", cfg.dpp_csign),
        format!("dpp_netaccesskey={}", cfg.dpp_netaccesskey),
        // §12 UNVERIFIED: wds_sta=1 with no bridge=/wds_bridge= — confirm nl80211 creates per-STA netdev cleanly without erroring
        "wds_sta=1".to_string(),
        "macaddr_acl=0".to_string(),
        format!("deny_mac_file={}", deny_mac_file.display()),
    ];
    if !cfg.bssid.trim().is_empty() {
        lines.push(format!("bssid={}", cfg.bssid.trim().to_ascii_lowercase()));
    }
    if !cfg.vendor_ie_hex.trim().is_empty() {
        // §12 UNVERIFIED: beacon IE size headroom ~68 bytes alongside RSN/FT/WPS
        lines.push(format!(
            "vendor_elements={}",
            cfg.vendor_ie_hex.trim().to_ascii_lowercase()
        ));
    }
    // Intentionally emit neither `bridge=` nor `wds_bridge=`.
    lines.push(String::new());
    lines.join("\n")
}

/// Renders `wpa_supplicant` runtime config for hot-standby `bh-sta`.
// §12 UNVERIFIED: DPP with 4-addr and a hidden SSID on wpa_supplicant
// §12 UNVERIFIED: hot-standby association stability and sub-100 ms bridge add without re-key
// §12 UNVERIFIED: mbedtls EC coverage for DPP at runtime; build against wpad-openssl until measured
pub fn render_wpa_supplicant_conf(cfg: &BackhaulStaConfig, ctrl_dir: &Path) -> String {
    let mut lines = vec![
        format!("ctrl_interface={}", ctrl_dir.display()),
        "update_config=0".to_string(),
        "network={".to_string(),
        format!("    ssid=\"{}\"", cfg.ssid),
        "    scan_ssid=1".to_string(),
        "    key_mgmt=DPP".to_string(),
        "    ieee80211w=2".to_string(),
        // §12 UNVERIFIED: 4-addr STA mode alongside DPP Network Introduction
        "    wds=1".to_string(),
        format!("    dpp_connector=\"{}\"", cfg.dpp_connector),
        format!("    dpp_csign={}", cfg.dpp_csign),
        format!("    dpp_netaccesskey={}", cfg.dpp_netaccesskey),
    ];
    if !cfg.bssid.trim().is_empty() {
        lines.push(format!(
            "    bssid={}",
            cfg.bssid.trim().to_ascii_lowercase()
        ));
    }
    if cfg.freq_mhz > 0 {
        lines.push(format!("    scan_freq={}", cfg.freq_mhz));
    }
    lines.push("}".to_string());
    lines.push(String::new());
    lines.join("\n")
}

/// Parses `iw dev <if> scan` text output containing raw vendor IE hex lines.
// §12 UNVERIFIED: driver-specific `iw scan` formatting for custom 0xdd vendor IEs
pub fn parse_iw_scan_output(raw: &str) -> Vec<ScanCandidate> {
    let mut out = Vec::new();
    let mut bssid: Option<String> = None;
    let mut freq_mhz: u32 = 0;
    let mut rssi_dbm: i32 = -70;
    let mut phy_rate_mbps: u32 = 0;
    let mut ie_bytes: Vec<u8> = Vec::new();

    let flush = |bssid: &mut Option<String>,
                 freq_mhz: &mut u32,
                 rssi_dbm: &mut i32,
                 phy_rate_mbps: &mut u32,
                 ie_bytes: &mut Vec<u8>,
                 out: &mut Vec<ScanCandidate>| {
        if let Some(mac) = bssid.take() {
            if let Some(ann) = extract_announce_from_ies(ie_bytes) {
                out.push(ScanCandidate {
                    bssid: mac,
                    freq_mhz: *freq_mhz,
                    rssi_dbm: *rssi_dbm,
                    phy_rate_mbps: *phy_rate_mbps,
                    downstream_count: 0,
                    announce: ann,
                });
            }
        }
        *freq_mhz = 0;
        *rssi_dbm = -70;
        *phy_rate_mbps = 0;
        ie_bytes.clear();
    };

    for line in raw.lines() {
        if let Some(rest) = line.strip_prefix("BSS ") {
            flush(
                &mut bssid,
                &mut freq_mhz,
                &mut rssi_dbm,
                &mut phy_rate_mbps,
                &mut ie_bytes,
                &mut out,
            );
            let mac = rest
                .split(['(', ' '])
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            if !mac.is_empty() {
                bssid = Some(mac);
            }
            continue;
        }
        let trimmed = line.trim();
        if let Some(v) = trimmed.strip_prefix("freq:") {
            if let Ok(f) = v.trim().parse::<u32>() {
                freq_mhz = f;
            }
        } else if let Some(v) = trimmed.strip_prefix("signal:") {
            if let Some(num) = v.split_whitespace().next() {
                if let Ok(dbm) = num.parse::<f32>() {
                    rssi_dbm = dbm.round() as i32;
                }
            }
        } else if let Some(v) = trimmed.strip_prefix("tx bitrate:") {
            if let Some(num) = v.split_whitespace().next() {
                if let Ok(rate) = num.parse::<f32>() {
                    phy_rate_mbps = rate.round() as u32;
                }
            }
        } else if let Some(v) = trimmed.strip_prefix("Vendor specific:") {
            let hex_part: String = v.chars().filter(|c| c.is_ascii_hexdigit()).collect();
            if let Ok(body) = hex::decode(&hex_part) {
                if body.len() <= u8::MAX as usize {
                    ie_bytes.push(0xdd);
                    ie_bytes.push(body.len() as u8);
                    ie_bytes.extend_from_slice(&body);
                }
            }
        }
    }

    flush(
        &mut bssid,
        &mut freq_mhz,
        &mut rssi_dbm,
        &mut phy_rate_mbps,
        &mut ie_bytes,
        &mut out,
    );
    out
}

/// Real Linux backend managing `hostapd` / `wpa_supplicant` runtime config files
/// under `<HW_PREFIX>/var/run/headwire-wifi/` and controlling them via
/// `hostapd_cli`, `wpa_cli`, and `iw`.
pub struct LinuxWifiBackend {
    paths: WifiPaths,
    ap_conf_path: PathBuf,
    sta_conf_path: PathBuf,
    deny_mac_path: PathBuf,
    hostapd_ctrl_dir: PathBuf,
    wpa_ctrl_dir: PathBuf,
    sta_ifname: String,
    active_ap: Option<BackhaulApConfig>,
    active_sta: Option<BackhaulStaConfig>,
    deny_macs: Vec<String>,
}

impl LinuxWifiBackend {
    pub fn new(paths: WifiPaths, sta_ifname: String) -> Self {
        let run_dir = paths.run_dir.clone();
        Self {
            ap_conf_path: run_dir.join("bh-ap.conf"),
            sta_conf_path: run_dir.join("bh-sta.conf"),
            deny_mac_path: run_dir.join("bh-ap.deny"),
            hostapd_ctrl_dir: run_dir.join("hostapd"),
            wpa_ctrl_dir: run_dir.join("wpa_supplicant"),
            sta_ifname,
            active_ap: None,
            active_sta: None,
            deny_macs: Vec::new(),
            paths,
        }
    }

    pub fn ap_conf_path(&self) -> &Path {
        &self.ap_conf_path
    }

    pub fn sta_conf_path(&self) -> &Path {
        &self.sta_conf_path
    }

    pub fn deny_mac_path(&self) -> &Path {
        &self.deny_mac_path
    }

    fn write_deny_file(&self) -> Result<()> {
        let mut body = self.deny_macs.join("\n");
        if !body.is_empty() {
            body.push('\n');
        }
        write_atomic(&self.deny_mac_path, body.as_bytes(), 0o644)
    }

    fn run_cli(bin: &Path, args: &[&str]) {
        match Command::new(bin).args(args).output() {
            Ok(out) if out.status.success() => {}
            Ok(out) => {
                let stderr = String::from_utf8_lossy(&out.stderr);
                eprintln!(
                    "headwire-wifi: {} {:?} exited {}: {}",
                    bin.display(),
                    args,
                    out.status,
                    stderr.trim()
                );
            }
            Err(e) => {
                eprintln!("headwire-wifi: failed to exec {}: {e}", bin.display());
            }
        }
    }
}

impl WifiBackend for LinuxWifiBackend {
    fn apply_ap(&mut self, cfg: Option<&BackhaulApConfig>) -> Result<()> {
        fs::create_dir_all(&self.hostapd_ctrl_dir)
            .with_context(|| format!("create {}", self.hostapd_ctrl_dir.display()))?;
        match cfg {
            Some(c) => {
                let mut stored = c.clone();
                if !c.deny_macs.is_empty() {
                    self.deny_macs = normalize_macs(&c.deny_macs);
                }
                stored.deny_macs = self.deny_macs.clone();
                self.write_deny_file()?;
                let conf =
                    render_hostapd_conf(&stored, &self.deny_mac_path, &self.hostapd_ctrl_dir);
                // Contains dpp_netaccesskey private key material: keep mode 0600.
                write_atomic(&self.ap_conf_path, conf.as_bytes(), 0o600)?;
                // §12 UNVERIFIED: runtime reload vs restart behavior for hostapd on nl80211 4-addr DPP BSS
                if self.active_ap.is_some() {
                    Self::run_cli(
                        &self.paths.hostapd_cli_bin,
                        &[
                            "-p",
                            &self.hostapd_ctrl_dir.to_string_lossy(),
                            "-i",
                            &stored.ifname,
                            "reload",
                        ],
                    );
                }
                self.active_ap = Some(stored);
            }
            None => {
                if let Some(prev) = self.active_ap.take() {
                    Self::run_cli(
                        &self.paths.hostapd_cli_bin,
                        &[
                            "-p",
                            &self.hostapd_ctrl_dir.to_string_lossy(),
                            "-i",
                            &prev.ifname,
                            "disable",
                        ],
                    );
                }
                let _ = fs::remove_file(&self.ap_conf_path);
            }
        }
        Ok(())
    }

    fn update_vendor_ie(&mut self, vendor_ie_hex: &str) -> Result<()> {
        let Some(mut ap) = self.active_ap.clone() else {
            return Ok(());
        };
        let norm = vendor_ie_hex.trim().to_ascii_lowercase();
        if ap.vendor_ie_hex == norm {
            return Ok(());
        }
        ap.vendor_ie_hex = norm.clone();
        let conf = render_hostapd_conf(&ap, &self.deny_mac_path, &self.hostapd_ctrl_dir);
        write_atomic(&self.ap_conf_path, conf.as_bytes(), 0o600)?;
        // §12 UNVERIFIED: hostapd_cli live vendor_elements update without client disassociation
        Self::run_cli(
            &self.paths.hostapd_cli_bin,
            &[
                "-p",
                &self.hostapd_ctrl_dir.to_string_lossy(),
                "-i",
                &ap.ifname,
                "set",
                "vendor_elements",
                &norm,
            ],
        );
        Self::run_cli(
            &self.paths.hostapd_cli_bin,
            &[
                "-p",
                &self.hostapd_ctrl_dir.to_string_lossy(),
                "-i",
                &ap.ifname,
                "reload",
            ],
        );
        self.active_ap = Some(ap);
        Ok(())
    }

    fn update_deny_macs(&mut self, macs: &[String]) -> Result<()> {
        self.deny_macs = normalize_macs(macs);
        self.write_deny_file()?;
        if let Some(ref mut ap) = self.active_ap {
            ap.deny_macs = self.deny_macs.clone();
            let ap_ifname = ap.ifname.clone();
            let deny_path = self.deny_mac_path.to_string_lossy().into_owned();
            Self::run_cli(
                &self.paths.hostapd_cli_bin,
                &[
                    "-p",
                    &self.hostapd_ctrl_dir.to_string_lossy(),
                    "-i",
                    &ap_ifname,
                    "set",
                    "deny_mac_file",
                    &deny_path,
                ],
            );
            Self::run_cli(
                &self.paths.hostapd_cli_bin,
                &[
                    "-p",
                    &self.hostapd_ctrl_dir.to_string_lossy(),
                    "-i",
                    &ap_ifname,
                    "reload",
                ],
            );
        }
        Ok(())
    }

    fn apply_sta(&mut self, cfg: Option<&BackhaulStaConfig>) -> Result<()> {
        fs::create_dir_all(&self.wpa_ctrl_dir)
            .with_context(|| format!("create {}", self.wpa_ctrl_dir.display()))?;
        match cfg {
            Some(c) => {
                let conf = render_wpa_supplicant_conf(c, &self.wpa_ctrl_dir);
                // Contains dpp_netaccesskey private key material: keep mode 0600.
                write_atomic(&self.sta_conf_path, conf.as_bytes(), 0o600)?;
                // §12 UNVERIFIED: wpa_cli reconfigure maintains hot-standby DPP association on 4-addr STA
                Self::run_cli(
                    &self.paths.wpa_cli_bin,
                    &[
                        "-p",
                        &self.wpa_ctrl_dir.to_string_lossy(),
                        "-i",
                        &c.ifname,
                        "reconfigure",
                    ],
                );
                self.active_sta = Some(c.clone());
            }
            None => {
                if let Some(prev) = self.active_sta.take() {
                    Self::run_cli(
                        &self.paths.wpa_cli_bin,
                        &[
                            "-p",
                            &self.wpa_ctrl_dir.to_string_lossy(),
                            "-i",
                            &prev.ifname,
                            "disconnect",
                        ],
                    );
                }
                let _ = fs::remove_file(&self.sta_conf_path);
            }
        }
        Ok(())
    }

    fn scan(&mut self) -> Result<Vec<ScanCandidate>> {
        // §12 UNVERIFIED: `iw dev <if> scan` trigger/dump while AP + 4-addr STA share one radio
        let output = Command::new(&self.paths.iw_bin)
            .args(["dev", &self.sta_ifname, "scan", "dump"])
            .output();
        match output {
            Ok(out) if out.status.success() => {
                let text = String::from_utf8_lossy(&out.stdout);
                Ok(parse_iw_scan_output(&text))
            }
            Ok(_) | Err(_) => Ok(Vec::new()),
        }
    }

    fn poll_sta_events(&mut self) -> Result<Vec<StaNetdevEvent>> {
        // §12 UNVERIFIED: hostapd_cli / wpa_cli event-stream socket integration for
        // per-STA 4-addr netdev creation (WDS-STA-INTERFACE-ADDED) and DPP relay action frames.
        Ok(Vec::new())
    }

    fn send_dpp_relay(
        &mut self,
        enrollee_mac: &str,
        freq_mhz: u32,
        frame_type: u8,
        payload_b64: &str,
    ) -> Result<()> {
        let Some(ref ap) = self.active_ap else {
            bail!("bh-ap is not active");
        };
        // §12 UNVERIFIED: exact hostapd_cli DPP relay frame injection syntax on target wpad-openssl build
        let _ = (enrollee_mac, freq_mhz, frame_type, payload_b64, ap);
        Self::run_cli(
            &self.paths.hostapd_cli_bin,
            &[
                "-p",
                &self.hostapd_ctrl_dir.to_string_lossy(),
                "-i",
                &ap.ifname,
                "dpp_controller_start",
            ],
        );
        Ok(())
    }

    fn write_state(&self, snap: &BackhaulStateSnapshot) -> Result<()> {
        let raw = serde_json::to_vec_pretty(snap).context("serialize headwire-wifi state")?;
        write_atomic(&self.paths.state_file, &raw, 0o644)
    }
}

/// On-air beacon JSON published by [`SimWifiBackend`] at `<sim_air>/<wire_id>.beacon.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SimBeacon {
    pub wire_id: String,
    pub bssid: String,
    pub ssid: String,
    pub freq_mhz: u32,
    pub vendor_ie_hex: String,
    pub dpp_csign: String,
    pub dpp_connector: String,
    #[serde(default)]
    pub deny_macs: Vec<String>,
    #[serde(default)]
    pub downstream_count: u32,
}

#[derive(Debug, Default, Deserialize)]
struct SimAirConfig {
    #[serde(default)]
    links: Option<Vec<SimLink>>,
    #[serde(default)]
    sta_events: Vec<SimStaEvent>,
    #[serde(default)]
    dpp_frames: Vec<SimDppFrame>,
}

#[derive(Debug, Clone, Deserialize)]
struct SimLink {
    ap: String,
    sta: String,
    #[serde(default = "default_rssi")]
    rssi_dbm: i32,
    #[serde(default = "default_phy_rate")]
    phy_rate_mbps: u32,
    #[serde(default = "default_true")]
    up: bool,
}

fn default_rssi() -> i32 {
    -55
}

fn default_phy_rate() -> u32 {
    866
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SimStaEvent {
    #[serde(default)]
    wire_id: Option<String>,
    #[serde(default)]
    ap: Option<String>,
    kind: String,
    ifname: String,
    mac: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SimDppFrame {
    #[serde(default)]
    wire_id: Option<String>,
    enrollee_mac: String,
    freq_mhz: u32,
    frame_type: u8,
    #[serde(default)]
    bootstrap_method: String,
    payload_b64: String,
}

/// Directory-backed RF simulator (`--sim-air <dir>`) for host E2E tests.
pub struct SimWifiBackend {
    air_dir: PathBuf,
    paths: WifiPaths,
    site_id: String,
    wire_id_hex: String,
    beacon_path: PathBuf,
    active_ap: Option<BackhaulApConfig>,
    active_sta: Option<BackhaulStaConfig>,
    deny_macs: Vec<String>,
    seen_sta_events: HashSet<String>,
    seen_dpp_frames: HashSet<String>,
}

impl SimWifiBackend {
    pub fn new(
        air_dir: PathBuf,
        paths: WifiPaths,
        site_id: String,
        wire_id_hex: String,
    ) -> Result<Self> {
        fs::create_dir_all(&air_dir)
            .with_context(|| format!("create sim air dir {}", air_dir.display()))?;
        let beacon_path = air_dir.join(format!("{wire_id_hex}.beacon.json"));
        Ok(Self {
            air_dir,
            paths,
            site_id,
            wire_id_hex,
            beacon_path,
            active_ap: None,
            active_sta: None,
            deny_macs: Vec::new(),
            seen_sta_events: HashSet::new(),
            seen_dpp_frames: HashSet::new(),
        })
    }

    pub fn beacon_path(&self) -> &Path {
        &self.beacon_path
    }

    fn write_beacon(&self, ap: &BackhaulApConfig) -> Result<()> {
        let beacon = SimBeacon {
            wire_id: ap.wire_id_hex.clone(),
            bssid: ap.bssid.to_ascii_lowercase(),
            ssid: ap.ssid.clone(),
            freq_mhz: ap.freq_mhz,
            vendor_ie_hex: ap.vendor_ie_hex.to_ascii_lowercase(),
            dpp_csign: ap.dpp_csign.to_ascii_lowercase(),
            dpp_connector: ap.dpp_connector.clone(),
            deny_macs: normalize_macs(&self.deny_macs),
            downstream_count: ap.downstream_count,
        };
        let raw = serde_json::to_vec_pretty(&beacon).context("serialize sim beacon")?;
        write_atomic(&self.beacon_path, &raw, 0o644)
    }

    fn remove_beacon(&self) {
        let _ = fs::remove_file(&self.beacon_path);
    }

    fn load_air_config(&self) -> SimAirConfig {
        let path = self.air_dir.join("air.json");
        let Ok(raw) = fs::read_to_string(path) else {
            return SimAirConfig::default();
        };
        serde_json::from_str(&raw).unwrap_or_default()
    }

    fn read_peer_beacons(&self) -> Vec<SimBeacon> {
        let Ok(entries) = fs::read_dir(&self.air_dir) else {
            return Vec::new();
        };
        let mut beacons = Vec::new();
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            if !name_str.ends_with(".beacon.json") {
                continue;
            }
            let Ok(raw) = fs::read_to_string(entry.path()) else {
                continue;
            };
            let Ok(b) = serde_json::from_str::<SimBeacon>(&raw) else {
                continue;
            };
            if b.wire_id.eq_ignore_ascii_case(&self.wire_id_hex) {
                continue;
            }
            beacons.push(b);
        }
        beacons.sort_by(|a, b| a.wire_id.cmp(&b.wire_id));
        beacons
    }

    fn link_quality(&self, air: &SimAirConfig, ap_wire_id: &str) -> Option<(i32, u32)> {
        match &air.links {
            None => Some((-55, 866)),
            Some(links) => links
                .iter()
                .find(|l| {
                    l.up && l.ap.eq_ignore_ascii_case(ap_wire_id)
                        && l.sta.eq_ignore_ascii_case(&self.wire_id_hex)
                })
                .map(|l| (l.rssi_dbm, l.phy_rate_mbps)),
        }
    }
}

impl WifiBackend for SimWifiBackend {
    fn apply_ap(&mut self, cfg: Option<&BackhaulApConfig>) -> Result<()> {
        match cfg {
            Some(c) => {
                if !c.deny_macs.is_empty() {
                    self.deny_macs = normalize_macs(&c.deny_macs);
                }
                let mut stored = c.clone();
                stored.deny_macs = self.deny_macs.clone();
                self.write_beacon(&stored)?;
                self.active_ap = Some(stored);
            }
            None => {
                self.active_ap = None;
                self.remove_beacon();
            }
        }
        Ok(())
    }

    fn update_vendor_ie(&mut self, vendor_ie_hex: &str) -> Result<()> {
        let Some(mut ap) = self.active_ap.clone() else {
            return Ok(());
        };
        let norm = vendor_ie_hex.trim().to_ascii_lowercase();
        if ap.vendor_ie_hex == norm {
            return Ok(());
        }
        ap.vendor_ie_hex = norm;
        self.write_beacon(&ap)?;
        self.active_ap = Some(ap);
        Ok(())
    }

    fn update_deny_macs(&mut self, macs: &[String]) -> Result<()> {
        self.deny_macs = normalize_macs(macs);
        if let Some(mut ap) = self.active_ap.clone() {
            ap.deny_macs = self.deny_macs.clone();
            self.write_beacon(&ap)?;
            self.active_ap = Some(ap);
        }
        Ok(())
    }

    fn apply_sta(&mut self, cfg: Option<&BackhaulStaConfig>) -> Result<()> {
        let Some(c) = cfg else {
            self.active_sta = None;
            return Ok(());
        };

        let air = self.load_air_config();
        let beacons = self.read_peer_beacons();
        let target = beacons.into_iter().find(|b| {
            if let Some(ref twid) = c.target_wire_id {
                if b.wire_id.eq_ignore_ascii_case(twid) {
                    return true;
                }
            }
            !c.bssid.is_empty() && b.bssid.eq_ignore_ascii_case(&c.bssid)
        });
        let Some(beacon) = target else {
            self.active_sta = None;
            bail!(
                "sim-air: target AP beacon {:?} ({}) not visible",
                c.target_wire_id,
                c.bssid
            );
        };

        if self.link_quality(&air, &beacon.wire_id).is_none() {
            self.active_sta = None;
            bail!(
                "sim-air: link {} -> {} is down",
                beacon.wire_id,
                self.wire_id_hex
            );
        }

        if beacon.ssid != c.ssid {
            self.active_sta = None;
            bail!(
                "sim-air: SSID mismatch: AP {:?}, STA {:?}",
                beacon.ssid,
                c.ssid
            );
        }

        let local_mac = c.local_mac.trim().to_ascii_lowercase();
        if beacon
            .deny_macs
            .iter()
            .any(|m| m.trim().eq_ignore_ascii_case(&local_mac))
        {
            self.active_sta = None;
            bail!(
                "sim-air: STA MAC {local_mac} is denied by AP {}",
                beacon.wire_id
            );
        }

        if !beacon.dpp_csign.eq_ignore_ascii_case(&c.dpp_csign) {
            self.active_sta = None;
            bail!("sim-air: AP {} dpp_csign mismatch", beacon.wire_id);
        }

        // Verify REAL DPP connectors on both STA and target AP for this site (§5.10).
        if let Err(e) = verify_connector(&c.dpp_connector, &c.dpp_csign, &self.site_id) {
            self.active_sta = None;
            return Err(e).context("sim-air: STA DPP connector invalid");
        }
        if let Err(e) = verify_connector(&beacon.dpp_connector, &beacon.dpp_csign, &self.site_id) {
            self.active_sta = None;
            return Err(e).context("sim-air: AP DPP connector invalid");
        }

        self.active_sta = Some(c.clone());
        Ok(())
    }

    fn scan(&mut self) -> Result<Vec<ScanCandidate>> {
        let air = self.load_air_config();
        let mut out = Vec::new();
        for beacon in self.read_peer_beacons() {
            let Some((rssi_dbm, phy_rate_mbps)) = self.link_quality(&air, &beacon.wire_id) else {
                continue;
            };
            let Ok(ie_bytes) = hex::decode(beacon.vendor_ie_hex.trim()) else {
                continue;
            };
            let Ok(announce) = decode_vendor_ie(&ie_bytes) else {
                continue;
            };
            out.push(ScanCandidate {
                bssid: beacon.bssid,
                freq_mhz: beacon.freq_mhz,
                rssi_dbm,
                phy_rate_mbps,
                downstream_count: beacon.downstream_count,
                announce,
            });
        }
        Ok(out)
    }

    fn poll_sta_events(&mut self) -> Result<Vec<StaNetdevEvent>> {
        let air = self.load_air_config();
        let mut events = Vec::new();

        for ev in &air.sta_events {
            let target = ev.wire_id.as_deref().or(ev.ap.as_deref());
            if let Some(t) = target {
                if !t.eq_ignore_ascii_case(&self.wire_id_hex) {
                    continue;
                }
            }
            let sig = serde_json::to_string(ev).unwrap_or_default();
            if !self.seen_sta_events.insert(sig) {
                continue;
            }
            match ev.kind.to_ascii_lowercase().as_str() {
                "connected" | "staconnected" | "sta_connected" => {
                    events.push(StaNetdevEvent::StaConnected {
                        ifname: ev.ifname.clone(),
                        mac: ev.mac.trim().to_ascii_lowercase(),
                    });
                }
                "disconnected" | "stadisconnected" | "sta_disconnected" => {
                    events.push(StaNetdevEvent::StaDisconnected {
                        ifname: ev.ifname.clone(),
                        mac: ev.mac.trim().to_ascii_lowercase(),
                    });
                }
                _ => {}
            }
        }

        for fr in &air.dpp_frames {
            if let Some(ref t) = fr.wire_id {
                if !t.eq_ignore_ascii_case(&self.wire_id_hex) {
                    continue;
                }
            }
            let sig = serde_json::to_string(fr).unwrap_or_default();
            if !self.seen_dpp_frames.insert(sig) {
                continue;
            }
            events.push(StaNetdevEvent::DppEnrolleeFrame(DppRelayFrame {
                enrollee_mac: fr.enrollee_mac.trim().to_ascii_lowercase(),
                freq_mhz: fr.freq_mhz,
                frame_type: fr.frame_type,
                bootstrap_method: fr.bootstrap_method.clone(),
                payload_b64: fr.payload_b64.clone(),
            }));
        }

        Ok(events)
    }

    fn send_dpp_relay(
        &mut self,
        enrollee_mac: &str,
        freq_mhz: u32,
        frame_type: u8,
        payload_b64: &str,
    ) -> Result<()> {
        let log_path = self.air_dir.join("dpp_tx.jsonl");
        let rec = json!({
            "wire_id": self.wire_id_hex,
            "enrollee_mac": enrollee_mac.trim().to_ascii_lowercase(),
            "freq_mhz": freq_mhz,
            "frame_type": frame_type,
            "payload_b64": payload_b64,
        });
        let mut f = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path)
            .with_context(|| format!("open {}", log_path.display()))?;
        writeln!(f, "{rec}")?;
        Ok(())
    }

    fn write_state(&self, snap: &BackhaulStateSnapshot) -> Result<()> {
        let raw = serde_json::to_vec_pretty(snap).context("serialize headwire-wifi state")?;
        write_atomic(&self.paths.state_file, &raw, 0o644)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use headwire_proto::dpp::{backhaul_ssid, encode_vendor_ie_hex, sign_connector, DppKeypair};
    use headwire_proto::fabric::{HwAnnounce, FLAG_PARENT_ELIGIBLE};
    use headwire_proto::id::site_id8;

    fn sample_announce(wire_id: [u8; 6], site_id: &str) -> HwAnnounce {
        HwAnnounce {
            flags: FLAG_PARENT_ELIGIBLE,
            wire_id,
            root_id: wire_id,
            site_id: site_id8(site_id),
            path_cost: 0,
            wires_version: 1,
            hop_count: 0,
            path_len: 1,
            path: [wire_id, [0; 6], [0; 6], [0; 6]],
        }
    }

    #[test]
    fn linux_hostapd_and_wpa_conf_omit_bridges_and_enable_dpp_wds() {
        let cfg_key = DppKeypair::generate();
        let dev_key = DppKeypair::generate();
        let conn = sign_connector(
            &cfg_key,
            "site-1",
            &dev_key.public_spki_hex(),
            &["ap", "sta"],
        )
        .unwrap();
        let ap = BackhaulApConfig {
            ifname: "bh-ap".to_string(),
            wire_id_hex: "010203040506".to_string(),
            ssid: backhaul_ssid("site-1"),
            bssid: "02:02:03:04:05:06".to_string(),
            freq_mhz: 5180,
            channel: 36,
            vendor_ie_hex: "dd420248570100".to_string(),
            dpp_connector: conn.clone(),
            dpp_csign: cfg_key.public_spki_hex(),
            dpp_netaccesskey: dev_key.private_pkcs8_hex(),
            deny_macs: vec!["aa:bb:cc:dd:ee:ff".to_string()],
            downstream_count: 0,
        };
        let conf = render_hostapd_conf(
            &ap,
            Path::new("/var/run/headwire-wifi/bh-ap.deny"),
            Path::new("/var/run/headwire-wifi/hostapd"),
        );
        assert!(conf.contains("ignore_broadcast_ssid=1\n"));
        assert!(conf.contains("wpa_key_mgmt=DPP\n"));
        assert!(conf.contains("wds_sta=1\n"));
        assert!(conf.contains("vendor_elements=dd420248570100\n"));
        assert!(conf.contains("deny_mac_file=/var/run/headwire-wifi/bh-ap.deny\n"));
        assert!(
            !conf.contains("\nbridge="),
            "hostapd config must not set bridge=:\n{conf}"
        );
        assert!(
            !conf.contains("\nwds_bridge="),
            "hostapd config must not set wds_bridge=:\n{conf}"
        );

        let sta = BackhaulStaConfig {
            ifname: "bh-sta".to_string(),
            ssid: ap.ssid.clone(),
            bssid: ap.bssid.clone(),
            freq_mhz: 5180,
            target_wire_id: Some("010203040506".to_string()),
            local_mac: "02:aa:bb:cc:dd:ee".to_string(),
            dpp_connector: conn,
            dpp_csign: cfg_key.public_spki_hex(),
            dpp_netaccesskey: dev_key.private_pkcs8_hex(),
        };
        let sta_conf = render_wpa_supplicant_conf(&sta, Path::new("/var/run/headwire-wifi/wpa"));
        assert!(sta_conf.contains("scan_ssid=1\n"));
        assert!(sta_conf.contains("key_mgmt=DPP\n"));
        assert!(sta_conf.contains("wds=1\n"));
        assert!(sta_conf.contains("bssid=02:02:03:04:05:06\n"));
    }

    #[test]
    fn sim_backend_verifies_real_dpp_connectors_and_enforces_deny_macs() {
        let dir = tempfile::tempdir().unwrap();
        let air = dir.path().join("air");
        let p_ap = WifiPaths::new(dir.path().join("ap").to_str().unwrap());
        let p_sta = WifiPaths::new(dir.path().join("sta").to_str().unwrap());

        let site = "site-sim";
        let ssid = backhaul_ssid(site);
        let cfg = DppKeypair::generate();
        let other_cfg = DppKeypair::generate();
        let ap_key = DppKeypair::generate();
        let sta_key = DppKeypair::generate();

        let ap_conn =
            sign_connector(&cfg, site, &ap_key.public_spki_hex(), &["ap", "sta"]).unwrap();
        let sta_conn =
            sign_connector(&cfg, site, &sta_key.public_spki_hex(), &["ap", "sta"]).unwrap();
        let other_sta_conn =
            sign_connector(&other_cfg, site, &sta_key.public_spki_hex(), &["ap", "sta"]).unwrap();
        let wrong_site_conn = sign_connector(
            &cfg,
            "other-site",
            &sta_key.public_spki_hex(),
            &["ap", "sta"],
        )
        .unwrap();

        let mut ap_be = SimWifiBackend::new(
            air.clone(),
            p_ap,
            site.to_string(),
            "010203040501".to_string(),
        )
        .unwrap();
        let mut sta_be = SimWifiBackend::new(
            air.clone(),
            p_sta,
            site.to_string(),
            "010203040502".to_string(),
        )
        .unwrap();

        let ie_hex = encode_vendor_ie_hex(&sample_announce([1, 2, 3, 4, 5, 1], site));
        ap_be
            .apply_ap(Some(&BackhaulApConfig {
                ifname: "bh-ap".to_string(),
                wire_id_hex: "010203040501".to_string(),
                ssid: ssid.clone(),
                bssid: "02:02:03:04:05:01".to_string(),
                freq_mhz: 5180,
                channel: 36,
                vendor_ie_hex: ie_hex.clone(),
                dpp_connector: ap_conn,
                dpp_csign: cfg.public_spki_hex(),
                dpp_netaccesskey: ap_key.private_pkcs8_hex(),
                deny_macs: Vec::new(),
                downstream_count: 0,
            }))
            .unwrap();
        assert!(ap_be.beacon_path().exists());

        // Scan discovers AP beacon and decodes HwAnnounce vendor IE.
        let scanned = sta_be.scan().unwrap();
        assert_eq!(scanned.len(), 1);
        assert_eq!(scanned[0].announce.wire_id, [1, 2, 3, 4, 5, 1]);

        let base_sta = BackhaulStaConfig {
            ifname: "bh-sta".to_string(),
            ssid: ssid.clone(),
            bssid: "02:02:03:04:05:01".to_string(),
            freq_mhz: 5180,
            target_wire_id: Some("010203040501".to_string()),
            local_mac: "02:02:03:04:05:02".to_string(),
            dpp_connector: sta_conn.clone(),
            dpp_csign: cfg.public_spki_hex(),
            dpp_netaccesskey: sta_key.private_pkcs8_hex(),
        };

        // Valid connector succeeds.
        assert!(sta_be.apply_sta(Some(&base_sta)).is_ok());

        // Wrong csign / wrong site connector refused.
        let mut bad_csign = base_sta.clone();
        bad_csign.dpp_connector = other_sta_conn;
        assert!(sta_be.apply_sta(Some(&bad_csign)).is_err());

        let mut bad_site = base_sta.clone();
        bad_site.dpp_connector = wrong_site_conn;
        assert!(sta_be.apply_sta(Some(&bad_site)).is_err());

        // deny_macs enforcement refuses association.
        ap_be
            .update_deny_macs(&["02:02:03:04:05:02".to_string()])
            .unwrap();
        assert!(sta_be.apply_sta(Some(&base_sta)).is_err());

        // Clearing deny_macs allows association again.
        ap_be.update_deny_macs(&[]).unwrap();
        assert!(sta_be.apply_sta(Some(&base_sta)).is_ok());

        // Tearing down AP removes beacon file.
        ap_be.apply_ap(None).unwrap();
        assert!(!ap_be.beacon_path().exists());
        assert!(sta_be.scan().unwrap().is_empty());

        // air.json sta_events and dpp_frames delivered once per event.
        fs::write(
            air.join("air.json"),
            serde_json::json!({
                "sta_events": [
                    {"wire_id": "010203040501", "kind": "connected", "ifname": "bh-ap.sta1", "mac": "02:02:03:04:05:02"}
                ],
                "dpp_frames": [
                    {"wire_id": "010203040501", "enrollee_mac": "aa:bb:cc:00:00:01", "freq_mhz": 5180, "frame_type": 0, "bootstrap_method": "qr", "payload_b64": "AQID"}
                ]
            })
            .to_string(),
        )
        .unwrap();
        let evs = ap_be.poll_sta_events().unwrap();
        assert_eq!(evs.len(), 2);
        assert!(ap_be.poll_sta_events().unwrap().is_empty());
    }

    #[test]
    fn parse_iw_scan_extracts_vendor_ie_announce() {
        let ann = sample_announce([0x10, 0x20, 0x30, 0x40, 0x50, 0x60], "site-iw");
        let full_ie = headwire_proto::dpp::encode_vendor_ie(&ann);
        let body_hex = hex::encode(&full_ie[2..]);
        let raw = format!(
            "BSS 02:11:22:33:44:55(on bh-sta)\n\tfreq: 5180\n\tsignal: -52.00 dBm\n\tVendor specific: {body_hex}\n"
        );
        let got = parse_iw_scan_output(&raw);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].bssid, "02:11:22:33:44:55");
        assert_eq!(got[0].freq_mhz, 5180);
        assert_eq!(got[0].rssi_dbm, -52);
        assert_eq!(got[0].announce, ann);
    }
}
