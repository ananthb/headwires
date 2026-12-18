//! Package `render` turns an intent generation into the complete UCI file set
//! for one WIRE (design §7, §6.3).
//!
//! The output is the whole config: the WIRE applies it wholesale and never
//! merges (invariant 4).

mod uci;

use std::collections::BTreeMap;
use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use anyhow::{bail, Context, Result};
use blake2::{Blake2s256, Digest};
use serde::{Deserialize, Deserializer, Serialize};
use sha2::Sha256;

use crate::intent::{Intent, PortProfile, Ssid, Vlan, Wire, Zone};
use uci::UciFile;

fn deserialize_null_default<'de, D, T>(deserializer: D) -> std::result::Result<T, D::Error>
where
    T: Default + Deserialize<'de>,
    D: Deserializer<'de>,
{
    let opt = Option::deserialize(deserializer)?;
    Ok(opt.unwrap_or_default())
}

/// Radio is one physical radio on the device, learned from board info at
/// adoption, never from intent — hardware is observed, not declared.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Radio {
    pub name: String,
    pub path: String,
    pub band: String,
}

/// Device is what adoption learned about the hardware.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Device {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub radios: Vec<Radio>,
}

/// Manifest identifies a rendered set: which intent generation, for which
/// WIRE, hashing which files. §9's drift detection compares these hashes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub generation: i64,
    pub wire_id: String,
    pub files: BTreeMap<String, String>,
}

/// An IPv6 prefix (`addr/bits`), formatted canonically per RFC 5952.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ipv6Prefix {
    pub addr: Ipv6Addr,
    pub bits: u8,
}

impl Ipv6Prefix {
    pub fn addr(&self) -> Ipv6Addr {
        self.addr
    }

    pub fn bits(&self) -> u8 {
        self.bits
    }

    pub fn contains(&self, ip: Ipv6Addr) -> bool {
        if self.bits == 0 {
            return true;
        }
        let mask = !0u128 << (128 - self.bits);
        (u128::from(self.addr) & mask) == (u128::from(ip) & mask)
    }
}

impl fmt::Display for Ipv6Prefix {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.addr, self.bits)
    }
}

#[derive(Default)]
struct Scope {
    vlans: Vec<Vlan>,
    zones: Vec<Zone>,
    ssids: Vec<Ssid>,
    ports: bool,
}

/// Produces the tarball contents for one WIRE: `config/*` applied wholesale to
/// `/etc/config`, `gateway/*` pre-staged for promotion (§5.9),
/// `bootstrap/config/*` as the WIRE's last-resort fallback (§6.4), and
/// `manifest.json`. Deterministic byte-for-byte.
pub fn render(it: &Intent, w: &Wire, dev: &Device, gen: i64) -> Result<BTreeMap<String, Vec<u8>>> {
    it.validate()
        .context("refusing to render an invalid intent")?;
    let mgmt = mgmt_addr(&it.site.site_id, it.site.mgmt_vlan, &w.wire_id)?;

    let full = Scope {
        vlans: effective_vlans(it),
        zones: effective_zones(it),
        ssids: it.ssids.clone(),
        ports: true,
    };

    // The bootstrap config is the empty scope: fabric formation and the
    // tunnel, nothing else (§6.4).
    let boot = Scope::default();

    let mut files = BTreeMap::new();
    files.insert("config/system".to_string(), render_system(it, w));
    files.insert(
        "config/network".to_string(),
        render_network(it, w, mgmt, &full),
    );
    files.insert(
        "config/wireless".to_string(),
        render_wireless(it, dev, &full),
    );
    files.insert("config/dhcp".to_string(), render_dhcp(it, &full, false));
    files.insert(
        "config/firewall".to_string(),
        render_firewall(it, &full, false),
    );
    files.insert(
        "config/headwire".to_string(),
        render_headwire(it, w, gen, &full),
    );
    files.insert("gateway/dhcp".to_string(), render_dhcp(it, &full, true));
    files.insert(
        "gateway/firewall".to_string(),
        render_firewall(it, &full, true),
    );
    files.insert("bootstrap/config/system".to_string(), render_system(it, w));
    files.insert(
        "bootstrap/config/network".to_string(),
        render_network(it, w, mgmt, &boot),
    );
    files.insert(
        "bootstrap/config/wireless".to_string(),
        render_wireless(it, dev, &boot),
    );
    files.insert(
        "bootstrap/config/dhcp".to_string(),
        render_dhcp(it, &boot, false),
    );
    files.insert(
        "bootstrap/config/firewall".to_string(),
        render_firewall(it, &boot, false),
    );
    files.insert(
        "bootstrap/config/headwire".to_string(),
        render_headwire(it, w, gen, &boot),
    );

    let mut manifest_files = BTreeMap::new();
    for (path, content) in &files {
        let sum = Sha256::digest(content);
        manifest_files.insert(path.clone(), hex::encode(sum));
    }

    let m = Manifest {
        generation: gen,
        wire_id: w.wire_id.clone(),
        files: manifest_files,
    };

    let mut raw = serde_json::to_vec_pretty(&m)?;
    raw.push(b'\n');
    files.insert("manifest.json".to_string(), raw);

    Ok(files)
}

/// Derives the hidden backhaul SSID from the site identity:
/// `hw-` plus the first 12 hex characters of `BLAKE2s(site_id)` (§5.4).
pub fn backhaul_ssid(site_id: &str) -> String {
    let sum = Blake2s256::digest(site_id.as_bytes());
    let h = hex::encode(sum);
    format!("hw-{}", &h[..12])
}

/// Derives the site's RFC 4193 `/48` from `site_id` (§5.12): `fd` plus a
/// 40-bit global ID from `BLAKE2s("hw-ula:" + site_id)[..5]`.
pub fn ula_prefix(site_id: &str) -> Ipv6Prefix {
    let mut hasher = Blake2s256::new();
    hasher.update(b"hw-ula:");
    hasher.update(site_id.as_bytes());
    let sum = hasher.finalize();
    let mut a = [0u8; 16];
    a[0] = 0xfd;
    a[1..6].copy_from_slice(&sum[..5]);
    Ipv6Prefix {
        addr: Ipv6Addr::from(a),
        bits: 48,
    }
}

/// Returns a VLAN's `/64` inside the site prefix: `<site>:<vlan-id>::/64`.
pub fn vlan_ula(site_id: &str, vlan: i32) -> Ipv6Prefix {
    let mut a = ula_prefix(site_id).addr.octets();
    a[6] = ((vlan >> 8) & 0xff) as u8;
    a[7] = (vlan & 0xff) as u8;
    Ipv6Prefix {
        addr: Ipv6Addr::from(a),
        bits: 64,
    }
}

/// Returns a WIRE's management address: the 48-bit `wire_id` as the interface
/// identifier in the management VLAN's ULA `/64` (§5.12).
pub fn mgmt_addr(site_id: &str, mgmt_vlan: i32, wire_id: &str) -> Result<Ipv6Addr> {
    let raw = hex::decode(wire_id)
        .map_err(|_| anyhow::anyhow!("wire_id {:?} is not 12 hex characters", wire_id))?;
    if raw.len() != 6 {
        bail!("wire_id {:?} is not 12 hex characters", wire_id);
    }
    let mut a = vlan_ula(site_id, mgmt_vlan).addr.octets();
    a[10..16].copy_from_slice(&raw);
    Ok(Ipv6Addr::from(a))
}

/// Returns a VLAN's derived compatibility subnet: `10.x.y.0/24` with `x.y`
/// from `BLAKE2s("hw-v4:" + site_id + ":" + vlan)` (§5.12).
pub fn ipv4_subnet(site_id: &str, vlan: i32) -> String {
    let input = format!("hw-v4:{}:{}", site_id, vlan);
    let sum = Blake2s256::digest(input.as_bytes());
    format!("10.{}.{}.0/24", sum[0], sum[1])
}

/// Returns the address the gateway takes on a VLAN when promoted: the subnet's
/// first host (§5.9).
pub fn gateway_addr(subnet: &str) -> Result<String> {
    let Some((addr_str, bits_str)) = subnet.split_once('/') else {
        bail!("invalid prefix {:?}", subnet);
    };
    let ip: IpAddr = addr_str.parse()?;
    let bits: u8 = bits_str.parse()?;
    match ip {
        IpAddr::V4(v4) => {
            if bits > 32 {
                bail!("invalid prefix {:?}", subnet);
            }
            let mask = if bits == 0 {
                0u32
            } else {
                !0u32 << (32 - bits)
            };
            let masked = u32::from(v4) & mask;
            let next = masked
                .checked_add(1)
                .ok_or_else(|| anyhow::anyhow!("prefix {:?} has no next address", subnet))?;
            Ok(Ipv4Addr::from(next).to_string())
        }
        IpAddr::V6(v6) => {
            if bits > 128 {
                bail!("invalid prefix {:?}", subnet);
            }
            let mask = if bits == 0 {
                0u128
            } else {
                !0u128 << (128 - bits)
            };
            let masked = u128::from(v6) & mask;
            let next = masked
                .checked_add(1)
                .ok_or_else(|| anyhow::anyhow!("prefix {:?} has no next address", subnet))?;
            Ok(Ipv6Addr::from(next).to_string())
        }
    }
}

fn hostname(w: &Wire) -> String {
    if !w.name.is_empty() {
        w.name.clone()
    } else {
        format!("wire-{}", w.wire_id)
    }
}

fn render_system(_it: &Intent, w: &Wire) -> Vec<u8> {
    let mut f = UciFile::new();
    f.section("system", "");
    f.option("hostname", &hostname(w));
    f.option("timezone", "UTC");
    f.option("zonename", "UTC");
    f.into_bytes()
}

fn render_network(it: &Intent, w: &Wire, mgmt: Ipv6Addr, s: &Scope) -> Vec<u8> {
    let mut f = UciFile::new();

    f.section("interface", "loopback");
    f.option("device", "lo");
    f.option("proto", "static");
    f.option("ipaddr", "127.0.0.1");
    f.option("netmask", "255.0.0.0");

    f.section("globals", "globals");
    f.option("ula_prefix", &ula_prefix(&it.site.site_id).to_string());

    f.section("device", "");
    f.comment("ports are managed by headwire-fabric at runtime (§5.3); do not add any here");
    f.option("name", "br-fabric");
    f.option("type", "bridge");
    f.option_bool("vlan_filtering", true);

    let mut vlan_ids = Vec::with_capacity(1 + s.vlans.len());
    vlan_ids.push(it.site.mgmt_vlan);
    for v in &s.vlans {
        vlan_ids.push(v.id);
    }
    vlan_ids.sort_unstable();
    for id in vlan_ids {
        f.section("bridge-vlan", "");
        f.option("device", "br-fabric");
        f.option_int("vlan", id);
    }

    f.section("interface", "mgmt");
    f.option("device", &format!("br-fabric.{}", it.site.mgmt_vlan));
    f.option("proto", "static");
    f.option("ip6addr", &format!("{}/64", mgmt));

    for v in &s.vlans {
        f.section("interface", &vlan_ifname(v.id));
        f.option("device", &format!("br-fabric.{}", v.id));
        f.option("proto", "none");
    }

    if !w.wan_port.is_empty() {
        f.section("interface", "wan");
        f.option("device", &w.wan_port);
        f.option("proto", "dhcp");
        f.option_bool("auto", false);

        f.section("interface", "wan6");
        f.option("device", &w.wan_port);
        f.option("proto", "dhcpv6");
        f.option("reqaddress", "try");
        f.option("reqprefix", "auto");
        f.option_bool("auto", false);
    }

    f.into_bytes()
}

fn render_wireless(it: &Intent, dev: &Device, s: &Scope) -> Vec<u8> {
    let mut f = UciFile::new();

    f.comment("client SSIDs only; backhaul vifs are created by headwire-wifi with");
    f.comment("device-local key material (§3, §5.4) and never appear in rendered config");

    let mut radios = dev.radios.clone();
    radios.sort_by(|a, b| a.name.cmp(&b.name));

    for r in &radios {
        f.section("wifi-device", &r.name);
        f.option("type", "mac80211");
        f.option("path", &r.path);
        f.option("band", &r.band);
        f.option("channel", "auto");
        f.option("country", &it.site.country);
        f.option_bool("disabled", false);
    }

    let mut ssids = s.ssids.clone();
    ssids.sort_by(|a, b| a.name.cmp(&b.name));

    for (i, ssid) in ssids.iter().enumerate() {
        for r in &radios {
            if !ssid_on_band(ssid, &r.band) {
                continue;
            }
            f.section("wifi-iface", &format!("ssid{}_{}", i, r.name));
            f.option("device", &r.name);
            f.option("mode", "ap");
            f.option("ssid", &ssid.name);
            f.option("encryption", &ssid.security);
            f.option("key", &ssid.passphrase);
            let net = if ssid.vlan == 0 { 1 } else { ssid.vlan };
            f.option("network", &vlan_ifname(net));
            if ssid.isolate {
                f.option_bool("isolate", true);
            }
        }
    }

    f.into_bytes()
}

fn render_dhcp(it: &Intent, s: &Scope, gateway: bool) -> Vec<u8> {
    let mut f = UciFile::new();

    f.section("dnsmasq", "");
    f.option_bool("domainneeded", true);
    f.option_bool("localise_queries", true);
    if !it.site.domain.is_empty() {
        f.option("local", &format!("/{}/", it.site.domain));
        f.option("domain", &it.site.domain);
    }
    f.option("serversfile", "/var/run/headwire/dns.servers");
    if gateway {
        f.option_bool("authoritative", true);
    }

    for v in &s.vlans {
        if v.no_dhcp {
            continue;
        }
        let ifname = vlan_ifname(v.id);
        f.section("dhcp", &ifname);
        f.option("interface", &ifname);
        f.option_int("start", 100);
        f.option_int("limit", 150);
        f.option("leasetime", "1h");
        f.option_bool("ignore", !gateway);
        if gateway {
            f.option("ra", "server");
            f.option("dhcpv6", "server");
        }
    }

    f.into_bytes()
}

fn render_firewall(_it: &Intent, s: &Scope, gateway: bool) -> Vec<u8> {
    let mut f = UciFile::new();

    f.section("defaults", "");
    f.option("input", "REJECT");
    f.option("output", "ACCEPT");
    f.option("forward", "REJECT");
    f.option_bool("synflood_protect", true);

    f.section("zone", "");
    f.option("name", "mgmt");
    f.list("network", "mgmt");
    f.option("input", "ACCEPT");
    f.option("output", "ACCEPT");
    f.option("forward", "REJECT");

    for z in &s.zones {
        f.section("zone", "");
        f.option("name", &z.name);
        let mut ids = z.vlans.clone();
        ids.sort_unstable();
        for id in ids {
            f.list("network", &vlan_ifname(id));
        }
        f.option("input", "REJECT");
        f.option("output", "ACCEPT");
        f.option("forward", "ACCEPT");

        f.section("rule", "");
        f.option("name", &format!("allow-dhcp-dns-{}", z.name));
        f.option("src", &z.name);
        f.option("dest_port", "53 67");
        f.option("target", "ACCEPT");
    }

    if gateway {
        f.section("zone", "");
        f.option("name", "wan");
        f.list("network", "wan");
        f.list("network", "wan6");
        f.option("input", "REJECT");
        f.option("output", "ACCEPT");
        f.option("forward", "REJECT");
        f.option_bool("masq", true);
        f.option_bool("mtu_fix", true);

        for z in &s.zones {
            if !z.internet {
                continue;
            }
            f.section("forwarding", "");
            f.option("src", &z.name);
            f.option("dest", "wan");
        }
    }

    f.into_bytes()
}

fn render_headwire(it: &Intent, w: &Wire, gen: i64, s: &Scope) -> Vec<u8> {
    let mut f = UciFile::new();

    f.section("headwire", "main");
    f.option("generation", &gen.to_string());
    f.option("site_id", &it.site.site_id);
    f.option_int("mgmt_vlan", it.site.mgmt_vlan);
    f.option_bool("meshing", it.meshing_for(w));
    let adoption = if it.site.adoption.is_empty() {
        "open"
    } else {
        &it.site.adoption
    };
    f.option("adoption", adoption);
    if !w.wan_port.is_empty() {
        f.option("wan_port", &w.wan_port);
    }

    if !s.ports {
        return f.into_bytes();
    }

    // w.ports is a BTreeMap, so iteration is already sorted by port name.
    for (p, profile) in &w.ports {
        f.section("port", "");
        f.option("name", p);
        f.option("profile", profile);
    }

    let mut profiles: Vec<PortProfile> = it.port_profiles.clone();
    profiles.sort_by(|a, b| a.name.cmp(&b.name));
    for p in &profiles {
        f.section("profile", &p.name);
        f.option_int("pvid", p.pvid);
    }

    f.into_bytes()
}

fn effective_vlans(it: &Intent) -> Vec<Vlan> {
    if it.vlans.is_empty() {
        return vec![Vlan {
            id: 1,
            name: "lan".to_string(),
            ipv4_subnet: String::new(),
            no_dhcp: false,
        }];
    }
    let mut vs = it.vlans.clone();
    vs.sort_by_key(|v| v.id);
    vs
}

fn effective_zones(it: &Intent) -> Vec<Zone> {
    if !it.zones.is_empty() {
        let mut zs = it.zones.clone();
        zs.sort_by(|a, b| a.name.cmp(&b.name));
        return zs;
    }
    effective_vlans(it)
        .into_iter()
        .map(|v| Zone {
            name: v.name,
            vlans: vec![v.id],
            internet: true,
        })
        .collect()
}

fn vlan_ifname(id: i32) -> String {
    if id == 1 {
        "lan".to_string()
    } else {
        format!("vlan{}", id)
    }
}

fn ssid_on_band(s: &Ssid, band: &str) -> bool {
    if s.bands.is_empty() {
        return true;
    }
    s.bands.iter().any(|b| b == band)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::intent::{PortProfile, Site, Ssid, Vlan, Wire, Zone};

    fn test_intent() -> Intent {
        let mut ports = BTreeMap::new();
        ports.insert("lan2".to_string(), "office".to_string());
        Intent {
            site: Site {
                site_id: "example-site".to_string(),
                name: "example".to_string(),
                domain: "lan".to_string(),
                country: "DE".to_string(),
                mgmt_vlan: 99,
                meshing: false,
                adoption: String::new(),
            },
            vlans: vec![
                Vlan {
                    id: 20,
                    name: "guest".to_string(),
                    ipv4_subnet: "10.0.20.0/24".to_string(),
                    no_dhcp: false,
                },
                Vlan {
                    id: 10,
                    name: "office".to_string(),
                    ipv4_subnet: String::new(),
                    no_dhcp: false,
                },
            ],
            zones: vec![
                Zone {
                    name: "office".to_string(),
                    vlans: vec![10],
                    internet: true,
                },
                Zone {
                    name: "guest".to_string(),
                    vlans: vec![20],
                    internet: true,
                },
            ],
            ssids: vec![
                Ssid {
                    name: "Example".to_string(),
                    vlan: 10,
                    passphrase: "it's a pass".to_string(),
                    security: "sae-mixed".to_string(),
                    bands: vec![],
                    isolate: false,
                },
                Ssid {
                    name: "Example Guest".to_string(),
                    vlan: 20,
                    passphrase: "guests4ever".to_string(),
                    security: "psk2".to_string(),
                    bands: vec!["2g".to_string()],
                    isolate: true,
                },
            ],
            port_profiles: vec![PortProfile {
                name: "office".to_string(),
                pvid: 10,
            }],
            wires: vec![Wire {
                wire_id: "a1b2c3d4e5f6".to_string(),
                pubkey: "k1".to_string(),
                name: "closet".to_string(),
                wan_port: "eth1".to_string(),
                meshing: None,
                ports,
            }],
        }
    }

    fn test_device() -> Device {
        Device {
            radios: vec![
                Radio {
                    name: "radio0".to_string(),
                    path: "platform/soc/wifi@0".to_string(),
                    band: "2g".to_string(),
                },
                Radio {
                    name: "radio1".to_string(),
                    path: "platform/soc/wifi@1".to_string(),
                    band: "5g".to_string(),
                },
            ],
        }
    }

    fn render_sample() -> BTreeMap<String, Vec<u8>> {
        let it = test_intent();
        render(&it, &it.wires[0], &test_device(), 7).unwrap()
    }

    fn as_str<'a>(files: &'a BTreeMap<String, Vec<u8>>, path: &str) -> &'a str {
        std::str::from_utf8(files.get(path).unwrap()).unwrap()
    }

    #[test]
    fn test_render_deterministic() {
        let a = render_sample();
        let b = render_sample();
        assert_eq!(
            a.len(),
            b.len(),
            "file sets differ between identical renders"
        );
        for (path, content) in &a {
            assert_eq!(
                content,
                b.get(path).unwrap(),
                "{} differs between identical renders",
                path
            );
        }
    }

    #[test]
    fn test_render_shape() {
        let files = render_sample();

        for want in [
            "config/system",
            "config/network",
            "config/wireless",
            "config/dhcp",
            "config/firewall",
            "config/headwire",
            "gateway/dhcp",
            "gateway/firewall",
            "manifest.json",
        ] {
            assert!(files.contains_key(want), "missing {}", want);
        }

        let network = as_str(&files, "config/network");
        assert!(
            !network.contains("list ports"),
            "network config renders bridge ports; membership belongs to headwire-fabric"
        );
        assert!(
            network.contains("option vlan_filtering '1'"),
            "br-fabric is not VLAN-filtering"
        );
        assert!(
            network.contains("option auto '0'"),
            "wan interface is not rendered down"
        );

        let wireless = as_str(&files, "config/wireless");
        assert!(
            !wireless.contains("dpp") && !wireless.contains(&backhaul_ssid("example-site")),
            "backhaul leaked into rendered wireless config; it is device-local (§5.4)"
        );
        assert_eq!(
            wireless.matches("'Example Guest'").count(),
            1,
            "band-limited SSID not limited to its band"
        );
        assert_eq!(
            wireless.matches("'Example'").count(),
            2,
            "all-bands SSID not on both radios"
        );
        assert!(
            wireless.contains(r"'it'\''s a pass'"),
            "passphrase quoting broken"
        );

        let base_dhcp = as_str(&files, "config/dhcp");
        let gw_dhcp = as_str(&files, "gateway/dhcp");
        assert!(
            base_dhcp.contains("option ignore '1'"),
            "baseline dhcp pools not ignored"
        );
        assert!(
            !gw_dhcp.contains("option ignore '1'"),
            "gateway dhcp pools still ignored"
        );
        assert!(
            gw_dhcp.contains("option authoritative '1'"),
            "gateway dnsmasq not authoritative (§5.9)"
        );

        assert!(
            !as_str(&files, "config/firewall").contains("'wan'"),
            "baseline firewall carries a wan zone"
        );
        let gw = as_str(&files, "gateway/firewall");
        assert!(
            gw.contains("option masq '1'") && gw.contains("option dest 'wan'"),
            "gateway firewall lacks NAT or forwardings"
        );

        let hw = as_str(&files, "config/headwire");
        assert!(
            hw.contains("option generation '7'"),
            "generation not in headwire config; drift detection needs it (§9)"
        );
        assert!(
            hw.contains("option wan_port 'eth1'"),
            "wan designation not rendered (§5.9)"
        );
    }

    #[test]
    fn test_ipv6_native() {
        let files = render_sample();
        let network = as_str(&files, "config/network");

        let ula = ula_prefix("example-site");
        assert!(
            network.contains(&format!("option ula_prefix '{}'", ula)),
            "derived site ULA not in network config (§5.12)"
        );

        let mgmt = mgmt_addr("example-site", 99, "a1b2c3d4e5f6").unwrap();
        assert!(
            network.contains(&format!("option ip6addr '{}/64'", mgmt)),
            "mgmt interface lacks the derived ULA address"
        );
        assert!(
            mgmt.to_string().ends_with("a1b2:c3d4:e5f6"),
            "wire_id not the interface identifier: {}",
            mgmt
        );
        assert!(
            !as_str(&files, "config/dhcp").contains("'mgmt'"),
            "dhcp config touches the management VLAN; mgmt addresses are derived, not leased"
        );

        assert!(
            network.contains("option reqprefix 'auto'"),
            "wan6 does not request prefix delegation"
        );

        assert!(
            !as_str(&files, "config/dhcp").contains("option ra 'server'"),
            "baseline serves RAs; address service is the elected root's"
        );
        assert!(
            as_str(&files, "gateway/dhcp").contains("option ra 'server'"),
            "gateway variant does not serve RAs"
        );
    }

    #[test]
    fn test_single_lan_mode() {
        let mut it = test_intent();
        it.vlans.clear();
        it.zones.clear();
        it.port_profiles.clear();
        it.wires[0].ports.clear();
        for s in &mut it.ssids {
            s.vlan = 0;
        }

        let files = render(&it, &it.wires[0], &test_device(), 1).unwrap();

        assert!(
            as_str(&files, "config/network").contains("config interface 'lan'"),
            "no implicit lan network (§5.12)"
        );
        assert!(
            as_str(&files, "config/wireless").contains("option network 'lan'"),
            "SSIDs not bound to the implicit lan"
        );
        assert!(
            as_str(&files, "gateway/firewall").contains("option src 'lan'"),
            "implicit lan has no internet forwarding"
        );
        assert!(
            as_str(&files, "gateway/dhcp").contains("config dhcp 'lan'"),
            "implicit lan has no address service"
        );
    }

    #[test]
    fn test_default_zones_isolate() {
        let mut it = test_intent();
        it.zones.clear();
        let files = render(&it, &it.wires[0], &test_device(), 1).unwrap();
        let gw = as_str(&files, "gateway/firewall");
        assert_eq!(
            gw.matches("option dest 'wan'").count(),
            2,
            "default zoning should give each VLAN its own internet forwarding"
        );
        assert_eq!(
            as_str(&files, "config/firewall")
                .matches("config zone")
                .count(),
            3,
            "default zoning should isolate each VLAN in its own zone"
        );
    }

    #[test]
    fn test_ula_derivation() {
        let a = ula_prefix("site-a");
        let b = ula_prefix("site-b");
        assert_ne!(a, b, "different sites derive the same ULA prefix");
        assert!(
            a.bits() == 48 && a.addr().octets()[0] == 0xfd,
            "not an fd00::/8 /48: {}",
            a
        );
        let v = vlan_ula("site-a", 99);
        assert!(
            v.bits() == 64 && a.contains(v.addr()),
            "VLAN /64 not inside the site /48: {}",
            v
        );

        let s1 = ipv4_subnet("site-a", 10);
        let s2 = ipv4_subnet("site-a", 20);
        assert_ne!(s1, s2, "different vlans derive the same v4 subnet");
        assert!(
            s1.starts_with("10.") && s1.ends_with(".0/24"),
            "unexpected v4 shape: {}",
            s1
        );
    }

    #[test]
    fn test_backhaul_ssid_derivation() {
        let a = backhaul_ssid("site-a");
        let b = backhaul_ssid("site-b");
        assert_ne!(a, b, "different sites derive the same backhaul SSID");
        assert_eq!(backhaul_ssid("site-a"), a, "derivation is not stable");
        assert!(
            a.starts_with("hw-") && a.len() == 15,
            "unexpected shape: {:?}",
            a
        );
    }

    #[test]
    fn test_gateway_addr() {
        let got = gateway_addr("10.0.10.0/24").unwrap();
        assert_eq!(got, "10.0.10.1");
    }

    #[test]
    fn test_bootstrap_config() {
        let files = render_sample();

        for name in [
            "system", "network", "wireless", "dhcp", "firewall", "headwire",
        ] {
            let path = format!("bootstrap/config/{}", name);
            assert!(files.contains_key(&path), "missing {}", path);
        }
        for path in files.keys() {
            if path.starts_with("bootstrap/") {
                assert!(
                    path.starts_with("bootstrap/config/"),
                    "{}: bootstrap carries only config (no gateway rulesets)",
                    path
                );
            }
        }

        let network = as_str(&files, "bootstrap/config/network");
        let mgmt = mgmt_addr("example-site", 99, "a1b2c3d4e5f6").unwrap();
        assert!(
            network.contains(&format!("option ip6addr '{}/64'", mgmt)),
            "bootstrap loses the management address; the tunnel needs it"
        );
        assert!(
            network.contains("option name 'br-fabric'"),
            "bootstrap has no fabric bridge"
        );
        assert_eq!(
            network.matches("config bridge-vlan").count(),
            1,
            "bootstrap bridge carries VLANs beyond mgmt"
        );
        assert!(
            !network.contains("br-fabric.10") && !network.contains("'lan'"),
            "bootstrap renders operator VLAN interfaces"
        );

        let wireless = as_str(&files, "bootstrap/config/wireless");
        assert!(
            wireless.contains("config wifi-device 'radio0'"),
            "bootstrap drops the radios; the wireless backhaul forms on them"
        );
        assert!(
            !wireless.contains("wifi-iface"),
            "bootstrap carries client SSIDs"
        );

        assert!(
            !as_str(&files, "bootstrap/config/dhcp").contains("config dhcp"),
            "bootstrap carries address pools"
        );
        assert_eq!(
            as_str(&files, "bootstrap/config/firewall")
                .matches("config zone")
                .count(),
            1,
            "bootstrap firewall has zones beyond mgmt"
        );

        let hw = as_str(&files, "bootstrap/config/headwire");
        assert!(
            hw.contains("option site_id 'example-site'") && hw.contains("option mgmt_vlan '99'"),
            "bootstrap headwire config lacks what the fabric daemon needs"
        );
        assert!(
            !hw.contains("config port") && !hw.contains("config profile"),
            "bootstrap carries port profiles"
        );

        assert!(
            as_str(&files, "manifest.json").contains(r#""bootstrap/config/network""#),
            "manifest does not hash the bootstrap files (§9 drift)"
        );
    }
}
