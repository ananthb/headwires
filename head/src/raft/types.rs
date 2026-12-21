//! Core Raft types, commands, responses, snapshot payload, and cluster-size checks (§7.4).

use std::collections::BTreeSet;
use std::fmt;
use std::io::Cursor;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::intent::{Intent, IntentSnapshot};
use crate::registry::RegistrySnapshot;
use crate::rf::{RfPlan, RfPlanSnapshot};

/// Default TCP port for inter-HEAD Raft RPCs and write forwarding (§7.4).
pub const DEFAULT_RAFT_PORT: u16 = 7789;

/// Maximum odd voter count supported by the Raft cluster (§7.4).
pub const MAX_CLUSTER_VOTERS: usize = 7;

/// Returned when a write cannot commit because no Raft leader or quorum is available.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct NoQuorumError(pub String);

/// Returned when a membership change would produce an unsupported voter count.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct InvalidClusterSizeError(pub String);

/// Enforces the odd-sized Raft voter rule: only 1, 3, 5, or 7 voters are allowed (§7.4).
pub fn validate_cluster_size(voter_count: usize) -> Result<()> {
    match voter_count {
        1 | 3 | 5 | 7 => Ok(()),
        n => Err(InvalidClusterSizeError(format!(
            "cluster voter count must be 1, 3, 5, or 7 (got {n})"
        ))
        .into()),
    }
}

/// Returns the target Raft voter count for a site based on its approved WIRE fleet size.
pub fn target_voters_for_fleet_size(approved_wires: usize) -> usize {
    match approved_wires {
        0..=1_000 => 3,
        1_001..=10_000 => 5,
        _ => MAX_CLUSTER_VOTERS,
    }
}

/// Computes an expanded odd-sized voter set when enough caught-up learners exist to scale
/// closer to `target_voters`. Returns `None` if no valid promotion can happen yet.
pub fn compute_auto_ha_voter_set(
    voters: &BTreeSet<u64>,
    caught_up_learners: &[u64],
    target_voters: usize,
) -> Option<BTreeSet<u64>> {
    if voters.len() >= target_voters {
        return None;
    }
    let mut eligible: Vec<u64> = caught_up_learners
        .iter()
        .copied()
        .filter(|id| !voters.contains(id))
        .collect();
    eligible.sort_unstable();
    eligible.dedup();

    let max_possible = voters.len().saturating_add(eligible.len());
    let goal = [MAX_CLUSTER_VOTERS, 5, 3, 1]
        .into_iter()
        .find(|&n| n <= target_voters && n > voters.len() && n <= max_possible)?;

    let needed = goal - voters.len();
    let mut next = voters.clone();
    next.extend(eligible.into_iter().take(needed));
    Some(next)
}

/// Computes a replacement odd-sized voter set before removing `remove_id` from `voters`.
/// Prefers swapping in the lowest-ID caught-up learner to preserve quorum size; otherwise
/// steps down to the largest valid odd size below `voters.len()` while retaining `leader_id`.
pub fn compute_voter_replacement_set(
    voters: &BTreeSet<u64>,
    remove_id: u64,
    caught_up_learners: &[u64],
    leader_id: u64,
) -> Option<BTreeSet<u64>> {
    if !voters.contains(&remove_id) || remove_id == leader_id {
        return None;
    }

    if let Some(learner_id) = caught_up_learners
        .iter()
        .copied()
        .filter(|id| *id != remove_id && !voters.contains(id))
        .min()
    {
        let mut next = voters.clone();
        next.remove(&remove_id);
        next.insert(learner_id);
        return Some(next);
    }

    let target = [5usize, 3, 1].into_iter().find(|&n| n < voters.len())?;

    let mut remaining: Vec<u64> = voters
        .iter()
        .copied()
        .filter(|id| *id != remove_id && *id != leader_id)
        .collect();
    remaining.sort_unstable();

    let mut next = BTreeSet::new();
    if voters.contains(&leader_id) {
        next.insert(leader_id);
    }
    let needed = target.saturating_sub(next.len());
    next.extend(remaining.into_iter().take(needed));
    (next.len() == target).then_some(next)
}

/// Network and identity metadata carried for each Raft node.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeadNodeMeta {
    pub raft_addr: String,
    pub http_addr: String,
    pub mgmt_endpoint: String,
    pub pubkey_hex: String,
}

impl fmt::Display for HeadNodeMeta {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} (http={}, mgmt={})",
            self.raft_addr, self.http_addr, self.mgmt_endpoint
        )
    }
}

/// Optional pre-existing store snapshots seeded into Raft during cluster bootstrap (§7.4).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InitialClusterState {
    pub registry: RegistrySnapshot,
    pub intent: IntentSnapshot,
    pub rf_plans: RfPlanSnapshot,
}

/// Replicated state-machine mutations submitted through Raft consensus (§7.4).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[allow(clippy::large_enum_variant)]
pub enum ClusterCommand {
    InitClusterKeys {
        signing_key_seed: [u8; 32],
        dpp_csign_pkcs8_hex: String,
        ft_key: [u8; 32],
        #[serde(default, skip_serializing_if = "Option::is_none")]
        initial_state: Option<Box<InitialClusterState>>,
    },
    ProposeIntent {
        intent: Intent,
        author: String,
        comment: String,
    },
    RollbackIntent {
        target_gen: i64,
        author: String,
    },
    ReportPendingWire {
        pubkey: [u8; 32],
        reported_by: String,
        observed_port: String,
    },
    ApproveWire {
        wire_id: String,
        approved_by: String,
    },
    RevokeWire {
        wire_id: String,
        revoked_by: String,
    },
    RecordRevokedMac {
        mac: String,
        wire_id: String,
    },
    SaveRfPlan {
        plan: RfPlan,
    },
    AddHead {
        pubkey: [u8; 32],
        endpoint: String,
        added_by: String,
    },
    RemoveHead {
        head_id: String,
        removed_by: String,
    },
}

/// Result produced by applying one `ClusterCommand` to the local stores.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ClusterResponse {
    Ok,
    IntentGen(i64),
    SignedList { version: u64, blob: Vec<u8> },
    RfPlanVersion(u64),
    Error(String),
}

/// Notification emitted after the Raft state machine commits and applies a mutation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppliedEvent {
    IntentChanged(i64),
    WiresChanged {
        version: u64,
        revoked_wire_id: Option<String>,
    },
    HeadsChanged(u64),
    RevokedMacRecorded,
    RfPlanChanged(u64),
}

/// Full replicated state bundled into a Raft snapshot (telemetry excluded per §7.4).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClusterSnapshot {
    pub signing_key_seed: [u8; 32],
    pub dpp_csign_pkcs8_hex: String,
    pub ft_key: [u8; 32],
    pub registry: RegistrySnapshot,
    pub intent: IntentSnapshot,
    pub rf_plans: RfPlanSnapshot,
}

openraft::declare_raft_types!(
    pub TypeConfig:
        D = ClusterCommand,
        R = ClusterResponse,
        NodeId = u64,
        Node = HeadNodeMeta,
        Entry = openraft::Entry<Self>,
        SnapshotData = Cursor<Vec<u8>>,
        AsyncRuntime = openraft::TokioRuntime,
        Responder = openraft::impls::OneshotResponder<Self>,
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_cluster_size_allows_odd_up_to_seven() {
        for ok in [1usize, 3, 5, 7] {
            assert!(validate_cluster_size(ok).is_ok(), "size {ok} must be valid");
        }
        for bad in [0usize, 2, 4, 6, 8, 9] {
            let err = validate_cluster_size(bad).unwrap_err();
            assert!(
                err.downcast_ref::<InvalidClusterSizeError>().is_some(),
                "size {bad} returned {err:?}, want InvalidClusterSizeError"
            );
        }
    }

    #[test]
    fn target_voters_for_fleet_size_boundaries() {
        assert_eq!(target_voters_for_fleet_size(0), 3);
        assert_eq!(target_voters_for_fleet_size(1), 3);
        assert_eq!(target_voters_for_fleet_size(100), 3);
        assert_eq!(target_voters_for_fleet_size(1_000), 3);
        assert_eq!(target_voters_for_fleet_size(1_001), 5);
        assert_eq!(target_voters_for_fleet_size(10_000), 5);
        assert_eq!(target_voters_for_fleet_size(10_001), MAX_CLUSTER_VOTERS);
    }

    #[test]
    fn auto_ha_voter_set_scales_only_to_valid_odd_counts() {
        let v1 = BTreeSet::from([1u64]);
        assert_eq!(compute_auto_ha_voter_set(&v1, &[], 3), None);
        assert_eq!(compute_auto_ha_voter_set(&v1, &[2], 3), None);
        assert_eq!(
            compute_auto_ha_voter_set(&v1, &[3, 2, 2, 1], 3),
            Some(BTreeSet::from([1, 2, 3]))
        );
        // Leaves extra warm learner out when target is reached.
        assert_eq!(
            compute_auto_ha_voter_set(&v1, &[4, 3, 2], 3),
            Some(BTreeSet::from([1, 2, 3]))
        );
        // Steps to largest valid odd <= target and <= available.
        assert_eq!(
            compute_auto_ha_voter_set(&v1, &[2, 3, 4], 5),
            Some(BTreeSet::from([1, 2, 3]))
        );
        assert_eq!(
            compute_auto_ha_voter_set(&v1, &[6, 5, 4, 3, 2], 5),
            Some(BTreeSet::from([1, 2, 3, 4, 5]))
        );

        let v3 = BTreeSet::from([1u64, 2, 3]);
        assert_eq!(compute_auto_ha_voter_set(&v3, &[4, 5], 3), None);
        assert_eq!(
            compute_auto_ha_voter_set(&v3, &[5, 4, 6], 7),
            Some(BTreeSet::from([1, 2, 3, 4, 5]))
        );
        assert_eq!(
            compute_auto_ha_voter_set(&v3, &[7, 6, 5, 4, 8], 7),
            Some(BTreeSet::from([1, 2, 3, 4, 5, 6, 7]))
        );

        let v7 = BTreeSet::from([1u64, 2, 3, 4, 5, 6, 7]);
        assert_eq!(compute_auto_ha_voter_set(&v7, &[8, 9], 7), None);
        assert_eq!(compute_auto_ha_voter_set(&v7, &[8, 9], 9), None);
    }

    #[test]
    fn voter_replacement_swaps_learner_or_steps_down_odd() {
        let v3 = BTreeSet::from([1u64, 2, 3]);
        // Non-voter or leader must return None.
        assert_eq!(compute_voter_replacement_set(&v3, 9, &[4], 1), None);
        assert_eq!(compute_voter_replacement_set(&v3, 1, &[4], 1), None);

        // Swap out removed voter for lowest caught-up non-voter learner.
        assert_eq!(
            compute_voter_replacement_set(&v3, 2, &[2, 3, 9, 4], 1),
            Some(BTreeSet::from([1, 3, 4]))
        );
        // No caught-up learner: step down 3 -> 1 keeping leader.
        assert_eq!(
            compute_voter_replacement_set(&v3, 2, &[], 1),
            Some(BTreeSet::from([1]))
        );

        let v5 = BTreeSet::from([1u64, 2, 3, 4, 5]);
        assert_eq!(
            compute_voter_replacement_set(&v5, 3, &[8, 7], 1),
            Some(BTreeSet::from([1, 2, 4, 5, 7]))
        );
        // Step down 5 -> 3 keeping leader and lowest remaining voters.
        assert_eq!(
            compute_voter_replacement_set(&v5, 2, &[], 1),
            Some(BTreeSet::from([1, 3, 4]))
        );

        let v7 = BTreeSet::from([1u64, 2, 3, 4, 5, 6, 7]);
        assert_eq!(
            compute_voter_replacement_set(&v7, 5, &[], 1),
            Some(BTreeSet::from([1, 2, 3, 4, 6]))
        );
    }
}
