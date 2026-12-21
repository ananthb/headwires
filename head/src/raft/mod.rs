//! Raft consensus layer for multi-HEAD clustering (§7.4).

pub mod network;
pub mod node;
pub mod storage;
pub mod types;

pub use network::{forward_write, raft_router, RaftHttpNetwork};
pub use node::{ClusterConfig, ClusterNode, ClusterStatus};
pub use storage::{LogStore, StateMachineStore};
pub use types::{
    compute_auto_ha_voter_set, compute_voter_replacement_set, target_voters_for_fleet_size,
    validate_cluster_size, AppliedEvent, ClusterCommand, ClusterResponse, ClusterSnapshot,
    HeadNodeMeta, InvalidClusterSizeError, NoQuorumError, TypeConfig, DEFAULT_RAFT_PORT,
    MAX_CLUSTER_VOTERS,
};
