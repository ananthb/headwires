//! Wires together the HEAD's gateway, registry, intent store, renderer,
//! discovery announcer, and ubus reconciliation loop (design §6.2, §6.4, §7).

pub mod bootstrap;
pub mod key;
pub mod tarball;

pub use bootstrap::bootstrap_json;
pub use key::load_or_create_key;
pub use tarball::pack_tarball;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex as StdMutex};

use anyhow::{bail, Context, Result};
use base64::Engine as _;
use serde::Serialize;
use serde_json::{Map, Value};
use tokio::net::TcpListener;
use tokio::sync::{watch, Mutex as AsyncMutex};
use tokio::task::JoinSet;
use tracing::{info, warn};

use crate::{discovery, gateway, intent, registry, render, ubus};

/// Returned when an operation requires a connected WIRE session that is absent.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct NoConnectedWireError(pub String);

/// Returned when initial setup is attempted after an intent generation already exists.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct IntentAlreadyInitializedError(pub String);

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
}

#[derive(Clone)]
enum SessionReady {
    Pending,
    Ready(Arc<ubus::Client>),
    Failed,
}

struct WireSession {
    wire_id: String,
    session: Arc<gateway::Session>,
    feeder: gateway::StreamFeeder,
    ready_rx: watch::Receiver<SessionReady>,
    reconcile_mu: AsyncMutex<()>,
}

struct ControllerInner {
    intent: Arc<intent::Store>,
    device: Option<render::Device>,
    device_for: Option<DeviceLookup>,
    discovered_devices: StdMutex<HashMap<String, render::Device>>,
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
}

/// The running HEAD: terminates WIRE Noise sessions, speaks ubus over each
/// session's data stream, and reconciles each WIRE to the current intent
/// generation with the §6.4 apply/confirm safety flow.
pub struct Controller {
    pub site_id: String,
    pub static_key: gateway::Keypair,
    pub registry: Arc<registry::Registry>,
    pub intent: Arc<intent::Store>,
    pub gateway: Arc<gateway::Server>,

    inner: Arc<ControllerInner>,
}

impl Controller {
    /// Opens or initializes the controller's state directory (`head.key`,
    /// `registry.db` + `signing.key`, `intent.db`) and returns a ready
    /// [`Controller`].
    pub fn open(cfg: Config) -> Result<Self> {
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

        let inner = Arc::new(ControllerInner {
            intent: Arc::clone(&store),
            device: cfg.device,
            device_for: cfg.device_for,
            discovered_devices: StdMutex::new(HashMap::new()),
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
            gateway: gw,
            inner,
        })
    }

    /// Closes all active gateway sessions.
    pub fn close(&self) {
        self.gateway.close_all();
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

    async fn wait_wire_client(
        &self,
        wire_id: Option<&str>,
    ) -> Result<(Arc<WireSession>, Arc<ubus::Client>)> {
        let ws = {
            let tables = self.inner.sessions.lock().unwrap();
            match wire_id.filter(|s| !s.is_empty()) {
                Some(id) => {
                    tables.by_wire.get(id).cloned().ok_or_else(|| {
                        NoConnectedWireError(format!("wire {id} is not connected"))
                    })?
                }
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
            .intent
            .propose(
                &it,
                "local-ui",
                &format!("wifi_sta {} -> {}", uplink_name, req.ssid),
            )
            .context("propose wifi_sta intent")?;
        self.reconcile_all().await;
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
            .intent
            .propose(
                &it,
                "local-ui",
                &format!("captive_portal {} = {}", name, enabled),
            )
            .context("propose captive_portal intent")?;
        self.reconcile_all().await;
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
            .intent
            .propose(&it, "local-ui", "initial setup")
            .context("propose initial setup intent")?;
        self.reconcile_all().await;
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
            .intent
            .propose(&it, "local-ui", comment)
            .context("propose tailscale intent")?;
        self.reconcile_all().await;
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
            .intent
            .propose(&it, "local-ui", &comment)
            .context("propose cellular intent")?;
        self.reconcile_all().await;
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

        self.gateway.serve(listener, shutdown).await
    }

    /// Reconciles all currently connected WIREs against the current intent
    /// generation.
    pub async fn reconcile_all(&self) {
        let list: Vec<Arc<WireSession>> = {
            let tables = self.inner.sessions.lock().unwrap();
            tables.by_wire.values().cloned().collect()
        };

        let mut join_set = JoinSet::new();
        for ws in list {
            let inner = Arc::clone(&self.inner);
            join_set.spawn(async move {
                let mut rx = ws.ready_rx.clone();
                let client = loop {
                    let state = rx.borrow().clone();
                    match state {
                        SessionReady::Pending => {
                            tokio::select! {
                                biased;
                                _ = ws.session.wait_closed() => return,
                                res = rx.changed() => {
                                    if res.is_err() {
                                        return;
                                    }
                                }
                            }
                        }
                        SessionReady::Ready(cl) => break cl,
                        SessionReady::Failed => return,
                    }
                };

                if let Err(err) = reconcile(&inner, &ws, &client).await {
                    warn!(wire_id = %ws.wire_id, %err, "reconcile failed");
                }
            });
        }

        while join_set.join_next().await.is_some() {}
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

    let ws = Arc::new(WireSession {
        wire_id: sess.wire_id.clone(),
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

    if let Err(err) = reconcile(&inner, &ws, &client).await {
        warn!(wire_id = %ws.wire_id, %err, "initial reconcile failed");
    }

    ws.session.wait_closed().await;
    client.close();
    cleanup_session(&inner, &ws);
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
    inner: &ControllerInner,
    wire_id: &str,
    client: &ubus::Client,
) -> Result<render::Device> {
    if let Some(dev) = inner.cached_device_for_wire(wire_id) {
        return Ok(dev);
    }

    let reply = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        client.call("headwire.device", "info", Map::new()),
    )
    .await
    .context("headwire.device.info timed out")?
    .context("headwire.device info")?;

    let dev: render::Device =
        serde_json::from_value(Value::Object(reply)).context("decode headwire.device info")?;
    inner
        .discovered_devices
        .lock()
        .unwrap()
        .insert(wire_id.to_string(), dev.clone());
    Ok(dev)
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

async fn reconcile(inner: &ControllerInner, ws: &WireSession, client: &ubus::Client) -> Result<()> {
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

    // 4. Check running generation.
    if as_i64(status.get("generation")) == Some(gen) {
        info!(wire_id = %ws.wire_id, generation = gen, "wire converged");
        return Ok(());
    }

    // 5. Discover hardware if unconfigured, render config set, pack tarball,
    // and push via headwire.safety apply.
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
    let files = render::render(&it, w, &dev, gen)
        .with_context(|| format!("render wire {} gen {}", ws.wire_id, gen))?;
    let tgz = pack_tarball(&files).context("pack tarball")?;

    info!(
        wire_id = %ws.wire_id,
        generation = gen,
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

    info!(
        wire_id = %ws.wire_id,
        generation = gen,
        "generation applied and confirmed"
    );
    Ok(())
}

fn is_session_drop(session: &gateway::Session, err: &anyhow::Error) -> bool {
    if err.downcast_ref::<ubus::StatusError>().is_some() {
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
    use rand::RngCore;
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

        let k1 = load_or_create_key(&path).expect("create key");
        assert_eq!(k1.private.len(), 32);
        assert_eq!(k1.public.len(), 32);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let perm = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(perm, 0o600, "key permissions = {perm:o}, want 0600");
        }

        let k2 = load_or_create_key(&path).expect("reload key");
        assert_eq!(k1.private, k2.private);
        assert_eq!(k1.public, k2.public);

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
            assert_eq!(hdr.mode().unwrap(), 0o644);
            assert_eq!(hdr.uid().unwrap(), 0);
            assert_eq!(hdr.gid().unwrap(), 0);
            assert_eq!(hdr.mtime().unwrap(), 0);
            let name = entry.path().unwrap().to_string_lossy().into_owned();
            let mut data = Vec::new();
            entry.read_to_end(&mut data).unwrap();
            names.push(name.clone());
            got.insert(name, data);
        }

        assert_eq!(names, vec!["a/first", "manifest.json", "z/last"]);
        assert_eq!(got, files);
    }

    #[test]
    fn test_bootstrap_json() {
        let head_key = gateway::generate_keypair();
        let mut seed = [0u8; 32];
        rand::rngs::OsRng.fill_bytes(&mut seed);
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
                    _ => {}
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
            }),
            device_for: None,
            disable_discovery: true,
        })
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
        })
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
        })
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
            })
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
}
