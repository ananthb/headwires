//! Depth-ordered upgrade wave scheduling and persistence (design §8).
//!
//! - [`waves`]: tree-depth computation and parent-after-child invariant verification
//! - [`store`]: SQLite WAL persistence at `<state_dir>/upgrades.db`
//! - [`orchestrator`]: cosign-verified wave runner with continuous health gate

pub mod orchestrator;
pub mod store;
pub mod waves;

pub use orchestrator::{
    execute_prepared_upgrade_run, execute_prepared_upgrade_run_with_poll, execute_upgrade_run,
    execute_upgrade_run_with_poll, version_matches, LocalUpgradeImage, UpgradeRequest,
    UpgradeWireOps, WireHealth, DEFAULT_HEALTH_GATE_SECS, DEFAULT_RECONNECT_TIMEOUT_SECS,
    STAGE_CHUNK_BYTES,
};
pub use store::{UpgradeRun, UpgradeStore, UpgradeWireStatus};
pub use waves::{compute_waves, verify_wave_order, UpgradeWave, WireNode};
