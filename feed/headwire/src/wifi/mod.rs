//! On-device Wi-Fi scan provider (`headwire.wifi`) (design §5.13, §7.3).
//!
//! Exposed on ubus as `headwire.wifi` with a `scan` method that shells out to
//! `iwinfo` (overrideable via `HW_IWINFO_BIN` for tests) and parses results
//! into normalized JSON records.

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

pub const WIFI_METHODS: &[MethodSpec] = &[MethodSpec {
    name: "scan",
    args: SCAN_ARGS,
}];

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ScannedNetwork {
    pub ssid: String,
    pub bssid: String,
    pub channel: u32,
    pub band: &'static str,
    pub signal_dbm: i32,
    pub security: &'static str,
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
}

/// Parse `iwinfo <dev> scan` stdout into deduplicated, signal-sorted networks.
pub fn parse_iwinfo_scan(output: &str) -> Vec<ScannedNetwork> {
    let mut cells = Vec::new();
    let mut current: Option<RawCell> = None;

    for raw_line in output.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }

        if line.starts_with("Cell ") {
            if let Some(cell) = current.take() {
                if let Some(net) = cell.into_network() {
                    cells.push(net);
                }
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
        if let Some(net) = cell.into_network() {
            cells.push(net);
        }
    }

    dedupe_and_sort(cells)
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
}
