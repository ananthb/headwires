//! On-device hardware discovery provider (`headwire.device`) (design §4, §5).
//!
//! Exposed on ubus as `headwire.device` with an `info` method that reads
//! `<HW_PREFIX>/etc/board.json`, `<HW_PREFIX>/etc/config/wireless`, and falls
//! back to `<HW_PREFIX>/sys/class/ieee80211/phy*` when no UCI wireless devices
//! are present. Output matches `head::render::Device` verbatim.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use anyhow::Result;
use headwire_proto::ubus::{
    ArgSpec, BlobMsgType, InvokeRequest, MethodSpec, UbusConn, STATUS_INVALID_ARGUMENT,
    STATUS_METHOD_NOT_FOUND, STATUS_OK,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::agent::identity;
use crate::safety::Paths;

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

/// Discover board ID, Ethernet ports, and wireless radios under `paths`.
pub fn discover(paths: &Paths) -> DeviceInfo {
    let (board, ports) = read_board_json(&paths.board_json);
    let mut radios = read_wireless_uci(&paths.wireless_config);
    if radios.is_empty() {
        radios = discover_sysfs_radios(&paths.ieee80211_dir);
    }
    let dpp_netaccesskey_pub = identity::load_dpp_pub_hex(&paths.root);
    let memtotal_kb = read_memtotal_kb(paths);
    let degraded = memtotal_kb.map(|kb| kb < DEGRADED_MEM_THRESHOLD_KB);
    DeviceInfo {
        board,
        ports,
        radios,
        dpp_netaccesskey_pub,
        memtotal_kb,
        degraded,
    }
}

/// Dispatch an incoming ubus invoke for `headwire.device`.
pub fn handle_invoke(paths: &Paths, conn: &mut UbusConn, req: &InvokeRequest) -> Result<()> {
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
}
