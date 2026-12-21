//! Raft consensus layer for multi-HEAD clustering (§7.4).

pub mod network;
pub mod node;
pub mod storage;
pub mod types;

pub use network::{forward_write, raft_router, RaftHttpNetwork};
pub use node::{ClusterConfig, ClusterNode, ClusterStatus};
pub use storage::{LogStore, StateMachineStore};
pub use types::{
    validate_cluster_size, AppliedEvent, ClusterCommand, ClusterResponse, ClusterSnapshot,
    HeadNodeMeta, InvalidClusterSizeError, NoQuorumError, TypeConfig, DEFAULT_RAFT_PORT,
};
