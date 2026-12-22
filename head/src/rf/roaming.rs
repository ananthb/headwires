//! Unified 802.11r/k/v + `usteer` roaming generator (§7.2): one generator
//! produces both pairwise `r0kh`/`r1kh` FT key matrices and 802.11k RRM
//! neighbor reports, keeping client-facing roaming state consistent by
//! construction while excluding backhaul (`bh-ap`/`bh-sta`).

use std::collections::{BTreeMap, BTreeSet};

use blake2::{Blake2s256, Digest};
use serde::{Deserialize, Serialize};

use crate::intent::Intent;
use crate::render;
use crate::rf::planner::RfPlan;

/// Derives a deterministic locally-administered unicast client BSSID from
/// `(wire_id, radio_name, ssid_name)`.
pub fn client_bssid(wire_id: &str, radio_name: &str, ssid_name: &str) -> [u8; 6] {
    let mut hasher = Blake2s256::new();
    hasher.update(b"hw-bssid:");
    hasher.update(wire_id.as_bytes());
    hasher.update(b":");
    hasher.update(radio_name.as_bytes());
    hasher.update(b":");
    hasher.update(ssid_name.as_bytes());
    let sum = hasher.finalize();
    let mut mac = [0u8; 6];
    mac.copy_from_slice(&sum[..6]);
    mac[0] = (mac[0] | 0x02) & 0xfe;
    mac
}

/// Derives the deterministic backhaul MAC matching `headwire-wifi`'s `mac_from_wire_id`.
pub(crate) fn backhaul_mac(wire_id: &str) -> Option<[u8; 6]> {
    let raw = hex::decode(wire_id).ok()?;
    if raw.len() != 6 {
        return None;
    }
    let mut mac = [0u8; 6];
    mac.copy_from_slice(&raw);
    mac[0] = (mac[0] | 0x02) & 0xfe;
    Some(mac)
}

/// Formats a 6-byte MAC address as lowercase colon-separated hex.
pub fn format_mac(mac: &[u8; 6]) -> String {
    format!(
        "{:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
        mac[0], mac[1], mac[2], mac[3], mac[4], mac[5]
    )
}

/// Derives the 4-lowercase-hex-char IEEE 802.11r mobility domain ID for a site SSID.
pub fn mobility_domain(site_id: &str, ssid_name: &str) -> String {
    let mut hasher = Blake2s256::new();
    hasher.update(b"hw-mdid:");
    hasher.update(site_id.as_bytes());
    hasher.update(b":");
    hasher.update(ssid_name.as_bytes());
    let sum = hasher.finalize();
    hex::encode(&sum[..2])
}

/// Derives the unique 128-bit (32 lowercase hex char) pairwise FT key for the
/// ordered `(r0_wire_id, r1_wire_id)` pair on `(site_id, ssid_name)`.
pub fn pairwise_ft_key(
    ft_master: &[u8; 32],
    site_id: &str,
    ssid_name: &str,
    r0_wire_id: &str,
    r1_wire_id: &str,
) -> String {
    let mut hasher = Blake2s256::new();
    hasher.update(b"hw-ft-key:");
    hasher.update(ft_master);
    hasher.update(b":");
    hasher.update(site_id.as_bytes());
    hasher.update(b":");
    hasher.update(ssid_name.as_bytes());
    hasher.update(b":");
    hasher.update(r0_wire_id.as_bytes());
    hasher.update(b":");
    hasher.update(r1_wire_id.as_bytes());
    let sum = hasher.finalize();
    hex::encode(&sum[..16])
}

/// Maps an intent SSID security mode to its hostapd FT-enabled `wpa_key_mgmt`,
/// or `None` when 802.11r Fast Transition does not apply (e.g. open `"none"`).
pub fn wpa_key_mgmt_for_ft(security: &str) -> Option<&'static str> {
    match security {
        "none" => None,
        "psk2" => Some("FT-PSK WPA-PSK"),
        "sae" => Some("FT-SAE SAE"),
        "sae-mixed" => Some("FT-PSK WPA-PSK FT-SAE SAE"),
        "wpa2" => Some("FT-EAP WPA-EAP"),
        "wpa3" => Some("FT-EAP-SHA384 WPA-EAP-SHA256"),
        "wpa3-mixed" => Some("FT-EAP WPA-EAP FT-EAP-SHA384"),
        _ => Some("FT-PSK WPA-PSK FT-SAE SAE"),
    }
}

/// Returns the IEEE 802.11 Annex E global operating class and Neighbor Report
/// PHY type for `(band, channel, htmode)`.
pub fn operating_class_and_phy(band: &str, channel: u32, htmode: &str) -> (u8, u8) {
    let mode = htmode.trim().to_ascii_uppercase();
    let phy = if mode.starts_with("EHT") {
        16
    } else if mode.starts_with("HE") {
        14
    } else if mode.starts_with("VHT") {
        9
    } else if mode.starts_with("HT") {
        7
    } else {
        match band {
            "6g" => 14,
            "5g" => 9,
            _ => 7,
        }
    };

    let op_class = match band {
        "2g" => {
            if channel == 14 {
                82
            } else if mode.contains("40+") {
                83
            } else if mode.contains("40-") {
                84
            } else {
                81
            }
        }
        "5g" => {
            if mode.contains("160") {
                129
            } else if mode.contains("80") {
                128
            } else if mode.contains("40") {
                match channel {
                    36 | 44 => 116,
                    40 | 48 => 117,
                    52 | 60 => 119,
                    56 | 64 => 120,
                    100 | 108 | 116 | 124 | 132 | 140 => 122,
                    104 | 112 | 120 | 128 | 136 | 144 => 123,
                    149 | 157 => 126,
                    153 | 161 => 127,
                    _ => 116,
                }
            } else {
                match channel {
                    36..=48 => 115,
                    52..=64 => 118,
                    100..=144 => 121,
                    149..=161 => 124,
                    165..=177 => 125,
                    _ => 115,
                }
            }
        }
        "6g" => {
            if mode.contains("320") {
                137
            } else if mode.contains("160") {
                134
            } else if mode.contains("80") {
                133
            } else if mode.contains("40") {
                132
            } else {
                131
            }
        }
        _ => 81,
    };

    (op_class, phy)
}

/// Encodes one hostapd `rrm_neighbor_report` entry as
/// `<peer_bssid>,<ssid_hex>,<nr_26hex>`.
///
/// The 13-byte IEEE 802.11 Neighbor Report element body is:
/// BSSID (6B) + BSSID Information (4B LE) + operating class (1B) + channel (1B) + PHY type (1B).
pub fn encode_neighbor_report_entry(
    peer_bssid: &[u8; 6],
    ssid_name: &str,
    band: &str,
    channel: u32,
    htmode: &str,
) -> String {
    let (op_class, phy_type) = operating_class_and_phy(band, channel, htmode);

    // BSSID Information: reachable (0..1 = 3), security (2), key scope (3),
    // radio measurement (7), mobility domain (10), plus HT/VHT/HE capability bits.
    let mut bssid_info: u32 = 0x0003 | (1 << 2) | (1 << 3) | (1 << 7) | (1 << 10);
    if phy_type >= 7 {
        bssid_info |= 1 << 11;
    }
    if phy_type >= 9 {
        bssid_info |= 1 << 12;
    }
    if phy_type >= 14 {
        bssid_info |= 1 << 14;
    }

    let mut nr = [0u8; 13];
    nr[0..6].copy_from_slice(peer_bssid);
    nr[6..10].copy_from_slice(&bssid_info.to_le_bytes());
    nr[10] = op_class;
    nr[11] = channel as u8;
    nr[12] = phy_type;

    format!(
        "{},{},{}",
        format_mac(peer_bssid),
        hex::encode(ssid_name.as_bytes()),
        hex::encode(nr)
    )
}

/// Per-client-BSS 802.11r/k roaming configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BssRoamingConfig {
    pub macaddr: String,
    pub mobility_domain: String,
    pub nasid: String,
    pub wpa_key_mgmt: String,
    pub r0kh: Vec<String>,
    pub r1kh: Vec<String>,
    pub rrm_neighbors: Vec<String>,
}

/// Complete roaming and `usteer` configuration for one WIRE.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireRoamingConfig {
    /// Outer key: `radio_name`, inner key: `ssid_name`.
    pub bss: BTreeMap<String, BTreeMap<String, BssRoamingConfig>>,
    pub usteer_enabled: bool,
    pub usteer_ssids: Vec<String>,
    pub usteer_peer_addrs: Vec<String>,
}

/// Complete site-wide roaming plan generated from a single membership view.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SiteRoamingPlan {
    /// Keyed by `wire_id`.
    pub wires: BTreeMap<String, WireRoamingConfig>,
}

struct PeerBss {
    wire_id: String,
    radio_name: String,
    band: String,
    channel: u32,
    htmode: String,
    bssid: [u8; 6],
    bssid_str: String,
}

fn default_channel_and_htmode(band: &str) -> (u32, &'static str) {
    match band {
        "5g" => (36, "VHT80"),
        "6g" => (5, "HE80"),
        _ => (1, "HT20"),
    }
}

fn ssid_on_band(bands: &[String], band: &str) -> bool {
    bands.is_empty() || bands.iter().any(|b| b == band)
}

/// Generates unified 802.11r (`r0kh`/`r1kh`), 802.11k (`rrm_neighbors`), and
/// `usteer` config for every client BSS across the site (§7.2).
///
/// Backhaul interfaces (`bh-ap`/`bh-sta`) are excluded.
pub fn generate_site_roaming(
    intent: &Intent,
    devices: &BTreeMap<String, render::Device>,
    rf_plan: Option<&RfPlan>,
    ft_master: &[u8; 32],
) -> SiteRoamingPlan {
    let mut wires: Vec<_> = intent.wires.iter().collect();
    wires.sort_by(|a, b| a.wire_id.cmp(&b.wire_id));

    let mut ssids: Vec<_> = intent.ssids.iter().collect();
    ssids.sort_by(|a, b| a.name.cmp(&b.name));

    // Collect management ULA addresses for all non-degraded WIREs.
    let mut non_degraded_addrs: Vec<(String, String)> = Vec::new();
    for w in &wires {
        let Some(dev) = devices.get(&w.wire_id) else {
            continue;
        };
        if dev.degraded {
            continue;
        }
        if let Ok(ip) = render::mgmt_addr(&intent.site.site_id, intent.site.mgmt_vlan, &w.wire_id) {
            non_degraded_addrs.push((w.wire_id.clone(), ip.to_string()));
        }
    }

    let mut out_wires: BTreeMap<String, WireRoamingConfig> = BTreeMap::new();
    for w in &wires {
        let Some(dev) = devices.get(&w.wire_id) else {
            continue;
        };
        let usteer_enabled = !dev.degraded && !ssids.is_empty();
        let usteer_peer_addrs = if usteer_enabled {
            non_degraded_addrs
                .iter()
                .filter(|(id, _)| id != &w.wire_id)
                .map(|(_, ip)| ip.clone())
                .collect()
        } else {
            Vec::new()
        };
        out_wires.insert(
            w.wire_id.clone(),
            WireRoamingConfig {
                bss: BTreeMap::new(),
                usteer_enabled,
                usteer_ssids: Vec::new(),
                usteer_peer_addrs,
            },
        );
    }

    let mut usteer_ssid_sets: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();

    for ssid in &ssids {
        let Some(key_mgmt) = wpa_key_mgmt_for_ft(&ssid.security) else {
            continue;
        };
        let mdid = mobility_domain(&intent.site.site_id, &ssid.name);

        let mut peers: Vec<PeerBss> = Vec::new();
        for w in &wires {
            let Some(dev) = devices.get(&w.wire_id) else {
                continue;
            };
            let mut radios = dev.radios.clone();
            radios.sort_by(|a, b| a.name.cmp(&b.name));
            for r in radios {
                if !ssid_on_band(&ssid.bands, &r.band) {
                    continue;
                }
                let (default_ch, default_ht) = default_channel_and_htmode(&r.band);
                let (channel, htmode) = rf_plan
                    .and_then(|p| p.assignments.get(&w.wire_id))
                    .and_then(|m| m.get(&r.name))
                    .map(|a| (a.channel, a.htmode.clone()))
                    .unwrap_or((default_ch, default_ht.to_string()));
                let bssid = client_bssid(&w.wire_id, &r.name, &ssid.name);
                peers.push(PeerBss {
                    wire_id: w.wire_id.clone(),
                    radio_name: r.name,
                    band: r.band,
                    channel,
                    htmode,
                    bssid,
                    bssid_str: format_mac(&bssid),
                });
            }
        }

        for self_bss in &peers {
            let mut r0kh = Vec::with_capacity(peers.len());
            let mut r1kh = Vec::with_capacity(peers.len());
            let mut rrm_neighbors = Vec::with_capacity(peers.len().saturating_sub(1));

            for peer in &peers {
                let k_peer_to_self = pairwise_ft_key(
                    ft_master,
                    &intent.site.site_id,
                    &ssid.name,
                    &peer.wire_id,
                    &self_bss.wire_id,
                );
                let k_self_to_peer = pairwise_ft_key(
                    ft_master,
                    &intent.site.site_id,
                    &ssid.name,
                    &self_bss.wire_id,
                    &peer.wire_id,
                );
                r0kh.push(format!(
                    "{},{},{}",
                    peer.bssid_str, peer.wire_id, k_peer_to_self
                ));
                r1kh.push(format!(
                    "{},{},{}",
                    peer.bssid_str, peer.bssid_str, k_self_to_peer
                ));

                if !(peer.wire_id == self_bss.wire_id && peer.radio_name == self_bss.radio_name) {
                    rrm_neighbors.push(encode_neighbor_report_entry(
                        &peer.bssid,
                        &ssid.name,
                        &peer.band,
                        peer.channel,
                        &peer.htmode,
                    ));
                }
            }

            if let Some(cfg) = out_wires.get_mut(&self_bss.wire_id) {
                cfg.bss
                    .entry(self_bss.radio_name.clone())
                    .or_default()
                    .insert(
                        ssid.name.clone(),
                        BssRoamingConfig {
                            macaddr: self_bss.bssid_str.clone(),
                            mobility_domain: mdid.clone(),
                            nasid: self_bss.wire_id.clone(),
                            wpa_key_mgmt: key_mgmt.to_string(),
                            r0kh,
                            r1kh,
                            rrm_neighbors,
                        },
                    );
                if cfg.usteer_enabled {
                    usteer_ssid_sets
                        .entry(self_bss.wire_id.clone())
                        .or_default()
                        .insert(ssid.name.clone());
                }
            }
        }
    }

    for (wire_id, set) in usteer_ssid_sets {
        if let Some(cfg) = out_wires.get_mut(&wire_id) {
            cfg.usteer_ssids = set.into_iter().collect();
        }
    }

    SiteRoamingPlan { wires: out_wires }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::intent::{Site, Ssid, Wire};
    use crate::rf::planner::RadioAssignment;

    fn sample_intent(wire_ids: &[&str]) -> Intent {
        Intent {
            site: Site {
                site_id: "site-alpha".to_string(),
                name: "alpha".to_string(),
                domain: "lan".to_string(),
                country: "US".to_string(),
                mgmt_vlan: 99,
                meshing: true,
                ..Default::default()
            },
            ssids: vec![
                Ssid {
                    name: "Corp".to_string(),
                    vlan: 0,
                    passphrase: "password123".to_string(),
                    security: "sae-mixed".to_string(),
                    bands: vec![],
                    isolate: false,
                    ..Default::default()
                },
                Ssid {
                    name: "IoT".to_string(),
                    vlan: 0,
                    passphrase: "password456".to_string(),
                    security: "psk2".to_string(),
                    bands: vec!["2g".to_string()],
                    isolate: true,
                    ..Default::default()
                },
            ],
            wires: wire_ids
                .iter()
                .map(|id| Wire {
                    wire_id: (*id).to_string(),
                    pubkey: format!("pk-{id}"),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }
    }

    fn dev(degraded: bool) -> render::Device {
        render::Device {
            board: "mt3000".to_string(),
            ports: vec![],
            radios: vec![
                render::Radio {
                    name: "radio0".to_string(),
                    path: "p0".to_string(),
                    band: "2g".to_string(),
                },
                render::Radio {
                    name: "radio1".to_string(),
                    path: "p1".to_string(),
                    band: "5g".to_string(),
                },
            ],
            degraded,
            memtotal_kb: None,
            ..Default::default()
        }
    }

    #[test]
    fn bssid_mdid_key_mgmt_and_pairwise_ft_key_properties() {
        let b1 = client_bssid("010203040501", "radio0", "Corp");
        let b2 = client_bssid("010203040501", "radio1", "Corp");
        assert_ne!(b1, b2);
        // Locally administered (bit 1 = 1) and unicast (bit 0 = 0).
        assert_eq!(b1[0] & 0x03, 0x02);
        assert_eq!(b2[0] & 0x03, 0x02);
        assert_eq!(format_mac(&b1).len(), 17);

        let md = mobility_domain("site-alpha", "Corp");
        assert_eq!(md.len(), 4);
        assert_eq!(md, md.to_ascii_lowercase());
        assert_ne!(md, mobility_domain("site-alpha", "IoT"));
        assert_ne!(md, mobility_domain("site-beta", "Corp"));

        assert_eq!(wpa_key_mgmt_for_ft("none"), None);
        assert_eq!(wpa_key_mgmt_for_ft("psk2"), Some("FT-PSK WPA-PSK"));
        assert_eq!(wpa_key_mgmt_for_ft("sae"), Some("FT-SAE SAE"));
        assert_eq!(
            wpa_key_mgmt_for_ft("sae-mixed"),
            Some("FT-PSK WPA-PSK FT-SAE SAE")
        );
        assert_eq!(wpa_key_mgmt_for_ft("wpa2"), Some("FT-EAP WPA-EAP"));
        assert_eq!(
            wpa_key_mgmt_for_ft("wpa3"),
            Some("FT-EAP-SHA384 WPA-EAP-SHA256")
        );
        assert_eq!(
            wpa_key_mgmt_for_ft("wpa3-mixed"),
            Some("FT-EAP WPA-EAP FT-EAP-SHA384")
        );

        let master = [0x42u8; 32];
        let k_ab = pairwise_ft_key(
            &master,
            "site-alpha",
            "Corp",
            "010203040501",
            "010203040502",
        );
        let k_ba = pairwise_ft_key(
            &master,
            "site-alpha",
            "Corp",
            "010203040502",
            "010203040501",
        );
        let k_ac = pairwise_ft_key(
            &master,
            "site-alpha",
            "Corp",
            "010203040501",
            "010203040503",
        );
        assert_eq!(k_ab.len(), 32);
        assert_eq!(k_ab, k_ab.to_ascii_lowercase());
        assert_ne!(k_ab, k_ba);
        assert_ne!(k_ab, k_ac);
    }

    #[test]
    fn neighbor_report_encoding_and_operating_classes() {
        assert_eq!(operating_class_and_phy("2g", 6, "HT20"), (81, 7));
        assert_eq!(operating_class_and_phy("5g", 36, "VHT80"), (128, 9));
        assert_eq!(operating_class_and_phy("5g", 44, "VHT40"), (116, 9));
        assert_eq!(operating_class_and_phy("5g", 149, "VHT20"), (124, 9));
        assert_eq!(operating_class_and_phy("6g", 37, "HE80"), (133, 14));

        let bssid = [0x02, 0x11, 0x22, 0x33, 0x44, 0x55];
        let entry = encode_neighbor_report_entry(&bssid, "Corp", "5g", 149, "VHT80");
        let parts: Vec<&str> = entry.split(',').collect();
        assert_eq!(parts.len(), 3);
        assert_eq!(parts[0], "02:11:22:33:44:55");
        assert_eq!(parts[1], hex::encode("Corp"));
        assert_eq!(parts[2].len(), 26);

        let nr = hex::decode(parts[2]).unwrap();
        assert_eq!(&nr[0..6], &bssid);
        assert_eq!(nr[10], 128);
        assert_eq!(nr[11], 149);
        assert_eq!(nr[12], 9);
    }

    #[test]
    fn generate_site_roaming_symmetry_rrm_and_usteer() {
        let wa = "010203040501";
        let wb = "010203040502";
        let wc = "010203040503";
        let intent = sample_intent(&[wa, wb, wc]);
        let mut devices = BTreeMap::new();
        devices.insert(wa.to_string(), dev(false));
        devices.insert(wb.to_string(), dev(false));
        devices.insert(wc.to_string(), dev(true)); // degraded: usteer off, FT/RRM kept

        let mut assignments = BTreeMap::new();
        let mut ra = BTreeMap::new();
        ra.insert(
            "radio0".to_string(),
            RadioAssignment {
                channel: 1,
                htmode: "HT20".to_string(),
                txpower_dbm: 14,
            },
        );
        ra.insert(
            "radio1".to_string(),
            RadioAssignment {
                channel: 36,
                htmode: "VHT80".to_string(),
                txpower_dbm: 20,
            },
        );
        assignments.insert(wa.to_string(), ra);
        let mut rb = BTreeMap::new();
        rb.insert(
            "radio0".to_string(),
            RadioAssignment {
                channel: 6,
                htmode: "HT20".to_string(),
                txpower_dbm: 14,
            },
        );
        rb.insert(
            "radio1".to_string(),
            RadioAssignment {
                channel: 149,
                htmode: "VHT80".to_string(),
                txpower_dbm: 20,
            },
        );
        assignments.insert(wb.to_string(), rb);
        let rf_plan = RfPlan {
            version: 1,
            computed_at: "2026-01-01T00:00:00Z".to_string(),
            backhaul_channel: Some(36),
            backhaul_band: Some("5g".to_string()),
            assignments,
        };

        let master = [0x99u8; 32];
        let plan = generate_site_roaming(&intent, &devices, Some(&rf_plan), &master);

        let bss_a = &plan.wires[wa].bss["radio1"]["Corp"];
        let bss_b = &plan.wires[wb].bss["radio1"]["Corp"];
        assert_eq!(bss_a.nasid, wa);
        assert_eq!(bss_b.nasid, wb);
        assert_eq!(bss_a.wpa_key_mgmt, "FT-PSK WPA-PSK FT-SAE SAE");

        // Verify symmetry: WIRE B's r0kh for WIRE A == WIRE A's r1kh for WIRE B == K(A, B).
        let k_ab = pairwise_ft_key(&master, "site-alpha", "Corp", wa, wb);
        let expected_r0kh_on_b = format!("{},{},{}", bss_a.macaddr, wa, k_ab);
        let expected_r1kh_on_a = format!("{},{},{}", bss_b.macaddr, bss_b.macaddr, k_ab);
        assert!(bss_b.r0kh.contains(&expected_r0kh_on_b));
        assert!(bss_a.r1kh.contains(&expected_r1kh_on_a));

        // Self is included in r0kh/r1kh and excluded from rrm_neighbors.
        assert!(bss_a
            .r0kh
            .iter()
            .any(|e| e.starts_with(&format!("{},", bss_a.macaddr))));
        assert!(bss_a
            .r1kh
            .iter()
            .any(|e| e.starts_with(&format!("{},", bss_a.macaddr))));
        assert!(!bss_a
            .rrm_neighbors
            .iter()
            .any(|e| e.starts_with(&format!("{},", bss_a.macaddr))));
        // 3 WIREs * 2 radios = 6 BSSs for Corp -> 5 neighbors each.
        assert_eq!(bss_a.r0kh.len(), 6);
        assert_eq!(bss_a.rrm_neighbors.len(), 5);

        // Verify neighbor report for B/radio1 on A/radio1 carries B's planned channel 149.
        let expected_nr = encode_neighbor_report_entry(
            &client_bssid(wb, "radio1", "Corp"),
            "Corp",
            "5g",
            149,
            "VHT80",
        );
        assert!(bss_a.rrm_neighbors.contains(&expected_nr));

        // IoT is 2g-only so absent from radio1 and excludes backhaul SSID.
        assert!(!plan.wires[wa].bss["radio1"].contains_key("IoT"));
        assert!(plan.wires[wa].bss["radio0"].contains_key("IoT"));
        assert_eq!(
            plan.wires[wa].bss["radio0"]["IoT"].wpa_key_mgmt,
            "FT-PSK WPA-PSK"
        );
        let bh_ssid = render::backhaul_ssid("site-alpha");
        assert!(!plan.wires[wa].bss["radio0"].contains_key(&bh_ssid));
        assert!(!plan.wires[wa].bss["radio1"].contains_key(&bh_ssid));

        // usteer: enabled on non-degraded WIREs with only non-degraded peer addresses.
        let ip_a = render::mgmt_addr("site-alpha", 99, wa).unwrap().to_string();
        let ip_b = render::mgmt_addr("site-alpha", 99, wb).unwrap().to_string();
        let ip_c = render::mgmt_addr("site-alpha", 99, wc).unwrap().to_string();
        assert!(plan.wires[wa].usteer_enabled);
        assert_eq!(plan.wires[wa].usteer_ssids, vec!["Corp", "IoT"]);
        assert_eq!(plan.wires[wa].usteer_peer_addrs, vec![ip_b]);
        assert_eq!(plan.wires[wb].usteer_peer_addrs, vec![ip_a]);
        assert!(!plan.wires[wc].usteer_enabled);
        assert!(plan.wires[wc].usteer_peer_addrs.is_empty());
        assert!(!plan.wires[wa].usteer_peer_addrs.contains(&ip_c));
    }

    #[test]
    fn sae_only_and_default_channels_without_rf_plan() {
        let wa = "010203040501";
        let wb = "010203040502";
        let mut intent = sample_intent(&[wa, wb]);
        intent.ssids = vec![Ssid {
            name: "Fast6".to_string(),
            vlan: 0,
            passphrase: "password123".to_string(),
            security: "sae".to_string(),
            bands: vec!["6g".to_string()],
            isolate: false,
            ..Default::default()
        }];
        let mut tri = dev(false);
        tri.radios.push(render::Radio {
            name: "radio2".to_string(),
            path: "p2".to_string(),
            band: "6g".to_string(),
        });
        let mut devices = BTreeMap::new();
        devices.insert(wa.to_string(), tri.clone());
        devices.insert(wb.to_string(), tri);

        let master = [0x11u8; 32];
        let plan = generate_site_roaming(&intent, &devices, None, &master);
        let bss_a = &plan.wires[wa].bss["radio2"]["Fast6"];
        assert_eq!(bss_a.wpa_key_mgmt, "FT-SAE SAE");
        let expected_nr = encode_neighbor_report_entry(
            &client_bssid(wb, "radio2", "Fast6"),
            "Fast6",
            "6g",
            5,
            "HE80",
        );
        assert_eq!(bss_a.rrm_neighbors, vec![expected_nr]);
    }

    #[test]
    fn open_skips_ft_and_enterprise_sets_eap_key_mgmt() {
        let wa = "010203040501";
        let wb = "010203040502";
        let mut intent = sample_intent(&[wa, wb]);
        intent.ssids = vec![
            Ssid {
                name: "OpenCafe".to_string(),
                security: "none".to_string(),
                ..Default::default()
            },
            Ssid {
                name: "Ent2".to_string(),
                security: "wpa2".to_string(),
                radius_server: Some("192.0.2.10".to_string()),
                radius_secret: Some("radius-secret".to_string()),
                ..Default::default()
            },
            Ssid {
                name: "Ent3".to_string(),
                security: "wpa3".to_string(),
                radius_server: Some("192.0.2.10".to_string()),
                radius_secret: Some("radius-secret".to_string()),
                ..Default::default()
            },
            Ssid {
                name: "EntMixed".to_string(),
                security: "wpa3-mixed".to_string(),
                radius_server: Some("192.0.2.10".to_string()),
                radius_secret: Some("radius-secret".to_string()),
                ..Default::default()
            },
        ];
        let mut devices = BTreeMap::new();
        devices.insert(wa.to_string(), dev(false));
        devices.insert(wb.to_string(), dev(false));

        let master = [0x22u8; 32];
        let plan = generate_site_roaming(&intent, &devices, None, &master);
        let r0 = &plan.wires[wa].bss["radio0"];
        assert!(!r0.contains_key("OpenCafe"));
        assert_eq!(r0["Ent2"].wpa_key_mgmt, "FT-EAP WPA-EAP");
        assert_eq!(r0["Ent3"].wpa_key_mgmt, "FT-EAP-SHA384 WPA-EAP-SHA256");
        assert_eq!(r0["EntMixed"].wpa_key_mgmt, "FT-EAP WPA-EAP FT-EAP-SHA384");
        assert!(!plan.wires[wa].usteer_ssids.iter().any(|s| s == "OpenCafe"));
    }
}
