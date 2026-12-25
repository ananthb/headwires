//! Wires together the HEAD's gateway, registry, intent store, renderer,
//! discovery announcer, and ubus reconciliation loop (design §6.2, §6.4, §7).

pub mod bootstrap;
pub mod key;
pub mod tarball;

pub use bootstrap::bootstrap_json;
pub use key::load_or_create_key;
pub use tarball::pack_tarball;

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};

use anyhow::{bail, Context, Result};
use base64::Engine as _;
use headwire_proto::dpp::DppRelayFrame;
use headwire_proto::fabric::PATH_COST_NONE;
use serde::Serialize;
use serde_json::{Map, Value};
use tokio::io::AsyncReadExt as _;
use tokio::net::TcpListener;
use tokio::sync::{broadcast, watch, Mutex as AsyncMutex};
use tokio::task::{JoinHandle, JoinSet};
use tracing::{info, warn};

use crate::{discovery, gateway, intent, raft, registry, render, rf, telemetry, ubus, upgrade};

/// Returned when an operation requires a connected WIRE session that is absent.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct NoConnectedWireError(pub String);

/// Returned when initial setup is attempted after an intent generation already exists.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct IntentAlreadyInitializedError(pub String);

/// Returned when an upgrade run is requested while another upgrade is already running.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct UpgradeAlreadyRunningError(pub String);

/// Parameters for initializing generation 1 via [`Controller::initial_setup`].
#[derive(Debug, Clone)]
pub struct InitialSetupRequest {
    pub wire_id: Option<String>,
    pub site_name: Option<String>,
    pub router_name: Option<String>,
    pub country: Option<String>,
    pub domain: Option<String>,
    pub mgmt_vlan: Option<i32>,
    pub lan_cidr: Option<String>,
    pub wan_port: Option<String>,
    pub ap_ssid: String,
    pub ap_passphrase: String,
    pub ap_security: Option<String>,
    pub cellular_device: Option<String>,
    pub cellular_apn: Option<String>,
    pub cellular_mtu: Option<u16>,
    pub cellular_metric: Option<u32>,
    pub tailscale_enabled: bool,
    pub tailscale_auth_key: Option<String>,
    pub tailscale_exit_node: bool,
    pub tailscale_accept_routes: Option<bool>,
    pub tailscale_ssh: bool,
    pub tailscale_domain: Option<String>,
}

/// Parameters for updating site Tailscale settings via [`Controller::update_tailscale`].
#[derive(Debug, Clone)]
pub struct TailscaleUpdate {
    pub enabled: bool,
    pub auth_key: Option<String>,
    pub clear_auth_key: bool,
    pub advertise_exit_node: bool,
    pub accept_routes: bool,
    pub ssh: bool,
    pub tailnet_domain: Option<String>,
}

/// Parameters for adding, updating, or removing a cellular uplink via
/// [`Controller::update_cellular`].
#[derive(Debug, Clone)]
pub struct CellularUpdate {
    pub wire_id: Option<String>,
    pub enabled: bool,
    pub name: Option<String>,
    pub device: Option<String>,
    pub apn: Option<String>,
    pub mtu: Option<u16>,
    pub metric: Option<u32>,
}

/// Parameters for joining or updating a `wifi_sta` uplink via [`Controller::update_wifi_sta`].
#[derive(Debug, Clone)]
pub struct WifiStaUpdate {
    pub wire_id: Option<String>,
    pub name: Option<String>,
    pub device: String,
    pub ssid: String,
    pub bssid: Option<String>,
    pub security: String,
    pub passphrase: Option<String>,
    pub untrusted: bool,
    pub captive_portal: bool,
}

/// Redacted summary of a configured `wifi_sta` uplink (omits passphrase).
#[derive(Debug, Clone, Serialize)]
pub struct WifiStaStatus {
    pub name: String,
    pub device: String,
    pub ssid: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bssid: Option<String>,
    pub security: String,
    pub untrusted: bool,
    pub captive_portal: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metric: Option<u32>,
}

/// Summary of a configured `cellular` uplink.
#[derive(Debug, Clone, Serialize)]
pub struct CellularStatus {
    pub name: String,
    pub device: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub apn: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mtu: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metric: Option<u32>,
}

/// Redacted summary of the site's Tailscale configuration (omits `auth_key`).
#[derive(Debug, Clone, Serialize)]
pub struct TailscaleConfigSummary {
    pub enabled: bool,
    pub advertise_exit_node: bool,
    pub accept_routes: bool,
    pub ssh: bool,
    pub has_auth_key: bool,
    pub advertise_routes: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tailnet_domain: Option<String>,
}

/// Status of one adopted WIRE in the current intent.
#[derive(Debug, Clone, Serialize)]
pub struct WireStatus {
    pub wire_id: String,
    pub name: String,
    pub connected: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub board: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wan_port: Option<String>,
    pub wifi_sta: Vec<WifiStaStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cellular: Option<CellularStatus>,
}

/// Status of the active site and its WIREs.
#[derive(Debug, Clone, Serialize)]
pub struct SiteStatus {
    pub site_id: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lan_cidr: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ap_ssid: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tailscale_config: Option<TailscaleConfigSummary>,
    pub wires: Vec<WireStatus>,
}

/// Read-only status snapshot exposed by the local HTTP API.
#[derive(Debug, Clone, Serialize)]
pub struct StatusSnapshot {
    pub site_id: String,
    pub generation: Option<i64>,
    pub connected_wires: Vec<String>,
    pub sites: Vec<SiteStatus>,
}

/// Physical Ethernet port on a WIRE assigned to carry a Wi-Fi network's VLAN.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NetworkAssignedPort {
    pub wire_id: String,
    pub wire_name: String,
    pub port: String,
}

/// Redacted summary of one Wi-Fi network (SSID), omitting `passphrase` and `radius_secret`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NetworkSummary {
    pub name: String,
    pub vlan: i32,
    pub vlan_name: Option<String>,
    pub kind: String,
    pub internet: bool,
    pub mdns_reflect: bool,
    pub allow_from_main: bool,
    pub ipv4_subnet: Option<String>,
    pub security: String,
    pub has_passphrase: bool,
    pub radius_server: Option<String>,
    pub radius_port: Option<u16>,
    pub has_radius_secret: bool,
    pub txpower: String,
    pub txpower_dbm: Option<u8>,
    pub bands: Vec<String>,
    pub isolate: bool,
    pub assigned_ports: Vec<NetworkAssignedPort>,
}

/// Summary of one WIRE's Ethernet ports for network assignment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NetworkWireSummary {
    pub wire_id: String,
    pub name: String,
    pub board: Option<String>,
    pub connected: bool,
    pub wan_port: Option<String>,
    pub available_ports: Vec<String>,
    pub port_assignments: BTreeMap<String, String>,
}

/// Read-only snapshot returned by `GET /api/networks` and [`Controller::networks_snapshot`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NetworksSnapshot {
    pub generation: Option<i64>,
    pub networks: Vec<NetworkSummary>,
    pub wires: Vec<NetworkWireSummary>,
}

/// Parameters for creating or updating a Wi-Fi network via [`Controller::upsert_network`].
#[derive(Debug, Clone)]
pub struct UpsertNetworkRequest {
    pub original_name: Option<String>,
    pub name: String,
    pub security: String,
    pub passphrase: Option<String>,
    pub radius_server: Option<String>,
    pub radius_port: Option<u16>,
    pub radius_secret: Option<String>,
    pub txpower: Option<String>,
    pub txpower_dbm: Option<u8>,
    pub vlan: Option<i32>,
    pub kind: Option<String>,
    pub internet: Option<bool>,
    pub mdns_reflect: Option<bool>,
    pub allow_from_main: Option<bool>,
    pub bands: Option<Vec<String>>,
    pub isolate: Option<bool>,
}

/// Summary of one intent store generation for the local HTTP API.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct IntentGenerationSummary {
    pub generation: i64,
    pub created_at: String,
    pub note: String,
}

/// Maximum recent `headwire.fabric` alerts retained in memory.
const MAX_FABRIC_ALERTS: usize = 100;
/// Maximum recent OTA DPP relay frames retained in memory (§5.11).
const MAX_DPP_RELAY_EVENTS: usize = 100;

/// One recent alert emitted by a WIRE's `headwire.fabric` daemon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FabricAlert {
    pub at: String,
    pub wire_id: String,
    pub message: String,
}

/// One recent OTA DPP relay frame received from a WIRE's `headwire.backhaul`
/// daemon (§5.11).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DppRelayEvent {
    pub at: String,
    pub wire_id: String,
    pub frame: DppRelayFrame,
}

/// Wireless backhaul status snapshot exposed by `GET /api/backhaul` and
/// [`Controller::backhaul_status`].
#[derive(Debug, Clone, Serialize)]
pub struct BackhaulStatusSnapshot {
    pub dpp_csign: String,
    pub meshing: bool,
    pub wires: BTreeMap<String, Value>,
    pub dpp_relay_events: Vec<DppRelayEvent>,
}

/// Fabric status snapshot exposed by `GET /api/fabric` and
/// [`Controller::fabric_status`].
#[derive(Debug, Clone, Serialize)]
pub struct FabricStatusSnapshot {
    pub wires_version: Option<u64>,
    pub pending: Vec<registry::Pending>,
    pub approved: Vec<registry::Approved>,
    pub wires: BTreeMap<String, Value>,
    pub alerts: Vec<FabricAlert>,
}

/// Result returned by [`Controller::run_rf_plan`] and `POST /api/rf/replan`.
#[derive(Debug, Clone, Serialize)]
pub struct RfReplanResult {
    pub plan: rf::RfPlan,
    pub changed: bool,
    pub telemetry_count: usize,
}

/// Redacted per-BSS roaming summary (omits pairwise `r0kh`/`r1kh` FT keys).
#[derive(Debug, Clone, Serialize)]
pub struct BssRoamingSummary {
    pub macaddr: String,
    pub mobility_domain: String,
    pub nasid: String,
    pub wpa_key_mgmt: String,
    pub r0kh_count: usize,
    pub r1kh_count: usize,
    pub rrm_neighbors_count: usize,
}

/// Redacted per-WIRE roaming summary (omits pairwise `r0kh`/`r1kh` FT keys).
#[derive(Debug, Clone, Serialize)]
pub struct WireRoamingSummary {
    pub usteer_enabled: bool,
    pub usteer_ssids: Vec<String>,
    pub usteer_peer_addrs: Vec<String>,
    /// Outer key: `radio_name`, inner key: `ssid_name`.
    pub bss: BTreeMap<String, BTreeMap<String, BssRoamingSummary>>,
}

/// Read-only RF status snapshot exposed by `GET /api/rf` and
/// [`Controller::rf_status`]. Never exposes pairwise FT keys.
#[derive(Debug, Clone, Serialize)]
pub struct RfStatusSnapshot {
    pub plan: Option<rf::RfPlan>,
    pub telemetry: Vec<rf::WireTelemetry>,
    /// Keyed by `wire_id`.
    pub roaming_summary: BTreeMap<String, WireRoamingSummary>,
}

/// Fleet telemetry and active alerts snapshot exposed by `GET /api/telemetry`
/// and [`Controller::telemetry_snapshot`].
#[derive(Debug, Clone, Serialize)]
pub struct TelemetrySnapshot {
    pub snapshots: Vec<telemetry::WireSnapshot>,
    pub alerts: Vec<telemetry::Alert>,
}

/// Optional per-wire device lookup callback.
pub type DeviceLookup = Arc<dyn Fn(&str) -> Option<render::Device> + Send + Sync>;

/// Configures a [`Controller`].
#[derive(Default)]
pub struct Config {
    pub state_dir: PathBuf,
    pub site_id: String,
    /// Optional fallback device if no per-wire device callback returns one.
    pub device: Option<render::Device>,
    /// Optional per-wire device lookup.
    pub device_for: Option<DeviceLookup>,
    pub disable_discovery: bool,
    /// Optional Raft cluster configuration (§7.4). `None` runs standalone.
    pub cluster: Option<raft::ClusterConfig>,
}

#[derive(Clone)]
enum SessionReady {
    Pending,
    Ready(Arc<ubus::Client>),
    Failed,
}

struct WireSession {
    wire_id: String,
    seq: u64,
    session: Arc<gateway::Session>,
    feeder: gateway::StreamFeeder,
    ready_rx: watch::Receiver<SessionReady>,
    reconcile_mu: AsyncMutex<()>,
}

struct ControllerInner {
    state_dir: PathBuf,
    site_id: String,
    registry: Arc<registry::Registry>,
    intent: Arc<intent::Store>,
    rf: Arc<rf::RfStore>,
    telemetry: Arc<telemetry::TelemetryStore>,
    upgrades: Arc<upgrade::UpgradeStore>,
    cluster: Option<Arc<raft::ClusterNode>>,
    device: Option<render::Device>,
    device_for: Option<DeviceLookup>,
    discovered_devices: StdMutex<HashMap<String, render::Device>>,
    wire_head_nodes: StdMutex<HashMap<String, (u64, String)>>,
    reconcile_epoch: AtomicU64,
    pushed_epoch: StdMutex<HashMap<String, u64>>,
    next_session_seq: AtomicU64,
    next_upgrade_seq: AtomicU64,
    active_upgrade: StdMutex<Option<(String, watch::Sender<bool>)>>,
    alerts: StdMutex<VecDeque<FabricAlert>>,
    dpp_relay_log: StdMutex<VecDeque<DppRelayEvent>>,
    disable_discovery: bool,

    sessions: StdMutex<SessionTables>,
}

#[derive(Default)]
struct SessionTables {
    /// Keyed by `Arc::as_ptr(&session) as usize`.
    by_session: HashMap<usize, Arc<WireSession>>,
    by_wire: HashMap<String, Arc<WireSession>>,
}

impl ControllerInner {
    fn is_leader(&self) -> bool {
        match &self.cluster {
            Some(c) => c.is_leader(),
            None => true,
        }
    }

    fn static_device_for_wire(&self, wire_id: &str) -> Option<render::Device> {
        if let Some(ref f) = self.device_for {
            if let Some(dev) = f(wire_id) {
                return Some(dev);
            }
        }
        self.device.clone()
    }

    fn cached_device_for_wire(&self, wire_id: &str) -> Option<render::Device> {
        if let Some(dev) = self.static_device_for_wire(wire_id) {
            return Some(dev);
        }
        self.discovered_devices
            .lock()
            .unwrap()
            .get(wire_id)
            .cloned()
    }

    fn devices_for_intent(
        &self,
        it: &intent::Intent,
        override_wire: Option<(&str, &render::Device)>,
    ) -> BTreeMap<String, render::Device> {
        let mut out = BTreeMap::new();
        for w in &it.wires {
            if let Some((oid, odev)) = override_wire {
                if w.wire_id == oid {
                    out.insert(w.wire_id.clone(), odev.clone());
                    continue;
                }
            }
            let dev = self.cached_device_for_wire(&w.wire_id).unwrap_or_default();
            out.insert(w.wire_id.clone(), dev);
        }
        out
    }

    fn push_alert(&self, wire_id: String, message: String) {
        let mut alerts = self.alerts.lock().unwrap();
        while alerts.len() >= MAX_FABRIC_ALERTS {
            alerts.pop_front();
        }
        alerts.push_back(FabricAlert {
            at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            wire_id,
            message,
        });
    }

    fn push_dpp_relay(&self, wire_id: String, frame: DppRelayFrame) {
        let mut log = self.dpp_relay_log.lock().unwrap();
        while log.len() >= MAX_DPP_RELAY_EVENTS {
            log.pop_front();
        }
        log.push_back(DppRelayEvent {
            at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            wire_id,
            frame,
        });
    }
}

/// The running HEAD: terminates WIRE Noise sessions, speaks ubus over each
/// session's data stream, and reconciles each WIRE to the current intent
/// generation with the §6.4 apply/confirm safety flow.
pub struct Controller {
    pub site_id: String,
    pub static_key: gateway::Keypair,
    pub registry: Arc<registry::Registry>,
    pub intent: Arc<intent::Store>,
    pub rf: Arc<rf::RfStore>,
    pub telemetry: Arc<telemetry::TelemetryStore>,
    pub upgrades: Arc<upgrade::UpgradeStore>,
    pub gateway: Arc<gateway::Server>,

    inner: Arc<ControllerInner>,
}

impl Controller {
    /// Opens or initializes the controller's state directory (`head.key`,
    /// `registry.db` + `signing.key`, `intent.db`, `rf.db` + `ft.key`,
    /// `telemetry.db`, `upgrades.db`, and `raft.db` when clustered) and returns
    /// a ready [`Controller`].
    pub async fn open(cfg: Config) -> Result<Self> {
        if cfg.state_dir.as_os_str().is_empty() {
            bail!("state directory is required");
        }
        if cfg.site_id.is_empty() {
            bail!("site_id is required");
        }

        create_dir_0700(&cfg.state_dir)?;

        let static_key =
            load_or_create_key(&cfg.state_dir.join("head.key")).context("head static key")?;

        let reg = Arc::new(
            registry::Registry::open(&cfg.state_dir, &cfg.site_id).context("open registry")?,
        );

        let store = Arc::new(
            intent::Store::open(&cfg.state_dir.join("intent.db")).context("open intent store")?,
        );

        let rf_store = Arc::new(rf::RfStore::open(&cfg.state_dir).context("open rf store")?);

        let tel_store = Arc::new(
            telemetry::TelemetryStore::open(&cfg.state_dir).context("open telemetry store")?,
        );

        let upg_store =
            Arc::new(upgrade::UpgradeStore::open(&cfg.state_dir).context("open upgrade store")?);

        let cluster = match cfg.cluster {
            Some(mut cluster_cfg) => {
                if cluster_cfg.site_id.is_empty() {
                    cluster_cfg.site_id = cfg.site_id.clone();
                }
                if cluster_cfg.state_dir.as_os_str().is_empty() {
                    cluster_cfg.state_dir = cfg.state_dir.clone();
                }
                if cluster_cfg.head_pubkey == [0u8; 32] {
                    cluster_cfg.head_pubkey = static_key.public;
                }
                Some(
                    raft::ClusterNode::open(
                        cluster_cfg,
                        Arc::clone(&reg),
                        Arc::clone(&store),
                        Arc::clone(&rf_store),
                    )
                    .await
                    .context("open cluster node")?,
                )
            }
            None => None,
        };

        let inner = Arc::new(ControllerInner {
            state_dir: cfg.state_dir.clone(),
            site_id: cfg.site_id.clone(),
            registry: Arc::clone(&reg),
            intent: Arc::clone(&store),
            rf: Arc::clone(&rf_store),
            telemetry: Arc::clone(&tel_store),
            upgrades: Arc::clone(&upg_store),
            cluster,
            device: cfg.device,
            device_for: cfg.device_for,
            discovered_devices: StdMutex::new(HashMap::new()),
            wire_head_nodes: StdMutex::new(HashMap::new()),
            reconcile_epoch: AtomicU64::new(0),
            pushed_epoch: StdMutex::new(HashMap::new()),
            next_session_seq: AtomicU64::new(1),
            next_upgrade_seq: AtomicU64::new(1),
            active_upgrade: StdMutex::new(None),
            alerts: StdMutex::new(VecDeque::new()),
            dpp_relay_log: StdMutex::new(VecDeque::new()),
            disable_discovery: cfg.disable_discovery,
            sessions: StdMutex::new(SessionTables::default()),
        });

        let inner_data = Arc::clone(&inner);
        let on_data: gateway::OnDataFn = Arc::new(move |sess, data| {
            let key = Arc::as_ptr(sess) as usize;
            let feeder = {
                let tables = inner_data.sessions.lock().unwrap();
                tables.by_session.get(&key).map(|ws| ws.feeder.clone())
            };
            if let Some(feeder) = feeder {
                feeder.feed(data);
            }
        });

        let inner_up = Arc::clone(&inner);
        let on_session_up: gateway::OnSessionUpFn = Arc::new(move |sess| {
            on_session_up_impl(Arc::clone(&inner_up), sess);
        });

        let gw = Arc::new(
            gateway::Server::new(Arc::clone(&reg), static_key.clone(), cfg.site_id.clone())
                .with_on_data(on_data)
                .with_on_session_up(on_session_up),
        );

        Ok(Self {
            site_id: cfg.site_id,
            static_key,
            registry: reg,
            intent: store,
            rf: rf_store,
            telemetry: tel_store,
            upgrades: upg_store,
            gateway: gw,
            inner,
        })
    }

    /// Closes all active gateway sessions.
    pub fn close(&self) {
        self.gateway.close_all();
    }

    /// Returns `true` when running standalone or when this node currently holds Raft leadership.
    pub fn is_leader(&self) -> bool {
        self.inner.is_leader()
    }

    /// Returns the underlying Raft cluster node, if clustering is enabled.
    pub fn cluster(&self) -> Option<&Arc<raft::ClusterNode>> {
        self.inner.cluster.as_ref()
    }

    /// Returns the current cluster status snapshot as JSON.
    pub fn cluster_status(&self) -> Value {
        let approved_wires = self
            .inner
            .registry
            .approved_list()
            .map(|v| v.len())
            .unwrap_or(0);
        let target_voters = raft::target_voters_for_fleet_size(approved_wires);
        match &self.inner.cluster {
            Some(c) => {
                let st = c.status();
                let is_leader = c.is_leader();
                let caught_up_learners = c.caught_up_learners();
                let mut val =
                    serde_json::to_value(st).unwrap_or_else(|_| Value::Object(Map::new()));
                if let Some(obj) = val.as_object_mut() {
                    obj.insert("clustered".to_string(), Value::Bool(true));
                    obj.insert("is_leader".to_string(), Value::Bool(is_leader));
                    obj.insert(
                        "auto_ha".to_string(),
                        serde_json::json!({
                            "approved_wires": approved_wires,
                            "target_voters": target_voters,
                            "caught_up_learners": caught_up_learners,
                            "max_voters": raft::MAX_CLUSTER_VOTERS,
                        }),
                    );
                }
                val
            }
            None => serde_json::json!({
                "enabled": false,
                "clustered": false,
                "is_leader": true,
                "role": "single",
                "node_id": null,
                "leader_id": null,
                "leader_http_addr": null,
                "current_term": 0,
                "last_applied": null,
                "voters": [],
                "learners": [],
                "nodes": {},
                "auto_ha": {
                    "approved_wires": approved_wires,
                    "target_voters": target_voters,
                    "caught_up_learners": [],
                    "max_voters": raft::MAX_CLUSTER_VOTERS,
                },
            }),
        }
    }

    /// Adds a cluster learner, enrolls it in `heads.signed`, and pushes the updated
    /// `heads.signed` blob to connected WIREs (when executed on the leader).
    pub async fn cluster_add_member(
        &self,
        node_id: u64,
        meta: raft::HeadNodeMeta,
        by: &str,
    ) -> Result<raft::ClusterStatus> {
        let Some(ref c) = self.inner.cluster else {
            bail!("clustering is not enabled");
        };
        let (ver, blob) = c.add_member(node_id, meta, by).await?;
        if self.is_leader() {
            self.push_heads_blob_to_all(ver, blob).await;
        }
        Ok(c.status())
    }

    /// Promotes the specified voter set (enforcing 1/3/5/7 odd voter sizes per §7.4).
    pub async fn cluster_promote_voters(&self, voter_ids: Vec<u64>) -> Result<raft::ClusterStatus> {
        let Some(ref c) = self.inner.cluster else {
            bail!("clustering is not enabled");
        };
        let set = voter_ids.into_iter().collect();
        c.promote_voters(set).await?;
        Ok(c.status())
    }

    /// Removes a cluster member from Raft membership and `heads.signed`, then pushes
    /// the updated `heads.signed` blob to connected WIREs (when executed on the leader).
    pub async fn cluster_remove_member(
        &self,
        node_id: u64,
        head_id: &str,
        by: &str,
    ) -> Result<raft::ClusterStatus> {
        let Some(ref c) = self.inner.cluster else {
            bail!("clustering is not enabled");
        };
        let (ver, blob) = c.remove_member(node_id, head_id, by).await?;
        if self.is_leader() {
            self.push_heads_blob_to_all(ver, blob).await;
        }
        Ok(c.status())
    }

    /// Transfers Raft leadership to another voter without dropping active WIRE Noise sessions.
    pub async fn cluster_step_down(&self) -> Result<()> {
        let Some(ref c) = self.inner.cluster else {
            bail!("clustering is not enabled");
        };
        c.step_down().await
    }

    /// Proposes a new intent generation (through Raft when clustered) and reconciles
    /// all connected WIREs when this node is the leader.
    pub async fn propose_intent(
        &self,
        it: &intent::Intent,
        author: &str,
        comment: &str,
    ) -> Result<i64> {
        let gen = match &self.inner.cluster {
            Some(c) => match c
                .submit(raft::ClusterCommand::ProposeIntent {
                    intent: it.clone(),
                    author: author.to_string(),
                    comment: comment.to_string(),
                })
                .await?
            {
                raft::ClusterResponse::IntentGen(g) => g,
                raft::ClusterResponse::Error(msg) => bail!("{msg}"),
                other => bail!("unexpected ProposeIntent response: {other:?}"),
            },
            None => self.intent.propose(it, author, comment)?,
        };
        if self.is_leader() {
            self.reconcile_all().await;
        }
        Ok(gen)
    }

    /// Rolls back intent to `target_gen` (through Raft when clustered) and reconciles
    /// all connected WIREs when this node is the leader.
    pub async fn rollback_intent(&self, target_gen: i64, author: &str) -> Result<i64> {
        let gen = match &self.inner.cluster {
            Some(c) => match c
                .submit(raft::ClusterCommand::RollbackIntent {
                    target_gen,
                    author: author.to_string(),
                })
                .await?
            {
                raft::ClusterResponse::IntentGen(g) => g,
                raft::ClusterResponse::Error(msg) => bail!("{msg}"),
                other => bail!("unexpected RollbackIntent response: {other:?}"),
            },
            None => self.intent.rollback(target_gen, author)?,
        };
        if self.is_leader() {
            self.reconcile_all().await;
        }
        Ok(gen)
    }

    /// Lists intent generations newest-first (up to `limit`).
    pub fn intent_history(&self, limit: usize) -> Result<Vec<IntentGenerationSummary>> {
        let rows = self.inner.intent.history(limit)?;
        Ok(rows
            .into_iter()
            .map(|g| IntentGenerationSummary {
                generation: g.gen,
                created_at: g.created_at,
                note: g.comment,
            })
            .collect())
    }

    /// Returns the sorted list of currently connected `wire_id`s.
    pub fn connected_wires(&self) -> Vec<String> {
        let mut ids: Vec<String> = {
            let tables = self.inner.sessions.lock().unwrap();
            tables.by_wire.keys().cloned().collect()
        };
        ids.sort();
        ids
    }

    /// Returns the current controller status snapshot for the local HTTP API.
    pub fn status_snapshot(&self) -> Result<StatusSnapshot> {
        let connected = self.connected_wires();
        let discovered = self.inner.discovered_devices.lock().unwrap();
        let (generation, sites) = match self.intent.current() {
            Ok((it, gen)) => {
                let wires = it
                    .wires
                    .iter()
                    .map(|w| {
                        let wifi_sta = w
                            .uplinks
                            .iter()
                            .filter(|u| u.kind == intent::UplinkKind::WifiSta)
                            .map(|u| WifiStaStatus {
                                name: u.name.clone(),
                                device: u.device.clone(),
                                ssid: u.ssid.clone(),
                                bssid: u.bssid.clone(),
                                security: u.security.clone(),
                                untrusted: u.untrusted,
                                captive_portal: u.captive_portal,
                                metric: u.metric,
                            })
                            .collect();
                        let board = discovered
                            .get(&w.wire_id)
                            .map(|d| d.board.clone())
                            .filter(|b| !b.is_empty());
                        let wan_port = if !w.wan_port.is_empty() {
                            Some(w.wan_port.clone())
                        } else {
                            w.uplinks
                                .iter()
                                .find(|u| {
                                    matches!(
                                        u.kind,
                                        intent::UplinkKind::Ethernet | intent::UplinkKind::Pppoe
                                    )
                                })
                                .map(|u| u.device.clone())
                        };
                        let cellular = w
                            .uplinks
                            .iter()
                            .find(|u| u.kind == intent::UplinkKind::Cellular)
                            .map(|u| CellularStatus {
                                name: u.name.clone(),
                                device: u.device.clone(),
                                apn: u.apn.clone(),
                                mtu: u.mtu,
                                metric: u.metric,
                            });
                        WireStatus {
                            wire_id: w.wire_id.clone(),
                            name: w.name.clone(),
                            connected: connected.iter().any(|id| id == &w.wire_id),
                            board,
                            wan_port,
                            wifi_sta,
                            cellular,
                        }
                    })
                    .collect();
                let lan_cidr = if !it.vlans.is_empty() {
                    let v = it
                        .vlans
                        .iter()
                        .find(|v| v.name == "lan")
                        .unwrap_or(&it.vlans[0]);
                    if !v.ipv4_subnet.is_empty() {
                        Some(v.ipv4_subnet.clone())
                    } else {
                        Some(render::ipv4_subnet(&it.site.site_id, v.id))
                    }
                } else {
                    Some(render::ipv4_subnet(&it.site.site_id, 1))
                };
                let ap_ssid = it.ssids.first().map(|s| s.name.clone());
                let tailscale_config = it.tailscale.as_ref().map(|ts| TailscaleConfigSummary {
                    enabled: true,
                    advertise_exit_node: ts.advertise_exit_node,
                    accept_routes: ts.accept_routes,
                    ssh: ts.ssh,
                    has_auth_key: ts.auth_key.as_deref().is_some_and(|k| !k.is_empty()),
                    advertise_routes: render::tailscale_advertise_routes(&it),
                    tailnet_domain: (!ts.tailnet_domain.is_empty())
                        .then(|| ts.tailnet_domain.clone()),
                });
                (
                    Some(gen),
                    vec![SiteStatus {
                        site_id: it.site.site_id,
                        name: it.site.name,
                        lan_cidr,
                        ap_ssid,
                        tailscale_config,
                        wires,
                    }],
                )
            }
            Err(err) if err.downcast_ref::<intent::NoGenerationsError>().is_some() => {
                (None, Vec::new())
            }
            Err(err) => return Err(err).context("intent current"),
        };

        Ok(StatusSnapshot {
            site_id: self.site_id.clone(),
            generation,
            connected_wires: connected,
            sites,
        })
    }

    /// Returns a redacted snapshot of all configured Wi-Fi networks (SSIDs)
    /// and each WIRE's assignable Ethernet ports for the local HTTP API.
    pub fn networks_snapshot(&self) -> Result<NetworksSnapshot> {
        let connected = self.connected_wires();
        let (generation, networks, wires) = match self.intent.current() {
            Ok((it, gen)) => {
                let vlan_map: HashMap<i32, &intent::Vlan> =
                    it.vlans.iter().map(|v| (v.id, v)).collect();
                let zone_by_vlan: HashMap<i32, &intent::Zone> = it
                    .zones
                    .iter()
                    .flat_map(|z| z.vlans.iter().map(move |&vid| (vid, z)))
                    .collect();
                let profile_pvid: HashMap<&str, i32> = it
                    .port_profiles
                    .iter()
                    .map(|p| (p.name.as_str(), p.pvid))
                    .collect();
                let mut vlan_to_first_ssid: HashMap<i32, &str> = HashMap::new();
                for s in &it.ssids {
                    vlan_to_first_ssid.entry(s.vlan).or_insert(s.name.as_str());
                }

                let mut assigned_by_vlan: HashMap<i32, Vec<NetworkAssignedPort>> = HashMap::new();
                let mut wires_out = Vec::with_capacity(it.wires.len());
                for w in &it.wires {
                    let uplink_devices: BTreeSet<&str> = w
                        .uplinks
                        .iter()
                        .filter(|u| {
                            matches!(
                                u.kind,
                                intent::UplinkKind::Ethernet | intent::UplinkKind::Pppoe
                            )
                        })
                        .map(|u| u.device.as_str())
                        .collect();
                    let wan_port = if !w.wan_port.is_empty() {
                        Some(w.wan_port.clone())
                    } else {
                        w.uplinks
                            .iter()
                            .find(|u| {
                                matches!(
                                    u.kind,
                                    intent::UplinkKind::Ethernet | intent::UplinkKind::Pppoe
                                )
                            })
                            .map(|u| u.device.clone())
                    };
                    let dev = self.inner.cached_device_for_wire(&w.wire_id);
                    let board = dev
                        .as_ref()
                        .map(|d| d.board.clone())
                        .filter(|b| !b.is_empty());

                    let mut port_set: BTreeSet<String> = BTreeSet::new();
                    if let Some(d) = &dev {
                        for p in &d.ports {
                            if p.role == "wan" {
                                continue;
                            }
                            if !w.wan_port.is_empty() && p.name == w.wan_port {
                                continue;
                            }
                            if uplink_devices.contains(p.name.as_str()) {
                                continue;
                            }
                            port_set.insert(p.name.clone());
                        }
                    }
                    for port_name in w.ports.keys() {
                        port_set.insert(port_name.clone());
                    }

                    let mut port_assignments = BTreeMap::new();
                    for (port_name, profile_name) in &w.ports {
                        if let Some(&pvid) = profile_pvid.get(profile_name.as_str()) {
                            assigned_by_vlan
                                .entry(pvid)
                                .or_default()
                                .push(NetworkAssignedPort {
                                    wire_id: w.wire_id.clone(),
                                    wire_name: w.name.clone(),
                                    port: port_name.clone(),
                                });
                            if let Some(&ssid_name) = vlan_to_first_ssid.get(&pvid) {
                                port_assignments.insert(port_name.clone(), ssid_name.to_string());
                            }
                        }
                    }

                    wires_out.push(NetworkWireSummary {
                        wire_id: w.wire_id.clone(),
                        name: w.name.clone(),
                        board,
                        connected: connected.iter().any(|id| id == &w.wire_id),
                        wan_port,
                        available_ports: port_set.into_iter().collect(),
                        port_assignments,
                    });
                }

                let networks_out = it
                    .ssids
                    .iter()
                    .map(|s| {
                        let vlan_obj = vlan_map.get(&s.vlan).copied();
                        let zone = if s.vlan != 0 {
                            zone_by_vlan.get(&s.vlan).copied()
                        } else {
                            None
                        };
                        let kind = if !s.kind.is_empty() {
                            s.kind.clone()
                        } else if let Some(z) = zone {
                            z.effective_kind().to_string()
                        } else {
                            "main".to_string()
                        };
                        let ipv4_subnet = if s.vlan != 0 {
                            vlan_obj.map(|v| {
                                if !v.ipv4_subnet.is_empty() {
                                    v.ipv4_subnet.clone()
                                } else {
                                    render::ipv4_subnet(&it.site.site_id, v.id)
                                }
                            })
                        } else {
                            Some(render::ipv4_subnet(&it.site.site_id, 1))
                        };
                        NetworkSummary {
                            name: s.name.clone(),
                            vlan: s.vlan,
                            vlan_name: vlan_obj.map(|v| v.name.clone()),
                            kind,
                            internet: zone.map(|z| z.internet).unwrap_or(true),
                            mdns_reflect: zone.is_some_and(|z| z.mdns_reflect),
                            allow_from_main: zone.is_some_and(|z| z.allow_from_main),
                            ipv4_subnet,
                            security: s.security.clone(),
                            has_passphrase: !s.passphrase.is_empty(),
                            radius_server: s.radius_server.clone(),
                            radius_port: s.radius_port,
                            has_radius_secret: s
                                .radius_secret
                                .as_deref()
                                .is_some_and(|v| !v.is_empty()),
                            txpower: s.txpower.clone().unwrap_or_else(|| "auto".to_string()),
                            txpower_dbm: s.txpower_dbm,
                            bands: s.bands.clone(),
                            isolate: s.isolate || zone.is_some_and(|z| z.isolate_clients),
                            assigned_ports: assigned_by_vlan
                                .get(&s.vlan)
                                .cloned()
                                .unwrap_or_default(),
                        }
                    })
                    .collect();

                (Some(gen), networks_out, wires_out)
            }
            Err(err) if err.downcast_ref::<intent::NoGenerationsError>().is_some() => {
                (None, Vec::new(), Vec::new())
            }
            Err(err) => return Err(err).context("intent current"),
        };

        Ok(NetworksSnapshot {
            generation,
            networks,
            wires,
        })
    }

    /// Creates or updates a Wi-Fi network (SSID) in the current intent,
    /// allocating VLANs and port profiles automatically as needed, proposes a
    /// new generation through Raft when clustered, and reconciles all WIREs.
    pub async fn upsert_network(&self, req: UpsertNetworkRequest) -> Result<i64> {
        let (mut it, _) = self
            .intent
            .current()
            .context("no intent generation exists")?;

        let name = req.name.trim().to_string();
        let security = req.security.trim().to_string();
        let original_name = req
            .original_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let is_psk = matches!(security.as_str(), "psk2" | "sae" | "sae-mixed");
        let is_enterprise = matches!(security.as_str(), "wpa2" | "wpa3" | "wpa3-mixed");

        if let Some(orig) = original_name {
            let idx = it
                .ssids
                .iter()
                .position(|s| s.name == orig)
                .ok_or_else(|| anyhow::anyhow!("wifi network {:?} not found", orig))?;
            let prev = it.ssids[idx].clone();

            let passphrase = if is_psk {
                match req.passphrase.as_deref() {
                    Some(p) if !p.is_empty() => p.to_string(),
                    _ => prev.passphrase,
                }
            } else {
                String::new()
            };

            let (radius_server, radius_port, radius_secret) = if is_enterprise {
                let server = req
                    .radius_server
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .or(prev.radius_server);
                let port = req.radius_port.or(prev.radius_port);
                let secret = match req.radius_secret.as_deref() {
                    Some(s) if !s.is_empty() => Some(s.to_string()),
                    _ => prev.radius_secret,
                };
                (server, port, secret)
            } else {
                (None, None, None)
            };

            let (txpower, txpower_dbm) = match (&req.txpower, req.txpower_dbm) {
                (None, None) => (prev.txpower, prev.txpower_dbm),
                (Some(raw), dbm) => {
                    let trimmed = raw.trim();
                    let preset = if trimmed.is_empty() || trimmed == "auto" {
                        None
                    } else {
                        Some(trimmed.to_string())
                    };
                    (preset, dbm)
                }
                (None, Some(dbm)) => (prev.txpower, Some(dbm)),
            };

            let prev_zone = if prev.vlan != 0 {
                it.zones.iter().find(|z| z.vlans.contains(&prev.vlan))
            } else {
                None
            };
            let prev_kind = if !prev.kind.is_empty() {
                prev.kind.clone()
            } else if let Some(z) = prev_zone {
                z.effective_kind().to_string()
            } else {
                "main".to_string()
            };
            let prev_policy = NetworkPolicy {
                internet: prev_zone.map(|z| z.internet).unwrap_or(true),
                mdns_reflect: prev_zone.is_some_and(|z| z.mdns_reflect),
                allow_from_main: prev_zone.is_some_and(|z| z.allow_from_main),
                isolate: prev.isolate || prev_zone.is_some_and(|z| z.isolate_clients),
            };
            let kind = normalize_network_kind(req.kind.as_deref(), &prev_kind)?;
            let kind_changed = kind != prev_kind;
            let base = if kind_changed {
                default_policy_for_kind(&kind)
            } else {
                prev_policy
            };
            let internet = req.internet.unwrap_or(base.internet);
            let mdns_reflect = if kind == "guest" {
                false
            } else {
                req.mdns_reflect.unwrap_or(base.mdns_reflect)
            };
            let allow_from_main = req.allow_from_main.unwrap_or(base.allow_from_main);
            let isolate = req.isolate.unwrap_or(base.isolate);
            let needs_zone = kind != "main"
                || kind_changed
                || req.internet.is_some()
                || req.mdns_reflect.is_some()
                || req.allow_from_main.is_some()
                || isolate
                || !it.zones.is_empty();

            let vlan = match req.vlan {
                Some(vid) => {
                    if vid != 0 {
                        if it.vlans.is_empty() {
                            it.ssids[idx].vlan = vid;
                            promote_unassigned_ssids(&mut it, Some(vid))?;
                        }
                        if needs_zone && it.zones.is_empty() {
                            materialize_zones(&mut it);
                        }
                        ensure_vlan_and_profile(&mut it, vid, &name);
                    }
                    vid
                }
                None => {
                    if prev.vlan == 0 && needs_zone {
                        let vid = allocate_free_vlan(&it, vlan_start_for_kind(&kind))?;
                        it.ssids[idx].vlan = vid;
                        promote_unassigned_ssids(&mut it, Some(vid))?;
                        if it.zones.is_empty() {
                            materialize_zones(&mut it);
                        }
                        ensure_vlan_and_profile(&mut it, vid, &name);
                        vid
                    } else {
                        if needs_zone && prev.vlan != 0 {
                            if it.zones.is_empty() {
                                materialize_zones(&mut it);
                            }
                            ensure_vlan_and_profile(&mut it, prev.vlan, &name);
                        }
                        prev.vlan
                    }
                }
            };

            if vlan != 0 && needs_zone {
                apply_network_policy(
                    &mut it,
                    vlan,
                    &name,
                    &kind,
                    internet,
                    mdns_reflect,
                    allow_from_main,
                    isolate,
                );
            }

            it.ssids[idx] = intent::Ssid {
                name: name.clone(),
                vlan,
                kind: if kind == "main" { String::new() } else { kind },
                passphrase,
                security,
                bands: req.bands.unwrap_or(prev.bands),
                isolate,
                radius_server,
                radius_port,
                radius_secret,
                txpower,
                txpower_dbm,
            };
        } else {
            let kind = normalize_network_kind(req.kind.as_deref(), "main")?;
            let defaults = default_policy_for_kind(&kind);
            let internet = req.internet.unwrap_or(defaults.internet);
            let mdns_reflect = if kind == "guest" {
                false
            } else {
                req.mdns_reflect.unwrap_or(defaults.mdns_reflect)
            };
            let allow_from_main = req.allow_from_main.unwrap_or(defaults.allow_from_main);
            let isolate = req.isolate.unwrap_or(defaults.isolate);
            let needs_zone = kind != "main"
                || req.internet.is_some()
                || req.mdns_reflect.is_some()
                || req.allow_from_main.is_some()
                || isolate
                || !it.zones.is_empty();

            let passphrase = if is_psk {
                req.passphrase.unwrap_or_default()
            } else {
                String::new()
            };
            let (radius_server, radius_port, radius_secret) = if is_enterprise {
                (
                    req.radius_server
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string),
                    req.radius_port,
                    req.radius_secret.filter(|s| !s.is_empty()),
                )
            } else {
                (None, None, None)
            };
            let txpower = req
                .txpower
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty() && *s != "auto")
                .map(str::to_string);

            let vlan = match req.vlan {
                Some(vid) => {
                    if vid != 0 {
                        if it.vlans.is_empty() {
                            promote_unassigned_ssids(&mut it, Some(vid))?;
                        }
                        if needs_zone && it.zones.is_empty() {
                            materialize_zones(&mut it);
                        }
                        ensure_vlan_and_profile(&mut it, vid, &name);
                    }
                    vid
                }
                None => {
                    if it.vlans.is_empty() && it.ssids.is_empty() && !needs_zone {
                        0
                    } else {
                        if it.vlans.is_empty() {
                            promote_unassigned_ssids(&mut it, None)?;
                        }
                        if needs_zone && it.zones.is_empty() {
                            materialize_zones(&mut it);
                        }
                        let vid = allocate_free_vlan(&it, vlan_start_for_kind(&kind))?;
                        ensure_vlan_and_profile(&mut it, vid, &name);
                        vid
                    }
                }
            };

            if vlan != 0 && needs_zone {
                apply_network_policy(
                    &mut it,
                    vlan,
                    &name,
                    &kind,
                    internet,
                    mdns_reflect,
                    allow_from_main,
                    isolate,
                );
            }

            it.ssids.push(intent::Ssid {
                name: name.clone(),
                vlan,
                kind: if kind == "main" { String::new() } else { kind },
                passphrase,
                security,
                bands: req.bands.unwrap_or_default(),
                isolate,
                radius_server,
                radius_port,
                radius_secret,
                txpower,
                txpower_dbm: req.txpower_dbm,
            });
        }

        let gen = self
            .propose_intent(&it, "local-ui", &format!("upsert wifi network {}", name))
            .await
            .context("propose upsert network intent")?;
        Ok(gen)
    }

    /// Removes a Wi-Fi network (SSID) and detaches any WIRE ports referencing
    /// a port profile whose VLAN belonged solely to the deleted SSID.
    pub async fn delete_network(&self, name: &str) -> Result<i64> {
        let target = name.trim();
        if target.is_empty() {
            bail!("network name is required");
        }
        let (mut it, _) = self
            .intent
            .current()
            .context("no intent generation exists")?;
        let idx = it
            .ssids
            .iter()
            .position(|s| s.name == target)
            .ok_or_else(|| anyhow::anyhow!("wifi network {:?} not found", target))?;
        let removed = it.ssids.remove(idx);

        if removed.vlan != 0 && !it.ssids.iter().any(|s| s.vlan == removed.vlan) {
            let orphaned_profiles: BTreeSet<String> = it
                .port_profiles
                .iter()
                .filter(|p| p.pvid == removed.vlan)
                .map(|p| p.name.clone())
                .collect();
            if !orphaned_profiles.is_empty() {
                for w in &mut it.wires {
                    w.ports.retain(|_, prof| !orphaned_profiles.contains(prof));
                }
            }
            let zone_kind = it
                .zones
                .iter()
                .find(|z| z.vlans.contains(&removed.vlan))
                .map(|z| z.effective_kind().to_string());
            let is_iot_or_guest = matches!(removed.effective_kind(), "iot" | "guest")
                || matches!(zone_kind.as_deref(), Some("iot" | "guest"));
            if is_iot_or_guest {
                it.port_profiles.retain(|p| p.pvid != removed.vlan);
                for z in &mut it.zones {
                    z.vlans.retain(|&id| id != removed.vlan);
                }
                it.zones.retain(|z| !z.vlans.is_empty());
            }
        }

        let gen = self
            .propose_intent(&it, "local-ui", &format!("delete wifi network {}", target))
            .await
            .context("propose delete network intent")?;
        Ok(gen)
    }

    /// Assigns (or clears when `network` is `None`/empty) a WIRE Ethernet port
    /// to carry a Wi-Fi network's VLAN.
    pub async fn assign_network_port(
        &self,
        wire_id: &str,
        port: &str,
        network: Option<&str>,
    ) -> Result<i64> {
        let wire_id = wire_id.trim();
        let port = port.trim();
        let network = network.map(str::trim).filter(|s| !s.is_empty());
        if wire_id.is_empty() {
            bail!("wire_id is required");
        }
        if port.is_empty() {
            bail!("port is required");
        }

        let (mut it, _) = self
            .intent
            .current()
            .context("no intent generation exists")?;
        if !it.wires.iter().any(|w| w.wire_id == wire_id) {
            bail!("wire {} is not in current intent", wire_id);
        }

        let comment = match network {
            None => {
                let w = it
                    .wires
                    .iter_mut()
                    .find(|w| w.wire_id == wire_id)
                    .expect("wire exists");
                w.ports.remove(port);
                format!("unassign port {} on {}", port, wire_id)
            }
            Some(net_name) => {
                let ssid_idx = it
                    .ssids
                    .iter()
                    .position(|s| s.name == net_name)
                    .ok_or_else(|| anyhow::anyhow!("wifi network {:?} not found", net_name))?;
                if it.ssids[ssid_idx].vlan == 0 {
                    let target_vid = allocate_free_vlan(&it, 20)?;
                    let target_name = it.ssids[ssid_idx].name.clone();
                    ensure_vlan_and_profile(&mut it, target_vid, &target_name);
                    it.ssids[ssid_idx].vlan = target_vid;
                    promote_unassigned_ssids(&mut it, None)?;
                }
                let ssid_vlan = it.ssids[ssid_idx].vlan;
                let ssid_name = it.ssids[ssid_idx].name.clone();
                let profile_name = ensure_vlan_and_profile(&mut it, ssid_vlan, &ssid_name);
                let w = it
                    .wires
                    .iter_mut()
                    .find(|w| w.wire_id == wire_id)
                    .expect("wire exists");
                w.ports.insert(port.to_string(), profile_name);
                format!("assign port {} on {} -> {}", port, wire_id, net_name)
            }
        };

        let gen = self
            .propose_intent(&it, "local-ui", &comment)
            .await
            .context("propose port assignment intent")?;
        Ok(gen)
    }

    async fn wait_wire_client(
        &self,
        wire_id: Option<&str>,
    ) -> Result<(Arc<WireSession>, Arc<ubus::Client>)> {
        wait_wire_client_inner(&self.inner, wire_id).await
    }

    /// Returns hardware info for the specified (or first connected) WIRE,
    /// checking static configuration and the discovery cache before calling
    /// `headwire.device.info` over ubus.
    pub async fn device_info(&self, wire_id: Option<&str>) -> Result<render::Device> {
        if let Some(id) = wire_id.filter(|s| !s.is_empty()) {
            if let Some(dev) = self.inner.cached_device_for_wire(id) {
                return Ok(dev);
            }
        }
        let (ws, client) = self.wait_wire_client(wire_id).await?;
        discover_device(&self.inner, &ws.wire_id, &client).await
    }

    /// Invokes `headwire.wifi.scan` over the active ubus session of the
    /// specified (or first connected) WIRE.
    pub async fn scan_wifi(&self, wire_id: Option<&str>, device: Option<&str>) -> Result<Value> {
        let (_ws, client) = self.wait_wire_client(wire_id).await?;

        let mut args = Map::new();
        if let Some(dev) = device.filter(|s| !s.is_empty()) {
            args.insert("device".to_string(), Value::String(dev.to_string()));
        }

        let reply = tokio::time::timeout(
            std::time::Duration::from_secs(30),
            client.call("headwire.wifi", "scan", args),
        )
        .await
        .context("wifi scan timed out")?
        .context("headwire.wifi scan")?;
        Ok(Value::Object(reply))
    }

    /// Updates or adds a `wifi_sta` uplink in the current intent, proposes a
    /// new generation, and reconciles all connected WIREs.
    pub async fn update_wifi_sta(&self, req: WifiStaUpdate) -> Result<i64> {
        let (mut it, _) = self
            .intent
            .current()
            .context("no intent generation exists")?;
        let connected = self.connected_wires();
        let w = find_target_wire_mut(&mut it, req.wire_id.as_deref(), &connected)?;
        ensure_uplinks(w);

        let uplink_name = req
            .name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("wwan")
            .to_string();
        let bssid = req
            .bssid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let passphrase = req.passphrase.unwrap_or_default();

        if let Some(existing) = w.uplinks.iter_mut().find(|u| u.name == uplink_name) {
            if existing.kind != intent::UplinkKind::WifiSta {
                bail!(
                    "wire {}: uplink {:?} already exists and is not wifi_sta",
                    w.wire_id,
                    uplink_name
                );
            }
            existing.device = req.device;
            existing.ssid = req.ssid.clone();
            existing.bssid = bssid;
            existing.security = req.security;
            existing.passphrase = passphrase;
            existing.untrusted = req.untrusted;
            existing.captive_portal = req.captive_portal;
        } else {
            w.uplinks.push(intent::Uplink {
                name: uplink_name.clone(),
                kind: intent::UplinkKind::WifiSta,
                device: req.device,
                ssid: req.ssid.clone(),
                bssid,
                security: req.security,
                passphrase,
                untrusted: req.untrusted,
                captive_portal: req.captive_portal,
                ..Default::default()
            });
        }

        let gen = self
            .propose_intent(
                &it,
                "local-ui",
                &format!("wifi_sta {} -> {}", uplink_name, req.ssid),
            )
            .await
            .context("propose wifi_sta intent")?;
        Ok(gen)
    }

    /// Toggles `captive_portal` on a `wifi_sta` uplink in the current intent,
    /// proposes a new generation, and reconciles all connected WIREs.
    pub async fn set_captive_portal(
        &self,
        wire_id: Option<&str>,
        uplink_name: Option<&str>,
        enabled: bool,
    ) -> Result<i64> {
        let (mut it, _) = self
            .intent
            .current()
            .context("no intent generation exists")?;
        let connected = self.connected_wires();
        let w = find_target_wire_mut(&mut it, wire_id, &connected)?;

        let target = match uplink_name.map(str::trim).filter(|s| !s.is_empty()) {
            Some(name) => w
                .uplinks
                .iter_mut()
                .find(|u| u.name == name)
                .ok_or_else(|| {
                    anyhow::anyhow!("wire {}: uplink {:?} not found", w.wire_id, name)
                })?,
            None => w
                .uplinks
                .iter_mut()
                .find(|u| u.kind == intent::UplinkKind::WifiSta)
                .ok_or_else(|| anyhow::anyhow!("wire {} has no wifi_sta uplink", w.wire_id))?,
        };
        if target.kind != intent::UplinkKind::WifiSta {
            bail!(
                "wire {}: uplink {:?} is not wifi_sta",
                w.wire_id,
                target.name
            );
        }
        target.captive_portal = enabled;
        let name = target.name.clone();

        let gen = self
            .propose_intent(
                &it,
                "local-ui",
                &format!("captive_portal {} = {}", name, enabled),
            )
            .await
            .context("propose captive_portal intent")?;
        Ok(gen)
    }

    /// Initializes generation 1 from the connected WIRE's discovered hardware
    /// and the supplied setup parameters, then reconciles all connected WIREs.
    ///
    /// Returns [`IntentAlreadyInitializedError`] if any generation already exists.
    pub async fn initial_setup(&self, req: InitialSetupRequest) -> Result<i64> {
        match self.intent.current() {
            Ok((_, gen)) => {
                return Err(IntentAlreadyInitializedError(format!(
                    "intent is already initialized at generation {gen}"
                ))
                .into());
            }
            Err(err) if err.downcast_ref::<intent::NoGenerationsError>().is_some() => {}
            Err(err) => return Err(err).context("intent current"),
        }

        let connected = self.connected_wires();
        let wire_id = match req
            .wire_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(id) => {
                if !connected.iter().any(|c| c == id) {
                    return Err(NoConnectedWireError(format!("wire {id} is not connected")).into());
                }
                id.to_string()
            }
            None => connected
                .first()
                .cloned()
                .ok_or_else(|| NoConnectedWireError("no wire is connected".to_string()))?,
        };

        let pubkey = self
            .registry
            .approved_list()
            .context("list approved wires")?
            .into_iter()
            .find(|a| a.wire_id == wire_id)
            .map(|a| a.pubkey)
            .ok_or_else(|| anyhow::anyhow!("wire {wire_id} is not approved in the registry"))?;

        let dev = match self.device_info(Some(&wire_id)).await {
            Ok(d) => d,
            Err(err) if is_ubus_missing(&err) => render::Device::default(),
            Err(err) => return Err(err).context("discover device"),
        };

        let site_name = req
            .site_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("travel")
            .to_string();
        let router_name = req
            .router_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("router")
            .to_string();
        let domain = req
            .domain
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("lan")
            .to_string();
        let country = req
            .country
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("US")
            .to_ascii_uppercase();
        let mgmt_vlan = req.mgmt_vlan.unwrap_or(4094);

        let wan_port = req
            .wan_port
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| {
                dev.ports
                    .iter()
                    .find(|p| p.role == "wan")
                    .map(|p| p.name.clone())
            })
            .unwrap_or_else(|| "eth0".to_string());

        let (vlans, zones, ssid_vlan) = match req
            .lan_cidr
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(cidr) => {
                // intent::Vlan rejects VLAN 1; use VLAN 10 (or 2 if mgmt_vlan occupies 10).
                let vlan_id = if mgmt_vlan == 10 { 2 } else { 10 };
                (
                    vec![intent::Vlan {
                        id: vlan_id,
                        name: "lan".to_string(),
                        ipv4_subnet: cidr.to_string(),
                        no_dhcp: false,
                    }],
                    vec![intent::Zone {
                        name: "lan".to_string(),
                        vlans: vec![vlan_id],
                        internet: true,
                        ..Default::default()
                    }],
                    vlan_id,
                )
            }
            None => (Vec::new(), Vec::new(), 0),
        };

        let ap_security = req
            .ap_security
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("sae-mixed")
            .to_string();

        let mut uplinks = vec![intent::Uplink {
            name: "wan".to_string(),
            kind: intent::UplinkKind::Ethernet,
            device: wan_port,
            metric: Some(10),
            ..Default::default()
        }];

        if let Some(cell_dev) = req
            .cellular_device
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let apn = req
                .cellular_apn
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            uplinks.push(intent::Uplink {
                name: "usbwan".to_string(),
                kind: intent::UplinkKind::Cellular,
                device: cell_dev.to_string(),
                apn,
                mtu: req.cellular_mtu,
                metric: Some(req.cellular_metric.unwrap_or(30)),
                ..Default::default()
            });
        }

        let tailscale = req.tailscale_enabled.then(|| intent::TailscaleConfig {
            tailnet_domain: req
                .tailscale_domain
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .to_string(),
            auth_key: req
                .tailscale_auth_key
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            advertise_exit_node: req.tailscale_exit_node,
            ssh: req.tailscale_ssh,
            accept_routes: req.tailscale_accept_routes.unwrap_or(true),
            peers: Vec::new(),
        });

        let it = intent::Intent {
            site: intent::Site {
                site_id: self.site_id.clone(),
                name: site_name,
                domain,
                country,
                mgmt_vlan,
                ..Default::default()
            },
            vlans,
            zones,
            ssids: vec![intent::Ssid {
                name: req.ap_ssid.trim().to_string(),
                vlan: ssid_vlan,
                passphrase: req.ap_passphrase,
                security: ap_security,
                bands: Vec::new(),
                isolate: false,
                ..Default::default()
            }],
            port_profiles: Vec::new(),
            wires: vec![intent::Wire {
                wire_id,
                pubkey,
                name: router_name,
                wan_port: String::new(),
                uplinks,
                meshing: None,
                ports: Default::default(),
            }],
            tailscale,
        };

        let gen = self
            .propose_intent(&it, "local-ui", "initial setup")
            .await
            .context("propose initial setup intent")?;
        Ok(gen)
    }

    /// Invokes `headwire.tailscale.status` over the active ubus session of the
    /// specified (or first connected) WIRE.
    pub async fn tailscale_status(&self, wire_id: Option<&str>) -> Result<Value> {
        let (_ws, client) = self.wait_wire_client(wire_id).await?;
        let reply = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            client.call("headwire.tailscale", "status", Map::new()),
        )
        .await
        .context("tailscale status timed out")?
        .context("headwire.tailscale status")?;
        Ok(Value::Object(reply))
    }

    /// Updates site Tailscale settings in the current intent, proposes a new
    /// generation, and reconciles all connected WIREs.
    ///
    /// Preserves any existing `auth_key` when `req.auth_key` is absent/empty
    /// and `req.clear_auth_key` is `false`.
    pub async fn update_tailscale(&self, req: TailscaleUpdate) -> Result<i64> {
        let (mut it, _) = self
            .intent
            .current()
            .context("no intent generation exists")?;

        let comment = if !req.enabled {
            it.tailscale = None;
            "tailscale disabled"
        } else {
            let prev = it.tailscale.unwrap_or_default();
            let auth_key = if req.clear_auth_key {
                None
            } else if let Some(key) = req
                .auth_key
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(key.to_string())
            } else {
                prev.auth_key
            };
            let tailnet_domain = match req.tailnet_domain {
                Some(dom) => dom.trim().to_string(),
                None => prev.tailnet_domain,
            };
            it.tailscale = Some(intent::TailscaleConfig {
                tailnet_domain,
                auth_key,
                advertise_exit_node: req.advertise_exit_node,
                ssh: req.ssh,
                accept_routes: req.accept_routes,
                peers: prev.peers,
            });
            "tailscale updated"
        };

        let gen = self
            .propose_intent(&it, "local-ui", comment)
            .await
            .context("propose tailscale intent")?;
        Ok(gen)
    }

    /// Adds, updates, or removes a `cellular` uplink on the target WIRE,
    /// proposes a new generation, and reconciles all connected WIREs.
    pub async fn update_cellular(&self, req: CellularUpdate) -> Result<i64> {
        let (mut it, _) = self
            .intent
            .current()
            .context("no intent generation exists")?;
        let connected = self.connected_wires();
        let w = find_target_wire_mut(&mut it, req.wire_id.as_deref(), &connected)?;
        ensure_uplinks(w);

        let explicit_name = req.name.as_deref().map(str::trim).filter(|s| !s.is_empty());
        let uplink_name = explicit_name.unwrap_or("usbwan").to_string();

        let comment = if !req.enabled {
            let before = w.uplinks.len();
            w.uplinks.retain(|u| {
                if explicit_name.is_some() {
                    !(u.name == uplink_name && u.kind == intent::UplinkKind::Cellular)
                } else {
                    u.kind != intent::UplinkKind::Cellular
                }
            });
            if w.uplinks.len() == before
                && explicit_name.is_some()
                && w.uplinks.iter().any(|u| u.name == uplink_name)
            {
                bail!(
                    "wire {}: uplink {:?} is not cellular",
                    w.wire_id,
                    uplink_name
                );
            }
            format!("cellular {} disabled", uplink_name)
        } else {
            let device = req
                .device
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| anyhow::anyhow!("cellular device sysfs path is required"))?
                .to_string();
            let apn = req
                .apn
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let metric = req.metric.unwrap_or(30);

            if let Some(existing) = w.uplinks.iter_mut().find(|u| u.name == uplink_name) {
                if existing.kind != intent::UplinkKind::Cellular {
                    bail!(
                        "wire {}: uplink {:?} already exists and is not cellular",
                        w.wire_id,
                        uplink_name
                    );
                }
                existing.device = device;
                existing.apn = apn;
                existing.mtu = req.mtu;
                existing.metric = Some(metric);
            } else {
                w.uplinks.push(intent::Uplink {
                    name: uplink_name.clone(),
                    kind: intent::UplinkKind::Cellular,
                    device,
                    apn,
                    mtu: req.mtu,
                    metric: Some(metric),
                    ..Default::default()
                });
            }
            format!("cellular {} updated", uplink_name)
        };

        let gen = self
            .propose_intent(&it, "local-ui", &comment)
            .await
            .context("propose cellular intent")?;
        Ok(gen)
    }

    /// Listens on `listen_addr`, optionally announces via mDNS (§6.5), and
    /// serves gateway sessions until `shutdown` signals `true` (or its sender
    /// drops).
    pub async fn serve(&self, listen_addr: &str, shutdown: watch::Receiver<bool>) -> Result<()> {
        let bind_addr = if listen_addr.is_empty() {
            format!("0.0.0.0:{}", gateway::MGMT_PORT)
        } else if listen_addr.starts_with(':') {
            format!("0.0.0.0{listen_addr}")
        } else {
            listen_addr.to_string()
        };

        let listener = TcpListener::bind(&bind_addr).await?;
        let local_addr = listener.local_addr()?;

        let mut _announcer = None;
        if !self.inner.disable_discovery {
            let head_id = registry::wire_id(&self.static_key.public);
            match discovery::announce(local_addr.port(), &self.site_id, head_id) {
                Ok(ann) => {
                    info!(
                        head_id = %hex::encode(head_id),
                        port = local_addr.port(),
                        "mDNS discovery active"
                    );
                    _announcer = Some(ann);
                }
                Err(err) => {
                    warn!(%err, "mDNS discovery announce failed; continuing without mDNS");
                }
            }
        }

        info!(addr = %local_addr, site_id = %self.site_id, "controller listening");

        let mut rpc_task: Option<JoinHandle<Result<()>>> = None;
        let mut leader_task: Option<JoinHandle<()>> = None;
        let mut applied_task: Option<JoinHandle<()>> = None;
        let mut auto_ha_task: Option<JoinHandle<()>> = None;

        if let Some(ref cluster) = self.inner.cluster {
            let mut metrics_rx = cluster.subscribe_metrics();
            let mut applied_rx = cluster.subscribe_applied();
            let mut was_leader = cluster.is_leader();

            cluster.bootstrap_if_needed().await?;

            rpc_task = Some(tokio::spawn(
                Arc::clone(cluster).serve_rpc(shutdown.clone()),
            ));

            let leader_inner = Arc::clone(&self.inner);
            let mut leader_shutdown = shutdown.clone();
            leader_task = Some(tokio::spawn(async move {
                let initial_leader = metrics_rx.borrow().state.is_leader();
                if !was_leader && initial_leader {
                    on_become_leader(&leader_inner).await;
                }
                was_leader = initial_leader;

                loop {
                    if *leader_shutdown.borrow() {
                        break;
                    }
                    tokio::select! {
                        changed = metrics_rx.changed() => {
                            if changed.is_err() {
                                break;
                            }
                            let is_leader = metrics_rx.borrow().state.is_leader();
                            if !was_leader && is_leader {
                                on_become_leader(&leader_inner).await;
                            }
                            was_leader = is_leader;
                        }
                        res = leader_shutdown.changed() => {
                            if res.is_err() || *leader_shutdown.borrow() {
                                break;
                            }
                        }
                    }
                }
            }));

            let applied_inner = Arc::clone(&self.inner);
            let mut applied_shutdown = shutdown.clone();
            applied_task = Some(tokio::spawn(async move {
                loop {
                    if *applied_shutdown.borrow() {
                        break;
                    }
                    tokio::select! {
                        ev = applied_rx.recv() => {
                            match ev {
                                Ok(raft::AppliedEvent::IntentChanged(_)) => {
                                    if applied_inner.is_leader() {
                                        reconcile_all_inner(&applied_inner).await;
                                    }
                                }
                                Ok(raft::AppliedEvent::WiresChanged { revoked_wire_id, .. }) => {
                                    if let Some(ref wid) = revoked_wire_id {
                                        disconnect_revoked_wire(&applied_inner, wid);
                                    }
                                    if applied_inner.is_leader() {
                                        if let Err(err) = push_wires_to_all_inner(&applied_inner).await {
                                            warn!(%err, "failed to push wires.signed after Raft apply");
                                        }
                                        if revoked_wire_id.is_some() {
                                            push_stored_deny_macs_if_leader(&applied_inner).await;
                                        }
                                    }
                                }
                                Ok(raft::AppliedEvent::HeadsChanged(_)) => {
                                    if applied_inner.is_leader() {
                                        if let Err(err) = push_heads_to_all_inner(&applied_inner).await {
                                            warn!(%err, "failed to push heads.signed after Raft apply");
                                        }
                                    }
                                }
                                Ok(raft::AppliedEvent::RevokedMacRecorded) => {
                                    push_stored_deny_macs_if_leader(&applied_inner).await;
                                }
                                Ok(raft::AppliedEvent::RfPlanChanged(_)) => {
                                    if applied_inner.is_leader() {
                                        applied_inner.reconcile_epoch.fetch_add(1, Ordering::AcqRel);
                                        reconcile_all_inner(&applied_inner).await;
                                    }
                                }
                                Err(broadcast::error::RecvError::Lagged(skipped)) => {
                                    warn!(skipped, "Raft applied event receiver lagged; converging all WIREs");
                                    if applied_inner.is_leader() {
                                        if let Err(err) = push_wires_to_all_inner(&applied_inner).await {
                                            warn!(%err, "failed to push wires.signed after lag");
                                        }
                                        if let Err(err) = push_heads_to_all_inner(&applied_inner).await {
                                            warn!(%err, "failed to push heads.signed after lag");
                                        }
                                        applied_inner.reconcile_epoch.fetch_add(1, Ordering::AcqRel);
                                        reconcile_all_inner(&applied_inner).await;
                                    }
                                }
                                Err(broadcast::error::RecvError::Closed) => break,
                            }
                        }
                        res = applied_shutdown.changed() => {
                            if res.is_err() || *applied_shutdown.borrow() {
                                break;
                            }
                        }
                    }
                }
            }));

            let auto_ha_inner = Arc::clone(&self.inner);
            let auto_ha_cluster = Arc::clone(cluster);
            let mut auto_ha_shutdown = shutdown.clone();
            auto_ha_task = Some(tokio::spawn(async move {
                let interval = std::time::Duration::from_secs(2);
                loop {
                    if *auto_ha_shutdown.borrow() {
                        break;
                    }
                    tokio::select! {
                        _ = tokio::time::sleep(interval) => {
                            if auto_ha_inner.is_leader()
                                && !auto_ha_cluster.status().learners.is_empty()
                            {
                                reconcile_auto_ha(&auto_ha_inner).await;
                            }
                        }
                        res = auto_ha_shutdown.changed() => {
                            if res.is_err() || *auto_ha_shutdown.borrow() {
                                break;
                            }
                        }
                    }
                }
            }));
        }

        let replan_inner = Arc::clone(&self.inner);
        let mut replan_shutdown = shutdown.clone();
        let replan_task = tokio::spawn(async move {
            loop {
                if *replan_shutdown.borrow() {
                    break;
                }
                let wait =
                    duration_until_next_utc_hour(chrono::Utc::now(), rf::NIGHTLY_REPLAN_HOUR_UTC);
                info!(
                    wait_secs = wait.as_secs(),
                    hour_utc = rf::NIGHTLY_REPLAN_HOUR_UTC,
                    "scheduled nightly RF re-plan"
                );
                tokio::select! {
                    _ = tokio::time::sleep(wait) => {
                        if !replan_inner.is_leader() {
                            info!("nightly RF re-plan skipped: not Raft leader");
                            continue;
                        }
                        match run_rf_plan_inner(&replan_inner, false).await {
                            Ok(res) => {
                                info!(
                                    version = res.plan.version,
                                    changed = res.changed,
                                    telemetry_count = res.telemetry_count,
                                    "nightly RF re-plan completed"
                                );
                            }
                            Err(err) if err.chain().any(|e| e.is::<intent::NoGenerationsError>()) => {
                                info!("nightly RF re-plan skipped: no intent generation");
                            }
                            Err(err) => {
                                warn!(%err, "nightly RF re-plan failed");
                            }
                        }
                    }
                    res = replan_shutdown.changed() => {
                        if res.is_err() || *replan_shutdown.borrow() {
                            break;
                        }
                    }
                }
            }
        });

        let tel_inner = Arc::clone(&self.inner);
        let mut tel_shutdown = shutdown.clone();
        let tel_task = tokio::spawn(async move {
            let interval = std::time::Duration::from_secs(telemetry::TELEMETRY_POLL_INTERVAL_SECS);
            loop {
                if *tel_shutdown.borrow() {
                    break;
                }
                tokio::select! {
                    _ = tokio::time::sleep(interval) => {
                        if let Err(err) = collect_telemetry_inner(&tel_inner).await {
                            warn!(%err, "periodic telemetry collection failed");
                        }
                    }
                    res = tel_shutdown.changed() => {
                        if res.is_err() || *tel_shutdown.borrow() {
                            break;
                        }
                    }
                }
            }
        });

        let res = self.gateway.serve(listener, shutdown).await;
        replan_task.abort();
        tel_task.abort();
        if let Some(t) = leader_task {
            t.abort();
            let _ = t.await;
        }
        if let Some(t) = applied_task {
            t.abort();
            let _ = t.await;
        }
        if let Some(t) = auto_ha_task {
            t.abort();
            let _ = t.await;
        }
        if let Some(t) = rpc_task {
            match t.await {
                Ok(Ok(())) => {}
                Ok(Err(err)) => warn!(%err, "raft RPC server exited with error"),
                Err(err) => warn!(%err, "raft RPC server task panicked"),
            }
        }
        if let Some(ref cluster) = self.inner.cluster {
            if let Err(err) = cluster.shutdown().await {
                warn!(%err, "raft cluster shutdown failed");
            }
        }
        res
    }

    /// Reconciles all currently connected WIREs against the current intent
    /// generation.
    pub async fn reconcile_all(&self) {
        reconcile_all_inner(&self.inner).await;
    }

    /// Polls `headwire.wifi survey` on every connected WIRE, persists valid
    /// telemetry in `self.rf`, and returns the collected snapshots.
    pub async fn collect_rf_telemetry(&self) -> Result<Vec<rf::WireTelemetry>> {
        collect_rf_telemetry_inner(&self.inner).await
    }

    /// Collects fresh RF telemetry from connected WIREs, recomputes the
    /// site-wide RF plan, persists it if changed (or if none exists), and
    /// reconciles all connected WIREs at the current intent generation.
    pub async fn run_rf_plan(&self, force: bool) -> Result<RfReplanResult> {
        run_rf_plan_inner(&self.inner, force).await
    }

    /// Returns the latest RF plan, stored telemetry, and a redacted roaming
    /// summary (never exposing pairwise `r0kh`/`r1kh` FT keys).
    pub fn rf_status(&self) -> Result<RfStatusSnapshot> {
        let plan = self.rf.latest_plan().context("load latest RF plan")?;
        let telemetry = self
            .rf
            .all_telemetry()
            .context("load persisted RF telemetry")?;
        let roaming_summary = match self.intent.current() {
            Ok((it, _)) => {
                let devices = self.inner.devices_for_intent(&it, None);
                let site_roaming =
                    rf::generate_site_roaming(&it, &devices, plan.as_ref(), &self.rf.ft_secret());
                site_roaming
                    .wires
                    .into_iter()
                    .map(|(wire_id, cfg)| {
                        let bss = cfg
                            .bss
                            .into_iter()
                            .map(|(radio_name, ssid_map)| {
                                let summaries = ssid_map
                                    .into_iter()
                                    .map(|(ssid_name, b)| {
                                        (
                                            ssid_name,
                                            BssRoamingSummary {
                                                macaddr: b.macaddr,
                                                mobility_domain: b.mobility_domain,
                                                nasid: b.nasid,
                                                wpa_key_mgmt: b.wpa_key_mgmt,
                                                r0kh_count: b.r0kh.len(),
                                                r1kh_count: b.r1kh.len(),
                                                rrm_neighbors_count: b.rrm_neighbors.len(),
                                            },
                                        )
                                    })
                                    .collect();
                                (radio_name, summaries)
                            })
                            .collect();
                        (
                            wire_id,
                            WireRoamingSummary {
                                usteer_enabled: cfg.usteer_enabled,
                                usteer_ssids: cfg.usteer_ssids,
                                usteer_peer_addrs: cfg.usteer_peer_addrs,
                                bss,
                            },
                        )
                    })
                    .collect()
            }
            Err(err) if err.downcast_ref::<intent::NoGenerationsError>().is_some() => {
                BTreeMap::new()
            }
            Err(err) => return Err(err).context("intent current"),
        };

        Ok(RfStatusSnapshot {
            plan,
            telemetry,
            roaming_summary,
        })
    }

    /// Pushes the latest `wires.signed` list to every currently connected WIRE
    /// that exposes `headwire.fabric` (leader-only when clustered).
    pub async fn push_wires_to_all(&self) -> Result<()> {
        push_wires_to_all_inner(&self.inner).await
    }

    async fn push_wires_blob_to_all(&self, ver: u64, blob: Vec<u8>) {
        push_wires_blob_to_all_inner(&self.inner, ver, blob).await;
    }

    /// Pushes the latest `heads.signed` list to every currently connected WIRE
    /// that exposes `headwire.device` (leader-only when clustered).
    pub async fn push_heads_to_all(&self) -> Result<()> {
        push_heads_to_all_inner(&self.inner).await
    }

    async fn push_heads_blob_to_all(&self, ver: u64, blob: Vec<u8>) {
        push_heads_blob_to_all_inner(&self.inner, ver, blob).await;
    }

    /// Records a discovered pending WIRE in the registry (via Raft when clustered)
    /// and returns its derived 12-hex `wire_id`.
    pub async fn report_pending_wire(
        &self,
        pubkey: &[u8; 32],
        reported_by: &str,
        observed_port: &str,
    ) -> Result<String> {
        let wire_id = hex::encode(registry::wire_id(pubkey));
        match &self.inner.cluster {
            Some(c) => match c
                .submit(raft::ClusterCommand::ReportPendingWire {
                    pubkey: *pubkey,
                    reported_by: reported_by.to_string(),
                    observed_port: observed_port.to_string(),
                })
                .await
                .with_context(|| format!("report pending wire {wire_id}"))?
            {
                raft::ClusterResponse::Ok => {}
                raft::ClusterResponse::Error(msg) => {
                    bail!("report pending wire {wire_id}: {msg}")
                }
                other => bail!("unexpected ReportPendingWire response: {other:?}"),
            },
            None => {
                self.registry
                    .report_pending(pubkey, reported_by, observed_port)
                    .with_context(|| format!("report pending wire {wire_id}"))?;
            }
        }
        Ok(wire_id)
    }

    /// Enrolls a pending WIRE in the registry (via Raft when clustered) and pushes
    /// the newly signed `wires.signed` list to all currently connected WIREs when
    /// this node is the leader.
    pub async fn approve_wire(&self, wire_id: &str, approved_by: &str) -> Result<(u64, Vec<u8>)> {
        let (ver, blob) = match &self.inner.cluster {
            Some(c) => match c
                .submit(raft::ClusterCommand::ApproveWire {
                    wire_id: wire_id.to_string(),
                    approved_by: approved_by.to_string(),
                })
                .await
                .with_context(|| format!("approve wire {wire_id}"))?
            {
                raft::ClusterResponse::SignedList { version, blob } => (version, blob),
                raft::ClusterResponse::Error(msg) => bail!("approve wire {wire_id}: {msg}"),
                other => bail!("unexpected ApproveWire response: {other:?}"),
            },
            None => self
                .registry
                .approve(wire_id, approved_by)
                .with_context(|| format!("approve wire {wire_id}"))?,
        };
        if self.is_leader() {
            self.push_wires_blob_to_all(ver, blob.clone()).await;
        }
        Ok((ver, blob))
    }

    /// Revokes an enrolled WIRE in the registry (via Raft when clustered), closes
    /// its active management session if connected, and pushes the newly signed
    /// `wires.signed` list to all remaining connected WIREs when this node is the leader.
    pub async fn revoke_wire(&self, wire_id: &str, revoked_by: &str) -> Result<(u64, Vec<u8>)> {
        let (ver, blob) = match &self.inner.cluster {
            Some(c) => match c
                .submit(raft::ClusterCommand::RevokeWire {
                    wire_id: wire_id.to_string(),
                    revoked_by: revoked_by.to_string(),
                })
                .await
                .with_context(|| format!("revoke wire {wire_id}"))?
            {
                raft::ClusterResponse::SignedList { version, blob } => (version, blob),
                raft::ClusterResponse::Error(msg) => bail!("revoke wire {wire_id}: {msg}"),
                other => bail!("unexpected RevokeWire response: {other:?}"),
            },
            None => self
                .registry
                .revoke(wire_id, revoked_by)
                .with_context(|| format!("revoke wire {wire_id}"))?,
        };

        disconnect_revoked_wire(&self.inner, wire_id);

        if self.is_leader() {
            self.push_wires_blob_to_all(ver, blob.clone()).await;
            push_stored_deny_macs_if_leader(&self.inner).await;

            if let Some(ref cluster) = self.inner.cluster {
                let mapped = self
                    .inner
                    .wire_head_nodes
                    .lock()
                    .unwrap()
                    .get(wire_id)
                    .cloned();
                if let Some((node_id, head_id)) = mapped {
                    if node_id != cluster.node_id() {
                        let st = cluster.status();
                        let voters: BTreeSet<u64> = st.voters.into_iter().collect();
                        let mut ready_to_remove = true;
                        if voters.contains(&node_id) {
                            let caught_up = cluster.caught_up_learners();
                            if let Some(next_voters) = raft::compute_voter_replacement_set(
                                &voters,
                                node_id,
                                &caught_up,
                                cluster.node_id(),
                            ) {
                                info!(
                                    wire_id = %wire_id,
                                    removed_node = node_id,
                                    ?voters,
                                    ?next_voters,
                                    "auto-ha: replacing revoked voter before removal"
                                );
                                if let Err(err) = cluster.promote_voters(next_voters).await {
                                    warn!(
                                        wire_id = %wire_id,
                                        node_id,
                                        %err,
                                        "auto-ha: failed to replace voter for revoked wire"
                                    );
                                    ready_to_remove = false;
                                }
                            } else {
                                warn!(
                                    wire_id = %wire_id,
                                    node_id,
                                    "auto-ha: cannot compute replacement voter set for revoked wire"
                                );
                                ready_to_remove = false;
                            }
                        }
                        if ready_to_remove {
                            match cluster.remove_member(node_id, &head_id, revoked_by).await {
                                Ok((hver, hblob)) => {
                                    self.inner.wire_head_nodes.lock().unwrap().remove(wire_id);
                                    self.push_heads_blob_to_all(hver, hblob).await;
                                }
                                Err(err) => {
                                    warn!(
                                        wire_id = %wire_id,
                                        node_id,
                                        %err,
                                        "auto-ha: failed to remove cluster member for revoked wire"
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
        Ok((ver, blob))
    }

    #[cfg(test)]
    async fn push_deny_macs_to_all(&self, macs: Vec<String>) {
        push_deny_macs_to_all_inner(&self.inner, macs).await;
    }

    /// Invokes `headwire.fabric arm_port` on a connected WIRE (§5.11 strict
    /// adoption mode).
    pub async fn arm_port(
        &self,
        wire_id: &str,
        port: &str,
        duration_s: Option<i32>,
    ) -> Result<Value> {
        let port = port.trim();
        if port.is_empty() {
            bail!("port is required");
        }
        let (_ws, client) = self.wait_wire_client(Some(wire_id)).await?;
        let mut args = Map::new();
        args.insert("port".to_string(), Value::String(port.to_string()));
        if let Some(dur) = duration_s {
            args.insert("duration_s".to_string(), Value::from(dur));
        }
        let reply = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            client.call("headwire.fabric", "arm_port", args),
        )
        .await
        .context("headwire.fabric arm_port timed out")?
        .context("headwire.fabric arm_port")?;
        Ok(Value::Object(reply))
    }

    /// Returns a fabric status snapshot: current `wires.signed` version,
    /// pending and approved WIRE lists from the registry, per-connected-WIRE
    /// `headwire.fabric status` replies, and recent fabric alerts.
    pub async fn fabric_status(&self) -> Result<FabricStatusSnapshot> {
        let wires_version = match self.registry.wires_signed() {
            Ok((ver, _)) => Some(ver),
            Err(err) if err.downcast_ref::<registry::NoListError>().is_some() => None,
            Err(err) => return Err(err).context("registry wires_signed"),
        };
        let pending = self.registry.pending_list().context("list pending wires")?;
        let approved = self
            .registry
            .approved_list()
            .context("list approved wires")?;
        let alerts = self.inner.alerts.lock().unwrap().iter().cloned().collect();

        let list: Vec<Arc<WireSession>> = {
            let tables = self.inner.sessions.lock().unwrap();
            tables.by_wire.values().cloned().collect()
        };

        let mut join_set = JoinSet::new();
        for ws in list {
            join_set.spawn(async move {
                let client = wait_session_ready(&ws).await?;
                match tokio::time::timeout(
                    std::time::Duration::from_secs(5),
                    client.call("headwire.fabric", "status", Map::new()),
                )
                .await
                {
                    Ok(Ok(reply)) => Some((ws.wire_id.clone(), Value::Object(reply))),
                    Ok(Err(err)) if is_ubus_missing(&err) => None,
                    Ok(Err(err)) => {
                        warn!(wire_id = %ws.wire_id, %err, "headwire.fabric status failed");
                        None
                    }
                    Err(_) => {
                        warn!(wire_id = %ws.wire_id, "headwire.fabric status timed out");
                        None
                    }
                }
            });
        }

        let mut wires = BTreeMap::new();
        while let Some(res) = join_set.join_next().await {
            if let Ok(Some((wire_id, status))) = res {
                wires.insert(wire_id, status);
            }
        }

        Ok(FabricStatusSnapshot {
            wires_version,
            pending,
            approved,
            wires,
            alerts,
        })
    }

    /// Returns wireless backhaul status: the HEAD's DPP configurator public
    /// key (`dpp_csign`), site-level meshing default, per-connected-WIRE
    /// `headwire.backhaul status` replies, and recent OTA DPP relay frames (§5.4, §5.8, §5.11).
    pub async fn backhaul_status(&self) -> Result<BackhaulStatusSnapshot> {
        let dpp_csign = self.registry.dpp_csign_hex();
        let meshing = match self.intent.current() {
            Ok((it, _)) => it.site.meshing,
            Err(err) if err.downcast_ref::<intent::NoGenerationsError>().is_some() => false,
            Err(err) => return Err(err).context("intent current"),
        };
        let dpp_relay_events = self
            .inner
            .dpp_relay_log
            .lock()
            .unwrap()
            .iter()
            .cloned()
            .collect();

        let list: Vec<Arc<WireSession>> = {
            let tables = self.inner.sessions.lock().unwrap();
            tables.by_wire.values().cloned().collect()
        };

        let mut join_set = JoinSet::new();
        for ws in list {
            join_set.spawn(async move {
                let client = wait_session_ready(&ws).await?;
                match tokio::time::timeout(
                    std::time::Duration::from_secs(5),
                    client.call("headwire.backhaul", "status", Map::new()),
                )
                .await
                {
                    Ok(Ok(reply)) => Some((ws.wire_id.clone(), Value::Object(reply))),
                    Ok(Err(err)) if is_ubus_missing(&err) => None,
                    Ok(Err(err)) => {
                        warn!(wire_id = %ws.wire_id, %err, "headwire.backhaul status failed");
                        None
                    }
                    Err(_) => {
                        warn!(wire_id = %ws.wire_id, "headwire.backhaul status timed out");
                        None
                    }
                }
            });
        }

        let mut wires = BTreeMap::new();
        while let Some(res) = join_set.join_next().await {
            if let Ok(Some((wire_id, status))) = res {
                wires.insert(wire_id, status);
            }
        }

        Ok(BackhaulStatusSnapshot {
            dpp_csign,
            meshing,
            wires,
            dpp_relay_events,
        })
    }

    /// Toggles wireless meshing at the site level (`wire_id = None`) or as a
    /// per-WIRE override (`wire_id = Some(id)`), proposes a new intent
    /// generation, and reconciles all connected WIREs (§5.8).
    pub async fn set_meshing(&self, enabled: bool, wire_id: Option<&str>) -> Result<i64> {
        let (mut it, _) = self
            .intent
            .current()
            .context("no intent generation exists")?;
        let comment = match wire_id.map(str::trim).filter(|s| !s.is_empty()) {
            Some(id) => {
                let w = it
                    .wires
                    .iter_mut()
                    .find(|w| w.wire_id == id)
                    .ok_or_else(|| anyhow::anyhow!("wire {id} is not in current intent"))?;
                w.meshing = Some(enabled);
                format!("meshing {id} = {enabled}")
            }
            None => {
                it.site.meshing = enabled;
                format!("site meshing = {enabled}")
            }
        };

        let gen = self
            .propose_intent(&it, "local-ui", &comment)
            .await
            .context("propose meshing intent")?;
        Ok(gen)
    }

    /// Collects point-in-time §9 telemetry from every connected WIRE (and marks
    /// disconnected intent WIREs as `connected = false`), ingests snapshots
    /// into [`Self::telemetry`], and returns all updated snapshots sorted by
    /// `wire_id`.
    pub async fn collect_telemetry(&self) -> Result<Vec<telemetry::WireSnapshot>> {
        collect_telemetry_inner(&self.inner).await
    }

    /// Returns all persisted WIRE telemetry snapshots and unacknowledged alerts.
    pub fn telemetry_snapshot(&self) -> Result<TelemetrySnapshot> {
        let snapshots = self
            .telemetry
            .snapshots()
            .context("load telemetry snapshots")?;
        let alerts = self
            .telemetry
            .alerts(false, 200)
            .context("load telemetry alerts")?;
        Ok(TelemetrySnapshot { snapshots, alerts })
    }

    /// Renders persisted WIRE telemetry snapshots and active alerts in
    /// Prometheus 0.0.4 text exposition format.
    pub fn prometheus_metrics(&self) -> Result<String> {
        let snapshots = self
            .telemetry
            .snapshots()
            .context("load telemetry snapshots")?;
        let alerts = self
            .telemetry
            .alerts(false, 1000)
            .context("load telemetry alerts")?;
        Ok(telemetry::render_prometheus(&snapshots, &alerts))
    }

    /// Starts a depth-ordered §8 firmware upgrade run across all currently
    /// connected WIREs in the background, returning the persisted initial
    /// [`upgrade::UpgradeRun`] immediately.
    pub async fn start_upgrade(
        &self,
        mut req: upgrade::UpgradeRequest,
    ) -> Result<upgrade::UpgradeRun> {
        if req.target_release.trim().is_empty() {
            bail!("target_release is required");
        }
        if self.inner.cluster.is_some() && !self.is_leader() {
            return Err(raft::NoQuorumError(
                "upgrades must be started on the cluster leader".to_string(),
            )
            .into());
        }
        if let Some((active_id, _)) = self.inner.active_upgrade.lock().unwrap().as_ref() {
            return Err(UpgradeAlreadyRunningError(format!(
                "upgrade run {active_id} is already running"
            ))
            .into());
        }

        let nodes = gather_upgrade_nodes(&self.inner).await;
        if req.local_wire_id.is_none() && self.inner.cluster.is_some() {
            if let Some(leader_node) = nodes.iter().find(|n| n.is_raft_leader) {
                req.local_wire_id = Some(leader_node.wire_id.clone());
            }
        }
        let waves = upgrade::compute_waves(&nodes);
        upgrade::verify_wave_order(&waves, &nodes)?;

        let seq = self.inner.next_upgrade_seq.fetch_add(1, Ordering::AcqRel);
        let run_id = format!("upg-{}-{seq}", chrono::Utc::now().timestamp_millis());
        let (abort_tx, mut abort_rx) = watch::channel(false);

        let run = {
            let mut active = self.inner.active_upgrade.lock().unwrap();
            if let Some((active_id, _)) = active.as_ref() {
                return Err(UpgradeAlreadyRunningError(format!(
                    "upgrade run {active_id} is already running"
                ))
                .into());
            }
            let created = self
                .inner
                .upgrades
                .create_run(&run_id, &req.target_release, &waves, &nodes)
                .context("create upgrade run")?;
            *active = Some((run_id.clone(), abort_tx));
            created
        };

        let ops = Arc::clone(&self.inner);
        let store = Arc::clone(&self.inner.upgrades);
        let cache_dir = self.inner.state_dir.join("asu-cache");
        let task_run_id = run_id.clone();
        tokio::spawn(async move {
            let _guard = ActiveUpgradeGuard {
                inner: Arc::clone(&ops),
                run_id: task_run_id.clone(),
            };
            if let Err(err) = upgrade::execute_prepared_upgrade_run(
                &store,
                &cache_dir,
                &ops,
                &task_run_id,
                &nodes,
                &waves,
                &req,
                &mut abort_rx,
            )
            .await
            {
                warn!(run_id = %task_run_id, %err, "upgrade run terminated with error");
            }
        });

        Ok(run)
    }

    /// Signals the active upgrade run matching `run_id` to abort. Returns `true`
    /// if `run_id` matched the currently active run.
    pub fn abort_upgrade(&self, run_id: &str) -> Result<bool> {
        let run_id = run_id.trim();
        if run_id.is_empty() {
            bail!("run_id is required");
        }
        let active = self.inner.active_upgrade.lock().unwrap();
        if let Some((active_id, tx)) = active.as_ref() {
            if active_id == run_id {
                let _ = tx.send(true);
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Returns up to `limit` most recent persisted upgrade runs.
    pub fn upgrade_runs(&self, limit: usize) -> Result<Vec<upgrade::UpgradeRun>> {
        self.upgrades.list_runs(limit).context("list upgrade runs")
    }

    /// Returns a single persisted upgrade run by `run_id`, if present.
    pub fn upgrade_run(&self, run_id: &str) -> Result<Option<upgrade::UpgradeRun>> {
        self.upgrades.get_run(run_id).context("get upgrade run")
    }
}

struct ActiveUpgradeGuard {
    inner: Arc<ControllerInner>,
    run_id: String,
}

impl Drop for ActiveUpgradeGuard {
    fn drop(&mut self) {
        let mut active = self.inner.active_upgrade.lock().unwrap();
        if active.as_ref().is_some_and(|(id, _)| id == &self.run_id) {
            *active = None;
        }
    }
}

async fn wait_wire_client_inner(
    inner: &ControllerInner,
    wire_id: Option<&str>,
) -> Result<(Arc<WireSession>, Arc<ubus::Client>)> {
    let ws = {
        let tables = inner.sessions.lock().unwrap();
        match wire_id.filter(|s| !s.is_empty()) {
            Some(id) => tables
                .by_wire
                .get(id)
                .cloned()
                .ok_or_else(|| NoConnectedWireError(format!("wire {id} is not connected")))?,
            None => {
                let mut ids: Vec<&String> = tables.by_wire.keys().collect();
                ids.sort();
                ids.first()
                    .and_then(|id| tables.by_wire.get(*id).cloned())
                    .ok_or_else(|| NoConnectedWireError("no wire is connected".to_string()))?
            }
        }
    };

    let mut rx = ws.ready_rx.clone();
    let client = loop {
        let state = rx.borrow().clone();
        match state {
            SessionReady::Pending => {
                tokio::select! {
                    biased;
                    _ = ws.session.wait_closed() => {
                        return Err(NoConnectedWireError(format!("wire {} disconnected", ws.wire_id)).into());
                    }
                    res = rx.changed() => {
                        if res.is_err() {
                            return Err(NoConnectedWireError(format!("wire {} disconnected", ws.wire_id)).into());
                        }
                    }
                }
            }
            SessionReady::Ready(cl) => break cl,
            SessionReady::Failed => {
                bail!("ubus session for wire {} is not ready", ws.wire_id);
            }
        }
    };

    Ok((ws, client))
}

async fn gather_upgrade_nodes(inner: &Arc<ControllerInner>) -> Vec<upgrade::WireNode> {
    let cluster_snap = inner.cluster.as_ref().map(|c| {
        let st = c.status();
        (st.leader_id, st.nodes)
    });
    let wire_head_nodes: HashMap<String, (u64, String)> =
        inner.wire_head_nodes.lock().unwrap().clone();
    let list: Vec<Arc<WireSession>> = {
        let tables = inner.sessions.lock().unwrap();
        tables.by_wire.values().cloned().collect()
    };

    let mut join_set = JoinSet::new();
    for ws in list {
        let peer_inner = Arc::clone(inner);
        let cluster_snap = cluster_snap.clone();
        let mapped_head_id = wire_head_nodes.get(&ws.wire_id).map(|(nid, _)| *nid);
        join_set.spawn(async move {
            let client = wait_session_ready(&ws).await?;
            let dev = match peer_inner.cached_device_for_wire(&ws.wire_id) {
                Some(d) => d,
                None => match discover_device(&peer_inner, &ws.wire_id, &client).await {
                    Ok(d) => d,
                    Err(err) => {
                        if !is_ubus_missing(&err) {
                            warn!(wire_id = %ws.wire_id, %err, "device discovery failed while building upgrade nodes");
                        }
                        render::Device::default()
                    }
                },
            };

            let (parent_id, is_root, hop_count) = match tokio::time::timeout(
                std::time::Duration::from_secs(5),
                client.call("headwire.fabric", "status", Map::new()),
            )
            .await
            {
                Ok(Ok(reply)) => {
                    let parent_id = reply
                        .get("parent_id")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                    let is_root = as_bool(reply.get("is_root"));
                    let hop_count = as_i64(reply.get("hop_count"))
                        .and_then(|v| u8::try_from(v).ok())
                        .unwrap_or(0);
                    (parent_id, is_root, hop_count)
                }
                Ok(Err(err)) if is_ubus_missing(&err) => (None, true, 0),
                Ok(Err(err)) => {
                    warn!(wire_id = %ws.wire_id, %err, "headwire.fabric status failed while planning upgrade");
                    (None, false, 0)
                }
                Err(_) => {
                    warn!(wire_id = %ws.wire_id, "headwire.fabric status timed out while planning upgrade");
                    (None, false, 0)
                }
            };

            let (head_node_id, is_head, is_raft_leader) = match cluster_snap.as_ref() {
                Some((leader_id, cluster_nodes)) => {
                    match dev
                        .head_node_id
                        .or(mapped_head_id)
                        .filter(|nid| cluster_nodes.contains_key(nid))
                    {
                        Some(nid) => (Some(nid), true, *leader_id == Some(nid)),
                        None => (None, false, false),
                    }
                }
                None => (None, false, false),
            };

            Some(upgrade::WireNode {
                wire_id: ws.wire_id.clone(),
                parent_id,
                is_root,
                hop_count,
                target: dev.target,
                profile: dev.profile,
                current_version: dev.firmware_version,
                head_node_id,
                is_head,
                is_raft_leader,
            })
        });
    }

    let mut nodes = Vec::new();
    while let Some(res) = join_set.join_next().await {
        if let Ok(Some(node)) = res {
            nodes.push(node);
        }
    }
    nodes.sort_by(|a, b| a.wire_id.cmp(&b.wire_id));
    nodes
}

impl upgrade::UpgradeWireOps for Arc<ControllerInner> {
    async fn stage_and_flash(
        &self,
        wire_id: &str,
        image_path: &Path,
        sha256: &str,
        bundle_bytes: &[u8],
    ) -> Result<()> {
        let (ws, client) = wait_wire_client_inner(self, Some(wire_id)).await?;
        let meta = tokio::fs::metadata(image_path)
            .await
            .with_context(|| format!("stat upgrade image {}", image_path.display()))?;
        let total_size = meta.len();

        let mut begin_args = Map::new();
        begin_args.insert("sha256".to_string(), Value::String(sha256.to_string()));
        begin_args.insert("total_size".to_string(), Value::from(total_size));
        tokio::time::timeout(
            std::time::Duration::from_secs(30),
            client.call("headwire.upgrade", "stage_begin", begin_args),
        )
        .await
        .context("headwire.upgrade stage_begin timed out")?
        .context("headwire.upgrade stage_begin")?;

        let stage_res: Result<String> = async {
            let mut file = tokio::fs::File::open(image_path)
                .await
                .with_context(|| format!("open upgrade image {}", image_path.display()))?;
            let mut buf = vec![0u8; upgrade::STAGE_CHUNK_BYTES];
            let mut offset: u64 = 0;
            loop {
                let n = read_chunk(&mut file, &mut buf)
                    .await
                    .with_context(|| format!("read upgrade image {}", image_path.display()))?;
                if n == 0 {
                    break;
                }
                let mut chunk_args = Map::new();
                chunk_args.insert("offset".to_string(), Value::from(offset));
                chunk_args.insert(
                    "data_b64".to_string(),
                    Value::String(base64::engine::general_purpose::STANDARD.encode(&buf[..n])),
                );
                tokio::time::timeout(
                    std::time::Duration::from_secs(30),
                    client.call("headwire.upgrade", "stage_chunk", chunk_args),
                )
                .await
                .context("headwire.upgrade stage_chunk timed out")?
                .context("headwire.upgrade stage_chunk")?;
                offset += n as u64;
            }

            let mut finish_args = Map::new();
            finish_args.insert(
                "bundle_b64".to_string(),
                Value::String(base64::engine::general_purpose::STANDARD.encode(bundle_bytes)),
            );
            let finish_reply = tokio::time::timeout(
                std::time::Duration::from_secs(60),
                client.call("headwire.upgrade", "stage_finish", finish_args),
            )
            .await
            .context("headwire.upgrade stage_finish timed out")?
            .context("headwire.upgrade stage_finish")?;

            let staged_path = finish_reply
                .get("path")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or("/tmp/headwire-upgrade.bin")
                .to_string();
            Ok(staged_path)
        }
        .await;

        let staged_path = match stage_res {
            Ok(p) => p,
            Err(err) => {
                let _ = tokio::time::timeout(
                    std::time::Duration::from_secs(5),
                    client.call("headwire.upgrade", "stage_abort", Map::new()),
                )
                .await;
                return Err(err);
            }
        };

        let mut flash_args = Map::new();
        flash_args.insert("path".to_string(), Value::String(staged_path));
        flash_args.insert("sha256".to_string(), Value::String(sha256.to_string()));
        flash_args.insert("keep_config".to_string(), Value::Bool(true));

        match tokio::time::timeout(
            std::time::Duration::from_secs(60),
            client.call("headwire.upgrade", "flash", flash_args),
        )
        .await
        {
            Ok(Ok(_)) => Ok(()),
            Ok(Err(err)) if is_session_drop(&ws.session, &err) => {
                info!(wire_id = %wire_id, %err, "session dropped during flash (expected reboot)");
                Ok(())
            }
            Ok(Err(err)) => Err(err).context("headwire.upgrade flash"),
            Err(_) => bail!("headwire.upgrade flash timed out"),
        }
    }

    async fn check_wire_health(&self, wire_id: &str) -> Result<upgrade::WireHealth> {
        let disconnected = upgrade::WireHealth {
            connected: false,
            session_seq: 0,
            firmware_version: None,
            uplink_finite: false,
            confirm_pending: false,
        };

        let Some(ws) = self.sessions.lock().unwrap().by_wire.get(wire_id).cloned() else {
            return Ok(disconnected);
        };
        if ws.session.is_closed() {
            return Ok(disconnected);
        }
        let Some(client) = wait_session_ready(&ws).await else {
            return Ok(disconnected);
        };

        let firmware_version = match tokio::time::timeout(
            std::time::Duration::from_secs(5),
            client.call("headwire.device", "info", Map::new()),
        )
        .await
        {
            Ok(Ok(reply)) => reply
                .get("firmware_version")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            Ok(Err(err)) if is_ubus_missing(&err) => None,
            Ok(Err(err)) if is_session_drop(&ws.session, &err) => return Ok(disconnected),
            Ok(Err(err)) => {
                warn!(wire_id = %wire_id, %err, "headwire.device info failed during health check");
                None
            }
            Err(_) => {
                warn!(wire_id = %wire_id, "headwire.device info timed out during health check");
                None
            }
        };

        let confirm_pending = match tokio::time::timeout(
            std::time::Duration::from_secs(5),
            client.call("headwire.safety", "status", Map::new()),
        )
        .await
        {
            Ok(Ok(reply)) => as_bool(reply.get("confirm_pending")),
            Ok(Err(err)) if is_ubus_missing(&err) => false,
            Ok(Err(err)) if is_session_drop(&ws.session, &err) => return Ok(disconnected),
            Ok(Err(err)) => {
                warn!(wire_id = %wire_id, %err, "headwire.safety status failed during health check");
                false
            }
            Err(_) => {
                warn!(wire_id = %wire_id, "headwire.safety status timed out during health check");
                false
            }
        };

        let uplink_finite = match tokio::time::timeout(
            std::time::Duration::from_secs(5),
            client.call("headwire.fabric", "status", Map::new()),
        )
        .await
        {
            Ok(Ok(reply)) => {
                as_path_cost(reply.get("path_cost")).is_some_and(|c| c != PATH_COST_NONE)
            }
            Ok(Err(err)) if is_ubus_missing(&err) => true,
            Ok(Err(err)) if is_session_drop(&ws.session, &err) => return Ok(disconnected),
            Ok(Err(err)) => {
                warn!(wire_id = %wire_id, %err, "headwire.fabric status failed during health check");
                false
            }
            Err(_) => {
                warn!(wire_id = %wire_id, "headwire.fabric status timed out during health check");
                false
            }
        };

        Ok(upgrade::WireHealth {
            connected: true,
            session_seq: ws.seq,
            firmware_version,
            uplink_finite,
            confirm_pending,
        })
    }

    async fn check_cluster_quorum(&self) -> Result<()> {
        if let Some(cluster) = &self.cluster {
            cluster.check_upgrade_quorum()?;
        }
        Ok(())
    }

    async fn check_head_caught_up(&self, node_id: u64) -> Result<bool> {
        match &self.cluster {
            Some(cluster) => Ok(cluster.is_node_caught_up(node_id)),
            None => Ok(true),
        }
    }

    async fn step_down_leader(&self) -> Result<()> {
        let Some(cluster) = &self.cluster else {
            return Ok(());
        };
        if cluster.status().voters.len() > 1 {
            if !cluster.has_caught_up_peer_voter() {
                bail!("cannot step down leader: no caught-up peer voter available");
            }
            cluster.step_down().await?;
            let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
            while cluster.is_leader() || cluster.leader_id().is_none() {
                if tokio::time::Instant::now() >= deadline {
                    bail!("timed out waiting for Raft leadership transfer after step-down");
                }
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
        }
        Ok(())
    }
}

async fn read_chunk(file: &mut tokio::fs::File, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut filled = 0;
    while filled < buf.len() {
        let n = file.read(&mut buf[filled..]).await?;
        if n == 0 {
            break;
        }
        filled += n;
    }
    Ok(filled)
}

async fn collect_telemetry_inner(inner: &ControllerInner) -> Result<Vec<telemetry::WireSnapshot>> {
    let expected_generation = inner.intent.current().ok().map(|(_, g)| g);
    let intent_wire_ids: Vec<String> = inner
        .intent
        .current()
        .ok()
        .map(|(it, _)| it.wires.into_iter().map(|w| w.wire_id).collect())
        .unwrap_or_default();

    let list: Vec<Arc<WireSession>> = {
        let tables = inner.sessions.lock().unwrap();
        tables.by_wire.values().cloned().collect()
    };

    let mut join_set = JoinSet::new();
    for ws in list {
        join_set.spawn(async move {
            let client = wait_session_ready(&ws).await?;
            let mut snap = telemetry::WireSnapshot {
                wire_id: ws.wire_id.clone(),
                connected: true,
                expected_generation,
                ..Default::default()
            };

            // 1. headwire.device telemetry
            match tokio::time::timeout(
                std::time::Duration::from_secs(5),
                client.call("headwire.device", "telemetry", Map::new()),
            )
            .await
            {
                Ok(Ok(reply)) => apply_device_telemetry(&mut snap, &reply),
                Ok(Err(err)) if is_ubus_missing(&err) => {}
                Ok(Err(err)) => {
                    warn!(wire_id = %ws.wire_id, %err, "headwire.device telemetry failed");
                }
                Err(_) => {
                    warn!(wire_id = %ws.wire_id, "headwire.device telemetry timed out");
                }
            }

            // 2. headwire.fabric status
            match tokio::time::timeout(
                std::time::Duration::from_secs(5),
                client.call("headwire.fabric", "status", Map::new()),
            )
            .await
            {
                Ok(Ok(reply)) => apply_fabric_telemetry(&mut snap, &reply),
                Ok(Err(err)) if is_ubus_missing(&err) => {}
                Ok(Err(err)) => {
                    warn!(wire_id = %ws.wire_id, %err, "headwire.fabric status failed during telemetry poll");
                }
                Err(_) => {
                    warn!(wire_id = %ws.wire_id, "headwire.fabric status timed out during telemetry poll");
                }
            }

            // 3. headwire.backhaul status
            match tokio::time::timeout(
                std::time::Duration::from_secs(5),
                client.call("headwire.backhaul", "status", Map::new()),
            )
            .await
            {
                Ok(Ok(reply)) => apply_backhaul_telemetry(&mut snap, &reply),
                Ok(Err(err)) if is_ubus_missing(&err) => {}
                Ok(Err(err)) => {
                    warn!(wire_id = %ws.wire_id, %err, "headwire.backhaul status failed during telemetry poll");
                }
                Err(_) => {
                    warn!(wire_id = %ws.wire_id, "headwire.backhaul status timed out during telemetry poll");
                }
            }

            Some(snap)
        });
    }

    let mut seen = std::collections::HashSet::new();
    let mut snapshots = Vec::new();
    while let Some(res) = join_set.join_next().await {
        if let Ok(Some(mut snap)) = res {
            seen.insert(snap.wire_id.clone());
            inner
                .telemetry
                .ingest_snapshot(&mut snap)
                .with_context(|| format!("ingest telemetry for {}", snap.wire_id))?;
            snapshots.push(snap);
        }
    }

    for wid in intent_wire_ids {
        if !seen.contains(&wid) {
            let mut snap = inner
                .telemetry
                .snapshot(&wid)
                .with_context(|| format!("load previous telemetry for {wid}"))?
                .unwrap_or_else(|| telemetry::WireSnapshot {
                    wire_id: wid.clone(),
                    ..Default::default()
                });
            snap.collected_at.clear();
            snap.connected = false;
            snap.expected_generation = expected_generation;
            inner
                .telemetry
                .ingest_snapshot(&mut snap)
                .with_context(|| format!("ingest disconnected telemetry for {wid}"))?;
            snapshots.push(snap);
        }
    }

    snapshots.sort_by(|a, b| a.wire_id.cmp(&b.wire_id));
    Ok(snapshots)
}

fn apply_device_telemetry(snap: &mut telemetry::WireSnapshot, reply: &Map<String, Value>) {
    snap.memtotal_kb = reply.get("memtotal_kb").and_then(Value::as_u64);
    snap.memavailable_kb = reply.get("memavailable_kb").and_then(Value::as_u64);
    if let Some(d) = reply.get("degraded").and_then(Value::as_bool) {
        snap.degraded = Some(d);
    }
    if let Some(c) = reply.get("oom_kill_count").and_then(Value::as_u64) {
        snap.oom_kill_count = c;
    }
    if let Some(val) = reply.get("oom_kills") {
        if let Ok(entries) = serde_json::from_value::<Vec<telemetry::OomKillEntry>>(val.clone()) {
            snap.oom_kills = entries;
        }
    }
    if let Some(tc) = reply.get("rstp_tc_count").and_then(Value::as_u64) {
        snap.rstp_tc_count = tc;
    }
    snap.config_generation = reply.get("config_generation").and_then(Value::as_u64);
    if let Some(drifted) = reply.get("config_drifted").and_then(Value::as_bool) {
        snap.config_drifted = drifted;
    }
    if let Some(val) = reply.get("drifted_files") {
        if let Ok(files) = serde_json::from_value::<Vec<String>>(val.clone()) {
            snap.drifted_files = files;
        }
    }
    if let Some(rb) = reply.get("rollback_count").and_then(Value::as_u64) {
        snap.rollback_count = rb;
    }
    snap.last_rollback_reason = reply
        .get("last_rollback_reason")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    snap.firmware_version = reply
        .get("firmware_version")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
}

fn apply_fabric_telemetry(snap: &mut telemetry::WireSnapshot, reply: &Map<String, Value>) {
    if let Some(v) = reply.get("gateway_eligible").and_then(Value::as_bool) {
        snap.gateway_eligible = Some(v);
    }
    if let Some(v) = reply.get("parent_eligible").and_then(Value::as_bool) {
        snap.parent_eligible = Some(v);
    }
    if let Some(v) = reply.get("degraded").and_then(Value::as_bool) {
        snap.degraded = Some(snap.degraded.unwrap_or(false) || v);
    }
    snap.uplink_state = reply
        .get("uplink_state")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    snap.path_cost = as_path_cost(reply.get("path_cost"));
    snap.parent_id = reply
        .get("parent_id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    snap.hop_count = as_i64(reply.get("hop_count")).and_then(|v| u8::try_from(v).ok());
    if let Some(dc) = as_i64(reply.get("downstream_count")).and_then(|v| u32::try_from(v).ok()) {
        snap.downstream_count = dc;
    }
}

fn apply_backhaul_telemetry(snap: &mut telemetry::WireSnapshot, reply: &Map<String, Value>) {
    let rate = reply
        .get("incumbent_parent")
        .and_then(|p| p.get("phy_rate_mbps"))
        .or_else(|| reply.get("backhaul_phy_rate_mbps"))
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .filter(|&v| v > 0);
    if rate.is_some() {
        snap.backhaul_phy_rate_mbps = rate;
    }
}

fn as_path_cost(v: Option<&Value>) -> Option<u32> {
    match v {
        Some(Value::Number(n)) => {
            if let Some(u) = n.as_u64() {
                if u >= u64::from(PATH_COST_NONE) {
                    Some(PATH_COST_NONE)
                } else {
                    Some(u as u32)
                }
            } else if let Some(i) = n.as_i64() {
                if i < 0 {
                    Some(PATH_COST_NONE)
                } else {
                    Some(i.min(i64::from(u32::MAX)) as u32)
                }
            } else {
                None
            }
        }
        _ => None,
    }
}

async fn on_become_leader(inner: &Arc<ControllerInner>) {
    let node_id = inner.cluster.as_ref().map(|c| c.status().node_id);
    info!(
        ?node_id,
        "became Raft leader; pushing signed lists and reconciling WIREs"
    );
    if let Err(err) = push_wires_to_all_inner(inner).await {
        warn!(%err, "failed to push wires.signed on leader transition");
    }
    if let Err(err) = push_heads_to_all_inner(inner).await {
        warn!(%err, "failed to push heads.signed on leader transition");
    }
    reconcile_all_inner(inner).await;
    reconcile_auto_ha(inner).await;
}

async fn maybe_assimilate_head(inner: &Arc<ControllerInner>, wire_id: &str, dev: &render::Device) {
    if !inner.is_leader() {
        return;
    }
    let Some(ref cluster) = inner.cluster else {
        return;
    };
    if dev.head_capable != Some(true) {
        return;
    }
    let Some(pk_hex) = dev.head_pubkey.as_deref() else {
        return;
    };
    let pk_raw = match hex::decode(pk_hex.trim()) {
        Ok(raw) if raw.len() == 32 => raw,
        _ => {
            warn!(wire_id = %wire_id, "auto-ha: ignoring invalid head_pubkey");
            return;
        }
    };
    let Ok(pk_bytes): Result<[u8; 32], _> = pk_raw.try_into() else {
        return;
    };
    let approved = match inner.registry.approved_list() {
        Ok(list) => list.into_iter().any(|a| a.wire_id == wire_id),
        Err(err) => {
            warn!(wire_id = %wire_id, %err, "auto-ha: failed to verify wire approval");
            return;
        }
    };
    if !approved {
        warn!(wire_id = %wire_id, "auto-ha: refusing to assimilate unapproved wire");
        return;
    }

    let node_id = dev
        .head_node_id
        .unwrap_or_else(|| headwire_proto::id::node_id_from_wire_id_hex(wire_id).unwrap_or(1));
    let head_id = hex::encode(headwire_proto::id::wire_id(&pk_bytes));
    inner
        .wire_head_nodes
        .lock()
        .unwrap()
        .insert(wire_id.to_string(), (node_id, head_id));

    if node_id != cluster.node_id() && !cluster.status().nodes.contains_key(&node_id) {
        let non_empty = |opt: &Option<String>| {
            opt.as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        };
        let raft_opt = non_empty(&dev.head_raft_addr);
        let mgmt_opt = non_empty(&dev.head_mgmt_endpoint);
        let http_opt = non_empty(&dev.head_http_addr);
        let fallback_ip = if raft_opt.is_none() || mgmt_opt.is_none() || http_opt.is_none() {
            let mgmt_vlan = inner
                .intent
                .current()
                .ok()
                .map(|(it, _)| it.site.mgmt_vlan)
                .filter(|&v| v > 0)
                .unwrap_or(10);
            match render::mgmt_addr(&inner.site_id, mgmt_vlan, wire_id) {
                Ok(ip) => Some(ip),
                Err(err) => {
                    warn!(wire_id = %wire_id, %err, "auto-ha: failed to derive fallback mgmt ULA");
                    return;
                }
            }
        } else {
            None
        };

        let meta = raft::HeadNodeMeta {
            raft_addr: raft_opt.unwrap_or_else(|| {
                format!("[{}]:{}", fallback_ip.unwrap(), raft::DEFAULT_RAFT_PORT)
            }),
            http_addr: http_opt.unwrap_or_else(|| format!("[{}]:80", fallback_ip.unwrap())),
            mgmt_endpoint: mgmt_opt
                .unwrap_or_else(|| format!("[{}]:{}", fallback_ip.unwrap(), gateway::MGMT_PORT)),
            pubkey_hex: hex::encode(pk_bytes),
        };
        match cluster.add_member(node_id, meta, "auto-ha").await {
            Ok((ver, blob)) => {
                info!(
                    wire_id = %wire_id,
                    node_id,
                    version = ver,
                    "auto-ha: assimilated head-capable wire as learner"
                );
                push_heads_blob_to_all_inner(inner, ver, blob).await;
            }
            Err(err) => {
                warn!(wire_id = %wire_id, node_id, %err, "auto-ha: failed to add learner");
            }
        }
    }

    reconcile_auto_ha(inner).await;
}

async fn reconcile_auto_ha(inner: &Arc<ControllerInner>) {
    if !inner.is_leader() {
        return;
    }
    let Some(ref cluster) = inner.cluster else {
        return;
    };
    let approved_wires = inner.registry.approved_list().map(|v| v.len()).unwrap_or(0);
    let target = raft::target_voters_for_fleet_size(approved_wires);
    let st = cluster.status();
    let voters: BTreeSet<u64> = st.voters.into_iter().collect();
    let caught_up = cluster.caught_up_learners();
    if let Some(new_voters) = raft::compute_auto_ha_voter_set(&voters, &caught_up, target) {
        info!(
            approved_wires,
            target_voters = target,
            ?voters,
            ?new_voters,
            "auto-ha: promoting caught-up learners"
        );
        if let Err(err) = cluster.promote_voters(new_voters).await {
            warn!(%err, "auto-ha: voter promotion failed");
        }
    }
}

fn disconnect_revoked_wire(inner: &ControllerInner, wire_id: &str) {
    let revoked_ws = {
        let tables = inner.sessions.lock().unwrap();
        tables.by_wire.get(wire_id).cloned()
    };
    if let Some(ws) = revoked_ws {
        ws.session.close("wire revoked".to_string());
        cleanup_session(inner, &ws);
    }
}

async fn push_stored_deny_macs_if_leader(inner: &ControllerInner) {
    if !inner.is_leader() {
        return;
    }
    if let Ok(macs) = inner.registry.revoked_macs() {
        if !macs.is_empty() {
            push_deny_macs_to_all_inner(inner, macs).await;
        }
    }
}

async fn push_wires_to_all_inner(inner: &ControllerInner) -> Result<()> {
    if !inner.is_leader() {
        return Ok(());
    }
    let (ver, blob) = match inner.registry.wires_signed() {
        Ok(pair) => pair,
        Err(err) if err.downcast_ref::<registry::NoListError>().is_some() => return Ok(()),
        Err(err) => return Err(err).context("registry wires_signed"),
    };
    push_wires_blob_to_all_inner(inner, ver, blob).await;
    Ok(())
}

async fn push_wires_blob_to_all_inner(inner: &ControllerInner, ver: u64, blob: Vec<u8>) {
    if !inner.is_leader() {
        return;
    }
    let list: Vec<Arc<WireSession>> = {
        let tables = inner.sessions.lock().unwrap();
        tables.by_wire.values().cloned().collect()
    };
    if list.is_empty() {
        return;
    }
    let blob_b64 = Arc::new(base64::engine::general_purpose::STANDARD.encode(&blob));
    let mut join_set = JoinSet::new();
    for ws in list {
        let b64 = Arc::clone(&blob_b64);
        join_set.spawn(async move {
            let Some(client) = wait_session_ready(&ws).await else {
                return;
            };
            let mut args = Map::new();
            args.insert("blob_b64".to_string(), Value::String((*b64).clone()));
            match tokio::time::timeout(
                std::time::Duration::from_secs(10),
                client.call("headwire.fabric", "update_wires", args),
            )
            .await
            {
                Ok(Ok(_)) => {
                    info!(wire_id = %ws.wire_id, version = ver, "pushed wires.signed");
                }
                Ok(Err(err)) if is_ubus_missing(&err) => {}
                Ok(Err(err)) => {
                    warn!(wire_id = %ws.wire_id, version = ver, %err, "headwire.fabric update_wires failed");
                }
                Err(_) => {
                    warn!(wire_id = %ws.wire_id, version = ver, "headwire.fabric update_wires timed out");
                }
            }
        });
    }
    while join_set.join_next().await.is_some() {}
}

async fn push_heads_to_all_inner(inner: &ControllerInner) -> Result<()> {
    if !inner.is_leader() {
        return Ok(());
    }
    let (ver, blob) = match inner.registry.heads_signed() {
        Ok(pair) => pair,
        Err(err) if err.downcast_ref::<registry::NoListError>().is_some() => return Ok(()),
        Err(err) => return Err(err).context("registry heads_signed"),
    };
    push_heads_blob_to_all_inner(inner, ver, blob).await;
    Ok(())
}

async fn push_heads_blob_to_all_inner(inner: &ControllerInner, ver: u64, blob: Vec<u8>) {
    if !inner.is_leader() {
        return;
    }
    let list: Vec<Arc<WireSession>> = {
        let tables = inner.sessions.lock().unwrap();
        tables.by_wire.values().cloned().collect()
    };
    if list.is_empty() {
        return;
    }
    let blob_b64 = Arc::new(base64::engine::general_purpose::STANDARD.encode(&blob));
    let mut join_set = JoinSet::new();
    for ws in list {
        let b64 = Arc::clone(&blob_b64);
        join_set.spawn(async move {
            let Some(client) = wait_session_ready(&ws).await else {
                return;
            };
            push_heads_b64_to_client(&ws.wire_id, &client, ver, &b64).await;
        });
    }
    while join_set.join_next().await.is_some() {}
}

async fn push_heads_blob_to_client(wire_id: &str, client: &ubus::Client, ver: u64, blob: &[u8]) {
    let b64 = base64::engine::general_purpose::STANDARD.encode(blob);
    push_heads_b64_to_client(wire_id, client, ver, &b64).await;
}

async fn push_heads_b64_to_client(wire_id: &str, client: &ubus::Client, ver: u64, blob_b64: &str) {
    let mut args = Map::new();
    args.insert("blob_b64".to_string(), Value::String(blob_b64.to_string()));
    match tokio::time::timeout(
        std::time::Duration::from_secs(10),
        client.call("headwire.device", "update_heads", args),
    )
    .await
    {
        Ok(Ok(_)) => {
            info!(wire_id = %wire_id, version = ver, "pushed heads.signed");
        }
        Ok(Err(err)) if is_ubus_missing(&err) => {}
        Ok(Err(err)) => {
            warn!(wire_id = %wire_id, version = ver, %err, "headwire.device update_heads failed");
        }
        Err(_) => {
            warn!(wire_id = %wire_id, version = ver, "headwire.device update_heads timed out");
        }
    }
}

async fn push_deny_macs_to_all_inner(inner: &ControllerInner, macs: Vec<String>) {
    if !inner.is_leader() {
        return;
    }
    let list: Vec<Arc<WireSession>> = {
        let tables = inner.sessions.lock().unwrap();
        tables.by_wire.values().cloned().collect()
    };
    if list.is_empty() {
        return;
    }
    let macs_val = Arc::new(macs.into_iter().map(Value::String).collect::<Vec<Value>>());
    let mut join_set = JoinSet::new();
    for ws in list {
        let mv = Arc::clone(&macs_val);
        join_set.spawn(async move {
            let Some(client) = wait_session_ready(&ws).await else {
                return;
            };
            let mut args = Map::new();
            args.insert("macs".to_string(), Value::Array((*mv).clone()));
            match tokio::time::timeout(
                std::time::Duration::from_secs(10),
                client.call("headwire.backhaul", "set_deny_macs", args),
            )
            .await
            {
                Ok(Ok(_)) => {
                    info!(wire_id = %ws.wire_id, "pushed backhaul deny_macs");
                }
                Ok(Err(err)) if is_ubus_missing(&err) => {}
                Ok(Err(err)) => {
                    warn!(wire_id = %ws.wire_id, %err, "headwire.backhaul set_deny_macs failed");
                }
                Err(_) => {
                    warn!(wire_id = %ws.wire_id, "headwire.backhaul set_deny_macs timed out");
                }
            }
        });
    }
    while join_set.join_next().await.is_some() {}
}

async fn reconcile_all_inner(inner: &Arc<ControllerInner>) {
    if !inner.is_leader() {
        return;
    }
    let list: Vec<Arc<WireSession>> = {
        let tables = inner.sessions.lock().unwrap();
        tables.by_wire.values().cloned().collect()
    };

    let mut join_set = JoinSet::new();
    for ws in list {
        let peer_inner = Arc::clone(inner);
        join_set.spawn(async move {
            let Some(client) = wait_session_ready(&ws).await else {
                return;
            };
            if let Err(err) = reconcile(&peer_inner, &ws, &client).await {
                warn!(wire_id = %ws.wire_id, %err, "reconcile failed");
            }
        });
    }

    while join_set.join_next().await.is_some() {}
}

async fn collect_rf_telemetry_inner(inner: &ControllerInner) -> Result<Vec<rf::WireTelemetry>> {
    let list: Vec<Arc<WireSession>> = {
        let tables = inner.sessions.lock().unwrap();
        tables.by_wire.values().cloned().collect()
    };

    let mut join_set = JoinSet::new();
    for ws in list {
        join_set.spawn(async move {
            let client = wait_session_ready(&ws).await?;
            let reply = match tokio::time::timeout(
                std::time::Duration::from_secs(15),
                client.call("headwire.wifi", "survey", Map::new()),
            )
            .await
            {
                Ok(Ok(r)) => r,
                Ok(Err(err)) if is_ubus_missing(&err) => return None,
                Ok(Err(err)) => {
                    warn!(wire_id = %ws.wire_id, %err, "headwire.wifi survey failed");
                    return None;
                }
                Err(_) => {
                    warn!(wire_id = %ws.wire_id, "headwire.wifi survey timed out");
                    return None;
                }
            };
            let radios: Vec<rf::RadioTelemetry> = match reply.get("radios") {
                Some(val) => match serde_json::from_value(val.clone()) {
                    Ok(r) => r,
                    Err(err) => {
                        warn!(
                            wire_id = %ws.wire_id,
                            %err,
                            "failed to parse headwire.wifi survey radios"
                        );
                        return None;
                    }
                },
                None => Vec::new(),
            };
            Some(rf::WireTelemetry {
                wire_id: ws.wire_id.clone(),
                radios,
            })
        });
    }

    let mut collected = Vec::new();
    while let Some(res) = join_set.join_next().await {
        if let Ok(Some(telemetry)) = res {
            inner
                .rf
                .record_telemetry(&telemetry)
                .with_context(|| format!("persist telemetry for {}", telemetry.wire_id))?;
            collected.push(telemetry);
        }
    }
    collected.sort_by(|a, b| a.wire_id.cmp(&b.wire_id));
    Ok(collected)
}

async fn run_rf_plan_inner(inner: &Arc<ControllerInner>, force: bool) -> Result<RfReplanResult> {
    if let Err(err) = collect_rf_telemetry_inner(inner).await {
        warn!(%err, "failed to collect RF telemetry before replan; continuing with stored data");
    }

    let all_telemetry = inner
        .rf
        .all_telemetry()
        .context("load persisted RF telemetry")?;
    let (it, _gen) = inner
        .intent
        .current()
        .context("no intent generation exists")?;
    let devices = inner.devices_for_intent(&it, None);
    let prev = inner.rf.latest_plan().context("load latest RF plan")?;

    let mut new_plan = rf::plan(&it, &devices, &all_telemetry, prev.as_ref(), force);
    let changed = match prev.as_ref() {
        None => true,
        Some(p) => !rf::plan_assignments_equal(p, &new_plan),
    };

    if changed {
        let version = match &inner.cluster {
            Some(c) => match c
                .submit(raft::ClusterCommand::SaveRfPlan {
                    plan: new_plan.clone(),
                })
                .await
                .context("save RF plan")?
            {
                raft::ClusterResponse::RfPlanVersion(v) => v,
                raft::ClusterResponse::Error(msg) => bail!("save RF plan: {msg}"),
                other => bail!("unexpected SaveRfPlan response: {other:?}"),
            },
            None => inner.rf.save_plan(&new_plan).context("save RF plan")?,
        };
        new_plan.version = version;
        if inner.is_leader() {
            inner.reconcile_epoch.fetch_add(1, Ordering::AcqRel);
            reconcile_all_inner(inner).await;
        }
    } else if let Some(existing) = prev {
        new_plan = existing;
    }

    Ok(RfReplanResult {
        plan: new_plan,
        changed,
        telemetry_count: all_telemetry.len(),
    })
}

fn duration_until_next_utc_hour(
    now: chrono::DateTime<chrono::Utc>,
    hour: u32,
) -> std::time::Duration {
    use chrono::{Duration as ChronoDuration, NaiveTime, TimeZone, Utc};
    let target_time = NaiveTime::from_hms_opt(hour, 0, 0).expect("valid UTC hour");
    let today_target = now.date_naive().and_time(target_time);
    let next_naive = if today_target > now.naive_utc() {
        today_target
    } else {
        today_target + ChronoDuration::days(1)
    };
    let next = Utc.from_utc_datetime(&next_naive);
    (next - now)
        .to_std()
        .unwrap_or_else(|_| std::time::Duration::from_secs(60))
}

async fn wait_session_ready(ws: &WireSession) -> Option<Arc<ubus::Client>> {
    let mut rx = ws.ready_rx.clone();
    loop {
        let state = rx.borrow().clone();
        match state {
            SessionReady::Pending => {
                tokio::select! {
                    biased;
                    _ = ws.session.wait_closed() => return None,
                    res = rx.changed() => {
                        if res.is_err() {
                            return None;
                        }
                    }
                }
            }
            SessionReady::Ready(cl) => return Some(cl),
            SessionReady::Failed => return None,
        }
    }
}

fn ensure_uplinks(w: &mut intent::Wire) {
    if !w.wan_port.is_empty() && w.uplinks.is_empty() {
        let wan_port = std::mem::take(&mut w.wan_port);
        w.uplinks.push(intent::Uplink {
            name: "wan".to_string(),
            kind: intent::UplinkKind::Ethernet,
            device: wan_port,
            ..Default::default()
        });
    }
}

fn slug_label(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in raw.chars() {
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_lowercase() || lower.is_ascii_digit() {
            out.push(lower);
            prev_dash = false;
        } else if lower == '_' {
            if !out.is_empty() {
                out.push('_');
                prev_dash = false;
            }
        } else if !out.is_empty() && !prev_dash {
            out.push('-');
            prev_dash = true;
        }
    }
    while out.ends_with('-') || out.ends_with('_') {
        out.pop();
    }
    if out.len() > 24 {
        out.truncate(24);
        while out.ends_with('-') || out.ends_with('_') {
            out.pop();
        }
    }
    if out.is_empty() {
        "net".to_string()
    } else {
        out
    }
}

fn unique_vlan_name(base: &str, vlan_id: i32, existing: &[intent::Vlan]) -> String {
    let slug = slug_label(base);
    if !existing.iter().any(|v| v.name == slug) {
        return slug;
    }
    let with_id = format!("{slug}-{vlan_id}");
    if with_id.len() <= 32 && !existing.iter().any(|v| v.name == with_id) {
        return with_id;
    }
    format!("vlan-{vlan_id}")
}

fn unique_profile_name(base: &str, vlan_id: i32, existing: &[intent::PortProfile]) -> String {
    let slug = slug_label(base);
    if !existing.iter().any(|p| p.name == slug) {
        return slug;
    }
    let with_id = format!("{slug}-{vlan_id}");
    if with_id.len() <= 32 && !existing.iter().any(|p| p.name == with_id) {
        return with_id;
    }
    let fallback = format!("vlan-{vlan_id}");
    if !existing.iter().any(|p| p.name == fallback) {
        return fallback;
    }
    for n in 2..=999 {
        let cand = format!("v{vlan_id}-{n}");
        if !existing.iter().any(|p| p.name == cand) {
            return cand;
        }
    }
    format!("v{vlan_id}")
}

fn allocate_free_vlan(it: &intent::Intent, start: i32) -> Result<i32> {
    allocate_free_vlan_except(it, start, None)
}

fn allocate_free_vlan_except(
    it: &intent::Intent,
    start: i32,
    reserved: Option<i32>,
) -> Result<i32> {
    let used: BTreeSet<i32> = it.vlans.iter().map(|v| v.id).collect();
    for cand in start..=4094 {
        if cand != it.site.mgmt_vlan && Some(cand) != reserved && !used.contains(&cand) {
            return Ok(cand);
        }
    }
    for cand in 2..start {
        if cand != it.site.mgmt_vlan && Some(cand) != reserved && !used.contains(&cand) {
            return Ok(cand);
        }
    }
    bail!("no free VLAN ID available (2-4094)")
}

struct NetworkPolicy {
    internet: bool,
    mdns_reflect: bool,
    allow_from_main: bool,
    isolate: bool,
}

fn normalize_network_kind(raw: Option<&str>, default: &str) -> Result<String> {
    let trimmed = raw.map(str::trim).unwrap_or("");
    let kind = if trimmed.is_empty() { default } else { trimmed };
    match kind {
        "main" | "iot" | "guest" => Ok(kind.to_string()),
        other => bail!("network kind {:?} is not main, iot or guest", other),
    }
}

fn vlan_start_for_kind(kind: &str) -> i32 {
    match kind {
        "iot" => 30,
        "guest" => 40,
        _ => 20,
    }
}

fn default_policy_for_kind(kind: &str) -> NetworkPolicy {
    match kind {
        "iot" => NetworkPolicy {
            internet: true,
            mdns_reflect: true,
            allow_from_main: true,
            isolate: false,
        },
        "guest" => NetworkPolicy {
            internet: true,
            mdns_reflect: false,
            allow_from_main: false,
            isolate: true,
        },
        _ => NetworkPolicy {
            internet: true,
            mdns_reflect: false,
            allow_from_main: false,
            isolate: false,
        },
    }
}

fn materialize_zones(it: &mut intent::Intent) {
    if !it.zones.is_empty() {
        return;
    }
    let mut used_names: BTreeSet<String> = BTreeSet::new();
    for v in &it.vlans {
        let mut zname = v.name.clone();
        if used_names.contains(&zname) {
            zname = format!("vlan-{}", v.id);
        }
        used_names.insert(zname.clone());
        it.zones.push(intent::Zone {
            name: zname,
            vlans: vec![v.id],
            internet: true,
            kind: "main".to_string(),
            mdns_reflect: false,
            allow_from_main: false,
            isolate_clients: false,
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_network_policy(
    it: &mut intent::Intent,
    vlan_id: i32,
    base_name: &str,
    kind: &str,
    internet: bool,
    mdns_reflect: bool,
    allow_from_main: bool,
    isolate: bool,
) {
    if let Some(z) = it.zones.iter_mut().find(|z| z.vlans.contains(&vlan_id)) {
        z.kind = kind.to_string();
        z.internet = internet;
        z.mdns_reflect = mdns_reflect;
        z.allow_from_main = allow_from_main;
        z.isolate_clients = isolate;
    } else {
        let vname = it
            .vlans
            .iter()
            .find(|v| v.id == vlan_id)
            .map(|v| v.name.clone())
            .unwrap_or_else(|| unique_vlan_name(base_name, vlan_id, &it.vlans));
        let mut zname = vname;
        if it.zones.iter().any(|z| z.name == zname) {
            zname = format!("vlan-{vlan_id}");
        }
        it.zones.push(intent::Zone {
            name: zname,
            vlans: vec![vlan_id],
            internet,
            kind: kind.to_string(),
            mdns_reflect,
            allow_from_main,
            isolate_clients: isolate,
        });
    }
    for p in &mut it.port_profiles {
        if p.pvid == vlan_id {
            p.isolated = isolate;
        }
    }
}

fn ensure_vlan_and_profile(it: &mut intent::Intent, vlan_id: i32, base_name: &str) -> String {
    if !it.vlans.iter().any(|v| v.id == vlan_id) {
        let vname = unique_vlan_name(base_name, vlan_id, &it.vlans);
        it.vlans.push(intent::Vlan {
            id: vlan_id,
            name: vname.clone(),
            ipv4_subnet: String::new(),
            no_dhcp: false,
        });
        if !it.zones.is_empty() && !it.zones.iter().any(|z| z.vlans.contains(&vlan_id)) {
            let mut zname = vname;
            if it.zones.iter().any(|z| z.name == zname) {
                zname = format!("vlan-{vlan_id}");
            }
            it.zones.push(intent::Zone {
                name: zname,
                vlans: vec![vlan_id],
                internet: true,
                ..Default::default()
            });
        }
    }
    if let Some(existing) = it.port_profiles.iter().find(|p| p.pvid == vlan_id) {
        return existing.name.clone();
    }
    let pname = unique_profile_name(base_name, vlan_id, &it.port_profiles);
    it.port_profiles.push(intent::PortProfile {
        name: pname.clone(),
        pvid: vlan_id,
        ..Default::default()
    });
    pname
}

fn promote_unassigned_ssids(it: &mut intent::Intent, reserved_vlan: Option<i32>) -> Result<()> {
    let indices: Vec<usize> = it
        .ssids
        .iter()
        .enumerate()
        .filter(|(_, s)| s.vlan == 0)
        .map(|(i, _)| i)
        .collect();
    if indices.is_empty() {
        return Ok(());
    }
    let mut next_start = 10;
    for idx in indices {
        let vid = allocate_free_vlan_except(it, next_start, reserved_vlan)?;
        let sname = it.ssids[idx].name.clone();
        ensure_vlan_and_profile(it, vid, &sname);
        it.ssids[idx].vlan = vid;
        next_start = 20;
    }
    Ok(())
}

fn find_target_wire_mut<'a>(
    it: &'a mut intent::Intent,
    wire_id: Option<&str>,
    connected: &[String],
) -> Result<&'a mut intent::Wire> {
    if let Some(id) = wire_id.filter(|s| !s.is_empty()) {
        return it
            .wires
            .iter_mut()
            .find(|w| w.wire_id == id)
            .ok_or_else(|| anyhow::anyhow!("wire {id} is not in current intent"));
    }
    if let Some(id) = connected
        .iter()
        .find(|cid| it.wires.iter().any(|w| &w.wire_id == *cid))
    {
        return Ok(it
            .wires
            .iter_mut()
            .find(|w| w.wire_id == *id)
            .expect("matched wire exists"));
    }
    if it.wires.is_empty() {
        bail!("current intent has no wires");
    }
    Ok(&mut it.wires[0])
}

fn on_session_up_impl(inner: Arc<ControllerInner>, sess: Arc<gateway::Session>) {
    let conn = gateway::StreamConn::new(Arc::clone(&sess));
    let feeder = conn.feeder();
    let (ready_tx, ready_rx) = watch::channel(SessionReady::Pending);
    let seq = inner.next_session_seq.fetch_add(1, Ordering::AcqRel);

    let ws = Arc::new(WireSession {
        wire_id: sess.wire_id.clone(),
        seq,
        session: Arc::clone(&sess),
        feeder,
        ready_rx,
        reconcile_mu: AsyncMutex::new(()),
    });

    {
        let mut tables = inner.sessions.lock().unwrap();
        let key = Arc::as_ptr(&sess) as usize;
        tables.by_session.insert(key, Arc::clone(&ws));
        tables.by_wire.insert(sess.wire_id.clone(), Arc::clone(&ws));
    }

    tokio::spawn(async move {
        run_session(inner, ws, conn, ready_tx).await;
    });
}

async fn run_session(
    inner: Arc<ControllerInner>,
    ws: Arc<WireSession>,
    conn: gateway::StreamConn,
    ready_tx: watch::Sender<SessionReady>,
) {
    let client = match ubus::Client::connect(conn).await {
        Ok(cl) => Arc::new(cl),
        Err(err) => {
            let _ = ready_tx.send(SessionReady::Failed);
            warn!(wire_id = %ws.wire_id, %err, "ubus handshake failed");
            ws.session.wait_closed().await;
            cleanup_session(&inner, &ws);
            return;
        }
    };

    let _ = ready_tx.send(SessionReady::Ready(Arc::clone(&client)));

    if inner.is_leader() {
        match inner.registry.heads_signed() {
            Ok((ver, blob)) => {
                push_heads_blob_to_client(&ws.wire_id, &client, ver, &blob).await;
            }
            Err(err) if err.downcast_ref::<registry::NoListError>().is_some() => {}
            Err(err) => {
                warn!(wire_id = %ws.wire_id, %err, "failed to read heads.signed on connect");
            }
        }
    }

    let sub_tasks =
        sync_fabric_on_connect(Arc::clone(&inner), ws.wire_id.clone(), Arc::clone(&client)).await;

    if inner.is_leader() && inner.cluster.is_some() {
        match discover_device(&inner, &ws.wire_id, &client).await {
            Ok(dev) => maybe_assimilate_head(&inner, &ws.wire_id, &dev).await,
            Err(err) if is_ubus_missing(&err) => {}
            Err(err) => {
                warn!(wire_id = %ws.wire_id, %err, "auto-ha: device discovery on connect failed");
            }
        }
    }

    if let Err(err) = reconcile(&inner, &ws, &client).await {
        warn!(wire_id = %ws.wire_id, %err, "initial reconcile failed");
    }

    ws.session.wait_closed().await;
    for task in sub_tasks {
        task.abort();
    }
    client.close();
    cleanup_session(&inner, &ws);
}

async fn deliver_dpp_connector(
    inner: &ControllerInner,
    wire_id: &str,
    client: &ubus::Client,
    dpp_pub_hex: &str,
) {
    if !inner.is_leader() {
        return;
    }
    let dpp_pub = dpp_pub_hex.trim();
    if dpp_pub.is_empty() {
        return;
    }
    let connector = match inner.registry.sign_dpp_connector(dpp_pub) {
        Ok(c) => c,
        Err(err) => {
            warn!(wire_id = %wire_id, %err, "failed to sign DPP connector");
            return;
        }
    };
    let mut args = Map::new();
    args.insert("connector".to_string(), Value::String(connector));
    args.insert(
        "csign".to_string(),
        Value::String(inner.registry.dpp_csign_hex()),
    );
    args.insert("site_id".to_string(), Value::String(inner.site_id.clone()));

    match tokio::time::timeout(
        std::time::Duration::from_secs(10),
        client.call("headwire.device", "install_dpp", args),
    )
    .await
    {
        Ok(Ok(_)) => {
            info!(wire_id = %wire_id, "installed DPP connector on wire");
        }
        Ok(Err(err)) if is_ubus_missing(&err) => return,
        Ok(Err(err)) => {
            warn!(wire_id = %wire_id, %err, "headwire.device install_dpp failed");
            return;
        }
        Err(_) => {
            warn!(wire_id = %wire_id, "headwire.device install_dpp timed out");
            return;
        }
    }

    match tokio::time::timeout(
        std::time::Duration::from_secs(5),
        client.call("headwire.backhaul", "reload", Map::new()),
    )
    .await
    {
        Ok(Ok(_)) => {
            info!(wire_id = %wire_id, "reloaded headwire.backhaul after DPP install");
        }
        Ok(Err(err)) if is_ubus_missing(&err) => {}
        Ok(Err(err)) => {
            warn!(wire_id = %wire_id, %err, "headwire.backhaul reload failed");
        }
        Err(_) => {
            warn!(wire_id = %wire_id, "headwire.backhaul reload timed out");
        }
    }
}

async fn sync_fabric_on_connect(
    inner: Arc<ControllerInner>,
    wire_id: String,
    client: Arc<ubus::Client>,
) -> Vec<JoinHandle<()>> {
    let mut handles = Vec::new();

    let has_safety = client
        .lookup("headwire.safety")
        .await
        .is_ok_and(|objs| !objs.is_empty());
    let has_fabric = client
        .lookup("headwire.fabric")
        .await
        .is_ok_and(|objs| !objs.is_empty());
    let has_backhaul = client
        .lookup("headwire.backhaul")
        .await
        .is_ok_and(|objs| !objs.is_empty());

    // 0. When fabric or backhaul is present, fetch device info on connect so
    // DPP connector delivery happens even before any intent generation exists.
    if (has_fabric || has_backhaul) && inner.static_device_for_wire(&wire_id).is_none() {
        let _ = fetch_device_and_deliver_dpp(&inner, &wire_id, &client, false).await;
    }

    if has_safety {
        handles.push(tokio::spawn(subscribe_safety(
            Arc::clone(&inner),
            wire_id.clone(),
            Arc::clone(&client),
        )));
    }
    if has_fabric {
        if let Some(h) =
            subscribe_fabric(Arc::clone(&inner), wire_id.clone(), Arc::clone(&client)).await
        {
            handles.push(h);
        }
    }
    if has_backhaul {
        if let Some(h) = subscribe_backhaul(inner, wire_id, client).await {
            handles.push(h);
        }
    }
    handles
}

fn classify_fabric_alert(
    data: &Map<String, Value>,
    message: &str,
) -> (telemetry::AlertSeverity, String) {
    let explicit_kind = data
        .get("kind")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let lower_msg = message.to_ascii_lowercase();
    if explicit_kind == Some("wired_to_wireless") || lower_msg.contains("wired_to_wireless") {
        (
            telemetry::AlertSeverity::Error,
            "wired_to_wireless".to_string(),
        )
    } else if explicit_kind == Some("rogue_dhcp")
        || lower_msg.contains("rogue dhcp")
        || lower_msg.contains("rogue_dhcp")
    {
        (telemetry::AlertSeverity::Critical, "rogue_dhcp".to_string())
    } else {
        (
            telemetry::AlertSeverity::Warning,
            explicit_kind.unwrap_or("fabric_alert").to_string(),
        )
    }
}

async fn subscribe_safety(inner: Arc<ControllerInner>, wire_id: String, client: Arc<ubus::Client>) {
    let mut rx = match tokio::time::timeout(
        std::time::Duration::from_secs(10),
        client.subscribe("headwire.safety"),
    )
    .await
    {
        Ok(Ok(rx)) => rx,
        Ok(Err(err)) if is_ubus_missing(&err) => return,
        Ok(Err(err)) => {
            warn!(wire_id = %wire_id, %err, "subscribe headwire.safety failed");
            return;
        }
        Err(_) => {
            warn!(wire_id = %wire_id, "subscribe headwire.safety timed out");
            return;
        }
    };

    while let Some(note) = rx.recv().await {
        if note.method == "rollback" {
            let reason = note
                .data
                .get("reason")
                .or_else(|| note.data.get("message"))
                .and_then(Value::as_str)
                .unwrap_or("confirm_timeout");
            let msg = match note.data.get("count").and_then(Value::as_u64) {
                Some(count) => format!("watchdog rollback #{count}: {reason}"),
                None => format!("watchdog rollback: {reason}"),
            };
            warn!(wire_id = %wire_id, alert = %msg, "safety rollback notification");
            if let Err(err) = inner.telemetry.record_alert(
                &wire_id,
                telemetry::AlertSeverity::Critical,
                "watchdog_rollback",
                &msg,
            ) {
                warn!(wire_id = %wire_id, %err, "failed to persist watchdog_rollback alert");
            }
        }
    }
}

async fn subscribe_fabric(
    inner: Arc<ControllerInner>,
    wire_id: String,
    client: Arc<ubus::Client>,
) -> Option<JoinHandle<()>> {
    // 1. Push latest wires.signed if we are leader and any exists in the registry.
    if inner.is_leader() {
        match inner.registry.wires_signed() {
            Ok((ver, blob)) => {
                let mut args = Map::new();
                args.insert(
                    "blob_b64".to_string(),
                    Value::String(base64::engine::general_purpose::STANDARD.encode(&blob)),
                );
                match tokio::time::timeout(
                    std::time::Duration::from_secs(10),
                    client.call("headwire.fabric", "update_wires", args),
                )
                .await
                {
                    Ok(Ok(_)) => {
                        info!(wire_id = %wire_id, version = ver, "pushed wires.signed on connect");
                    }
                    Ok(Err(err)) if is_ubus_not_found(&err) => {
                        return None;
                    }
                    Ok(Err(err)) if is_ubus_missing(&err) => {}
                    Ok(Err(err)) => {
                        warn!(wire_id = %wire_id, %err, "headwire.fabric update_wires failed on connect");
                    }
                    Err(_) => {
                        warn!(wire_id = %wire_id, "headwire.fabric update_wires timed out on connect");
                    }
                }
            }
            Err(err) if err.downcast_ref::<registry::NoListError>().is_some() => {}
            Err(err) => {
                warn!(wire_id = %wire_id, %err, "failed to read wires.signed on connect");
            }
        }
    }

    // 2. Pull any pending peers already observed by headwire-fabric.
    match tokio::time::timeout(
        std::time::Duration::from_secs(10),
        client.call("headwire.fabric", "pending", Map::new()),
    )
    .await
    {
        Ok(Ok(reply)) => {
            if let Some(Value::Array(items)) = reply.get("pending") {
                for item in items {
                    if let Some(obj) = item.as_object() {
                        ingest_pending_peer(&inner, &wire_id, obj).await;
                    }
                }
            }
        }
        Ok(Err(err)) if is_ubus_not_found(&err) => {
            return None;
        }
        Ok(Err(err)) if is_ubus_missing(&err) => {}
        Ok(Err(err)) => {
            warn!(wire_id = %wire_id, %err, "headwire.fabric pending failed on connect");
        }
        Err(_) => {
            warn!(wire_id = %wire_id, "headwire.fabric pending timed out on connect");
        }
    }

    // 3. Subscribe to live headwire.fabric notifications (pending_wire, alert).
    let mut rx = match tokio::time::timeout(
        std::time::Duration::from_secs(10),
        client.subscribe("headwire.fabric"),
    )
    .await
    {
        Ok(Ok(rx)) => rx,
        Ok(Err(err)) if is_ubus_missing(&err) => return None,
        Ok(Err(err)) => {
            warn!(wire_id = %wire_id, %err, "subscribe headwire.fabric failed");
            return None;
        }
        Err(_) => {
            warn!(wire_id = %wire_id, "subscribe headwire.fabric timed out");
            return None;
        }
    };

    let handle = tokio::spawn(async move {
        while let Some(note) = rx.recv().await {
            match note.method.as_str() {
                "pending_wire" => {
                    ingest_pending_peer(&inner, &wire_id, &note.data).await;
                }
                "alert" => {
                    let message = note
                        .data
                        .get("message")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        .unwrap_or_else(|| Value::Object(note.data.clone()).to_string());
                    let (severity, kind) = classify_fabric_alert(&note.data, &message);
                    warn!(wire_id = %wire_id, %kind, alert = %message, "fabric alert");
                    if let Err(err) = inner
                        .telemetry
                        .record_alert(&wire_id, severity, &kind, &message)
                    {
                        warn!(wire_id = %wire_id, %err, "failed to persist fabric alert");
                    }
                    inner.push_alert(wire_id.clone(), message);
                }
                _ => {}
            }
        }
    });
    Some(handle)
}

async fn subscribe_backhaul(
    inner: Arc<ControllerInner>,
    wire_id: String,
    client: Arc<ubus::Client>,
) -> Option<JoinHandle<()>> {
    let mut rx = match tokio::time::timeout(
        std::time::Duration::from_secs(10),
        client.subscribe("headwire.backhaul"),
    )
    .await
    {
        Ok(Ok(rx)) => rx,
        Ok(Err(err)) if is_ubus_missing(&err) => return None,
        Ok(Err(err)) => {
            warn!(wire_id = %wire_id, %err, "subscribe headwire.backhaul failed");
            return None;
        }
        Err(_) => {
            warn!(wire_id = %wire_id, "subscribe headwire.backhaul timed out");
            return None;
        }
    };

    let handle = tokio::spawn(async move {
        while let Some(note) = rx.recv().await {
            match note.method.as_str() {
                "dpp_relay_rx" => {
                    match serde_json::from_value::<DppRelayFrame>(Value::Object(note.data.clone()))
                    {
                        Ok(frame) => {
                            info!(
                                wire_id = %wire_id,
                                enrollee_mac = %frame.enrollee_mac,
                                freq_mhz = frame.freq_mhz,
                                frame_type = frame.frame_type,
                                bootstrap_method = %frame.bootstrap_method,
                                "received OTA DPP relay frame"
                            );
                            inner.push_dpp_relay(wire_id.clone(), frame);
                        }
                        Err(err) => {
                            warn!(wire_id = %wire_id, %err, "malformed dpp_relay_rx payload");
                        }
                    }
                }
                "parent_change" => {
                    let old_parent = note
                        .data
                        .get("old_parent")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty());
                    let new_parent = note
                        .data
                        .get("new_parent")
                        .or_else(|| note.data.get("parent_id"))
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty());
                    if let Err(err) = inner
                        .telemetry
                        .record_reparent(&wire_id, old_parent, new_parent)
                    {
                        warn!(wire_id = %wire_id, %err, "failed to persist reparent event");
                    }
                }
                _ => {}
            }
        }
    });
    Some(handle)
}

async fn ingest_pending_peer(inner: &ControllerInner, reported_by: &str, obj: &Map<String, Value>) {
    let Some(pubkey_hex) = obj.get("pubkey").and_then(Value::as_str) else {
        warn!(wire_id = %reported_by, "pending_wire payload missing pubkey");
        return;
    };
    let port = obj.get("port").and_then(Value::as_str).unwrap_or("");
    let Ok(pubkey_bytes) = hex::decode(pubkey_hex.trim()) else {
        warn!(wire_id = %reported_by, pubkey = %pubkey_hex, "invalid hex pubkey in pending_wire");
        return;
    };
    let Ok(pubkey_arr): std::result::Result<[u8; 32], _> = pubkey_bytes.as_slice().try_into()
    else {
        warn!(
            wire_id = %reported_by,
            len = pubkey_bytes.len(),
            "pending_wire pubkey length != 32"
        );
        return;
    };
    if let Some(ref cluster) = inner.cluster {
        match cluster
            .submit(raft::ClusterCommand::ReportPendingWire {
                pubkey: pubkey_arr,
                reported_by: reported_by.to_string(),
                observed_port: port.to_string(),
            })
            .await
        {
            Ok(raft::ClusterResponse::Ok) => {
                info!(
                    reported_by = %reported_by,
                    pending_wire_id = %hex::encode(registry::wire_id(&pubkey_arr)),
                    port = %port,
                    "recorded pending wire via Raft"
                );
            }
            Ok(raft::ClusterResponse::Error(msg)) => {
                warn!(
                    reported_by = %reported_by,
                    port = %port,
                    err = %msg,
                    "failed to record pending wire via Raft"
                );
            }
            Ok(other) => {
                warn!(
                    reported_by = %reported_by,
                    port = %port,
                    ?other,
                    "unexpected ReportPendingWire response"
                );
            }
            Err(err) => {
                warn!(
                    reported_by = %reported_by,
                    port = %port,
                    %err,
                    "failed to forward pending wire to Raft leader"
                );
            }
        }
        return;
    }
    match inner
        .registry
        .report_pending(&pubkey_bytes, reported_by, port)
    {
        Ok(Some(p)) => {
            info!(
                reported_by = %reported_by,
                pending_wire_id = %p.wire_id,
                port = %p.observed_port,
                "recorded pending wire"
            );
        }
        Ok(None) => {}
        Err(err) => {
            warn!(
                reported_by = %reported_by,
                port = %port,
                %err,
                "failed to record pending wire"
            );
        }
    }
}

fn is_ubus_not_found(err: &anyhow::Error) -> bool {
    err.chain().any(|cause| {
        cause
            .downcast_ref::<ubus::StatusError>()
            .is_some_and(|st| st.code == ubus::STATUS_NOT_FOUND)
    })
}

fn cleanup_session(inner: &ControllerInner, ws: &Arc<WireSession>) {
    let mut tables = inner.sessions.lock().unwrap();
    let key = Arc::as_ptr(&ws.session) as usize;
    tables.by_session.remove(&key);
    if let Some(current) = tables.by_wire.get(&ws.wire_id) {
        if Arc::ptr_eq(current, ws) {
            tables.by_wire.remove(&ws.wire_id);
        }
    }
}

async fn discover_device(
    inner: &Arc<ControllerInner>,
    wire_id: &str,
    client: &ubus::Client,
) -> Result<render::Device> {
    if let Some(dev) = inner.cached_device_for_wire(wire_id) {
        return Ok(dev);
    }
    fetch_device_and_deliver_dpp(inner, wire_id, client, true).await
}

async fn fetch_device_and_deliver_dpp(
    inner: &Arc<ControllerInner>,
    wire_id: &str,
    client: &ubus::Client,
    cache_empty: bool,
) -> Result<render::Device> {
    let reply = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        client.call("headwire.device", "info", Map::new()),
    )
    .await
    .context("headwire.device.info timed out")?
    .context("headwire.device info")?;

    if let Some(dpp_pub) = reply
        .get("dpp_netaccesskey_pub")
        .and_then(Value::as_str)
        .map(str::to_string)
    {
        deliver_dpp_connector(inner, wire_id, client, &dpp_pub).await;
    }

    let has_hw =
        reply.contains_key("board") || reply.contains_key("ports") || reply.contains_key("radios");
    let dev: render::Device =
        serde_json::from_value(Value::Object(reply)).context("decode headwire.device info")?;
    let changed = if cache_empty || has_hw {
        let mut map = inner.discovered_devices.lock().unwrap();
        let prev = map.insert(wire_id.to_string(), dev.clone());
        match prev {
            None => !dev.radios.is_empty() || dev.degraded,
            Some(old) => old.radios != dev.radios || old.degraded != dev.degraded,
        }
    } else {
        false
    };
    if changed {
        maybe_bump_roaming_epoch(inner, wire_id);
    }
    Ok(dev)
}

fn maybe_bump_roaming_epoch(inner: &Arc<ControllerInner>, trigger_wire_id: &str) {
    if !inner.is_leader() {
        return;
    }
    let Ok((it, _)) = inner.intent.current() else {
        return;
    };
    if it.wires.len() <= 1 || it.wire_by_id(trigger_wire_id).is_none() {
        return;
    }
    let epoch = inner.reconcile_epoch.fetch_add(1, Ordering::AcqRel) + 1;
    let others: Vec<Arc<WireSession>> = {
        let tables = inner.sessions.lock().unwrap();
        tables
            .by_wire
            .values()
            .filter(|ws| ws.wire_id != trigger_wire_id)
            .cloned()
            .collect()
    };
    if others.is_empty() {
        return;
    }
    info!(
        wire_id = %trigger_wire_id,
        epoch,
        peers = others.len(),
        "device hardware changed; triggering roaming reconcile on peers"
    );
    for ws in others {
        let peer_inner = Arc::clone(inner);
        tokio::spawn(async move {
            let Some(client) = wait_session_ready(&ws).await else {
                return;
            };
            if let Err(err) = reconcile(&peer_inner, &ws, &client).await {
                warn!(wire_id = %ws.wire_id, %err, "peer roaming reconcile failed");
            }
        });
    }
}

fn is_ubus_missing(err: &anyhow::Error) -> bool {
    err.chain().any(|cause| {
        cause.downcast_ref::<ubus::StatusError>().is_some_and(|st| {
            matches!(
                st.code,
                ubus::STATUS_NOT_FOUND | ubus::STATUS_METHOD_NOT_FOUND
            )
        })
    })
}

async fn reconcile(
    inner: &Arc<ControllerInner>,
    ws: &WireSession,
    client: &ubus::Client,
) -> Result<()> {
    if !inner.is_leader() {
        return Ok(());
    }
    let _guard = ws.reconcile_mu.lock().await;

    // 1. Read current safety status over ubus.
    let mut status = client
        .call("headwire.safety", "status", Map::new())
        .await
        .context("safety status")?;

    // 2. If a previous apply is awaiting confirmation (§6.4 step 5), confirm
    // now that the WIRE is reachable again, then re-read status.
    if as_bool(status.get("confirm_pending")) {
        info!(wire_id = %ws.wire_id, "confirming pending generation");
        client
            .call("headwire.safety", "confirm", Map::new())
            .await
            .context("safety confirm")?;
        status = client
            .call("headwire.safety", "status", Map::new())
            .await
            .context("safety status after confirm")?;
    }

    // 3. Load current intent and locate this WIRE.
    let (it, gen) = match inner.intent.current() {
        Ok(pair) => pair,
        Err(err) if err.downcast_ref::<intent::NoGenerationsError>().is_some() => return Ok(()),
        Err(err) => return Err(err).context("intent current"),
    };

    let Some(w) = it.wire_by_id(&ws.wire_id) else {
        info!(
            wire_id = %ws.wire_id,
            generation = gen,
            "wire not in current intent; skipping push"
        );
        return Ok(());
    };

    // 4. Check running generation and RF/roaming reconcile epoch.
    let current_epoch = inner.reconcile_epoch.load(Ordering::Acquire);
    let pushed_epoch = inner
        .pushed_epoch
        .lock()
        .unwrap()
        .get(&ws.wire_id)
        .copied()
        .unwrap_or(0);
    if as_i64(status.get("generation")) == Some(gen)
        && (current_epoch == 0 || pushed_epoch >= current_epoch)
    {
        info!(wire_id = %ws.wire_id, generation = gen, "wire converged");
        return Ok(());
    }

    // 5. Discover hardware if unconfigured, compute site-wide RF/roaming
    // context, render config set, pack tarball, and push via headwire.safety apply.
    let dev = match discover_device(inner, &ws.wire_id, client).await {
        Ok(d) => d,
        Err(err) => {
            if is_ubus_missing(&err) {
                warn!(
                    wire_id = %ws.wire_id,
                    %err,
                    "headwire.device.info unavailable; falling back to empty device info"
                );
                render::Device::default()
            } else if is_session_drop(&ws.session, &err) {
                info!(
                    wire_id = %ws.wire_id,
                    generation = gen,
                    %err,
                    "session dropped during device discovery; will retry on reconnect"
                );
                return Ok(());
            } else {
                return Err(err).context("discover device");
            }
        }
    };
    let devices = inner.devices_for_intent(&it, Some((&ws.wire_id, &dev)));
    let rf_plan = inner.rf.latest_plan().ok().flatten();
    let site_roaming =
        rf::generate_site_roaming(&it, &devices, rf_plan.as_ref(), &inner.rf.ft_secret());
    let ctx = render::RenderContext {
        rf_plan: rf_plan.as_ref(),
        roaming: site_roaming.wires.get(&w.wire_id),
    };
    let files = render::render_with_context(&it, w, &dev, gen, ctx)
        .with_context(|| format!("render wire {} gen {}", ws.wire_id, gen))?;
    let tgz = pack_tarball(&files).context("pack tarball")?;

    info!(
        wire_id = %ws.wire_id,
        generation = gen,
        epoch = current_epoch,
        tarball_bytes = tgz.len(),
        "applying generation"
    );

    let mut apply_args = Map::new();
    apply_args.insert(
        "tarball_b64".to_string(),
        Value::String(base64::engine::general_purpose::STANDARD.encode(&tgz)),
    );

    if let Err(err) = client.call("headwire.safety", "apply", apply_args).await {
        if is_session_drop(&ws.session, &err) {
            info!(
                wire_id = %ws.wire_id,
                generation = gen,
                %err,
                "session dropped during apply; will confirm on reconnect"
            );
            return Ok(());
        }
        return Err(err).context("safety apply");
    }

    // 6. Apply succeeded without dropping the session: verify reachability via
    // status, then confirm.
    if let Err(err) = client.call("headwire.safety", "status", Map::new()).await {
        if is_session_drop(&ws.session, &err) {
            info!(
                wire_id = %ws.wire_id,
                generation = gen,
                %err,
                "session dropped after apply; will confirm on reconnect"
            );
            return Ok(());
        }
        return Err(err).context("safety status after apply");
    }
    if let Err(err) = client.call("headwire.safety", "confirm", Map::new()).await {
        if is_session_drop(&ws.session, &err) {
            info!(
                wire_id = %ws.wire_id,
                generation = gen,
                %err,
                "session dropped before confirm; will confirm on reconnect"
            );
            return Ok(());
        }
        return Err(err).context("safety confirm after apply");
    }

    {
        let mut pushed = inner.pushed_epoch.lock().unwrap();
        let entry = pushed.entry(ws.wire_id.clone()).or_insert(0);
        if current_epoch > *entry {
            *entry = current_epoch;
        }
    }

    info!(
        wire_id = %ws.wire_id,
        generation = gen,
        epoch = current_epoch,
        "generation applied and confirmed"
    );
    Ok(())
}

fn is_session_drop(session: &gateway::Session, err: &anyhow::Error) -> bool {
    if err.chain().any(|cause| cause.is::<ubus::StatusError>()) {
        return false;
    }
    if session.is_closed() {
        return true;
    }
    for cause in err.chain() {
        if let Some(io_err) = cause.downcast_ref::<std::io::Error>() {
            if matches!(
                io_err.kind(),
                std::io::ErrorKind::UnexpectedEof
                    | std::io::ErrorKind::BrokenPipe
                    | std::io::ErrorKind::ConnectionReset
                    | std::io::ErrorKind::ConnectionAborted
            ) {
                return true;
            }
        }
    }
    let msg = err.to_string().to_lowercase();
    msg.contains("eof") || msg.contains("closed") || msg.contains("broken pipe")
}

fn as_bool(v: Option<&Value>) -> bool {
    match v {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n
            .as_i64()
            .map(|x| x != 0)
            .or_else(|| n.as_u64().map(|x| x != 0))
            .or_else(|| n.as_f64().map(|x| x != 0.0))
            .unwrap_or(false),
        _ => false,
    }
}

fn as_i64(v: Option<&Value>) -> Option<i64> {
    match v {
        Some(Value::Number(n)) => n
            .as_i64()
            .or_else(|| n.as_u64().map(|x| x as i64))
            .or_else(|| n.as_f64().map(|x| x as i64)),
        _ => None,
    }
}

fn create_dir_0700(dir: &std::path::Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(dir)?;
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    use std::collections::BTreeMap;
    use std::io::Read;
    use std::net::SocketAddr;
    use std::time::Duration;

    use flate2::read::GzDecoder;
    use rand::TryRng;
    use serde_json::json;
    use tempfile::TempDir;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;
    use tokio::sync::{mpsc, oneshot};

    use crate::gateway::noise::{read_frame, write_frame, MAX_NOISE_MSG};
    use crate::gateway::{FRAME_DATA, FRAME_PING, FRAME_PONG, FRAME_REKEY};

    #[test]
    fn test_load_or_create_key() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("sub").join("head.key");
        let pub_path = dir.path().join("sub").join("head.pub");

        let k1 = load_or_create_key(&path).expect("create key");
        assert_eq!(k1.private.len(), 32);
        assert_eq!(k1.public.len(), 32);

        let expected_pub = format!("{}\n", hex::encode(k1.public));
        assert_eq!(std::fs::read_to_string(&pub_path).unwrap(), expected_pub);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let perm = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(perm, 0o600, "key permissions = {perm:o}, want 0600");
            let pub_perm = std::fs::metadata(&pub_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(pub_perm, 0o644, "pub permissions = {pub_perm:o}, want 0644");
        }

        // Remove/corrupt head.pub and confirm reload restores it.
        std::fs::write(&pub_path, "stale\n").unwrap();
        let k2 = load_or_create_key(&path).expect("reload key");
        assert_eq!(k1.private, k2.private);
        assert_eq!(k1.public, k2.public);
        assert_eq!(std::fs::read_to_string(&pub_path).unwrap(), expected_pub);

        let bad_path = dir.path().join("bad.key");
        std::fs::write(&bad_path, b"short").unwrap();
        assert!(
            load_or_create_key(&bad_path).is_err(),
            "expected error on truncated key file"
        );
    }

    #[test]
    fn test_pack_tarball() {
        let mut files = BTreeMap::new();
        files.insert("z/last".to_string(), b"last\n".to_vec());
        files.insert("a/first".to_string(), b"first\n".to_vec());
        files.insert(
            "manifest.json".to_string(),
            b"{\"generation\":1}\n".to_vec(),
        );
        files.insert("config/network".to_string(), b"net\n".to_vec());
        files.insert("config/wireless".to_string(), b"wifi\n".to_vec());
        files.insert("gateway/tailscale.json".to_string(), b"{}\n".to_vec());

        let b1 = pack_tarball(&files).expect("pack_tarball 1");
        let b2 = pack_tarball(&files).expect("pack_tarball 2");
        assert_eq!(b1, b2, "pack_tarball is not deterministic");

        let gz = GzDecoder::new(&b1[..]);
        let mut ar = tar::Archive::new(gz);
        let mut names = Vec::new();
        let mut got = BTreeMap::new();

        for entry in ar.entries().unwrap() {
            let mut entry = entry.unwrap();
            let hdr = entry.header();
            let mode = hdr.mode().unwrap();
            assert_eq!(hdr.uid().unwrap(), 0);
            assert_eq!(hdr.gid().unwrap(), 0);
            assert_eq!(hdr.mtime().unwrap(), 0);
            let name = entry.path().unwrap().to_string_lossy().into_owned();
            let expected_mode = match name.as_str() {
                "gateway/tailscale.json" | "config/wireless" | "config/network" => 0o600,
                _ => 0o644,
            };
            assert_eq!(mode, expected_mode, "unexpected mode for {name}");
            let mut data = Vec::new();
            entry.read_to_end(&mut data).unwrap();
            names.push(name.clone());
            got.insert(name, data);
        }

        assert_eq!(
            names,
            vec![
                "a/first",
                "config/network",
                "config/wireless",
                "gateway/tailscale.json",
                "manifest.json",
                "z/last",
            ]
        );
        assert_eq!(got, files);
    }

    #[test]
    fn test_bootstrap_json() {
        let head_key = gateway::generate_keypair();
        let mut seed = [0u8; 32];
        rand::rngs::SysRng
            .try_fill_bytes(&mut seed)
            .expect("OS RNG unavailable");
        let signing = ed25519_dalek::SigningKey::from_bytes(&seed);
        let verify = signing.verifying_key();

        let eps = vec!["192.0.2.1:7788".to_string(), "[fd00::1]:7788".to_string()];
        let raw = bootstrap_json("home-site", &head_key.public, &verify, &eps, 4094)
            .expect("bootstrap_json");

        let parsed: Value = serde_json::from_slice(&raw).unwrap();
        assert_eq!(parsed["site_id"], "home-site");
        assert_eq!(parsed["head_verify"], hex::encode(verify.as_bytes()));
        assert_eq!(parsed["mgmt_vlan"], 4094);
        assert_eq!(
            parsed["head_statics"],
            json!([hex::encode(head_key.public)])
        );
        assert_eq!(parsed["head_endpoints"], json!(eps));

        // Optional fields omitted when empty / 0.
        let raw_min = bootstrap_json("home-site", &head_key.public, &verify, &[], 0)
            .expect("bootstrap_json minimal");
        let parsed_min: Value = serde_json::from_slice(&raw_min).unwrap();
        assert!(parsed_min.get("head_endpoints").is_none());
        assert!(parsed_min.get("mgmt_vlan").is_none());
    }

    // --- In-process mock WIRE (Noise initiator + mock ubusd server) ---

    pub(crate) struct MockWire {
        in_rx: tokio::io::DuplexStream,
        out_tx: mpsc::UnboundedSender<(u8, Vec<u8>)>,
        pub(crate) close_tx: watch::Sender<bool>,
    }

    impl MockWire {
        pub(crate) async fn dial(
            addr: SocketAddr,
            dev_key: &gateway::Keypair,
            head_pub: &[u8; 32],
            site_id: &str,
        ) -> Self {
            let mut stream = TcpStream::connect(addr).await.expect("dial");
            let transport = gateway::dial(&mut stream, dev_key, head_pub, site_id)
                .await
                .expect("noise dial");

            let (mut reader, mut writer) = stream.into_split();
            let transport = Arc::new(StdMutex::new(transport));
            let (in_rx, mut in_tx) = tokio::io::duplex(64 * 1024);
            let (out_tx, mut out_rx) = mpsc::unbounded_channel::<(u8, Vec<u8>)>();
            let (close_tx, mut close_rx_r) = watch::channel(false);
            let mut close_rx_w = close_tx.subscribe();

            // Writer task
            let t_w = Arc::clone(&transport);
            tokio::spawn(async move {
                let mut ct_buf = vec![0u8; MAX_NOISE_MSG];
                loop {
                    let msg = tokio::select! {
                        biased;
                        _ = close_rx_w.changed() => break,
                        m = out_rx.recv() => match m {
                            Some(m) => m,
                            None => break,
                        }
                    };
                    let mut pt = Vec::with_capacity(1 + msg.1.len());
                    pt.push(msg.0);
                    pt.extend_from_slice(&msg.1);
                    let n = {
                        let mut t = t_w.lock().unwrap();
                        match t.write_message(&pt, &mut ct_buf) {
                            Ok(n) => n,
                            Err(_) => break,
                        }
                    };
                    if write_frame(&mut writer, &ct_buf[..n]).await.is_err() {
                        break;
                    }
                }
            });

            // Reader task
            let t_r = Arc::clone(&transport);
            let pong_tx = out_tx.clone();
            tokio::spawn(async move {
                let mut pt_buf = vec![0u8; MAX_NOISE_MSG];
                loop {
                    let ct = tokio::select! {
                        biased;
                        _ = close_rx_r.changed() => break,
                        res = read_frame(&mut reader) => match res {
                            Ok(ct) => ct,
                            Err(_) => break,
                        }
                    };
                    let n = {
                        let mut t = t_r.lock().unwrap();
                        match t.read_message(&ct, &mut pt_buf) {
                            Ok(n) => n,
                            Err(_) => break,
                        }
                    };
                    if n == 0 {
                        break;
                    }
                    match pt_buf[0] {
                        FRAME_DATA => {
                            if in_tx.write_all(&pt_buf[1..n]).await.is_err() {
                                break;
                            }
                        }
                        FRAME_PING => {
                            let _ = pong_tx.send((FRAME_PONG, Vec::new()));
                        }
                        FRAME_REKEY => {
                            t_r.lock().unwrap().rekey_incoming();
                        }
                        _ => {}
                    }
                }
            });

            Self {
                in_rx,
                out_tx,
                close_tx,
            }
        }

        fn close(&self) {
            let _ = self.close_tx.send(true);
        }

        fn write_ubus_msg(&self, typ: u8, seq: u16, peer: u32, attrs: &[u8]) {
            let mut buf = Vec::with_capacity(12 + attrs.len());
            buf.push(0);
            buf.push(typ);
            buf.extend_from_slice(&seq.to_be_bytes());
            buf.extend_from_slice(&peer.to_be_bytes());
            buf.extend_from_slice(&((4 + attrs.len()) as u32).to_be_bytes());
            buf.extend_from_slice(attrs);
            for chunk in buf.chunks(gateway::AGENT_CHUNK) {
                let _ = self.out_tx.send((FRAME_DATA, chunk.to_vec()));
            }
        }

        async fn read_ubus_msg(&mut self) -> Result<(u8, u16, u32, Vec<u8>)> {
            let mut hdr = [0u8; 12];
            self.in_rx.read_exact(&mut hdr).await?;
            let cont_len =
                (u32::from_be_bytes([hdr[8], hdr[9], hdr[10], hdr[11]]) & 0x00ff_ffff) as usize;
            let mut body = vec![0u8; cont_len - 4];
            self.in_rx.read_exact(&mut body).await?;
            Ok((
                hdr[1],
                u16::from_be_bytes([hdr[2], hdr[3]]),
                u32::from_be_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]),
                body,
            ))
        }

        pub(crate) async fn serve_mock_ubus<F>(self, mut handler: F)
        where
            F: FnMut(&str, Option<&Map<String, Value>>) -> (Option<Map<String, Value>>, bool),
        {
            self.serve_mock_ubus_with_obj(move |_obj, method, args| handler(method, args))
                .await;
        }

        pub(crate) async fn serve_mock_ubus_with_obj<F>(mut self, mut handler: F)
        where
            F: FnMut(&str, &str, Option<&Map<String, Value>>) -> (Option<Map<String, Value>>, bool),
        {
            const UBUS_MSG_HELLO: u8 = 0;
            const UBUS_MSG_STATUS: u8 = 1;
            const UBUS_MSG_DATA: u8 = 2;
            const UBUS_MSG_LOOKUP: u8 = 4;
            const UBUS_MSG_INVOKE: u8 = 5;

            const ATTR_STATUS: u8 = 1;
            const ATTR_OBJ_PATH: u8 = 2;
            const ATTR_OBJ_ID: u8 = 3;
            const ATTR_METHOD: u8 = 4;
            const ATTR_DATA: u8 = 7;

            const SAFETY_OBJ_ID: u32 = 0x1234_5678;
            const DEVICE_OBJ_ID: u32 = 0x1234_5679;
            const TAILSCALE_OBJ_ID: u32 = 0x1234_567a;

            // Send HELLO.
            self.write_ubus_msg(UBUS_MSG_HELLO, 0, 1, &[]);

            while let Ok((typ, seq, _peer, body)) = self.read_ubus_msg().await {
                let attrs = parse_plain_attrs(&body);
                match typ {
                    UBUS_MSG_LOOKUP => {
                        let path = attrs
                            .get(&ATTR_OBJ_PATH)
                            .and_then(|raw| raw.strip_suffix(&[0]))
                            .map(|b| String::from_utf8_lossy(b).into_owned())
                            .unwrap_or_default();
                        if path.is_empty() || path == "headwire.safety" {
                            let mut data = Vec::new();
                            put_plain_attr_string(&mut data, ATTR_OBJ_PATH, "headwire.safety");
                            put_plain_attr_u32(&mut data, ATTR_OBJ_ID, SAFETY_OBJ_ID);
                            self.write_ubus_msg(UBUS_MSG_DATA, seq, 0, &data);
                        }
                        if path.is_empty() || path == "headwire.device" {
                            let mut data = Vec::new();
                            put_plain_attr_string(&mut data, ATTR_OBJ_PATH, "headwire.device");
                            put_plain_attr_u32(&mut data, ATTR_OBJ_ID, DEVICE_OBJ_ID);
                            self.write_ubus_msg(UBUS_MSG_DATA, seq, 0, &data);
                        }
                        if path.is_empty() || path == "headwire.tailscale" {
                            let mut data = Vec::new();
                            put_plain_attr_string(&mut data, ATTR_OBJ_PATH, "headwire.tailscale");
                            put_plain_attr_u32(&mut data, ATTR_OBJ_ID, TAILSCALE_OBJ_ID);
                            self.write_ubus_msg(UBUS_MSG_DATA, seq, 0, &data);
                        }
                        let mut st = Vec::new();
                        put_plain_attr_u32(&mut st, ATTR_STATUS, 0);
                        self.write_ubus_msg(UBUS_MSG_STATUS, seq, 0, &st);
                    }
                    UBUS_MSG_INVOKE => {
                        let obj_id = attrs
                            .get(&ATTR_OBJ_ID)
                            .filter(|raw| raw.len() >= 4)
                            .map(|raw| u32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]]))
                            .unwrap_or(SAFETY_OBJ_ID);
                        let obj_name = match obj_id {
                            DEVICE_OBJ_ID => "headwire.device",
                            TAILSCALE_OBJ_ID => "headwire.tailscale",
                            _ => "headwire.safety",
                        };
                        let method = attrs
                            .get(&ATTR_METHOD)
                            .and_then(|raw| raw.strip_suffix(&[0]))
                            .map(|b| String::from_utf8_lossy(b).into_owned())
                            .unwrap_or_default();
                        let args = attrs
                            .get(&ATTR_DATA)
                            .and_then(|raw| ubus::decode_msg(raw).ok());

                        let (reply, drop_conn) = handler(obj_name, &method, args.as_ref());
                        if drop_conn {
                            self.close();
                            return;
                        }
                        if let Some(reply_map) = reply {
                            if let Ok(enc) = ubus::encode_msg(&reply_map) {
                                let mut resp = Vec::new();
                                put_plain_attr(&mut resp, ATTR_DATA, &enc);
                                self.write_ubus_msg(UBUS_MSG_DATA, seq, obj_id, &resp);
                            }
                        }
                        let mut st = Vec::new();
                        put_plain_attr_u32(&mut st, ATTR_STATUS, 0);
                        self.write_ubus_msg(UBUS_MSG_STATUS, seq, obj_id, &st);
                    }
                    6 | 8 => {
                        let mut st = Vec::new();
                        put_plain_attr_u32(&mut st, ATTR_STATUS, ubus::STATUS_NOT_FOUND as u32);
                        self.write_ubus_msg(UBUS_MSG_STATUS, seq, 0, &st);
                    }
                    _ => {}
                }
            }
        }

        pub(crate) async fn serve_mock_ubus_with_wifi<F>(mut self, mut handler: F)
        where
            F: FnMut(&str, &str, Option<&Map<String, Value>>) -> (Option<Map<String, Value>>, bool),
        {
            const UBUS_MSG_HELLO: u8 = 0;
            const UBUS_MSG_STATUS: u8 = 1;
            const UBUS_MSG_DATA: u8 = 2;
            const UBUS_MSG_LOOKUP: u8 = 4;
            const UBUS_MSG_INVOKE: u8 = 5;

            const ATTR_STATUS: u8 = 1;
            const ATTR_OBJ_PATH: u8 = 2;
            const ATTR_OBJ_ID: u8 = 3;
            const ATTR_METHOD: u8 = 4;
            const ATTR_DATA: u8 = 7;

            const SAFETY_OBJ_ID: u32 = 0x1234_5678;
            const DEVICE_OBJ_ID: u32 = 0x1234_5679;
            const TAILSCALE_OBJ_ID: u32 = 0x1234_567a;
            const WIFI_OBJ_ID: u32 = 0x1234_567d;

            self.write_ubus_msg(UBUS_MSG_HELLO, 0, 1, &[]);

            while let Ok((typ, seq, _peer, body)) = self.read_ubus_msg().await {
                let attrs = parse_plain_attrs(&body);
                match typ {
                    UBUS_MSG_LOOKUP => {
                        let path = attrs
                            .get(&ATTR_OBJ_PATH)
                            .and_then(|raw| raw.strip_suffix(&[0]))
                            .map(|b| String::from_utf8_lossy(b).into_owned())
                            .unwrap_or_default();
                        for (name, id) in [
                            ("headwire.safety", SAFETY_OBJ_ID),
                            ("headwire.device", DEVICE_OBJ_ID),
                            ("headwire.tailscale", TAILSCALE_OBJ_ID),
                            ("headwire.wifi", WIFI_OBJ_ID),
                        ] {
                            if path.is_empty() || path == name {
                                let mut data = Vec::new();
                                put_plain_attr_string(&mut data, ATTR_OBJ_PATH, name);
                                put_plain_attr_u32(&mut data, ATTR_OBJ_ID, id);
                                self.write_ubus_msg(UBUS_MSG_DATA, seq, 0, &data);
                            }
                        }
                        let mut st = Vec::new();
                        put_plain_attr_u32(&mut st, ATTR_STATUS, 0);
                        self.write_ubus_msg(UBUS_MSG_STATUS, seq, 0, &st);
                    }
                    UBUS_MSG_INVOKE => {
                        let obj_id = attrs
                            .get(&ATTR_OBJ_ID)
                            .filter(|raw| raw.len() >= 4)
                            .map(|raw| u32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]]))
                            .unwrap_or(SAFETY_OBJ_ID);
                        let obj_name = match obj_id {
                            DEVICE_OBJ_ID => "headwire.device",
                            TAILSCALE_OBJ_ID => "headwire.tailscale",
                            WIFI_OBJ_ID => "headwire.wifi",
                            _ => "headwire.safety",
                        };
                        let method = attrs
                            .get(&ATTR_METHOD)
                            .and_then(|raw| raw.strip_suffix(&[0]))
                            .map(|b| String::from_utf8_lossy(b).into_owned())
                            .unwrap_or_default();
                        let args = attrs
                            .get(&ATTR_DATA)
                            .and_then(|raw| ubus::decode_msg(raw).ok());

                        let (reply, drop_conn) = handler(obj_name, &method, args.as_ref());
                        if drop_conn {
                            self.close();
                            return;
                        }
                        if let Some(reply_map) = reply {
                            if let Ok(enc) = ubus::encode_msg(&reply_map) {
                                let mut resp = Vec::new();
                                put_plain_attr(&mut resp, ATTR_DATA, &enc);
                                self.write_ubus_msg(UBUS_MSG_DATA, seq, obj_id, &resp);
                            }
                        }
                        let mut st = Vec::new();
                        put_plain_attr_u32(&mut st, ATTR_STATUS, 0);
                        self.write_ubus_msg(UBUS_MSG_STATUS, seq, obj_id, &st);
                    }
                    6 | 8 => {
                        let mut st = Vec::new();
                        put_plain_attr_u32(&mut st, ATTR_STATUS, ubus::STATUS_NOT_FOUND as u32);
                        self.write_ubus_msg(UBUS_MSG_STATUS, seq, 0, &st);
                    }
                    _ => {}
                }
            }
        }

        pub(crate) async fn serve_mock_ubus_with_fabric<F>(
            mut self,
            mut notify_rx: mpsc::Receiver<(String, Map<String, Value>)>,
            mut handler: F,
        ) where
            F: FnMut(&str, &str, Option<&Map<String, Value>>) -> (Option<Map<String, Value>>, bool),
        {
            const UBUS_MSG_HELLO: u8 = 0;
            const UBUS_MSG_STATUS: u8 = 1;
            const UBUS_MSG_DATA: u8 = 2;
            const UBUS_MSG_LOOKUP: u8 = 4;
            const UBUS_MSG_INVOKE: u8 = 5;
            const UBUS_MSG_ADD_OBJECT: u8 = 6;
            const UBUS_MSG_SUBSCRIBE: u8 = 8;

            const ATTR_STATUS: u8 = 1;
            const ATTR_OBJ_PATH: u8 = 2;
            const ATTR_OBJ_ID: u8 = 3;
            const ATTR_METHOD: u8 = 4;
            const ATTR_TARGET: u8 = headwire_proto::ubus::UBUS_ATTR_TARGET;
            const ATTR_DATA: u8 = 7;

            const SAFETY_OBJ_ID: u32 = 0x1234_5678;
            const DEVICE_OBJ_ID: u32 = 0x1234_5679;
            const TAILSCALE_OBJ_ID: u32 = 0x1234_567a;
            const FABRIC_OBJ_ID: u32 = 0x1234_567b;

            self.write_ubus_msg(UBUS_MSG_HELLO, 0, 1, &[]);

            let mut next_sub_id: u32 = 0x2000_0001;
            let mut fabric_sub_id: Option<u32> = None;
            let mut queued_notes: VecDeque<(String, Map<String, Value>)> = VecDeque::new();
            let mut note_seq: u16 = 1;

            let send_note =
                |mw: &Self, seq: &mut u16, sub_id: u32, method: &str, data: &Map<String, Value>| {
                    if let Ok(enc) = ubus::encode_msg(data) {
                        let mut inv = Vec::new();
                        put_plain_attr_u32(&mut inv, ATTR_OBJ_ID, sub_id);
                        put_plain_attr_string(&mut inv, ATTR_METHOD, method);
                        put_plain_attr(&mut inv, ATTR_DATA, &enc);
                        let s = *seq;
                        *seq = seq.wrapping_add(1);
                        mw.write_ubus_msg(UBUS_MSG_INVOKE, s, FABRIC_OBJ_ID, &inv);
                    }
                };

            loop {
                tokio::select! {
                    biased;
                    msg = self.read_ubus_msg() => {
                        let Ok((typ, seq, _peer, body)) = msg else {
                            break;
                        };
                        let attrs = parse_plain_attrs(&body);
                        match typ {
                            UBUS_MSG_LOOKUP => {
                                let path = attrs
                                    .get(&ATTR_OBJ_PATH)
                                    .and_then(|raw| raw.strip_suffix(&[0]))
                                    .map(|b| String::from_utf8_lossy(b).into_owned())
                                    .unwrap_or_default();
                                for (name, id) in [
                                    ("headwire.safety", SAFETY_OBJ_ID),
                                    ("headwire.device", DEVICE_OBJ_ID),
                                    ("headwire.tailscale", TAILSCALE_OBJ_ID),
                                    ("headwire.fabric", FABRIC_OBJ_ID),
                                ] {
                                    if path.is_empty() || path == name {
                                        let mut data = Vec::new();
                                        put_plain_attr_string(&mut data, ATTR_OBJ_PATH, name);
                                        put_plain_attr_u32(&mut data, ATTR_OBJ_ID, id);
                                        self.write_ubus_msg(UBUS_MSG_DATA, seq, 0, &data);
                                    }
                                }
                                let mut st = Vec::new();
                                put_plain_attr_u32(&mut st, ATTR_STATUS, 0);
                                self.write_ubus_msg(UBUS_MSG_STATUS, seq, 0, &st);
                            }
                            UBUS_MSG_ADD_OBJECT => {
                                let sub_id = next_sub_id;
                                next_sub_id += 1;
                                let mut data = Vec::new();
                                put_plain_attr_u32(&mut data, ATTR_OBJ_ID, sub_id);
                                self.write_ubus_msg(UBUS_MSG_DATA, seq, 0, &data);
                                let mut st = Vec::new();
                                put_plain_attr_u32(&mut st, ATTR_STATUS, 0);
                                self.write_ubus_msg(UBUS_MSG_STATUS, seq, 0, &st);
                            }
                            UBUS_MSG_SUBSCRIBE => {
                                let sub_id = attrs
                                    .get(&ATTR_OBJ_ID)
                                    .filter(|raw| raw.len() >= 4)
                                    .map(|raw| u32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]]))
                                    .unwrap_or(0);
                                let target_id = attrs
                                    .get(&ATTR_TARGET)
                                    .filter(|raw| raw.len() >= 4)
                                    .map(|raw| u32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]]))
                                    .unwrap_or(FABRIC_OBJ_ID);
                                if target_id == FABRIC_OBJ_ID && sub_id != 0 {
                                    fabric_sub_id = Some(sub_id);
                                }
                                let mut st = Vec::new();
                                put_plain_attr_u32(&mut st, ATTR_STATUS, 0);
                                self.write_ubus_msg(UBUS_MSG_STATUS, seq, 0, &st);
                                if let Some(sid) = fabric_sub_id {
                                    while let Some((m, d)) = queued_notes.pop_front() {
                                        send_note(&self, &mut note_seq, sid, &m, &d);
                                    }
                                }
                            }
                            UBUS_MSG_INVOKE => {
                                let obj_id = attrs
                                    .get(&ATTR_OBJ_ID)
                                    .filter(|raw| raw.len() >= 4)
                                    .map(|raw| u32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]]))
                                    .unwrap_or(SAFETY_OBJ_ID);
                                let obj_name = match obj_id {
                                    DEVICE_OBJ_ID => "headwire.device",
                                    TAILSCALE_OBJ_ID => "headwire.tailscale",
                                    FABRIC_OBJ_ID => "headwire.fabric",
                                    _ => "headwire.safety",
                                };
                                let method = attrs
                                    .get(&ATTR_METHOD)
                                    .and_then(|raw| raw.strip_suffix(&[0]))
                                    .map(|b| String::from_utf8_lossy(b).into_owned())
                                    .unwrap_or_default();
                                let args = attrs
                                    .get(&ATTR_DATA)
                                    .and_then(|raw| ubus::decode_msg(raw).ok());

                                let (reply, drop_conn) = handler(obj_name, &method, args.as_ref());
                                if drop_conn {
                                    self.close();
                                    return;
                                }
                                if let Some(reply_map) = reply {
                                    if let Ok(enc) = ubus::encode_msg(&reply_map) {
                                        let mut resp = Vec::new();
                                        put_plain_attr(&mut resp, ATTR_DATA, &enc);
                                        self.write_ubus_msg(UBUS_MSG_DATA, seq, obj_id, &resp);
                                    }
                                }
                                let mut st = Vec::new();
                                put_plain_attr_u32(&mut st, ATTR_STATUS, 0);
                                self.write_ubus_msg(UBUS_MSG_STATUS, seq, obj_id, &st);
                            }
                            _ => {}
                        }
                    }
                    Some((method, data)) = notify_rx.recv() => {
                        if let Some(sid) = fabric_sub_id {
                            send_note(&self, &mut note_seq, sid, &method, &data);
                        } else {
                            queued_notes.push_back((method, data));
                        }
                    }
                }
            }
        }

        pub(crate) async fn serve_mock_ubus_with_backhaul<F>(
            mut self,
            mut notify_rx: mpsc::Receiver<(String, String, Map<String, Value>)>,
            mut handler: F,
        ) where
            F: FnMut(&str, &str, Option<&Map<String, Value>>) -> (Option<Map<String, Value>>, bool),
        {
            const UBUS_MSG_HELLO: u8 = 0;
            const UBUS_MSG_STATUS: u8 = 1;
            const UBUS_MSG_DATA: u8 = 2;
            const UBUS_MSG_LOOKUP: u8 = 4;
            const UBUS_MSG_INVOKE: u8 = 5;
            const UBUS_MSG_ADD_OBJECT: u8 = 6;
            const UBUS_MSG_SUBSCRIBE: u8 = 8;

            const ATTR_STATUS: u8 = 1;
            const ATTR_OBJ_PATH: u8 = 2;
            const ATTR_OBJ_ID: u8 = 3;
            const ATTR_METHOD: u8 = 4;
            const ATTR_TARGET: u8 = headwire_proto::ubus::UBUS_ATTR_TARGET;
            const ATTR_DATA: u8 = 7;

            const SAFETY_OBJ_ID: u32 = 0x1234_5678;
            const DEVICE_OBJ_ID: u32 = 0x1234_5679;
            const TAILSCALE_OBJ_ID: u32 = 0x1234_567a;
            const FABRIC_OBJ_ID: u32 = 0x1234_567b;
            const BACKHAUL_OBJ_ID: u32 = 0x1234_567c;

            self.write_ubus_msg(UBUS_MSG_HELLO, 0, 1, &[]);

            let mut next_sub_id: u32 = 0x2000_0001;
            let mut subs: HashMap<u32, u32> = HashMap::new(); // target_obj_id -> sub_obj_id
            let mut queued_notes: VecDeque<(String, String, Map<String, Value>)> = VecDeque::new();
            let mut note_seq: u16 = 1;

            let send_note = |mw: &Self,
                             seq: &mut u16,
                             target: u32,
                             sub_id: u32,
                             method: &str,
                             data: &Map<String, Value>| {
                if let Ok(enc) = ubus::encode_msg(data) {
                    let mut inv = Vec::new();
                    put_plain_attr_u32(&mut inv, ATTR_OBJ_ID, sub_id);
                    put_plain_attr_string(&mut inv, ATTR_METHOD, method);
                    put_plain_attr(&mut inv, ATTR_DATA, &enc);
                    let s = *seq;
                    *seq = seq.wrapping_add(1);
                    mw.write_ubus_msg(UBUS_MSG_INVOKE, s, target, &inv);
                }
            };

            let target_id_for = |obj: &str| match obj {
                "headwire.safety" => SAFETY_OBJ_ID,
                "headwire.backhaul" => BACKHAUL_OBJ_ID,
                _ => FABRIC_OBJ_ID,
            };

            loop {
                tokio::select! {
                    biased;
                    msg = self.read_ubus_msg() => {
                        let Ok((typ, seq, _peer, body)) = msg else {
                            break;
                        };
                        let attrs = parse_plain_attrs(&body);
                        match typ {
                            UBUS_MSG_LOOKUP => {
                                let path = attrs
                                    .get(&ATTR_OBJ_PATH)
                                    .and_then(|raw| raw.strip_suffix(&[0]))
                                    .map(|b| String::from_utf8_lossy(b).into_owned())
                                    .unwrap_or_default();
                                for (name, id) in [
                                    ("headwire.safety", SAFETY_OBJ_ID),
                                    ("headwire.device", DEVICE_OBJ_ID),
                                    ("headwire.tailscale", TAILSCALE_OBJ_ID),
                                    ("headwire.fabric", FABRIC_OBJ_ID),
                                    ("headwire.backhaul", BACKHAUL_OBJ_ID),
                                ] {
                                    if path.is_empty() || path == name {
                                        let mut data = Vec::new();
                                        put_plain_attr_string(&mut data, ATTR_OBJ_PATH, name);
                                        put_plain_attr_u32(&mut data, ATTR_OBJ_ID, id);
                                        self.write_ubus_msg(UBUS_MSG_DATA, seq, 0, &data);
                                    }
                                }
                                let mut st = Vec::new();
                                put_plain_attr_u32(&mut st, ATTR_STATUS, 0);
                                self.write_ubus_msg(UBUS_MSG_STATUS, seq, 0, &st);
                            }
                            UBUS_MSG_ADD_OBJECT => {
                                let sub_id = next_sub_id;
                                next_sub_id += 1;
                                let mut data = Vec::new();
                                put_plain_attr_u32(&mut data, ATTR_OBJ_ID, sub_id);
                                self.write_ubus_msg(UBUS_MSG_DATA, seq, 0, &data);
                                let mut st = Vec::new();
                                put_plain_attr_u32(&mut st, ATTR_STATUS, 0);
                                self.write_ubus_msg(UBUS_MSG_STATUS, seq, 0, &st);
                            }
                            UBUS_MSG_SUBSCRIBE => {
                                let sub_id = attrs
                                    .get(&ATTR_OBJ_ID)
                                    .filter(|raw| raw.len() >= 4)
                                    .map(|raw| u32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]]))
                                    .unwrap_or(0);
                                let target_id = attrs
                                    .get(&ATTR_TARGET)
                                    .filter(|raw| raw.len() >= 4)
                                    .map(|raw| u32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]]))
                                    .unwrap_or(FABRIC_OBJ_ID);
                                if sub_id != 0 {
                                    subs.insert(target_id, sub_id);
                                }
                                let mut st = Vec::new();
                                put_plain_attr_u32(&mut st, ATTR_STATUS, 0);
                                self.write_ubus_msg(UBUS_MSG_STATUS, seq, 0, &st);

                                let pending = std::mem::take(&mut queued_notes);
                                for (obj, method, data) in pending {
                                    let tid = target_id_for(&obj);
                                    if let Some(&sid) = subs.get(&tid) {
                                        send_note(&self, &mut note_seq, tid, sid, &method, &data);
                                    } else {
                                        queued_notes.push_back((obj, method, data));
                                    }
                                }
                            }
                            UBUS_MSG_INVOKE => {
                                let obj_id = attrs
                                    .get(&ATTR_OBJ_ID)
                                    .filter(|raw| raw.len() >= 4)
                                    .map(|raw| u32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]]))
                                    .unwrap_or(SAFETY_OBJ_ID);
                                let obj_name = match obj_id {
                                    DEVICE_OBJ_ID => "headwire.device",
                                    TAILSCALE_OBJ_ID => "headwire.tailscale",
                                    FABRIC_OBJ_ID => "headwire.fabric",
                                    BACKHAUL_OBJ_ID => "headwire.backhaul",
                                    _ => "headwire.safety",
                                };
                                let method = attrs
                                    .get(&ATTR_METHOD)
                                    .and_then(|raw| raw.strip_suffix(&[0]))
                                    .map(|b| String::from_utf8_lossy(b).into_owned())
                                    .unwrap_or_default();
                                let args = attrs
                                    .get(&ATTR_DATA)
                                    .and_then(|raw| ubus::decode_msg(raw).ok());

                                let (reply, drop_conn) = handler(obj_name, &method, args.as_ref());
                                if drop_conn {
                                    self.close();
                                    return;
                                }
                                if let Some(reply_map) = reply {
                                    if let Ok(enc) = ubus::encode_msg(&reply_map) {
                                        let mut resp = Vec::new();
                                        put_plain_attr(&mut resp, ATTR_DATA, &enc);
                                        self.write_ubus_msg(UBUS_MSG_DATA, seq, obj_id, &resp);
                                    }
                                }
                                let mut st = Vec::new();
                                put_plain_attr_u32(&mut st, ATTR_STATUS, 0);
                                self.write_ubus_msg(UBUS_MSG_STATUS, seq, obj_id, &st);
                            }
                            _ => {}
                        }
                    }
                    Some((obj, method, data)) = notify_rx.recv() => {
                        let tid = target_id_for(&obj);
                        if let Some(&sid) = subs.get(&tid) {
                            send_note(&self, &mut note_seq, tid, sid, &method, &data);
                        } else {
                            queued_notes.push_back((obj, method, data));
                        }
                    }
                }
            }
        }
    }

    fn put_plain_attr(buf: &mut Vec<u8>, id: u8, payload: &[u8]) {
        let hdr = ((id as u32) << 24) | ((4 + payload.len()) as u32);
        buf.extend_from_slice(&hdr.to_be_bytes());
        buf.extend_from_slice(payload);
        while !buf.len().is_multiple_of(4) {
            buf.push(0);
        }
    }

    fn put_plain_attr_string(buf: &mut Vec<u8>, id: u8, s: &str) {
        let mut p = s.as_bytes().to_vec();
        p.push(0);
        put_plain_attr(buf, id, &p);
    }

    fn put_plain_attr_u32(buf: &mut Vec<u8>, id: u8, v: u32) {
        put_plain_attr(buf, id, &v.to_be_bytes());
    }

    fn parse_plain_attrs(mut b: &[u8]) -> HashMap<u8, Vec<u8>> {
        let mut out = HashMap::new();
        while b.len() >= 4 {
            let hdr = u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
            let alen = (hdr & 0x00ff_ffff) as usize;
            if alen < 4 || alen > b.len() {
                break;
            }
            let id = ((hdr & 0x7f00_0000) >> 24) as u8;
            out.insert(id, b[4..alen].to_vec());
            let adv = ((alen + 3) & !3).min(b.len());
            b = &b[adv..];
        }
        out
    }

    fn sample_intent(site_id: &str, wire_id: &str, pub_hex: &str) -> intent::Intent {
        intent::Intent {
            site: intent::Site {
                site_id: site_id.to_string(),
                name: "Test Site".to_string(),
                domain: "test".to_string(),
                country: "US".to_string(),
                mgmt_vlan: 4094,
                meshing: false,
                adoption: String::new(),
                dns: None,
            },
            wires: vec![intent::Wire {
                wire_id: wire_id.to_string(),
                pubkey: pub_hex.to_string(),
                name: "ap-1".to_string(),
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    fn read_manifest_from_tarball(tgz: &[u8]) -> Result<render::Manifest> {
        let gz = GzDecoder::new(tgz);
        let mut ar = tar::Archive::new(gz);
        for entry in ar.entries()? {
            let mut entry = entry?;
            if entry.path()?.to_string_lossy() == "manifest.json" {
                let mut raw = Vec::new();
                entry.read_to_end(&mut raw)?;
                let m: render::Manifest = serde_json::from_slice(&raw)?;
                return Ok(m);
            }
        }
        bail!("manifest.json not found in tarball");
    }

    fn read_file_from_tarball(tgz: &[u8], target: &str) -> Result<String> {
        let gz = GzDecoder::new(tgz);
        let mut ar = tar::Archive::new(gz);
        for entry in ar.entries()? {
            let mut entry = entry?;
            if entry.path()?.to_string_lossy() == target {
                let mut raw = String::new();
                entry.read_to_string(&mut raw)?;
                return Ok(raw);
            }
        }
        bail!("{target} not found in tarball");
    }

    #[tokio::test]
    async fn test_controller_initial_push_and_reconcile_all() {
        const SITE_ID: &str = "test-site";
        let state_dir = TempDir::new().unwrap();

        let ctrl = Controller::open(Config {
            state_dir: state_dir.path().to_path_buf(),
            site_id: SITE_ID.to_string(),
            device: Some(render::Device {
                board: String::new(),
                ports: Vec::new(),
                radios: vec![render::Radio {
                    name: "radio0".to_string(),
                    path: "platform/soc/wmac".to_string(),
                    band: "2g".to_string(),
                }],
                ..Default::default()
            }),
            device_for: None,
            disable_discovery: true,
            cluster: None,
        })
        .await
        .expect("Controller::open");

        let dev_key = gateway::generate_keypair();
        let p = ctrl
            .registry
            .report_pending(&dev_key.public, "aabbccddeeff", "lan1")
            .unwrap()
            .unwrap();
        ctrl.registry.approve(&p.wire_id, "tester").unwrap();

        let mut it = sample_intent(SITE_ID, &p.wire_id, &hex::encode(dev_key.public));
        let gen1 = ctrl.intent.propose(&it, "tester", "initial").unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let gw = Arc::clone(&ctrl.gateway);
        tokio::spawn(async move {
            let _ = gw.serve(listener, shutdown_rx).await;
        });

        let calls = Arc::new(StdMutex::new(Vec::<String>::new()));
        let applied_tarball = Arc::new(StdMutex::new(Vec::<u8>::new()));
        let (confirmed_tx, mut confirmed_rx) = mpsc::channel::<i64>(4);

        let mw = MockWire::dial(addr, &dev_key, &ctrl.static_key.public, SITE_ID).await;
        let mw_close = mw.close_tx.clone();

        let calls_cb = Arc::clone(&calls);
        let tgz_cb = Arc::clone(&applied_tarball);
        let mut running_gen = 0i64;
        let mut confirm_pending = false;

        tokio::spawn(async move {
            mw.serve_mock_ubus(move |method, args| {
                calls_cb.lock().unwrap().push(method.to_string());
                match method {
                    "status" => {
                        let mut m = Map::new();
                        m.insert("generation".to_string(), json!(running_gen));
                        m.insert("confirm_pending".to_string(), json!(confirm_pending));
                        (Some(m), false)
                    }
                    "apply" => {
                        if let Some(b64) = args
                            .and_then(|a| a.get("tarball_b64"))
                            .and_then(|v| v.as_str())
                        {
                            if let Ok(raw) = base64::engine::general_purpose::STANDARD.decode(b64) {
                                if let Ok(m) = read_manifest_from_tarball(&raw) {
                                    running_gen = m.generation;
                                }
                                *tgz_cb.lock().unwrap() = raw;
                            }
                        }
                        confirm_pending = true;
                        let mut m = Map::new();
                        m.insert("ok".to_string(), json!(true));
                        (Some(m), false)
                    }
                    "confirm" => {
                        confirm_pending = false;
                        let _ = confirmed_tx.try_send(running_gen);
                        let mut m = Map::new();
                        m.insert("ok".to_string(), json!(true));
                        (Some(m), false)
                    }
                    _ => (None, false),
                }
            })
            .await;
        });

        let g = tokio::time::timeout(Duration::from_secs(5), confirmed_rx.recv())
            .await
            .expect("timed out waiting for initial push confirm")
            .expect("channel closed");
        assert_eq!(g, gen1);

        let got_calls = calls.lock().unwrap().clone();
        assert_eq!(got_calls, vec!["status", "apply", "status", "confirm"]);

        let tgz = applied_tarball.lock().unwrap().clone();
        let m = read_manifest_from_tarball(&tgz).unwrap();
        assert_eq!(m.generation, gen1);
        assert_eq!(m.wire_id, p.wire_id);

        // Propose generation 2 and push via reconcile_all.
        it.wires[0].name = "ap-1-renamed".to_string();
        let gen2 = ctrl.intent.propose(&it, "tester", "rename").unwrap();

        tokio::time::timeout(Duration::from_secs(5), ctrl.reconcile_all())
            .await
            .expect("reconcile_all timed out");

        let g2 = tokio::time::timeout(Duration::from_secs(5), confirmed_rx.recv())
            .await
            .expect("timed out waiting for gen2 confirm")
            .expect("channel closed");
        assert_eq!(g2, gen2);

        let _ = mw_close.send(true);
        let _ = shutdown_tx.send(true);
        ctrl.close();
    }

    #[tokio::test]
    async fn test_controller_reconnect_after_drop() {
        const SITE_ID: &str = "test-site";
        let state_dir = TempDir::new().unwrap();

        let ctrl = Controller::open(Config {
            state_dir: state_dir.path().to_path_buf(),
            site_id: SITE_ID.to_string(),
            device: None,
            device_for: None,
            disable_discovery: true,
            cluster: None,
        })
        .await
        .expect("Controller::open");

        let dev_key = gateway::generate_keypair();
        let p = ctrl
            .registry
            .report_pending(&dev_key.public, "aabbccddeeff", "lan1")
            .unwrap()
            .unwrap();
        ctrl.registry.approve(&p.wire_id, "tester").unwrap();

        let it = sample_intent(SITE_ID, &p.wire_id, &hex::encode(dev_key.public));
        let gen1 = ctrl.intent.propose(&it, "tester", "initial").unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let gw = Arc::clone(&ctrl.gateway);
        tokio::spawn(async move {
            let _ = gw.serve(listener, shutdown_rx).await;
        });

        // Connection 1: WIRE drops session during apply (network reload).
        let (apply_dropped_tx, apply_dropped_rx) = oneshot::channel::<()>();
        let mut apply_dropped_tx = Some(apply_dropped_tx);

        let mw1 = MockWire::dial(addr, &dev_key, &ctrl.static_key.public, SITE_ID).await;
        tokio::spawn(async move {
            mw1.serve_mock_ubus(move |method, _args| match method {
                "status" => {
                    let mut m = Map::new();
                    m.insert("generation".to_string(), json!(0));
                    m.insert("confirm_pending".to_string(), json!(false));
                    (Some(m), false)
                }
                "info" => {
                    let mut m = Map::new();
                    m.insert("board".to_string(), json!("mock-board"));
                    m.insert("ports".to_string(), json!([]));
                    m.insert("radios".to_string(), json!([]));
                    (Some(m), false)
                }
                "apply" => {
                    if let Some(tx) = apply_dropped_tx.take() {
                        let _ = tx.send(());
                    }
                    (None, true) // drop connection during apply
                }
                _ => (None, false),
            })
            .await;
        });

        tokio::time::timeout(Duration::from_secs(5), apply_dropped_rx)
            .await
            .expect("timed out waiting for apply drop")
            .unwrap();

        // Connection 2: WIRE reconnects with generation=gen1 and confirm_pending=true.
        let calls2 = Arc::new(StdMutex::new(Vec::<String>::new()));
        let calls2_cb = Arc::clone(&calls2);
        let (reconciled_tx, reconciled_rx) = oneshot::channel::<()>();
        let mut reconciled_tx = Some(reconciled_tx);
        let mut confirm_pending = true;

        let mw2 = MockWire::dial(addr, &dev_key, &ctrl.static_key.public, SITE_ID).await;
        let mw2_close = mw2.close_tx.clone();
        tokio::spawn(async move {
            mw2.serve_mock_ubus(move |method, _args| {
                calls2_cb.lock().unwrap().push(method.to_string());
                match method {
                    "status" => {
                        let cp = confirm_pending;
                        if !cp {
                            if let Some(tx) = reconciled_tx.take() {
                                let _ = tx.send(());
                            }
                        }
                        let mut m = Map::new();
                        m.insert("generation".to_string(), json!(gen1));
                        m.insert("confirm_pending".to_string(), json!(cp));
                        (Some(m), false)
                    }
                    "confirm" => {
                        confirm_pending = false;
                        let mut m = Map::new();
                        m.insert("ok".to_string(), json!(true));
                        (Some(m), false)
                    }
                    _ => (None, false),
                }
            })
            .await;
        });

        tokio::time::timeout(Duration::from_secs(5), reconciled_rx)
            .await
            .expect("timed out waiting for reconnect confirm")
            .unwrap();

        // Give the controller a brief moment to ensure it does not issue another apply.
        tokio::time::sleep(Duration::from_millis(50)).await;

        let got_calls = calls2.lock().unwrap().clone();
        assert_eq!(got_calls, vec!["status", "confirm", "status"]);

        let _ = mw2_close.send(true);
        let _ = shutdown_tx.send(true);
        ctrl.close();
    }

    #[tokio::test]
    async fn test_controller_auto_discovers_and_caches_device_info() {
        const SITE_ID: &str = "discover-site";
        let state_dir = TempDir::new().unwrap();

        let ctrl = Controller::open(Config {
            state_dir: state_dir.path().to_path_buf(),
            site_id: SITE_ID.to_string(),
            device: None,
            device_for: None,
            disable_discovery: true,
            cluster: None,
        })
        .await
        .expect("Controller::open");

        let dev_key = gateway::generate_keypair();
        let p = ctrl
            .registry
            .report_pending(&dev_key.public, "aabbccddeeff", "lan1")
            .unwrap()
            .unwrap();
        ctrl.registry.approve(&p.wire_id, "tester").unwrap();

        let mut it = sample_intent(SITE_ID, &p.wire_id, &hex::encode(dev_key.public));
        let gen1 = ctrl.intent.propose(&it, "tester", "initial").unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let gw = Arc::clone(&ctrl.gateway);
        tokio::spawn(async move {
            let _ = gw.serve(listener, shutdown_rx).await;
        });

        let info_calls = Arc::new(StdMutex::new(0usize));
        let applied_tarball = Arc::new(StdMutex::new(Vec::<u8>::new()));
        let (confirmed_tx, mut confirmed_rx) = mpsc::channel::<i64>(4);

        let mw = MockWire::dial(addr, &dev_key, &ctrl.static_key.public, SITE_ID).await;
        let mw_close = mw.close_tx.clone();

        let info_calls_cb = Arc::clone(&info_calls);
        let tgz_cb = Arc::clone(&applied_tarball);
        let mut running_gen = 0i64;
        let mut confirm_pending = false;

        tokio::spawn(async move {
            mw.serve_mock_ubus(move |method, args| match method {
                "info" => {
                    *info_calls_cb.lock().unwrap() += 1;
                    let mut m = Map::new();
                    m.insert("board".to_string(), json!("glinet,gl-mt3000"));
                    m.insert(
                        "ports".to_string(),
                        json!([
                            {"name": "eth0", "role": "wan"},
                            {"name": "lan1", "role": "lan"}
                        ]),
                    );
                    m.insert(
                        "radios".to_string(),
                        json!([
                            {"name": "radio0", "path": "platform/soc/18000000.wifi", "band": "2g"},
                            {"name": "radio1", "path": "platform/soc/18000000.wifi+1", "band": "5g"}
                        ]),
                    );
                    (Some(m), false)
                }
                "status" => {
                    let mut m = Map::new();
                    m.insert("generation".to_string(), json!(running_gen));
                    m.insert("confirm_pending".to_string(), json!(confirm_pending));
                    (Some(m), false)
                }
                "apply" => {
                    if let Some(b64) = args
                        .and_then(|a| a.get("tarball_b64"))
                        .and_then(|v| v.as_str())
                    {
                        if let Ok(raw) = base64::engine::general_purpose::STANDARD.decode(b64) {
                            if let Ok(m) = read_manifest_from_tarball(&raw) {
                                running_gen = m.generation;
                            }
                            *tgz_cb.lock().unwrap() = raw;
                        }
                    }
                    confirm_pending = true;
                    let mut m = Map::new();
                    m.insert("ok".to_string(), json!(true));
                    (Some(m), false)
                }
                "confirm" => {
                    confirm_pending = false;
                    let _ = confirmed_tx.try_send(running_gen);
                    let mut m = Map::new();
                    m.insert("ok".to_string(), json!(true));
                    (Some(m), false)
                }
                _ => (None, false),
            })
            .await;
        });

        let g1 = tokio::time::timeout(Duration::from_secs(5), confirmed_rx.recv())
            .await
            .expect("timed out waiting for gen1 confirm")
            .expect("channel closed");
        assert_eq!(g1, gen1);
        assert_eq!(*info_calls.lock().unwrap(), 1);

        let tgz = applied_tarball.lock().unwrap().clone();
        let wireless = read_file_from_tarball(&tgz, "config/wireless").unwrap();
        assert!(wireless.contains("config wifi-device 'radio0'"));
        assert!(wireless.contains("config wifi-device 'radio1'"));
        assert!(wireless.contains("option path 'platform/soc/18000000.wifi+1'"));

        let snap = ctrl.status_snapshot().unwrap();
        assert_eq!(
            snap.sites[0].wires[0].board.as_deref(),
            Some("glinet,gl-mt3000")
        );

        let cached = ctrl.device_info(Some(&p.wire_id)).await.unwrap();
        assert_eq!(cached.board, "glinet,gl-mt3000");
        assert_eq!(cached.ports.len(), 2);
        assert_eq!(cached.radios.len(), 2);
        assert_eq!(*info_calls.lock().unwrap(), 1);

        // Second reconcile reuses cached device info without re-querying ubus.
        it.wires[0].name = "ap-1-v2".to_string();
        let gen2 = ctrl.intent.propose(&it, "tester", "rename").unwrap();
        ctrl.reconcile_all().await;
        let g2 = tokio::time::timeout(Duration::from_secs(5), confirmed_rx.recv())
            .await
            .expect("timed out waiting for gen2 confirm")
            .expect("channel closed");
        assert_eq!(g2, gen2);
        assert_eq!(*info_calls.lock().unwrap(), 1);

        let _ = mw_close.send(true);
        let _ = shutdown_tx.send(true);
        ctrl.close();
    }

    #[tokio::test]
    async fn test_controller_serve_clean_shutdown() {
        let state_dir = TempDir::new().unwrap();
        let ctrl = Arc::new(
            Controller::open(Config {
                state_dir: state_dir.path().to_path_buf(),
                site_id: "serve-test".to_string(),
                device: None,
                device_for: None,
                disable_discovery: true,
                cluster: None,
            })
            .await
            .expect("Controller::open"),
        );

        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let ctrl_task = Arc::clone(&ctrl);
        let handle = tokio::spawn(async move { ctrl_task.serve("127.0.0.1:0", shutdown_rx).await });

        tokio::time::sleep(Duration::from_millis(50)).await;
        let _ = shutdown_tx.send(true);

        let res = tokio::time::timeout(Duration::from_secs(3), handle)
            .await
            .expect("serve did not exit after shutdown")
            .expect("serve task panicked");
        assert!(
            res.is_ok(),
            "serve returned error on clean shutdown: {res:?}"
        );
        ctrl.close();
    }

    #[tokio::test]
    async fn test_controller_fabric_sync_pending_notify_approve_and_revoke() {
        const SITE_ID: &str = "fabric-ctrl-site";
        let state_dir = TempDir::new().unwrap();

        let ctrl = Controller::open(Config {
            state_dir: state_dir.path().to_path_buf(),
            site_id: SITE_ID.to_string(),
            device: None,
            device_for: None,
            disable_discovery: true,
            cluster: None,
        })
        .await
        .expect("Controller::open");

        let site8 = registry::site_id8(SITE_ID);
        let verify_key = ctrl.registry.verify_key();

        // Enroll wire A and wire B so both can connect.
        let key_a = gateway::generate_keypair();
        let pa = ctrl
            .registry
            .report_pending(&key_a.public, "seed", "cli")
            .unwrap()
            .unwrap();
        ctrl.registry.approve(&pa.wire_id, "tester").unwrap();

        let key_b = gateway::generate_keypair();
        let pb = ctrl
            .registry
            .report_pending(&key_b.public, "seed", "cli")
            .unwrap()
            .unwrap();
        let (v_initial, _) = ctrl.registry.approve(&pb.wire_id, "tester").unwrap();

        // Key C will be reported via initial `headwire.fabric pending` poll on connect.
        let key_c = gateway::generate_keypair();
        let id_c = hex::encode(registry::wire_id(&key_c.public));
        // Key D will be reported live via `pending_wire` ubus notification.
        let key_d = gateway::generate_keypair();
        let id_d = hex::encode(registry::wire_id(&key_d.public));

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let gw = Arc::clone(&ctrl.gateway);
        tokio::spawn(async move {
            let _ = gw.serve(listener, shutdown_rx).await;
        });

        // Wire A mock with fabric support.
        let (a_wires_tx, mut a_wires_rx) = mpsc::channel::<Vec<u8>>(8);
        let (a_note_tx, a_note_rx) = mpsc::channel::<(String, Map<String, Value>)>(8);
        let mw_a = MockWire::dial(addr, &key_a, &ctrl.static_key.public, SITE_ID).await;
        let mw_a_close = mw_a.close_tx.clone();
        let key_c_hex = hex::encode(key_c.public);
        let id_c_for_a = id_c.clone();
        tokio::spawn(async move {
            mw_a.serve_mock_ubus_with_fabric(a_note_rx, move |obj, method, args| {
                match (obj, method) {
                    ("headwire.fabric", "update_wires") => {
                        if let Some(b64) =
                            args.and_then(|a| a.get("blob_b64")).and_then(Value::as_str)
                        {
                            if let Ok(raw) = base64::engine::general_purpose::STANDARD.decode(b64) {
                                let _ = a_wires_tx.try_send(raw);
                            }
                        }
                        let mut m = Map::new();
                        m.insert("updated".to_string(), json!(true));
                        (Some(m), false)
                    }
                    ("headwire.fabric", "pending") => {
                        let mut m = Map::new();
                        m.insert(
                            "pending".to_string(),
                            json!([{
                                "wire_id": id_c_for_a,
                                "pubkey": key_c_hex,
                                "fingerprint": "0000-0000-0000",
                                "port": "lan2"
                            }]),
                        );
                        (Some(m), false)
                    }
                    ("headwire.fabric", "status") => {
                        let mut m = Map::new();
                        m.insert("is_root".to_string(), json!(true));
                        (Some(m), false)
                    }
                    ("headwire.fabric", "arm_port") => {
                        let mut m = Map::new();
                        m.insert("armed".to_string(), json!(true));
                        if let Some(p) = args.and_then(|a| a.get("port")) {
                            m.insert("port".to_string(), p.clone());
                        }
                        (Some(m), false)
                    }
                    ("headwire.safety", "status") => {
                        let mut m = Map::new();
                        m.insert("generation".to_string(), json!(0));
                        m.insert("confirm_pending".to_string(), json!(false));
                        (Some(m), false)
                    }
                    _ => (None, false),
                }
            })
            .await;
        });

        // 1. On connect, wire A receives initial wires.signed (v_initial).
        let pushed_init = tokio::time::timeout(Duration::from_secs(5), a_wires_rx.recv())
            .await
            .expect("timed out waiting for initial wires.signed push")
            .expect("channel closed");
        let (entries, ver) = registry::verify_wires(&pushed_init, &verify_key, site8, 0).unwrap();
        assert_eq!(ver, v_initial);
        assert_eq!(entries.len(), 2);

        // 2. Initial `pending` poll ingested key C into registry.
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if ctrl
                    .registry
                    .pending_list()
                    .unwrap()
                    .iter()
                    .any(|p| p.wire_id == id_c && p.observed_port == "lan2")
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        })
        .await
        .expect("initial pending peer C was not ingested");

        // 3. Live `pending_wire` and `alert` notifications via ubus subscription.
        let mut p_note = Map::new();
        p_note.insert("wire_id".to_string(), json!(id_d));
        p_note.insert("pubkey".to_string(), json!(hex::encode(key_d.public)));
        p_note.insert("port".to_string(), json!("lan3"));
        a_note_tx
            .send(("pending_wire".to_string(), p_note))
            .await
            .unwrap();

        let mut alert_note = Map::new();
        alert_note.insert("message".to_string(), json!("rogue dhcp on lan1"));
        a_note_tx
            .send(("alert".to_string(), alert_note))
            .await
            .unwrap();

        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let has_d = ctrl
                    .registry
                    .pending_list()
                    .unwrap()
                    .iter()
                    .any(|p| p.wire_id == id_d && p.observed_port == "lan3");
                let has_alert = ctrl
                    .inner
                    .alerts
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|a| a.wire_id == pa.wire_id && a.message == "rogue dhcp on lan1");
                if has_d && has_alert {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        })
        .await
        .expect("live pending_wire / alert notifications not ingested");

        // Connect wire B as well so we can test revoke closing wire B while pushing to wire A.
        let (b_wires_tx, mut b_wires_rx) = mpsc::channel::<Vec<u8>>(8);
        let (_b_note_tx, b_note_rx) = mpsc::channel::<(String, Map<String, Value>)>(8);
        let mw_b = MockWire::dial(addr, &key_b, &ctrl.static_key.public, SITE_ID).await;
        let mw_b_close = mw_b.close_tx.clone();
        tokio::spawn(async move {
            mw_b.serve_mock_ubus_with_fabric(b_note_rx, move |obj, method, args| {
                match (obj, method) {
                    ("headwire.fabric", "update_wires") => {
                        if let Some(b64) =
                            args.and_then(|a| a.get("blob_b64")).and_then(Value::as_str)
                        {
                            if let Ok(raw) = base64::engine::general_purpose::STANDARD.decode(b64) {
                                let _ = b_wires_tx.try_send(raw);
                            }
                        }
                        let mut m = Map::new();
                        m.insert("updated".to_string(), json!(true));
                        (Some(m), false)
                    }
                    ("headwire.fabric", "pending") => {
                        let mut m = Map::new();
                        m.insert("pending".to_string(), json!([]));
                        (Some(m), false)
                    }
                    ("headwire.fabric", "status") => {
                        let mut m = Map::new();
                        m.insert("is_root".to_string(), json!(false));
                        (Some(m), false)
                    }
                    ("headwire.safety", "status") => {
                        let mut m = Map::new();
                        m.insert("generation".to_string(), json!(0));
                        m.insert("confirm_pending".to_string(), json!(false));
                        (Some(m), false)
                    }
                    _ => (None, false),
                }
            })
            .await;
        });

        // Wait for wire B's initial connect push.
        let _ = tokio::time::timeout(Duration::from_secs(5), b_wires_rx.recv())
            .await
            .expect("wire B initial push timed out")
            .unwrap();

        // 4. approve_wire pushes new wires.signed live to both connected WIREs.
        let (v_after_approve, _) = ctrl.approve_wire(&id_d, "operator").await.unwrap();
        assert!(v_after_approve > v_initial);

        let pushed_a = tokio::time::timeout(Duration::from_secs(5), a_wires_rx.recv())
            .await
            .expect("wire A approve push timed out")
            .unwrap();
        let (entries_a, ver_a) =
            registry::verify_wires(&pushed_a, &verify_key, site8, v_initial).unwrap();
        assert_eq!(ver_a, v_after_approve);
        assert!(entries_a.iter().any(|e| e.pub_key == key_d.public));

        let pushed_b = tokio::time::timeout(Duration::from_secs(5), b_wires_rx.recv())
            .await
            .expect("wire B approve push timed out")
            .unwrap();
        let (_, ver_b) = registry::verify_wires(&pushed_b, &verify_key, site8, v_initial).unwrap();
        assert_eq!(ver_b, v_after_approve);

        // 5. arm_port forwards to headwire.fabric arm_port on wire A.
        let armed = ctrl.arm_port(&pa.wire_id, "lan4", Some(120)).await.unwrap();
        assert_eq!(armed["armed"], true);
        assert_eq!(armed["port"], "lan4");

        // 6. fabric_status reports version, pending, approved, connected statuses, alerts.
        let snap = ctrl.fabric_status().await.unwrap();
        assert_eq!(snap.wires_version, Some(v_after_approve));
        assert!(snap.pending.iter().any(|p| p.wire_id == id_c));
        assert!(snap.approved.iter().any(|a| a.wire_id == id_d));
        assert_eq!(snap.wires[&pa.wire_id]["is_root"], true);
        assert_eq!(snap.wires[&pb.wire_id]["is_root"], false);
        assert!(snap
            .alerts
            .iter()
            .any(|a| a.message == "rogue dhcp on lan1"));

        // 7. revoke_wire closes wire B's session and pushes updated wires.signed to wire A.
        let sess_b = ctrl.gateway.session(&pb.wire_id).expect("wire B session");
        let (v_after_revoke, _) = ctrl.revoke_wire(&pb.wire_id, "operator").await.unwrap();
        assert!(v_after_revoke > v_after_approve);
        assert!(sess_b.is_closed(), "revoked wire B session was not closed");
        assert!(!ctrl.connected_wires().contains(&pb.wire_id));

        let pushed_rev = tokio::time::timeout(Duration::from_secs(5), a_wires_rx.recv())
            .await
            .expect("wire A revoke push timed out")
            .unwrap();
        let (entries_rev, ver_rev) =
            registry::verify_wires(&pushed_rev, &verify_key, site8, v_after_approve).unwrap();
        assert_eq!(ver_rev, v_after_revoke);
        assert!(
            !entries_rev.iter().any(|e| e.pub_key == key_b.public),
            "revoked wire B key still present in pushed wires.signed"
        );

        let _ = mw_a_close.send(true);
        let _ = mw_b_close.send(true);
        let _ = shutdown_tx.send(true);
        ctrl.close();
    }

    #[test]
    fn test_duration_until_next_utc_hour() {
        use chrono::{TimeZone, Utc};
        let before = Utc.with_ymd_and_hms(2026, 12, 20, 2, 59, 30).unwrap();
        assert_eq!(
            duration_until_next_utc_hour(before, rf::NIGHTLY_REPLAN_HOUR_UTC),
            Duration::from_secs(30)
        );
        let exact = Utc.with_ymd_and_hms(2026, 12, 20, 3, 0, 0).unwrap();
        assert_eq!(
            duration_until_next_utc_hour(exact, rf::NIGHTLY_REPLAN_HOUR_UTC),
            Duration::from_secs(24 * 3600)
        );
        let after = Utc.with_ymd_and_hms(2026, 12, 20, 17, 0, 0).unwrap();
        assert_eq!(
            duration_until_next_utc_hour(after, rf::NIGHTLY_REPLAN_HOUR_UTC),
            Duration::from_secs(10 * 3600)
        );
    }

    #[tokio::test]
    async fn test_controller_rf_telemetry_replan_same_gen_and_roaming_membership_change() {
        const SITE_ID: &str = "rf-ctrl-site";
        let state_dir = TempDir::new().unwrap();
        let ctrl = Controller::open(Config {
            state_dir: state_dir.path().to_path_buf(),
            site_id: SITE_ID.to_string(),
            device: None,
            device_for: None,
            disable_discovery: true,
            cluster: None,
        })
        .await
        .expect("Controller::open");

        let key_a = gateway::generate_keypair();
        let pa = ctrl
            .registry
            .report_pending(&key_a.public, "seed", "cli")
            .unwrap()
            .unwrap();
        ctrl.registry.approve(&pa.wire_id, "tester").unwrap();

        let key_b = gateway::generate_keypair();
        let pb = ctrl
            .registry
            .report_pending(&key_b.public, "seed", "cli")
            .unwrap()
            .unwrap();
        ctrl.registry.approve(&pb.wire_id, "tester").unwrap();

        let it = intent::Intent {
            site: intent::Site {
                site_id: SITE_ID.to_string(),
                name: "RF Site".to_string(),
                domain: "lan".to_string(),
                country: "US".to_string(),
                mgmt_vlan: 4094,
                meshing: true,
                ..Default::default()
            },
            ssids: vec![intent::Ssid {
                name: "HomeWiFi".to_string(),
                vlan: 0,
                passphrase: "password123".to_string(),
                security: "sae-mixed".to_string(),
                bands: vec![],
                isolate: false,
                ..Default::default()
            }],
            wires: vec![
                intent::Wire {
                    wire_id: pa.wire_id.clone(),
                    pubkey: hex::encode(key_a.public),
                    name: "ap-a".to_string(),
                    ..Default::default()
                },
                intent::Wire {
                    wire_id: pb.wire_id.clone(),
                    pubkey: hex::encode(key_b.public),
                    name: "ap-b".to_string(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let gen1 = ctrl.intent.propose(&it, "tester", "initial").unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let gw = Arc::clone(&ctrl.gateway);
        tokio::spawn(async move {
            let _ = gw.serve(listener, shutdown_rx).await;
        });

        // Connect WIRE A with headwire.wifi survey reporting congestion on ch 36 and clean ch 149.
        let (a_apply_tx, mut a_apply_rx) = mpsc::channel::<Vec<u8>>(8);
        let mut a_gen = 0i64;
        let mut a_cp = false;
        let mw_a = MockWire::dial(addr, &key_a, &ctrl.static_key.public, SITE_ID).await;
        let mw_a_close = mw_a.close_tx.clone();
        tokio::spawn(async move {
            mw_a.serve_mock_ubus_with_wifi(move |obj, method, args| match (obj, method) {
                ("headwire.device", "info") => {
                    let mut m = Map::new();
                    m.insert("board".to_string(), json!("mock-ap"));
                    m.insert("ports".to_string(), json!([]));
                    m.insert(
                        "radios".to_string(),
                        json!([
                            { "name": "radio0", "path": "soc/w0", "band": "2g" },
                            { "name": "radio1", "path": "soc/w1", "band": "5g" }
                        ]),
                    );
                    (Some(m), false)
                }
                ("headwire.wifi", "survey") => {
                    let mut m = Map::new();
                    m.insert(
                        "radios".to_string(),
                        json!([{
                            "device": "radio1",
                            "band": "5g",
                            "surveys": [
                                { "freq_mhz": 5180, "channel": 36, "in_use": true, "noise_dbm": -78, "active_ms": 1000, "busy_ms": 900, "busy_pct": 90 },
                                { "freq_mhz": 5745, "channel": 149, "in_use": false, "noise_dbm": -96, "active_ms": 1000, "busy_ms": 20, "busy_pct": 2 }
                            ],
                            "neighbors": []
                        }]),
                    );
                    (Some(m), false)
                }
                ("headwire.safety", "status") => {
                    let mut m = Map::new();
                    m.insert("generation".to_string(), json!(a_gen));
                    m.insert("confirm_pending".to_string(), json!(a_cp));
                    (Some(m), false)
                }
                ("headwire.safety", "apply") => {
                    if let Some(b64) = args
                        .and_then(|a| a.get("tarball_b64"))
                        .and_then(Value::as_str)
                    {
                        if let Ok(raw) = base64::engine::general_purpose::STANDARD.decode(b64) {
                            if let Ok(manifest) = read_manifest_from_tarball(&raw) {
                                a_gen = manifest.generation;
                            }
                            let _ = a_apply_tx.try_send(raw);
                        }
                    }
                    a_cp = true;
                    let mut m = Map::new();
                    m.insert("ok".to_string(), json!(true));
                    (Some(m), false)
                }
                ("headwire.safety", "confirm") => {
                    a_cp = false;
                    let mut m = Map::new();
                    m.insert("ok".to_string(), json!(true));
                    (Some(m), false)
                }
                _ => (None, false),
            })
            .await;
        });

        let a_tgz1 = tokio::time::timeout(Duration::from_secs(5), a_apply_rx.recv())
            .await
            .expect("WIRE A initial apply timed out")
            .unwrap();
        assert_eq!(
            read_manifest_from_tarball(&a_tgz1).unwrap().generation,
            gen1
        );
        let a_wifi1 = read_file_from_tarball(&a_tgz1, "config/wireless").unwrap();
        assert!(a_wifi1.contains("option channel 'auto'"));
        assert!(a_wifi1.contains("option ieee80211r '1'"));

        // Run RF plan: collects telemetry from WIRE A, saves plan v1 choosing channel 149,
        // and pushes to WIRE A at the SAME intent generation via reconcile_epoch.
        let r1 = ctrl.run_rf_plan(false).await.unwrap();
        assert!(r1.changed);
        assert_eq!(r1.plan.version, 1);
        assert_eq!(r1.telemetry_count, 1);
        assert_eq!(r1.plan.backhaul_channel, Some(149));
        assert_eq!(r1.plan.assignments[&pa.wire_id]["radio1"].channel, 149);

        let a_tgz2 = tokio::time::timeout(Duration::from_secs(5), a_apply_rx.recv())
            .await
            .expect("WIRE A replan apply timed out")
            .unwrap();
        assert_eq!(
            read_manifest_from_tarball(&a_tgz2).unwrap().generation,
            gen1
        );
        let a_wifi2 = read_file_from_tarball(&a_tgz2, "config/wireless").unwrap();
        assert!(a_wifi2.contains("option channel '149'"));
        assert!(a_wifi2.contains("option htmode 'VHT80'"));
        assert!(a_wifi2.contains("option txpower '20'"));
        assert!(a_wifi2.contains("option ieee80211r '1'"));
        assert!(a_wifi2.contains("option ieee80211k '1'"));
        assert!(a_wifi2.contains("option ieee80211v '1'"));
        let a_hw2 = read_file_from_tarball(&a_tgz2, "config/headwire").unwrap();
        assert!(a_hw2.contains("option backhaul_channel '149'"));
        let a_usteer2 = read_file_from_tarball(&a_tgz2, "config/usteer").unwrap();
        assert!(a_usteer2.contains("list ssid_list 'HomeWiFi'"));

        // Re-running with identical telemetry is a no-op (no second apply).
        let r2 = ctrl.run_rf_plan(false).await.unwrap();
        assert!(!r2.changed);
        assert_eq!(r2.plan.version, 1);
        assert!(a_apply_rx.try_recv().is_err());

        // Connect WIRE B (without headwire.wifi -> gracefully skipped by collect_rf_telemetry).
        // Discovering WIRE B's radios bumps reconcile_epoch and pushes updated O(N^2)
        // r0kh/r1kh + rrm_neighbor lists to WIRE A at the SAME intent generation!
        let (b_apply_tx, mut b_apply_rx) = mpsc::channel::<Vec<u8>>(8);
        let mut b_gen = 0i64;
        let mut b_cp = false;
        let mw_b = MockWire::dial(addr, &key_b, &ctrl.static_key.public, SITE_ID).await;
        let mw_b_close = mw_b.close_tx.clone();
        tokio::spawn(async move {
            mw_b.serve_mock_ubus_with_obj(move |obj, method, args| match (obj, method) {
                ("headwire.device", "info") => {
                    let mut m = Map::new();
                    m.insert("board".to_string(), json!("mock-ap"));
                    m.insert("ports".to_string(), json!([]));
                    m.insert(
                        "radios".to_string(),
                        json!([
                            { "name": "radio0", "path": "soc/w0", "band": "2g" },
                            { "name": "radio1", "path": "soc/w1", "band": "5g" }
                        ]),
                    );
                    (Some(m), false)
                }
                ("headwire.safety", "status") => {
                    let mut m = Map::new();
                    m.insert("generation".to_string(), json!(b_gen));
                    m.insert("confirm_pending".to_string(), json!(b_cp));
                    (Some(m), false)
                }
                ("headwire.safety", "apply") => {
                    if let Some(b64) = args
                        .and_then(|a| a.get("tarball_b64"))
                        .and_then(Value::as_str)
                    {
                        if let Ok(raw) = base64::engine::general_purpose::STANDARD.decode(b64) {
                            if let Ok(manifest) = read_manifest_from_tarball(&raw) {
                                b_gen = manifest.generation;
                            }
                            let _ = b_apply_tx.try_send(raw);
                        }
                    }
                    b_cp = true;
                    let mut m = Map::new();
                    m.insert("ok".to_string(), json!(true));
                    (Some(m), false)
                }
                ("headwire.safety", "confirm") => {
                    b_cp = false;
                    let mut m = Map::new();
                    m.insert("ok".to_string(), json!(true));
                    (Some(m), false)
                }
                _ => (None, false),
            })
            .await;
        });

        let a_tgz3 = tokio::time::timeout(Duration::from_secs(5), a_apply_rx.recv())
            .await
            .expect("WIRE A peer roaming reconcile timed out")
            .unwrap();
        let b_tgz1 = tokio::time::timeout(Duration::from_secs(5), b_apply_rx.recv())
            .await
            .expect("WIRE B initial apply timed out")
            .unwrap();

        assert_eq!(
            read_manifest_from_tarball(&a_tgz3).unwrap().generation,
            gen1
        );
        assert_eq!(
            read_manifest_from_tarball(&b_tgz1).unwrap().generation,
            gen1
        );

        let a_wifi3 = read_file_from_tarball(&a_tgz3, "config/wireless").unwrap();
        let b_wifi1 = read_file_from_tarball(&b_tgz1, "config/wireless").unwrap();
        let bss_a = rf::format_mac(&rf::client_bssid(&pa.wire_id, "radio1", "HomeWiFi"));
        let bss_b = rf::format_mac(&rf::client_bssid(&pb.wire_id, "radio1", "HomeWiFi"));
        let k_ab = rf::pairwise_ft_key(
            &ctrl.rf.ft_secret(),
            SITE_ID,
            "HomeWiFi",
            &pa.wire_id,
            &pb.wire_id,
        );
        assert!(a_wifi3.contains(&format!("list r1kh '{bss_b},{bss_b},{k_ab}'")));
        assert!(b_wifi1.contains(&format!("list r0kh '{bss_a},{},{k_ab}'", pa.wire_id)));
        assert!(a_wifi3.contains(&format!("list rrm_neighbor '{bss_b},")));
        assert!(b_wifi1.contains(&format!("list rrm_neighbor '{bss_a},")));

        // collect_rf_telemetry gracefully skips WIRE B (STATUS_NOT_FOUND).
        let collected = ctrl.collect_rf_telemetry().await.unwrap();
        assert_eq!(collected.len(), 1);
        assert_eq!(collected[0].wire_id, pa.wire_id);

        // rf_status redacts FT keys while exposing plan, telemetry, and summary counts.
        let snap = ctrl.rf_status().unwrap();
        let snap_json = serde_json::to_string(&snap).unwrap();
        assert!(!snap_json.contains(&k_ab));
        assert_eq!(snap.plan.unwrap().version, 1);
        assert_eq!(snap.telemetry.len(), 1);
        assert_eq!(
            snap.roaming_summary[&pa.wire_id].bss["radio1"]["HomeWiFi"].r0kh_count,
            4
        );

        let _ = mw_a_close.send(true);
        let _ = mw_b_close.send(true);
        let _ = shutdown_tx.send(true);
        ctrl.close();
    }

    impl MockWire {
        pub(crate) async fn serve_mock_ubus_full<F>(
            mut self,
            mut notify_rx: mpsc::Receiver<(String, String, Map<String, Value>)>,
            mut handler: F,
        ) where
            F: FnMut(
                &str,
                &str,
                Option<&Map<String, Value>>,
            ) -> (Option<Map<String, Value>>, i32, bool),
        {
            const UBUS_MSG_HELLO: u8 = 0;
            const UBUS_MSG_STATUS: u8 = 1;
            const UBUS_MSG_DATA: u8 = 2;
            const UBUS_MSG_LOOKUP: u8 = 4;
            const UBUS_MSG_INVOKE: u8 = 5;
            const UBUS_MSG_ADD_OBJECT: u8 = 6;
            const UBUS_MSG_SUBSCRIBE: u8 = 8;

            const ATTR_STATUS: u8 = 1;
            const ATTR_OBJ_PATH: u8 = 2;
            const ATTR_OBJ_ID: u8 = 3;
            const ATTR_METHOD: u8 = 4;
            const ATTR_TARGET: u8 = headwire_proto::ubus::UBUS_ATTR_TARGET;
            const ATTR_DATA: u8 = 7;

            const SAFETY_OBJ_ID: u32 = 0x1234_5678;
            const DEVICE_OBJ_ID: u32 = 0x1234_5679;
            const TAILSCALE_OBJ_ID: u32 = 0x1234_567a;
            const FABRIC_OBJ_ID: u32 = 0x1234_567b;
            const BACKHAUL_OBJ_ID: u32 = 0x1234_567c;
            const UPGRADE_OBJ_ID: u32 = 0x1234_567e;

            self.write_ubus_msg(UBUS_MSG_HELLO, 0, 1, &[]);

            let mut next_sub_id: u32 = 0x2000_0001;
            let mut subs: HashMap<u32, u32> = HashMap::new();
            let mut queued_notes: VecDeque<(String, String, Map<String, Value>)> = VecDeque::new();
            let mut note_seq: u16 = 1;

            let send_note = |mw: &Self,
                             seq: &mut u16,
                             target: u32,
                             sub_id: u32,
                             method: &str,
                             data: &Map<String, Value>| {
                if let Ok(enc) = ubus::encode_msg(data) {
                    let mut inv = Vec::new();
                    put_plain_attr_u32(&mut inv, ATTR_OBJ_ID, sub_id);
                    put_plain_attr_string(&mut inv, ATTR_METHOD, method);
                    put_plain_attr(&mut inv, ATTR_DATA, &enc);
                    let s = *seq;
                    *seq = seq.wrapping_add(1);
                    mw.write_ubus_msg(UBUS_MSG_INVOKE, s, target, &inv);
                }
            };

            let target_id_for = |obj: &str| match obj {
                "headwire.safety" => SAFETY_OBJ_ID,
                "headwire.backhaul" => BACKHAUL_OBJ_ID,
                "headwire.upgrade" => UPGRADE_OBJ_ID,
                _ => FABRIC_OBJ_ID,
            };

            loop {
                tokio::select! {
                    biased;
                    msg = self.read_ubus_msg() => {
                        let Ok((typ, seq, _peer, body)) = msg else {
                            break;
                        };
                        let attrs = parse_plain_attrs(&body);
                        match typ {
                            UBUS_MSG_LOOKUP => {
                                let path = attrs
                                    .get(&ATTR_OBJ_PATH)
                                    .and_then(|raw| raw.strip_suffix(&[0]))
                                    .map(|b| String::from_utf8_lossy(b).into_owned())
                                    .unwrap_or_default();
                                for (name, id) in [
                                    ("headwire.safety", SAFETY_OBJ_ID),
                                    ("headwire.device", DEVICE_OBJ_ID),
                                    ("headwire.tailscale", TAILSCALE_OBJ_ID),
                                    ("headwire.fabric", FABRIC_OBJ_ID),
                                    ("headwire.backhaul", BACKHAUL_OBJ_ID),
                                    ("headwire.upgrade", UPGRADE_OBJ_ID),
                                ] {
                                    if path.is_empty() || path == name {
                                        let mut data = Vec::new();
                                        put_plain_attr_string(&mut data, ATTR_OBJ_PATH, name);
                                        put_plain_attr_u32(&mut data, ATTR_OBJ_ID, id);
                                        self.write_ubus_msg(UBUS_MSG_DATA, seq, 0, &data);
                                    }
                                }
                                let mut st = Vec::new();
                                put_plain_attr_u32(&mut st, ATTR_STATUS, 0);
                                self.write_ubus_msg(UBUS_MSG_STATUS, seq, 0, &st);
                            }
                            UBUS_MSG_ADD_OBJECT => {
                                let sub_id = next_sub_id;
                                next_sub_id += 1;
                                let mut data = Vec::new();
                                put_plain_attr_u32(&mut data, ATTR_OBJ_ID, sub_id);
                                self.write_ubus_msg(UBUS_MSG_DATA, seq, 0, &data);
                                let mut st = Vec::new();
                                put_plain_attr_u32(&mut st, ATTR_STATUS, 0);
                                self.write_ubus_msg(UBUS_MSG_STATUS, seq, 0, &st);
                            }
                            UBUS_MSG_SUBSCRIBE => {
                                let sub_id = attrs
                                    .get(&ATTR_OBJ_ID)
                                    .filter(|raw| raw.len() >= 4)
                                    .map(|raw| u32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]]))
                                    .unwrap_or(0);
                                let target_id = attrs
                                    .get(&ATTR_TARGET)
                                    .filter(|raw| raw.len() >= 4)
                                    .map(|raw| u32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]]))
                                    .unwrap_or(FABRIC_OBJ_ID);
                                if sub_id != 0 {
                                    subs.insert(target_id, sub_id);
                                }
                                let mut st = Vec::new();
                                put_plain_attr_u32(&mut st, ATTR_STATUS, 0);
                                self.write_ubus_msg(UBUS_MSG_STATUS, seq, 0, &st);

                                let pending = std::mem::take(&mut queued_notes);
                                for (obj, method, data) in pending {
                                    let tid = target_id_for(&obj);
                                    if let Some(&sid) = subs.get(&tid) {
                                        send_note(&self, &mut note_seq, tid, sid, &method, &data);
                                    } else {
                                        queued_notes.push_back((obj, method, data));
                                    }
                                }
                            }
                            UBUS_MSG_INVOKE => {
                                let obj_id = attrs
                                    .get(&ATTR_OBJ_ID)
                                    .filter(|raw| raw.len() >= 4)
                                    .map(|raw| u32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]]))
                                    .unwrap_or(SAFETY_OBJ_ID);
                                let obj_name = match obj_id {
                                    DEVICE_OBJ_ID => "headwire.device",
                                    TAILSCALE_OBJ_ID => "headwire.tailscale",
                                    FABRIC_OBJ_ID => "headwire.fabric",
                                    BACKHAUL_OBJ_ID => "headwire.backhaul",
                                    UPGRADE_OBJ_ID => "headwire.upgrade",
                                    _ => "headwire.safety",
                                };
                                let method = attrs
                                    .get(&ATTR_METHOD)
                                    .and_then(|raw| raw.strip_suffix(&[0]))
                                    .map(|b| String::from_utf8_lossy(b).into_owned())
                                    .unwrap_or_default();
                                let args = attrs
                                    .get(&ATTR_DATA)
                                    .and_then(|raw| ubus::decode_msg(raw).ok());

                                let (reply, status, drop_conn) =
                                    handler(obj_name, &method, args.as_ref());
                                if drop_conn {
                                    self.close();
                                    return;
                                }
                                if let Some(reply_map) = reply {
                                    if let Ok(enc) = ubus::encode_msg(&reply_map) {
                                        let mut resp = Vec::new();
                                        put_plain_attr(&mut resp, ATTR_DATA, &enc);
                                        self.write_ubus_msg(UBUS_MSG_DATA, seq, obj_id, &resp);
                                    }
                                }
                                let mut st = Vec::new();
                                put_plain_attr_u32(&mut st, ATTR_STATUS, status as u32);
                                self.write_ubus_msg(UBUS_MSG_STATUS, seq, obj_id, &st);
                            }
                            _ => {}
                        }
                    }
                    Some((obj, method, data)) = notify_rx.recv() => {
                        let tid = target_id_for(&obj);
                        if let Some(&sid) = subs.get(&tid) {
                            send_note(&self, &mut note_seq, tid, sid, &method, &data);
                        } else {
                            queued_notes.push_back((obj, method, data));
                        }
                    }
                }
            }
        }
    }

    #[tokio::test]
    async fn test_telemetry_collection_subscriptions_and_prometheus() {
        const SITE_ID: &str = "tel-site";
        let dir = TempDir::new().unwrap();
        let ctrl = Arc::new(
            Controller::open(Config {
                state_dir: dir.path().to_path_buf(),
                site_id: SITE_ID.to_string(),
                device: None,
                device_for: None,
                disable_discovery: true,
                cluster: None,
            })
            .await
            .unwrap(),
        );

        let key_a = gateway::generate_keypair();
        let key_b = gateway::generate_keypair();
        let pa = ctrl
            .registry
            .report_pending(&key_a.public, "self", "lan1")
            .unwrap()
            .unwrap();
        let pb = ctrl
            .registry
            .report_pending(&key_b.public, "self", "lan1")
            .unwrap()
            .unwrap();
        ctrl.registry.approve(&pa.wire_id, "tester").unwrap();
        ctrl.registry.approve(&pb.wire_id, "tester").unwrap();

        let it = intent::Intent {
            site: intent::Site {
                site_id: SITE_ID.to_string(),
                name: "Telemetry".to_string(),
                domain: "lan".to_string(),
                country: "US".to_string(),
                mgmt_vlan: 4094,
                meshing: true,
                ..Default::default()
            },
            wires: vec![
                intent::Wire {
                    wire_id: pa.wire_id.clone(),
                    pubkey: hex::encode(key_a.public),
                    name: "ap-a".to_string(),
                    ..Default::default()
                },
                intent::Wire {
                    wire_id: pb.wire_id.clone(),
                    pubkey: hex::encode(key_b.public),
                    name: "ap-b".to_string(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let gen1 = ctrl.intent.propose(&it, "tester", "initial").unwrap();
        let gen2 = ctrl.intent.propose(&it, "tester", "second").unwrap();
        assert!(gen2 > gen1);

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let gw = Arc::clone(&ctrl.gateway);
        tokio::spawn(async move {
            let _ = gw.serve(listener, shutdown_rx).await;
        });

        let (note_tx, note_rx) = mpsc::channel::<(String, String, Map<String, Value>)>(16);
        let parent_id_hex = pb.wire_id.clone();
        let mw_a = MockWire::dial(addr, &key_a, &ctrl.static_key.public, SITE_ID).await;
        let mw_a_close = mw_a.close_tx.clone();
        tokio::spawn(async move {
            mw_a.serve_mock_ubus_full(note_rx, move |obj, method, _args| match (obj, method) {
                ("headwire.device", "info") => {
                    let mut m = Map::new();
                    m.insert("board".to_string(), json!("mock-ap"));
                    m.insert("ports".to_string(), json!([]));
                    m.insert("radios".to_string(), json!([]));
                    m.insert("firmware_version".to_string(), json!("25.12.5"));
                    (Some(m), 0, false)
                }
                ("headwire.device", "telemetry") => {
                    let mut m = Map::new();
                    m.insert("memtotal_kb".to_string(), json!(262_144));
                    m.insert("memavailable_kb".to_string(), json!(4_096));
                    m.insert("oom_kill_count".to_string(), json!(2));
                    m.insert(
                        "oom_kills".to_string(),
                        json!([{ "process": "hostapd", "count": 2 }]),
                    );
                    m.insert("rstp_tc_count".to_string(), json!(3));
                    m.insert("config_generation".to_string(), json!(gen1));
                    m.insert("config_drifted".to_string(), json!(false));
                    m.insert("drifted_files".to_string(), json!([]));
                    m.insert("rollback_count".to_string(), json!(1));
                    m.insert("last_rollback_reason".to_string(), json!("confirm_timeout"));
                    m.insert("firmware_version".to_string(), json!("25.12.5"));
                    (Some(m), 0, false)
                }
                ("headwire.fabric", "status") => {
                    let mut m = Map::new();
                    m.insert("gateway_eligible".to_string(), json!(true));
                    m.insert("parent_eligible".to_string(), json!(true));
                    m.insert("degraded".to_string(), json!(false));
                    m.insert("uplink_state".to_string(), json!("wireless"));
                    m.insert("path_cost".to_string(), json!(150));
                    m.insert("parent_id".to_string(), json!(parent_id_hex));
                    m.insert("hop_count".to_string(), json!(2));
                    m.insert("downstream_count".to_string(), json!(1));
                    (Some(m), 0, false)
                }
                ("headwire.backhaul", "status") => {
                    let mut m = Map::new();
                    m.insert(
                        "incumbent_parent".to_string(),
                        json!({ "wire_id": parent_id_hex, "phy_rate_mbps": 100 }),
                    );
                    (Some(m), 0, false)
                }
                ("headwire.safety", "status") => {
                    let mut m = Map::new();
                    m.insert("generation".to_string(), json!(gen2));
                    m.insert("confirm_pending".to_string(), json!(false));
                    (Some(m), 0, false)
                }
                _ => (None, 0, false),
            })
            .await;
        });

        tokio::time::timeout(Duration::from_secs(5), async {
            while ctrl.connected_wires().is_empty() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("wire A did not connect");

        // Push fabric alerts (wired_to_wireless, rogue_dhcp, generic), safety rollback, and 3 reparents.
        let mut a1 = Map::new();
        a1.insert(
            "message".to_string(),
            json!("wired_to_wireless: failed over to parent deadbeef"),
        );
        note_tx
            .send(("headwire.fabric".into(), "alert".into(), a1))
            .await
            .unwrap();

        let mut a2 = Map::new();
        a2.insert(
            "message".to_string(),
            json!("rogue DHCP: non-root peer abcdef advertising serving_dhcp on lan1"),
        );
        note_tx
            .send(("headwire.fabric".into(), "alert".into(), a2))
            .await
            .unwrap();

        let mut a3 = Map::new();
        a3.insert("message".to_string(), json!("handshake timeout on lan2"));
        note_tx
            .send(("headwire.fabric".into(), "alert".into(), a3))
            .await
            .unwrap();

        let mut rb = Map::new();
        rb.insert("count".to_string(), json!(2));
        rb.insert("reason".to_string(), json!("confirm_timeout"));
        note_tx
            .send(("headwire.safety".into(), "rollback".into(), rb))
            .await
            .unwrap();

        for i in 0..3 {
            let mut pc = Map::new();
            pc.insert("old_parent".to_string(), json!(format!("p{i}")));
            pc.insert("new_parent".to_string(), json!(format!("p{}", i + 1)));
            note_tx
                .send(("headwire.backhaul".into(), "parent_change".into(), pc))
                .await
                .unwrap();
        }

        // Wait until all 5 notification-driven alerts are persisted.
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let alerts = ctrl.telemetry.alerts(false, 100).unwrap();
                let has_w2w = alerts.iter().any(|a| {
                    a.kind == "wired_to_wireless" && a.severity == telemetry::AlertSeverity::Error
                });
                let has_rogue = alerts.iter().any(|a| {
                    a.kind == "rogue_dhcp" && a.severity == telemetry::AlertSeverity::Critical
                });
                let has_generic = alerts.iter().any(|a| {
                    a.kind == "fabric_alert" && a.severity == telemetry::AlertSeverity::Warning
                });
                let has_rb = alerts.iter().any(|a| {
                    a.kind == "watchdog_rollback"
                        && a.severity == telemetry::AlertSeverity::Critical
                });
                let has_reparent = alerts.iter().any(|a| {
                    a.kind == "high_reparent_rate"
                        && a.severity == telemetry::AlertSeverity::Warning
                });
                if has_w2w && has_rogue && has_generic && has_rb && has_reparent {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("expected subscription alerts were not persisted");

        // Collect fleet telemetry (WIRE A connected, WIRE B disconnected).
        let snaps = ctrl.collect_telemetry().await.unwrap();
        assert_eq!(snaps.len(), 2);
        let sa = snaps.iter().find(|s| s.wire_id == pa.wire_id).unwrap();
        let sb = snaps.iter().find(|s| s.wire_id == pb.wire_id).unwrap();
        assert!(sa.connected);
        assert_eq!(sa.memavailable_kb, Some(4_096));
        assert_eq!(sa.oom_kill_count, 2);
        assert_eq!(sa.backhaul_phy_rate_mbps, Some(100));
        assert_eq!(sa.hop_count, Some(2));
        assert_eq!(sa.reparent_count_10m, 3);
        assert_eq!(sa.expected_generation, Some(gen2));
        assert!(sa.config_drifted);
        assert!(!sb.connected);

        let prom = ctrl.prometheus_metrics().unwrap();
        assert!(prom.contains(&format!(
            "headwire_mem_available_bytes{{wire_id=\"{}\"}} 4194304",
            pa.wire_id
        )));
        assert!(prom.contains(&format!(
            "headwire_backhaul_phy_rate_mbps{{wire_id=\"{}\"}} 100",
            pa.wire_id
        )));
        assert!(prom.contains(&format!(
            "headwire_config_drifted{{wire_id=\"{}\"}} 1",
            pa.wire_id
        )));
        assert!(prom.contains(&format!(
            "headwire_alerts_active{{wire_id=\"{}\",severity=\"critical\",kind=\"watchdog_rollback\"}}",
            pa.wire_id
        )));
        assert!(prom.contains(&format!(
            "headwire_alerts_active{{wire_id=\"{}\",severity=\"critical\",kind=\"rogue_dhcp\"}}",
            pa.wire_id
        )));

        let _ = mw_a_close.send(true);
        let _ = shutdown_tx.send(true);
        ctrl.close();
    }

    #[tokio::test]
    async fn test_upgrade_wire_ops_chunking_reboot_drop_and_conflict() {
        use sha2::{Digest, Sha256};

        const SITE_ID: &str = "upg-site";
        let dir = TempDir::new().unwrap();
        let ctrl = Arc::new(
            Controller::open(Config {
                state_dir: dir.path().to_path_buf(),
                site_id: SITE_ID.to_string(),
                device: None,
                device_for: None,
                disable_discovery: true,
                cluster: None,
            })
            .await
            .unwrap(),
        );

        let (sk, pub_pem) = headwire_proto::cosign::generate_test_cosign_keypair();
        let img_bytes = vec![0x42u8; upgrade::STAGE_CHUNK_BYTES + 1234];
        let img_path = dir.path().join("fw.bin");
        std::fs::write(&img_path, &img_bytes).unwrap();
        let sha = hex::encode(Sha256::digest(&img_bytes));
        let bundle = headwire_proto::cosign::sign_cosign_bundle(&sk, &img_bytes).unwrap();
        let bundle_path = dir.path().join("fw.bin.sigstore.json");
        std::fs::write(&bundle_path, bundle.as_bytes()).unwrap();

        let dev_key = gateway::generate_keypair();
        let p = ctrl
            .registry
            .report_pending(&dev_key.public, "self", "lan1")
            .unwrap()
            .unwrap();
        ctrl.registry.approve(&p.wire_id, "tester").unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let gw = Arc::clone(&ctrl.gateway);
        tokio::spawn(async move {
            let _ = gw.serve(listener, shutdown_rx).await;
        });

        let received = Arc::new(StdMutex::new(Vec::<u8>::new()));
        let recv_cb = Arc::clone(&received);
        let chunks = Arc::new(StdMutex::new(0usize));
        let chunks_cb = Arc::clone(&chunks);
        let flash_args_seen = Arc::new(StdMutex::new(None::<Map<String, Value>>));
        let flash_cb = Arc::clone(&flash_args_seen);

        let (_note_tx, note_rx) = mpsc::channel::<(String, String, Map<String, Value>)>(4);
        let mw = MockWire::dial(addr, &dev_key, &ctrl.static_key.public, SITE_ID).await;
        let mw_close = mw.close_tx.clone();
        tokio::spawn(async move {
            mw.serve_mock_ubus_full(note_rx, move |obj, method, args| match (obj, method) {
                ("headwire.device", "info") => {
                    let mut m = Map::new();
                    m.insert("board".to_string(), json!("mock-gw"));
                    m.insert("ports".to_string(), json!([]));
                    m.insert("radios".to_string(), json!([]));
                    m.insert("target".to_string(), json!("mediatek/filogic"));
                    m.insert("profile".to_string(), json!("glinet_gl-mt3000"));
                    m.insert("firmware_version".to_string(), json!("25.12.5"));
                    (Some(m), 0, false)
                }
                ("headwire.safety", "status") => {
                    let mut m = Map::new();
                    m.insert("confirm_pending".to_string(), json!(false));
                    (Some(m), 0, false)
                }
                ("headwire.fabric", "status") => {
                    let mut m = Map::new();
                    m.insert("is_root".to_string(), json!(true));
                    m.insert("path_cost".to_string(), json!(0));
                    m.insert("hop_count".to_string(), json!(0));
                    (Some(m), 0, false)
                }
                ("headwire.upgrade", "stage_begin") => (Some(Map::new()), 0, false),
                ("headwire.upgrade", "stage_chunk") => {
                    *chunks_cb.lock().unwrap() += 1;
                    if let Some(b64) = args.and_then(|a| a.get("data_b64")).and_then(Value::as_str)
                    {
                        let data = base64::engine::general_purpose::STANDARD
                            .decode(b64)
                            .unwrap();
                        recv_cb.lock().unwrap().extend_from_slice(&data);
                    }
                    (Some(Map::new()), 0, false)
                }
                ("headwire.upgrade", "stage_finish") => {
                    let mut m = Map::new();
                    m.insert("path".to_string(), json!("/tmp/headwire-upgrade.bin"));
                    (Some(m), 0, false)
                }
                ("headwire.upgrade", "flash") => {
                    if let Some(a) = args {
                        *flash_cb.lock().unwrap() = Some(a.clone());
                    }
                    // Simulate reboot drop during sysupgrade flash -> must be treated as Ok.
                    (None, 0, true)
                }
                _ => (None, 0, false),
            })
            .await;
        });

        tokio::time::timeout(Duration::from_secs(5), async {
            while ctrl.connected_wires().is_empty() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("wire did not connect");

        // Verify check_wire_health returns connected + version + finite uplink.
        let h = upgrade::UpgradeWireOps::check_wire_health(&ctrl.inner, &p.wire_id)
            .await
            .unwrap();
        assert!(h.connected);
        assert!(h.session_seq >= 1);
        assert_eq!(h.firmware_version.as_deref(), Some("25.12.5"));
        assert!(h.uplink_finite);
        assert!(!h.confirm_pending);

        // Verify chunked streaming and reboot-drop tolerance on flash.
        upgrade::UpgradeWireOps::stage_and_flash(
            &ctrl.inner,
            &p.wire_id,
            &img_path,
            &sha,
            bundle.as_bytes(),
        )
        .await
        .expect("flash drop should be treated as expected reboot");
        assert_eq!(*chunks.lock().unwrap(), 2);
        assert_eq!(*received.lock().unwrap(), img_bytes);
        let fa = flash_args_seen.lock().unwrap().clone().unwrap();
        assert_eq!(fa["path"], "/tmp/headwire-upgrade.bin");
        assert_eq!(fa["sha256"], sha);
        assert_eq!(fa["keep_config"], true);

        // Wait until the reboot-dropped session is cleaned up before reconnecting.
        tokio::time::timeout(Duration::from_secs(5), async {
            while !ctrl.connected_wires().is_empty() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("dropped wire session was not cleaned up");

        // Reconnect with STATUS_NOT_SUPPORTED on flash -> must propagate error and halt run.
        let (_note_tx2, note_rx2) = mpsc::channel::<(String, String, Map<String, Value>)>(4);
        let mw2 = MockWire::dial(addr, &dev_key, &ctrl.static_key.public, SITE_ID).await;
        let mw2_close = mw2.close_tx.clone();
        tokio::spawn(async move {
            mw2.serve_mock_ubus_full(note_rx2, move |obj, method, _args| match (obj, method) {
                ("headwire.device", "info") => {
                    let mut m = Map::new();
                    m.insert("board".to_string(), json!("mock-gw"));
                    m.insert("ports".to_string(), json!([]));
                    m.insert("radios".to_string(), json!([]));
                    m.insert("firmware_version".to_string(), json!("25.12.5"));
                    (Some(m), 0, false)
                }
                ("headwire.fabric", "status") => {
                    let mut m = Map::new();
                    m.insert("is_root".to_string(), json!(true));
                    m.insert("path_cost".to_string(), json!(0));
                    m.insert("hop_count".to_string(), json!(0));
                    (Some(m), 0, false)
                }
                ("headwire.upgrade", "stage_begin") | ("headwire.upgrade", "stage_chunk") => {
                    (Some(Map::new()), 0, false)
                }
                ("headwire.upgrade", "stage_finish") => {
                    let mut m = Map::new();
                    m.insert("path".to_string(), json!("/tmp/headwire-upgrade.bin"));
                    (Some(m), 0, false)
                }
                ("headwire.upgrade", "flash") => (None, ubus::STATUS_NOT_SUPPORTED, false),
                _ => (None, 0, false),
            })
            .await;
        });

        tokio::time::timeout(Duration::from_secs(5), async {
            while ctrl.connected_wires().is_empty() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("wire did not reconnect");

        let mut local_images = BTreeMap::new();
        local_images.insert(
            "default".to_string(),
            upgrade::LocalUpgradeImage {
                path: img_path,
                sha256: sha,
                bundle_path,
            },
        );
        let started = ctrl
            .start_upgrade(upgrade::UpgradeRequest {
                target_release: "25.12.6".to_string(),
                asu_url: None,
                packages: vec![],
                cosign_pub_pem: Some(pub_pem),
                health_gate_secs: Some(0),
                reconnect_timeout_secs: Some(2),
                local_images,
                local_wire_id: None,
            })
            .await
            .unwrap();
        assert_eq!(started.state, "pending");

        // Wait for the explicit STATUS_NOT_SUPPORTED failure to halt the run.
        let finished = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Some(run) = ctrl.upgrade_run(&started.run_id).unwrap() {
                    if run.state == "halted" {
                        return run;
                    }
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("upgrade run did not halt on STATUS_NOT_SUPPORTED");
        assert!(finished
            .error
            .as_deref()
            .unwrap_or("")
            .contains("flash failed"));

        // Ensure abort_upgrade returns false once inactive.
        assert!(!ctrl.abort_upgrade(&started.run_id).unwrap());

        let _ = mw_close.send(true);
        let _ = mw2_close.send(true);
        let _ = shutdown_tx.send(true);
        ctrl.close();
    }

    async fn alloc_free_addr() -> String {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        l.local_addr().unwrap().to_string()
    }

    struct ClusteredTestCtrl {
        _dir: TempDir,
        ctrl: Arc<Controller>,
        gw_addr: SocketAddr,
        raft_addr: String,
        shutdown_tx: watch::Sender<bool>,
        serve_task: JoinHandle<Result<()>>,
    }

    async fn spawn_clustered_ctrl(
        node_id: u64,
        site_id: &str,
        bootstrap: bool,
    ) -> ClusteredTestCtrl {
        let dir = TempDir::new().unwrap();
        let gw_addr_str = alloc_free_addr().await;
        let gw_addr: SocketAddr = gw_addr_str.parse().unwrap();
        let raft_addr = alloc_free_addr().await;
        let http_addr = alloc_free_addr().await;

        let ctrl = Arc::new(
            Controller::open(Config {
                state_dir: dir.path().to_path_buf(),
                site_id: site_id.to_string(),
                device: None,
                device_for: None,
                disable_discovery: true,
                cluster: Some(raft::ClusterConfig {
                    node_id,
                    site_id: site_id.to_string(),
                    state_dir: dir.path().to_path_buf(),
                    raft_listen: raft_addr.clone(),
                    raft_advertise: raft_addr.clone(),
                    http_advertise: http_addr,
                    mgmt_advertise: gw_addr_str.clone(),
                    head_pubkey: [0u8; 32],
                    bootstrap,
                }),
            })
            .await
            .expect("open clustered controller"),
        );

        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let serve_ctrl = Arc::clone(&ctrl);
        let serve_task =
            tokio::spawn(async move { serve_ctrl.serve(&gw_addr_str, shutdown_rx).await });

        ClusteredTestCtrl {
            _dir: dir,
            ctrl,
            gw_addr,
            raft_addr,
            shutdown_tx,
            serve_task,
        }
    }

    async fn stop_clustered_ctrl(n: ClusteredTestCtrl) {
        let _ = n.shutdown_tx.send(true);
        n.ctrl.close();
        let _ = tokio::time::timeout(Duration::from_secs(5), n.serve_task).await;
    }

    fn node_meta(n: &ClusteredTestCtrl) -> raft::HeadNodeMeta {
        raft::HeadNodeMeta {
            raft_addr: n.raft_addr.clone(),
            http_addr: String::new(),
            mgmt_endpoint: n.gw_addr.to_string(),
            pubkey_hex: hex::encode(n.ctrl.static_key.public),
        }
    }

    #[derive(Default)]
    struct WireCallLog {
        heads_blobs: Vec<Vec<u8>>,
        wires_blobs: Vec<Vec<u8>>,
        deny_macs_calls: usize,
        applied_gens: Vec<i64>,
        confirmed_gens: Vec<i64>,
    }

    fn spawn_recorded_wire(
        mw: MockWire,
        notify_rx: mpsc::Receiver<(String, String, Map<String, Value>)>,
    ) -> Arc<StdMutex<WireCallLog>> {
        let log = Arc::new(StdMutex::new(WireCallLog::default()));
        let log_cb = Arc::clone(&log);
        let mut running_gen = 0i64;
        let mut confirm_pending = false;
        tokio::spawn(async move {
            mw.serve_mock_ubus_full(notify_rx, move |obj, method, args| match (obj, method) {
                ("headwire.device", "info") => {
                    let mut m = Map::new();
                    m.insert("board".to_string(), json!("mock-ap"));
                    m.insert("ports".to_string(), json!([]));
                    m.insert("radios".to_string(), json!([]));
                    (Some(m), 0, false)
                }
                ("headwire.device", "update_heads") => {
                    if let Some(b64) = args.and_then(|a| a.get("blob_b64")).and_then(Value::as_str)
                    {
                        if let Ok(raw) = base64::engine::general_purpose::STANDARD.decode(b64) {
                            log_cb.lock().unwrap().heads_blobs.push(raw);
                        }
                    }
                    let mut m = Map::new();
                    m.insert("updated".to_string(), json!(true));
                    (Some(m), 0, false)
                }
                ("headwire.fabric", "update_wires") => {
                    if let Some(b64) = args.and_then(|a| a.get("blob_b64")).and_then(Value::as_str)
                    {
                        if let Ok(raw) = base64::engine::general_purpose::STANDARD.decode(b64) {
                            log_cb.lock().unwrap().wires_blobs.push(raw);
                        }
                    }
                    (Some(Map::new()), 0, false)
                }
                ("headwire.fabric", "pending") => {
                    let mut m = Map::new();
                    m.insert("pending".to_string(), json!([]));
                    (Some(m), 0, false)
                }
                ("headwire.backhaul", "set_deny_macs") => {
                    log_cb.lock().unwrap().deny_macs_calls += 1;
                    (Some(Map::new()), 0, false)
                }
                ("headwire.safety", "status") => {
                    let mut m = Map::new();
                    m.insert("generation".to_string(), json!(running_gen));
                    m.insert("confirm_pending".to_string(), json!(confirm_pending));
                    (Some(m), 0, false)
                }
                ("headwire.safety", "apply") => {
                    if let Some(b64) = args
                        .and_then(|a| a.get("tarball_b64"))
                        .and_then(Value::as_str)
                    {
                        if let Ok(raw) = base64::engine::general_purpose::STANDARD.decode(b64) {
                            if let Ok(m) = read_manifest_from_tarball(&raw) {
                                running_gen = m.generation;
                                log_cb.lock().unwrap().applied_gens.push(m.generation);
                            }
                        }
                    }
                    confirm_pending = true;
                    (Some(Map::new()), 0, false)
                }
                ("headwire.safety", "confirm") => {
                    confirm_pending = false;
                    log_cb.lock().unwrap().confirmed_gens.push(running_gen);
                    (Some(Map::new()), 0, false)
                }
                _ => (None, 0, false),
            })
            .await;
        });
        log
    }

    async fn wait_for_ctrl_leader(nodes: &[&ClusteredTestCtrl], exclude: Option<u64>) -> u64 {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(6);
        loop {
            for n in nodes {
                let st = n.ctrl.cluster().unwrap().status();
                if let Some(lid) = st.leader_id {
                    if exclude != Some(lid)
                        && nodes.iter().any(|c| {
                            c.ctrl.cluster().unwrap().status().node_id == lid && c.ctrl.is_leader()
                        })
                    {
                        return lid;
                    }
                }
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "timed out waiting for controller leader (exclude={exclude:?})"
            );
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
    }

    #[tokio::test]
    async fn test_cluster_leader_gating_heads_push_forwarding_and_step_down() {
        const SITE_ID: &str = "ctrl-cluster-site";
        let site8 = registry::site_id8(SITE_ID);

        let n1 = spawn_clustered_ctrl(1, SITE_ID, true).await;
        let n2 = spawn_clustered_ctrl(2, SITE_ID, false).await;
        let n3 = spawn_clustered_ctrl(3, SITE_ID, false).await;

        assert_eq!(wait_for_ctrl_leader(&[&n1, &n2, &n3], None).await, 1);
        let seed_verify = n1.ctrl.registry.verify_key();

        let st2 = n1
            .ctrl
            .cluster_add_member(2, node_meta(&n2), "op")
            .await
            .unwrap();
        assert!(st2.learners.contains(&2));
        let st3 = n1
            .ctrl
            .cluster_add_member(3, node_meta(&n3), "op")
            .await
            .unwrap();
        assert!(st3.learners.contains(&3));

        let promoted = n1.ctrl.cluster_promote_voters(vec![1, 2, 3]).await.unwrap();
        assert_eq!(promoted.voters, vec![1, 2, 3]);

        // Enroll 3 WIREs through the cluster (one connected to each HEAD).
        let key_leader = gateway::generate_keypair();
        let key_f2 = gateway::generate_keypair();
        let key_f3 = gateway::generate_keypair();
        for k in [&key_leader, &key_f2, &key_f3] {
            n2.ctrl
                .cluster()
                .unwrap()
                .submit(raft::ClusterCommand::ReportPendingWire {
                    pubkey: k.public,
                    reported_by: "seed".to_string(),
                    observed_port: "lan1".to_string(),
                })
                .await
                .unwrap();
            let wid = hex::encode(registry::wire_id(&k.public));
            n3.ctrl.approve_wire(&wid, "op").await.unwrap();
        }
        let wid_leader = hex::encode(registry::wire_id(&key_leader.public));
        let wid_f2 = hex::encode(registry::wire_id(&key_f2.public));
        let wid_f3 = hex::encode(registry::wire_id(&key_f3.public));

        let target_idx = n1
            .ctrl
            .cluster()
            .unwrap()
            .status()
            .last_applied
            .unwrap_or(0);
        for n in [&n1, &n2, &n3] {
            tokio::time::timeout(Duration::from_secs(5), async {
                while n.ctrl.cluster().unwrap().status().last_applied.unwrap_or(0) < target_idx {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .expect("cluster did not converge");
        }

        // Connect one mock WIRE to each HEAD.
        let (tx1, rx1) = mpsc::channel(8);
        let mw1 =
            MockWire::dial(n1.gw_addr, &key_leader, &n1.ctrl.static_key.public, SITE_ID).await;
        let mw1_close = mw1.close_tx.clone();
        let log1 = spawn_recorded_wire(mw1, rx1);

        let (tx2, rx2) = mpsc::channel(8);
        let mw2 = MockWire::dial(n2.gw_addr, &key_f2, &n2.ctrl.static_key.public, SITE_ID).await;
        let mw2_close = mw2.close_tx.clone();
        let log2 = spawn_recorded_wire(mw2, rx2);

        let (_tx3, rx3) = mpsc::channel(8);
        let mw3 = MockWire::dial(n3.gw_addr, &key_f3, &n3.ctrl.static_key.public, SITE_ID).await;
        let mw3_close = mw3.close_tx.clone();
        let log3 = spawn_recorded_wire(mw3, rx3);

        // Wait until leader n1 pushes heads.signed and wires.signed on connect.
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let ready = {
                    let l = log1.lock().unwrap();
                    !l.heads_blobs.is_empty() && !l.wires_blobs.is_empty()
                };
                if ready {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("leader did not push signed lists on connect");

        {
            let l1 = log1.lock().unwrap();
            let (heads, ver) =
                registry::verify_heads(&l1.heads_blobs[0], &seed_verify, site8, 0).unwrap();
            assert_eq!(heads.len(), 3);
            assert!(ver >= 3);
        }

        // Give followers a moment and verify they kept sessions open and pushed NOTHING.
        tokio::time::sleep(Duration::from_millis(150)).await;
        n2.ctrl.push_heads_to_all().await.unwrap();
        n2.ctrl.push_wires_to_all().await.unwrap();
        n2.ctrl
            .push_deny_macs_to_all(vec!["02:00:00:00:00:01".to_string()])
            .await;
        n2.ctrl.reconcile_all().await;
        assert_eq!(n2.ctrl.connected_wires(), vec![wid_f2.clone()]);
        assert_eq!(n3.ctrl.connected_wires(), vec![wid_f3.clone()]);
        {
            let l2 = log2.lock().unwrap();
            assert!(l2.heads_blobs.is_empty(), "follower pushed heads.signed");
            assert!(l2.wires_blobs.is_empty(), "follower pushed wires.signed");
            assert_eq!(l2.deny_macs_calls, 0, "follower pushed deny_macs");
            assert!(l2.applied_gens.is_empty(), "follower applied intent");
        }

        // Follower forwards pending_wire notification through Raft to the leader.
        let pending_key = gateway::generate_keypair();
        let pending_wid = hex::encode(registry::wire_id(&pending_key.public));
        let mut note_data = Map::new();
        note_data.insert("pubkey".to_string(), json!(hex::encode(pending_key.public)));
        note_data.insert("port".to_string(), json!("eth2"));
        tx2.send((
            "headwire.fabric".to_string(),
            "pending_wire".to_string(),
            note_data,
        ))
        .await
        .unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if n1
                    .ctrl
                    .registry
                    .pending_list()
                    .unwrap()
                    .iter()
                    .any(|p| p.wire_id == pending_wid)
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("follower did not forward pending_wire to leader");

        // Approve pending wire via follower n3; leader n1 must automatically push updated wires.signed.
        let wires_before = log1.lock().unwrap().wires_blobs.len();
        n3.ctrl.approve_wire(&pending_wid, "carol").await.unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            while log1.lock().unwrap().wires_blobs.len() <= wires_before {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("leader did not push wires.signed after follower-forwarded approve");
        assert!(log2.lock().unwrap().wires_blobs.is_empty());

        // Propose intent via follower n2; leader n1 must automatically reconcile wire_leader.
        let mut it = sample_intent(SITE_ID, &wid_leader, &hex::encode(key_leader.public));
        it.wires.push(intent::Wire {
            wire_id: wid_f2.clone(),
            pubkey: hex::encode(key_f2.public),
            name: "ap-2".to_string(),
            ..Default::default()
        });
        it.wires.push(intent::Wire {
            wire_id: wid_f3.clone(),
            pubkey: hex::encode(key_f3.public),
            name: "ap-3".to_string(),
            ..Default::default()
        });
        let gen1 = n2
            .ctrl
            .propose_intent(&it, "alice", "follower write")
            .await
            .unwrap();
        assert_eq!(gen1, 1);

        tokio::time::timeout(Duration::from_secs(5), async {
            while !log1.lock().unwrap().confirmed_gens.contains(&gen1) {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("leader did not reconcile after follower-forwarded propose_intent");
        assert!(log2.lock().unwrap().applied_gens.is_empty());
        assert!(log3.lock().unwrap().applied_gens.is_empty());

        // Step down leader n1; NO active Noise sessions may drop, and the new leader
        // must immediately push signed lists and reconcile its connected WIRE.
        n1.ctrl.cluster_step_down().await.unwrap();
        let new_leader = wait_for_ctrl_leader(&[&n1, &n2, &n3], Some(1)).await;
        assert_eq!(n1.ctrl.connected_wires(), vec![wid_leader.clone()]);
        assert_eq!(n2.ctrl.connected_wires(), vec![wid_f2.clone()]);
        assert_eq!(n3.ctrl.connected_wires(), vec![wid_f3.clone()]);

        let new_log = if new_leader == 2 { &log2 } else { &log3 };
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let ready = {
                    let l = new_log.lock().unwrap();
                    !l.heads_blobs.is_empty()
                        && !l.wires_blobs.is_empty()
                        && l.confirmed_gens.contains(&gen1)
                };
                if ready {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("new leader did not push signed lists and reconcile on transition");

        // Revoking wire_f2 via node 1 must drop its Noise session on node 2 as well.
        n1.ctrl.revoke_wire(&wid_f2, "admin").await.unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            while n2.ctrl.connected_wires().iter().any(|id| id == &wid_f2) {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("follower did not disconnect revoked wire");

        let _ = tx1
            .send((
                "headwire.fabric".to_string(),
                "noop".to_string(),
                Map::new(),
            ))
            .await;
        let _ = mw1_close.send(true);
        let _ = mw2_close.send(true);
        let _ = mw3_close.send(true);
        stop_clustered_ctrl(n1).await;
        stop_clustered_ctrl(n2).await;
        stop_clustered_ctrl(n3).await;
    }

    fn spawn_head_capable_wire(
        mw: MockWire,
        notify_rx: mpsc::Receiver<(String, String, Map<String, Value>)>,
        target: &ClusteredTestCtrl,
        node_id: u64,
    ) -> Arc<StdMutex<WireCallLog>> {
        let log = Arc::new(StdMutex::new(WireCallLog::default()));
        let log_cb = Arc::clone(&log);
        let head_pub = hex::encode(target.ctrl.static_key.public);
        let raft_addr = target.raft_addr.clone();
        let mgmt_addr = target.gw_addr.to_string();
        tokio::spawn(async move {
            mw.serve_mock_ubus_full(notify_rx, move |obj, method, args| match (obj, method) {
                ("headwire.device", "info") => {
                    let mut m = Map::new();
                    m.insert("board".to_string(), json!("mock-head-wire"));
                    m.insert("ports".to_string(), json!([]));
                    m.insert("radios".to_string(), json!([]));
                    m.insert("head_capable".to_string(), json!(true));
                    m.insert("head_node_id".to_string(), json!(node_id));
                    m.insert("head_pubkey".to_string(), json!(head_pub));
                    m.insert("head_raft_addr".to_string(), json!(raft_addr));
                    m.insert("head_mgmt_endpoint".to_string(), json!(mgmt_addr));
                    m.insert("head_http_addr".to_string(), json!(""));
                    (Some(m), 0, false)
                }
                ("headwire.device", "update_heads") => {
                    if let Some(b64) = args.and_then(|a| a.get("blob_b64")).and_then(Value::as_str)
                    {
                        if let Ok(raw) = base64::engine::general_purpose::STANDARD.decode(b64) {
                            log_cb.lock().unwrap().heads_blobs.push(raw);
                        }
                    }
                    let mut m = Map::new();
                    m.insert("updated".to_string(), json!(true));
                    (Some(m), 0, false)
                }
                ("headwire.fabric", "update_wires") => {
                    if let Some(b64) = args.and_then(|a| a.get("blob_b64")).and_then(Value::as_str)
                    {
                        if let Ok(raw) = base64::engine::general_purpose::STANDARD.decode(b64) {
                            log_cb.lock().unwrap().wires_blobs.push(raw);
                        }
                    }
                    (Some(Map::new()), 0, false)
                }
                ("headwire.fabric", "pending") => {
                    let mut m = Map::new();
                    m.insert("pending".to_string(), json!([]));
                    (Some(m), 0, false)
                }
                ("headwire.backhaul", "set_deny_macs") => {
                    log_cb.lock().unwrap().deny_macs_calls += 1;
                    (Some(Map::new()), 0, false)
                }
                _ => (None, 0, false),
            })
            .await;
        });
        log
    }

    #[tokio::test]
    async fn test_auto_ha_assimilates_and_promotes_without_manual_promote() {
        const SITE_ID: &str = "auto-ha-promote-site";
        let site8 = registry::site_id8(SITE_ID);

        let n1 = spawn_clustered_ctrl(1, SITE_ID, true).await;
        let n2 = spawn_clustered_ctrl(2, SITE_ID, false).await;
        let n3 = spawn_clustered_ctrl(3, SITE_ID, false).await;

        assert_eq!(wait_for_ctrl_leader(&[&n1, &n2, &n3], None).await, 1);
        let seed_verify = n1.ctrl.registry.verify_key();

        let status0 = n1.ctrl.cluster_status();
        assert_eq!(status0["auto_ha"]["approved_wires"], json!(0));
        assert_eq!(status0["auto_ha"]["target_voters"], json!(3));
        assert_eq!(status0["auto_ha"]["max_voters"], json!(7));
        assert_eq!(status0["auto_ha"]["caught_up_learners"], json!([]));

        // Unapproved wire must not be assimilated even if head_capable is true.
        let unapproved_key = gateway::generate_keypair();
        let unapproved_wid = hex::encode(registry::wire_id(&unapproved_key.public));
        let unapproved_dev = render::Device {
            head_capable: Some(true),
            head_node_id: Some(99),
            head_pubkey: Some(hex::encode(n2.ctrl.static_key.public)),
            head_raft_addr: Some(n2.raft_addr.clone()),
            head_mgmt_endpoint: Some(n2.gw_addr.to_string()),
            ..Default::default()
        };
        maybe_assimilate_head(&n1.ctrl.inner, &unapproved_wid, &unapproved_dev).await;
        assert!(!n1.ctrl.cluster().unwrap().status().nodes.contains_key(&99));
        assert!(!n1
            .ctrl
            .inner
            .wire_head_nodes
            .lock()
            .unwrap()
            .contains_key(&unapproved_wid));

        // Approve two WIREs (with empty intent — gen 0) and connect them to leader n1.
        let key2 = gateway::generate_keypair();
        let key3 = gateway::generate_keypair();
        for k in [&key2, &key3] {
            n1.ctrl
                .cluster()
                .unwrap()
                .submit(raft::ClusterCommand::ReportPendingWire {
                    pubkey: k.public,
                    reported_by: "seed".to_string(),
                    observed_port: "lan1".to_string(),
                })
                .await
                .unwrap();
            let wid = hex::encode(registry::wire_id(&k.public));
            n1.ctrl.approve_wire(&wid, "op").await.unwrap();
        }
        let status_approved = n1.ctrl.cluster_status();
        assert_eq!(status_approved["auto_ha"]["approved_wires"], json!(2));
        assert_eq!(status_approved["auto_ha"]["target_voters"], json!(3));

        // Connect node 2: assimilated as learner, voters stay [1].
        let (_tx2, rx2) = mpsc::channel(8);
        let mw2 = MockWire::dial(n1.gw_addr, &key2, &n1.ctrl.static_key.public, SITE_ID).await;
        let mw2_close = mw2.close_tx.clone();
        let log2 = spawn_head_capable_wire(mw2, rx2, &n2, 2);

        tokio::time::timeout(Duration::from_secs(6), async {
            loop {
                let st = n1.ctrl.cluster().unwrap().status();
                if st.learners == vec![2] && st.voters == vec![1] {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("node 2 was not assimilated as learner");

        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let ok = log2.lock().unwrap().heads_blobs.iter().any(|blob| {
                    registry::verify_heads(blob, &seed_verify, site8, 0)
                        .is_ok_and(|(entries, _)| entries.len() == 2)
                });
                if ok {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("updated heads.signed with 2 entries was not pushed");

        // Connect node 3: auto-assimilated and auto-promoted to [1, 2, 3].
        let (_tx3, rx3) = mpsc::channel(8);
        let mw3 = MockWire::dial(n1.gw_addr, &key3, &n1.ctrl.static_key.public, SITE_ID).await;
        let mw3_close = mw3.close_tx.clone();
        let _log3 = spawn_head_capable_wire(mw3, rx3, &n3, 3);

        tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                let st = n1.ctrl.cluster().unwrap().status();
                if st.voters == vec![1, 2, 3] && st.learners.is_empty() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
        })
        .await
        .expect("cluster did not auto-promote to [1, 2, 3]");

        let (_, heads_blob) = n1.ctrl.registry.heads_signed().unwrap();
        let (entries, _) = registry::verify_heads(&heads_blob, &seed_verify, site8, 0).unwrap();
        assert_eq!(entries.len(), 3);

        let _ = mw2_close.send(true);
        let _ = mw3_close.send(true);
        stop_clustered_ctrl(n1).await;
        stop_clustered_ctrl(n2).await;
        stop_clustered_ctrl(n3).await;
    }

    #[tokio::test]
    async fn test_auto_ha_preserves_warm_learner_and_replaces_revoked_voter() {
        const SITE_ID: &str = "auto-ha-replace-site";
        let site8 = registry::site_id8(SITE_ID);

        let n1 = spawn_clustered_ctrl(1, SITE_ID, true).await;
        let n2 = spawn_clustered_ctrl(2, SITE_ID, false).await;
        let n3 = spawn_clustered_ctrl(3, SITE_ID, false).await;
        let n4 = spawn_clustered_ctrl(4, SITE_ID, false).await;

        assert_eq!(wait_for_ctrl_leader(&[&n1, &n2, &n3, &n4], None).await, 1);
        let seed_verify = n1.ctrl.registry.verify_key();
        let hid2 = registry::wire_id(&n2.ctrl.static_key.public);
        let hid3 = registry::wire_id(&n3.ctrl.static_key.public);
        let hid4 = registry::wire_id(&n4.ctrl.static_key.public);

        let key2 = gateway::generate_keypair();
        let key3 = gateway::generate_keypair();
        let key4 = gateway::generate_keypair();
        for k in [&key2, &key3, &key4] {
            n1.ctrl
                .cluster()
                .unwrap()
                .submit(raft::ClusterCommand::ReportPendingWire {
                    pubkey: k.public,
                    reported_by: "seed".to_string(),
                    observed_port: "lan1".to_string(),
                })
                .await
                .unwrap();
            let wid = hex::encode(registry::wire_id(&k.public));
            n1.ctrl.approve_wire(&wid, "op").await.unwrap();
        }
        let wid2 = hex::encode(registry::wire_id(&key2.public));
        let wid3 = hex::encode(registry::wire_id(&key3.public));

        // Connect 2 and 3 first so voters deterministically become [1, 2, 3].
        let (_tx2, rx2) = mpsc::channel(8);
        let mw2 = MockWire::dial(n1.gw_addr, &key2, &n1.ctrl.static_key.public, SITE_ID).await;
        let mw2_close = mw2.close_tx.clone();
        let _log2 = spawn_head_capable_wire(mw2, rx2, &n2, 2);

        let (_tx3, rx3) = mpsc::channel(8);
        let mw3 = MockWire::dial(n1.gw_addr, &key3, &n1.ctrl.static_key.public, SITE_ID).await;
        let mw3_close = mw3.close_tx.clone();
        let _log3 = spawn_head_capable_wire(mw3, rx3, &n3, 3);

        tokio::time::timeout(Duration::from_secs(8), async {
            while n1.ctrl.cluster().unwrap().status().voters != vec![1, 2, 3] {
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
        })
        .await
        .expect("cluster did not promote [1, 2, 3]");

        // Connect 4 as a warm learner; it must stay a learner without being evicted.
        let (_tx4, rx4) = mpsc::channel(8);
        let mw4 = MockWire::dial(n1.gw_addr, &key4, &n1.ctrl.static_key.public, SITE_ID).await;
        let mw4_close = mw4.close_tx.clone();
        let log4 = spawn_head_capable_wire(mw4, rx4, &n4, 4);

        tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                let st = n1.ctrl.cluster().unwrap().status();
                let caught_up = n1.ctrl.cluster().unwrap().caught_up_learners();
                if st.voters == vec![1, 2, 3] && st.learners == vec![4] && caught_up == vec![4] {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
        })
        .await
        .expect("node 4 did not become a caught-up warm learner");

        // Confirm promoting [1, 2, 3] directly also preserves warm learner 4.
        let promoted = n1.ctrl.cluster_promote_voters(vec![1, 2, 3]).await.unwrap();
        assert_eq!(promoted.voters, vec![1, 2, 3]);
        assert_eq!(promoted.learners, vec![4]);

        // Revoking voter 2's WIRE must atomically swap in warm learner 4 and remove node 2.
        let heads_before_revoke2 = log4.lock().unwrap().heads_blobs.len();
        n1.ctrl.revoke_wire(&wid2, "admin").await.unwrap();

        let st_after_revoke2 = n1.ctrl.cluster().unwrap().status();
        assert_eq!(st_after_revoke2.voters, vec![1, 3, 4]);
        assert!(st_after_revoke2.learners.is_empty());
        assert!(!st_after_revoke2.nodes.contains_key(&2));

        let (_, heads_blob2) = n1.ctrl.registry.heads_signed().unwrap();
        let (entries2, _) = registry::verify_heads(&heads_blob2, &seed_verify, site8, 0).unwrap();
        assert_eq!(entries2.len(), 3);
        assert!(!entries2.iter().any(|h| h.head_id == hid2));
        assert!(entries2.iter().any(|h| h.head_id == hid3));
        assert!(entries2.iter().any(|h| h.head_id == hid4));

        tokio::time::timeout(Duration::from_secs(5), async {
            while log4.lock().unwrap().heads_blobs.len() <= heads_before_revoke2 {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("updated heads.signed was not pushed after voter replacement");

        // Revoking voter 3's WIRE with no spare caught-up learner steps down 3 -> 1,
        // demoting node 4 to learner while removing only node 3 (via RemoveNodes).
        n1.ctrl.revoke_wire(&wid3, "admin").await.unwrap();

        let st_after_revoke3 = n1.ctrl.cluster().unwrap().status();
        assert_eq!(st_after_revoke3.voters, vec![1]);
        assert_eq!(st_after_revoke3.learners, vec![4]);
        assert!(!st_after_revoke3.nodes.contains_key(&3));

        let (_, heads_blob3) = n1.ctrl.registry.heads_signed().unwrap();
        let (entries3, _) = registry::verify_heads(&heads_blob3, &seed_verify, site8, 0).unwrap();
        assert_eq!(entries3.len(), 2);
        assert!(!entries3.iter().any(|h| h.head_id == hid3));
        assert!(entries3.iter().any(|h| h.head_id == hid4));

        let _ = mw2_close.send(true);
        let _ = mw3_close.send(true);
        let _ = mw4_close.send(true);
        stop_clustered_ctrl(n1).await;
        stop_clustered_ctrl(n2).await;
        stop_clustered_ctrl(n3).await;
        stop_clustered_ctrl(n4).await;
    }
}
