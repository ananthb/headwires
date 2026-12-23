//! Package `render` turns an intent generation into the complete UCI file set
//! for one WIRE (design §7, §6.3).
//!
//! The output is the whole config: the WIRE applies it wholesale and never
//! merges (invariant 4).

mod uci;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use anyhow::{bail, Context, Result};
use blake2::{Blake2s256, Digest};
use serde::{Deserialize, Deserializer, Serialize};
use sha2::Sha256;

use crate::intent::{
    DnsConfig, Intent, PortProfile, Ssid, TailscaleConfig, Uplink, UplinkKind, Vlan, Wire, Zone,
};
use uci::UciFile;

fn deserialize_null_default<'de, D, T>(deserializer: D) -> std::result::Result<T, D::Error>
where
    T: Default + Deserialize<'de>,
    D: Deserializer<'de>,
{
    let opt = Option::deserialize(deserializer)?;
    Ok(opt.unwrap_or_default())
}

/// Port is one physical Ethernet port learned from board info at adoption.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Port {
    pub name: String,
    pub role: String,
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
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub board: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub ports: Vec<Port>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub radios: Vec<Radio>,
    #[serde(default)]
    pub degraded: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memtotal_kb: Option<u64>,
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

fn is_gateway(w: &Wire) -> bool {
    !w.uplinks.is_empty() || !w.wan_port.is_empty()
}

/// Returns true when `w` is the sole WIRE and gateway in a single-router site,
/// so its WAN interfaces, gateway firewall, and DHCP/RA activate directly via
/// `headwire-apply` without waiting for `headwire-fabric` election (§5.9).
pub fn is_sole_gateway(it: &Intent, w: &Wire) -> bool {
    is_gateway(w) && it.wires.len() == 1 && it.wires.iter().filter(|x| is_gateway(x)).count() == 1
}

/// Optional RF planning (§7.1) and site-wide roaming (§7.2) context supplied
/// when rendering a WIRE's active configuration. Bootstrap renders always use
/// [`RenderContext::default`].
#[derive(Default, Clone, Copy)]
pub struct RenderContext<'a> {
    pub rf_plan: Option<&'a crate::rf::RfPlan>,
    pub roaming: Option<&'a crate::rf::WireRoamingConfig>,
}

/// Produces the tarball contents for one WIRE: `config/*` applied wholesale to
/// `/etc/config`, `gateway/*` pre-staged for promotion (§5.9) — plus
/// `gateway/active` when `w` is the sole gateway in a single-WIRE site —
/// `bootstrap/config/*` as the WIRE's last-resort fallback (§6.4), and
/// `manifest.json`. Deterministic byte-for-byte.
pub fn render(it: &Intent, w: &Wire, dev: &Device, gen: i64) -> Result<BTreeMap<String, Vec<u8>>> {
    render_with_context(it, w, dev, gen, RenderContext::default())
}

/// Like [`render`], applying optional site-wide RF channel assignments and
/// 802.11r/k/v + `usteer` roaming config to the active `config/*` outputs
/// while keeping `bootstrap/config/*` clean.
pub fn render_with_context(
    it: &Intent,
    w: &Wire,
    dev: &Device,
    gen: i64,
    ctx: RenderContext<'_>,
) -> Result<BTreeMap<String, Vec<u8>>> {
    it.validate()
        .context("refusing to render an invalid intent")?;
    let mgmt = mgmt_addr(&it.site.site_id, it.site.mgmt_vlan, &w.wire_id)?;
    let sole_gateway = is_sole_gateway(it, w);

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
        render_network(it, w, mgmt, &full, sole_gateway),
    );
    files.insert(
        "config/wireless".to_string(),
        render_wireless(it, w, dev, &full, ctx)?,
    );
    if let Some(roaming) = ctx.roaming.filter(|r| r.usteer_enabled) {
        files.insert("config/usteer".to_string(), render_usteer(roaming));
    }
    files.insert("config/dhcp".to_string(), render_dhcp(it, w, &full, false));
    files.insert(
        "config/firewall".to_string(),
        render_firewall(it, w, &full, false),
    );
    files.insert(
        "config/headwire".to_string(),
        render_headwire(it, w, gen, &full, ctx),
    );
    files.insert("gateway/dhcp".to_string(), render_dhcp(it, w, &full, true));
    files.insert(
        "gateway/firewall".to_string(),
        render_firewall(it, w, &full, true),
    );
    if let Some(avahi) = render_avahi_conf(&full) {
        files.insert("gateway/avahi-daemon.conf".to_string(), avahi);
    }
    if sole_gateway {
        files.insert("gateway/active".to_string(), b"1\n".to_vec());
    }
    if w.uplinks.len() > 1 {
        files.insert("gateway/mwan3".to_string(), render_mwan3(it, w));
    }
    if w.uplinks.iter().any(|u| u.sqm.is_some()) {
        files.insert("gateway/sqm".to_string(), render_sqm(w));
    }
    if let Some(ts) = &it.tailscale {
        files.insert(
            "gateway/tailscale.json".to_string(),
            render_tailscale_json(it, ts)?,
        );
    }
    if let Some(dns) = &it.site.dns {
        if !dns.doh_upstreams.is_empty() {
            files.insert(
                "gateway/https-dns-proxy".to_string(),
                render_https_dns_proxy(dns),
            );
        }
    }
    files.insert("bootstrap/config/system".to_string(), render_system(it, w));
    files.insert(
        "bootstrap/config/network".to_string(),
        render_network(it, w, mgmt, &boot, false),
    );
    files.insert(
        "bootstrap/config/wireless".to_string(),
        render_wireless(it, w, dev, &boot, RenderContext::default())?,
    );
    files.insert(
        "bootstrap/config/dhcp".to_string(),
        render_dhcp(it, w, &boot, false),
    );
    files.insert(
        "bootstrap/config/firewall".to_string(),
        render_firewall(it, w, &boot, false),
    );
    files.insert(
        "bootstrap/config/headwire".to_string(),
        render_headwire(it, w, gen, &boot, RenderContext::default()),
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
    headwire_proto::dpp::backhaul_ssid(site_id)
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

fn uplink_metric(u: &Uplink, idx: usize) -> u32 {
    u.metric.unwrap_or(20 + (idx as u32) * 10)
}

fn uplink_v6_name(u: &Uplink) -> String {
    match u.kind {
        UplinkKind::Cellular => format!("{}_6", u.name),
        UplinkKind::Ethernet | UplinkKind::Pppoe | UplinkKind::WifiSta => format!("{}6", u.name),
    }
}

fn render_network(it: &Intent, w: &Wire, mgmt: Ipv6Addr, s: &Scope, sole_gateway: bool) -> Vec<u8> {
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
    f.option_bool("stp", true);
    f.option_int("priority", if is_gateway(w) { 4096 } else { 32768 });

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
        if !sole_gateway {
            f.option_bool("auto", false);
        }

        f.section("interface", "wan6");
        f.option("device", &w.wan_port);
        f.option("proto", "dhcpv6");
        f.option("reqaddress", "try");
        f.option("reqprefix", "auto");
        if !sole_gateway {
            f.option_bool("auto", false);
        }
    } else if !w.uplinks.is_empty() {
        for (idx, u) in w.uplinks.iter().enumerate() {
            let metric = uplink_metric(u, idx).to_string();
            match u.kind {
                UplinkKind::Ethernet => {
                    f.section("interface", &u.name);
                    f.option("device", &u.device);
                    f.option("proto", "dhcp");
                    f.option("metric", &metric);
                    if let Some(mtu) = u.mtu {
                        f.option("mtu", &mtu.to_string());
                    }
                    if !sole_gateway {
                        f.option_bool("auto", false);
                    }

                    f.section("interface", &uplink_v6_name(u));
                    f.option("device", &u.device);
                    f.option("proto", "dhcpv6");
                    f.option("reqaddress", "try");
                    f.option("reqprefix", "auto");
                    f.option("metric", &metric);
                    if !sole_gateway {
                        f.option_bool("auto", false);
                    }
                }
                UplinkKind::Pppoe => {
                    f.section("interface", &u.name);
                    f.option("device", &u.device);
                    f.option("proto", "pppoe");
                    f.option("username", &u.username);
                    f.option("password", &u.password);
                    f.option("metric", &metric);
                    if let Some(mtu) = u.mtu {
                        f.option("mtu", &mtu.to_string());
                    }
                    if !sole_gateway {
                        f.option_bool("auto", false);
                    }

                    f.section("interface", &uplink_v6_name(u));
                    f.option("device", &format!("@{}", u.name));
                    f.option("proto", "dhcpv6");
                    f.option("reqaddress", "try");
                    f.option("reqprefix", "56");
                    f.option("metric", &metric);
                    if !sole_gateway {
                        f.option_bool("auto", false);
                    }
                }
                UplinkKind::WifiSta => {
                    f.section("interface", &u.name);
                    f.option("proto", "dhcp");
                    f.option("metric", &metric);
                    if let Some(mtu) = u.mtu {
                        f.option("mtu", &mtu.to_string());
                    }
                    if !sole_gateway {
                        f.option_bool("auto", false);
                    }

                    f.section("interface", &uplink_v6_name(u));
                    f.option("device", &format!("@{}", u.name));
                    f.option("proto", "dhcpv6");
                    f.option("reqaddress", "try");
                    f.option("reqprefix", "auto");
                    f.option("metric", &metric);
                    if !sole_gateway {
                        f.option_bool("auto", false);
                    }
                }
                UplinkKind::Cellular => {
                    f.section("interface", &u.name);
                    f.option("proto", "modemmanager");
                    f.option("device", &u.device);
                    if let Some(apn) = &u.apn {
                        f.option("apn", apn);
                    }
                    f.option("iptype", "ipv4v6");
                    f.option("mtu", &u.mtu.unwrap_or(1280).to_string());
                    f.option("metric", &metric);
                    if !sole_gateway {
                        f.option_bool("auto", false);
                    }
                }
            }
        }
    }

    if s.ports && it.tailscale.is_some() {
        f.section("interface", "tailscale");
        f.option("proto", "none");
        f.option("device", "tailscale0");
    }

    f.into_bytes()
}

fn render_wireless(
    it: &Intent,
    w: &Wire,
    dev: &Device,
    s: &Scope,
    ctx: RenderContext<'_>,
) -> Result<Vec<u8>> {
    let mut f = UciFile::new();

    f.comment("client SSIDs only; backhaul vifs are created by headwire-wifi with");
    f.comment("device-local key material (§3, §5.4) and never appear in rendered config");

    let mut radios = dev.radios.clone();
    radios.sort_by(|a, b| a.name.cmp(&b.name));

    for r in &radios {
        if !uci::is_valid_section_name(&r.name) {
            bail!("invalid radio name {:?}: must match [a-zA-Z0-9_-]+", r.name);
        }
        f.section("wifi-device", &r.name);
        f.option("type", "mac80211");
        f.option("path", &r.path);
        f.option("band", &r.band);
        let txpower_override = ssids_sorted(&s.ssids)
            .into_iter()
            .filter(|ssid| ssid_on_band(ssid, &r.band))
            .find_map(|ssid| ssid_txpower_override(ssid, &r.band));
        let planned_txpower = if let Some(assign) = ctx
            .rf_plan
            .and_then(|p| p.assignments.get(&w.wire_id))
            .and_then(|m| m.get(&r.name))
        {
            f.option("channel", &assign.channel.to_string());
            f.option("htmode", &assign.htmode);
            Some(assign.txpower_dbm.to_string())
        } else {
            f.option("channel", "auto");
            None
        };
        if let Some(dbm) = txpower_override {
            f.option("txpower", &dbm.to_string());
        } else if let Some(dbm) = planned_txpower {
            f.option("txpower", &dbm);
        }
        f.option("country", &it.site.country);
        f.option_bool("disabled", false);
    }

    let ssids = ssids_sorted(&s.ssids);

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
            match ssid.security.as_str() {
                "psk2" | "sae" | "sae-mixed" => {
                    f.option("key", &ssid.passphrase);
                }
                "wpa2" | "wpa3" | "wpa3-mixed" => {
                    if let Some(server) = &ssid.radius_server {
                        f.option("auth_server", server);
                    }
                    f.option("auth_port", &ssid.radius_port.unwrap_or(1812).to_string());
                    if let Some(secret) = &ssid.radius_secret {
                        f.option("auth_secret", secret);
                    }
                }
                "none" => {}
                _ => {}
            }
            let net = if ssid.vlan == 0 { 1 } else { ssid.vlan };
            f.option("network", &vlan_ifname(net));
            let zone_isolate = s
                .zones
                .iter()
                .find(|z| z.vlans.contains(&net))
                .is_some_and(|z| z.isolate_clients);
            if ssid.isolate || zone_isolate {
                f.option_bool("isolate", true);
            }
            if let Some(bss) = ctx
                .roaming
                .and_then(|rm| rm.bss.get(&r.name))
                .and_then(|m| m.get(&ssid.name))
            {
                f.option("macaddr", &bss.macaddr);
                // 802.11r (§7.2)
                f.option_bool("ieee80211r", true);
                f.option("mobility_domain", &bss.mobility_domain);
                f.option_bool("ft_psk_generate_local", false);
                f.option_bool("ft_over_ds", false);
                f.option("reassociation_deadline", "20000");
                f.option("nasid", &bss.nasid);
                f.option("wpa_key_mgmt", &bss.wpa_key_mgmt);
                for entry in &bss.r0kh {
                    f.list("r0kh", entry);
                }
                for entry in &bss.r1kh {
                    f.list("r1kh", entry);
                }
                // 802.11k (§7.2)
                f.option_bool("ieee80211k", true);
                f.option_bool("rrm_neighbor_report", true);
                f.option_bool("rrm_beacon_report", true);
                for entry in &bss.rrm_neighbors {
                    f.list("rrm_neighbor", entry);
                }
                // 802.11v (§7.2)
                f.option_bool("ieee80211v", true);
                f.option_bool("bss_transition", true);
            }
        }
    }

    if s.ports {
        for u in &w.uplinks {
            if u.kind != UplinkKind::WifiSta {
                continue;
            }
            if let Some(r) = radios.iter().find(|r| r.band == u.device) {
                f.section("wifi-iface", &format!("sta_{}", u.name));
                f.option("device", &r.name);
                f.option("mode", "sta");
                f.option("network", &u.name);
                f.option("ssid", &u.ssid);
                f.option("encryption", &u.security);
                if u.security != "none" {
                    f.option("key", &u.passphrase);
                }
                if let Some(bssid) = &u.bssid {
                    f.option("bssid", bssid);
                }
            }
        }
    }

    Ok(f.into_bytes())
}

fn render_usteer(roaming: &crate::rf::WireRoamingConfig) -> Vec<u8> {
    let mut f = UciFile::new();
    f.section("usteer", "");
    f.option("network", "mgmt");
    f.option_bool("syslog", true);
    f.option_bool("local_mode", false);
    f.option_bool("ipv6", true);
    f.option("band_steering_interval", "120000");
    f.option("band_steering_min_snr", "-60");
    f.option("roam_scan_snr", "-65");
    f.option("roam_trigger_snr", "-70");
    f.option("roam_scan_interval", "10000");
    f.option("min_snr", "-80");
    f.option("signal_diff_threshold", "10");
    f.option_bool("assoc_steering", true);
    let mut ssids = roaming.usteer_ssids.clone();
    ssids.sort();
    for ssid in &ssids {
        f.list("ssid_list", ssid);
    }
    let mut peers = roaming.usteer_peer_addrs.clone();
    peers.sort();
    for addr in &peers {
        f.list("peer_addr", addr);
    }
    f.into_bytes()
}

fn has_captive_portal(w: &Wire) -> bool {
    w.uplinks
        .iter()
        .any(|u| u.kind == UplinkKind::WifiSta && u.captive_portal)
}

fn render_dhcp(it: &Intent, w: &Wire, s: &Scope, gateway: bool) -> Vec<u8> {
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

        if let Some(ts) = &it.tailscale {
            if !ts.tailnet_domain.is_empty() {
                f.list("server", &format!("/{}/100.100.100.100", ts.tailnet_domain));
            }
            let mut peers = ts.peers.clone();
            peers.sort_by(|a, b| a.name.cmp(&b.name));
            for peer in &peers {
                let mut domains = peer.dns_domains.clone();
                domains.sort();
                let mut servers = peer.dns_servers.clone();
                servers.sort();
                for dom in &domains {
                    for srv in &servers {
                        f.list("server", &format!("/{}/{}", dom, srv));
                    }
                }
            }
        }

        if let Some(dns) = &it.site.dns {
            if !dns.doh_upstreams.is_empty() {
                if !has_captive_portal(w) {
                    f.option_bool("noresolv", true);
                }
                for (i, _) in dns.doh_upstreams.iter().enumerate() {
                    f.list("server", &format!("127.0.0.1#{}", 5053 + i));
                }
            }
        }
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

fn render_firewall(it: &Intent, w: &Wire, s: &Scope, gateway: bool) -> Vec<u8> {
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
        if w.uplinks.is_empty() {
            f.list("network", "wan");
            f.list("network", "wan6");
        } else {
            for u in &w.uplinks {
                f.list("network", &u.name);
                f.list("network", &uplink_v6_name(u));
            }
        }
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

        // Asymmetric Main -> IoT stateful forwarding: fw4 is stateful and
        // default forward is REJECT, so Main can initiate to IoT and receive
        // replies while IoT cannot initiate connections to Main.
        for src in &s.zones {
            if src.effective_kind() != "main" {
                continue;
            }
            for dst in &s.zones {
                if dst.effective_kind() == "iot" && dst.allow_from_main {
                    f.section("forwarding", "");
                    f.option("src", &src.name);
                    f.option("dest", &dst.name);
                }
            }
        }

        const V4_PRIVATE: &[&str] = &[
            "10.0.0.0/8",
            "172.16.0.0/12",
            "192.168.0.0/16",
            "100.64.0.0/10",
            "169.254.0.0/16",
        ];
        const V6_PRIVATE: &[&str] = &["fc00::/7", "fe80::/10"];

        // Defense-in-depth Guest -> private ranges block.
        for z in &s.zones {
            if z.effective_kind() != "guest" {
                continue;
            }
            f.section("rule", "");
            f.option("name", &format!("Reject-Guest-to-Private-{}-v4", z.name));
            f.option("family", "ipv4");
            f.option("src", &z.name);
            f.option("dest", "*");
            f.option("proto", "all");
            for cidr in V4_PRIVATE {
                f.list("dest_ip", cidr);
            }
            f.option("target", "REJECT");

            f.section("rule", "");
            f.option("name", &format!("Reject-Guest-to-Private-{}-v6", z.name));
            f.option("family", "ipv6");
            f.option("src", &z.name);
            f.option("dest", "*");
            f.option("proto", "all");
            for cidr in V6_PRIVATE {
                f.list("dest_ip", cidr);
            }
            f.option("target", "REJECT");
        }

        // mDNS reflection firewall rules (never allow guest zones).
        if s.zones
            .iter()
            .any(|z| z.mdns_reflect && z.effective_kind() != "guest")
        {
            for z in &s.zones {
                if z.effective_kind() == "guest" {
                    continue;
                }
                if z.effective_kind() == "main" || z.mdns_reflect {
                    f.section("rule", "");
                    f.option("name", &format!("allow-mdns-{}", z.name));
                    f.option("src", &z.name);
                    f.option("proto", "udp");
                    f.option("dest_port", "5353");
                    f.option("target", "ACCEPT");
                }
            }
        }

        if let Some(ts) = &it.tailscale {
            f.section("zone", "");
            f.option("name", "tailscale");
            f.list("network", "tailscale");
            f.option("input", "ACCEPT");
            f.option("output", "ACCEPT");
            f.option("forward", "ACCEPT");
            f.option_bool("masq", true);
            f.option_bool("masq6", true);
            f.option_bool("mtu_fix", true);

            let all_allowed =
                ts.peers.is_empty() || ts.peers.iter().any(|p| p.allowed_zones.is_empty());
            let allowed_set: BTreeSet<&str> = ts
                .peers
                .iter()
                .flat_map(|p| p.allowed_zones.iter().map(String::as_str))
                .collect();

            for z in &s.zones {
                if !all_allowed && !allowed_set.contains(z.name.as_str()) {
                    continue;
                }
                f.section("forwarding", "");
                f.option("src", &z.name);
                f.option("dest", "tailscale");

                f.section("forwarding", "");
                f.option("src", "tailscale");
                f.option("dest", &z.name);
            }

            let peer_v4: BTreeSet<&str> = ts
                .peers
                .iter()
                .flat_map(|p| p.ipv4_cidrs.iter().map(String::as_str))
                .collect();
            let peer_v6: BTreeSet<&str> = ts
                .peers
                .iter()
                .flat_map(|p| p.ipv6_cidrs.iter().map(String::as_str))
                .collect();

            for z in &s.zones {
                if !z.internet {
                    continue;
                }
                if !peer_v4.is_empty() {
                    f.section("rule", "");
                    f.option(
                        "name",
                        &format!("Reject-LAN-to-sites-via-upstream-{}-v4", z.name),
                    );
                    f.option("family", "ipv4");
                    f.option("src", &z.name);
                    f.option("dest", "wan");
                    f.option("proto", "all");
                    for cidr in &peer_v4 {
                        f.list("dest_ip", cidr);
                    }
                    f.option("target", "REJECT");
                }
                if !peer_v6.is_empty() {
                    f.section("rule", "");
                    f.option(
                        "name",
                        &format!("Reject-LAN-to-sites-via-upstream-{}-v6", z.name),
                    );
                    f.option("family", "ipv6");
                    f.option("src", &z.name);
                    f.option("dest", "wan");
                    f.option("proto", "all");
                    for cidr in &peer_v6 {
                        f.list("dest_ip", cidr);
                    }
                    f.option("target", "REJECT");
                }
            }
        }

        let untrusted = w.uplinks.iter().any(|u| u.untrusted);
        let captive_portal = has_captive_portal(w);
        if untrusted || captive_portal {
            for z in &s.zones {
                if !z.internet {
                    continue;
                }
                if captive_portal {
                    f.section("rule", "");
                    f.option(
                        "name",
                        &format!("Allow-LAN-to-captive-portal-{}-v4", z.name),
                    );
                    f.option("family", "ipv4");
                    f.option("src", &z.name);
                    f.option("dest", "wan");
                    f.option("proto", "tcp udp");
                    f.option("dest_port", "53 80 443");
                    for cidr in V4_PRIVATE {
                        f.list("dest_ip", cidr);
                    }
                    f.option("target", "ACCEPT");
                }
                if untrusted {
                    f.section("rule", "");
                    f.option(
                        "name",
                        &format!("Allow-LAN-to-upstream-portal-{}-v4", z.name),
                    );
                    f.option("family", "ipv4");
                    f.option("src", &z.name);
                    f.option("dest", "wan");
                    f.option("proto", "tcp");
                    f.option("dest_port", "80 443");
                    for cidr in V4_PRIVATE {
                        f.list("dest_ip", cidr);
                    }
                    f.option("target", "ACCEPT");

                    f.section("rule", "");
                    f.option(
                        "name",
                        &format!("Allow-LAN-to-upstream-portal-{}-v6", z.name),
                    );
                    f.option("family", "ipv6");
                    f.option("src", &z.name);
                    f.option("dest", "wan");
                    f.option("proto", "tcp");
                    f.option("dest_port", "80 443");
                    for cidr in V6_PRIVATE {
                        f.list("dest_ip", cidr);
                    }
                    f.option("target", "ACCEPT");

                    f.section("rule", "");
                    f.option(
                        "name",
                        &format!("Reject-LAN-to-upstream-private-{}-v4", z.name),
                    );
                    f.option("family", "ipv4");
                    f.option("src", &z.name);
                    f.option("dest", "wan");
                    f.option("proto", "all");
                    for cidr in V4_PRIVATE {
                        f.list("dest_ip", cidr);
                    }
                    f.option("target", "REJECT");

                    f.section("rule", "");
                    f.option(
                        "name",
                        &format!("Reject-LAN-to-upstream-private-{}-v6", z.name),
                    );
                    f.option("family", "ipv6");
                    f.option("src", &z.name);
                    f.option("dest", "wan");
                    f.option("proto", "all");
                    for cidr in V6_PRIVATE {
                        f.list("dest_ip", cidr);
                    }
                    f.option("target", "REJECT");
                }
            }
        }
    }

    f.into_bytes()
}

fn render_avahi_conf(s: &Scope) -> Option<Vec<u8>> {
    let has_reflect = s
        .zones
        .iter()
        .any(|z| z.mdns_reflect && z.effective_kind() != "guest");
    let has_main = s.zones.iter().any(|z| z.effective_kind() == "main");
    if !(has_reflect && has_main) {
        return None;
    }

    let mut ifaces: BTreeSet<String> = BTreeSet::new();
    for z in &s.zones {
        if z.effective_kind() == "guest" {
            continue;
        }
        if z.effective_kind() == "main" || z.mdns_reflect {
            for &id in &z.vlans {
                ifaces.insert(format!("br-fabric.{id}"));
            }
        }
    }
    if ifaces.is_empty() {
        return None;
    }

    let joined = ifaces.into_iter().collect::<Vec<_>>().join(",");
    let conf = format!(
        "[server]\nuse-ipv4=yes\nuse-ipv6=yes\nallow-interfaces={joined}\nratelimit-interval-usec=1000000\nratelimit-burst=1000\n\n[reflector]\nenable-reflector=yes\n"
    );
    Some(conf.into_bytes())
}

fn render_mwan3(it: &Intent, w: &Wire) -> Vec<u8> {
    let mut f = UciFile::new();

    f.section("globals", "globals");
    f.option("mmx_mask", "0x3F00");

    let mut ordered: Vec<(u32, usize, &Uplink)> = w
        .uplinks
        .iter()
        .enumerate()
        .map(|(idx, u)| (uplink_metric(u, idx), idx, u))
        .collect();
    ordered.sort_by_key(|&(metric, idx, _)| (metric, idx));

    for &(_, _, u) in &ordered {
        f.section("interface", &u.name);
        f.option_bool("enabled", true);
        f.option("family", "ipv4");
        f.option("initial_state", "online");
        f.option("track_method", "ping");
        f.list("track_ip", "1.1.1.1");
        f.list("track_ip", "9.9.9.9");
        f.option("reliability", "1");
        f.option("count", "1");
        f.option("timeout", "2");
        f.option("interval", "5");
        f.option("down", "3");
        f.option("up", "3");

        let v6_name = uplink_v6_name(u);
        f.section("interface", &v6_name);
        f.option_bool("enabled", true);
        f.option("family", "ipv6");
        f.option("initial_state", "online");
        f.option("track_method", "ping");
        f.list("track_ip", "2606:4700:4700::1111");
        f.list("track_ip", "2620:fe::fe");
        f.option("reliability", "1");
        f.option("count", "1");
        f.option("timeout", "2");
        f.option("interval", "5");
        f.option("down", "3");
        f.option("up", "3");
    }

    for &(metric, _, u) in &ordered {
        let m_str = metric.to_string();
        f.section("member", &format!("{}_m", u.name));
        f.option("interface", &u.name);
        f.option("metric", &m_str);
        f.option("weight", "1");

        let v6_name = uplink_v6_name(u);
        f.section("member", &format!("{}_m", v6_name));
        f.option("interface", &v6_name);
        f.option("metric", &m_str);
        f.option("weight", "1");
    }

    f.section("policy", "failover_v4");
    for &(_, _, u) in &ordered {
        f.list("use_member", &format!("{}_m", u.name));
    }
    f.option("last_resort", "default");

    f.section("policy", "failover_v6");
    for &(_, _, u) in &ordered {
        f.list("use_member", &format!("{}_m", uplink_v6_name(u)));
    }
    f.option("last_resort", "default");

    if it.tailscale.is_some() {
        f.section("rule", "ts_bypass_udp");
        f.option("family", "ipv4");
        f.option("dest_ip", "100.64.0.0/10");
        f.option("proto", "udp");
        f.option("use_policy", "default");

        f.section("rule", "ts_bypass_tcp");
        f.option("family", "ipv4");
        f.option("dest_ip", "100.64.0.0/10");
        f.option("proto", "tcp");
        f.option("use_policy", "default");

        f.section("rule", "ts_bypass_v6_udp");
        f.option("family", "ipv6");
        f.option("dest_ip", "fd7a:115c:a1e0::/48");
        f.option("proto", "udp");
        f.option("use_policy", "default");

        f.section("rule", "ts_bypass_v6_tcp");
        f.option("family", "ipv6");
        f.option("dest_ip", "fd7a:115c:a1e0::/48");
        f.option("proto", "tcp");
        f.option("use_policy", "default");
    }

    f.section("rule", "default_rule_v4");
    f.option("dest_ip", "0.0.0.0/0");
    f.option("family", "ipv4");
    f.option("use_policy", "failover_v4");

    f.section("rule", "default_rule_v6");
    f.option("dest_ip", "::/0");
    f.option("family", "ipv6");
    f.option("use_policy", "failover_v6");

    f.into_bytes()
}

fn render_sqm(w: &Wire) -> Vec<u8> {
    let mut f = UciFile::new();

    for u in &w.uplinks {
        let Some(sqm) = &u.sqm else {
            continue;
        };
        let iface = sqm.interface.as_deref().unwrap_or(&u.device);
        f.section("queue", &u.name);
        f.option_bool("enabled", true);
        f.option("interface", iface);
        f.option("download", &sqm.download_kbps.to_string());
        f.option("upload", &sqm.upload_kbps.to_string());
        f.option("qdisc", "cake");
        f.option("script", "layer_cake.qos");
        f.option("linklayer", "ethernet");
        f.option("overhead", &sqm.overhead.unwrap_or(40).to_string());
    }

    f.into_bytes()
}

#[derive(Serialize)]
struct TailscaleGatewayConfig {
    advertise_routes: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    auth_key: Option<String>,
    advertise_exit_node: bool,
    ssh: bool,
    accept_routes: bool,
    policy_rule_pref: u32,
    bypass_fwmark: &'static str,
}

/// Returns the subnet routes advertised by the site's Tailscale gateway (§5.14):
/// the derived ULA `/48` followed by each effective VLAN's IPv4 CIDR.
pub fn tailscale_advertise_routes(it: &Intent) -> Vec<String> {
    let vlans = effective_vlans(it);
    let mut routes = Vec::with_capacity(1 + vlans.len());
    routes.push(ula_prefix(&it.site.site_id).to_string());
    for v in &vlans {
        if !v.ipv4_subnet.is_empty() {
            routes.push(v.ipv4_subnet.clone());
        } else {
            routes.push(ipv4_subnet(&it.site.site_id, v.id));
        }
    }
    routes
}

fn render_tailscale_json(it: &Intent, ts: &TailscaleConfig) -> Result<Vec<u8>> {
    let advertise_routes = tailscale_advertise_routes(it);

    let cfg = TailscaleGatewayConfig {
        advertise_routes,
        auth_key: ts.auth_key.clone(),
        advertise_exit_node: ts.advertise_exit_node,
        ssh: ts.ssh,
        accept_routes: ts.accept_routes,
        policy_rule_pref: 500,
        bypass_fwmark: "0x80000/0xff0000",
    };

    let mut raw = serde_json::to_vec_pretty(&cfg)?;
    raw.push(b'\n');
    Ok(raw)
}

fn render_https_dns_proxy(dns: &DnsConfig) -> Vec<u8> {
    let mut f = UciFile::new();

    f.section("main", "config");
    f.option_bool("force_dns", dns.force_intercept);
    if dns.force_intercept {
        f.list("force_dns_port", "53");
        f.list("force_dns_port", "853");
    }

    for (i, url) in dns.doh_upstreams.iter().enumerate() {
        f.section("https-dns-proxy", "");
        f.option("resolver_url", url);
        f.option("listen_addr", "127.0.0.1");
        f.option("listen_port", &(5053 + i).to_string());
        f.option("user", "nobody");
        f.option("group", "nogroup");
    }

    f.into_bytes()
}

fn render_headwire(it: &Intent, w: &Wire, gen: i64, s: &Scope, ctx: RenderContext<'_>) -> Vec<u8> {
    let mut f = UciFile::new();

    f.section("headwire", "main");
    f.option("generation", &gen.to_string());
    f.option("site_id", &it.site.site_id);
    f.option_int("mgmt_vlan", it.site.mgmt_vlan);
    let meshing = it.meshing_for(w);
    f.option_bool("meshing", meshing);
    if meshing && s.ports {
        if let Some(ch) = ctx.rf_plan.and_then(|p| p.backhaul_channel) {
            f.option("backhaul_channel", &ch.to_string());
        }
    }
    let adoption = if it.site.adoption.is_empty() {
        "open"
    } else {
        &it.site.adoption
    };
    f.option("adoption", adoption);
    if !w.wan_port.is_empty() {
        f.option("wan_port", &w.wan_port);
    } else if !w.uplinks.is_empty() {
        for u in &w.uplinks {
            f.list("uplink", &u.name);
        }
    }

    if !s.ports {
        return f.into_bytes();
    }

    let mut vlan_ids: Vec<i32> = s.vlans.iter().map(|v| v.id).collect();
    vlan_ids.sort_unstable();
    vlan_ids.dedup();
    for id in vlan_ids {
        f.list("vlan", &id.to_string());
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
        if p.isolated {
            f.option_bool("isolated", true);
        }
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
            ..Default::default()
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

fn ssids_sorted(ssids: &[Ssid]) -> Vec<&Ssid> {
    let mut out: Vec<&Ssid> = ssids.iter().collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

fn txpower_preset_dbm(preset: &str, band: &str) -> Option<u8> {
    match preset {
        "low" => Some(if band == "2g" { 10 } else { 13 }),
        "medium" => Some(if band == "2g" { 14 } else { 17 }),
        "high" => Some(20),
        _ => None,
    }
}

fn ssid_txpower_override(s: &Ssid, band: &str) -> Option<u8> {
    if let Some(dbm) = s.txpower_dbm {
        return Some(dbm);
    }
    s.txpower
        .as_deref()
        .and_then(|p| txpower_preset_dbm(p, band))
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
    use crate::intent::{
        DnsConfig, PortProfile, Site, SitePeer, SqmConfig, Ssid, TailscaleConfig, Uplink,
        UplinkKind, Vlan, Wire, Zone,
    };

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
                dns: None,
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
                    ..Default::default()
                },
                Zone {
                    name: "guest".to_string(),
                    vlans: vec![20],
                    internet: true,
                    ..Default::default()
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
                    ..Default::default()
                },
                Ssid {
                    name: "Example Guest".to_string(),
                    vlan: 20,
                    passphrase: "guests4ever".to_string(),
                    security: "psk2".to_string(),
                    bands: vec!["2g".to_string()],
                    isolate: true,
                    ..Default::default()
                },
            ],
            port_profiles: vec![PortProfile {
                name: "office".to_string(),
                pvid: 10,
                ..Default::default()
            }],
            wires: vec![Wire {
                wire_id: "a1b2c3d4e5f6".to_string(),
                pubkey: "k1".to_string(),
                name: "closet".to_string(),
                wan_port: "eth1".to_string(),
                uplinks: vec![],
                meshing: None,
                ports,
            }],
            tailscale: None,
        }
    }

    fn test_device() -> Device {
        Device {
            board: String::new(),
            ports: Vec::new(),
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
            ..Default::default()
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
            !network.contains("option auto '0'"),
            "sole gateway wan interface should not be rendered down (§5.9)"
        );
        assert_eq!(
            as_str(&files, "gateway/active"),
            "1\n",
            "sole gateway must emit gateway/active (§5.9)"
        );
        assert!(
            as_str(&files, "manifest.json").contains(r#""gateway/active""#),
            "manifest does not hash gateway/active"
        );
        assert!(
            as_str(&files, "bootstrap/config/network").contains("option auto '0'"),
            "bootstrap wan interface should remain rendered down"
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

    #[test]
    fn test_travel_router_multi_uplink_tailscale_doh() {
        let it = Intent {
            site: Site {
                site_id: "travel-site".to_string(),
                name: "travel".to_string(),
                domain: "travel".to_string(),
                country: "US".to_string(),
                mgmt_vlan: 99,
                meshing: false,
                adoption: String::new(),
                dns: Some(DnsConfig {
                    doh_upstreams: vec![
                        "https://dns.quad9.net/dns-query".to_string(),
                        "https://cloudflare-dns.com/dns-query".to_string(),
                    ],
                    force_intercept: true,
                }),
            },
            vlans: vec![Vlan {
                id: 10,
                name: "lan".to_string(),
                ipv4_subnet: "10.77.0.0/24".to_string(),
                no_dhcp: false,
            }],
            zones: vec![Zone {
                name: "lan".to_string(),
                vlans: vec![10],
                internet: true,
                ..Default::default()
            }],
            ssids: vec![Ssid {
                name: "TravelNet".to_string(),
                vlan: 10,
                passphrase: "travel-secret-pass".to_string(),
                security: "sae-mixed".to_string(),
                bands: vec!["2g".to_string(), "5g".to_string()],
                isolate: false,
                ..Default::default()
            }],
            port_profiles: vec![],
            wires: vec![Wire {
                wire_id: "112233445566".to_string(),
                pubkey: "k-travel".to_string(),
                name: "travel-gw".to_string(),
                wan_port: String::new(),
                uplinks: vec![
                    Uplink {
                        name: "wan".to_string(),
                        kind: UplinkKind::Ethernet,
                        device: "eth0".to_string(),
                        metric: None, // defaults to 20
                        untrusted: true,
                        ..Default::default()
                    },
                    Uplink {
                        name: "wwan".to_string(),
                        kind: UplinkKind::WifiSta,
                        device: "5g".to_string(),
                        metric: None, // defaults to 30
                        untrusted: true,
                        ssid: "upstream-wifi".to_string(),
                        passphrase: "hotel-wifi-pass".to_string(),
                        security: "sae-mixed".to_string(),
                        ..Default::default()
                    },
                    Uplink {
                        name: "usbwan".to_string(),
                        kind: UplinkKind::Cellular,
                        device: "/sys/devices/platform/usb0/1-1".to_string(),
                        metric: None, // defaults to 40
                        untrusted: false,
                        sqm: Some(SqmConfig {
                            download_kbps: 150_000,
                            upload_kbps: 35_000,
                            overhead: None, // defaults to 40
                            interface: Some("wwan0".to_string()),
                        }),
                        ..Default::default()
                    },
                ],
                meshing: None,
                ports: BTreeMap::new(),
            }],
            tailscale: Some(TailscaleConfig {
                tailnet_domain: "example.ts.net".to_string(),
                auth_key: None,
                advertise_exit_node: false,
                ssh: true,
                accept_routes: true,
                peers: vec![SitePeer {
                    name: "home".to_string(),
                    ipv4_cidrs: vec!["10.42.0.0/16".to_string()],
                    ipv6_cidrs: vec!["fd12:3456:789a::/48".to_string()],
                    dns_domains: vec!["home".to_string()],
                    dns_servers: vec!["10.42.0.1".to_string()],
                    allowed_zones: vec!["lan".to_string()],
                }],
            }),
        };

        let dev = test_device();
        let files_a = render(&it, &it.wires[0], &dev, 3).unwrap();
        let files_b = render(&it, &it.wires[0], &dev, 3).unwrap();
        assert_eq!(
            files_a, files_b,
            "travel router render is not deterministic"
        );

        for expected in [
            "config/network",
            "config/wireless",
            "gateway/dhcp",
            "gateway/firewall",
            "gateway/mwan3",
            "gateway/sqm",
            "gateway/tailscale.json",
            "gateway/https-dns-proxy",
            "manifest.json",
        ] {
            assert!(files_a.contains_key(expected), "missing {}", expected);
        }

        // config/network: 3 uplinks with ordered metrics + tailscale interface
        let net = as_str(&files_a, "config/network");
        assert!(net.contains("config interface 'wan'"));
        assert!(net.contains("option metric '20'"));
        assert!(net.contains("config interface 'wwan'"));
        assert!(net.contains("option metric '30'"));
        assert!(net.contains("config interface 'usbwan'"));
        assert!(net.contains("option proto 'modemmanager'"));
        assert!(net.contains("option iptype 'ipv4v6'"));
        assert!(net.contains("option mtu '1280'"));
        assert!(net.contains("option metric '40'"));
        assert!(net.contains("config interface 'tailscale'"));
        assert!(net.contains("option device 'tailscale0'"));

        // bootstrap/config/network must not carry tailscale interface
        assert!(!as_str(&files_a, "bootstrap/config/network").contains("'tailscale'"));

        // config/wireless: STA vif on 5g radio (radio1)
        let wifi = as_str(&files_a, "config/wireless");
        assert!(wifi.contains("config wifi-iface 'sta_wwan'"));
        assert!(wifi.contains("option device 'radio1'"));
        assert!(wifi.contains("option mode 'sta'"));
        assert!(wifi.contains("option network 'wwan'"));
        assert!(wifi.contains("option ssid 'upstream-wifi'"));

        // gateway/mwan3: ordered failover + Tailscale bypass
        let mwan3 = as_str(&files_a, "gateway/mwan3");
        assert!(mwan3.contains("config policy 'failover_v4'"));
        assert!(mwan3.contains("config policy 'failover_v6'"));
        let pos_wan = mwan3.find("list use_member 'wan_m'").unwrap();
        let pos_wwan = mwan3.find("list use_member 'wwan_m'").unwrap();
        let pos_usb = mwan3.find("list use_member 'usbwan_m'").unwrap();
        assert!(pos_wan < pos_wwan && pos_wwan < pos_usb);
        assert!(mwan3.contains("config rule 'ts_bypass_udp'"));
        assert!(mwan3.contains("config rule 'ts_bypass_tcp'"));
        assert!(mwan3.contains("option dest_ip '100.64.0.0/10'"));
        assert!(mwan3.contains("config rule 'ts_bypass_v6_udp'"));
        assert!(mwan3.contains("config rule 'ts_bypass_v6_tcp'"));
        assert!(mwan3.contains("option dest_ip 'fd7a:115c:a1e0::/48'"));
        let udp_v4_block = mwan3
            .split("config rule 'ts_bypass_udp'")
            .nth(1)
            .unwrap()
            .split("config rule ")
            .next()
            .unwrap();
        assert!(udp_v4_block.contains("option family 'ipv4'"));
        assert!(udp_v4_block.contains("option use_policy 'default'"));
        let tcp_v4_block = mwan3
            .split("config rule 'ts_bypass_tcp'")
            .nth(1)
            .unwrap()
            .split("config rule ")
            .next()
            .unwrap();
        assert!(tcp_v4_block.contains("option family 'ipv4'"));
        assert!(tcp_v4_block.contains("option use_policy 'default'"));
        let udp_v6_block = mwan3
            .split("config rule 'ts_bypass_v6_udp'")
            .nth(1)
            .unwrap()
            .split("config rule ")
            .next()
            .unwrap();
        assert!(udp_v6_block.contains("option family 'ipv6'"));
        assert!(udp_v6_block.contains("option dest_ip 'fd7a:115c:a1e0::/48'"));
        assert!(udp_v6_block.contains("option proto 'udp'"));
        assert!(udp_v6_block.contains("option use_policy 'default'"));
        let tcp_v6_block = mwan3
            .split("config rule 'ts_bypass_v6_tcp'")
            .nth(1)
            .unwrap()
            .split("config rule ")
            .next()
            .unwrap();
        assert!(tcp_v6_block.contains("option family 'ipv6'"));
        assert!(tcp_v6_block.contains("option dest_ip 'fd7a:115c:a1e0::/48'"));
        assert!(tcp_v6_block.contains("option proto 'tcp'"));
        assert!(tcp_v6_block.contains("option use_policy 'default'"));

        // gateway/sqm: CAKE on wwan0
        let sqm = as_str(&files_a, "gateway/sqm");
        assert!(sqm.contains("config queue 'usbwan'"));
        assert!(sqm.contains("option interface 'wwan0'"));
        assert!(sqm.contains("option download '150000'"));
        assert!(sqm.contains("option upload '35000'"));
        assert!(sqm.contains("option qdisc 'cake'"));
        assert!(sqm.contains("option script 'layer_cake.qos'"));
        assert!(sqm.contains("option overhead '40'"));

        // gateway/firewall: wan networks, tailscale zone, leak prevention before portal/private rules
        let fw = as_str(&files_a, "gateway/firewall");
        assert!(fw.contains("list network 'wan'"));
        assert!(fw.contains("list network 'wan6'"));
        assert!(fw.contains("list network 'wwan'"));
        assert!(fw.contains("list network 'wwan6'"));
        assert!(fw.contains("list network 'usbwan'"));
        assert!(fw.contains("list network 'usbwan_6'"));
        assert!(fw.contains("option name 'tailscale'"));
        assert!(fw.contains("option masq6 '1'"));
        assert!(fw.contains("option dest 'tailscale'"));
        assert!(fw.contains("option src 'tailscale'"));

        let pos_leak_v4 = fw.find("Reject-LAN-to-sites-via-upstream-lan-v4").unwrap();
        let pos_leak_v6 = fw.find("Reject-LAN-to-sites-via-upstream-lan-v6").unwrap();
        let pos_portal_v4 = fw.find("Allow-LAN-to-upstream-portal-lan-v4").unwrap();
        let pos_private_v4 = fw.find("Reject-LAN-to-upstream-private-lan-v4").unwrap();
        assert!(pos_leak_v4 < pos_portal_v4);
        assert!(pos_leak_v6 < pos_portal_v4);
        assert!(pos_portal_v4 < pos_private_v4);
        assert!(fw.contains("list dest_ip '10.42.0.0/16'"));
        assert!(fw.contains("list dest_ip 'fd12:3456:789a::/48'"));
        assert!(fw.contains("option dest_port '80 443'"));
        assert!(fw.contains("list dest_ip '192.168.0.0/16'"));
        assert!(fw.contains("list dest_ip 'fc00::/7'"));

        // gateway/tailscale.json
        let ts_json: serde_json::Value =
            serde_json::from_slice(files_a.get("gateway/tailscale.json").unwrap()).unwrap();
        let routes = ts_json["advertise_routes"].as_array().unwrap();
        assert_eq!(routes.len(), 2);
        assert_eq!(
            routes[0].as_str().unwrap(),
            ula_prefix("travel-site").to_string()
        );
        assert_eq!(routes[1].as_str().unwrap(), "10.77.0.0/24");
        assert_eq!(ts_json["ssh"], true);
        assert_eq!(ts_json["accept_routes"], true);
        assert_eq!(ts_json["policy_rule_pref"], 500);
        assert_eq!(ts_json["bypass_fwmark"], "0x80000/0xff0000");
        assert!(ts_json.get("auth_key").is_none());

        // gateway/dhcp: split-DNS + DoH forwarding
        let dhcp = as_str(&files_a, "gateway/dhcp");
        assert!(dhcp.contains("list server '/example.ts.net/100.100.100.100'"));
        assert!(dhcp.contains("list server '/home/10.42.0.1'"));
        assert!(dhcp.contains("option noresolv '1'"));
        assert!(dhcp.contains("list server '127.0.0.1#5053'"));
        assert!(dhcp.contains("list server '127.0.0.1#5054'"));

        // gateway/https-dns-proxy
        let hdp = as_str(&files_a, "gateway/https-dns-proxy");
        assert!(hdp.contains("option force_dns '1'"));
        assert!(hdp.contains("list force_dns_port '53'"));
        assert!(hdp.contains("list force_dns_port '853'"));
        assert!(hdp.contains("option resolver_url 'https://dns.quad9.net/dns-query'"));
        assert!(hdp.contains("option listen_port '5053'"));
        assert!(hdp.contains("option resolver_url 'https://cloudflare-dns.com/dns-query'"));
        assert!(hdp.contains("option listen_port '5054'"));

        // manifest hashes all new files
        let manifest = as_str(&files_a, "manifest.json");
        for path in [
            "gateway/mwan3",
            "gateway/sqm",
            "gateway/tailscale.json",
            "gateway/https-dns-proxy",
        ] {
            assert!(manifest.contains(path), "manifest missing {}", path);
        }
    }

    #[test]
    fn test_pppoe_single_uplink_render() {
        let mut it = test_intent();
        it.wires[0].wan_port.clear();
        it.wires[0].uplinks = vec![Uplink {
            name: "wan".to_string(),
            kind: UplinkKind::Pppoe,
            device: "eth0".to_string(),
            username: "user@isp.example".to_string(),
            password: "isp-password".to_string(),
            mtu: Some(1492),
            ..Default::default()
        }];

        let files = render(&it, &it.wires[0], &test_device(), 2).unwrap();
        assert!(
            !files.contains_key("gateway/mwan3"),
            "single uplink should not emit mwan3"
        );
        let net = as_str(&files, "config/network");
        assert!(net.contains("option proto 'pppoe'"));
        assert!(net.contains("option username 'user@isp.example'"));
        assert!(net.contains("option password 'isp-password'"));
        assert!(net.contains("option mtu '1492'"));
        assert!(net.contains("option reqprefix '56'"));
    }

    #[test]
    fn test_wifi_sta_open_bssid_and_captive_portal_render() {
        let mut it = test_intent();
        it.site.dns = Some(DnsConfig {
            doh_upstreams: vec!["https://dns.quad9.net/dns-query".to_string()],
            force_intercept: false,
        });
        it.wires[0].wan_port.clear();
        it.wires[0].uplinks = vec![Uplink {
            name: "wwan".to_string(),
            kind: UplinkKind::WifiSta,
            device: "5g".to_string(),
            untrusted: true,
            ssid: "Hotel Guest".to_string(),
            bssid: Some("AA:BB:CC:DD:EE:FF".to_string()),
            security: "none".to_string(),
            captive_portal: false,
            ..Default::default()
        }];

        // captive_portal = false: open STA without key, BSSID present, strict firewall, noresolv kept.
        let files_off = render(&it, &it.wires[0], &test_device(), 1).unwrap();
        let wifi = as_str(&files_off, "config/wireless");
        let sta_block = wifi.split("config wifi-iface 'sta_wwan'").nth(1).unwrap();
        assert!(sta_block.contains("option encryption 'none'"));
        assert!(!sta_block.contains("option key"));
        assert!(sta_block.contains("option bssid 'AA:BB:CC:DD:EE:FF'"));

        let fw_off = as_str(&files_off, "gateway/firewall");
        assert!(!fw_off.contains("Allow-LAN-to-captive-portal-"));
        assert!(fw_off.contains("Allow-LAN-to-upstream-portal-office-v4"));
        assert!(fw_off.contains("Reject-LAN-to-upstream-private-office-v4"));

        let dhcp_off = as_str(&files_off, "gateway/dhcp");
        assert!(dhcp_off.contains("option noresolv '1'"));

        // captive_portal = true: allow rule emitted before reject rules, noresolv omitted.
        it.wires[0].uplinks[0].captive_portal = true;
        let files_on = render(&it, &it.wires[0], &test_device(), 2).unwrap();

        let fw_on = as_str(&files_on, "gateway/firewall");
        for zone in ["guest", "office"] {
            let allow_name = format!("Allow-LAN-to-captive-portal-{zone}-v4");
            let reject_name = format!("Reject-LAN-to-upstream-private-{zone}-v4");
            let pos_allow = fw_on.find(&allow_name).unwrap();
            let pos_reject = fw_on.find(&reject_name).unwrap();
            assert!(
                pos_allow < pos_reject,
                "{allow_name} must precede {reject_name}"
            );
            let rule_slice = &fw_on[pos_allow..pos_reject];
            assert!(rule_slice.contains("option proto 'tcp udp'"));
            assert!(rule_slice.contains("option dest_port '53 80 443'"));
            assert!(rule_slice.contains("list dest_ip '10.0.0.0/8'"));
            assert!(rule_slice.contains("list dest_ip '172.16.0.0/12'"));
            assert!(rule_slice.contains("list dest_ip '192.168.0.0/16'"));
            assert!(rule_slice.contains("list dest_ip '100.64.0.0/10'"));
            assert!(rule_slice.contains("list dest_ip '169.254.0.0/16'"));
        }

        let dhcp_on = as_str(&files_on, "gateway/dhcp");
        assert!(
            !dhcp_on.contains("option noresolv '1'"),
            "captive_portal must omit noresolv '1'"
        );
        assert!(dhcp_on.contains("list server '127.0.0.1#5053'"));
    }

    #[test]
    fn test_tailscale_auth_key_render() {
        let mut it = test_intent();
        it.tailscale = Some(TailscaleConfig {
            auth_key: None,
            ..Default::default()
        });
        let files_none = render(&it, &it.wires[0], &test_device(), 1).unwrap();
        let ts_none: serde_json::Value =
            serde_json::from_slice(files_none.get("gateway/tailscale.json").unwrap()).unwrap();
        assert!(ts_none.get("auth_key").is_none());

        it.tailscale = Some(TailscaleConfig {
            auth_key: Some("tskey-auth-render-123".to_string()),
            ..Default::default()
        });
        let files_some = render(&it, &it.wires[0], &test_device(), 2).unwrap();
        let ts_some: serde_json::Value =
            serde_json::from_slice(files_some.get("gateway/tailscale.json").unwrap()).unwrap();
        assert_eq!(
            ts_some.get("auth_key").and_then(serde_json::Value::as_str),
            Some("tskey-auth-render-123")
        );
    }

    #[test]
    fn test_cellular_apn_and_mtu_render() {
        let mut it = test_intent();
        it.wires[0].wan_port.clear();
        it.wires[0].uplinks = vec![Uplink {
            name: "usbwan".to_string(),
            kind: UplinkKind::Cellular,
            device: "/sys/devices/platform/usb0/1-1".to_string(),
            ..Default::default()
        }];
        let files_default = render(&it, &it.wires[0], &test_device(), 1).unwrap();
        let net_default = as_str(&files_default, "config/network");
        let cell_default = net_default
            .split("config interface 'usbwan'")
            .nth(1)
            .unwrap();
        assert!(!cell_default.contains("option apn"));
        assert!(cell_default.contains("option mtu '1280'"));

        it.wires[0].uplinks[0].apn = Some("internet.carrier.example".to_string());
        it.wires[0].uplinks[0].mtu = Some(1420);
        let files_custom = render(&it, &it.wires[0], &test_device(), 2).unwrap();
        let net_custom = as_str(&files_custom, "config/network");
        let cell_custom = net_custom
            .split("config interface 'usbwan'")
            .nth(1)
            .unwrap();
        assert!(cell_custom.contains("option apn 'internet.carrier.example'"));
        assert!(cell_custom.contains("option mtu '1420'"));
    }

    #[test]
    fn test_sole_gateway_and_multi_wire_sites() {
        // Single-wire site with uplinks (no wan_port) is a sole gateway.
        let mut single_uplink = test_intent();
        single_uplink.wires[0].wan_port.clear();
        single_uplink.wires[0].uplinks = vec![Uplink {
            name: "wan".to_string(),
            kind: UplinkKind::Ethernet,
            device: "eth0".to_string(),
            ..Default::default()
        }];
        assert!(is_sole_gateway(&single_uplink, &single_uplink.wires[0]));
        let files = render(&single_uplink, &single_uplink.wires[0], &test_device(), 1).unwrap();
        assert_eq!(as_str(&files, "gateway/active"), "1\n");
        assert!(!as_str(&files, "config/network").contains("option auto '0'"));
        assert!(as_str(&files, "bootstrap/config/network").contains("option auto '0'"));

        // Single-wire AP without WAN or uplinks is not a gateway.
        let mut ap_only = test_intent();
        ap_only.wires[0].wan_port.clear();
        assert!(!is_sole_gateway(&ap_only, &ap_only.wires[0]));
        let ap_files = render(&ap_only, &ap_only.wires[0], &test_device(), 1).unwrap();
        assert!(!ap_files.contains_key("gateway/active"));

        // Multi-wire site with two gateways keeps option auto '0' and omits gateway/active.
        let mut multi_gw = test_intent();
        multi_gw.wires.push(Wire {
            wire_id: "b1b2c3d4e5f6".to_string(),
            pubkey: "k2".to_string(),
            name: "backup-gw".to_string(),
            wan_port: "eth0".to_string(),
            ..Default::default()
        });
        assert!(!is_sole_gateway(&multi_gw, &multi_gw.wires[0]));
        let mgw_files = render(&multi_gw, &multi_gw.wires[0], &test_device(), 1).unwrap();
        assert!(!mgw_files.contains_key("gateway/active"));
        assert!(as_str(&mgw_files, "config/network").contains("option auto '0'"));

        // Multi-wire site with 1 gateway + 1 AP still uses fabric promotion.
        let mut gw_plus_ap = test_intent();
        gw_plus_ap.wires.push(Wire {
            wire_id: "c1c2c3d4e5f6".to_string(),
            pubkey: "k3".to_string(),
            name: "ap-living".to_string(),
            ..Default::default()
        });
        assert!(!is_sole_gateway(&gw_plus_ap, &gw_plus_ap.wires[0]));
        let mixed_files = render(&gw_plus_ap, &gw_plus_ap.wires[0], &test_device(), 1).unwrap();
        assert!(!mixed_files.contains_key("gateway/active"));
        assert!(as_str(&mixed_files, "config/network").contains("option auto '0'"));
    }

    #[test]
    fn test_device_legacy_json_compatibility() {
        let dev: Device = serde_json::from_str(
            r#"{"radios":[{"name":"radio0","path":"platform/soc/wmac","band":"2g"}]}"#,
        )
        .unwrap();
        assert!(dev.board.is_empty());
        assert!(dev.ports.is_empty());
        assert_eq!(dev.radios.len(), 1);
        assert!(!dev.degraded);
        assert_eq!(dev.memtotal_kb, None);

        let low_ram: Device = serde_json::from_str(
            r#"{"board":"tiny","ports":[],"radios":[],"memtotal_kb":32768,"degraded":true}"#,
        )
        .unwrap();
        assert_eq!(low_ram.memtotal_kb, Some(32_768));
        assert!(low_ram.degraded);
    }

    #[test]
    fn test_fabric_stp_priority_and_headwire_vlans() {
        let mut it = test_intent();
        it.wires.push(Wire {
            wire_id: "b1b2c3d4e5f6".to_string(),
            pubkey: "k2".to_string(),
            name: "leaf-ap".to_string(),
            wan_port: String::new(),
            uplinks: vec![],
            meshing: None,
            ports: BTreeMap::new(),
        });

        // Gateway WIRE gets stp=1, priority=4096, and sorted list vlan in config/headwire.
        let gw_files = render(&it, &it.wires[0], &test_device(), 5).unwrap();
        let gw_net = as_str(&gw_files, "config/network");
        assert!(
            gw_net.contains("option stp '1'"),
            "br-fabric missing option stp '1'"
        );
        assert!(
            gw_net.contains("option priority '4096'"),
            "gateway br-fabric missing priority 4096"
        );
        let gw_hw = as_str(&gw_files, "config/headwire");
        let pos_v10 = gw_hw
            .find("list vlan '10'")
            .expect("missing list vlan '10' in config/headwire");
        let pos_v20 = gw_hw
            .find("list vlan '20'")
            .expect("missing list vlan '20' in config/headwire");
        let pos_port = gw_hw
            .find("config port")
            .expect("missing config port in config/headwire");
        assert!(
            pos_v10 < pos_v20 && pos_v20 < pos_port,
            "list vlan entries must be sorted inside config headwire 'main' before config port"
        );
        assert!(
            !as_str(&gw_files, "bootstrap/config/headwire").contains("list vlan"),
            "bootstrap/config/headwire should not emit list vlan"
        );

        // Leaf WIRE gets stp=1 and priority=32768.
        let leaf_files = render(&it, &it.wires[1], &test_device(), 5).unwrap();
        let leaf_net = as_str(&leaf_files, "config/network");
        assert!(
            leaf_net.contains("option stp '1'"),
            "leaf br-fabric missing option stp '1'"
        );
        assert!(
            leaf_net.contains("option priority '32768'"),
            "leaf br-fabric missing priority 32768"
        );
        assert!(
            !leaf_net.contains("option priority '4096'"),
            "leaf br-fabric must not get gateway priority"
        );
    }

    #[test]
    fn test_render_with_context_rf_roaming_usteer_and_isolation() {
        let wa = "010203040501";
        let wb = "010203040502";
        let wc = "010203040503"; // degraded
        let mut it = test_intent();
        it.site.meshing = true;
        it.wires = vec![
            Wire {
                wire_id: wa.to_string(),
                pubkey: "k1".to_string(),
                name: "ap-a".to_string(),
                uplinks: vec![Uplink {
                    name: "wwan".to_string(),
                    kind: UplinkKind::WifiSta,
                    device: "5g".to_string(),
                    ssid: "UpstreamHotel".to_string(),
                    security: "psk2".to_string(),
                    passphrase: "hotel-password".to_string(),
                    ..Default::default()
                }],
                ..Default::default()
            },
            Wire {
                wire_id: wb.to_string(),
                pubkey: "k2".to_string(),
                name: "ap-b".to_string(),
                meshing: Some(false),
                ..Default::default()
            },
            Wire {
                wire_id: wc.to_string(),
                pubkey: "k3".to_string(),
                name: "ap-c".to_string(),
                ..Default::default()
            },
        ];

        let dev_normal = test_device();
        let mut dev_degraded = test_device();
        dev_degraded.degraded = true;
        dev_degraded.memtotal_kb = Some(32_768);

        let mut devices = BTreeMap::new();
        devices.insert(wa.to_string(), dev_normal.clone());
        devices.insert(wb.to_string(), dev_normal.clone());
        devices.insert(wc.to_string(), dev_degraded.clone());

        let rf_plan = crate::rf::plan(&it, &devices, &[], None, true);
        let master = [0x5au8; 32];
        let roaming = crate::rf::generate_site_roaming(&it, &devices, Some(&rf_plan), &master);

        let ctx_a = RenderContext {
            rf_plan: Some(&rf_plan),
            roaming: roaming.wires.get(wa),
        };
        let files_a1 = render_with_context(&it, &it.wires[0], &dev_normal, 9, ctx_a).unwrap();
        let files_a2 = render_with_context(&it, &it.wires[0], &dev_normal, 9, ctx_a).unwrap();
        assert_eq!(
            files_a1, files_a2,
            "RF/roaming render must be deterministic"
        );

        // Planned channel, htmode, and txpower appear on wifi-device sections.
        let wireless_a = as_str(&files_a1, "config/wireless");
        let assign_a0 = &rf_plan.assignments[wa]["radio0"];
        let assign_a1 = &rf_plan.assignments[wa]["radio1"];
        assert!(wireless_a.contains(&format!("option channel '{}'", assign_a0.channel)));
        assert!(wireless_a.contains(&format!("option htmode '{}'", assign_a0.htmode)));
        assert!(wireless_a.contains(&format!("option txpower '{}'", assign_a0.txpower_dbm)));
        assert!(wireless_a.contains(&format!("option channel '{}'", assign_a1.channel)));
        assert!(wireless_a.contains(&format!("option htmode '{}'", assign_a1.htmode)));
        assert!(wireless_a.contains(&format!("option txpower '{}'", assign_a1.txpower_dbm)));
        assert!(!wireless_a.contains("option channel 'auto'"));

        // 802.11r/k/v options appear on client wifi-iface sections.
        let bss_a = &roaming.wires[wa].bss["radio1"]["Example"];
        assert!(wireless_a.contains(&format!("option macaddr '{}'", bss_a.macaddr)));
        assert!(wireless_a.contains("option ieee80211r '1'"));
        assert!(wireless_a.contains(&format!(
            "option mobility_domain '{}'",
            bss_a.mobility_domain
        )));
        assert!(wireless_a.contains("option ft_psk_generate_local '0'"));
        assert!(wireless_a.contains("option ft_over_ds '0'"));
        assert!(wireless_a.contains("option reassociation_deadline '20000'"));
        assert!(wireless_a.contains(&format!("option nasid '{}'", wa)));
        assert!(wireless_a.contains(&format!("option wpa_key_mgmt '{}'", bss_a.wpa_key_mgmt)));
        for entry in &bss_a.r0kh {
            assert!(wireless_a.contains(&format!("list r0kh '{}'", entry)));
        }
        for entry in &bss_a.r1kh {
            assert!(wireless_a.contains(&format!("list r1kh '{}'", entry)));
        }
        assert!(wireless_a.contains("option ieee80211k '1'"));
        assert!(wireless_a.contains("option rrm_neighbor_report '1'"));
        assert!(wireless_a.contains("option rrm_beacon_report '1'"));
        for entry in &bss_a.rrm_neighbors {
            assert!(wireless_a.contains(&format!("list rrm_neighbor '{}'", entry)));
        }
        assert!(wireless_a.contains("option ieee80211v '1'"));
        assert!(wireless_a.contains("option bss_transition '1'"));

        // wifi_sta uplink must not receive macaddr or 802.11r/k/v roaming options.
        let sta_block = wireless_a
            .split("config wifi-iface 'sta_wwan'")
            .nth(1)
            .unwrap();
        for forbidden in [
            "macaddr",
            "ieee80211r",
            "mobility_domain",
            "ft_psk_generate_local",
            "ft_over_ds",
            "reassociation_deadline",
            "nasid",
            "wpa_key_mgmt",
            "r0kh",
            "r1kh",
            "ieee80211k",
            "rrm_neighbor",
            "rrm_beacon_report",
            "ieee80211v",
            "bss_transition",
        ] {
            assert!(
                !sta_block.contains(forbidden),
                "wifi_sta leaked roaming option {forbidden}: {sta_block}"
            );
        }

        // Bootstrap config stays clean with channel 'auto' and no roaming/backhaul_channel.
        let boot_wifi = as_str(&files_a1, "bootstrap/config/wireless");
        assert!(boot_wifi.contains("option channel 'auto'"));
        assert!(!boot_wifi.contains("option htmode"));
        assert!(!boot_wifi.contains("option txpower"));
        assert!(!boot_wifi.contains("wifi-iface"));
        assert!(!boot_wifi.contains("ieee80211r"));
        let boot_hw = as_str(&files_a1, "bootstrap/config/headwire");
        assert!(!boot_hw.contains("backhaul_channel"));
        assert!(!files_a1.contains_key("bootstrap/config/usteer"));

        // backhaul_channel emitted iff meshing is enabled for the WIRE.
        let bh_ch = rf_plan.backhaul_channel.expect("backhaul channel planned");
        let hw_a = as_str(&files_a1, "config/headwire");
        assert!(hw_a.contains(&format!("option backhaul_channel '{}'", bh_ch)));

        // config/usteer emitted on normal WIRE with sorted peers (excluding degraded WIRE C),
        // and hashed in manifest.json.
        let usteer_a = as_str(&files_a1, "config/usteer");
        let ip_b = mgmt_addr(&it.site.site_id, it.site.mgmt_vlan, wb)
            .unwrap()
            .to_string();
        let ip_c = mgmt_addr(&it.site.site_id, it.site.mgmt_vlan, wc)
            .unwrap()
            .to_string();
        assert!(usteer_a.contains("option network 'mgmt'"));
        assert!(usteer_a.contains("option syslog '1'"));
        assert!(usteer_a.contains("option local_mode '0'"));
        assert!(usteer_a.contains("option ipv6 '1'"));
        assert!(usteer_a.contains("option band_steering_interval '120000'"));
        assert!(usteer_a.contains("option band_steering_min_snr '-60'"));
        assert!(usteer_a.contains("option roam_scan_snr '-65'"));
        assert!(usteer_a.contains("option roam_trigger_snr '-70'"));
        assert!(usteer_a.contains("option roam_scan_interval '10000'"));
        assert!(usteer_a.contains("option min_snr '-80'"));
        assert!(usteer_a.contains("option signal_diff_threshold '10'"));
        assert!(usteer_a.contains("option assoc_steering '1'"));
        assert!(usteer_a.contains("list ssid_list 'Example'"));
        assert!(usteer_a.contains("list ssid_list 'Example Guest'"));
        assert!(usteer_a.contains(&format!("list peer_addr '{}'", ip_b)));
        assert!(!usteer_a.contains(&ip_c));
        assert!(as_str(&files_a1, "manifest.json").contains(r#""config/usteer""#));

        // Symmetric pairwise r0kh/r1kh across WIRE A and WIRE B.
        let ctx_b = RenderContext {
            rf_plan: Some(&rf_plan),
            roaming: roaming.wires.get(wb),
        };
        let files_b = render_with_context(&it, &it.wires[1], &dev_normal, 9, ctx_b).unwrap();
        let wireless_b = as_str(&files_b, "config/wireless");
        let bss_b = &roaming.wires[wb].bss["radio1"]["Example"];
        let k_ab = crate::rf::pairwise_ft_key(&master, &it.site.site_id, "Example", wa, wb);
        assert!(wireless_b.contains(&format!("list r0kh '{},{},{}'", bss_a.macaddr, wa, k_ab)));
        assert!(wireless_a.contains(&format!(
            "list r1kh '{},{},{}'",
            bss_b.macaddr, bss_b.macaddr, k_ab
        )));
        // WIRE B has meshing=false override, so no backhaul_channel.
        assert!(!as_str(&files_b, "config/headwire").contains("backhaul_channel"));

        // Degraded WIRE C omits config/usteer (and manifest.json does not reference it).
        let ctx_c = RenderContext {
            rf_plan: Some(&rf_plan),
            roaming: roaming.wires.get(wc),
        };
        let files_c = render_with_context(&it, &it.wires[2], &dev_degraded, 9, ctx_c).unwrap();
        assert!(!files_c.contains_key("config/usteer"));
        assert!(!as_str(&files_c, "manifest.json").contains("config/usteer"));
        assert!(as_str(&files_c, "config/wireless").contains("option ieee80211r '1'"));
    }

    #[test]
    fn test_render_open_enterprise_radius_and_txpower_overrides() {
        let mut it = test_intent();
        it.ssids = vec![
            Ssid {
                name: "OpenGuest".to_string(),
                vlan: 20,
                security: "none".to_string(),
                bands: vec!["2g".to_string()],
                txpower: Some("low".to_string()),
                ..Default::default()
            },
            Ssid {
                name: "Corp8021X".to_string(),
                vlan: 10,
                security: "wpa3".to_string(),
                radius_server: Some("192.0.2.50".to_string()),
                radius_port: None, // defaults to 1812
                radius_secret: Some("rad'secret".to_string()),
                bands: vec!["5g".to_string()],
                txpower: Some("medium".to_string()),
                ..Default::default()
            },
            Ssid {
                name: "CorpLegacy".to_string(),
                vlan: 10,
                security: "wpa2".to_string(),
                radius_server: Some("radius.example".to_string()),
                radius_port: Some(1813),
                radius_secret: Some("other-secret".to_string()),
                bands: vec!["6g".to_string()],
                txpower: Some("high".to_string()),
                ..Default::default()
            },
        ];

        let mut dev = test_device();
        dev.radios.push(Radio {
            name: "radio2".to_string(),
            path: "platform/soc/wifi@2".to_string(),
            band: "6g".to_string(),
        });

        let master = [0x33u8; 32];
        let mut devices = BTreeMap::new();
        devices.insert(it.wires[0].wire_id.clone(), dev.clone());
        let rf_plan = crate::rf::plan(&it, &devices, &[], None, true);
        let roaming = crate::rf::generate_site_roaming(&it, &devices, Some(&rf_plan), &master);
        let ctx = RenderContext {
            rf_plan: Some(&rf_plan),
            roaming: roaming.wires.get(&it.wires[0].wire_id),
        };
        let files = render_with_context(&it, &it.wires[0], &dev, 4, ctx).unwrap();
        let wifi = as_str(&files, "config/wireless");

        // TX power presets override RF planner defaults per band.
        let radio0 = wifi
            .split("config wifi-device 'radio0'")
            .nth(1)
            .unwrap()
            .split("config wifi-device")
            .next()
            .unwrap();
        let radio1 = wifi
            .split("config wifi-device 'radio1'")
            .nth(1)
            .unwrap()
            .split("config wifi-device")
            .next()
            .unwrap();
        let radio2 = wifi
            .split("config wifi-device 'radio2'")
            .nth(1)
            .unwrap()
            .split("config wifi-iface")
            .next()
            .unwrap();
        assert_eq!(radio0.matches("option txpower").count(), 1);
        assert!(radio0.contains("option txpower '10'"));
        assert_eq!(radio1.matches("option txpower").count(), 1);
        assert!(radio1.contains("option txpower '17'"));
        assert_eq!(radio2.matches("option txpower").count(), 1);
        assert!(radio2.contains("option txpower '20'"));

        // Open SSID omits key, RADIUS options, and 802.11r FT options.
        let open_blk = wifi
            .split("option ssid 'OpenGuest'")
            .nth(1)
            .unwrap()
            .split("config wifi-iface")
            .next()
            .unwrap();
        assert!(open_blk.contains("option encryption 'none'"));
        assert!(!open_blk.contains("option key"));
        assert!(!open_blk.contains("auth_server"));
        assert!(!open_blk.contains("ieee80211r"));

        // Enterprise WPA3 renders default auth_port 1812, server, escaped secret, and FT-EAP-SHA384.
        let ent3_blk = wifi
            .split("option ssid 'Corp8021X'")
            .nth(1)
            .unwrap()
            .split("config wifi-iface")
            .next()
            .unwrap();
        assert!(ent3_blk.contains("option encryption 'wpa3'"));
        assert!(!ent3_blk.contains("option key"));
        assert!(ent3_blk.contains("option auth_server '192.0.2.50'"));
        assert!(ent3_blk.contains("option auth_port '1812'"));
        assert!(ent3_blk.contains(r"option auth_secret 'rad'\''secret'"));
        assert!(ent3_blk.contains("option wpa_key_mgmt 'FT-EAP-SHA384 WPA-EAP-SHA256'"));

        // Enterprise WPA2 renders explicit auth_port 1813.
        let ent2_blk = wifi
            .split("option ssid 'CorpLegacy'")
            .nth(1)
            .unwrap()
            .split("config wifi-iface")
            .next()
            .unwrap();
        assert!(ent2_blk.contains("option encryption 'wpa2'"));
        assert!(ent2_blk.contains("option auth_server 'radius.example'"));
        assert!(ent2_blk.contains("option auth_port '1813'"));
        assert!(ent2_blk.contains("option auth_secret 'other-secret'"));
        assert!(ent2_blk.contains("option wpa_key_mgmt 'FT-EAP WPA-EAP'"));

        // Expert txpower_dbm takes precedence over preset even without an RF plan.
        it.ssids[0].txpower = Some("high".to_string());
        it.ssids[0].txpower_dbm = Some(12);
        it.ssids[1].txpower = Some("auto".to_string());
        it.ssids[1].txpower_dbm = None;
        it.ssids[2].txpower = None;
        it.ssids[2].txpower_dbm = None;
        let files_expert = render(&it, &it.wires[0], &dev, 5).unwrap();
        let wifi_expert = as_str(&files_expert, "config/wireless");
        let r0_exp = wifi_expert
            .split("config wifi-device 'radio0'")
            .nth(1)
            .unwrap()
            .split("config wifi-device")
            .next()
            .unwrap();
        let r1_exp = wifi_expert
            .split("config wifi-device 'radio1'")
            .nth(1)
            .unwrap()
            .split("config wifi-device")
            .next()
            .unwrap();
        assert!(r0_exp.contains("option channel 'auto'"));
        assert!(r0_exp.contains("option txpower '12'"));
        assert!(!r1_exp.contains("option txpower"));
    }

    #[test]
    fn test_render_main_iot_guest_policies_and_mdns() {
        let mut ports = BTreeMap::new();
        ports.insert("lan1".to_string(), "iot".to_string());
        ports.insert("lan2".to_string(), "guest".to_string());
        let it = Intent {
            site: Site {
                site_id: "home-site".to_string(),
                name: "Home".to_string(),
                domain: "lan".to_string(),
                country: "US".to_string(),
                mgmt_vlan: 99,
                ..Default::default()
            },
            vlans: vec![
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
            ],
            zones: vec![
                Zone {
                    name: "main".to_string(),
                    vlans: vec![10],
                    internet: true,
                    kind: "main".to_string(),
                    ..Default::default()
                },
                Zone {
                    name: "iot".to_string(),
                    vlans: vec![30],
                    internet: false,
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
            ],
            ssids: vec![
                Ssid {
                    name: "MainWiFi".to_string(),
                    vlan: 10,
                    kind: "main".to_string(),
                    security: "sae-mixed".to_string(),
                    passphrase: "main-password".to_string(),
                    bands: vec!["5g".to_string()],
                    ..Default::default()
                },
                Ssid {
                    name: "IoTWiFi".to_string(),
                    vlan: 30,
                    kind: "iot".to_string(),
                    security: "psk2".to_string(),
                    passphrase: "iot-password".to_string(),
                    bands: vec!["2g".to_string()],
                    ..Default::default()
                },
                Ssid {
                    name: "GuestWiFi".to_string(),
                    vlan: 40,
                    kind: "guest".to_string(),
                    security: "none".to_string(),
                    bands: vec!["2g".to_string()],
                    isolate: false, // zone isolate_clients must still emit isolate '1'
                    ..Default::default()
                },
            ],
            port_profiles: vec![
                PortProfile {
                    name: "iot".to_string(),
                    pvid: 30,
                    isolated: false,
                },
                PortProfile {
                    name: "guest".to_string(),
                    pvid: 40,
                    isolated: true,
                },
            ],
            wires: vec![Wire {
                wire_id: "a1b2c3d4e5f6".to_string(),
                pubkey: "k1".to_string(),
                name: "gw".to_string(),
                wan_port: "eth1".to_string(),
                ports,
                ..Default::default()
            }],
            tailscale: None,
        };

        let files = render(&it, &it.wires[0], &test_device(), 12).unwrap();
        let fw = as_str(&files, "gateway/firewall");

        // Main -> IoT stateful forwarding present, IoT -> Main absent.
        assert!(fw.contains("option src 'main'\n\toption dest 'iot'"));
        assert!(!fw.contains("option src 'iot'\n\toption dest 'main'"));

        // IoT local-only omits IoT -> wan; Main and Guest retain wan forwarding.
        assert!(fw.contains("option src 'main'\n\toption dest 'wan'"));
        assert!(fw.contains("option src 'guest'\n\toption dest 'wan'"));
        assert!(!fw.contains("option src 'iot'\n\toption dest 'wan'"));

        // Defense-in-depth Guest -> Private v4/v6 rules.
        let g4 = fw
            .split("option name 'Reject-Guest-to-Private-guest-v4'")
            .nth(1)
            .unwrap()
            .split("config rule")
            .next()
            .unwrap();
        assert!(g4.contains("option family 'ipv4'"));
        assert!(g4.contains("option src 'guest'"));
        assert!(g4.contains("option dest '*'"));
        assert!(g4.contains("option proto 'all'"));
        for cidr in [
            "10.0.0.0/8",
            "172.16.0.0/12",
            "192.168.0.0/16",
            "100.64.0.0/10",
            "169.254.0.0/16",
        ] {
            assert!(g4.contains(&format!("list dest_ip '{cidr}'")));
        }
        assert!(g4.contains("option target 'REJECT'"));

        let g6 = fw
            .split("option name 'Reject-Guest-to-Private-guest-v6'")
            .nth(1)
            .unwrap()
            .split("config rule")
            .next()
            .unwrap();
        assert!(g6.contains("option family 'ipv6'"));
        assert!(g6.contains("option src 'guest'"));
        assert!(g6.contains("option dest '*'"));
        assert!(g6.contains("option proto 'all'"));
        assert!(g6.contains("list dest_ip 'fc00::/7'"));
        assert!(g6.contains("list dest_ip 'fe80::/10'"));
        assert!(g6.contains("option target 'REJECT'"));

        // mDNS firewall rules include main & iot, exclude guest.
        assert!(fw.contains("option name 'allow-mdns-main'"));
        assert!(fw.contains("option name 'allow-mdns-iot'"));
        assert!(!fw.contains("allow-mdns-guest"));

        let mdns_iot = fw
            .split("option name 'allow-mdns-iot'")
            .nth(1)
            .unwrap()
            .split("config rule")
            .next()
            .unwrap();
        assert!(mdns_iot.contains("option src 'iot'"));
        assert!(mdns_iot.contains("option proto 'udp'"));
        assert!(mdns_iot.contains("option dest_port '5353'"));
        assert!(mdns_iot.contains("option target 'ACCEPT'"));

        // gateway/avahi-daemon.conf emitted and hashed, strictly excluding guest & wan.
        let avahi = as_str(&files, "gateway/avahi-daemon.conf");
        assert!(avahi.contains("allow-interfaces=br-fabric.10,br-fabric.30\n"));
        assert!(avahi.contains("enable-reflector=yes\n"));
        assert!(!avahi.contains("br-fabric.40"));
        assert!(!avahi.contains("eth1"));
        assert!(as_str(&files, "manifest.json").contains(r#""gateway/avahi-daemon.conf""#));

        // Wi-Fi isolation emitted from zone.isolate_clients even when ssid.isolate is false.
        let wifi = as_str(&files, "config/wireless");
        let guest_wifi = wifi
            .split("option ssid 'GuestWiFi'")
            .nth(1)
            .unwrap()
            .split("config wifi-iface")
            .next()
            .unwrap();
        assert!(guest_wifi.contains("option isolate '1'"));
        let iot_wifi = wifi
            .split("option ssid 'IoTWiFi'")
            .nth(1)
            .unwrap()
            .split("config wifi-iface")
            .next()
            .unwrap();
        assert!(!iot_wifi.contains("option isolate '1'"));

        // Port profile isolated flag emitted for guest, omitted for iot.
        let hw = as_str(&files, "config/headwire");
        let guest_prof = hw
            .split("config profile 'guest'")
            .nth(1)
            .unwrap()
            .split("config profile")
            .next()
            .unwrap();
        assert!(guest_prof.contains("option isolated '1'"));
        let iot_prof = hw
            .split("config profile 'iot'")
            .nth(1)
            .unwrap()
            .split("config profile")
            .next()
            .unwrap();
        assert!(!iot_prof.contains("option isolated"));
    }

    #[test]
    fn uci_sanitization_and_invalid_radio_name_rejected() {
        let mut f = UciFile::new();
        f.section("wifi-device", "bad'name\nwith spaces");
        f.option("ssid", "hello\nworld\r\0'test");
        let rendered = String::from_utf8(f.into_bytes()).unwrap();
        assert_eq!(
            rendered,
            "config wifi-device 'bad_name_with_spaces'\n\toption ssid 'helloworld'\\''test'\n"
        );

        let it = Intent {
            site: crate::intent::Site {
                site_id: "sec-site".to_string(),
                name: "sec".to_string(),
                domain: "lan".to_string(),
                country: "US".to_string(),
                mgmt_vlan: 99,
                ..Default::default()
            },
            wires: vec![Wire {
                wire_id: "a1b2c3d4e5f6".to_string(),
                pubkey: "k1".to_string(),
                wan_port: "eth0".to_string(),
                ..Default::default()
            }],
            ..Default::default()
        };
        for bad_radio in ["radio0\n", "radio'0", "radio 0", "radio.0", ""] {
            let dev = Device {
                radios: vec![Radio {
                    name: bad_radio.to_string(),
                    path: "platform/soc/w0".to_string(),
                    band: "2g".to_string(),
                }],
                ..Default::default()
            };
            assert!(
                render(&it, &it.wires[0], &dev, 1).is_err(),
                "expected invalid radio name {bad_radio:?} to fail render"
            );
        }

        // Control-character injection in intent is refused before rendering.
        let mut bad_it = it.clone();
        bad_it.ssids.push(Ssid {
            name: "Evil\noption disabled '1'".to_string(),
            security: "none".to_string(),
            ..Default::default()
        });
        assert!(render(&bad_it, &bad_it.wires[0], &Device::default(), 1).is_err());
    }

    #[test]
    fn test_add_wire_leaves_backhaul_ap_config_unchanged() {
        let wa = "010203040501";
        let wb = "010203040502";
        let mut it = test_intent();
        it.site.meshing = true;
        it.wires = vec![Wire {
            wire_id: wa.to_string(),
            pubkey: "k1".to_string(),
            name: "ap-a".to_string(),
            wan_port: "eth0".to_string(),
            ..Default::default()
        }];
        let dev = test_device();
        let mut devices = BTreeMap::new();
        devices.insert(wa.to_string(), dev.clone());

        let plan1 = crate::rf::plan(&it, &devices, &[], None, true);
        let bh_ch1 = plan1.backhaul_channel.expect("backhaul channel planned");
        let files1 = render_with_context(
            &it,
            &it.wires[0],
            &dev,
            1,
            RenderContext {
                rf_plan: Some(&plan1),
                roaming: None,
            },
        )
        .unwrap();
        let bh_ssid1 = backhaul_ssid(&it.site.site_id);

        // Add a second WIRE to the site and re-plan without forcing churn.
        it.wires.push(Wire {
            wire_id: wb.to_string(),
            pubkey: "k2".to_string(),
            name: "ap-b".to_string(),
            ..Default::default()
        });
        devices.insert(wb.to_string(), dev.clone());

        let plan2 = crate::rf::plan(&it, &devices, &[], Some(&plan1), false);
        assert_eq!(plan2.backhaul_channel, Some(bh_ch1));
        let files2 = render_with_context(
            &it,
            &it.wires[0],
            &dev,
            2,
            RenderContext {
                rf_plan: Some(&plan2),
                roaming: None,
            },
        )
        .unwrap();
        let bh_ssid2 = backhaul_ssid(&it.site.site_id);

        assert_eq!(bh_ssid1, bh_ssid2);
        // Backhaul AP configuration is O(1) DPP / device-local: config/wireless
        // is byte-identical and config/headwire changes only the generation number.
        assert_eq!(
            as_str(&files1, "config/wireless"),
            as_str(&files2, "config/wireless")
        );
        let hw1_body: Vec<&str> = as_str(&files1, "config/headwire")
            .lines()
            .filter(|l| !l.trim_start().starts_with("option generation "))
            .collect();
        let hw2_body: Vec<&str> = as_str(&files2, "config/headwire")
            .lines()
            .filter(|l| !l.trim_start().starts_with("option generation "))
            .collect();
        assert_eq!(hw1_body, hw2_body);
        assert!(as_str(&files2, "config/headwire")
            .contains(&format!("option backhaul_channel '{bh_ch1}'")));
        assert!(!as_str(&files2, "config/wireless").contains(&bh_ssid2));
    }
}
