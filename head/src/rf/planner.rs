//! Site-wide RF planning (§7.1): backhaul channel selection first (non-DFS
//! only), followed by greedy client radio assignment weighted by channel
//! utilization, noise floor, external interference, and site WIRE adjacency.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use chrono::{SecondsFormat, Utc};
use serde::{Deserialize, Serialize};

use crate::intent::Intent;
use crate::render;
use crate::rf::roaming::{backhaul_mac, client_bssid, format_mac};

/// Minimum score improvement required to switch an already-assigned channel
/// during an unforced re-plan (§7.1).
pub const HYSTERESIS_SCORE: u32 = 150;

/// UTC hour for scheduled nightly RF re-planning (§7.1).
pub const NIGHTLY_REPLAN_HOUR_UTC: u32 = 3;

const CHANNELS_2G: &[u32] = &[1, 6, 11];
const CHANNELS_5G_UNII3_NON_DFS: &[u32] = &[36, 149];
const CHANNELS_5G_DFS: &[u32] = &[52, 100, 116, 132];
const CHANNELS_6G_PSC: &[u32] = &[
    5, 21, 37, 53, 69, 85, 101, 117, 133, 149, 165, 181, 197, 213,
];

const UNII3_COUNTRIES: &[&str] = &[
    "US", "CA", "IN", "AU", "NZ", "SG", "CN", "TW", "KR", "BR", "MX", "MY", "TH", "VN", "HK", "PH",
    "SA", "AE", "ZA",
];

const CO_CHANNEL_ADJACENT_PENALTY: u32 = 1000;
const CO_CHANNEL_NON_ADJACENT_PENALTY: u32 = 200;
const OVERLAP_ADJACENT_PENALTY: u32 = 500;
const OVERLAP_NON_ADJACENT_PENALTY: u32 = 100;

/// Per-channel survey entry matching `headwire.wifi survey` JSON verbatim.
#[derive(Deserialize, Serialize, Debug, Clone, PartialEq, Eq)]
pub struct ChannelSurvey {
    pub freq_mhz: u32,
    pub channel: u32,
    #[serde(default)]
    pub in_use: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub noise_dbm: Option<i32>,
    #[serde(default)]
    pub active_ms: u64,
    #[serde(default)]
    pub busy_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub busy_pct: Option<u32>,
}

/// Raw neighbor BSSID observation matching `headwire.wifi survey` JSON verbatim.
#[derive(Deserialize, Serialize, Debug, Clone, PartialEq, Eq)]
pub struct NeighborObs {
    pub bssid: String,
    #[serde(default)]
    pub ssid: String,
    pub channel: u32,
    #[serde(default)]
    pub freq_mhz: u32,
    #[serde(default)]
    pub band: String,
    pub signal_dbm: i32,
}

/// Per-radio survey and neighbor list matching `headwire.wifi survey` JSON verbatim.
#[derive(Deserialize, Serialize, Debug, Clone, PartialEq, Eq)]
pub struct RadioTelemetry {
    pub device: String,
    pub band: String,
    #[serde(default)]
    pub surveys: Vec<ChannelSurvey>,
    #[serde(default)]
    pub neighbors: Vec<NeighborObs>,
}

/// Aggregated RF survey telemetry reported by one WIRE.
#[derive(Deserialize, Serialize, Debug, Clone, PartialEq, Eq)]
pub struct WireTelemetry {
    pub wire_id: String,
    #[serde(default)]
    pub radios: Vec<RadioTelemetry>,
}

/// Planned RF parameters for one physical radio on one WIRE.
#[derive(Deserialize, Serialize, Debug, Clone, PartialEq, Eq)]
pub struct RadioAssignment {
    pub channel: u32,
    pub htmode: String,
    pub txpower_dbm: u8,
}

/// Complete site-wide RF channel and TX power plan.
#[derive(Deserialize, Serialize, Debug, Clone, PartialEq, Eq)]
pub struct RfPlan {
    pub version: u64,
    pub computed_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backhaul_channel: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backhaul_band: Option<String>,
    /// Outer key: `wire_id`, inner key: `radio_name`.
    #[serde(default)]
    pub assignments: BTreeMap<String, BTreeMap<String, RadioAssignment>>,
}

/// Selects the backhaul radio name matching `headwire-wifi`:
/// `radios[2]` if 3+ radios, else first `"5g"`, else `radios[0]`,
/// sorted by `name` matching `render_wireless`.
pub fn select_backhaul_radio_name(radios: &[render::Radio]) -> Option<String> {
    if radios.is_empty() {
        return None;
    }
    let mut sorted: Vec<&render::Radio> = radios.iter().collect();
    sorted.sort_by(|a, b| a.name.cmp(&b.name));
    if sorted.len() >= 3 {
        return Some(sorted[2].name.clone());
    }
    if let Some(r5) = sorted.iter().find(|r| r.band == "5g") {
        return Some(r5.name.clone());
    }
    Some(sorted[0].name.clone())
}

/// Compares two plans by their RF decisions (`backhaul_channel`, `backhaul_band`,
/// and `assignments`), ignoring `version` and `computed_at`.
pub fn plan_assignments_equal(a: &RfPlan, b: &RfPlan) -> bool {
    a.backhaul_channel == b.backhaul_channel
        && a.backhaul_band == b.backhaul_band
        && a.assignments == b.assignments
}

fn is_unii3_country(country: &str) -> bool {
    let upper = country.trim().to_ascii_uppercase();
    UNII3_COUNTRIES.contains(&upper.as_str())
}

fn is_dfs_channel(band: &str, channel: u32) -> bool {
    band == "5g" && (52..=144).contains(&channel)
}

fn backhaul_candidates(band: &str, country: &str) -> Vec<(u32, &'static str)> {
    let raw: Vec<(u32, &'static str)> = match band {
        "2g" => CHANNELS_2G.iter().map(|&c| (c, "HT20")).collect(),
        "5g" => {
            if is_unii3_country(country) {
                CHANNELS_5G_UNII3_NON_DFS
                    .iter()
                    .map(|&c| (c, "VHT80"))
                    .collect()
            } else {
                vec![(36, "VHT80")]
            }
        }
        "6g" => CHANNELS_6G_PSC.iter().map(|&c| (c, "HE80")).collect(),
        _ => Vec::new(),
    };
    raw.into_iter()
        .filter(|&(ch, _)| !is_dfs_channel(band, ch))
        .collect()
}

fn client_candidates(band: &str, country: &str) -> Vec<(u32, &'static str)> {
    match band {
        "2g" => CHANNELS_2G.iter().map(|&c| (c, "HT20")).collect(),
        "5g" => {
            let mut out = Vec::new();
            if is_unii3_country(country) {
                for &c in CHANNELS_5G_UNII3_NON_DFS {
                    out.push((c, "VHT80"));
                }
                for &c in CHANNELS_5G_DFS {
                    out.push((c, "VHT80"));
                }
            } else {
                out.push((36, "VHT80"));
                for &c in CHANNELS_5G_DFS {
                    out.push((c, "VHT80"));
                }
                // UNII-1-only 40 MHz fallback when 36 and DFS channels are congested.
                out.push((44, "VHT40"));
            }
            out
        }
        "6g" => CHANNELS_6G_PSC.iter().map(|&c| (c, "HE80")).collect(),
        _ => Vec::new(),
    }
}

fn base_txpower(band: &str) -> u8 {
    match band {
        "2g" => 14,
        "5g" | "6g" => 20,
        _ => 14,
    }
}

fn txpower_for_band(band: &str, max_peer_rssi_dbm: Option<i32>) -> u8 {
    let (base, mid, low) = match band {
        "2g" => (14, 12, 11),
        "5g" | "6g" => (20, 17, 15),
        _ => (14, 12, 11),
    };
    match max_peer_rssi_dbm {
        Some(rssi) if rssi >= -65 => low,
        Some(rssi) if rssi >= -75 => mid,
        _ => base,
    }
}

fn channel_block_5g(channel: u32) -> Option<u32> {
    match channel {
        36..=48 => Some(0),
        52..=64 => Some(1),
        100..=112 => Some(2),
        116..=128 => Some(3),
        132..=144 => Some(4),
        149..=161 => Some(5),
        165..=177 => Some(6),
        _ => None,
    }
}

fn channels_overlap(band: &str, ch_a: u32, ch_b: u32) -> bool {
    if ch_a == ch_b {
        return true;
    }
    match band {
        "2g" => ch_a.abs_diff(ch_b) < 5,
        "5g" => matches!(
            (channel_block_5g(ch_a), channel_block_5g(ch_b)),
            (Some(a), Some(b)) if a == b
        ),
        "6g" => ch_a >= 1 && ch_b >= 1 && (ch_a - 1) / 16 == (ch_b - 1) / 16,
        _ => false,
    }
}

fn rssi_interference(signal_dbm: i32) -> u32 {
    if signal_dbm <= -95 {
        return 0;
    }
    (signal_dbm + 95).clamp(0, 95) as u32 * 4
}

fn survey_busy_pct(s: &ChannelSurvey) -> u32 {
    if let Some(pct) = s.busy_pct {
        return pct.min(100);
    }
    if s.active_ms == 0 {
        return 0;
    }
    let clamped = s.busy_ms.min(s.active_ms) as u128;
    let active = s.active_ms as u128;
    ((clamped * 100 + active / 2) / active).min(100) as u32
}

fn noise_penalty(noise_dbm: Option<i32>) -> u32 {
    match noise_dbm {
        Some(n) if n > -95 => (n + 95).clamp(0, 95) as u32 * 5,
        _ => 0,
    }
}

fn ordered_pair(a: &str, b: &str) -> (String, String) {
    if a <= b {
        (a.to_string(), b.to_string())
    } else {
        (b.to_string(), a.to_string())
    }
}

fn ssid_on_band(bands: &[String], band: &str) -> bool {
    bands.is_empty() || bands.iter().any(|b| b == band)
}

fn radios_for_telemetry<'a>(
    wt: Option<&'a WireTelemetry>,
    radio_name: &str,
    band: &str,
) -> Vec<&'a RadioTelemetry> {
    let Some(wt) = wt else {
        return Vec::new();
    };
    let exact: Vec<&RadioTelemetry> = wt
        .radios
        .iter()
        .filter(|rt| rt.device == radio_name)
        .collect();
    if !exact.is_empty() {
        return exact;
    }
    wt.radios.iter().filter(|rt| rt.band == band).collect()
}

fn radio_env_score(
    radios: &[&RadioTelemetry],
    band: &str,
    channel: u32,
    site_bssids: &HashMap<String, (String, String)>,
) -> u32 {
    let mut score = 0u32;
    for rt in radios {
        for s in &rt.surveys {
            if s.channel == channel {
                score = score.saturating_add(survey_busy_pct(s).saturating_mul(10));
                score = score.saturating_add(noise_penalty(s.noise_dbm));
            }
        }
        for obs in &rt.neighbors {
            if obs.channel == 0 {
                continue;
            }
            if !obs.band.is_empty() && obs.band != band {
                continue;
            }
            if site_bssids.contains_key(&obs.bssid.to_ascii_lowercase()) {
                continue;
            }
            let base = rssi_interference(obs.signal_dbm);
            if base == 0 {
                continue;
            }
            if obs.channel == channel {
                score = score.saturating_add(base);
            } else if channels_overlap(band, obs.channel, channel) {
                let contrib = if band == "2g" {
                    let diff = obs.channel.abs_diff(channel);
                    base.saturating_mul(5 - diff) / 5
                } else {
                    base / 2
                };
                score = score.saturating_add(contrib);
            }
        }
    }
    score
}

fn choose_backhaul_band(bands: &[&str]) -> Option<String> {
    if bands.is_empty() {
        return None;
    }
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for &b in bands {
        *counts.entry(b).or_insert(0) += 1;
    }
    let rank = |b: &str| match b {
        "5g" => 0,
        "6g" => 1,
        "2g" => 2,
        _ => 3,
    };
    counts
        .into_iter()
        .min_by(|(ba, ca), (bb, cb)| cb.cmp(ca).then_with(|| rank(ba).cmp(&rank(bb))))
        .map(|(b, _)| b.to_string())
}

fn apply_hysteresis(
    candidates: &[(u32, u32)],
    prev_channel: Option<u32>,
    force: bool,
) -> Option<u32> {
    let &(best_ch, best_score) = candidates.iter().min_by_key(|&&(ch, score)| (score, ch))?;
    if !force {
        if let Some(prev_ch) = prev_channel {
            if let Some(&(_, prev_score)) = candidates.iter().find(|&&(ch, _)| ch == prev_ch) {
                if prev_score.saturating_sub(best_score) < HYSTERESIS_SCORE {
                    return Some(prev_ch);
                }
            }
        }
    }
    Some(best_ch)
}

#[derive(Clone)]
struct AssignedRadio {
    wire_id: String,
    band: String,
    channel: u32,
}

/// Computes a deterministic site-wide RF plan (§7.1).
///
/// Order:
/// 1. Backhaul channel first (strictly non-DFS) if any WIRE has meshing enabled.
/// 2. Client radios second, ordered by descending neighbor degree and assigned
///    greedily with co-channel/overlap penalties, hysteresis, and TX power step-down.
pub fn plan(
    intent: &Intent,
    devices: &BTreeMap<String, render::Device>,
    telemetry: &[WireTelemetry],
    prev: Option<&RfPlan>,
    force: bool,
) -> RfPlan {
    let mut wires: Vec<_> = intent.wires.iter().collect();
    wires.sort_by(|a, b| a.wire_id.cmp(&b.wire_id));
    let wire_ids: BTreeSet<&str> = wires.iter().map(|w| w.wire_id.as_str()).collect();

    let telemetry_map: HashMap<&str, &WireTelemetry> =
        telemetry.iter().map(|t| (t.wire_id.as_str(), t)).collect();

    // Map each known wire's sorted radios and backhaul radio selection.
    let mut wire_radios: BTreeMap<String, Vec<render::Radio>> = BTreeMap::new();
    let mut bh_radio_by_wire: BTreeMap<String, (String, String)> = BTreeMap::new();
    for w in &wires {
        let Some(dev) = devices.get(&w.wire_id) else {
            continue;
        };
        let mut radios = dev.radios.clone();
        radios.sort_by(|a, b| a.name.cmp(&b.name));
        if intent.meshing_for(w) {
            if let Some(bh_name) = select_backhaul_radio_name(&radios) {
                if let Some(r) = radios.iter().find(|r| r.name == bh_name) {
                    bh_radio_by_wire.insert(w.wire_id.clone(), (bh_name, r.band.clone()));
                }
            }
        }
        wire_radios.insert(w.wire_id.clone(), radios);
    }

    // Build site-owned BSSID lookup table (client BSSIDs + backhaul MACs).
    let mut site_bssids: HashMap<String, (String, String)> = HashMap::new();
    for w in &wires {
        if let Some(bh_mac) = backhaul_mac(&w.wire_id) {
            let bh_band = wire_radios
                .get(&w.wire_id)
                .and_then(|radios| {
                    select_backhaul_radio_name(radios).and_then(|name| {
                        radios
                            .iter()
                            .find(|r| r.name == name)
                            .map(|r| r.band.clone())
                    })
                })
                .unwrap_or_default();
            site_bssids.insert(format_mac(&bh_mac), (w.wire_id.clone(), bh_band));
        }
        if let Some(radios) = wire_radios.get(&w.wire_id) {
            for r in radios {
                for ssid in &intent.ssids {
                    if !ssid_on_band(&ssid.bands, &r.band) {
                        continue;
                    }
                    let bssid = format_mac(&client_bssid(&w.wire_id, &r.name, &ssid.name));
                    site_bssids.insert(bssid, (w.wire_id.clone(), r.band.clone()));
                }
            }
        }
    }

    // Build symmetric site adjacency graph and strongest per-(wire, band) peer RSSI.
    let mut adjacency: HashMap<(String, String, String), i32> = HashMap::new();
    let mut max_peer_rssi: HashMap<(String, String), i32> = HashMap::new();
    for wt in telemetry {
        if !wire_ids.contains(wt.wire_id.as_str()) {
            continue;
        }
        for rt in &wt.radios {
            for obs in &rt.neighbors {
                let Some((peer_id, peer_band)) = site_bssids.get(&obs.bssid.to_ascii_lowercase())
                else {
                    continue;
                };
                if peer_id == &wt.wire_id {
                    continue;
                }
                let band = if !obs.band.is_empty() {
                    obs.band.clone()
                } else if !rt.band.is_empty() {
                    rt.band.clone()
                } else {
                    peer_band.clone()
                };
                if band.is_empty() {
                    continue;
                }
                let (a, b) = ordered_pair(&wt.wire_id, peer_id);
                adjacency
                    .entry((a, b, band.clone()))
                    .and_modify(|cur| *cur = (*cur).max(obs.signal_dbm))
                    .or_insert(obs.signal_dbm);

                max_peer_rssi
                    .entry((wt.wire_id.clone(), band.clone()))
                    .and_modify(|cur| *cur = (*cur).max(obs.signal_dbm))
                    .or_insert(obs.signal_dbm);
                max_peer_rssi
                    .entry((peer_id.clone(), band))
                    .and_modify(|cur| *cur = (*cur).max(obs.signal_dbm))
                    .or_insert(obs.signal_dbm);
            }
        }
    }

    let mut assignments: BTreeMap<String, BTreeMap<String, RadioAssignment>> = BTreeMap::new();
    let mut assigned_list: Vec<AssignedRadio> = Vec::new();
    let mut assigned_keys: BTreeSet<(String, String)> = BTreeSet::new();

    // Step 1: Backhaul channel FIRST (strictly non-DFS) across all meshing WIREs.
    let bh_bands: Vec<&str> = bh_radio_by_wire.values().map(|(_, b)| b.as_str()).collect();
    let backhaul_band = choose_backhaul_band(&bh_bands);
    let mut backhaul_channel: Option<u32> = None;

    if let Some(ref bh_band) = backhaul_band {
        let candidates = backhaul_candidates(bh_band, &intent.site.country);
        if !candidates.is_empty() {
            let scored: Vec<(u32, u32)> = candidates
                .iter()
                .enumerate()
                .map(|(idx, &(ch, _))| {
                    let mut total = idx as u32;
                    for (wire_id, (bh_name, radio_band)) in &bh_radio_by_wire {
                        if radio_band != bh_band {
                            continue;
                        }
                        let radios = radios_for_telemetry(
                            telemetry_map.get(wire_id.as_str()).copied(),
                            bh_name,
                            bh_band,
                        );
                        total = total.saturating_add(radio_env_score(
                            &radios,
                            bh_band,
                            ch,
                            &site_bssids,
                        ));
                    }
                    (ch, total)
                })
                .collect();

            let prev_bh = prev
                .filter(|p| p.backhaul_band.as_deref() == Some(bh_band.as_str()))
                .and_then(|p| p.backhaul_channel);
            if let Some(chosen_ch) = apply_hysteresis(&scored, prev_bh, force) {
                let htmode = candidates
                    .iter()
                    .find(|&&(ch, _)| ch == chosen_ch)
                    .map(|&(_, m)| m)
                    .unwrap_or("VHT80");
                backhaul_channel = Some(chosen_ch);

                for (wire_id, (bh_name, radio_band)) in &bh_radio_by_wire {
                    if radio_band != bh_band {
                        continue;
                    }
                    assignments.entry(wire_id.clone()).or_default().insert(
                        bh_name.clone(),
                        RadioAssignment {
                            channel: chosen_ch,
                            htmode: htmode.to_string(),
                            txpower_dbm: base_txpower(bh_band),
                        },
                    );
                    assigned_list.push(AssignedRadio {
                        wire_id: wire_id.clone(),
                        band: bh_band.clone(),
                        channel: chosen_ch,
                    });
                    assigned_keys.insert((wire_id.clone(), bh_name.clone()));
                }
            }
        }
    }

    // Step 2: Client radios SECOND, ordered by descending neighbor degree.
    let mut unassigned: Vec<(usize, String, String, String)> = Vec::new();
    for (wire_id, radios) in &wire_radios {
        for r in radios {
            if assigned_keys.contains(&(wire_id.clone(), r.name.clone())) {
                continue;
            }
            let degree = adjacency
                .keys()
                .filter(|(a, b, band)| band == &r.band && (a == wire_id || b == wire_id))
                .count();
            unassigned.push((degree, wire_id.clone(), r.name.clone(), r.band.clone()));
        }
    }
    unassigned.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| a.2.cmp(&b.2))
    });

    for (_, wire_id, radio_name, band) in unassigned {
        let candidates = client_candidates(&band, &intent.site.country);
        if candidates.is_empty() {
            continue;
        }
        let radios = radios_for_telemetry(
            telemetry_map.get(wire_id.as_str()).copied(),
            &radio_name,
            &band,
        );

        let scored: Vec<(u32, u32)> = candidates
            .iter()
            .enumerate()
            .map(|(idx, &(ch, _))| {
                let mut total = radio_env_score(&radios, &band, ch, &site_bssids);
                for peer in &assigned_list {
                    if peer.band != band {
                        continue;
                    }
                    let is_adjacent = if peer.wire_id == wire_id {
                        true
                    } else {
                        let (a, b) = ordered_pair(&wire_id, &peer.wire_id);
                        adjacency.contains_key(&(a, b, band.clone()))
                    };
                    if peer.channel == ch {
                        total = total.saturating_add(if is_adjacent {
                            CO_CHANNEL_ADJACENT_PENALTY
                        } else {
                            CO_CHANNEL_NON_ADJACENT_PENALTY
                        });
                    } else if channels_overlap(&band, ch, peer.channel) {
                        total = total.saturating_add(if is_adjacent {
                            OVERLAP_ADJACENT_PENALTY
                        } else {
                            OVERLAP_NON_ADJACENT_PENALTY
                        });
                    }
                }
                total = total.saturating_add(idx as u32);
                (ch, total)
            })
            .collect();

        let prev_ch = prev
            .and_then(|p| p.assignments.get(&wire_id))
            .and_then(|m| m.get(&radio_name))
            .map(|a| a.channel);

        if let Some(chosen_ch) = apply_hysteresis(&scored, prev_ch, force) {
            let htmode = candidates
                .iter()
                .find(|&&(ch, _)| ch == chosen_ch)
                .map(|&(_, m)| m)
                .unwrap_or("HT20");
            let txpower_dbm = txpower_for_band(
                &band,
                max_peer_rssi.get(&(wire_id.clone(), band.clone())).copied(),
            );
            assignments.entry(wire_id.clone()).or_default().insert(
                radio_name.clone(),
                RadioAssignment {
                    channel: chosen_ch,
                    htmode: htmode.to_string(),
                    txpower_dbm,
                },
            );
            assigned_list.push(AssignedRadio {
                wire_id,
                band,
                channel: chosen_ch,
            });
        }
    }

    RfPlan {
        version: prev.map_or(1, |p| p.version.saturating_add(1)),
        computed_at: Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true),
        backhaul_channel,
        backhaul_band,
        assignments,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::intent::{Site, Ssid, Wire};

    fn make_intent(country: &str, meshing: bool, wire_ids: &[&str]) -> Intent {
        Intent {
            site: Site {
                site_id: "test-site".to_string(),
                name: "test".to_string(),
                domain: "lan".to_string(),
                country: country.to_string(),
                mgmt_vlan: 99,
                meshing,
                ..Default::default()
            },
            ssids: vec![Ssid {
                name: "Home".to_string(),
                vlan: 0,
                passphrase: "password123".to_string(),
                security: "sae-mixed".to_string(),
                bands: vec![],
                isolate: false,
                ..Default::default()
            }],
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

    fn dual_band_dev() -> render::Device {
        render::Device {
            board: "test".to_string(),
            ports: vec![],
            radios: vec![
                render::Radio {
                    name: "radio1".to_string(),
                    path: "p1".to_string(),
                    band: "5g".to_string(),
                },
                render::Radio {
                    name: "radio0".to_string(),
                    path: "p0".to_string(),
                    band: "2g".to_string(),
                },
            ],
            degraded: false,
            memtotal_kb: None,
            ..Default::default()
        }
    }

    fn tri_band_dev() -> render::Device {
        let mut d = dual_band_dev();
        d.radios.push(render::Radio {
            name: "radio2".to_string(),
            path: "p2".to_string(),
            band: "6g".to_string(),
        });
        d
    }

    #[test]
    fn select_backhaul_radio_matches_headwire_wifi() {
        assert_eq!(select_backhaul_radio_name(&[]), None);

        let tri = tri_band_dev().radios;
        assert_eq!(select_backhaul_radio_name(&tri).as_deref(), Some("radio2"));

        let dual = dual_band_dev().radios;
        assert_eq!(select_backhaul_radio_name(&dual).as_deref(), Some("radio1"));

        let single_2g = vec![render::Radio {
            name: "radio0".to_string(),
            path: "p0".to_string(),
            band: "2g".to_string(),
        }];
        assert_eq!(
            select_backhaul_radio_name(&single_2g).as_deref(),
            Some("radio0")
        );
    }

    #[test]
    fn backhaul_never_uses_dfs_and_all_meshing_wires_share_channel() {
        let w1 = "010203040501";
        let w2 = "010203040502";
        let intent = make_intent("US", true, &[w1, w2]);
        let mut devices = BTreeMap::new();
        devices.insert(w1.to_string(), dual_band_dev());
        devices.insert(w2.to_string(), dual_band_dev());

        // Make channel 36 and 149 heavily congested, while DFS 52 is completely clean.
        let telemetry = vec![WireTelemetry {
            wire_id: w1.to_string(),
            radios: vec![RadioTelemetry {
                device: "phy1-ap0".to_string(),
                band: "5g".to_string(),
                surveys: vec![
                    ChannelSurvey {
                        freq_mhz: 5180,
                        channel: 36,
                        in_use: true,
                        noise_dbm: Some(-75),
                        active_ms: 1000,
                        busy_ms: 900,
                        busy_pct: Some(90),
                    },
                    ChannelSurvey {
                        freq_mhz: 5260,
                        channel: 52,
                        in_use: false,
                        noise_dbm: Some(-98),
                        active_ms: 1000,
                        busy_ms: 0,
                        busy_pct: Some(0),
                    },
                    ChannelSurvey {
                        freq_mhz: 5745,
                        channel: 149,
                        in_use: false,
                        noise_dbm: Some(-92),
                        active_ms: 1000,
                        busy_ms: 400,
                        busy_pct: Some(40),
                    },
                ],
                neighbors: vec![],
            }],
        }];

        let p = plan(&intent, &devices, &telemetry, None, false);
        assert_eq!(p.backhaul_band.as_deref(), Some("5g"));
        assert_eq!(p.backhaul_channel, Some(149));
        assert!(!is_dfs_channel("5g", p.backhaul_channel.unwrap()));
        assert_eq!(p.assignments[w1]["radio1"].channel, 149);
        assert_eq!(p.assignments[w2]["radio1"].channel, 149);
        assert_eq!(p.assignments[w1]["radio1"].htmode, "VHT80");
        assert_eq!(p.assignments[w1]["radio1"].txpower_dbm, 20);
        // Client 2g radios should separate across 1 and 6.
        assert_ne!(
            p.assignments[w1]["radio0"].channel,
            p.assignments[w2]["radio0"].channel
        );
    }

    #[test]
    fn unii1_country_backhaul_stays_on_36_and_clients_use_dfs_or_40mhz_fallback() {
        let w1 = "112233445566";
        let w2 = "aabbccddeeff";
        let intent = make_intent("DE", false, &[w1, w2]);
        let mut devices = BTreeMap::new();
        devices.insert(w1.to_string(), dual_band_dev());
        devices.insert(w2.to_string(), dual_band_dev());

        // Congest all DFS channels so the second AP in DE falls back to channel 44 (VHT40).
        let telemetry = vec![WireTelemetry {
            wire_id: w2.to_string(),
            radios: vec![RadioTelemetry {
                device: "radio1".to_string(),
                band: "5g".to_string(),
                surveys: CHANNELS_5G_DFS
                    .iter()
                    .map(|&ch| ChannelSurvey {
                        freq_mhz: 5000 + ch * 5,
                        channel: ch,
                        in_use: false,
                        noise_dbm: None,
                        active_ms: 1000,
                        busy_ms: 800,
                        busy_pct: Some(80),
                    })
                    .collect(),
                neighbors: vec![],
            }],
        }];

        let p = plan(&intent, &devices, &telemetry, None, false);
        assert!(p.backhaul_channel.is_none());
        assert_eq!(p.assignments[w1]["radio1"].channel, 36);
        assert_eq!(p.assignments[w1]["radio1"].htmode, "VHT80");
        assert_eq!(p.assignments[w2]["radio1"].channel, 44);
        assert_eq!(p.assignments[w2]["radio1"].htmode, "VHT40");

        // With meshing on in DE, backhaul MUST stay on 36 (never 52..144).
        let mesh_intent = make_intent("DE", true, &[w1, w2]);
        let mp = plan(&mesh_intent, &devices, &telemetry, None, false);
        assert_eq!(mp.backhaul_channel, Some(36));
        assert!(!is_dfs_channel("5g", mp.backhaul_channel.unwrap()));
    }

    #[test]
    fn adjacency_separates_channels_and_steps_down_txpower() {
        let w1 = "010203040501";
        let w2 = "010203040502";
        let intent = make_intent("US", false, &[w1, w2]);
        let mut devices = BTreeMap::new();
        devices.insert(w1.to_string(), dual_band_dev());
        devices.insert(w2.to_string(), dual_band_dev());

        let w1_bssid_2g = format_mac(&client_bssid(w1, "radio0", "Home"));
        let w1_bssid_5g = format_mac(&client_bssid(w1, "radio1", "Home"));

        // Peer heard at -70 dBm on 2g (-> 12 dBm) and -60 dBm on 5g (-> 15 dBm).
        let telemetry = vec![WireTelemetry {
            wire_id: w2.to_string(),
            radios: vec![
                RadioTelemetry {
                    device: "wlan0".to_string(),
                    band: "2g".to_string(),
                    surveys: vec![],
                    neighbors: vec![NeighborObs {
                        bssid: w1_bssid_2g,
                        ssid: "Home".to_string(),
                        channel: 1,
                        freq_mhz: 2412,
                        band: "2g".to_string(),
                        signal_dbm: -70,
                    }],
                },
                RadioTelemetry {
                    device: "wlan1".to_string(),
                    band: "5g".to_string(),
                    surveys: vec![],
                    neighbors: vec![NeighborObs {
                        bssid: w1_bssid_5g,
                        ssid: "Home".to_string(),
                        channel: 36,
                        freq_mhz: 5180,
                        band: "5g".to_string(),
                        signal_dbm: -60,
                    }],
                },
            ],
        }];

        let p = plan(&intent, &devices, &telemetry, None, false);
        assert_eq!(p.assignments[w1]["radio0"].channel, 1);
        assert_eq!(p.assignments[w2]["radio0"].channel, 6);
        assert_eq!(p.assignments[w1]["radio0"].txpower_dbm, 12);
        assert_eq!(p.assignments[w2]["radio0"].txpower_dbm, 12);

        assert_eq!(p.assignments[w1]["radio1"].channel, 36);
        assert_eq!(p.assignments[w2]["radio1"].channel, 149);
        assert_eq!(p.assignments[w1]["radio1"].txpower_dbm, 15);
        assert_eq!(p.assignments[w2]["radio1"].txpower_dbm, 15);
    }

    #[test]
    fn hysteresis_holds_within_margin_and_force_overrides() {
        let w1 = "010203040501";
        let intent = make_intent("US", true, &[w1]);
        let mut devices = BTreeMap::new();
        devices.insert(w1.to_string(), dual_band_dev());

        let prev = plan(&intent, &devices, &[], None, false);
        assert_eq!(prev.backhaul_channel, Some(36));
        assert_eq!(prev.assignments[w1]["radio0"].channel, 1);

        // Busy% 10% -> penalty 100 (< HYSTERESIS_SCORE 150) keeps previous channels.
        let mild_telemetry = vec![WireTelemetry {
            wire_id: w1.to_string(),
            radios: vec![
                RadioTelemetry {
                    device: "radio0".to_string(),
                    band: "2g".to_string(),
                    surveys: vec![ChannelSurvey {
                        freq_mhz: 2412,
                        channel: 1,
                        in_use: true,
                        noise_dbm: None,
                        active_ms: 1000,
                        busy_ms: 100,
                        busy_pct: Some(10),
                    }],
                    neighbors: vec![],
                },
                RadioTelemetry {
                    device: "radio1".to_string(),
                    band: "5g".to_string(),
                    surveys: vec![ChannelSurvey {
                        freq_mhz: 5180,
                        channel: 36,
                        in_use: true,
                        noise_dbm: None,
                        active_ms: 1000,
                        busy_ms: 100,
                        busy_pct: Some(10),
                    }],
                    neighbors: vec![],
                },
            ],
        }];

        let held = plan(&intent, &devices, &mild_telemetry, Some(&prev), false);
        assert!(plan_assignments_equal(&prev, &held));

        // force = true bypasses hysteresis.
        let forced = plan(&intent, &devices, &mild_telemetry, Some(&prev), true);
        assert!(!plan_assignments_equal(&prev, &forced));
        assert_eq!(forced.backhaul_channel, Some(149));
        assert_eq!(forced.assignments[w1]["radio0"].channel, 6);

        // Strong busy% (25% -> penalty 250 >= 150) switches even when force = false.
        let heavy_telemetry = vec![WireTelemetry {
            wire_id: w1.to_string(),
            radios: vec![RadioTelemetry {
                device: "radio1".to_string(),
                band: "5g".to_string(),
                surveys: vec![ChannelSurvey {
                    freq_mhz: 5180,
                    channel: 36,
                    in_use: true,
                    noise_dbm: None,
                    active_ms: 1000,
                    busy_ms: 250,
                    busy_pct: Some(25),
                }],
                neighbors: vec![],
            }],
        }];
        let switched = plan(&intent, &devices, &heavy_telemetry, Some(&prev), false);
        assert_eq!(switched.backhaul_channel, Some(149));
        assert_eq!(switched.assignments[w1]["radio0"].channel, 1);
    }

    #[test]
    fn survey_json_deserializes_from_headwire_wifi_format() {
        let json = r#"{
            "wire_id": "010203040501",
            "radios": [{
                "device": "phy0-ap0",
                "band": "5g",
                "surveys": [{
                    "freq_mhz": 5180,
                    "channel": 36,
                    "in_use": true,
                    "noise_dbm": -91,
                    "active_ms": 1000,
                    "busy_ms": 200,
                    "busy_pct": 20
                }],
                "neighbors": [{
                    "bssid": "AA:BB:CC:DD:EE:FF",
                    "ssid": "Neighbor",
                    "channel": 36,
                    "freq_mhz": 5180,
                    "band": "5g",
                    "signal_dbm": -68
                }]
            }]
        }"#;
        let parsed: WireTelemetry = serde_json::from_str(json).unwrap();
        assert_eq!(parsed.wire_id, "010203040501");
        assert_eq!(parsed.radios[0].surveys[0].busy_pct, Some(20));
        assert_eq!(parsed.radios[0].neighbors[0].signal_dbm, -68);
    }

    #[test]
    fn six_ghz_psc_external_interference_and_order_determinism() {
        let w1 = "010203040501";
        let w2 = "010203040502";
        let w3 = "010203040503";
        let intent_a = make_intent("US", true, &[w1, w2, w3]);
        let intent_b = make_intent("US", true, &[w3, w1, w2]);
        let mut devices = BTreeMap::new();
        devices.insert(w1.to_string(), tri_band_dev());
        devices.insert(w2.to_string(), tri_band_dev());
        devices.insert(w3.to_string(), tri_band_dev());

        // Strong external AP on 6g channel 5 pushes backhaul off channel 5.
        // Site-owned backhaul MAC from w2 is ignored as external interference.
        let bh_w2 = format_mac(&backhaul_mac(w2).unwrap()).to_ascii_uppercase();
        let t1 = WireTelemetry {
            wire_id: w1.to_string(),
            radios: vec![RadioTelemetry {
                device: "radio2".to_string(),
                band: "6g".to_string(),
                surveys: vec![],
                neighbors: vec![
                    NeighborObs {
                        bssid: "de:ad:be:ef:00:01".to_string(),
                        ssid: "External6G".to_string(),
                        channel: 5,
                        freq_mhz: 5975,
                        band: "6g".to_string(),
                        signal_dbm: -45,
                    },
                    NeighborObs {
                        bssid: bh_w2,
                        ssid: render::backhaul_ssid("test-site"),
                        channel: 21,
                        freq_mhz: 6055,
                        band: "6g".to_string(),
                        signal_dbm: -30,
                    },
                ],
            }],
        };
        let t2 = WireTelemetry {
            wire_id: w2.to_string(),
            radios: vec![],
        };

        let p1 = plan(&intent_a, &devices, &[t1.clone(), t2.clone()], None, false);
        let p2 = plan(&intent_b, &devices, &[t2, t1], None, false);
        assert!(plan_assignments_equal(&p1, &p2));
        assert_eq!(p1.backhaul_band.as_deref(), Some("6g"));
        assert_eq!(p1.backhaul_channel, Some(21));
        assert_eq!(p1.assignments[w1]["radio2"].htmode, "HE80");
        assert!(CHANNELS_6G_PSC.contains(&p1.backhaul_channel.unwrap()));
    }
}
