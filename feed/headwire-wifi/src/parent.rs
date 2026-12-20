//! Deterministic, loop-free wireless backhaul parent selection (§5.4, §5.7).
//!
//! Zero tunables: all constants come directly from `headwire_proto::fabric`.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use headwire_proto::fabric::{
    HwAnnounce, FLAG_PARENT_ELIGIBLE, MAX_PATH_HOPS, MAX_WIRELESS_HOPS, REPARENT_HYSTERESIS,
    REPARENT_SCORE_MARGIN,
};
use serde::{Deserialize, Serialize};

use crate::config::fast_timers_enabled;

/// Fast hysteresis used strictly in prefixed host E2E tests (`HW_WIFI_FAST_TIMERS=1`).
const FAST_REPARENT_HYSTERESIS: Duration = Duration::from_millis(500);

/// One candidate backhaul AP observed during scanning.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanCandidate {
    pub bssid: String,
    pub freq_mhz: u32,
    pub rssi_dbm: i32,
    pub phy_rate_mbps: u32,
    pub downstream_count: u32,
    pub announce: HwAnnounce,
}

/// Ranked parent entry selected or held on standby by [`ParentSelector`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SelectedParent {
    pub bssid: String,
    pub wire_id: String,
    pub root_id: String,
    pub freq_mhz: u32,
    pub path_cost: u32,
    pub hop_count: u8,
    pub path: Vec<String>,
    pub score: u32,
    pub rssi_dbm: i32,
    pub phy_rate_mbps: u32,
    pub downstream_count: u32,
}

impl SelectedParent {
    /// Returns raw 6-byte `wire_id`.
    pub fn wire_id_bytes(&self) -> Option<[u8; 6]> {
        decode_hex6(&self.wire_id)
    }

    fn from_candidate(c: &ScanCandidate, score: u32) -> Self {
        let path_len = (c.announce.path_len as usize).min(MAX_PATH_HOPS);
        let path = c.announce.path[..path_len]
            .iter()
            .map(hex::encode)
            .collect();
        Self {
            bssid: c.bssid.to_ascii_lowercase(),
            wire_id: hex::encode(c.announce.wire_id),
            root_id: hex::encode(c.announce.root_id),
            freq_mhz: c.freq_mhz,
            path_cost: c.announce.path_cost,
            hop_count: c.announce.hop_count,
            path,
            score,
            rssi_dbm: c.rssi_dbm,
            phy_rate_mbps: c.phy_rate_mbps,
            downstream_count: c.downstream_count,
        }
    }
}

fn decode_hex6(s: &str) -> Option<[u8; 6]> {
    let raw = hex::decode(s.trim()).ok()?;
    if raw.len() != 6 {
        return None;
    }
    let mut out = [0u8; 6];
    out.copy_from_slice(&raw);
    Some(out)
}

/// Deterministic link cost from RSSI (dBm) and negotiated PHY rate (Mbps).
pub fn link_cost(rssi_dbm: i32, phy_rate_mbps: u32) -> u32 {
    let clamped_rssi = rssi_dbm.clamp(-95, -30);
    let rssi_penalty = ((-30 - clamped_rssi) as u32).saturating_mul(4);
    let rate_penalty = 12_000u32
        .checked_div(phy_rate_mbps)
        .map_or(400, |v| v.min(400));
    rssi_penalty.saturating_add(rate_penalty)
}

/// Deterministic load penalty discouraging fan-out onto one busy parent (§5.4).
pub fn load_penalty(downstream_count: u32) -> u32 {
    downstream_count.saturating_mul(50)
}

/// Total parent selection score (lower is better, §5.4).
pub fn candidate_score(c: &ScanCandidate) -> u32 {
    c.announce
        .path_cost
        .saturating_add(link_cost(c.rssi_dbm, c.phy_rate_mbps))
        .saturating_add(load_penalty(c.downstream_count))
}

/// Deterministic parent selector with loop rejection, 2-hop cap, standby ranking,
/// and 10 s re-parenting hysteresis (§5.4, §5.7).
#[derive(Debug, Clone)]
pub struct ParentSelector {
    local_wire_id: [u8; 6],
    site_id8: [u8; 8],
    hysteresis: Duration,
    score_margin: u32,
    incumbent: Option<SelectedParent>,
    standby: Vec<SelectedParent>,
    challenger: Option<([u8; 6], Instant)>,
}

impl ParentSelector {
    /// Creates a selector using exact specification timers (`REPARENT_HYSTERESIS` = 10 s).
    pub fn new(local_wire_id: [u8; 6], site_id8: [u8; 8]) -> Self {
        Self {
            local_wire_id,
            site_id8,
            hysteresis: REPARENT_HYSTERESIS,
            score_margin: REPARENT_SCORE_MARGIN,
            incumbent: None,
            standby: Vec::new(),
            challenger: None,
        }
    }

    /// Creates a selector using `FAST_REPARENT_HYSTERESIS` strictly when
    /// `HW_PREFIX` is non-empty and `HW_WIFI_FAST_TIMERS=1`.
    pub fn from_env(local_wire_id: [u8; 6], site_id8: [u8; 8], is_prefixed: bool) -> Self {
        let mut sel = Self::new(local_wire_id, site_id8);
        if fast_timers_enabled(is_prefixed) {
            sel.hysteresis = FAST_REPARENT_HYSTERESIS;
        }
        sel
    }

    /// Overrides the hysteresis duration (unit tests).
    pub fn with_hysteresis(mut self, hysteresis: Duration) -> Self {
        self.hysteresis = hysteresis;
        self
    }

    /// Returns the currently selected parent, if any.
    pub fn incumbent(&self) -> Option<&SelectedParent> {
        self.incumbent.as_ref()
    }

    /// Returns the pre-ranked standby candidates excluding the incumbent.
    pub fn standby(&self) -> &[SelectedParent] {
        &self.standby
    }

    /// Clears incumbent, standby, and challenger state (e.g. when meshing is disabled).
    pub fn clear(&mut self) {
        self.incumbent = None;
        self.standby.clear();
        self.challenger = None;
    }

    /// Returns true iff `c` satisfies all §5.4 and §5.7 hard eligibility rules.
    pub fn is_eligible(&self, c: &ScanCandidate) -> bool {
        let ann = &c.announce;
        if ann.site_id != self.site_id8 {
            return false;
        }
        if !ann.has_flag(FLAG_PARENT_ELIGIBLE) {
            return false;
        }
        if !ann.is_finite_cost() {
            return false;
        }
        if ann.wire_id == self.local_wire_id {
            return false;
        }
        if ann.contains_in_path(&self.local_wire_id) {
            return false;
        }
        if ann.hop_count >= MAX_WIRELESS_HOPS {
            return false;
        }
        true
    }

    /// Evaluates a scan snapshot at `now`.
    ///
    /// Returns `Some(selected)` when the selected parent **changed** (initial
    /// pick, immediate fallback after losing incumbent, or re-parent after
    /// sustained margin), or `None` when the incumbent stayed the same (its
    /// advertised cost/hop/path metrics are still refreshed in place) or no
    /// eligible parent exists.
    pub fn update(&mut self, candidates: &[ScanCandidate], now: Instant) -> Option<SelectedParent> {
        // Deduplicate by parent wire_id, keeping the lowest-score BSSID.
        let mut best_by_wire: BTreeMap<[u8; 6], SelectedParent> = BTreeMap::new();
        for c in candidates {
            if !self.is_eligible(c) {
                continue;
            }
            let score = candidate_score(c);
            let sel = SelectedParent::from_candidate(c, score);
            let wid = c.announce.wire_id;
            match best_by_wire.get(&wid) {
                Some(prev) if (prev.score, &prev.bssid) <= (sel.score, &sel.bssid) => {}
                _ => {
                    best_by_wire.insert(wid, sel);
                }
            }
        }

        let mut ranked: Vec<SelectedParent> = best_by_wire.into_values().collect();
        ranked.sort_by(|a, b| {
            a.score
                .cmp(&b.score)
                .then_with(|| a.wire_id.cmp(&b.wire_id))
                .then_with(|| a.bssid.cmp(&b.bssid))
        });

        if ranked.is_empty() {
            self.clear();
            return None;
        }

        let Some(ref prev_incumbent) = self.incumbent else {
            let chosen = ranked.remove(0);
            self.incumbent = Some(chosen.clone());
            self.standby = ranked;
            self.challenger = None;
            return Some(chosen);
        };

        // Check if incumbent is still eligible in the latest scan.
        let Some(cur_pos) = ranked
            .iter()
            .position(|r| r.wire_id == prev_incumbent.wire_id)
        else {
            // Parent loss / became ineligible / formed loop: fail over immediately
            // to the highest-ranked standby candidate (§5.4).
            let chosen = ranked.remove(0);
            self.incumbent = Some(chosen.clone());
            self.standby = ranked;
            self.challenger = None;
            return Some(chosen);
        };

        let cur = ranked[cur_pos].clone();
        let best = ranked[0].clone();
        let bssid_changed = cur.bssid != prev_incumbent.bssid;

        // Refresh incumbent metrics even if we stay on the same parent.
        self.incumbent = Some(cur.clone());

        if best.wire_id != cur.wire_id && best.score.saturating_add(self.score_margin) <= cur.score
        {
            let best_wid = best.wire_id_bytes().unwrap_or([0u8; 6]);
            match self.challenger {
                Some((chal_wid, since)) if chal_wid == best_wid => {
                    if now.saturating_duration_since(since) >= self.hysteresis {
                        let chosen = ranked.remove(0);
                        self.incumbent = Some(chosen.clone());
                        self.standby = ranked;
                        self.challenger = None;
                        return Some(chosen);
                    }
                }
                _ => {
                    self.challenger = Some((best_wid, now));
                }
            }
        } else {
            self.challenger = None;
        }

        self.standby = ranked
            .into_iter()
            .filter(|r| r.wire_id != cur.wire_id)
            .collect();

        if bssid_changed {
            Some(cur)
        } else {
            None
        }
    }

    /// Removes the incumbent immediately (e.g. association refused or lost) and
    /// promotes the highest-ranked standby candidate if available.
    pub fn drop_incumbent(&mut self) -> Option<SelectedParent> {
        self.challenger = None;
        if self.standby.is_empty() {
            self.incumbent = None;
            return None;
        }
        let next = self.standby.remove(0);
        self.incumbent = Some(next.clone());
        Some(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use headwire_proto::fabric::{FLAG_GATEWAY_ELIGIBLE, PATH_COST_NONE};

    const SITE: [u8; 8] = [1, 2, 3, 4, 5, 6, 7, 8];
    const LOCAL: [u8; 6] = [0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0x01];
    const P1: [u8; 6] = [0x01, 0x02, 0x03, 0x04, 0x05, 0x01];
    const P2: [u8; 6] = [0x01, 0x02, 0x03, 0x04, 0x05, 0x02];
    const P3: [u8; 6] = [0x01, 0x02, 0x03, 0x04, 0x05, 0x03];

    #[allow(clippy::too_many_arguments)]
    fn make_candidate(
        wire_id: [u8; 6],
        site_id: [u8; 8],
        flags: u16,
        path_cost: u32,
        hop_count: u8,
        path: &[[u8; 6]],
        rssi_dbm: i32,
        phy_rate_mbps: u32,
        downstream_count: u32,
    ) -> ScanCandidate {
        let mut arr = [[0u8; 6]; MAX_PATH_HOPS];
        for (i, hop) in path.iter().take(MAX_PATH_HOPS).enumerate() {
            arr[i] = *hop;
        }
        ScanCandidate {
            bssid: format!(
                "02:00:00:{:02x}:{:02x}:{:02x}",
                wire_id[3], wire_id[4], wire_id[5]
            ),
            freq_mhz: 5180,
            rssi_dbm,
            phy_rate_mbps,
            downstream_count,
            announce: HwAnnounce {
                flags,
                wire_id,
                root_id: P1,
                site_id,
                path_cost,
                wires_version: 1,
                hop_count,
                path_len: path.len().min(MAX_PATH_HOPS) as u8,
                path: arr,
            },
        }
    }

    #[test]
    fn hard_filters_reject_invalid_candidates() {
        let mut sel = ParentSelector::new(LOCAL, SITE);
        let t0 = Instant::now();
        let bad = vec![
            // Wrong site
            make_candidate(P1, [9; 8], FLAG_PARENT_ELIGIBLE, 10, 0, &[P1], -50, 866, 0),
            // Not parent_eligible
            make_candidate(P1, SITE, FLAG_GATEWAY_ELIGIBLE, 10, 0, &[P1], -50, 866, 0),
            // Infinite path cost
            make_candidate(
                P1,
                SITE,
                FLAG_PARENT_ELIGIBLE,
                PATH_COST_NONE,
                0,
                &[P1],
                -50,
                866,
                0,
            ),
            // Self
            make_candidate(
                LOCAL,
                SITE,
                FLAG_PARENT_ELIGIBLE,
                10,
                0,
                &[LOCAL],
                -40,
                866,
                0,
            ),
            // Loop (local in path[])
            make_candidate(
                P2,
                SITE,
                FLAG_PARENT_ELIGIBLE,
                10,
                1,
                &[P2, LOCAL],
                -45,
                866,
                0,
            ),
            // Exceeds 2 wireless hops (hop_count == 2 would make child hop 3)
            make_candidate(
                P3,
                SITE,
                FLAG_PARENT_ELIGIBLE,
                10,
                2,
                &[P3, P2],
                -45,
                866,
                0,
            ),
        ];
        assert!(sel.update(&bad, t0).is_none());
        assert!(sel.incumbent().is_none());
        assert!(sel.standby().is_empty());

        // hop_count == 1 is allowed (child becomes hop 2).
        let ok = vec![make_candidate(
            P3,
            SITE,
            FLAG_PARENT_ELIGIBLE,
            1010,
            1,
            &[P3, P1],
            -55,
            866,
            0,
        )];
        let picked = sel.update(&ok, t0).unwrap();
        assert_eq!(picked.wire_id, hex::encode(P3));
        assert_eq!(picked.hop_count, 1);
    }

    #[test]
    fn scoring_prefers_lower_cost_stronger_signal_and_lower_load() {
        let mut sel = ParentSelector::new(LOCAL, SITE);
        let t0 = Instant::now();
        let c_busy = make_candidate(P1, SITE, FLAG_PARENT_ELIGIBLE, 10, 0, &[P1], -55, 866, 6);
        let c_far = make_candidate(P2, SITE, FLAG_PARENT_ELIGIBLE, 1010, 1, &[P2], -40, 866, 0);
        let c_best = make_candidate(P3, SITE, FLAG_PARENT_ELIGIBLE, 10, 0, &[P3], -55, 866, 0);

        let chosen = sel.update(&[c_busy, c_far, c_best], t0).unwrap();
        assert_eq!(chosen.wire_id, hex::encode(P3));
        assert_eq!(sel.standby().len(), 2);
        assert_eq!(sel.standby()[0].wire_id, hex::encode(P1));
        assert_eq!(sel.standby()[1].wire_id, hex::encode(P2));
    }

    #[test]
    fn reparent_hysteresis_and_margin_and_immediate_loss_fallback() {
        let mut sel = ParentSelector::new(LOCAL, SITE);
        let t0 = Instant::now();

        let p1_initial = make_candidate(P1, SITE, FLAG_PARENT_ELIGIBLE, 500, 0, &[P1], -70, 300, 2);
        let p2_close = make_candidate(P2, SITE, FLAG_PARENT_ELIGIBLE, 460, 0, &[P2], -70, 300, 2);
        let p3_standby = make_candidate(P3, SITE, FLAG_PARENT_ELIGIBLE, 550, 0, &[P3], -70, 300, 0);

        // Initial pick: P2 has slightly lower score so start with P1 alone.
        let init = sel.update(std::slice::from_ref(&p1_initial), t0).unwrap();
        assert_eq!(init.wire_id, hex::encode(P1));

        // Challenger within margin does NOT trigger switch even after 10 s.
        assert!(sel
            .update(
                &[p1_initial.clone(), p2_close.clone()],
                t0 + Duration::from_secs(1)
            )
            .is_none());
        assert!(sel
            .update(
                &[p1_initial.clone(), p2_close],
                t0 + Duration::from_secs(15)
            )
            .is_none());
        assert_eq!(sel.incumbent().unwrap().wire_id, hex::encode(P1));

        // Strong challenger beating margin starts 10 s hysteresis timer.
        let p2_better = make_candidate(P2, SITE, FLAG_PARENT_ELIGIBLE, 10, 0, &[P2], -45, 866, 0);
        assert!(sel
            .update(
                &[p1_initial.clone(), p2_better.clone(), p3_standby.clone()],
                t0 + Duration::from_secs(20)
            )
            .is_none());
        assert!(sel
            .update(
                &[p1_initial.clone(), p2_better.clone(), p3_standby.clone()],
                t0 + Duration::from_secs(29)
            )
            .is_none());
        assert_eq!(sel.incumbent().unwrap().wire_id, hex::encode(P1));

        // At t0+30 (10 s sustained), switches to P2.
        let switched = sel
            .update(
                &[p1_initial, p2_better.clone(), p3_standby.clone()],
                t0 + Duration::from_secs(30),
            )
            .unwrap();
        assert_eq!(switched.wire_id, hex::encode(P2));
        assert_eq!(sel.standby()[0].wire_id, hex::encode(P3));

        // Loss of P2 triggers immediate failover to pre-ranked standby P3.
        let fallback = sel
            .update(&[p3_standby], t0 + Duration::from_secs(31))
            .unwrap();
        assert_eq!(fallback.wire_id, hex::encode(P3));

        // Disappearing all candidates clears incumbent.
        assert!(sel.update(&[], t0 + Duration::from_secs(32)).is_none());
        assert!(sel.incumbent().is_none());
    }
}
