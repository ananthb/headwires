//! Site-wide RF planning (§7.1), unified 802.11r/k/v + `usteer` roaming
//! generation (§7.2), and SQLite WAL RF/FT persistence.

pub mod planner;
pub mod roaming;
pub mod store;

pub use planner::{
    plan, plan_assignments_equal, select_backhaul_radio_name, ChannelSurvey, NeighborObs,
    RadioAssignment, RadioTelemetry, RfPlan, WireTelemetry, HYSTERESIS_SCORE,
    NIGHTLY_REPLAN_HOUR_UTC,
};
pub use roaming::{
    client_bssid, encode_neighbor_report_entry, format_mac, generate_site_roaming, mobility_domain,
    operating_class_and_phy, pairwise_ft_key, wpa_key_mgmt_for_ft, BssRoamingConfig,
    SiteRoamingPlan, WireRoamingConfig,
};
pub use store::{RfPlanSnapshot, RfStore, StoredRfPlan};
