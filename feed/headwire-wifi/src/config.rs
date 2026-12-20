//! Configuration, paths, DPP credential loading, and backhaul radio selection
//! for `headwire-wifi` (design §3, §5.4, §5.8, §5.10).

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use headwire_proto::dpp::{verify_connector, VerifiedConnector};
use headwire_proto::id::{site_id8, wire_id};
use serde::{Deserialize, Serialize};

/// All filesystem paths owned or read by `headwire-wifi`, rooted at `HW_PREFIX`.
#[derive(Debug, Clone)]
pub struct WifiPaths {
    pub prefix: String,
    pub root: PathBuf,
    pub bootstrap: PathBuf,
    pub identity_dir: PathBuf,
    pub static_pub: PathBuf,
    pub dpp_netaccesskey: PathBuf,
    pub dpp_netaccesskey_pub: PathBuf,
    pub dpp_connector: PathBuf,
    pub dpp_csign: PathBuf,
    pub headwire_uci: PathBuf,
    pub wireless_uci: PathBuf,
    pub board_json: PathBuf,
    pub run_dir: PathBuf,
    pub state_file: PathBuf,
    pub ubus_sock: PathBuf,
    pub hostapd_bin: PathBuf,
    pub hostapd_cli_bin: PathBuf,
    pub wpa_supplicant_bin: PathBuf,
    pub wpa_cli_bin: PathBuf,
    pub iw_bin: PathBuf,
}

impl WifiPaths {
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
        let bin_override = |env_key: &str, name: &str| -> PathBuf {
            std::env::var(env_key)
                .ok()
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| {
                    if p.is_empty() {
                        PathBuf::from(name)
                    } else {
                        join(&format!("/sbin/{name}"))
                    }
                })
        };

        Self {
            prefix: p.clone(),
            root: join("/etc/headwire"),
            bootstrap: join("/etc/headwire/bootstrap.json"),
            identity_dir: join("/etc/headwire/identity"),
            static_pub: join("/etc/headwire/identity/static.pub"),
            dpp_netaccesskey: join("/etc/headwire/identity/dpp_netaccesskey"),
            dpp_netaccesskey_pub: join("/etc/headwire/identity/dpp_netaccesskey.pub"),
            dpp_connector: join("/etc/headwire/identity/dpp_connector"),
            dpp_csign: join("/etc/headwire/identity/dpp_csign"),
            headwire_uci: join("/etc/config/headwire"),
            wireless_uci: join("/etc/config/wireless"),
            board_json: join("/etc/board.json"),
            run_dir: join("/var/run/headwire-wifi"),
            state_file: join("/var/run/headwire-wifi.state.json"),
            ubus_sock: join("/var/run/ubus/ubus.sock"),
            hostapd_bin: bin_override("HW_HOSTAPD_BIN", "hostapd"),
            hostapd_cli_bin: bin_override("HW_HOSTAPD_CLI_BIN", "hostapd_cli"),
            wpa_supplicant_bin: bin_override("HW_WPA_SUPPLICANT_BIN", "wpa_supplicant"),
            wpa_cli_bin: bin_override("HW_WPA_CLI_BIN", "wpa_cli"),
            iw_bin: bin_override("HW_IW_BIN", "iw"),
        }
    }

    /// Overrides the state directory (equivalent to `-d <state_dir>`).
    pub fn with_state_dir(mut self, dir: &Path) -> Self {
        self.root = dir.to_path_buf();
        self.bootstrap = dir.join("bootstrap.json");
        self.identity_dir = dir.join("identity");
        self.static_pub = self.identity_dir.join("static.pub");
        self.dpp_netaccesskey = self.identity_dir.join("dpp_netaccesskey");
        self.dpp_netaccesskey_pub = self.identity_dir.join("dpp_netaccesskey.pub");
        self.dpp_connector = self.identity_dir.join("dpp_connector");
        self.dpp_csign = self.identity_dir.join("dpp_csign");
        self
    }

    /// True when running under a non-empty `HW_PREFIX` sandbox/test root.
    pub fn is_prefixed(&self) -> bool {
        !self.prefix.is_empty()
    }
}

/// Returns true only when running under a non-empty `HW_PREFIX` sandbox and
/// `HW_WIFI_FAST_TIMERS=1` is explicitly set (host E2E tests).
pub fn fast_timers_enabled(is_prefixed: bool) -> bool {
    is_prefixed
        && std::env::var("HW_WIFI_FAST_TIMERS")
            .ok()
            .as_deref()
            .is_some_and(|v| v.trim() == "1")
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
        f.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(mode))
            .with_context(|| format!("chmod {}", tmp.display()))?;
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

/// Minimal `bootstrap.json` fields required by `headwire-wifi`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WifiBootstrap {
    pub site_id: String,
    pub site8: [u8; 8],
}

#[derive(Deserialize)]
struct RawBootstrap {
    site_id: Option<String>,
}

/// Loads `site_id` and derives `site8` from `bootstrap.json`.
pub fn load_bootstrap(path: &Path) -> Result<WifiBootstrap> {
    let raw_bytes = fs::read(path)
        .with_context(|| format!("bootstrap {} missing or unreadable", path.display()))?;
    let raw: RawBootstrap = serde_json::from_slice(&raw_bytes)
        .with_context(|| format!("bootstrap {} is not valid JSON", path.display()))?;
    let site_id = raw
        .site_id
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow::anyhow!("bootstrap lacks site_id"))?;
    let site8 = site_id8(&site_id);
    Ok(WifiBootstrap { site_id, site8 })
}

/// Derives `wire_id` from the device's 32-byte X25519 `identity/static.pub`.
pub fn load_wire_id(paths: &WifiPaths) -> Option<[u8; 6]> {
    let raw = fs::read(&paths.static_pub).ok()?;
    if raw.len() != 32 {
        return None;
    }
    Some(wire_id(&raw))
}

/// Derives a deterministic locally-administered unicast MAC/BSSID from `wire_id`.
pub fn mac_from_wire_id(id: &[u8; 6]) -> String {
    format!(
        "{:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
        (id[0] & 0xfe) | 0x02,
        id[1],
        id[2],
        id[3],
        id[4],
        id[5]
    )
}

/// DPP network access credentials stored under `identity/` (§3, §5.10).
#[derive(Clone, PartialEq, Eq)]
pub struct DppCredentials {
    pub netaccesskey: String,
    pub netaccesskey_pub: String,
    pub connector: String,
    pub csign: String,
}

impl std::fmt::Debug for DppCredentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DppCredentials")
            .field("netaccesskey_pub", &self.netaccesskey_pub)
            .field("csign", &self.csign)
            .field("has_connector", &!self.connector.is_empty())
            .finish()
    }
}

impl DppCredentials {
    /// Verifies the stored connector against `csign`, `site_id`, and (if present)
    /// the local `dpp_netaccesskey.pub`.
    pub fn verify_for_site(&self, site_id: &str) -> Result<VerifiedConnector> {
        let verified = verify_connector(&self.connector, &self.csign, site_id)?;
        if !self.netaccesskey_pub.is_empty()
            && !verified
                .pub_spki_hex
                .eq_ignore_ascii_case(&self.netaccesskey_pub)
        {
            bail!("stored DPP connector netAccessKey does not match local dpp_netaccesskey.pub");
        }
        Ok(verified)
    }
}

fn read_trimmed(path: &Path) -> Option<String> {
    let raw = fs::read_to_string(path).ok()?;
    let trimmed = raw.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// Loads DPP credentials if `dpp_netaccesskey`, `dpp_connector`, and `dpp_csign`
/// are all present and non-empty.
pub fn load_dpp_credentials(paths: &WifiPaths) -> Option<DppCredentials> {
    let netaccesskey = read_trimmed(&paths.dpp_netaccesskey)?;
    let connector = read_trimmed(&paths.dpp_connector)?;
    let csign = read_trimmed(&paths.dpp_csign)?.to_ascii_lowercase();
    let netaccesskey_pub = read_trimmed(&paths.dpp_netaccesskey_pub)
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    Some(DppCredentials {
        netaccesskey,
        netaccesskey_pub,
        connector,
        csign,
    })
}

/// Parsed `/etc/config/headwire` fields relevant to `headwire-wifi` (§5.8, §7.1).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WifiUciConfig {
    pub meshing: bool,
    pub site_id: Option<String>,
    pub backhaul_channel: Option<u32>,
}

fn parse_bool_uci(val: &str) -> bool {
    matches!(
        val.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

/// Parses `/etc/config/headwire` for `meshing`, `site_id`, and `backhaul_channel`.
pub fn parse_headwire_uci(raw: &str) -> WifiUciConfig {
    let mut cfg = WifiUciConfig::default();
    let mut in_main = false;

    for line in raw.lines() {
        let tokens = tokenize_uci_line(line);
        if tokens.is_empty() {
            continue;
        }
        match tokens[0].as_str() {
            "config" => {
                in_main = tokens.get(1).map(String::as_str) == Some("headwire");
            }
            "option" if in_main && tokens.len() >= 3 => match tokens[1].as_str() {
                "meshing" => cfg.meshing = parse_bool_uci(&tokens[2]),
                "site_id" if !tokens[2].trim().is_empty() => {
                    cfg.site_id = Some(tokens[2].trim().to_string());
                }
                "backhaul_channel" => {
                    cfg.backhaul_channel =
                        tokens[2].trim().parse::<u32>().ok().filter(|&ch| ch > 0);
                }
                _ => {}
            },
            _ => {}
        }
    }

    cfg
}

/// Loads `/etc/config/headwire`, returning defaults if absent.
pub fn load_headwire_uci(paths: &WifiPaths) -> WifiUciConfig {
    fs::read_to_string(&paths.headwire_uci)
        .map(|raw| parse_headwire_uci(&raw))
        .unwrap_or_default()
}

/// One physical wireless radio discovered from UCI or `/etc/board.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RadioDesc {
    pub name: String,
    pub path: String,
    pub band: String,
    pub channel: Option<u32>,
    pub freq_mhz: Option<u32>,
}

/// Maps a Wi-Fi band + channel number to its center frequency in MHz.
pub fn channel_to_freq_mhz(band: &str, channel: u32) -> Option<u32> {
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

/// Maps a center frequency in MHz back to an IEEE 802.11 channel number.
pub fn freq_mhz_to_channel(freq_mhz: u32) -> u32 {
    if freq_mhz == 2484 {
        14
    } else if (2412..=2472).contains(&freq_mhz) {
        (freq_mhz - 2407) / 5
    } else if (5005..=5900).contains(&freq_mhz) {
        (freq_mhz - 5000) / 5
    } else if (5955..=7115).contains(&freq_mhz) {
        (freq_mhz - 5950) / 5
    } else {
        36
    }
}

/// Returns the configured frequency for `radio`, or a band default if unset.
pub fn default_freq_for_radio(radio: &RadioDesc) -> u32 {
    if let Some(f) = radio.freq_mhz {
        return f;
    }
    if let Some(ch) = radio.channel {
        if let Some(f) = channel_to_freq_mhz(&radio.band, ch) {
            return f;
        }
    }
    match radio.band.as_str() {
        "6g" => 5975,
        "2g" => 2412,
        _ => 5180,
    }
}

/// Resolves `(channel, freq_mhz)` for `bh-ap`, honoring an explicit
/// `backhaul_channel` from `/etc/config/headwire` (§7.1) when valid for
/// `radio`, and otherwise falling back to `default_freq_for_radio(radio)`.
pub fn resolve_backhaul_channel_and_freq(
    radio: &RadioDesc,
    backhaul_channel: Option<u32>,
) -> (u32, u32) {
    if let Some(ch) = backhaul_channel {
        if let Some(freq) = channel_to_freq_mhz(&radio.band, ch) {
            return (ch, freq);
        }
        if radio.band.is_empty() {
            let inferred = resolve_band(None, Some(ch), None);
            if let Some(freq) = channel_to_freq_mhz(&inferred, ch) {
                return (ch, freq);
            }
        }
    }
    let freq_mhz = default_freq_for_radio(radio);
    let channel = radio
        .channel
        .unwrap_or_else(|| freq_mhz_to_channel(freq_mhz));
    (channel, freq_mhz)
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

#[derive(Default)]
struct RawRadio {
    name: String,
    path: String,
    band: Option<String>,
    channel: Option<u32>,
    hwmode: Option<String>,
}

impl RawRadio {
    fn into_desc(self) -> RadioDesc {
        let band = resolve_band(self.band.as_deref(), self.channel, self.hwmode.as_deref());
        let freq_mhz = self.channel.and_then(|ch| channel_to_freq_mhz(&band, ch));
        RadioDesc {
            name: self.name,
            path: self.path,
            band,
            channel: self.channel,
            freq_mhz,
        }
    }
}

/// Parses `config wifi-device` sections from `/etc/config/wireless`.
pub fn parse_wireless_radios(raw: &str) -> Vec<RadioDesc> {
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
                    radios.push(r.into_desc());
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
            "option" if tokens.len() >= 3 => {
                if let Some(r) = current.as_mut() {
                    let val = tokens[2].as_str();
                    match tokens[1].as_str() {
                        "path" => r.path = val.to_string(),
                        "band" => r.band = Some(val.to_string()),
                        "channel" => r.channel = val.parse::<u32>().ok(),
                        "hwmode" => r.hwmode = Some(val.to_string()),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    if let Some(r) = current.take() {
        radios.push(r.into_desc());
    }
    radios.sort_by(|a, b| a.name.cmp(&b.name));
    radios
}

#[derive(Default, Deserialize)]
struct BoardJson {
    #[serde(default)]
    wlan: BTreeMap<String, BoardWlanEntry>,
}

#[derive(Default, Deserialize)]
struct BoardWlanEntry {
    #[serde(default)]
    path: String,
    #[serde(default)]
    info: Option<BoardWlanInfo>,
}

#[derive(Default, Deserialize)]
struct BoardWlanInfo {
    #[serde(default)]
    bands: BTreeMap<String, serde_json::Value>,
}

/// Parses wireless radios from OpenWrt `/etc/board.json` (`wlan` map) when
/// `/etc/config/wireless` is absent or empty.
pub fn parse_board_radios(raw: &str) -> Vec<RadioDesc> {
    let Ok(parsed) = serde_json::from_str::<BoardJson>(raw) else {
        return Vec::new();
    };
    let mut out: Vec<RadioDesc> = parsed
        .wlan
        .into_iter()
        .enumerate()
        .map(|(idx, (phy_name, entry))| {
            let band = entry
                .info
                .as_ref()
                .map(|i| {
                    if i.bands.keys().any(|k| k.eq_ignore_ascii_case("6G")) {
                        "6g".to_string()
                    } else if i.bands.keys().any(|k| k.eq_ignore_ascii_case("5G")) {
                        "5g".to_string()
                    } else if i.bands.keys().any(|k| k.eq_ignore_ascii_case("2G")) {
                        "2g".to_string()
                    } else {
                        String::new()
                    }
                })
                .unwrap_or_default();
            let name = phy_name
                .strip_prefix("phy")
                .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
                .map(|s| format!("radio{s}"))
                .unwrap_or_else(|| format!("radio{idx}"));
            RadioDesc {
                name,
                path: entry.path,
                band,
                channel: None,
                freq_mhz: None,
            }
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// Loads radios from `/etc/config/wireless`, falling back to `/etc/board.json`.
pub fn load_radios(paths: &WifiPaths) -> Vec<RadioDesc> {
    if let Ok(raw) = fs::read_to_string(&paths.wireless_uci) {
        let parsed = parse_wireless_radios(&raw);
        if !parsed.is_empty() {
            return parsed;
        }
    }
    if let Ok(raw) = fs::read_to_string(&paths.board_json) {
        return parse_board_radios(&raw);
    }
    Vec::new()
}

/// Selects the backhaul radio per §5.4:
/// 1. Explicit `--radio` override if provided.
/// 2. Dedicated 3rd radio when 3+ radios are present.
/// 3. First 5 GHz radio on dual-band hardware.
/// 4. First available radio otherwise.
pub fn select_backhaul_radio(radios: &[RadioDesc], override_name: Option<&str>) -> RadioDesc {
    if let Some(name) = override_name.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(found) = radios.iter().find(|r| r.name == name) {
            return found.clone();
        }
        return RadioDesc {
            name: name.to_string(),
            path: String::new(),
            band: "5g".to_string(),
            channel: Some(36),
            freq_mhz: Some(5180),
        };
    }

    if radios.len() >= 3 {
        return radios[2].clone();
    }

    if let Some(r5) = radios.iter().find(|r| r.band == "5g") {
        return r5.clone();
    }

    radios.first().cloned().unwrap_or(RadioDesc {
        name: "radio0".to_string(),
        path: String::new(),
        band: "5g".to_string(),
        channel: Some(36),
        freq_mhz: Some(5180),
    })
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

#[cfg(test)]
mod tests {
    use super::*;
    use headwire_proto::dpp::{sign_connector, DppKeypair};

    #[test]
    fn radio_selection_three_two_one_and_override() {
        let tri = parse_wireless_radios(
            r#"
config wifi-device 'radio2'
    option band '6g'
    option channel '5'
    option path 'pci0/2'

config wifi-device 'radio0'
    option band '2g'
    option channel '6'
    option path 'platform/0'

config wifi-device 'radio1'
    option band '5g'
    option channel '36'
    option path 'platform/1'
"#,
        );
        assert_eq!(tri.len(), 3);
        assert_eq!(select_backhaul_radio(&tri, None).name, "radio2");
        assert_eq!(select_backhaul_radio(&tri, None).freq_mhz, Some(5975));
        assert_eq!(select_backhaul_radio(&tri, Some("radio1")).name, "radio1");
        assert_eq!(select_backhaul_radio(&tri, Some("radio9")).name, "radio9");

        // Dual-band selects 5g radio.
        let dual = tri[..2].to_vec();
        assert_eq!(select_backhaul_radio(&dual, None).name, "radio1");
        assert_eq!(select_backhaul_radio(&dual, None).freq_mhz, Some(5180));

        // Single radio falls back to first radio.
        let single = tri[..1].to_vec();
        assert_eq!(select_backhaul_radio(&single, None).name, "radio0");
        assert_eq!(select_backhaul_radio(&single, None).freq_mhz, Some(2437));
    }

    #[test]
    fn board_json_radios_fallback() {
        let raw = r#"{
            "wlan": {
                "phy0": { "path": "soc/w0", "info": { "bands": { "2G": {} } } },
                "phy1": { "path": "soc/w1", "info": { "bands": { "5G": {} } } }
            }
        }"#;
        let radios = parse_board_radios(raw);
        assert_eq!(radios.len(), 2);
        assert_eq!(radios[0].name, "radio0");
        assert_eq!(radios[0].band, "2g");
        assert_eq!(radios[1].name, "radio1");
        assert_eq!(radios[1].band, "5g");
        assert_eq!(select_backhaul_radio(&radios, None).name, "radio1");
    }

    #[test]
    fn headwire_uci_and_dpp_credentials_roundtrip() {
        let uci = parse_headwire_uci(
            r#"
config headwire 'main'
    option site_id 'site-abc'
    option meshing '1'
config port 'p1'
    option meshing '0'
"#,
        );
        assert_eq!(uci.site_id.as_deref(), Some("site-abc"));
        assert!(uci.meshing);

        let dir = tempfile::tempdir().unwrap();
        let paths = WifiPaths::new(dir.path().to_str().unwrap());
        let cfg = DppKeypair::generate();
        let dev = DppKeypair::generate();
        let conn =
            sign_connector(&cfg, "site-abc", &dev.public_spki_hex(), &["ap", "sta"]).unwrap();

        fs::create_dir_all(&paths.identity_dir).unwrap();
        fs::write(&paths.bootstrap, r#"{"site_id":"site-abc"}"#).unwrap();
        assert!(load_dpp_credentials(&paths).is_none());

        fs::write(&paths.dpp_netaccesskey, dev.private_pkcs8_hex()).unwrap();
        fs::write(&paths.dpp_netaccesskey_pub, dev.public_spki_hex()).unwrap();
        fs::write(&paths.dpp_csign, cfg.public_spki_hex()).unwrap();
        fs::write(&paths.dpp_connector, &conn).unwrap();

        let boot = load_bootstrap(&paths.bootstrap).unwrap();
        assert_eq!(boot.site_id, "site-abc");
        let creds = load_dpp_credentials(&paths).unwrap();
        assert!(!format!("{creds:?}").contains(&dev.private_pkcs8_hex()));
        let verified = creds.verify_for_site("site-abc").unwrap();
        assert_eq!(verified.roles, vec!["ap", "sta"]);
        assert!(creds.verify_for_site("other-site").is_err());
    }

    #[test]
    fn headwire_uci_backhaul_channel_parsing_and_frequency_resolution() {
        let uci = parse_headwire_uci(
            r#"
config headwire 'main'
    option site_id 'site-rf'
    option meshing '1'
    option backhaul_channel '149'
config port 'p1'
    option backhaul_channel '36'
"#,
        );
        assert_eq!(uci.backhaul_channel, Some(149));

        let auto_uci = parse_headwire_uci(
            r#"
config headwire 'main'
    option backhaul_channel 'auto'
"#,
        );
        assert_eq!(auto_uci.backhaul_channel, None);

        let zero_uci = parse_headwire_uci(
            r#"
config headwire 'main'
    option backhaul_channel '0'
"#,
        );
        assert_eq!(zero_uci.backhaul_channel, None);

        let r5 = RadioDesc {
            name: "radio1".to_string(),
            path: "platform/1".to_string(),
            band: "5g".to_string(),
            channel: Some(36),
            freq_mhz: Some(5180),
        };
        assert_eq!(
            resolve_backhaul_channel_and_freq(&r5, Some(149)),
            (149, 5745)
        );
        assert_eq!(resolve_backhaul_channel_and_freq(&r5, Some(44)), (44, 5220));
        assert_eq!(resolve_backhaul_channel_and_freq(&r5, None), (36, 5180));
        // Invalid channel for 5g falls back to radio default.
        assert_eq!(resolve_backhaul_channel_and_freq(&r5, Some(6)), (36, 5180));

        let r6 = RadioDesc {
            name: "radio2".to_string(),
            path: "pci0/2".to_string(),
            band: "6g".to_string(),
            channel: Some(5),
            freq_mhz: Some(5975),
        };
        assert_eq!(resolve_backhaul_channel_and_freq(&r6, Some(37)), (37, 6135));

        let r2 = RadioDesc {
            name: "radio0".to_string(),
            path: "platform/0".to_string(),
            band: "2g".to_string(),
            channel: Some(1),
            freq_mhz: Some(2412),
        };
        assert_eq!(resolve_backhaul_channel_and_freq(&r2, Some(11)), (11, 2462));
    }
}
