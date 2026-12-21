//! Core Raft types, commands, responses, snapshot payload, and cluster-size checks (§7.4).

use std::fmt;
use std::io::Cursor;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::intent::{Intent, IntentSnapshot};
use crate::registry::RegistrySnapshot;
use crate::rf::{RfPlan, RfPlanSnapshot};

/// Default TCP port for inter-HEAD Raft RPCs and write forwarding (§7.4).
pub const DEFAULT_RAFT_PORT: u16 = 7789;

/// Returned when a write cannot commit because no Raft leader or quorum is available.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct NoQuorumError(pub String);

/// Returned when a membership change would produce an unsupported voter count.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct InvalidClusterSizeError(pub String);

/// Enforces the odd-sized Raft voter rule: only 1, 3, or 5 voters are allowed (§7.4).
pub fn validate_cluster_size(voter_count: usize) -> Result<()> {
    match voter_count {
        1 | 3 | 5 => Ok(()),
        n => Err(InvalidClusterSizeError(format!(
            "cluster voter count must be 1, 3, or 5 (got {n})"
        ))
        .into()),
    }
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
