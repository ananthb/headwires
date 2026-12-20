//! On-device Wi-Fi scan and RF survey provider (`headwire.wifi`) (design §5.13, §7.1, §7.3).
//!
//! Exposed on ubus as `headwire.wifi` with:
//! - `scan`: deduplicated AP list via `iwinfo` (`HW_IWINFO_BIN` override) for §7.3 travel-router UI.
//! - `survey`: per-radio channel utilization/noise via `iw dev <if> survey dump` (`HW_IW_BIN`
//!   override) and un-deduplicated raw neighbour BSSIDs via `iwinfo <dev> scan` for §7.1 RF planning.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{bail, Context, Result};
use headwire_proto::ubus::{
    ArgSpec, BlobMsgType, InvokeRequest, MethodSpec, UbusConn, STATUS_INVALID_ARGUMENT,
    STATUS_METHOD_NOT_FOUND, STATUS_OK, STATUS_UNKNOWN_ERROR,
};
use serde::Serialize;
use serde_json::{Map, Value};

const SCAN_ARGS: &[ArgSpec] = &[ArgSpec {
    name: "device",
    typ: BlobMsgType::String,
}];

const SURVEY_ARGS: &[ArgSpec] = &[ArgSpec {
    name: "device",
    typ: BlobMsgType::String,
}];

pub const WIFI_METHODS: &[MethodSpec] = &[
    MethodSpec {
        name: "scan",
        args: SCAN_ARGS,
    },
    MethodSpec {
        name: "survey",
        args: SURVEY_ARGS,
    },
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ScannedNetwork {
    pub ssid: String,
    pub bssid: String,
    pub channel: u32,
    pub band: &'static str,
    pub signal_dbm: i32,
    pub security: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ChannelSurvey {
    pub freq_mhz: u32,
    pub channel: u32,
    pub in_use: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub noise_dbm: Option<i32>,
    pub active_ms: u64,
    pub busy_ms: u64,
    pub busy_pct: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RawNeighbor {
    pub bssid: String,
    pub ssid: String,
    pub channel: u32,
    pub freq_mhz: u32,
    pub band: &'static str,
    pub signal_dbm: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RadioSurvey {
    pub device: String,
    pub band: &'static str,
    pub surveys: Vec<ChannelSurvey>,
    pub neighbors: Vec<RawNeighbor>,
}

fn is_valid_ifname(s: &str) -> bool {
    let b = s.as_bytes();
    if b.is_empty() || b.len() > 32 {
        return false;
    }
    if !b[0].is_ascii_alphanumeric() {
        return false;
    }
    b.iter()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.'))
}

fn iwinfo_bin() -> String {
    std::env::var("HW_IWINFO_BIN")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "iwinfo".to_string())
}

fn iw_bin() -> String {
    std::env::var("HW_IW_BIN")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "iw".to_string())
}

fn sys_class_net_dir() -> PathBuf {
    if let Ok(prefix) = std::env::var("HW_PREFIX") {
        let p = prefix.trim_end_matches('/');
        if !p.is_empty() {
            return PathBuf::from(format!("{p}/sys/class/net"));
        }
    }
    PathBuf::from("/sys/class/net")
}

/// Extract wireless interface names from `iwinfo` (no-arg) stdout.
pub fn parse_iwinfo_interfaces(output: &str) -> Vec<String> {
    let mut devs = Vec::new();
    for line in output.lines() {
        if line.is_empty() || line.starts_with(char::is_whitespace) {
            continue;
        }
        let Some(name) = line.split_whitespace().next() else {
            continue;
        };
        if is_valid_ifname(name) && !devs.iter().any(|d| d == name) {
            devs.push(name.to_string());
        }
    }
    devs
}

fn discover_sysfs_wireless(sys_class_net: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(sys_class_net) else {
        return Vec::new();
    };
    let mut devs = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.join("wireless").exists() {
            continue;
        }
        if let Some(name) = entry.file_name().to_str() {
            if is_valid_ifname(name) {
                devs.push(name.to_string());
            }
        }
    }
    devs.sort();
    devs
}

fn discover_devices(bin: &str, sys_class_net: &Path) -> Vec<String> {
    if let Ok(out) = Command::new(bin).output() {
        if out.status.success() {
            let stdout = String::from_utf8_lossy(&out.stdout);
            let parsed = parse_iwinfo_interfaces(&stdout);
            if !parsed.is_empty() {
                return parsed;
            }
        }
    }
    discover_sysfs_wireless(sys_class_net)
}

fn run_iwinfo_scan(bin: &str, device: &str) -> Result<String> {
    let out = Command::new(bin)
        .args([device, "scan"])
        .output()
        .with_context(|| format!("exec {bin} {device} scan"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        bail!(
            "{bin} {device} scan exited {}: {}",
            out.status.code().unwrap_or(-1),
            stderr.trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn run_iw_survey_dump(bin: &str, device: &str) -> Result<String> {
    let out = Command::new(bin)
        .args(["dev", device, "survey", "dump"])
        .output()
        .with_context(|| format!("exec {bin} dev {device} survey dump"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        bail!(
            "{bin} dev {device} survey dump exited {}: {}",
            out.status.code().unwrap_or(-1),
            stderr.trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn scan_networks(
    bin: &str,
    device: Option<&str>,
    sys_class_net: &Path,
) -> Result<Vec<ScannedNetwork>> {
    let devices = match device {
        Some(dev) => vec![dev.to_string()],
        None => discover_devices(bin, sys_class_net),
    };
    if devices.is_empty() {
        return Ok(Vec::new());
    }

    let mut all = Vec::new();
    let mut last_err = None;
    let mut succeeded = 0usize;

    for dev in &devices {
        match run_iwinfo_scan(bin, dev) {
            Ok(stdout) => {
                succeeded += 1;
                all.extend(parse_iwinfo_scan(&stdout));
            }
            Err(e) => {
                eprintln!("headwire: wifi scan {dev}: {e:#}");
                last_err = Some(e);
            }
        }
    }

    if succeeded == 0 {
        if let Some(err) = last_err {
            return Err(err);
        }
    }

    Ok(dedupe_and_sort(all))
}

fn freq_mhz_to_channel(freq_mhz: u32) -> u32 {
    if freq_mhz == 2484 {
        14
    } else if (2412..=2472).contains(&freq_mhz) {
        (freq_mhz - 2407) / 5
    } else if (5005..=5900).contains(&freq_mhz) {
        (freq_mhz - 5000) / 5
    } else if freq_mhz == 5935 {
        2
    } else if (5955..=7115).contains(&freq_mhz) {
        (freq_mhz - 5950) / 5
    } else {
        0
    }
}

fn channel_to_freq_mhz(band: &str, channel: u32) -> Option<u32> {
    match band {
        "2g" => match channel {
            1..=13 => Some(2407 + channel * 5),
            14 => Some(2484),
            _ => None,
        },
        "5g" if (15..=177).contains(&channel) => Some(5000 + channel * 5),
        "6g" if (1..=233).contains(&channel) => Some(5950 + channel * 5),
        _ => None,
    }
}

fn compute_busy_pct(active_ms: u64, busy_ms: u64) -> u8 {
    if active_ms == 0 {
        return 0;
    }
    let clamped = busy_ms.min(active_ms) as u128;
    let active = active_ms as u128;
    let pct = (clamped * 100 + active / 2) / active;
    pct.min(100) as u8
}

#[derive(Default)]
struct RawSurvey {
    freq_mhz: u32,
    in_use: bool,
    noise_dbm: Option<i32>,
    active_ms: u64,
    busy_ms: u64,
}

impl RawSurvey {
    fn into_survey(self) -> Option<ChannelSurvey> {
        if self.freq_mhz == 0 {
            return None;
        }
        let channel = freq_mhz_to_channel(self.freq_mhz);
        let busy_pct = compute_busy_pct(self.active_ms, self.busy_ms);
        Some(ChannelSurvey {
            freq_mhz: self.freq_mhz,
            channel,
            in_use: self.in_use,
            noise_dbm: self.noise_dbm,
            active_ms: self.active_ms,
            busy_ms: self.busy_ms,
            busy_pct,
        })
    }
}

/// Parse `iw dev <if> survey dump` stdout into per-channel survey records (§7.1).
pub fn parse_iw_survey_dump(output: &str) -> Vec<ChannelSurvey> {
    let mut entries = Vec::new();
    let mut current: Option<RawSurvey> = None;

    for raw_line in output.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }

        if line.starts_with("Survey data from") {
            if let Some(s) = current.take().and_then(RawSurvey::into_survey) {
                entries.push(s);
            }
            current = Some(RawSurvey::default());
            continue;
        }

        if let Some(rest) = line.strip_prefix("frequency:") {
            if current.as_ref().is_some_and(|c| c.freq_mhz > 0) {
                if let Some(s) = current.take().and_then(RawSurvey::into_survey) {
                    entries.push(s);
                }
            }
            let entry = current.get_or_insert_with(RawSurvey::default);
            if let Some(tok) = rest.split_whitespace().next() {
                if let Ok(freq) = tok.parse::<u32>() {
                    entry.freq_mhz = freq;
                }
            }
            if rest.to_ascii_lowercase().contains("[in use]") {
                entry.in_use = true;
            }
            continue;
        }

        let Some(entry) = current.as_mut() else {
            continue;
        };

        if let Some(rest) = line.strip_prefix("noise:") {
            if let Some(tok) = rest.split_whitespace().next() {
                if let Ok(dbm) = tok.parse::<i32>() {
                    entry.noise_dbm = Some(dbm);
                }
            }
        } else if let Some(rest) = line.strip_prefix("channel active time:") {
            if let Some(tok) = rest.split_whitespace().next() {
                if let Ok(ms) = tok.parse::<u64>() {
                    entry.active_ms = ms;
                }
            }
        } else if let Some(rest) = line.strip_prefix("channel busy time:") {
            if let Some(tok) = rest.split_whitespace().next() {
                if let Ok(ms) = tok.parse::<u64>() {
                    entry.busy_ms = ms;
                }
            }
        }
    }

    if let Some(s) = current.take().and_then(RawSurvey::into_survey) {
        entries.push(s);
    }

    entries
}

fn infer_radio_band(surveys: &[ChannelSurvey], neighbors: &[RawNeighbor]) -> &'static str {
    if let Some(active) = surveys.iter().find(|s| s.in_use) {
        return detect_band(active.channel, Some(active.freq_mhz));
    }
    if let Some(first) = surveys.first() {
        return detect_band(first.channel, Some(first.freq_mhz));
    }
    if let Some(first) = neighbors.first() {
        return first.band;
    }
    ""
}

fn survey_radios(
    iw: &str,
    iwinfo: &str,
    device: Option<&str>,
    sys_class_net: &Path,
) -> Vec<RadioSurvey> {
    let devices = match device {
        Some(dev) => vec![dev.to_string()],
        None => discover_devices(iwinfo, sys_class_net),
    };
    if devices.is_empty() {
        return Vec::new();
    }

    let mut radios = Vec::with_capacity(devices.len());
    for dev in devices {
        let surveys = match run_iw_survey_dump(iw, &dev) {
            Ok(stdout) => parse_iw_survey_dump(&stdout),
            Err(e) => {
                eprintln!("headwire: wifi survey {dev}: {e:#}");
                Vec::new()
            }
        };
        let neighbors = match run_iwinfo_scan(iwinfo, &dev) {
            Ok(stdout) => parse_raw_neighbors(&stdout),
            Err(e) => {
                eprintln!("headwire: wifi survey scan {dev}: {e:#}");
                Vec::new()
            }
        };
        let band = infer_radio_band(&surveys, &neighbors);
        radios.push(RadioSurvey {
            device: dev,
            band,
            surveys,
            neighbors,
        });
    }
    radios
}

#[derive(Default)]
struct RawCell {
    bssid: String,
    ssid: Option<String>,
    channel: u32,
    freq_mhz: Option<u32>,
    signal_dbm: Option<i32>,
    security: Option<&'static str>,
}

impl RawCell {
    fn into_network(self) -> Option<ScannedNetwork> {
        let ssid = self.ssid?;
        let security = self.security?;
        let signal_dbm = self.signal_dbm.unwrap_or(-100);
        let band = detect_band(self.channel, self.freq_mhz);
        Some(ScannedNetwork {
            ssid,
            bssid: self.bssid,
            channel: self.channel,
            band,
            signal_dbm,
            security,
        })
    }

    fn into_neighbor(self) -> Option<RawNeighbor> {
        if self.bssid.is_empty() {
            return None;
        }
        let channel = if self.channel > 0 {
            self.channel
        } else {
            self.freq_mhz.map(freq_mhz_to_channel).unwrap_or(0)
        };
        let band = detect_band(channel, self.freq_mhz);
        let freq_mhz = self
            .freq_mhz
            .or_else(|| channel_to_freq_mhz(band, channel))
            .unwrap_or(0);
        let signal_dbm = self.signal_dbm.unwrap_or(-100);
        Some(RawNeighbor {
            bssid: self.bssid,
            ssid: self.ssid.unwrap_or_default(),
            channel,
            freq_mhz,
            band,
            signal_dbm,
        })
    }
}

fn parse_raw_cells(output: &str) -> Vec<RawCell> {
    let mut cells = Vec::new();
    let mut current: Option<RawCell> = None;

    for raw_line in output.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }

        if line.starts_with("Cell ") {
            if let Some(cell) = current.take() {
                cells.push(cell);
            }
            let bssid = line
                .split_once("Address:")
                .map(|(_, rest)| rest.trim().to_ascii_uppercase())
                .unwrap_or_default();
            current = Some(RawCell {
                bssid,
                ..Default::default()
            });
            continue;
        }

        let Some(cell) = current.as_mut() else {
            continue;
        };

        if let Some(rest) = line.strip_prefix("ESSID:") {
            cell.ssid = parse_essid(rest);
            continue;
        }

        if line.starts_with("Mode:") || line.starts_with("Channel:") {
            if let Some(ch) = parse_field_value(line, "Channel:") {
                if let Ok(num) = ch.parse::<u32>() {
                    cell.channel = num;
                }
            }
            if let Some(freq) = parse_freq_mhz(line) {
                cell.freq_mhz = Some(freq);
            }
            continue;
        }

        if line.starts_with("Frequency:") || line.starts_with("Freq:") {
            if let Some(freq) = parse_freq_mhz(line) {
                cell.freq_mhz = Some(freq);
            }
            continue;
        }

        if line.starts_with("Signal:") {
            if let Some(sig) = parse_field_value(line, "Signal:") {
                if let Ok(dbm) = sig.parse::<i32>() {
                    cell.signal_dbm = Some(dbm);
                }
            }
            continue;
        }

        if let Some(rest) = line.strip_prefix("Encryption:") {
            cell.security = parse_security(rest);
        }
    }

    if let Some(cell) = current.take() {
        cells.push(cell);
    }

    cells
}

/// Parse `iwinfo <dev> scan` stdout into deduplicated, signal-sorted networks.
pub fn parse_iwinfo_scan(output: &str) -> Vec<ScannedNetwork> {
    let cells = parse_raw_cells(output)
        .into_iter()
        .filter_map(RawCell::into_network)
        .collect();
    dedupe_and_sort(cells)
}

/// Parse `iwinfo <dev> scan` stdout into un-deduplicated per-BSSID neighbor
/// records for §7.1 RF planning, preserving duplicate SSIDs and hidden BSSs.
pub fn parse_raw_neighbors(output: &str) -> Vec<RawNeighbor> {
    let mut neighbors: Vec<RawNeighbor> = parse_raw_cells(output)
        .into_iter()
        .filter_map(RawCell::into_neighbor)
        .collect();
    neighbors.sort_by(|a, b| {
        b.signal_dbm
            .cmp(&a.signal_dbm)
            .then_with(|| a.bssid.cmp(&b.bssid))
    });
    neighbors
}

fn parse_essid(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("unknown") {
        return None;
    }
    if let Some(inner) = trimmed.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            if c == '\\' {
                if let Some(next) = chars.next() {
                    out.push(next);
                }
            } else {
                out.push(c);
            }
        }
        if out.is_empty() {
            return None;
        }
        return Some(out);
    }
    Some(trimmed.to_string())
}

fn parse_field_value<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let (_, rest) = line.split_once(key)?;
    rest.split_whitespace().next()
}

fn parse_freq_mhz(line: &str) -> Option<u32> {
    let lower = line.to_ascii_lowercase();
    if let Some(idx) = lower.find("ghz") {
        let before = lower[..idx].trim_end();
        let token = before
            .rsplit(|c: char| !(c.is_ascii_digit() || c == '.'))
            .next()?;
        let ghz: f64 = token.parse().ok()?;
        if ghz > 0.0 {
            return Some((ghz * 1000.0).round() as u32);
        }
    }
    if let Some(idx) = lower.find("mhz") {
        let before = lower[..idx].trim_end();
        let token = before.rsplit(|c: char| !c.is_ascii_digit()).next()?;
        let mhz: u32 = token.parse().ok()?;
        if mhz > 0 {
            return Some(mhz);
        }
    }
    None
}

fn detect_band(channel: u32, freq_mhz: Option<u32>) -> &'static str {
    if let Some(freq) = freq_mhz {
        if (5925..=7125).contains(&freq) {
            return "6g";
        }
        if (4900..=5924).contains(&freq) {
            return "5g";
        }
        if (2400..=2500).contains(&freq) {
            return "2g";
        }
    }
    if (1..=14).contains(&channel) {
        "2g"
    } else if (15..=177).contains(&channel) {
        "5g"
    } else {
        "6g"
    }
}

fn parse_security(raw: &str) -> Option<&'static str> {
    let s = raw.trim().to_ascii_lowercase();
    if s.contains("wep") {
        return None;
    }
    let has_sae = s.contains("sae") || s.contains("wpa3");
    let has_psk = s.contains("psk") || s.contains("wpa2") || s.contains("wpa");
    if has_sae && (s.contains("mixed") || s.contains("psk") || s.contains("wpa2")) {
        Some("sae-mixed")
    } else if has_sae {
        Some("sae")
    } else if has_psk {
        Some("psk2")
    } else if s.is_empty() || s.contains("none") || s.contains("open") {
        Some("none")
    } else {
        None
    }
}

fn dedupe_and_sort(networks: Vec<ScannedNetwork>) -> Vec<ScannedNetwork> {
    let mut best: HashMap<(String, &'static str), ScannedNetwork> = HashMap::new();
    for net in networks {
        let key = (net.ssid.clone(), net.band);
        match best.get(&key) {
            Some(existing) if existing.signal_dbm >= net.signal_dbm => {}
            _ => {
                best.insert(key, net);
            }
        }
    }
    let mut out: Vec<ScannedNetwork> = best.into_values().collect();
    out.sort_by(|a, b| {
        b.signal_dbm
            .cmp(&a.signal_dbm)
            .then_with(|| a.ssid.cmp(&b.ssid))
            .then_with(|| a.band.cmp(b.band))
    });
    out
}

/// Dispatch an incoming ubus invoke for `headwire.wifi`.
pub fn handle_invoke(conn: &mut UbusConn, req: &InvokeRequest) -> Result<()> {
    match req.method.as_str() {
        "scan" => {
            let device = match req.args.get("device") {
                None | Some(Value::Null) => None,
                Some(Value::String(s)) if s.is_empty() => None,
                Some(Value::String(s)) if is_valid_ifname(s) => Some(s.as_str()),
                Some(_) => {
                    conn.reply_status(req, STATUS_INVALID_ARGUMENT)?;
                    return Ok(());
                }
            };

            let bin = iwinfo_bin();
            let sys_dir = sys_class_net_dir();
            match scan_networks(&bin, device, &sys_dir) {
                Ok(networks) => {
                    let mut out = Map::new();
                    out.insert(
                        "networks".to_string(),
                        serde_json::to_value(networks).unwrap_or(Value::Array(Vec::new())),
                    );
                    conn.reply_data(req, &out)?;
                    conn.reply_status(req, STATUS_OK)?;
                }
                Err(e) => {
                    eprintln!("headwire: wifi scan failed: {e:#}");
                    conn.reply_status(req, STATUS_UNKNOWN_ERROR)?;
                }
            }
        }
        "survey" => {
            let device = match req.args.get("device") {
                None | Some(Value::Null) => None,
                Some(Value::String(s)) if s.is_empty() => None,
                Some(Value::String(s)) if is_valid_ifname(s) => Some(s.as_str()),
                Some(_) => {
                    conn.reply_status(req, STATUS_INVALID_ARGUMENT)?;
                    return Ok(());
                }
            };

            let iw = iw_bin();
            let iwinfo = iwinfo_bin();
            let sys_dir = sys_class_net_dir();
            let radios = survey_radios(&iw, &iwinfo, device, &sys_dir);
            let mut out = Map::new();
            out.insert(
                "radios".to_string(),
                serde_json::to_value(radios).unwrap_or(Value::Array(Vec::new())),
            );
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
    use std::os::unix::fs::PermissionsExt;

    const SAMPLE_SCAN: &str = r#"
Cell 01 - Address: aa:bb:cc:dd:ee:01
          ESSID: "Cafe Open"
          Mode: Master  Channel: 6
          Signal: -68 dBm  Quality: 42/70
          Encryption: none
Cell 02 - Address: aa:bb:cc:dd:ee:02
          ESSID: "Hotel WPA2"
          Mode: Master  Channel: 36 (5.180 GHz)
          Signal: -58 dBm  Quality: 52/70
          Encryption: WPA2 PSK (CCMP)
          HT Operation:
                Primary Channel: 36
Cell 03 - Address: aa:bb:cc:dd:ee:03
          ESSID: "Hotel WPA2"
          Mode: Master  Channel: 149 (5.745 GHz)
          Signal: -44 dBm  Quality: 66/70
          Encryption: WPA2 PSK (CCMP)
Cell 04 - Address: aa:bb:cc:dd:ee:04
          ESSID: "Modern Mesh"
          Mode: Master  Channel: 44 (5.220 GHz)
          Signal: -51 dBm  Quality: 59/70
          Encryption: mixed WPA2/WPA3 PSK/SAE (CCMP)
Cell 05 - Address: aa:bb:cc:dd:ee:05
          ESSID: "WPA3 Only"
          Mode: Master  Channel: 5 (5.975 GHz)
          Signal: -49 dBm  Quality: 61/70
          Encryption: WPA3 SAE (CCMP)
Cell 06 - Address: aa:bb:cc:dd:ee:06
          ESSID: "Hotel WPA2"
          Mode: Master  Channel: 11 (2.462 GHz)
          Signal: -62 dBm  Quality: 48/70
          Encryption: WPA2 PSK (CCMP)
Cell 07 - Address: aa:bb:cc:dd:ee:07
          ESSID: unknown
          Mode: Master  Channel: 1
          Signal: -40 dBm  Quality: 70/70
          Encryption: none
Cell 08 - Address: aa:bb:cc:dd:ee:08
          ESSID: ""
          Mode: Master  Channel: 11
          Signal: -41 dBm  Quality: 69/70
          Encryption: WPA2 PSK (CCMP)
Cell 09 - Address: aa:bb:cc:dd:ee:09
          ESSID: "Legacy WEP"
          Mode: Master  Channel: 6
          Signal: -35 dBm  Quality: 70/70
          Encryption: WEP Open System (WEP-40)
"#;

    #[test]
    fn parse_scan_variants_multiband_and_dedupe() {
        let nets = parse_iwinfo_scan(SAMPLE_SCAN);
        assert_eq!(nets.len(), 5, "unexpected networks: {nets:?}");

        // Sorted descending by signal_dbm.
        assert_eq!(nets[0].ssid, "Hotel WPA2");
        assert_eq!(nets[0].band, "5g");
        assert_eq!(nets[0].channel, 149);
        assert_eq!(nets[0].bssid, "AA:BB:CC:DD:EE:03");
        assert_eq!(nets[0].signal_dbm, -44);
        assert_eq!(nets[0].security, "psk2");

        // 6 GHz channel 5 detected from frequency (does not collide with 2.4 GHz ch 5).
        assert_eq!(nets[1].ssid, "WPA3 Only");
        assert_eq!(nets[1].band, "6g");
        assert_eq!(nets[1].channel, 5);
        assert_eq!(nets[1].signal_dbm, -49);
        assert_eq!(nets[1].security, "sae");

        assert_eq!(nets[2].ssid, "Modern Mesh");
        assert_eq!(nets[2].band, "5g");
        assert_eq!(nets[2].security, "sae-mixed");

        // Same SSID on a different band is preserved separately.
        assert_eq!(nets[3].ssid, "Hotel WPA2");
        assert_eq!(nets[3].band, "2g");
        assert_eq!(nets[3].channel, 11);
        assert_eq!(nets[3].signal_dbm, -62);
        assert_eq!(nets[3].security, "psk2");

        assert_eq!(nets[4].ssid, "Cafe Open");
        assert_eq!(nets[4].band, "2g");
        assert_eq!(nets[4].channel, 6);
        assert_eq!(nets[4].signal_dbm, -68);
        assert_eq!(nets[4].security, "none");
    }

    #[test]
    fn parse_interfaces_list() {
        let out = r#"phy0-ap0  ESSID: "Headwires"
          Access Point: 94:83:C4:00:00:01
          Mode: Master  Channel: 6 (2.437 GHz)  HT Mode: HE20

phy1-sta0 ESSID: unknown
          Mode: Client  Channel: 36 (5.180 GHz)
"#;
        assert_eq!(
            parse_iwinfo_interfaces(out),
            vec!["phy0-ap0".to_string(), "phy1-sta0".to_string()]
        );
    }

    #[test]
    fn scan_with_mock_iwinfo_binary() {
        let dir = tempfile::tempdir().unwrap();
        let script_path = dir.path().join("mock-iwinfo");
        let script = format!(
            "#!/bin/sh\nif [ \"$#\" -eq 0 ]; then\n  printf 'phy0-sta0  ESSID: unknown\\n'\n  exit 0\nfi\nif [ \"$1\" = \"phy0-sta0\" ] && [ \"$2\" = \"scan\" ]; then\n  cat <<'EOF'\n{SAMPLE_SCAN}\nEOF\n  exit 0\nfi\nexit 1\n"
        );
        fs::write(&script_path, script).unwrap();
        fs::set_permissions(&script_path, fs::Permissions::from_mode(0o755)).unwrap();

        let nets = scan_networks(script_path.to_str().unwrap(), None, dir.path()).unwrap();
        assert_eq!(nets.len(), 5);
        assert_eq!(nets[0].ssid, "Hotel WPA2");

        let targeted =
            scan_networks(script_path.to_str().unwrap(), Some("phy0-sta0"), dir.path()).unwrap();
        assert_eq!(targeted, nets);
    }

    #[test]
    fn discover_sysfs_fallback_and_ifname_validation() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("wlan0/wireless")).unwrap();
        fs::create_dir_all(dir.path().join("eth0")).unwrap();
        assert_eq!(
            discover_sysfs_wireless(dir.path()),
            vec!["wlan0".to_string()]
        );

        assert!(is_valid_ifname("phy0-sta0"));
        assert!(is_valid_ifname("wlan0.1"));
        assert!(!is_valid_ifname(""));
        assert!(!is_valid_ifname("-help"));
        assert!(!is_valid_ifname("wlan0;id"));
    }

    const SAMPLE_SURVEY_2G: &str = r#"
Survey data from phy0-ap0
	frequency:			2412 MHz
	noise:				-95 dBm
	channel active time:		1000 ms
	channel busy time:		120 ms
	channel receive time:		50 ms
	channel transmit time:		10 ms
Survey data from phy0-ap0
	frequency:			2437 MHz [in use]
	noise:				-91 dBm
	channel active time:		4000 ms
	channel busy time:		2500 ms
Survey data from phy0-ap0
	frequency:			2462 MHz
	channel active time:		0 ms
	channel busy time:		0 ms
Survey data from phy0-ap0
	frequency:			2484 MHz
	channel active time:		100 ms
	channel busy time:		150 ms
"#;

    const SAMPLE_SURVEY_5G: &str = r#"
Survey data from phy1-ap0
	frequency:			5180 MHz [in use]
	noise:				-96 dBm
	channel active time:		5000 ms
	channel busy time:		350 ms
Survey data from phy1-ap0
	frequency:			5745 MHz
	noise:				-94 dBm
	channel active time:		2000 ms
	channel busy time:		400 ms
Survey data from phy1-ap0
	frequency:			5975 MHz
	channel active time:		300 ms
	channel busy time:		100 ms
"#;

    #[test]
    fn parse_iw_survey_dump_entries_noise_and_busy_pct() {
        let s2 = parse_iw_survey_dump(SAMPLE_SURVEY_2G);
        assert_eq!(s2.len(), 4);

        assert_eq!(
            s2[0],
            ChannelSurvey {
                freq_mhz: 2412,
                channel: 1,
                in_use: false,
                noise_dbm: Some(-95),
                active_ms: 1000,
                busy_ms: 120,
                busy_pct: 12,
            }
        );
        assert_eq!(
            s2[1],
            ChannelSurvey {
                freq_mhz: 2437,
                channel: 6,
                in_use: true,
                noise_dbm: Some(-91),
                active_ms: 4000,
                busy_ms: 2500,
                busy_pct: 63,
            }
        );
        assert_eq!(
            s2[2],
            ChannelSurvey {
                freq_mhz: 2462,
                channel: 11,
                in_use: false,
                noise_dbm: None,
                active_ms: 0,
                busy_ms: 0,
                busy_pct: 0,
            }
        );
        // Channel 14 (2484 MHz) and busy_ms > active_ms clamped to 100%.
        assert_eq!(s2[3].channel, 14);
        assert_eq!(s2[3].busy_pct, 100);

        let s5 = parse_iw_survey_dump(SAMPLE_SURVEY_5G);
        assert_eq!(s5.len(), 3);
        assert_eq!(s5[0].channel, 36);
        assert!(s5[0].in_use);
        assert_eq!(s5[0].busy_pct, 7);
        assert_eq!(s5[1].channel, 149);
        assert_eq!(s5[1].busy_pct, 20);
        assert_eq!(s5[2].freq_mhz, 5975);
        assert_eq!(s5[2].channel, 5);
        assert_eq!(s5[2].noise_dbm, None);
        assert_eq!(s5[2].busy_pct, 33);
    }

    #[test]
    fn parse_raw_neighbors_preserves_duplicate_ssids_and_hidden_bsss() {
        let neighbors = parse_raw_neighbors(SAMPLE_SCAN);
        // All 9 cells preserved (no deduplication, hidden SSIDs & WEP kept).
        assert_eq!(neighbors.len(), 9, "unexpected neighbors: {neighbors:?}");

        // Duplicate SSID "Hotel WPA2" on 5 GHz (ch 36 and ch 149) AND 2.4 GHz (ch 11) all preserved.
        let hotel: Vec<&RawNeighbor> = neighbors
            .iter()
            .filter(|n| n.ssid == "Hotel WPA2")
            .collect();
        assert_eq!(
            hotel.len(),
            3,
            "expected all 3 Hotel WPA2 BSSIDs: {hotel:?}"
        );
        assert!(hotel.iter().any(|n| n.bssid == "AA:BB:CC:DD:EE:02"
            && n.channel == 36
            && n.freq_mhz == 5180
            && n.band == "5g"));
        assert!(hotel.iter().any(|n| n.bssid == "AA:BB:CC:DD:EE:03"
            && n.channel == 149
            && n.freq_mhz == 5745
            && n.band == "5g"));
        assert!(hotel.iter().any(|n| n.bssid == "AA:BB:CC:DD:EE:06"
            && n.channel == 11
            && n.freq_mhz == 2462
            && n.band == "2g"));

        // Hidden BSSs (ESSID: unknown and ESSID: "") are both preserved with empty ssid.
        let hidden: Vec<&RawNeighbor> = neighbors.iter().filter(|n| n.ssid.is_empty()).collect();
        assert_eq!(hidden.len(), 2, "expected both hidden BSSs: {hidden:?}");
        assert!(hidden.iter().any(|n| n.bssid == "AA:BB:CC:DD:EE:07"
            && n.channel == 1
            && n.freq_mhz == 2412
            && n.signal_dbm == -40));
        assert!(hidden.iter().any(|n| n.bssid == "AA:BB:CC:DD:EE:08"
            && n.channel == 11
            && n.freq_mhz == 2462
            && n.signal_dbm == -41));

        // 6 GHz channel 5 keeps exact frequency and band.
        assert!(neighbors.iter().any(|n| n.bssid == "AA:BB:CC:DD:EE:05"
            && n.channel == 5
            && n.freq_mhz == 5975
            && n.band == "6g"));

        // Sorted descending by signal_dbm.
        for pair in neighbors.windows(2) {
            assert!(pair[0].signal_dbm >= pair[1].signal_dbm);
        }
    }

    #[test]
    fn survey_with_mock_iw_and_iwinfo_and_graceful_iw_failure() {
        let dir = tempfile::tempdir().unwrap();
        let iw_script = dir.path().join("mock-iw");
        let iwinfo_script = dir.path().join("mock-iwinfo");
        let failing_iw = dir.path().join("fail-iw");

        fs::write(
            &iw_script,
            format!(
                "#!/bin/sh\nif [ \"$1\" = \"dev\" ] && [ \"$3\" = \"survey\" ] && [ \"$4\" = \"dump\" ]; then\n  case \"$2\" in\n    phy0-ap0)\n      cat <<'EOF'\n{SAMPLE_SURVEY_2G}\nEOF\n      exit 0\n      ;;\n    phy1-ap0)\n      cat <<'EOF'\n{SAMPLE_SURVEY_5G}\nEOF\n      exit 0\n      ;;\n  esac\nfi\nexit 1\n"
            ),
        )
        .unwrap();
        fs::set_permissions(&iw_script, fs::Permissions::from_mode(0o755)).unwrap();

        fs::write(
            &iwinfo_script,
            format!(
                "#!/bin/sh\nif [ \"$#\" -eq 0 ]; then\n  printf 'phy0-ap0  ESSID: \"Home\"\\nphy1-ap0  ESSID: \"Home\"\\n'\n  exit 0\nfi\nif [ \"$2\" = \"scan\" ]; then\n  cat <<'EOF'\n{SAMPLE_SCAN}\nEOF\n  exit 0\nfi\nexit 1\n"
            ),
        )
        .unwrap();
        fs::set_permissions(&iwinfo_script, fs::Permissions::from_mode(0o755)).unwrap();

        fs::write(&failing_iw, "#!/bin/sh\nexit 1\n").unwrap();
        fs::set_permissions(&failing_iw, fs::Permissions::from_mode(0o755)).unwrap();

        let radios = survey_radios(
            iw_script.to_str().unwrap(),
            iwinfo_script.to_str().unwrap(),
            None,
            dir.path(),
        );
        assert_eq!(radios.len(), 2);
        assert_eq!(radios[0].device, "phy0-ap0");
        assert_eq!(radios[0].band, "2g");
        assert_eq!(radios[0].surveys.len(), 4);
        assert_eq!(radios[0].neighbors.len(), 9);

        assert_eq!(radios[1].device, "phy1-ap0");
        assert_eq!(radios[1].band, "5g");
        assert_eq!(radios[1].surveys.len(), 3);
        assert_eq!(radios[1].neighbors.len(), 9);

        // Targeted single-device query.
        let single = survey_radios(
            iw_script.to_str().unwrap(),
            iwinfo_script.to_str().unwrap(),
            Some("phy1-ap0"),
            dir.path(),
        );
        assert_eq!(single.len(), 1);
        assert_eq!(single[0].device, "phy1-ap0");
        assert_eq!(single[0].band, "5g");

        // Failing or missing iw returns empty surveys gracefully while preserving neighbors.
        let degraded = survey_radios(
            failing_iw.to_str().unwrap(),
            iwinfo_script.to_str().unwrap(),
            Some("phy0-ap0"),
            dir.path(),
        );
        assert_eq!(degraded.len(), 1);
        assert!(degraded[0].surveys.is_empty());
        assert_eq!(degraded[0].neighbors.len(), 9);

        let missing = survey_radios(
            dir.path().join("no-such-iw").to_str().unwrap(),
            iwinfo_script.to_str().unwrap(),
            Some("phy0-ap0"),
            dir.path(),
        );
        assert_eq!(missing.len(), 1);
        assert!(missing[0].surveys.is_empty());
        assert_eq!(missing[0].neighbors.len(), 9);
    }
}
