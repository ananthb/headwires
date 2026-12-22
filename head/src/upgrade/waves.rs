//! Tree depth calculation and deepest-first wave ordering (design §8).
//!
//! Never upgrades a parent before any of its children:
//! - root / gateway nodes sit at depth `0` (last non-HEAD wave)
//! - each child sits at `parent_depth + 1`
//! - unreachable/orphan and cyclic nodes are pushed deeper than all connected nodes
//! - regular WIRE waves are emitted strictly deepest depth first, deterministically sorted within each wave
//! - co-hosted follower HEADs follow regular WIREs, strictly one per wave (deepest first)
//! - the co-hosted Raft leader HEAD runs alone in the final wave.

use std::collections::{BTreeMap, HashMap, HashSet};

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};

/// Topology and image-selection metadata for a single WIRE participating in an upgrade.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireNode {
    pub wire_id: String,
    #[serde(default)]
    pub parent_id: Option<String>,
    #[serde(default)]
    pub is_root: bool,
    #[serde(default)]
    pub hop_count: u8,
    #[serde(default)]
    pub target: Option<String>,
    #[serde(default)]
    pub profile: Option<String>,
    #[serde(default)]
    pub current_version: Option<String>,
    #[serde(default)]
    pub head_node_id: Option<u64>,
    #[serde(default)]
    pub is_head: bool,
    #[serde(default)]
    pub is_raft_leader: bool,
}

/// One parallelizable upgrade wave containing WIREs at the same tree depth,
/// or a single serialized co-hosted HEAD node (`head_role` = `"follower"` or `"leader"`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpgradeWave {
    pub wave: usize,
    pub depth: usize,
    pub wire_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_role: Option<String>,
}

#[derive(Clone, Copy)]
enum DepthStatus {
    Connected(usize),
    Unreachable(usize),
}

fn resolve_depth<'a>(
    id: &'a str,
    by_id: &BTreeMap<&'a str, &'a WireNode>,
    memo: &mut HashMap<&'a str, DepthStatus>,
    visiting: &mut HashSet<&'a str>,
) -> DepthStatus {
    if let Some(existing) = memo.get(id) {
        return match existing {
            DepthStatus::Connected(d) => DepthStatus::Connected(*d),
            DepthStatus::Unreachable(offset) => DepthStatus::Unreachable(*offset),
        };
    }

    let Some(node) = by_id.get(id).copied() else {
        return DepthStatus::Unreachable(0);
    };

    let status = if node.is_root {
        DepthStatus::Connected(0)
    } else {
        match node.parent_id.as_deref() {
            None => {
                if node.hop_count == 0 {
                    DepthStatus::Connected(0)
                } else {
                    // Detached node advertising a non-zero hop count with no parent.
                    DepthStatus::Unreachable(1)
                }
            }
            Some(pid) if pid == id => DepthStatus::Unreachable(1),
            Some(pid) => {
                if !by_id.contains_key(pid) || !visiting.insert(id) {
                    DepthStatus::Unreachable(1)
                } else {
                    let parent_status = resolve_depth(pid, by_id, memo, visiting);
                    visiting.remove(id);
                    match parent_status {
                        DepthStatus::Connected(d) => DepthStatus::Connected(d.saturating_add(1)),
                        DepthStatus::Unreachable(offset) => {
                            DepthStatus::Unreachable(offset.saturating_add(1))
                        }
                    }
                }
            }
        }
    };

    memo.insert(id, status);
    status
}

/// Computes deepest-first upgrade waves from `parent_id` links.
///
/// Connected roots sit at depth `0` (final regular wave). Orphaned, detached, and cyclic
/// nodes are placed strictly deeper than all connected nodes so they never block
/// or precede connected gateways. `wire_ids` inside each regular wave are sorted lexicographically.
///
/// Co-hosted follower HEADs follow all regular WIRE waves strictly one per wave (sorted by
/// descending depth, then ascending `wire_id`). Any co-hosted Raft leader HEAD runs alone
/// in the final wave.
pub fn compute_waves(nodes: &[WireNode]) -> Vec<UpgradeWave> {
    if nodes.is_empty() {
        return Vec::new();
    }

    let mut by_id: BTreeMap<&str, &WireNode> = BTreeMap::new();
    for node in nodes {
        by_id.entry(node.wire_id.as_str()).or_insert(node);
    }

    let mut memo: HashMap<&str, DepthStatus> = HashMap::with_capacity(by_id.len());
    let mut visiting: HashSet<&str> = HashSet::new();

    for &id in by_id.keys() {
        visiting.clear();
        let _ = resolve_depth(id, &by_id, &mut memo, &mut visiting);
    }

    let max_connected_depth = memo
        .values()
        .filter_map(|s| match s {
            DepthStatus::Connected(d) => Some(*d),
            DepthStatus::Unreachable(_) => None,
        })
        .max()
        .unwrap_or(0);

    let resolved_depth = |id: &str| match memo.get(id) {
        Some(DepthStatus::Connected(d)) => *d,
        Some(DepthStatus::Unreachable(offset)) => {
            max_connected_depth.saturating_add((*offset).max(1))
        }
        None => max_connected_depth.saturating_add(1),
    };

    let mut by_depth: BTreeMap<usize, Vec<String>> = BTreeMap::new();
    let mut follower_heads: Vec<(usize, String)> = Vec::new();
    let mut leader_heads: Vec<(usize, String)> = Vec::new();

    for (&id, &node) in &by_id {
        let depth = resolved_depth(id);
        if node.is_head {
            if node.is_raft_leader {
                leader_heads.push((depth, id.to_string()));
            } else {
                follower_heads.push((depth, id.to_string()));
            }
        } else {
            by_depth.entry(depth).or_default().push(id.to_string());
        }
    }

    let mut waves = Vec::with_capacity(by_depth.len() + follower_heads.len() + leader_heads.len());
    for (depth, mut wire_ids) in by_depth.into_iter().rev() {
        wire_ids.sort();
        waves.push(UpgradeWave {
            wave: waves.len(),
            depth,
            wire_ids,
            head_role: None,
        });
    }

    follower_heads.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    for (depth, wid) in follower_heads {
        waves.push(UpgradeWave {
            wave: waves.len(),
            depth,
            wire_ids: vec![wid],
            head_role: Some("follower".to_string()),
        });
    }

    leader_heads.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    for (depth, wid) in leader_heads {
        waves.push(UpgradeWave {
            wave: waves.len(),
            depth,
            wire_ids: vec![wid],
            head_role: Some("leader".to_string()),
        });
    }

    waves
}

/// Verifies §8 wave ordering invariants:
/// 1. Wave indices are contiguous `0..waves.len()`, non-empty, and regular waves strictly decrease in depth.
/// 2. Every WIRE in `nodes` appears in exactly one wave (no duplicates, no missing, no extras).
/// 3. HEAD waves contain strictly one HEAD node each, follow all regular WIRE waves, and place any
///    Raft leader HEAD strictly in the final wave.
/// 4. No parent ever appears in an earlier or equal wave than any of its children (except a HEAD parent
///    whose child is the Raft leader, which must go last after stepping down).
pub fn verify_wave_order(waves: &[UpgradeWave], nodes: &[WireNode]) -> Result<()> {
    let mut expected_ids: BTreeMap<&str, &WireNode> = BTreeMap::new();
    for n in nodes {
        expected_ids.entry(n.wire_id.as_str()).or_insert(n);
    }

    let mut wire_wave: HashMap<&str, usize> = HashMap::with_capacity(expected_ids.len());
    let mut prev_depth: Option<usize> = None;
    let mut seen_head_wave = false;
    let mut seen_leader_wave: Option<usize> = None;

    for (expected_idx, w) in waves.iter().enumerate() {
        if w.wave != expected_idx {
            bail!(
                "wave index mismatch: expected {expected_idx}, got {}",
                w.wave
            );
        }
        if w.wire_ids.is_empty() {
            bail!("wave {} is empty", w.wave);
        }

        match w.head_role.as_deref() {
            None => {
                if seen_head_wave {
                    bail!("non-HEAD wave {} cannot follow a HEAD wave", w.wave);
                }
                if let Some(pd) = prev_depth {
                    if w.depth >= pd {
                        bail!(
                            "wave depths must strictly decrease: wave {} has depth {} after depth {pd}",
                            w.wave,
                            w.depth
                        );
                    }
                }
                prev_depth = Some(w.depth);
            }
            Some("follower") => {
                if seen_leader_wave.is_some() {
                    bail!(
                        "follower HEAD wave {} cannot follow leader HEAD wave",
                        w.wave
                    );
                }
                seen_head_wave = true;
                if w.wire_ids.len() != 1 {
                    bail!(
                        "HEAD wave {} must contain exactly one wire (got {})",
                        w.wave,
                        w.wire_ids.len()
                    );
                }
            }
            Some("leader") => {
                if seen_leader_wave.is_some() {
                    bail!(
                        "multiple leader HEAD waves are not allowed (wave {})",
                        w.wave
                    );
                }
                seen_head_wave = true;
                seen_leader_wave = Some(w.wave);
                if w.wire_ids.len() != 1 {
                    bail!(
                        "HEAD wave {} must contain exactly one wire (got {})",
                        w.wave,
                        w.wire_ids.len()
                    );
                }
            }
            Some(other) => {
                bail!("wave {} has unknown head_role '{other}'", w.wave);
            }
        }

        for wid in &w.wire_ids {
            let Some(&node) = expected_ids.get(wid.as_str()) else {
                bail!("wave {} contains unknown wire_id '{wid}'", w.wave);
            };
            match w.head_role.as_deref() {
                None if node.is_head => {
                    bail!(
                        "HEAD wire_id '{wid}' cannot appear in non-HEAD wave {}",
                        w.wave
                    );
                }
                Some("follower") if !node.is_head || node.is_raft_leader => {
                    bail!("wire_id '{wid}' is not a follower HEAD in wave {}", w.wave);
                }
                Some("leader") if !node.is_head || !node.is_raft_leader => {
                    bail!(
                        "wire_id '{wid}' is not the Raft leader HEAD in wave {}",
                        w.wave
                    );
                }
                _ => {}
            }
            if let Some(prev) = wire_wave.insert(wid.as_str(), w.wave) {
                bail!(
                    "wire_id '{wid}' appears in multiple waves ({prev} and {})",
                    w.wave
                );
            }
        }
    }

    if let Some(lw) = seen_leader_wave {
        if lw + 1 != waves.len() {
            bail!("leader HEAD wave {lw} must be the final wave");
        }
    }

    for &wid in expected_ids.keys() {
        if !wire_wave.contains_key(wid) {
            bail!("wire_id '{wid}' is missing from upgrade waves");
        }
    }

    for (&wid, node) in &expected_ids {
        if node.is_root {
            continue;
        }
        if let Some(pid) = node.parent_id.as_deref() {
            if let Some(&parent_node) = expected_ids.get(pid) {
                if parent_node.is_head && node.is_raft_leader {
                    continue;
                }
                let parent_wave = wire_wave[pid];
                let child_wave = wire_wave[wid];
                if parent_wave <= child_wave {
                    bail!(
                        "invalid wave order: parent '{pid}' (wave {parent_wave}) is scheduled before or with child '{wid}' (wave {child_wave})"
                    );
                }
            }
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(wire_id: &str, parent_id: Option<&str>, is_root: bool, hop_count: u8) -> WireNode {
        WireNode {
            wire_id: wire_id.to_string(),
            parent_id: parent_id.map(str::to_string),
            is_root,
            hop_count,
            target: Some("mediatek/filogic".to_string()),
            profile: Some("glinet_gl-mt3000".to_string()),
            current_version: Some("25.12.5".to_string()),
            head_node_id: None,
            is_head: false,
            is_raft_leader: false,
        }
    }

    fn head_node(
        wire_id: &str,
        parent_id: Option<&str>,
        is_root: bool,
        hop_count: u8,
        head_node_id: u64,
        is_raft_leader: bool,
    ) -> WireNode {
        WireNode {
            wire_id: wire_id.to_string(),
            parent_id: parent_id.map(str::to_string),
            is_root,
            hop_count,
            target: Some("mediatek/filogic".to_string()),
            profile: Some("glinet_gl-mt3000".to_string()),
            current_version: Some("25.12.5".to_string()),
            head_node_id: Some(head_node_id),
            is_head: true,
            is_raft_leader,
        }
    }

    #[test]
    fn empty_nodes_yields_empty_waves() {
        let waves = compute_waves(&[]);
        assert!(waves.is_empty());
        verify_wave_order(&waves, &[]).unwrap();
    }

    #[test]
    fn multi_level_tree_orders_deepest_first_gateway_last() {
        let nodes = vec![
            node("gw", None, true, 0),
            node("hop1-b", Some("gw"), false, 1),
            node("hop1-a", Some("gw"), false, 1),
            node("hop2-b", Some("hop1-b"), false, 2),
            node("hop2-a", Some("hop1-a"), false, 2),
            node("hop3-leaf", Some("hop2-a"), false, 3),
        ];

        let waves = compute_waves(&nodes);
        assert_eq!(waves.len(), 4);
        assert_eq!(
            waves[0],
            UpgradeWave {
                wave: 0,
                depth: 3,
                wire_ids: vec!["hop3-leaf".into()],
                head_role: None,
            }
        );
        assert_eq!(
            waves[1],
            UpgradeWave {
                wave: 1,
                depth: 2,
                wire_ids: vec!["hop2-a".into(), "hop2-b".into()],
                head_role: None,
            }
        );
        assert_eq!(
            waves[2],
            UpgradeWave {
                wave: 2,
                depth: 1,
                wire_ids: vec!["hop1-a".into(), "hop1-b".into()],
                head_role: None,
            }
        );
        assert_eq!(
            waves[3],
            UpgradeWave {
                wave: 3,
                depth: 0,
                wire_ids: vec!["gw".into()],
                head_role: None,
            }
        );

        verify_wave_order(&waves, &nodes).unwrap();
    }

    #[test]
    fn verify_wave_order_rejects_parent_before_child_and_duplicates() {
        let nodes = vec![
            node("gw", None, true, 0),
            node("leaf", Some("gw"), false, 1),
        ];

        let inverted = vec![
            UpgradeWave {
                wave: 0,
                depth: 1,
                wire_ids: vec!["gw".into()],
                head_role: None,
            },
            UpgradeWave {
                wave: 1,
                depth: 0,
                wire_ids: vec!["leaf".into()],
                head_role: None,
            },
        ];
        assert!(verify_wave_order(&inverted, &nodes).is_err());

        let same_wave = vec![UpgradeWave {
            wave: 0,
            depth: 0,
            wire_ids: vec!["gw".into(), "leaf".into()],
            head_role: None,
        }];
        assert!(verify_wave_order(&same_wave, &nodes).is_err());

        let duplicate = vec![
            UpgradeWave {
                wave: 0,
                depth: 1,
                wire_ids: vec!["leaf".into()],
                head_role: None,
            },
            UpgradeWave {
                wave: 1,
                depth: 0,
                wire_ids: vec!["gw".into(), "leaf".into()],
                head_role: None,
            },
        ];
        assert!(verify_wave_order(&duplicate, &nodes).is_err());

        let missing = vec![UpgradeWave {
            wave: 0,
            depth: 0,
            wire_ids: vec!["gw".into()],
            head_role: None,
        }];
        assert!(verify_wave_order(&missing, &nodes).is_err());
    }

    #[test]
    fn cluster_heads_serialize_followers_then_leader_last() {
        let nodes = vec![
            head_node("head-1", None, true, 0, 1, true),
            head_node("head-2", Some("head-1"), false, 1, 2, false),
            head_node("head-3", Some("head-2"), false, 2, 3, false),
            node("leaf-a", Some("head-3"), false, 3),
            node("leaf-b", Some("head-2"), false, 2),
        ];

        let waves = compute_waves(&nodes);
        assert_eq!(waves.len(), 5);
        assert_eq!(
            waves[0],
            UpgradeWave {
                wave: 0,
                depth: 3,
                wire_ids: vec!["leaf-a".into()],
                head_role: None,
            }
        );
        assert_eq!(
            waves[1],
            UpgradeWave {
                wave: 1,
                depth: 2,
                wire_ids: vec!["leaf-b".into()],
                head_role: None,
            }
        );
        assert_eq!(
            waves[2],
            UpgradeWave {
                wave: 2,
                depth: 2,
                wire_ids: vec!["head-3".into()],
                head_role: Some("follower".into()),
            }
        );
        assert_eq!(
            waves[3],
            UpgradeWave {
                wave: 3,
                depth: 1,
                wire_ids: vec!["head-2".into()],
                head_role: Some("follower".into()),
            }
        );
        assert_eq!(
            waves[4],
            UpgradeWave {
                wave: 4,
                depth: 0,
                wire_ids: vec!["head-1".into()],
                head_role: Some("leader".into()),
            }
        );

        verify_wave_order(&waves, &nodes).unwrap();

        // Also valid when the Raft leader HEAD is a child of a follower HEAD (leader steps down and goes last).
        let child_leader_nodes = vec![
            head_node("head-2", None, true, 0, 2, false),
            head_node("head-3", Some("head-2"), false, 1, 3, false),
            head_node("head-1", Some("head-3"), false, 2, 1, true),
            node("leaf", Some("head-1"), false, 3),
        ];
        let child_leader_waves = compute_waves(&child_leader_nodes);
        verify_wave_order(&child_leader_waves, &child_leader_nodes).unwrap();
        assert_eq!(
            child_leader_waves.last().unwrap().wire_ids,
            vec!["head-1".to_string()]
        );
        assert_eq!(
            child_leader_waves.last().unwrap().head_role.as_deref(),
            Some("leader")
        );
    }

    #[test]
    fn verify_wave_order_rejects_parallel_heads_and_early_leader() {
        let nodes = vec![
            head_node("head-1", None, true, 0, 1, true),
            head_node("head-2", Some("head-1"), false, 1, 2, false),
            head_node("head-3", Some("head-1"), false, 1, 3, false),
        ];

        // Two follower HEADs in the same wave must be rejected.
        let parallel_heads = vec![
            UpgradeWave {
                wave: 0,
                depth: 1,
                wire_ids: vec!["head-2".into(), "head-3".into()],
                head_role: Some("follower".into()),
            },
            UpgradeWave {
                wave: 1,
                depth: 0,
                wire_ids: vec!["head-1".into()],
                head_role: Some("leader".into()),
            },
        ];
        assert!(verify_wave_order(&parallel_heads, &nodes).is_err());

        // Leader HEAD scheduled before a follower HEAD must be rejected.
        let leader_before_follower = vec![
            UpgradeWave {
                wave: 0,
                depth: 1,
                wire_ids: vec!["head-2".into()],
                head_role: Some("follower".into()),
            },
            UpgradeWave {
                wave: 1,
                depth: 0,
                wire_ids: vec!["head-1".into()],
                head_role: Some("leader".into()),
            },
            UpgradeWave {
                wave: 2,
                depth: 1,
                wire_ids: vec!["head-3".into()],
                head_role: Some("follower".into()),
            },
        ];
        assert!(verify_wave_order(&leader_before_follower, &nodes).is_err());

        // HEAD placed in a regular wave must be rejected.
        let head_in_regular_wave = vec![
            UpgradeWave {
                wave: 0,
                depth: 1,
                wire_ids: vec!["head-2".into()],
                head_role: None,
            },
            UpgradeWave {
                wave: 1,
                depth: 1,
                wire_ids: vec!["head-3".into()],
                head_role: Some("follower".into()),
            },
            UpgradeWave {
                wave: 2,
                depth: 0,
                wire_ids: vec!["head-1".into()],
                head_role: Some("leader".into()),
            },
        ];
        assert!(verify_wave_order(&head_in_regular_wave, &nodes).is_err());
    }

    #[test]
    fn orphan_and_cycle_handling_places_unreachable_deeper_than_connected() {
        let nodes = vec![
            node("gw", None, true, 0),
            node("hop1", Some("gw"), false, 1),
            node("orphan", Some("missing-parent"), false, 1),
            node("orphan-child", Some("orphan"), false, 2),
            node("cyc-a", Some("cyc-b"), false, 1),
            node("cyc-b", Some("cyc-a"), false, 1),
        ];

        let waves = compute_waves(&nodes);
        // Gateway must be strictly last (wave len - 1, depth 0).
        let last = waves.last().unwrap();
        assert_eq!(last.depth, 0);
        assert_eq!(last.wire_ids, vec!["gw".to_string()]);

        // Connected child hop1 must precede gw, and orphans/cycles must precede hop1.
        let pos = |id: &str| {
            waves
                .iter()
                .find(|w| w.wire_ids.contains(&id.to_string()))
                .unwrap()
                .wave
        };
        assert!(pos("orphan-child") < pos("orphan"));
        assert!(pos("orphan") < pos("hop1"));
        assert!(pos("cyc-a") < pos("hop1"));
        assert!(pos("cyc-b") < pos("hop1"));
        assert!(pos("hop1") < pos("gw"));

        // verify_wave_order rejects cycles (no valid strict ordering between cyc-a and cyc-b),
        // while orphan + orphan-child without the cycle pass cleanly.
        assert!(verify_wave_order(&waves, &nodes).is_err());

        let orphan_only = vec![
            node("gw", None, true, 0),
            node("hop1", Some("gw"), false, 1),
            node("orphan", Some("missing-parent"), false, 1),
            node("orphan-child", Some("orphan"), false, 2),
        ];
        let orphan_waves = compute_waves(&orphan_only);
        verify_wave_order(&orphan_waves, &orphan_only).unwrap();
    }
}
