//! Fleet observability, drift detection, alerting, and Prometheus exposition
//! (design §9).
//!
//! - [`store`]: local per-HEAD SQLite WAL store at `<state_dir>/telemetry.db` (§7.4)
//! - [`metrics`]: Prometheus text exposition renderer

pub mod metrics;
pub mod store;

use serde::{Deserialize, Serialize};

pub use metrics::render_prometheus;
pub use store::TelemetryStore;

/// Minimum achieved backhaul PHY rate (Mbps) for a WIRE parenting downstream WIREs (§9).
pub const BACKHAUL_MIN_PHY_RATE_MBPS: u32 = 150;
/// Sliding window (seconds) for counting wireless re-parent events (§9).
pub const REPARENT_WINDOW_SECS: i64 = 600;
/// Re-parent event threshold within [`REPARENT_WINDOW_SECS`] that raises an alert (§9).
pub const REPARENT_ALERT_THRESHOLD: usize = 3;
/// Maximum wireless backhaul tree depth (hops) before surfacing the cap warning (§9).
pub const MAX_WIRELESS_HOPS: u8 = 2;
/// Available memory floor (KiB) below which a WIRE raises a low-memory warning (§9).
pub const LOW_MEM_AVAILABLE_KB: u64 = 8_192;
/// Periodic telemetry collection interval (seconds) (§9).
pub const TELEMETRY_POLL_INTERVAL_SECS: u64 = 60;

/// Per-process OOM kill counter reported by a WIRE (§9).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OomKillEntry {
    pub process: String,
    pub count: u64,
}

/// Point-in-time observability snapshot collected from a single WIRE (§9).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireSnapshot {
    pub wire_id: String,
    pub collected_at: String,
    pub connected: bool,
    pub memtotal_kb: Option<u64>,
    pub memavailable_kb: Option<u64>,
    pub oom_kill_count: u64,
    pub oom_kills: Vec<OomKillEntry>,
    pub gateway_eligible: Option<bool>,
    pub parent_eligible: Option<bool>,
    pub degraded: Option<bool>,
    pub uplink_state: Option<String>,
    pub path_cost: Option<u32>,
    pub parent_id: Option<String>,
    pub hop_count: Option<u8>,
    pub downstream_count: u32,
    pub backhaul_phy_rate_mbps: Option<u32>,
    pub reparent_count_10m: usize,
    pub rstp_tc_count: u64,
    pub config_generation: Option<u64>,
    pub expected_generation: Option<i64>,
    pub config_drifted: bool,
    pub drifted_files: Vec<String>,
    pub rollback_count: u64,
    pub last_rollback_reason: Option<String>,
    pub firmware_version: Option<String>,
}

/// Severity classification for persisted telemetry alerts (§9).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AlertSeverity {
    Info,
    Warning,
    Error,
    Critical,
}

impl AlertSeverity {
    /// Returns the lowercase wire/storage representation of the severity.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Info => "info",
            Self::Warning => "warning",
            Self::Error => "error",
            Self::Critical => "critical",
        }
    }
}

impl std::fmt::Display for AlertSeverity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl std::str::FromStr for AlertSeverity {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "info" => Ok(Self::Info),
            "warning" => Ok(Self::Warning),
            "error" => Ok(Self::Error),
            "critical" => Ok(Self::Critical),
            other => Err(format!("unknown alert severity: {other}")),
        }
    }
}

/// Persisted alert emitted by snapshot evaluation or ubus notifications (§9).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Alert {
    pub id: i64,
    pub at: String,
    pub wire_id: String,
    pub severity: AlertSeverity,
    pub kind: String,
    pub message: String,
    pub acked: bool,
}
