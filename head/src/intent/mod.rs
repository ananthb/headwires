//! Package `intent` is the HEAD's intent store (design §7).
//!
//! Intent is everything an operator decides: the site, its VLANs, zones, SSIDs,
//! port profiles, and the adopted WIREs. It is generation-numbered and
//! append-only.

mod store;

pub use store::{Generation, NoGenerationsError, Store};

use std::collections::{BTreeMap, HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr};

use anyhow::{bail, Result};
use serde::{Deserialize, Deserializer, Serialize};

fn is_false(b: &bool) -> bool {
    !*b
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
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ssid {
    pub name: String,
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub vlan: i32,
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
}

/// PortProfile is what an access port becomes: untagged member of one VLAN (§5.3).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PortProfile {
    pub name: String,
    pub pvid: i32,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meshing: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "BTreeMap::is_empty",
        deserialize_with = "deserialize_null_default"
    )]
    pub ports: BTreeMap<String, String>,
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

impl Intent {
    /// Checks internal consistency. Runs before a generation is written, so
    /// the store never holds an intent the renderer cannot consume.
    pub fn validate(&self) -> Result<()> {
        let s = &self.site;
        if s.site_id.is_empty() {
            bail!("site: site_id is required");
        }
        if !s.domain.is_empty() && !is_valid_name(&s.domain) {
            bail!("site: domain {:?} is not a bare lowercase label", s.domain);
        }
        if s.country.len() != 2 || s.country.to_uppercase() != s.country {
            bail!("site: country {:?} is not ISO 3166-1 alpha-2", s.country);
        }
        if s.mgmt_vlan < 2 || s.mgmt_vlan > 4094 {
            bail!("site: mgmt_vlan {} out of range (2-4094)", s.mgmt_vlan);
        }
        match s.adoption.as_str() {
            "" | "open" | "strict" => {}
            other => bail!("site: adoption {:?} is not open or strict", other),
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
            if !ssids.insert(w.name.as_str()) {
                bail!("ssid {:?}: duplicate", w.name);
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
            if w.passphrase.len() < 8 || w.passphrase.len() > 63 {
                bail!("ssid {:?}: passphrase must be 8-63 characters", w.name);
            }
            match w.security.as_str() {
                "psk2" | "sae" | "sae-mixed" => {}
                other => bail!(
                    "ssid {:?}: security {:?} is not psk2, sae or sae-mixed",
                    w.name,
                    other
                ),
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
            if !w.wan_port.is_empty() && !is_valid_port(&w.wan_port) {
                bail!(
                    "wire {}: wan_port {:?} is not a port name",
                    w.wire_id,
                    w.wan_port
                );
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
