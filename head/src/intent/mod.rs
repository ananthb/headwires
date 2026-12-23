//! Package `intent` is the HEAD's intent store (design §7).
//!
//! Intent is everything an operator decides: the site, its VLANs, zones, SSIDs,
//! port profiles, and the adopted WIREs. It is generation-numbered and
//! append-only.

mod store;

pub use store::{Generation, IntentSnapshot, NoGenerationsError, Store, StoredGeneration};

use std::collections::{BTreeMap, HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use anyhow::{bail, Result};
use serde::{Deserialize, Deserializer, Serialize};

fn is_false(b: &bool) -> bool {
    !*b
}

fn default_true() -> bool {
    true
}

fn is_zero_i32(v: &i32) -> bool {
    *v == 0
}

fn deserialize_null_default<'de, D, T>(deserializer: D) -> std::result::Result<T, D::Error>
where
    T: Default + Deserialize<'de>,
    D: Deserializer<'de>,
{
    let opt = Option::deserialize(deserializer)?;
    Ok(opt.unwrap_or_default())
}

/// Intent is one complete generation of operator decisions.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Intent {
    pub site: Site,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub vlans: Vec<Vlan>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub zones: Vec<Zone>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub ssids: Vec<Ssid>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub port_profiles: Vec<PortProfile>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub wires: Vec<Wire>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tailscale: Option<TailscaleConfig>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Site {
    pub site_id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub domain: String,
    #[serde(default)]
    pub country: String,
    #[serde(default)]
    pub mgmt_vlan: i32,
    #[serde(default, skip_serializing_if = "is_false")]
    pub meshing: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub adoption: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dns: Option<DnsConfig>,
}

/// Encrypted upstream DNS configuration (§5.13).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DnsConfig {
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "deserialize_null_default"
    )]
    pub doh_upstreams: Vec<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub force_intercept: bool,
}

/// VLAN is a client network.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Vlan {
    pub id: i32,
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub ipv4_subnet: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub no_dhcp: bool,
}

/// Zone groups VLANs under one forwarding policy.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Zone {
    pub name: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub vlans: Vec<i32>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub internet: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub mdns_reflect: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub allow_from_main: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub isolate_clients: bool,
}

impl Zone {
    /// Returns the effective zone kind, defaulting empty strings to `"main"`.
    pub fn effective_kind(&self) -> &str {
        if self.kind.is_empty() {
            "main"
        } else {
            self.kind.as_str()
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ssid {
    pub name: String,
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub vlan: i32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub passphrase: String,
    pub security: String,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "deserialize_null_default"
    )]
    pub bands: Vec<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub isolate: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub radius_server: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub radius_port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub radius_secret: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub txpower: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub txpower_dbm: Option<u8>,
}

impl Ssid {
    /// Returns the effective network kind, defaulting empty strings to `"main"`.
    pub fn effective_kind(&self) -> &str {
        if self.kind.is_empty() {
            "main"
        } else {
            self.kind.as_str()
        }
    }
}

/// PortProfile is what an access port becomes: untagged member of one VLAN (§5.3).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PortProfile {
    pub name: String,
    pub pvid: i32,
    #[serde(default, skip_serializing_if = "is_false")]
    pub isolated: bool,
}

/// Wire is an adopted device.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Wire {
    pub wire_id: String,
    pub pubkey: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub wan_port: String,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "deserialize_null_default"
    )]
    pub uplinks: Vec<Uplink>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meshing: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "BTreeMap::is_empty",
        deserialize_with = "deserialize_null_default"
    )]
    pub ports: BTreeMap<String, String>,
}

/// Transport type of a WAN uplink (§5.13).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UplinkKind {
    #[default]
    Ethernet,
    Pppoe,
    WifiSta,
    Cellular,
}

/// Per-uplink CAKE SQM configuration (§5.13).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SqmConfig {
    pub download_kbps: u32,
    pub upload_kbps: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overhead: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interface: Option<String>,
}

/// One ordered WAN uplink on a WIRE (§5.13).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Uplink {
    pub name: String,
    pub kind: UplinkKind,
    pub device: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metric: Option<u32>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub untrusted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mtu: Option<u16>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub ssid: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bssid: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub passphrase: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub security: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub captive_portal: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub username: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub password: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub apn: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sqm: Option<SqmConfig>,
}

/// Opt-in native Tailscale site-to-site L3 mesh configuration (§5.14).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TailscaleConfig {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tailnet_domain: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_key: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub advertise_exit_node: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub ssh: bool,
    #[serde(default = "default_true")]
    pub accept_routes: bool,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "deserialize_null_default"
    )]
    pub peers: Vec<SitePeer>,
}

impl Default for TailscaleConfig {
    fn default() -> Self {
        Self {
            tailnet_domain: String::new(),
            auth_key: None,
            advertise_exit_node: false,
            ssh: false,
            accept_routes: true,
            peers: Vec::new(),
        }
    }
}

/// Remote site peered over the Tailscale L3 mesh (§5.14).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SitePeer {
    pub name: String,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "deserialize_null_default"
    )]
    pub ipv4_cidrs: Vec<String>,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "deserialize_null_default"
    )]
    pub ipv6_cidrs: Vec<String>,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "deserialize_null_default"
    )]
    pub dns_domains: Vec<String>,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "deserialize_null_default"
    )]
    pub dns_servers: Vec<String>,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "deserialize_null_default"
    )]
    pub allowed_zones: Vec<String>,
}

fn has_control_char(s: &str) -> bool {
    s.bytes().any(|b| b.is_ascii_control())
}

fn is_valid_name(s: &str) -> bool {
    let b = s.as_bytes();
    if b.is_empty() || b.len() > 32 {
        return false;
    }
    if !matches!(b[0], b'a'..=b'z' | b'0'..=b'9') {
        return false;
    }
    b[1..]
        .iter()
        .all(|c| matches!(c, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-'))
}

fn is_valid_wire_id(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 12 && b.iter().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
}

fn is_valid_port(s: &str) -> bool {
    let b = s.as_bytes();
    if b.is_empty() || b.len() > 16 {
        return false;
    }
    if !matches!(b[0], b'a'..=b'z' | b'0'..=b'9') {
        return false;
    }
    b[1..]
        .iter()
        .all(|c| matches!(c, b'a'..=b'z' | b'0'..=b'9' | b'.' | b'_' | b'-'))
}

fn valid_subnet(s: &str) -> Result<()> {
    let Some((addr_str, bits_str)) = s.split_once('/') else {
        bail!("{:?} is not CIDR", s);
    };
    if bits_str.contains('/') || bits_str.starts_with('+') {
        bail!("{:?} is not CIDR", s);
    }
    let ip: IpAddr = addr_str
        .parse()
        .map_err(|_| anyhow::anyhow!("{:?} is not CIDR", s))?;
    let bits: u8 = bits_str
        .parse()
        .map_err(|_| anyhow::anyhow!("{:?} is not CIDR", s))?;

    let v4: Ipv4Addr = match ip {
        IpAddr::V4(v4) => {
            if bits > 32 {
                bail!("{:?} is not CIDR", s);
            }
            v4
        }
        IpAddr::V6(_) => {
            if bits > 128 {
                bail!("{:?} is not CIDR", s);
            }
            bail!("{:?} is not IPv4", s);
        }
    };

    if bits > 30 {
        bail!("{:?} leaves no room for hosts", s);
    }
    let mask = if bits == 0 {
        0u32
    } else {
        !0u32 << (32 - bits)
    };
    let ip_u32 = u32::from(v4);
    if (ip_u32 & mask) != ip_u32 {
        bail!("{:?} has host bits set", s);
    }
    Ok(())
}

fn valid_ipv4_cidr(s: &str) -> Result<()> {
    let Some((addr_str, bits_str)) = s.split_once('/') else {
        bail!("{:?} is not an IPv4 CIDR", s);
    };
    if bits_str.contains('/') || bits_str.starts_with('+') {
        bail!("{:?} is not an IPv4 CIDR", s);
    }
    let v4: Ipv4Addr = addr_str
        .parse()
        .map_err(|_| anyhow::anyhow!("{:?} is not an IPv4 CIDR", s))?;
    let bits: u8 = bits_str
        .parse()
        .map_err(|_| anyhow::anyhow!("{:?} is not an IPv4 CIDR", s))?;
    if bits > 32 {
        bail!("{:?} prefix length out of range (0-32)", s);
    }
    let mask = if bits == 0 {
        0u32
    } else {
        !0u32 << (32 - bits)
    };
    let ip_u32 = u32::from(v4);
    if (ip_u32 & mask) != ip_u32 {
        bail!("{:?} has host bits set", s);
    }
    Ok(())
}

fn valid_ipv6_cidr(s: &str) -> Result<()> {
    let Some((addr_str, bits_str)) = s.split_once('/') else {
        bail!("{:?} is not an IPv6 CIDR", s);
    };
    if bits_str.contains('/') || bits_str.starts_with('+') {
        bail!("{:?} is not an IPv6 CIDR", s);
    }
    let v6: Ipv6Addr = addr_str
        .parse()
        .map_err(|_| anyhow::anyhow!("{:?} is not an IPv6 CIDR", s))?;
    let bits: u8 = bits_str
        .parse()
        .map_err(|_| anyhow::anyhow!("{:?} is not an IPv6 CIDR", s))?;
    if bits > 128 {
        bail!("{:?} prefix length out of range (0-128)", s);
    }
    let mask = if bits == 0 {
        0u128
    } else {
        !0u128 << (128 - bits)
    };
    let ip_u128 = u128::from(v6);
    if (ip_u128 & mask) != ip_u128 {
        bail!("{:?} has host bits set", s);
    }
    Ok(())
}

fn valid_doh_url(s: &str) -> Result<()> {
    let Some(rest) = s.strip_prefix("https://") else {
        bail!("{:?} must start with https://", s);
    };
    if rest.is_empty()
        || s.bytes()
            .any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
    {
        bail!("{:?} is not a valid https URL", s);
    }
    let host_port = rest.split('/').next().unwrap_or("");
    let host = if let Some(h) = host_port.strip_prefix('[') {
        h.split(']').next().unwrap_or("")
    } else {
        host_port.split(':').next().unwrap_or("")
    };
    if host.is_empty() {
        bail!("{:?} has an empty host", s);
    }
    Ok(())
}

fn is_valid_domain_name(s: &str) -> bool {
    if s.is_empty() || s.len() > 253 {
        return false;
    }
    s.split('.').all(|label| {
        let b = label.as_bytes();
        !b.is_empty()
            && b.len() <= 63
            && matches!(b[0], b'a'..=b'z' | b'0'..=b'9')
            && matches!(b[b.len() - 1], b'a'..=b'z' | b'0'..=b'9')
            && b.iter()
                .all(|c| matches!(c, b'a'..=b'z' | b'0'..=b'9' | b'-'))
    })
}

fn is_valid_radius_server(s: &str) -> bool {
    if s.is_empty()
        || s.len() > 253
        || s.chars()
            .any(|c| c.is_whitespace() || c.is_control() || c == '\'' || c == '"')
    {
        return false;
    }
    if s.parse::<IpAddr>().is_ok() {
        return true;
    }
    s.split('.').all(|label| {
        let b = label.as_bytes();
        !b.is_empty()
            && b.len() <= 63
            && b[0].is_ascii_alphanumeric()
            && b[b.len() - 1].is_ascii_alphanumeric()
            && b.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'-')
    })
}

fn is_valid_radius_secret(s: &str) -> bool {
    let chars = s.chars().count();
    (1..=128).contains(&chars) && !s.chars().any(|c| c.is_control())
}

fn is_valid_sysfs_device(s: &str) -> bool {
    s.starts_with("/sys/devices/")
        && s.len() > "/sys/devices/".len()
        && !s
            .bytes()
            .any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
}

fn is_valid_mac(s: &str) -> bool {
    let mut parts = s.split(':');
    let mut count = 0;
    for part in &mut parts {
        if part.len() != 2 || !part.bytes().all(|b| b.is_ascii_hexdigit()) {
            return false;
        }
        count += 1;
    }
    count == 6
}

impl Intent {
    /// Checks internal consistency. Runs before a generation is written, so
    /// the store never holds an intent the renderer cannot consume.
    pub fn validate(&self) -> Result<()> {
        let s = &self.site;
        if s.site_id.is_empty() {
            bail!("site: site_id is required");
        }
        if has_control_char(&s.site_id) {
            bail!("site: site_id must not contain control characters");
        }
        if !s.domain.is_empty() && !is_valid_name(&s.domain) {
            bail!("site: domain {:?} is not a bare lowercase label", s.domain);
        }
        if s.country.len() != 2 || !s.country.bytes().all(|b| b.is_ascii_uppercase()) {
            bail!("site: country {:?} is not ISO 3166-1 alpha-2", s.country);
        }
        if s.mgmt_vlan < 2 || s.mgmt_vlan > 4094 {
            bail!("site: mgmt_vlan {} out of range (2-4094)", s.mgmt_vlan);
        }
        match s.adoption.as_str() {
            "" | "open" | "strict" => {}
            other => bail!("site: adoption {:?} is not open or strict", other),
        }
        if let Some(dns) = &s.dns {
            if dns.force_intercept && dns.doh_upstreams.is_empty() {
                bail!("site: dns.force_intercept requires at least one doh_upstream");
            }
            for url in &dns.doh_upstreams {
                if let Err(err) = valid_doh_url(url) {
                    bail!("site: dns.doh_upstreams: {}", err);
                }
            }
        }

        let mut vlans: HashMap<i32, &Vlan> = HashMap::with_capacity(self.vlans.len());
        for v in &self.vlans {
            if v.id < 2 || v.id > 4094 {
                bail!("vlan {}: id out of range (2-4094)", v.id);
            }
            if v.id == s.mgmt_vlan {
                bail!(
                    "vlan {}: collides with mgmt_vlan; the management VLAN is infrastructure and carries no user traffic",
                    v.id
                );
            }
            if !is_valid_name(&v.name) {
                bail!("vlan {}: name {:?} is not a lowercase label", v.id, v.name);
            }
            if vlans.contains_key(&v.id) {
                bail!("vlan {}: duplicate id", v.id);
            }
            if !v.ipv4_subnet.is_empty() {
                if let Err(err) = valid_subnet(&v.ipv4_subnet) {
                    bail!("vlan {}: ipv4_subnet: {}", v.id, err);
                }
            }
            vlans.insert(v.id, v);
        }

        let mut zoned: HashMap<i32, &str> = HashMap::new();
        for z in &self.zones {
            if !is_valid_name(&z.name) {
                bail!("zone {:?}: name is not a lowercase label", z.name);
            }
            match z.kind.as_str() {
                "" | "main" | "iot" | "guest" => {}
                other => bail!(
                    "zone {:?}: kind {:?} is not main, iot or guest",
                    z.name,
                    other
                ),
            }
            if z.effective_kind() == "guest" && z.mdns_reflect {
                bail!("zone {:?}: guest zones cannot enable mdns_reflect", z.name);
            }
            if z.vlans.is_empty() {
                bail!("zone {:?}: has no vlans", z.name);
            }
            for &id in &z.vlans {
                if !vlans.contains_key(&id) {
                    bail!("zone {:?}: vlan {} does not exist", z.name, id);
                }
                if let Some(&prev) = zoned.get(&id) {
                    bail!(
                        "zone {:?}: vlan {} already in zone {:?} — a vlan has exactly one forwarding policy",
                        z.name,
                        id,
                        prev
                    );
                }
                zoned.insert(id, z.name.as_str());
            }
        }

        let mut ssids: HashSet<&str> = HashSet::new();
        for w in &self.ssids {
            if w.name.is_empty() || w.name.len() > 32 {
                bail!("ssid {:?}: name must be 1-32 bytes", w.name);
            }
            if has_control_char(&w.name) {
                bail!(
                    "ssid {:?}: name must not contain control characters",
                    w.name
                );
            }
            if has_control_char(&w.passphrase) {
                bail!(
                    "ssid {:?}: passphrase must not contain control characters",
                    w.name
                );
            }
            if !ssids.insert(w.name.as_str()) {
                bail!("ssid {:?}: duplicate", w.name);
            }
            match w.kind.as_str() {
                "" | "main" | "iot" | "guest" => {}
                other => bail!(
                    "ssid {:?}: kind {:?} is not main, iot or guest",
                    w.name,
                    other
                ),
            }
            if self.vlans.is_empty() {
                if w.vlan != 0 {
                    bail!(
                        "ssid {:?}: vlan {} referenced but the site declares no vlans — omit vlan to use the lan network (§5.12)",
                        w.name,
                        w.vlan
                    );
                }
            } else if !vlans.contains_key(&w.vlan) {
                bail!("ssid {:?}: vlan {} does not exist", w.name, w.vlan);
            }
            match w.security.as_str() {
                "none" => {}
                "psk2" | "sae" | "sae-mixed" => {
                    if w.passphrase.len() < 8 || w.passphrase.len() > 63 {
                        bail!("ssid {:?}: passphrase must be 8-63 characters", w.name);
                    }
                }
                "wpa2" | "wpa3" | "wpa3-mixed" => {
                    match w.radius_server.as_deref() {
                        Some(srv) if is_valid_radius_server(srv) => {}
                        _ => bail!(
                            "ssid {:?}: security {:?} requires a valid radius_server (IP or hostname)",
                            w.name,
                            w.security
                        ),
                    }
                    match w.radius_secret.as_deref() {
                        Some(secret) if is_valid_radius_secret(secret) => {}
                        _ => bail!(
                            "ssid {:?}: security {:?} requires radius_secret (1-128 chars, no control characters)",
                            w.name,
                            w.security
                        ),
                    }
                }
                other => bail!(
                    "ssid {:?}: security {:?} is not none, psk2, sae, sae-mixed, wpa2, wpa3 or wpa3-mixed",
                    w.name,
                    other
                ),
            }
            if let Some(port) = w.radius_port {
                if port == 0 {
                    bail!("ssid {:?}: radius_port must be >= 1", w.name);
                }
            }
            if let Some(txpower) = w.txpower.as_deref() {
                if !matches!(txpower, "auto" | "low" | "medium" | "high") {
                    bail!(
                        "ssid {:?}: txpower {:?} is not auto, low, medium or high",
                        w.name,
                        txpower
                    );
                }
            }
            if let Some(dbm) = w.txpower_dbm {
                if !(1..=30).contains(&dbm) {
                    bail!("ssid {:?}: txpower_dbm {} out of range (1-30)", w.name, dbm);
                }
            }
            for b in &w.bands {
                if b != "2g" && b != "5g" && b != "6g" {
                    bail!("ssid {:?}: band {:?} is not 2g, 5g or 6g", w.name, b);
                }
            }
        }

        let mut profiles: HashSet<&str> = HashSet::new();
        for p in &self.port_profiles {
            if !is_valid_name(&p.name) {
                bail!("port profile {:?}: name is not a lowercase label", p.name);
            }
            if !profiles.insert(p.name.as_str()) {
                bail!("port profile {:?}: duplicate", p.name);
            }
            if !vlans.contains_key(&p.pvid) {
                bail!("port profile {:?}: pvid {} does not exist", p.name, p.pvid);
            }
        }

        let mut wires: HashSet<&str> = HashSet::new();
        for w in &self.wires {
            if !is_valid_wire_id(&w.wire_id) {
                bail!("wire {:?}: wire_id is not 12 hex characters", w.wire_id);
            }
            if !wires.insert(w.wire_id.as_str()) {
                bail!("wire {}: duplicate", w.wire_id);
            }
            if w.pubkey.is_empty() {
                bail!(
                    "wire {}: pubkey is required — identity is key material (§3)",
                    w.wire_id
                );
            }
            if has_control_char(&w.name) {
                bail!(
                    "wire {}: name must not contain control characters",
                    w.wire_id
                );
            }
            if !w.wan_port.is_empty() && !w.uplinks.is_empty() {
                bail!(
                    "wire {}: cannot set both wan_port and uplinks (wan_port is shorthand for a single Ethernet uplink)",
                    w.wire_id
                );
            }
            if !w.wan_port.is_empty() && !is_valid_port(&w.wan_port) {
                bail!(
                    "wire {}: wan_port {:?} is not a port name",
                    w.wire_id,
                    w.wan_port
                );
            }

            let mut uplink_names: HashSet<&str> = HashSet::new();
            let mut uplink_ports: HashSet<&str> = HashSet::new();
            for u in &w.uplinks {
                if !is_valid_name(&u.name) {
                    bail!(
                        "wire {}: uplink name {:?} is not a lowercase label",
                        w.wire_id,
                        u.name
                    );
                }
                if matches!(u.name.as_str(), "loopback" | "mgmt" | "lan" | "tailscale") {
                    bail!("wire {}: uplink name {:?} is reserved", w.wire_id, u.name);
                }
                if !uplink_names.insert(u.name.as_str()) {
                    bail!("wire {}: duplicate uplink name {:?}", w.wire_id, u.name);
                }
                if has_control_char(&u.ssid) {
                    bail!(
                        "wire {}: uplink {:?}: ssid must not contain control characters",
                        w.wire_id,
                        u.name
                    );
                }
                if has_control_char(&u.passphrase) {
                    bail!(
                        "wire {}: uplink {:?}: passphrase must not contain control characters",
                        w.wire_id,
                        u.name
                    );
                }
                if has_control_char(&u.username) {
                    bail!(
                        "wire {}: uplink {:?}: username must not contain control characters",
                        w.wire_id,
                        u.name
                    );
                }
                if has_control_char(&u.password) {
                    bail!(
                        "wire {}: uplink {:?}: password must not contain control characters",
                        w.wire_id,
                        u.name
                    );
                }
                if u.metric == Some(0) {
                    bail!(
                        "wire {}: uplink {:?}: metric must be > 0",
                        w.wire_id,
                        u.name
                    );
                }
                if let Some(mtu) = u.mtu {
                    if !(576..=9000).contains(&mtu) {
                        bail!(
                            "wire {}: uplink {:?}: mtu {} out of range (576-9000)",
                            w.wire_id,
                            u.name,
                            mtu
                        );
                    }
                }
                if u.captive_portal && u.kind != UplinkKind::WifiSta {
                    bail!(
                        "wire {}: uplink {:?}: captive_portal is only valid on wifi_sta uplinks",
                        w.wire_id,
                        u.name
                    );
                }
                if let Some(bssid) = &u.bssid {
                    if u.kind != UplinkKind::WifiSta {
                        bail!(
                            "wire {}: uplink {:?}: bssid is only valid on wifi_sta uplinks",
                            w.wire_id,
                            u.name
                        );
                    }
                    if !is_valid_mac(bssid) {
                        bail!(
                            "wire {}: uplink {:?}: bssid {:?} is not a valid MAC address (XX:XX:XX:XX:XX:XX)",
                            w.wire_id,
                            u.name,
                            bssid
                        );
                    }
                }
                match u.kind {
                    UplinkKind::Ethernet => {
                        if !is_valid_port(&u.device) {
                            bail!(
                                "wire {}: uplink {:?}: ethernet device {:?} is not a port name",
                                w.wire_id,
                                u.name,
                                u.device
                            );
                        }
                        if !uplink_ports.insert(u.device.as_str()) {
                            bail!(
                                "wire {}: uplink {:?}: device {:?} already used by another uplink",
                                w.wire_id,
                                u.name,
                                u.device
                            );
                        }
                    }
                    UplinkKind::Pppoe => {
                        if !is_valid_port(&u.device) {
                            bail!(
                                "wire {}: uplink {:?}: pppoe device {:?} is not a port name",
                                w.wire_id,
                                u.name,
                                u.device
                            );
                        }
                        if u.username.is_empty() {
                            bail!(
                                "wire {}: uplink {:?}: pppoe requires username",
                                w.wire_id,
                                u.name
                            );
                        }
                        if u.password.is_empty() {
                            bail!(
                                "wire {}: uplink {:?}: pppoe requires password",
                                w.wire_id,
                                u.name
                            );
                        }
                        if !uplink_ports.insert(u.device.as_str()) {
                            bail!(
                                "wire {}: uplink {:?}: device {:?} already used by another uplink",
                                w.wire_id,
                                u.name,
                                u.device
                            );
                        }
                    }
                    UplinkKind::WifiSta => {
                        if !matches!(u.device.as_str(), "2g" | "5g" | "6g") {
                            bail!(
                                "wire {}: uplink {:?}: wifi_sta device {:?} must be 2g, 5g or 6g",
                                w.wire_id,
                                u.name,
                                u.device
                            );
                        }
                        if u.ssid.is_empty() || u.ssid.len() > 32 {
                            bail!(
                                "wire {}: uplink {:?}: wifi_sta ssid must be 1-32 bytes",
                                w.wire_id,
                                u.name
                            );
                        }
                        match u.security.as_str() {
                            "none" => {
                                if !u.passphrase.is_empty() {
                                    bail!(
                                        "wire {}: uplink {:?}: wifi_sta security \"none\" must not set passphrase",
                                        w.wire_id,
                                        u.name
                                    );
                                }
                            }
                            "psk2" | "sae" | "sae-mixed" => {
                                if u.passphrase.len() < 8 || u.passphrase.len() > 63 {
                                    bail!(
                                        "wire {}: uplink {:?}: wifi_sta passphrase must be 8-63 characters",
                                        w.wire_id,
                                        u.name
                                    );
                                }
                            }
                            other => bail!(
                                "wire {}: uplink {:?}: wifi_sta security {:?} is not none, psk2, sae or sae-mixed",
                                w.wire_id,
                                u.name,
                                other
                            ),
                        }
                    }
                    UplinkKind::Cellular => {
                        if !is_valid_sysfs_device(&u.device) {
                            bail!(
                                "wire {}: uplink {:?}: cellular device {:?} must be a /sys/devices/... path",
                                w.wire_id,
                                u.name,
                                u.device
                            );
                        }
                    }
                }
                if let Some(apn) = &u.apn {
                    if u.kind != UplinkKind::Cellular {
                        bail!(
                            "wire {}: uplink {:?}: apn is only valid on cellular uplinks",
                            w.wire_id,
                            u.name
                        );
                    }
                    if apn.is_empty()
                        || apn
                            .chars()
                            .any(|c| c.is_whitespace() || c.is_control() || c == '\'' || c == '"')
                    {
                        bail!(
                            "wire {}: uplink {:?}: apn {:?} must be non-empty with no whitespace, control, or quote characters",
                            w.wire_id,
                            u.name,
                            apn
                        );
                    }
                }
                if let Some(sqm) = &u.sqm {
                    if sqm.download_kbps == 0 || sqm.upload_kbps == 0 {
                        bail!(
                            "wire {}: uplink {:?}: sqm download_kbps and upload_kbps must be > 0",
                            w.wire_id,
                            u.name
                        );
                    }
                    if let Some(iface) = &sqm.interface {
                        if !is_valid_port(iface) {
                            bail!(
                                "wire {}: uplink {:?}: sqm interface {:?} is not a valid interface name",
                                w.wire_id,
                                u.name,
                                iface
                            );
                        }
                    }
                }
            }

            for (port, profile) in &w.ports {
                if !is_valid_port(port) {
                    bail!("wire {}: port {:?} is not a port name", w.wire_id, port);
                }
                if !profiles.contains(profile.as_str()) {
                    bail!(
                        "wire {}: port {} references profile {:?} which does not exist",
                        w.wire_id,
                        port,
                        profile
                    );
                }
                if port == &w.wan_port {
                    bail!(
                        "wire {}: port {} is the wan port and cannot carry a profile",
                        w.wire_id,
                        port
                    );
                }
                if uplink_ports.contains(port.as_str()) {
                    bail!(
                        "wire {}: port {} is an uplink device and cannot carry a profile",
                        w.wire_id,
                        port
                    );
                }
            }
        }

        if let Some(ts) = &self.tailscale {
            if !ts.tailnet_domain.is_empty() && !is_valid_domain_name(&ts.tailnet_domain) {
                bail!(
                    "tailscale: tailnet_domain {:?} is not a valid domain name",
                    ts.tailnet_domain
                );
            }
            if let Some(auth_key) = &ts.auth_key {
                if auth_key.is_empty()
                    || auth_key
                        .chars()
                        .any(|c| c.is_whitespace() || c.is_control())
                {
                    bail!(
                        "tailscale: auth_key must be non-empty with no whitespace or control characters"
                    );
                }
            }
            let known_zones: HashSet<&str> = if !self.zones.is_empty() {
                self.zones.iter().map(|z| z.name.as_str()).collect()
            } else if !self.vlans.is_empty() {
                self.vlans.iter().map(|v| v.name.as_str()).collect()
            } else {
                HashSet::from(["lan"])
            };
            let mut peer_names: HashSet<&str> = HashSet::new();
            for peer in &ts.peers {
                if !is_valid_name(&peer.name) {
                    bail!(
                        "tailscale: peer {:?}: name is not a lowercase label",
                        peer.name
                    );
                }
                if !peer_names.insert(peer.name.as_str()) {
                    bail!("tailscale: peer {:?}: duplicate", peer.name);
                }
                for cidr in &peer.ipv4_cidrs {
                    if let Err(err) = valid_ipv4_cidr(cidr) {
                        bail!("tailscale: peer {:?}: ipv4_cidrs: {}", peer.name, err);
                    }
                }
                for cidr in &peer.ipv6_cidrs {
                    if let Err(err) = valid_ipv6_cidr(cidr) {
                        bail!("tailscale: peer {:?}: ipv6_cidrs: {}", peer.name, err);
                    }
                }
                for dom in &peer.dns_domains {
                    if !is_valid_name(dom) {
                        bail!(
                            "tailscale: peer {:?}: dns_domain {:?} is not a bare lowercase label",
                            peer.name,
                            dom
                        );
                    }
                }
                for srv in &peer.dns_servers {
                    if srv.parse::<IpAddr>().is_err() {
                        bail!(
                            "tailscale: peer {:?}: dns_server {:?} is not a valid IP address",
                            peer.name,
                            srv
                        );
                    }
                }
                if !peer.dns_domains.is_empty() && peer.dns_servers.is_empty() {
                    bail!(
                        "tailscale: peer {:?}: dns_domains requires at least one dns_server",
                        peer.name
                    );
                }
                for z in &peer.allowed_zones {
                    if !known_zones.contains(z.as_str()) {
                        bail!(
                            "tailscale: peer {:?}: allowed_zones references unknown zone {:?}",
                            peer.name,
                            z
                        );
                    }
                }
            }
        }

        Ok(())
    }

    /// Resolves §5.8's site default plus per-WIRE override.
    pub fn meshing_for(&self, w: &Wire) -> bool {
        w.meshing.unwrap_or(self.site.meshing)
    }

    /// Finds an adopted WIRE by its `wire_id`.
    pub fn wire_by_id(&self, id: &str) -> Option<&Wire> {
        self.wires.iter().find(|w| w.wire_id == id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base_wifi_intent() -> Intent {
        Intent {
            site: Site {
                site_id: "travel-site".to_string(),
                name: "travel".to_string(),
                domain: "lan".to_string(),
                country: "US".to_string(),
                mgmt_vlan: 99,
                ..Default::default()
            },
            wires: vec![Wire {
                wire_id: "a1b2c3d4e5f6".to_string(),
                pubkey: "k1".to_string(),
                uplinks: vec![Uplink {
                    name: "wwan".to_string(),
                    kind: UplinkKind::WifiSta,
                    device: "5g".to_string(),
                    ssid: "Hotel Guest".to_string(),
                    security: "none".to_string(),
                    ..Default::default()
                }],
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    #[test]
    fn test_wifi_sta_open_bssid_and_captive_portal_valid() {
        let mut it = base_wifi_intent();
        it.validate().unwrap();

        it.wires[0].uplinks[0].bssid = Some("AA:bb:CC:11:22:33".to_string());
        it.wires[0].uplinks[0].captive_portal = true;
        it.validate().unwrap();

        let json = serde_json::to_string(&it).unwrap();
        let back: Intent = serde_json::from_str(&json).unwrap();
        assert_eq!(back, it);
        assert_eq!(
            back.wires[0].uplinks[0].bssid.as_deref(),
            Some("AA:bb:CC:11:22:33")
        );
        assert!(back.wires[0].uplinks[0].captive_portal);

        // Omitted optional fields deserialize cleanly and serialize compactly.
        let minimal = base_wifi_intent();
        let min_json = serde_json::to_string(&minimal).unwrap();
        assert!(!min_json.contains("bssid"));
        assert!(!min_json.contains("captive_portal"));
        assert!(!min_json.contains("passphrase"));
    }

    #[test]
    fn test_wifi_sta_open_bssid_and_captive_portal_rejects_invalid() {
        let mut with_pass = base_wifi_intent();
        with_pass.wires[0].uplinks[0].passphrase = "unexpected".to_string();
        assert!(with_pass.validate().is_err());

        for sec in ["psk2", "sae", "sae-mixed"] {
            let mut it = base_wifi_intent();
            it.wires[0].uplinks[0].security = sec.to_string();
            assert!(it.validate().is_err(), "{sec} must require passphrase");

            it.wires[0].uplinks[0].passphrase = "validpass".to_string();
            it.validate().unwrap();
        }

        for bad_mac in [
            "AA:BB:CC:DD:EE",
            "AA-BB-CC-DD-EE-FF",
            "GG:BB:CC:DD:EE:FF",
            "",
        ] {
            let mut it = base_wifi_intent();
            it.wires[0].uplinks[0].bssid = Some(bad_mac.to_string());
            assert!(it.validate().is_err(), "accepted bad MAC {bad_mac:?}");
        }

        let mut eth_portal = base_wifi_intent();
        eth_portal.wires[0].uplinks = vec![Uplink {
            name: "wan".to_string(),
            kind: UplinkKind::Ethernet,
            device: "eth0".to_string(),
            captive_portal: true,
            ..Default::default()
        }];
        assert!(eth_portal.validate().is_err());

        let mut eth_bssid = base_wifi_intent();
        eth_bssid.wires[0].uplinks = vec![Uplink {
            name: "wan".to_string(),
            kind: UplinkKind::Ethernet,
            device: "eth0".to_string(),
            bssid: Some("AA:BB:CC:DD:EE:FF".to_string()),
            ..Default::default()
        }];
        assert!(eth_bssid.validate().is_err());
    }

    #[test]
    fn test_tailscale_auth_key_validation_and_serde() {
        let mut it = base_wifi_intent();
        it.tailscale = Some(TailscaleConfig {
            auth_key: None,
            ..Default::default()
        });
        it.validate().unwrap();
        let json_none = serde_json::to_string(&it).unwrap();
        assert!(!json_none.contains("auth_key"));

        it.tailscale = Some(TailscaleConfig {
            auth_key: Some("tskey-auth-abc123-xyz".to_string()),
            ..Default::default()
        });
        it.validate().unwrap();
        let json_some = serde_json::to_string(&it).unwrap();
        assert!(json_some.contains("\"auth_key\":\"tskey-auth-abc123-xyz\""));
        let back: Intent = serde_json::from_str(&json_some).unwrap();
        assert_eq!(back, it);

        for bad in ["", "has space", "has\ttab", "has\nnewline", "bad\x00ctrl"] {
            it.tailscale = Some(TailscaleConfig {
                auth_key: Some(bad.to_string()),
                ..Default::default()
            });
            let err = it.validate().unwrap_err().to_string();
            if !bad.is_empty() {
                assert!(!err.contains(bad), "error message leaked auth_key");
            }
        }
    }

    #[test]
    fn test_cellular_apn_validation_and_serde() {
        let mut it = base_wifi_intent();
        it.wires[0].uplinks = vec![Uplink {
            name: "cell0".to_string(),
            kind: UplinkKind::Cellular,
            device: "/sys/devices/platform/usb0/1-1".to_string(),
            apn: Some("internet.carrier.example".to_string()),
            ..Default::default()
        }];
        it.validate().unwrap();
        let json = serde_json::to_string(&it).unwrap();
        let back: Intent = serde_json::from_str(&json).unwrap();
        assert_eq!(back, it);
        assert_eq!(
            back.wires[0].uplinks[0].apn.as_deref(),
            Some("internet.carrier.example")
        );

        // Omitted when None
        it.wires[0].uplinks[0].apn = None;
        it.validate().unwrap();
        let json_none = serde_json::to_string(&it).unwrap();
        assert!(!json_none.contains("apn"));

        // Invalid APN values
        for bad in ["", "my apn", "apn\t1", "apn\n", "apn'quote", "apn\"quote"] {
            it.wires[0].uplinks[0].apn = Some(bad.to_string());
            assert!(it.validate().is_err(), "accepted invalid apn {bad:?}");
        }

        // APN rejected on non-cellular uplinks
        it.wires[0].uplinks = vec![Uplink {
            name: "wan".to_string(),
            kind: UplinkKind::Ethernet,
            device: "eth0".to_string(),
            apn: Some("internet".to_string()),
            ..Default::default()
        }];
        assert!(it.validate().is_err());
    }

    #[test]
    fn test_ssid_open_enterprise_and_txpower_validation_and_serde() {
        // Open SSID with empty passphrase is valid and omits optional fields.
        let mut it = base_wifi_intent();
        it.ssids = vec![Ssid {
            name: "OpenGuest".to_string(),
            security: "none".to_string(),
            ..Default::default()
        }];
        it.validate().unwrap();
        let open_json = serde_json::to_string(&it).unwrap();
        assert!(!open_json.contains("passphrase"));
        assert!(!open_json.contains("radius_server"));
        assert!(!open_json.contains("radius_port"));
        assert!(!open_json.contains("radius_secret"));
        assert!(!open_json.contains("txpower"));
        let open_back: Intent = serde_json::from_str(&open_json).unwrap();
        assert_eq!(open_back, it);

        // Enterprise 802.1X modes with IPv4, IPv6, and hostname RADIUS servers.
        for (sec, srv) in [
            ("wpa2", "192.0.2.10"),
            ("wpa3", "2001:db8::10"),
            ("wpa3-mixed", "radius.corp.example"),
        ] {
            let mut ent = base_wifi_intent();
            ent.ssids = vec![Ssid {
                name: "CorpNet".to_string(),
                security: sec.to_string(),
                radius_server: Some(srv.to_string()),
                radius_port: Some(1812),
                radius_secret: Some("shared-radius-secret".to_string()),
                ..Default::default()
            }];
            ent.validate().unwrap();
            let ent_json = serde_json::to_string(&ent).unwrap();
            let ent_back: Intent = serde_json::from_str(&ent_json).unwrap();
            assert_eq!(ent_back, ent);
        }

        // Enterprise validation rejects missing/invalid server, secret, and port 0.
        let mut missing_srv = base_wifi_intent();
        missing_srv.ssids = vec![Ssid {
            name: "Corp".to_string(),
            security: "wpa2".to_string(),
            radius_secret: Some("secret123".to_string()),
            ..Default::default()
        }];
        assert!(missing_srv.validate().is_err());

        for bad_srv in ["", "rad server", "rad'srv", "rad\"srv", "-bad.host", "a..b"] {
            let mut bad = missing_srv.clone();
            bad.ssids[0].radius_server = Some(bad_srv.to_string());
            assert!(
                bad.validate().is_err(),
                "accepted invalid radius_server {bad_srv:?}"
            );
        }

        let mut missing_secret = base_wifi_intent();
        missing_secret.ssids = vec![Ssid {
            name: "Corp".to_string(),
            security: "wpa3".to_string(),
            radius_server: Some("192.0.2.10".to_string()),
            ..Default::default()
        }];
        assert!(missing_secret.validate().is_err());

        let long_secret = "x".repeat(129);
        for bad_secret in ["", "bad\x00secret", "bad\nsecret", long_secret.as_str()] {
            let mut bad = missing_secret.clone();
            bad.ssids[0].radius_secret = Some(bad_secret.to_string());
            let err = bad.validate().unwrap_err().to_string();
            if !bad_secret.is_empty() {
                assert!(
                    !err.contains(bad_secret),
                    "error message leaked radius_secret"
                );
            }
        }

        let mut bad_port = base_wifi_intent();
        bad_port.ssids = vec![Ssid {
            name: "Corp".to_string(),
            security: "wpa2".to_string(),
            radius_server: Some("192.0.2.10".to_string()),
            radius_port: Some(0),
            radius_secret: Some("secret123".to_string()),
            ..Default::default()
        }];
        assert!(bad_port.validate().is_err());

        // Unsupported security mode rejected.
        let mut bad_sec = base_wifi_intent();
        bad_sec.ssids = vec![Ssid {
            name: "Old".to_string(),
            security: "wep".to_string(),
            ..Default::default()
        }];
        assert!(bad_sec.validate().is_err());

        // TX power presets and explicit dBm bounds.
        for preset in ["auto", "low", "medium", "high"] {
            let mut p = base_wifi_intent();
            p.ssids = vec![Ssid {
                name: "Home".to_string(),
                security: "psk2".to_string(),
                passphrase: "password123".to_string(),
                txpower: Some(preset.to_string()),
                ..Default::default()
            }];
            p.validate().unwrap();
        }
        for bad_preset in ["", "max", "LOW"] {
            let mut p = base_wifi_intent();
            p.ssids = vec![Ssid {
                name: "Home".to_string(),
                security: "psk2".to_string(),
                passphrase: "password123".to_string(),
                txpower: Some(bad_preset.to_string()),
                ..Default::default()
            }];
            assert!(
                p.validate().is_err(),
                "accepted invalid txpower {bad_preset:?}"
            );
        }
        for dbm in [1u8, 17, 30] {
            let mut p = base_wifi_intent();
            p.ssids = vec![Ssid {
                name: "Home".to_string(),
                security: "psk2".to_string(),
                passphrase: "password123".to_string(),
                txpower_dbm: Some(dbm),
                ..Default::default()
            }];
            p.validate().unwrap();
        }
        for bad_dbm in [0u8, 31, 255] {
            let mut p = base_wifi_intent();
            p.ssids = vec![Ssid {
                name: "Home".to_string(),
                security: "psk2".to_string(),
                passphrase: "password123".to_string(),
                txpower_dbm: Some(bad_dbm),
                ..Default::default()
            }];
            assert!(
                p.validate().is_err(),
                "accepted invalid txpower_dbm {bad_dbm}"
            );
        }
    }

    #[test]
    fn test_zone_and_ssid_kinds_validation_and_serde() {
        let mut it = base_wifi_intent();
        it.vlans = vec![
            Vlan {
                id: 10,
                name: "main".to_string(),
                ..Default::default()
            },
            Vlan {
                id: 30,
                name: "iot".to_string(),
                ..Default::default()
            },
            Vlan {
                id: 40,
                name: "guest".to_string(),
                ..Default::default()
            },
        ];
        it.zones = vec![
            Zone {
                name: "main".to_string(),
                vlans: vec![10],
                internet: true,
                kind: String::new(),
                ..Default::default()
            },
            Zone {
                name: "iot".to_string(),
                vlans: vec![30],
                internet: true,
                kind: "iot".to_string(),
                mdns_reflect: true,
                allow_from_main: true,
                isolate_clients: false,
            },
            Zone {
                name: "guest".to_string(),
                vlans: vec![40],
                internet: true,
                kind: "guest".to_string(),
                mdns_reflect: false,
                allow_from_main: false,
                isolate_clients: true,
            },
        ];
        it.ssids = vec![
            Ssid {
                name: "Home".to_string(),
                vlan: 10,
                security: "sae-mixed".to_string(),
                passphrase: "home-password".to_string(),
                ..Default::default()
            },
            Ssid {
                name: "Devices".to_string(),
                vlan: 30,
                kind: "iot".to_string(),
                security: "psk2".to_string(),
                passphrase: "iot-password".to_string(),
                ..Default::default()
            },
            Ssid {
                name: "Visitors".to_string(),
                vlan: 40,
                kind: "guest".to_string(),
                security: "none".to_string(),
                isolate: true,
                ..Default::default()
            },
        ];
        it.port_profiles = vec![PortProfile {
            name: "guest".to_string(),
            pvid: 40,
            isolated: true,
        }];

        it.validate().unwrap();
        assert_eq!(it.zones[0].effective_kind(), "main");
        assert_eq!(it.zones[1].effective_kind(), "iot");
        assert_eq!(it.zones[2].effective_kind(), "guest");
        assert_eq!(it.ssids[0].effective_kind(), "main");
        assert_eq!(it.ssids[1].effective_kind(), "iot");
        assert_eq!(it.ssids[2].effective_kind(), "guest");

        let json = serde_json::to_string(&it).unwrap();
        let back: Intent = serde_json::from_str(&json).unwrap();
        assert_eq!(back, it);

        // Default fields are omitted from compact JSON.
        let main_zone_json = serde_json::to_string(&it.zones[0]).unwrap();
        assert!(!main_zone_json.contains("kind"));
        assert!(!main_zone_json.contains("mdns_reflect"));
        assert!(!main_zone_json.contains("allow_from_main"));
        assert!(!main_zone_json.contains("isolate_clients"));
        let main_ssid_json = serde_json::to_string(&it.ssids[0]).unwrap();
        assert!(!main_ssid_json.contains("kind"));
        let default_profile_json = serde_json::to_string(&PortProfile {
            name: "main".to_string(),
            pvid: 10,
            isolated: false,
        })
        .unwrap();
        assert!(!default_profile_json.contains("isolated"));

        // Explicit "main" kind is valid.
        let mut explicit_main = it.clone();
        explicit_main.zones[0].kind = "main".to_string();
        explicit_main.ssids[0].kind = "main".to_string();
        explicit_main.validate().unwrap();

        // Invalid zone kind rejected.
        let mut bad_zone = it.clone();
        bad_zone.zones[1].kind = "dmz".to_string();
        assert!(bad_zone.validate().is_err());

        // Invalid ssid kind rejected.
        let mut bad_ssid = it.clone();
        bad_ssid.ssids[1].kind = "staff".to_string();
        assert!(bad_ssid.validate().is_err());

        // Guest zone with mdns_reflect=true rejected.
        let mut guest_mdns = it;
        guest_mdns.zones[2].mdns_reflect = true;
        let err = guest_mdns.validate().unwrap_err().to_string();
        assert!(err.contains("mdns_reflect"));
    }

    #[test]
    fn test_validate_rejects_control_chars_and_invalid_country() {
        for bad in ["a\nb", "a\rb", "a\0b", "a\tb", "a\x7fb"] {
            let mut it = base_wifi_intent();
            it.site.site_id = bad.to_string();
            assert!(it.validate().is_err(), "site_id accepted {bad:?}");

            let mut it = base_wifi_intent();
            it.wires[0].name = bad.to_string();
            assert!(it.validate().is_err(), "wire.name accepted {bad:?}");

            let mut it = base_wifi_intent();
            it.ssids = vec![Ssid {
                name: bad.to_string(),
                security: "none".to_string(),
                ..Default::default()
            }];
            assert!(it.validate().is_err(), "ssid.name accepted {bad:?}");

            let mut it = base_wifi_intent();
            it.ssids = vec![Ssid {
                name: "SafeNet".to_string(),
                security: "psk2".to_string(),
                passphrase: format!("pw123456{bad}"),
                ..Default::default()
            }];
            let err = it.validate().unwrap_err().to_string();
            assert!(
                !err.contains("pw123456"),
                "error leaked ssid passphrase: {err}"
            );

            let mut it = base_wifi_intent();
            it.wires[0].uplinks[0].ssid = bad.to_string();
            assert!(it.validate().is_err(), "u.ssid accepted {bad:?}");

            let mut it = base_wifi_intent();
            it.wires[0].uplinks[0].security = "psk2".to_string();
            it.wires[0].uplinks[0].passphrase = format!("up123456{bad}");
            let err = it.validate().unwrap_err().to_string();
            assert!(
                !err.contains("up123456"),
                "error leaked uplink passphrase: {err}"
            );

            let mut it = base_wifi_intent();
            it.wires[0].uplinks = vec![Uplink {
                name: "wan".to_string(),
                kind: UplinkKind::Pppoe,
                device: "eth0".to_string(),
                username: bad.to_string(),
                password: "secretpassword".to_string(),
                ..Default::default()
            }];
            assert!(it.validate().is_err(), "u.username accepted {bad:?}");

            let mut it = base_wifi_intent();
            it.wires[0].uplinks = vec![Uplink {
                name: "wan".to_string(),
                kind: UplinkKind::Pppoe,
                device: "eth0".to_string(),
                username: "user".to_string(),
                password: format!("pp123456{bad}"),
                ..Default::default()
            }];
            let err = it.validate().unwrap_err().to_string();
            assert!(
                !err.contains("pp123456"),
                "error leaked uplink password: {err}"
            );
        }

        for bad_country in ["us", "U1", "U\n", "12", "USA", "U", ""] {
            let mut it = base_wifi_intent();
            it.site.country = bad_country.to_string();
            assert!(
                it.validate().is_err(),
                "site.country accepted {bad_country:?}"
            );
        }
    }
}
