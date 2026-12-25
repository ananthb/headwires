//! Deterministic fabric state machine: port roles, quarantine-before-bridging,
//! Noise_XX link authentication, `wires.signed` gossip, heartbeats, hourly rekey,
//! multi-WIRE root election, rogue DHCP guard, and Phase 4 wireless backhaul,
//! uplink selection, claim protocol, hot-standby `bh-sta`, and per-STA 4-addr
//! netdevs (design §2.2, §5.2–§5.11).

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::net::Ipv6Addr;
use std::time::{Duration, Instant};

use anyhow::{bail, Result};
use headwire_proto::dpp::encode_vendor_ie_hex;
use headwire_proto::fabric::{
    is_handshake_initiator, split_wires_chunks, FabricHandshake, FabricTransport, HwAnnounce,
    LinkFrame, LinkMsg, WiresReassembler, ANNOUNCE_INTERVAL, BOOT_WIRED_WAIT, CLAIM_RANK_STEP,
    DEFAULT_WIRES_CHUNK_SIZE, FLAG_CLAIMING, FLAG_GATEWAY_ELIGIBLE, FLAG_MESHING_ENABLED,
    FLAG_PARENT_ELIGIBLE, FLAG_SERVING_DHCP, FLAG_WAN_PRESENT, FLAG_WIRED_UPLINK,
    FLAG_WIRELESS_UPLINK, HANDSHAKE_RATE_LIMIT, HEARTBEAT_INTERVAL, HEARTBEAT_MISSED_LIMIT,
    LINK_REKEY_INTERVAL, MAX_PATH_HOPS, MAX_WIRELESS_HOPS, NEGATIVE_CACHE_TTL, PATH_COST_NONE,
    QUARANTINE_LISTEN_WINDOW, REPARENT_HYSTERESIS, ROLE_CHANGE_HOLDDOWN, WIRED_HOP_COST,
    WIRELESS_FAILBACK_STABLE, WIRELESS_HOP_COST,
};
use headwire_proto::id::fingerprint;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::bridge::{BridgeControl, PortBridgeState};
use crate::config::{mgmt_addr_for_wire, AdoptionPolicy, FabricConfig, WiresStore};

/// Additive link cost for one authenticated wired hop (heavily favored over wireless, §5.5).
pub const WIRED_LINK_COST: u32 = WIRED_HOP_COST;
/// Additive link cost for a wireless backhaul hop (§5.5, §5.6).
pub const WIRELESS_LINK_COST: u32 = WIRELESS_HOP_COST;
/// Maximum retained alert entries (bounded memory on small devices, §2).
const MAX_ALERTS: usize = 64;
/// Maximum negative-cached peer IDs retained per port.
const MAX_NEG_CACHE_ENTRIES: usize = 64;
/// Consecutive AEAD decrypt failures required before tearing down an active session.
const MAX_CONSECUTIVE_DECRYPT_FAILURES: u32 = 5;
/// Maximum site-matching announcements processed per second on a quarantined port.
const MAX_QUARANTINED_ANNOUNCES_PER_SEC: u32 = 10;
/// Sliding window duration for quarantined-port announcement rate limiting.
const ANNOUNCE_RATE_WINDOW: Duration = Duration::from_secs(1);
/// Maximum tracked rogue DHCP `(wire_id, port)` pairs (bounded memory on 64 MiB devices).
const MAX_ROGUE_DHCP_TRACKED: usize = 64;

/// Timer configuration for [`FabricEngine`].
#[derive(Debug, Clone, Copy)]
pub struct FabricTimings {
    pub announce_interval: Duration,
    pub quarantine_listen: Duration,
    pub role_holddown: Duration,
    pub handshake_rate_limit: Duration,
    pub handshake_backoff_max: Duration,
    pub negative_cache_ttl: Duration,
    pub heartbeat_interval: Duration,
    pub heartbeat_missed_limit: u32,
    pub rekey_interval: Duration,
    pub handshake_timeout: Duration,
    pub default_arm_duration: Duration,
    pub boot_wired_wait: Duration,
    pub wireless_failback_stable: Duration,
    pub claim_rank_step: Duration,
    pub reparent_hysteresis: Duration,
}

impl FabricTimings {
    /// Exact production timers from `doc/design.md` §5.2–§5.6, §5.10.
    pub fn spec() -> Self {
        Self {
            announce_interval: ANNOUNCE_INTERVAL,
            quarantine_listen: QUARANTINE_LISTEN_WINDOW,
            role_holddown: ROLE_CHANGE_HOLDDOWN,
            handshake_rate_limit: HANDSHAKE_RATE_LIMIT,
            handshake_backoff_max: Duration::from_secs(60),
            negative_cache_ttl: NEGATIVE_CACHE_TTL,
            heartbeat_interval: HEARTBEAT_INTERVAL,
            heartbeat_missed_limit: HEARTBEAT_MISSED_LIMIT,
            rekey_interval: LINK_REKEY_INTERVAL,
            handshake_timeout: Duration::from_secs(5),
            default_arm_duration: Duration::from_secs(300),
            boot_wired_wait: BOOT_WIRED_WAIT,
            wireless_failback_stable: WIRELESS_FAILBACK_STABLE,
            claim_rank_step: CLAIM_RANK_STEP,
            reparent_hysteresis: REPARENT_HYSTERESIS,
        }
    }

    /// Accelerated timers used strictly in host E2E tests when `HW_PREFIX` is
    /// non-empty AND `HW_FABRIC_FAST_TIMERS=1`.
    pub fn fast_for_test() -> Self {
        Self {
            announce_interval: Duration::from_millis(200),
            quarantine_listen: Duration::from_millis(500),
            role_holddown: Duration::from_secs(1),
            handshake_rate_limit: Duration::from_millis(300),
            handshake_backoff_max: Duration::from_secs(2),
            negative_cache_ttl: Duration::from_secs(5),
            heartbeat_interval: Duration::from_millis(500),
            heartbeat_missed_limit: HEARTBEAT_MISSED_LIMIT,
            rekey_interval: LINK_REKEY_INTERVAL,
            handshake_timeout: Duration::from_secs(1),
            default_arm_duration: Duration::from_secs(300),
            boot_wired_wait: Duration::from_millis(500),
            wireless_failback_stable: Duration::from_secs(2),
            claim_rank_step: Duration::from_millis(100),
            reparent_hysteresis: Duration::from_secs(1),
        }
    }

    pub fn from_env(is_prefixed: bool) -> Self {
        if is_prefixed && std::env::var("HW_FABRIC_FAST_TIMERS").as_deref() == Ok("1") {
            Self::fast_for_test()
        } else {
            Self::spec()
        }
    }
}

/// Logical port role managed by `headwire-fabric` (§5.3, §5.4, §5.10, §5.11).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PortRole {
    Down,
    Quarantined,
    Access,
    Pending,
    Standby,
    Trunk,
    Failed,
}

impl PortRole {
    pub fn as_str(self) -> &'static str {
        match self {
            PortRole::Down => "down",
            PortRole::Quarantined => "quarantined",
            PortRole::Access => "access",
            PortRole::Pending => "pending",
            PortRole::Standby => "standby",
            PortRole::Trunk => "trunk",
            PortRole::Failed => "failed",
        }
    }
}

/// Physical or dynamic wireless port classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PortKind {
    Wired,
    WirelessSta,
    WirelessApSta,
}

impl PortKind {
    fn as_str(self) -> &'static str {
        match self {
            PortKind::Wired => "wired",
            PortKind::WirelessSta => "wireless_sta",
            PortKind::WirelessApSta => "wireless_ap_sta",
        }
    }
}

/// Uplink selection & claim protocol state machine (§5.5, §5.6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UplinkState {
    Boot { since: Instant },
    Wired,
    Claim { started: Instant, defer: Duration },
    Wireless { wired_stable_since: Option<Instant> },
}

impl UplinkState {
    pub fn as_str(&self) -> &'static str {
        match self {
            UplinkState::Boot { .. } => "boot",
            UplinkState::Wired => "wired",
            UplinkState::Claim { .. } => "claim",
            UplinkState::Wireless { .. } => "wireless",
        }
    }
}

/// Authenticated peer awaiting operator approval (§5.11).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingPeerInfo {
    pub wire_id: String,
    pub pubkey: String,
    pub fingerprint: String,
    pub port: String,
}

/// Phase 4 wireless backhaul hook state (§5.4, §5.5).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WirelessStatus {
    pub associated: bool,
    pub parent_id: Option<[u8; 6]>,
    pub parent_cost: Option<u32>,
    pub parent_hop_count: u8,
    pub parent_path: Vec<[u8; 6]>,
    pub root_id: Option<[u8; 6]>,
    pub sta_ifname: Option<String>,
}

/// Gateway transition emitted by root election (§5.9).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GatewayAction {
    Promote,
    Demote,
}

/// DNS forwarder update for non-root WIREs (§5.9).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DnsAction {
    Set(Ipv6Addr),
    Clear,
}

/// ubus notifications emitted by `headwire.fabric`.
#[derive(Debug, Clone, PartialEq)]
pub struct FabricEvent {
    pub method: &'static str,
    pub data: Map<String, Value>,
}

/// Side effects queued by [`FabricEngine`] for `main.rs` (or unit tests) to execute.
#[derive(Debug, Default)]
pub struct EngineActions {
    pub tx_frames: Vec<(String, Vec<u8>)>,
    pub gateway_actions: Vec<GatewayAction>,
    pub dns_action: Option<DnsAction>,
    pub notifications: Vec<FabricEvent>,
    /// Verified, strictly newer `wires.signed` blob received over peer gossip
    /// that the caller should persist atomically.
    pub persist_wires: Option<Vec<u8>>,
}

impl EngineActions {
    pub fn is_empty(&self) -> bool {
        self.tx_frames.is_empty()
            && self.gateway_actions.is_empty()
            && self.dns_action.is_none()
            && self.notifications.is_empty()
            && self.persist_wires.is_none()
    }

    fn notify(&mut self, method: &'static str, val: Value) {
        let data = match val {
            Value::Object(m) => m,
            _ => Map::new(),
        };
        self.notifications.push(FabricEvent { method, data });
    }
}

struct InFlightHandshake {
    session_id: u32,
    peer_id: [u8; 6],
    peer_port: String,
    state: FabricHandshake,
    deadline: Instant,
}

struct ActiveSession {
    session_id: u32,
    peer_id: [u8; 6],
    peer_pub: [u8; 32],
    transport: FabricTransport,
    reassembler: WiresReassembler,
    next_heartbeat_at: Instant,
    rekey_at: Instant,
    next_ping_seq: u32,
    last_ping_seq: Option<u32>,
    missed_heartbeats: u32,
    consecutive_decrypt_failures: u32,
    next_wires_req_at: Instant,
}

struct PortRuntime {
    kind: PortKind,
    role: PortRole,
    carrier: bool,
    quarantine_deadline: Option<Instant>,
    last_announce: Option<(HwAnnounce, Instant)>,
    announce_window_start: Option<Instant>,
    announce_window_count: u32,
    cached_peer_port: Option<([u8; 6], String)>,
    handshake: Option<InFlightHandshake>,
    session: Option<ActiveSession>,
    pending_peer: Option<PendingPeerInfo>,
    pending_role: Option<(PortRole, Instant)>,
    next_handshake_at: Option<Instant>,
    next_probe_reply_at: Option<Instant>,
    handshake_backoff: Duration,
    armed_until: Option<Instant>,
    last_error: Option<String>,
}

impl PortRuntime {
    fn new_with_kind(base_backoff: Duration, kind: PortKind) -> Self {
        Self {
            kind,
            role: PortRole::Down,
            carrier: false,
            quarantine_deadline: None,
            last_announce: None,
            announce_window_start: None,
            announce_window_count: 0,
            cached_peer_port: None,
            handshake: None,
            session: None,
            pending_peer: None,
            pending_role: None,
            next_handshake_at: None,
            next_probe_reply_at: None,
            handshake_backoff: base_backoff,
            armed_until: None,
            last_error: None,
        }
    }

    fn is_armed(&self, now: Instant) -> bool {
        self.armed_until.is_some_and(|dl| now < dl)
    }

    fn clear_link_state(&mut self) {
        self.quarantine_deadline = None;
        self.last_announce = None;
        self.announce_window_start = None;
        self.announce_window_count = 0;
        self.cached_peer_port = None;
        self.handshake = None;
        self.session = None;
        self.pending_peer = None;
        self.pending_role = None;
    }
}

#[derive(Debug, Clone)]
struct RootCandidate {
    root_id: [u8; 6],
    cost: u32,
    hop_count: u8,
    path: [[u8; 6]; MAX_PATH_HOPS],
    path_len: u8,
    is_self: bool,
    is_wired: bool,
    upstream_peer_id: Option<[u8; 6]>,
}

/// Pure, deterministic fabric engine driven by explicit `Instant` timestamps.
pub struct FabricEngine {
    config: FabricConfig,
    wires: WiresStore,
    timings: FabricTimings,
    ports: BTreeMap<String, PortRuntime>,
    neg_cache_ids: BTreeMap<(String, [u8; 6]), Instant>,
    neg_cache_keys: BTreeMap<[u8; 32], Instant>,
    next_announce_at: Instant,
    next_session_id: u32,
    wan_present: bool,
    root_id: [u8; 6],
    path_cost: u32,
    hop_count: u8,
    path: [[u8; 6]; MAX_PATH_HOPS],
    path_len: u8,
    is_root: bool,
    serving_dhcp: bool,
    wired_uplink: bool,
    uplink_state: UplinkState,
    had_wired_uplink: bool,
    upstream_peer_id: Option<[u8; 6]>,
    wireless: WirelessStatus,
    sta_ifname: Option<String>,
    current_dns: Option<Ipv6Addr>,
    alerts: VecDeque<String>,
    rogue_dhcp_reported: BTreeSet<([u8; 6], String)>,
    ineligible_wan_alerted: bool,
}

impl FabricEngine {
    pub fn new<B: BridgeControl>(
        config: FabricConfig,
        wires: WiresStore,
        timings: FabricTimings,
        now: Instant,
        bridge: &mut B,
    ) -> Self {
        let mut sid = u32::from_be_bytes([
            config.identity.wire_id[2],
            config.identity.wire_id[3],
            config.identity.wire_id[4],
            config.identity.wire_id[5],
        ]);
        if sid == 0 {
            sid = 1;
        }
        let mut path = [[0u8; 6]; MAX_PATH_HOPS];
        path[0] = config.identity.wire_id;

        let mut ports = BTreeMap::new();
        for p in &config.ports {
            ports.insert(
                p.clone(),
                PortRuntime::new_with_kind(timings.handshake_rate_limit, PortKind::Wired),
            );
            // Invariant 3: every managed port starts quarantined before carrier/auth.
            let _ = bridge.quarantine(p);
        }

        Self {
            config,
            wires,
            timings,
            ports,
            neg_cache_ids: BTreeMap::new(),
            neg_cache_keys: BTreeMap::new(),
            next_announce_at: now,
            next_session_id: sid,
            wan_present: false,
            root_id: [0u8; 6],
            path_cost: PATH_COST_NONE,
            hop_count: 0,
            path,
            path_len: 1,
            is_root: false,
            serving_dhcp: false,
            wired_uplink: false,
            uplink_state: UplinkState::Boot { since: now },
            had_wired_uplink: false,
            upstream_peer_id: None,
            wireless: WirelessStatus::default(),
            sta_ifname: None,
            current_dns: None,
            alerts: VecDeque::new(),
            rogue_dhcp_reported: BTreeSet::new(),
            ineligible_wan_alerted: false,
        }
    }

    pub fn config(&self) -> &FabricConfig {
        &self.config
    }

    pub fn wires(&self) -> &WiresStore {
        &self.wires
    }

    pub fn timings(&self) -> FabricTimings {
        self.timings
    }

    pub fn root_id(&self) -> [u8; 6] {
        self.root_id
    }

    pub fn path_cost(&self) -> u32 {
        self.path_cost
    }

    pub fn is_root(&self) -> bool {
        self.is_root
    }

    pub fn serving_dhcp(&self) -> bool {
        self.serving_dhcp
    }

    pub fn wired_uplink(&self) -> bool {
        self.wired_uplink
    }

    pub fn uplink_state(&self) -> UplinkState {
        self.uplink_state
    }

    pub fn wireless_status(&self) -> &WirelessStatus {
        &self.wireless
    }

    pub fn port_role(&self, port: &str) -> Option<PortRole> {
        self.ports.get(port).map(|p| p.role)
    }

    /// Returns all currently managed ports (wired, hot-standby `bh-sta`, and
    /// dynamic per-STA 4-addr netdevs) for L2 socket watching.
    pub fn watched_ports(&self) -> Vec<String> {
        self.ports.keys().cloned().collect()
    }

    /// Returns all active wired port names.
    pub fn wired_ports(&self) -> Vec<String> {
        self.ports
            .iter()
            .filter(|(_, pr)| pr.kind == PortKind::Wired)
            .map(|(name, _)| name.clone())
            .collect()
    }

    /// Returns all dynamic per-STA 4-addr AP netdev names.
    pub fn sta_ports(&self) -> Vec<String> {
        self.ports
            .iter()
            .filter(|(_, pr)| pr.kind == PortKind::WirelessApSta)
            .map(|(name, _)| name.clone())
            .collect()
    }

    /// Counts authenticated downstream trunk/STA peers (used for parent load penalty, §5.4).
    pub fn downstream_count(&self) -> usize {
        self.ports
            .values()
            .filter(|pr| {
                pr.role == PortRole::Trunk
                    && pr.session.is_some()
                    && match pr.kind {
                        PortKind::WirelessApSta => true,
                        PortKind::Wired => {
                            pr.session.as_ref().map(|s| s.peer_id) != self.upstream_peer_id
                        }
                        PortKind::WirelessSta => false,
                    }
            })
            .count()
    }

    pub fn alerts(&self) -> &VecDeque<String> {
        &self.alerts
    }

    pub fn pending_peers(&self) -> Vec<PendingPeerInfo> {
        self.ports
            .values()
            .filter_map(|p| p.pending_peer.clone())
            .collect()
    }

    /// Updates port list / profiles / adoption policy / meshing after config reload.
    pub fn apply_reloaded_config<B: BridgeControl>(
        &mut self,
        new_cfg: FabricConfig,
        now: Instant,
        bridge: &mut B,
    ) -> EngineActions {
        let mut actions = EngineActions::default();
        self.config = new_cfg;

        let desired: BTreeSet<String> = self.config.ports.iter().cloned().collect();
        let removed: Vec<String> = self
            .ports
            .iter()
            .filter(|(p, pr)| pr.kind == PortKind::Wired && !desired.contains(*p))
            .map(|(p, _)| p.clone())
            .collect();
        for p in removed {
            self.ports.remove(&p);
            self.neg_cache_ids.retain(|(port, _), _| port != &p);
            self.rogue_dhcp_reported.retain(|(_, port)| port != &p);
            let _ = bridge.quarantine(&p);
        }
        for p in &self.config.ports {
            if !self.ports.contains_key(p) {
                self.ports.insert(
                    p.clone(),
                    PortRuntime::new_with_kind(self.timings.handshake_rate_limit, PortKind::Wired),
                );
                let _ = bridge.quarantine(p);
            }
        }

        // §5.8: meshing toggle controls hot-standby bh-sta presence.
        self.sync_sta_port_registration(false, bridge, &mut actions);

        // Re-evaluate ports so VLAN/profile/adoption changes take effect.
        self.re_evaluate_all_ports(now, bridge, &mut actions);
        self.re_elect(now, bridge, &mut actions);
        actions
    }

    /// Updates live WAN status and re-runs uplink selection and root election (§5.5, §5.9).
    pub fn set_wan_present<B: BridgeControl>(
        &mut self,
        wan_present: bool,
        now: Instant,
        bridge: &mut B,
    ) -> EngineActions {
        let mut actions = EngineActions::default();
        if self.wan_present == wan_present {
            return actions;
        }
        self.wan_present = wan_present;
        if !wan_present {
            self.ineligible_wan_alerted = false;
        }
        self.re_elect(now, bridge, &mut actions);
        self.next_announce_at = now;
        actions
    }

    /// Updates wireless backhaul parent association, cost, path vector, and
    /// hot-standby `bh-sta` interface (§5.4, §5.5, §5.10).
    // §12 UNVERIFIED: hot-standby Noise session survival
    pub fn set_wireless_status<B: BridgeControl>(
        &mut self,
        status: WirelessStatus,
        now: Instant,
        bridge: &mut B,
    ) -> EngineActions {
        let mut actions = EngineActions::default();
        if self.wireless == status {
            return actions;
        }
        let parent_changed = self.wireless.parent_id != status.parent_id
            && self.wireless.parent_id.is_some()
            && status.associated;
        self.wireless = status;
        self.sync_sta_port_registration(parent_changed, bridge, &mut actions);
        self.re_elect(now, bridge, &mut actions);
        self.next_announce_at = now;
        actions
    }

    /// Registers a per-STA 4-addr netdev created by `hostapd` on `bh-ap` (§5.10).
    /// Starts quarantined (never bridged before Noise XX + `wires.signed` auth).
    // §12 UNVERIFIED: wds_sta with neither bridge nor wds_bridge
    pub fn add_sta_port<B: BridgeControl>(
        &mut self,
        ifname: &str,
        now: Instant,
        bridge: &mut B,
    ) -> Result<EngineActions> {
        let name = ifname.trim();
        if name.is_empty() {
            bail!("sta port ifname must not be empty");
        }
        if let Some(existing) = self.ports.get(name) {
            if existing.kind == PortKind::WirelessApSta {
                return Ok(EngineActions::default());
            }
            bail!(
                "port {name} is already managed as {}",
                existing.kind.as_str()
            );
        }

        let mut pr =
            PortRuntime::new_with_kind(self.timings.handshake_rate_limit, PortKind::WirelessApSta);
        pr.carrier = true;
        pr.role = PortRole::Quarantined;
        pr.quarantine_deadline = None;
        self.ports.insert(name.to_string(), pr);
        let _ = bridge.quarantine(name);

        let mut actions = EngineActions::default();
        self.emit_port_change(name, PortRole::Quarantined, "sta_added", &mut actions);
        self.next_announce_at = now;
        Ok(actions)
    }

    /// Removes a dynamic per-STA 4-addr netdev and immediately detaches it from `br-fabric`.
    pub fn remove_sta_port<B: BridgeControl>(
        &mut self,
        ifname: &str,
        _now: Instant,
        bridge: &mut B,
    ) -> Result<EngineActions> {
        let name = ifname.trim();
        if name.is_empty() {
            bail!("sta port ifname must not be empty");
        }
        match self.ports.get(name) {
            None => return Ok(EngineActions::default()),
            Some(pr) if pr.kind != PortKind::WirelessApSta => {
                bail!("port {name} is not a wireless AP STA port");
            }
            Some(_) => {}
        }
        let _ = bridge.quarantine(name);
        self.ports.remove(name);
        self.neg_cache_ids.retain(|(port, _), _| port != name);
        self.rogue_dhcp_reported.retain(|(_, port)| port != name);

        let mut actions = EngineActions::default();
        self.emit_port_change(name, PortRole::Down, "sta_removed", &mut actions);
        Ok(actions)
    }

    fn sync_sta_port_registration<B: BridgeControl>(
        &mut self,
        parent_changed: bool,
        bridge: &mut B,
        actions: &mut EngineActions,
    ) {
        let desired_sta = if self.config.meshing && self.wireless.associated {
            self.wireless
                .sta_ifname
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        } else {
            None
        };

        if self.sta_ifname != desired_sta {
            if let Some(old) = self.sta_ifname.take() {
                let _ = bridge.quarantine(&old);
                if self
                    .ports
                    .get(&old)
                    .is_some_and(|pr| pr.kind == PortKind::WirelessSta)
                {
                    self.ports.remove(&old);
                    self.neg_cache_ids.retain(|(port, _), _| port != &old);
                    self.rogue_dhcp_reported.retain(|(_, port)| port != &old);
                    self.emit_port_change(&old, PortRole::Down, "sta_detached", actions);
                }
            }

            if let Some(new_sta) = desired_sta {
                match self.ports.get(&new_sta) {
                    Some(pr) if pr.kind == PortKind::WirelessSta => {
                        self.sta_ifname = Some(new_sta);
                    }
                    Some(pr) => {
                        self.push_alert(
                            format!(
                                "bh-sta {new_sta} collides with existing {} port",
                                pr.kind.as_str()
                            ),
                            actions,
                        );
                    }
                    None => {
                        // §12 UNVERIFIED: hot-standby Noise session survival
                        let mut pr = PortRuntime::new_with_kind(
                            self.timings.handshake_rate_limit,
                            PortKind::WirelessSta,
                        );
                        pr.carrier = true;
                        pr.role = PortRole::Quarantined;
                        pr.quarantine_deadline = None;
                        self.ports.insert(new_sta.clone(), pr);
                        let _ = bridge.quarantine(&new_sta);
                        self.sta_ifname = Some(new_sta.clone());
                        self.emit_port_change(
                            &new_sta,
                            PortRole::Quarantined,
                            "sta_standby",
                            actions,
                        );
                    }
                }
            }
        } else if parent_changed {
            if let Some(sta) = self.sta_ifname.clone() {
                let _ = bridge.quarantine(&sta);
                if let Some(pr) = self.ports.get_mut(&sta) {
                    pr.clear_link_state();
                    pr.role = PortRole::Quarantined;
                    pr.handshake_backoff = self.timings.handshake_rate_limit;
                }
                self.emit_port_change(&sta, PortRole::Quarantined, "parent_changed", actions);
            }
        }
    }

    /// Arms a port for `strict` adoption for `duration` seconds (default 300s if `<= 0`).
    pub fn arm_port<B: BridgeControl>(
        &mut self,
        port: &str,
        duration_s: i32,
        now: Instant,
        bridge: &mut B,
    ) -> Result<EngineActions> {
        let Some(pr) = self.ports.get_mut(port) else {
            bail!("unknown port {port}");
        };
        let dur = if duration_s > 0 {
            Duration::from_secs(duration_s as u64)
        } else {
            self.timings.default_arm_duration
        };
        pr.armed_until = Some(now + dur);

        let mut actions = EngineActions::default();
        self.re_evaluate_port(port, now, bridge, &mut actions);
        Ok(actions)
    }

    /// Verifies and commits a `wires.signed` blob pushed via ubus (`update_wires`).
    /// For disk-first atomicity, callers may invoke [`WiresStore::verify_persist_commit`]
    /// externally and then pass the verified store snapshot to [`Self::commit_wires`],
    /// or call this helper directly in unit tests.
    pub fn update_wires<B: BridgeControl>(
        &mut self,
        blob: &[u8],
        now: Instant,
        bridge: &mut B,
    ) -> Result<(bool, u64, EngineActions)> {
        let Some((version, entries)) =
            self.wires
                .verify_candidate(blob, &self.config.head_verify, self.config.site8)?
        else {
            return Ok((false, self.wires.version, EngineActions::default()));
        };
        let actions = self.commit_wires(blob.to_vec(), version, entries, now, bridge);
        Ok((true, version, actions))
    }

    /// Commits an already-verified (and persisted) `wires.signed` update, clearing
    /// negative cache for newly approved peers and immediately re-evaluating all ports.
    pub fn commit_wires<B: BridgeControl>(
        &mut self,
        blob: Vec<u8>,
        version: u64,
        entries: BTreeMap<[u8; 6], [u8; 32]>,
        now: Instant,
        bridge: &mut B,
    ) -> EngineActions {
        let mut actions = EngineActions::default();
        for (id, pk) in &entries {
            self.neg_cache_ids
                .retain(|(_, cached_id), _| cached_id != id);
            self.neg_cache_keys.remove(pk);
        }
        self.wires.commit(blob, version, entries);
        actions.notify(
            "wires_updated",
            json!({
                "version": version,
                "count": self.wires.entries.len(),
            }),
        );
        self.re_evaluate_all_ports(now, bridge, &mut actions);
        self.re_elect(now, bridge, &mut actions);
        self.next_announce_at = now;
        actions
    }

    /// Updates observed carrier state for a single port.
    pub fn set_carrier<B: BridgeControl>(
        &mut self,
        port: &str,
        up: bool,
        now: Instant,
        bridge: &mut B,
    ) -> EngineActions {
        let mut actions = EngineActions::default();
        let Some(pr) = self.ports.get_mut(port) else {
            return actions;
        };
        if pr.carrier == up && (up || pr.role == PortRole::Down) {
            return actions;
        }
        let is_wired = pr.kind == PortKind::Wired;
        pr.carrier = up;
        if up {
            // Invariant 3: carrier up always enters Quarantine (not bridged).
            pr.clear_link_state();
            pr.role = PortRole::Quarantined;
            pr.quarantine_deadline = if is_wired {
                Some(now + self.timings.quarantine_listen)
            } else {
                None
            };
            pr.last_error = None;
            let _ = bridge.quarantine(port);
            self.emit_port_change(port, PortRole::Quarantined, "carrier_up", &mut actions);
            self.next_announce_at = now;
        } else {
            pr.clear_link_state();
            pr.role = PortRole::Down;
            pr.handshake_backoff = self.timings.handshake_rate_limit;
            let _ = bridge.quarantine(port);
            self.emit_port_change(port, PortRole::Down, "carrier_down", &mut actions);
            self.re_elect(now, bridge, &mut actions);
        }
        actions
    }

    /// Builds the current 62-byte `HwAnnounce` payload reflecting local state (§5.2).
    pub fn build_announce(&self) -> HwAnnounce {
        let mut flags = 0u16;
        if self.wired_uplink {
            flags |= FLAG_WIRED_UPLINK;
        } else if matches!(self.uplink_state, UplinkState::Wireless { .. })
            && self.path_cost != PATH_COST_NONE
        {
            flags |= FLAG_WIRELESS_UPLINK;
        }
        if matches!(self.uplink_state, UplinkState::Claim { .. }) {
            flags |= FLAG_CLAIMING;
        }
        if self.config.meshing {
            flags |= FLAG_MESHING_ENABLED;
        }
        if self.wan_present {
            flags |= FLAG_WAN_PRESENT;
        }
        if self.serving_dhcp {
            flags |= FLAG_SERVING_DHCP;
        }
        if self.config.eligibility.gateway_eligible {
            flags |= FLAG_GATEWAY_ELIGIBLE;
        }
        if self.config.eligibility.parent_eligible {
            flags |= FLAG_PARENT_ELIGIBLE;
        }

        HwAnnounce {
            flags,
            wire_id: self.config.identity.wire_id,
            root_id: self.root_id,
            site_id: self.config.site8,
            path_cost: self.path_cost,
            wires_version: self.wires.version.min(u32::MAX as u64) as u32,
            hop_count: self.hop_count,
            path_len: self.path_len,
            path: self.path,
        }
    }

    /// Processes a single incoming raw `0x8899` payload on `port`.
    pub fn handle_frame<B: BridgeControl>(
        &mut self,
        port: &str,
        payload: &[u8],
        now: Instant,
        bridge: &mut B,
    ) -> EngineActions {
        let mut actions = EngineActions::default();
        let Some(pr) = self.ports.get(port) else {
            return actions;
        };
        if !pr.carrier {
            return actions;
        }
        let Ok(frame) = LinkFrame::decode(payload) else {
            return actions;
        };
        match frame {
            LinkFrame::Announce(ann) => {
                self.handle_announce(port, ann, now, bridge, &mut actions);
            }
            LinkFrame::Handshake {
                session_id,
                step,
                sender_wire_id,
                sender_port,
                payload,
            } => {
                self.handle_handshake(
                    port,
                    session_id,
                    step,
                    sender_wire_id,
                    sender_port,
                    &payload,
                    now,
                    bridge,
                    &mut actions,
                );
            }
            LinkFrame::Transport {
                session_id,
                sender_wire_id,
                ciphertext,
            } => {
                self.handle_transport(
                    port,
                    session_id,
                    sender_wire_id,
                    &ciphertext,
                    now,
                    bridge,
                    &mut actions,
                );
            }
        }
        actions
    }

    /// Advances periodic timers (uplink selection / claim / failback, announcements,
    /// quarantine listen expiry, hold-downs, handshake timeouts, heartbeats, hourly
    /// rekey, arm expiry).
    pub fn tick<B: BridgeControl>(&mut self, now: Instant, bridge: &mut B) -> EngineActions {
        let mut actions = EngineActions::default();

        // Expire negative cache entries.
        self.neg_cache_ids.retain(|_, exp| *exp > now);
        self.neg_cache_keys.retain(|_, exp| *exp > now);

        let port_names: Vec<String> = self.ports.keys().cloned().collect();

        for port in port_names {
            // 1. Strict adoption arm expiration while Pending.
            let arm_expired = {
                let pr = &self.ports[&port];
                pr.armed_until.is_some_and(|dl| now >= dl)
            };
            if arm_expired {
                if let Some(pr) = self.ports.get_mut(&port) {
                    pr.armed_until = None;
                }
                self.re_evaluate_port(&port, now, bridge, &mut actions);
            }

            // 2. Stale half-open handshake cleanup.
            let hs_timed_out = self.ports[&port]
                .handshake
                .as_ref()
                .is_some_and(|h| now >= h.deadline);
            if hs_timed_out {
                let peer_id = self.ports[&port].handshake.as_ref().map(|h| h.peer_id);
                if let Some(pr) = self.ports.get_mut(&port) {
                    pr.handshake = None;
                    pr.cached_peer_port = None;
                    pr.handshake_backoff =
                        (pr.handshake_backoff * 2).min(self.timings.handshake_backoff_max);
                    pr.next_handshake_at = Some(now + pr.handshake_backoff);
                }
                if let Some(pid) = peer_id {
                    self.push_alert(
                        format!("handshake timeout with {} on {port}", hex::encode(pid)),
                        &mut actions,
                    );
                }
            }

            // 3. Quarantine 2 s silence -> Access (wired ports only, §5.3).
            let promote_access = {
                let pr = &self.ports[&port];
                pr.kind == PortKind::Wired
                    && pr.role == PortRole::Quarantined
                    && pr.carrier
                    && pr.last_announce.is_none()
                    && pr.handshake.is_none()
                    && pr.session.is_none()
                    && pr.quarantine_deadline.is_some_and(|dl| now >= dl)
            };
            if promote_access {
                let pvid = self.config.pvid_for_port(&port);
                let _ = bridge.set_access(&port, pvid);
                if let Some(pr) = self.ports.get_mut(&port) {
                    pr.role = PortRole::Access;
                    pr.quarantine_deadline = None;
                }
                self.emit_port_change(&port, PortRole::Access, "silence_window", &mut actions);
            }

            // 4. Hold-down expiry for non-security role changes (wired ports only, §5.3).
            let apply_pending_role = {
                let pr = &self.ports[&port];
                if pr.kind == PortKind::Wired {
                    pr.pending_role
                        .filter(|(_, dl)| now >= *dl)
                        .map(|(role, _)| role)
                } else {
                    None
                }
            };
            if let Some(target_role) = apply_pending_role {
                if let Some(pr) = self.ports.get_mut(&port) {
                    pr.pending_role = None;
                }
                match target_role {
                    PortRole::Trunk | PortRole::Pending => {
                        self.re_evaluate_port(&port, now, bridge, &mut actions);
                    }
                    PortRole::Access => {
                        let pvid = self.config.pvid_for_port(&port);
                        let _ = bridge.set_access(&port, pvid);
                        if let Some(pr) = self.ports.get_mut(&port) {
                            pr.role = PortRole::Access;
                        }
                        self.emit_port_change(&port, PortRole::Access, "holddown", &mut actions);
                    }
                    _ => {}
                }
            }

            // 5. Heartbeat liveness & hourly rekey on active Noise sessions (§5.10).
            let mut drop_session_reason: Option<&'static str> = None;
            let mut tx_queue: Vec<Vec<u8>> = Vec::new();
            let my_id = self.config.identity.wire_id;
            let my_wires_ver = self.wires.version;
            let hb_interval = self.timings.heartbeat_interval;
            let hb_limit = self.timings.heartbeat_missed_limit;
            let rekey_interval = self.timings.rekey_interval;

            if let Some(pr) = self.ports.get_mut(&port) {
                if let Some(sess) = pr.session.as_mut() {
                    if now >= sess.next_heartbeat_at {
                        if sess.last_ping_seq.is_some() {
                            sess.missed_heartbeats += 1;
                        }
                        if sess.missed_heartbeats >= hb_limit {
                            drop_session_reason = Some("heartbeat_timeout");
                        } else {
                            let seq = sess.next_ping_seq;
                            sess.next_ping_seq = sess.next_ping_seq.wrapping_add(1);
                            sess.last_ping_seq = Some(seq);
                            sess.next_heartbeat_at = now + hb_interval;
                            let ping = LinkMsg::HeartbeatPing {
                                seq,
                                wires_version: my_wires_ver,
                            };
                            match encode_transport_frame(
                                &mut sess.transport,
                                sess.session_id,
                                my_id,
                                &ping,
                            ) {
                                Ok(bytes) => tx_queue.push(bytes),
                                Err(_) => drop_session_reason = Some("heartbeat_encrypt_failed"),
                            }
                        }
                    }

                    if drop_session_reason.is_none() && now >= sess.rekey_at {
                        sess.rekey_at = now + rekey_interval;
                        match sess.transport.rekey().and_then(|ct| {
                            LinkFrame::Transport {
                                session_id: sess.session_id,
                                sender_wire_id: my_id,
                                ciphertext: ct,
                            }
                            .encode()
                        }) {
                            Ok(bytes) => tx_queue.push(bytes),
                            Err(_) => drop_session_reason = Some("rekey_failed"),
                        }
                    }
                }
            }

            for bytes in tx_queue {
                actions.tx_frames.push((port.clone(), bytes));
            }

            if let Some(reason) = drop_session_reason {
                // Invariant 3 & §5.10: NEVER delay quarantine on heartbeat loss!
                self.quarantine_port_immediately(&port, reason, now, bridge, &mut actions);
                self.push_alert(
                    format!("port {port} returned to quarantine: {reason}"),
                    &mut actions,
                );
            }
        }

        // Advance uplink selection / claim defer / wireless failback stability before announcing.
        self.re_elect(now, bridge, &mut actions);

        // Periodic announcements on all carrier-up ports.
        if now >= self.next_announce_at {
            let encoded = self.build_announce().encode().to_vec();
            for (port, pr) in &self.ports {
                if pr.carrier {
                    actions.tx_frames.push((port.clone(), encoded.clone()));
                }
            }
            self.next_announce_at = now + self.timings.announce_interval;
        }

        actions
    }

    /// Returns the earliest deadline at which `tick()` has work to do.
    pub fn next_deadline(&self) -> Option<Instant> {
        let mut best: Option<Instant> = Some(self.next_announce_at);
        let mut consider = |t: Instant| {
            best = Some(match best {
                Some(cur) if cur <= t => cur,
                _ => t,
            });
        };

        match self.uplink_state {
            UplinkState::Boot { since } => {
                if self.valid_wireless_candidate().is_some() {
                    consider(since + self.timings.boot_wired_wait);
                }
            }
            UplinkState::Claim { started, defer } => {
                consider(started + defer);
            }
            UplinkState::Wireless {
                wired_stable_since: Some(since),
            } => {
                consider(since + self.timings.wireless_failback_stable);
            }
            UplinkState::Wired
            | UplinkState::Wireless {
                wired_stable_since: None,
            } => {}
        }

        for pr in self.ports.values() {
            if let Some(dl) = pr.quarantine_deadline {
                consider(dl);
            }
            if let Some(dl) = pr.armed_until {
                consider(dl);
            }
            if let Some(ref hs) = pr.handshake {
                consider(hs.deadline);
            }
            if let Some((_, dl)) = pr.pending_role {
                consider(dl);
            }
            if let Some(ref sess) = pr.session {
                consider(sess.next_heartbeat_at);
                consider(sess.rekey_at);
            }
        }

        best
    }

    /// Builds the JSON payload returned by ubus `headwire.fabric.status`.
    pub fn status_json<B: BridgeControl>(&self, bridge: &B) -> Map<String, Value> {
        let mut ports_map = Map::new();
        for (name, pr) in &self.ports {
            let bridged = !matches!(
                bridge.state().get(name),
                None | Some(PortBridgeState::Quarantined)
            );
            let mut p = Map::new();
            p.insert("kind".to_string(), json!(pr.kind.as_str()));
            p.insert("role".to_string(), json!(pr.role.as_str()));
            p.insert("carrier".to_string(), json!(pr.carrier));
            p.insert("bridged".to_string(), json!(bridged));
            p.insert("session_up".to_string(), json!(pr.session.is_some()));
            if let Some(ref sess) = pr.session {
                p.insert("peer_id".to_string(), json!(hex::encode(sess.peer_id)));
                p.insert(
                    "missed_heartbeats".to_string(),
                    json!(sess.missed_heartbeats),
                );
            }
            if let Some(ref pp) = pr.pending_peer {
                p.insert("pending_wire_id".to_string(), json!(pp.wire_id));
            }
            if let Some(ref err) = pr.last_error {
                p.insert("last_error".to_string(), json!(err));
            }
            ports_map.insert(name.clone(), Value::Object(p));
        }

        let pending_list: Vec<Value> = self.pending_peers().into_iter().map(|p| json!(p)).collect();
        let alerts_list: Vec<Value> = self.alerts.iter().map(|a| json!(a)).collect();
        let root_str = if self.root_id == [0u8; 6] {
            String::new()
        } else {
            hex::encode(self.root_id)
        };
        let announce = self.build_announce();
        let vendor_ie_hex = encode_vendor_ie_hex(&announce);
        let parent_path_hex: Vec<String> =
            self.wireless.parent_path.iter().map(hex::encode).collect();
        let wireless_obj = json!({
            "associated": self.wireless.associated,
            "parent_id": self.wireless.parent_id.map(hex::encode).unwrap_or_default(),
            "parent_cost": self.wireless.parent_cost,
            "parent_hop_count": self.wireless.parent_hop_count,
            "parent_path": parent_path_hex,
            "root_id": self.wireless.root_id.map(hex::encode).unwrap_or_default(),
            "sta_ifname": self.wireless.sta_ifname.clone().unwrap_or_default(),
        });

        let mut out = Map::new();
        out.insert(
            "wire_id".to_string(),
            json!(hex::encode(self.config.identity.wire_id)),
        );
        out.insert("site_id".to_string(), json!(self.config.site_id));
        out.insert("root_id".to_string(), json!(root_str));
        out.insert("path_cost".to_string(), json!(self.path_cost));
        out.insert("hop_count".to_string(), json!(self.hop_count));
        out.insert(
            "parent_id".to_string(),
            json!(self.upstream_peer_id.map(hex::encode)),
        );
        out.insert("is_root".to_string(), json!(self.is_root));
        out.insert("serving_dhcp".to_string(), json!(self.serving_dhcp));
        out.insert(
            "uplink_state".to_string(),
            json!(self.uplink_state.as_str()),
        );
        out.insert(
            "downstream_count".to_string(),
            json!(self.downstream_count()),
        );
        out.insert("meshing".to_string(), json!(self.config.meshing));
        out.insert("vendor_ie_hex".to_string(), json!(vendor_ie_hex));
        out.insert("wireless".to_string(), wireless_obj);
        out.insert("sta_ports".to_string(), json!(self.sta_ports()));
        out.insert(
            "gateway_eligible".to_string(),
            json!(self.config.eligibility.gateway_eligible),
        );
        out.insert(
            "parent_eligible".to_string(),
            json!(self.config.eligibility.parent_eligible),
        );
        out.insert(
            "degraded".to_string(),
            json!(self.config.eligibility.degraded),
        );
        out.insert("wires_version".to_string(), json!(self.wires.version));
        out.insert("adoption".to_string(), json!(self.config.adoption.as_str()));
        out.insert("ports".to_string(), Value::Object(ports_map));
        out.insert("pending_peers".to_string(), Value::Array(pending_list));
        out.insert("alerts".to_string(), Value::Array(alerts_list));
        out
    }

    fn handle_announce<B: BridgeControl>(
        &mut self,
        port: &str,
        ann: HwAnnounce,
        now: Instant,
        bridge: &mut B,
        actions: &mut EngineActions,
    ) {
        // §5.2: discard announcements from other sites or self-reflection.
        if ann.site_id != self.config.site8 || ann.wire_id == self.config.identity.wire_id {
            return;
        }

        // Rate-limit announcements on quarantined ports before allocating or
        // touching `last_announce` / `quarantine_deadline`.
        if let Some(pr) = self.ports.get_mut(port) {
            if pr.role == PortRole::Quarantined {
                match pr.announce_window_start {
                    Some(start) if now.saturating_duration_since(start) < ANNOUNCE_RATE_WINDOW => {
                        if pr.announce_window_count >= MAX_QUARANTINED_ANNOUNCES_PER_SEC {
                            return;
                        }
                        pr.announce_window_count += 1;
                    }
                    _ => {
                        pr.announce_window_start = Some(now);
                        pr.announce_window_count = 1;
                    }
                }
            }
        }

        let neg_cached_id = self.is_neg_cached_id(port, &ann.wire_id, now);
        let mut need_reelect = false;
        let mut trigger_wires_req = false;
        let mut should_start_hs = false;
        let mut cached_peer_port: Option<String> = None;

        if let Some(pr) = self.ports.get_mut(port) {
            pr.last_announce = Some((ann, now));
            // Any matching site announcement stops silence-to-access fallback while quarantined.
            if pr.role == PortRole::Quarantined {
                pr.quarantine_deadline = None;
            }
            if let Some(ref sess) = pr.session {
                if sess.peer_id == ann.wire_id {
                    if pr.kind == PortKind::Wired && pr.role == PortRole::Trunk {
                        need_reelect = true;
                    }
                    if ann.wires_version as u64 > self.wires.version
                        && now >= sess.next_wires_req_at
                    {
                        trigger_wires_req = true;
                    }
                }
            } else if pr.handshake.is_none()
                && is_handshake_initiator(&self.config.identity.wire_id, &ann.wire_id)
                && !neg_cached_id
                && pr.next_handshake_at.is_none_or(|at| now >= at)
            {
                should_start_hs = true;
                cached_peer_port = pr
                    .cached_peer_port
                    .as_ref()
                    .filter(|(id, _)| *id == ann.wire_id)
                    .map(|(_, p)| p.clone());
            }
        }

        if need_reelect {
            self.re_elect(now, bridge, actions);
        }

        // Rogue DHCP guard (§5.9): alert if any non-root peer advertises FLAG_SERVING_DHCP.
        // Cap tracked entries so spoofed announcements cannot exhaust memory.
        if ann.has_flag(FLAG_SERVING_DHCP) && ann.wire_id != self.root_id {
            let already_reported = self
                .rogue_dhcp_reported
                .iter()
                .any(|(wid, p)| *wid == ann.wire_id && p == port);
            if !already_reported && self.rogue_dhcp_reported.len() < MAX_ROGUE_DHCP_TRACKED {
                self.rogue_dhcp_reported
                    .insert((ann.wire_id, port.to_string()));
                self.push_alert(
                    format!(
                        "rogue DHCP: non-root peer {} advertising serving_dhcp on {port}",
                        hex::encode(ann.wire_id)
                    ),
                    actions,
                );
            }
        } else if !self.rogue_dhcp_reported.is_empty() {
            self.rogue_dhcp_reported
                .retain(|(wid, p)| !(*wid == ann.wire_id && p == port));
        }

        if trigger_wires_req {
            self.send_wires_request(port, now, actions);
        }

        if should_start_hs {
            if let Some(peer_port) = cached_peer_port {
                self.initiate_noise_step1(port, ann.wire_id, &peer_port, now, actions);
            } else {
                // Stateless port-name exchange before Noise_XX step 1 so fabric_prologue
                // binds both real interface names without changing proto/src/fabric.rs.
                if let Some(pr) = self.ports.get_mut(port) {
                    pr.next_handshake_at = Some(now + pr.handshake_backoff);
                }
                let probe = LinkFrame::Handshake {
                    session_id: 0,
                    step: 1,
                    sender_wire_id: self.config.identity.wire_id,
                    sender_port: port.to_string(),
                    payload: Vec::new(),
                };
                if let Ok(bytes) = probe.encode() {
                    actions.tx_frames.push((port.to_string(), bytes));
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_handshake<B: BridgeControl>(
        &mut self,
        port: &str,
        session_id: u32,
        step: u8,
        sender_wire_id: [u8; 6],
        sender_port: String,
        payload: &[u8],
        now: Instant,
        bridge: &mut B,
        actions: &mut EngineActions,
    ) {
        if sender_wire_id == self.config.identity.wire_id {
            return;
        }
        let we_initiate = is_handshake_initiator(&self.config.identity.wire_id, &sender_wire_id);

        // Stateless port-name probe exchange (session_id == 0, empty payload).
        if session_id == 0 && payload.is_empty() {
            if step == 1 && !we_initiate {
                let allowed = self
                    .ports
                    .get(port)
                    .is_some_and(|pr| pr.next_probe_reply_at.is_none_or(|at| now >= at));
                if !allowed {
                    return;
                }
                if let Some(pr) = self.ports.get_mut(port) {
                    pr.next_probe_reply_at = Some(now + self.timings.handshake_rate_limit);
                    pr.cached_peer_port = Some((sender_wire_id, sender_port));
                    if pr.role == PortRole::Quarantined {
                        pr.quarantine_deadline = None;
                    }
                }
                let reply = LinkFrame::Handshake {
                    session_id: 0,
                    step: 2,
                    sender_wire_id: self.config.identity.wire_id,
                    sender_port: port.to_string(),
                    payload: Vec::new(),
                };
                if let Ok(bytes) = reply.encode() {
                    actions.tx_frames.push((port.to_string(), bytes));
                }
                return;
            }
            if step == 2 && we_initiate {
                if self.is_neg_cached_id(port, &sender_wire_id, now) {
                    return;
                }
                if let Some(pr) = self.ports.get_mut(port) {
                    if pr.handshake.is_some() || pr.session.is_some() {
                        return;
                    }
                    pr.cached_peer_port = Some((sender_wire_id, sender_port.clone()));
                }
                self.initiate_noise_step1(port, sender_wire_id, &sender_port, now, actions);
                return;
            }
            return;
        }

        if session_id == 0 {
            return;
        }

        match step {
            1 if !we_initiate => {
                // Never allow an unsolicited step-1 frame to tear down an active session.
                if let Some(pr) = self.ports.get(port) {
                    if pr.session.is_some() || pr.next_handshake_at.is_some_and(|at| now < at) {
                        return;
                    }
                }
                if self.is_neg_cached_id(port, &sender_wire_id, now) {
                    return;
                }
                let res = (|| -> Result<(FabricHandshake, Vec<u8>)> {
                    let mut hs = FabricHandshake::new_responder(
                        &self.config.identity.keypair,
                        &self.config.site8,
                        &self.config.identity.wire_id,
                        port,
                        &sender_wire_id,
                        &sender_port,
                    )?;
                    hs.read_message(1, payload)?;
                    let (out_step, out_payload) = hs.write_message()?;
                    let frame = LinkFrame::Handshake {
                        session_id,
                        step: out_step,
                        sender_wire_id: self.config.identity.wire_id,
                        sender_port: port.to_string(),
                        payload: out_payload,
                    }
                    .encode()?;
                    Ok((hs, frame))
                })();
                match res {
                    Ok((hs, frame)) => {
                        if let Some(pr) = self.ports.get_mut(port) {
                            pr.next_handshake_at = Some(now + pr.handshake_backoff);
                            pr.cached_peer_port = Some((sender_wire_id, sender_port.clone()));
                            if pr.role == PortRole::Quarantined {
                                pr.quarantine_deadline = None;
                            }
                            pr.handshake = Some(InFlightHandshake {
                                session_id,
                                peer_id: sender_wire_id,
                                peer_port: sender_port,
                                state: hs,
                                deadline: now + self.timings.handshake_timeout,
                            });
                        }
                        actions.tx_frames.push((port.to_string(), frame));
                    }
                    Err(e) => {
                        self.record_handshake_failure(
                            port,
                            sender_wire_id,
                            None,
                            &format!("{e:#}"),
                            now,
                            bridge,
                            actions,
                        );
                    }
                }
            }
            2 if we_initiate => {
                let mut hs = match self.ports.get_mut(port).and_then(|pr| pr.handshake.take()) {
                    Some(h) if h.session_id == session_id && h.peer_id == sender_wire_id => h,
                    Some(other) => {
                        if let Some(pr) = self.ports.get_mut(port) {
                            pr.handshake = Some(other);
                        }
                        return;
                    }
                    None => return,
                };
                if sender_port != hs.peer_port {
                    self.record_handshake_failure(
                        port,
                        sender_wire_id,
                        None,
                        "peer port mismatch in handshake step 2",
                        now,
                        bridge,
                        actions,
                    );
                    return;
                }
                let res = (|| -> Result<(FabricTransport, Vec<u8>)> {
                    hs.state.read_message(2, payload)?;
                    let (out_step, out_payload) = hs.state.write_message()?;
                    let frame = LinkFrame::Handshake {
                        session_id,
                        step: out_step,
                        sender_wire_id: self.config.identity.wire_id,
                        sender_port: port.to_string(),
                        payload: out_payload,
                    }
                    .encode()?;
                    let transport = hs.state.into_transport()?;
                    Ok((transport, frame))
                })();
                match res {
                    Ok((transport, frame)) => {
                        actions.tx_frames.push((port.to_string(), frame));
                        self.on_session_established(
                            port,
                            session_id,
                            sender_wire_id,
                            transport,
                            now,
                            bridge,
                            actions,
                        );
                    }
                    Err(e) => {
                        self.record_handshake_failure(
                            port,
                            sender_wire_id,
                            None,
                            &format!("{e:#}"),
                            now,
                            bridge,
                            actions,
                        );
                    }
                }
            }
            3 if !we_initiate => {
                let mut hs = match self.ports.get_mut(port).and_then(|pr| pr.handshake.take()) {
                    Some(h) if h.session_id == session_id && h.peer_id == sender_wire_id => h,
                    Some(other) => {
                        if let Some(pr) = self.ports.get_mut(port) {
                            pr.handshake = Some(other);
                        }
                        return;
                    }
                    None => return,
                };
                let res = (|| -> Result<FabricTransport> {
                    hs.state.read_message(3, payload)?;
                    hs.state.into_transport()
                })();
                match res {
                    Ok(transport) => {
                        self.on_session_established(
                            port,
                            session_id,
                            sender_wire_id,
                            transport,
                            now,
                            bridge,
                            actions,
                        );
                    }
                    Err(e) => {
                        self.record_handshake_failure(
                            port,
                            sender_wire_id,
                            None,
                            &format!("{e:#}"),
                            now,
                            bridge,
                            actions,
                        );
                    }
                }
            }
            _ => {}
        }
    }

    fn initiate_noise_step1(
        &mut self,
        port: &str,
        peer_id: [u8; 6],
        peer_port: &str,
        now: Instant,
        actions: &mut EngineActions,
    ) {
        let session_id = self.alloc_session_id();
        let res = (|| -> Result<(FabricHandshake, Vec<u8>)> {
            let mut hs = FabricHandshake::new_initiator(
                &self.config.identity.keypair,
                &self.config.site8,
                &self.config.identity.wire_id,
                port,
                &peer_id,
                peer_port,
            )?;
            let (step, payload) = hs.write_message()?;
            let frame = LinkFrame::Handshake {
                session_id,
                step,
                sender_wire_id: self.config.identity.wire_id,
                sender_port: port.to_string(),
                payload,
            }
            .encode()?;
            Ok((hs, frame))
        })();
        match res {
            Ok((hs, frame)) => {
                if let Some(pr) = self.ports.get_mut(port) {
                    pr.next_handshake_at = Some(now + pr.handshake_backoff);
                    pr.handshake = Some(InFlightHandshake {
                        session_id,
                        peer_id,
                        peer_port: peer_port.to_string(),
                        state: hs,
                        deadline: now + self.timings.handshake_timeout,
                    });
                }
                actions.tx_frames.push((port.to_string(), frame));
            }
            Err(e) => {
                self.push_alert(
                    format!("failed to initiate handshake on {port}: {e:#}"),
                    actions,
                );
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn on_session_established<B: BridgeControl>(
        &mut self,
        port: &str,
        session_id: u32,
        claimed_peer_id: [u8; 6],
        transport: FabricTransport,
        now: Instant,
        bridge: &mut B,
        actions: &mut EngineActions,
    ) {
        let peer_pub = *transport.remote_static();
        let derived_id = transport.remote_wire_id();
        if derived_id != claimed_peer_id {
            self.record_handshake_failure(
                port,
                claimed_peer_id,
                Some(peer_pub),
                "peer wire_id does not match authenticated static key",
                now,
                bridge,
                actions,
            );
            return;
        }
        if self.is_neg_cached_key(&peer_pub, now) {
            return;
        }

        let peer_ann_ver = self
            .ports
            .get(port)
            .and_then(|pr| pr.last_announce.as_ref())
            .filter(|(ann, _)| ann.wire_id == derived_id)
            .map(|(ann, _)| ann.wires_version as u64)
            .unwrap_or(0);

        let from_access = self
            .ports
            .get(port)
            .is_some_and(|pr| pr.kind == PortKind::Wired && pr.role == PortRole::Access);

        if let Some(pr) = self.ports.get_mut(port) {
            pr.handshake_backoff = self.timings.handshake_rate_limit;
            pr.last_error = None;
            pr.quarantine_deadline = None;
            pr.session = Some(ActiveSession {
                session_id,
                peer_id: derived_id,
                peer_pub,
                transport,
                reassembler: WiresReassembler::new(),
                next_heartbeat_at: now + self.timings.heartbeat_interval,
                rekey_at: now + self.timings.rekey_interval,
                next_ping_seq: 1,
                last_ping_seq: None,
                missed_heartbeats: 0,
                consecutive_decrypt_failures: 0,
                next_wires_req_at: now,
            });
        }

        if from_access {
            // §5.3: 10 s hold-down applies before changing an existing Access port's role.
            let target = if self.wires.is_authorized(&derived_id, &peer_pub) {
                PortRole::Trunk
            } else {
                PortRole::Pending
            };
            if let Some(pr) = self.ports.get_mut(port) {
                pr.pending_role = Some((target, now + self.timings.role_holddown));
            }
        } else {
            self.re_evaluate_port(port, now, bridge, actions);
            self.re_elect(now, bridge, actions);
        }

        if peer_ann_ver > self.wires.version {
            self.send_wires_request(port, now, actions);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn record_handshake_failure<B: BridgeControl>(
        &mut self,
        port: &str,
        peer_id: [u8; 6],
        peer_pub: Option<[u8; 32]>,
        reason: &str,
        now: Instant,
        bridge: &mut B,
        actions: &mut EngineActions,
    ) {
        let neg_exp = now + self.timings.negative_cache_ttl;
        self.insert_neg_cache_id(port, peer_id, neg_exp, now);
        if let Some(pk) = peer_pub {
            self.neg_cache_keys.insert(pk, neg_exp);
        }
        let _ = bridge.quarantine(port);
        if let Some(pr) = self.ports.get_mut(port) {
            pr.handshake = None;
            pr.session = None;
            pr.cached_peer_port = None;
            pr.pending_peer = None;
            pr.quarantine_deadline = None;
            pr.role = PortRole::Failed;
            pr.last_error = Some(reason.to_string());
            pr.handshake_backoff =
                (pr.handshake_backoff * 2).min(self.timings.handshake_backoff_max);
            pr.next_handshake_at = Some(now + pr.handshake_backoff);
        }
        self.emit_port_change(port, PortRole::Failed, "handshake_failed", actions);
        self.push_alert(
            format!(
                "handshake failed on {port} with {}: {reason}",
                hex::encode(peer_id)
            ),
            actions,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_transport<B: BridgeControl>(
        &mut self,
        port: &str,
        session_id: u32,
        sender_wire_id: [u8; 6],
        ciphertext: &[u8],
        now: Instant,
        bridge: &mut B,
        actions: &mut EngineActions,
    ) {
        let my_id = self.config.identity.wire_id;
        let my_wires_ver = self.wires.version;
        let mut quarantine_on_decrypt = false;
        let mut decoded_msg: Option<LinkMsg> = None;

        if let Some(pr) = self.ports.get_mut(port) {
            let Some(sess) = pr.session.as_mut() else {
                return;
            };
            if sess.session_id != session_id || sess.peer_id != sender_wire_id {
                return;
            }
            match sess.transport.decrypt_msg(ciphertext) {
                Ok(msg) => {
                    sess.consecutive_decrypt_failures = 0;
                    decoded_msg = Some(msg);
                }
                Err(_) => {
                    sess.consecutive_decrypt_failures =
                        sess.consecutive_decrypt_failures.saturating_add(1);
                    if sess.consecutive_decrypt_failures >= MAX_CONSECUTIVE_DECRYPT_FAILURES {
                        quarantine_on_decrypt = true;
                    }
                }
            }
        }

        if quarantine_on_decrypt {
            self.quarantine_port_immediately(port, "decrypt_failed", now, bridge, actions);
            self.push_alert(
                format!(
                    "transport decrypt failed {MAX_CONSECUTIVE_DECRYPT_FAILURES} consecutive times on {port}; returned to quarantine"
                ),
                actions,
            );
            self.re_elect(now, bridge, actions);
            return;
        }

        let Some(msg) = decoded_msg else {
            return;
        };

        let mut peer_wires_ver: Option<u64> = None;
        let mut send_frames: Vec<Vec<u8>> = Vec::new();
        let mut gossip_completed: Option<Vec<u8>> = None;

        if let Some(pr) = self.ports.get_mut(port) {
            let Some(sess) = pr.session.as_mut() else {
                return;
            };
            match msg {
                LinkMsg::HeartbeatPing { seq, wires_version } => {
                    peer_wires_ver = Some(wires_version);
                    let pong = LinkMsg::HeartbeatPong {
                        seq,
                        wires_version: my_wires_ver,
                    };
                    if let Ok(bytes) =
                        encode_transport_frame(&mut sess.transport, sess.session_id, my_id, &pong)
                    {
                        send_frames.push(bytes);
                    }
                }
                LinkMsg::HeartbeatPong { seq, wires_version } => {
                    peer_wires_ver = Some(wires_version);
                    if sess.last_ping_seq == Some(seq) {
                        sess.last_ping_seq = None;
                        sess.missed_heartbeats = 0;
                    }
                }
                LinkMsg::Rekey => {
                    // FabricTransport::decrypt_msg already rotated the incoming cipher state.
                }
                LinkMsg::WiresRequest { held_version } => {
                    if self.wires.version > held_version && !self.wires.raw.is_empty() {
                        for chunk in split_wires_chunks(
                            self.wires.version,
                            &self.wires.raw,
                            DEFAULT_WIRES_CHUNK_SIZE,
                        ) {
                            if let Ok(bytes) = encode_transport_frame(
                                &mut sess.transport,
                                sess.session_id,
                                my_id,
                                &chunk,
                            ) {
                                send_frames.push(bytes);
                            }
                        }
                    }
                }
                LinkMsg::WiresChunk { .. } => match sess.reassembler.push_msg(&msg) {
                    Ok(Some((_ver, blob))) => {
                        gossip_completed = Some(blob);
                    }
                    Ok(None) => {}
                    Err(e) => {
                        sess.reassembler.reset();
                        self.push_alert(
                            format!("invalid wires.signed chunk on {port}: {e:#}"),
                            actions,
                        );
                    }
                },
            }
        }

        for bytes in send_frames {
            actions.tx_frames.push((port.to_string(), bytes));
        }

        if let Some(pver) = peer_wires_ver {
            if pver > self.wires.version {
                self.send_wires_request(port, now, actions);
            }
        }

        if let Some(blob) = gossip_completed {
            match self
                .wires
                .verify_candidate(&blob, &self.config.head_verify, self.config.site8)
            {
                Ok(Some((version, entries))) => {
                    let sub = self.commit_wires(blob.clone(), version, entries, now, bridge);
                    actions.tx_frames.extend(sub.tx_frames);
                    actions.gateway_actions.extend(sub.gateway_actions);
                    if sub.dns_action.is_some() {
                        actions.dns_action = sub.dns_action;
                    }
                    actions.notifications.extend(sub.notifications);
                    actions.persist_wires = Some(blob);
                }
                Ok(None) => {}
                Err(e) => {
                    self.push_alert(
                        format!("rejected gossiped wires.signed from {port}: {e:#}"),
                        actions,
                    );
                }
            }
        }
    }

    fn send_wires_request(&mut self, port: &str, now: Instant, actions: &mut EngineActions) {
        let my_id = self.config.identity.wire_id;
        let held_version = self.wires.version;
        let rate = self.timings.handshake_rate_limit;
        if let Some(pr) = self.ports.get_mut(port) {
            let Some(sess) = pr.session.as_mut() else {
                return;
            };
            if now < sess.next_wires_req_at {
                return;
            }
            sess.next_wires_req_at = now + rate;
            let req = LinkMsg::WiresRequest { held_version };
            if let Ok(bytes) =
                encode_transport_frame(&mut sess.transport, sess.session_id, my_id, &req)
            {
                actions.tx_frames.push((port.to_string(), bytes));
            }
        }
    }

    fn re_evaluate_all_ports<B: BridgeControl>(
        &mut self,
        now: Instant,
        bridge: &mut B,
        actions: &mut EngineActions,
    ) {
        let names: Vec<String> = self.ports.keys().cloned().collect();
        for name in names {
            self.re_evaluate_port(&name, now, bridge, actions);
        }
    }

    fn re_evaluate_port<B: BridgeControl>(
        &mut self,
        port: &str,
        now: Instant,
        bridge: &mut B,
        actions: &mut EngineActions,
    ) {
        let (kind, peer_info, prev_role, is_armed) = {
            let Some(pr) = self.ports.get(port) else {
                return;
            };
            let sess = pr.session.as_ref().map(|s| (s.peer_id, s.peer_pub));
            (pr.kind, sess, pr.role, pr.is_armed(now))
        };

        let Some((peer_id, peer_pub)) = peer_info else {
            return;
        };

        let authorized = self.wires.is_authorized(&peer_id, &peer_pub);
        if authorized {
            let target_role = match kind {
                PortKind::Wired => {
                    let _ = bridge.set_trunk(port, &self.config.vlans, self.config.mgmt_vlan);
                    PortRole::Trunk
                }
                PortKind::WirelessApSta => {
                    // §12 UNVERIFIED: multicast_to_unicast on 4-addr AP
                    let _ = bridge.set_wireless_trunk(
                        port,
                        &self.config.vlans,
                        self.config.mgmt_vlan,
                        true,
                    );
                    PortRole::Trunk
                }
                PortKind::WirelessSta => {
                    // §12 UNVERIFIED: hot-standby Noise session survival
                    if matches!(self.uplink_state, UplinkState::Wireless { .. }) {
                        let _ = bridge.set_wireless_trunk(
                            port,
                            &self.config.vlans,
                            self.config.mgmt_vlan,
                            false,
                        );
                        PortRole::Trunk
                    } else {
                        let _ = bridge.quarantine(port);
                        PortRole::Standby
                    }
                }
            };
            if let Some(pr) = self.ports.get_mut(port) {
                pr.role = target_role;
                pr.pending_peer = None;
                pr.pending_role = None;
            }
            if prev_role != target_role {
                let reason = if prev_role == PortRole::Pending {
                    "approved"
                } else if target_role == PortRole::Standby {
                    "standby"
                } else {
                    "authorized"
                };
                self.emit_port_change(port, target_role, reason, actions);
            }
        } else {
            let allow_mgmt_bridge = self.config.adoption == AdoptionPolicy::Open || is_armed;
            if allow_mgmt_bridge {
                // §5.10: pending peers are ALWAYS isolated from each other.
                let _ = bridge.set_pending(port, self.config.mgmt_vlan, true);
            } else {
                let _ = bridge.quarantine(port);
            }

            let pending = PendingPeerInfo {
                wire_id: hex::encode(peer_id),
                pubkey: hex::encode(peer_pub),
                fingerprint: fingerprint(peer_id),
                port: port.to_string(),
            };
            let is_new_pending = self
                .ports
                .get(port)
                .is_some_and(|pr| pr.pending_peer.as_ref() != Some(&pending));
            if let Some(pr) = self.ports.get_mut(port) {
                pr.role = PortRole::Pending;
                pr.pending_peer = Some(pending.clone());
                pr.pending_role = None;
                if prev_role == PortRole::Trunk {
                    pr.last_error = Some("peer revoked".to_string());
                }
            }
            if prev_role == PortRole::Trunk {
                self.push_alert(
                    format!("peer {} revoked on {port}", hex::encode(peer_id)),
                    actions,
                );
                self.emit_port_change(port, PortRole::Pending, "revoked", actions);
            } else if prev_role != PortRole::Pending {
                self.emit_port_change(port, PortRole::Pending, "unknown_peer", actions);
            }
            if is_new_pending {
                actions.notify("pending_wire", json!(pending));
            }
        }
    }

    fn quarantine_port_immediately<B: BridgeControl>(
        &mut self,
        port: &str,
        reason: &str,
        now: Instant,
        bridge: &mut B,
        actions: &mut EngineActions,
    ) {
        let _ = bridge.quarantine(port);
        if let Some(pr) = self.ports.get_mut(port) {
            pr.clear_link_state();
            if pr.carrier {
                pr.role = PortRole::Quarantined;
                pr.quarantine_deadline = if pr.kind == PortKind::Wired {
                    Some(now + self.timings.quarantine_listen)
                } else {
                    None
                };
            } else {
                pr.role = PortRole::Down;
            }
            pr.last_error = Some(reason.to_string());
        }
        let new_role = self
            .ports
            .get(port)
            .map(|p| p.role)
            .unwrap_or(PortRole::Down);
        self.emit_port_change(port, new_role, reason, actions);
    }

    fn valid_wireless_candidate(&self) -> Option<RootCandidate> {
        if !self.config.meshing || !self.wireless.associated {
            return None;
        }
        let my_id = self.config.identity.wire_id;
        let parent_id = self.wireless.parent_id?;
        let parent_cost = self.wireless.parent_cost?;
        if parent_cost == PATH_COST_NONE || parent_id == my_id {
            return None;
        }
        // §5.4 / §5.7: reject any wireless parent whose path vector contains self.
        if self.wireless.parent_path.iter().any(|h| h == &my_id) {
            return None;
        }
        // §5.4: enforce MAX_WIRELESS_HOPS = 2.
        if self.wireless.parent_hop_count >= MAX_WIRELESS_HOPS {
            return None;
        }
        // Do not claim over a hot-standby link whose Noise auth failed or was revoked.
        if let Some(ref sta) = self.sta_ifname {
            if let Some(pr) = self.ports.get(sta) {
                if matches!(pr.role, PortRole::Pending | PortRole::Failed) {
                    return None;
                }
            }
        }

        let mut path = [[0u8; 6]; MAX_PATH_HOPS];
        path[0] = my_id;
        let copied = if self.wireless.parent_path.is_empty() {
            path[1] = parent_id;
            1usize
        } else {
            let n = self.wireless.parent_path.len().min(MAX_PATH_HOPS - 1);
            path[1..1 + n].copy_from_slice(&self.wireless.parent_path[..n]);
            n
        };
        let root_id = self
            .wireless
            .root_id
            .filter(|r| *r != [0u8; 6])
            .unwrap_or(parent_id);

        Some(RootCandidate {
            root_id,
            cost: parent_cost.saturating_add(WIRELESS_HOP_COST),
            hop_count: self.wireless.parent_hop_count.saturating_add(1),
            path,
            path_len: (1 + copied) as u8,
            is_self: false,
            is_wired: false,
            upstream_peer_id: Some(parent_id),
        })
    }

    /// Computes deterministic claim deferral rank among wired peers currently
    /// advertising `FLAG_CLAIMING` or non-finite path cost (§5.6).
    fn compute_claim_rank(&self) -> u32 {
        let my_id = self.config.identity.wire_id;
        let mut peers = BTreeSet::new();
        for pr in self.ports.values() {
            if pr.kind != PortKind::Wired || !pr.carrier {
                continue;
            }
            if let Some((ann, _)) = pr.last_announce.as_ref() {
                if ann.site_id == self.config.site8
                    && ann.wire_id != my_id
                    && (ann.has_flag(FLAG_CLAIMING) || !ann.is_finite_cost())
                {
                    peers.insert(ann.wire_id);
                }
            }
        }
        peers.iter().filter(|&&id| id < my_id).count() as u32
    }

    fn enter_wireless(&mut self, parent_id: Option<[u8; 6]>, actions: &mut EngineActions) {
        self.uplink_state = UplinkState::Wireless {
            wired_stable_since: None,
        };
        let parent_hex = parent_id.map(hex::encode).unwrap_or_default();
        let sta = self.sta_ifname.as_deref().unwrap_or("bh-sta");
        if self.had_wired_uplink {
            // §9: always alert on wired -> wireless failover.
            self.push_alert(
                format!("wired_to_wireless: failed over to parent {parent_hex} on {sta}"),
                actions,
            );
        } else {
            self.push_alert(
                format!("wireless_uplink: active via parent {parent_hex} on {sta}"),
                actions,
            );
        }
    }

    fn enter_claim_or_wireless(
        &mut self,
        now: Instant,
        parent_id: Option<[u8; 6]>,
        actions: &mut EngineActions,
    ) {
        let rank = self.compute_claim_rank();
        let defer = self.timings.claim_rank_step.saturating_mul(rank);
        self.uplink_state = UplinkState::Claim {
            started: now,
            defer,
        };
        if defer.is_zero() {
            self.enter_wireless(parent_id, actions);
        }
    }

    fn sync_sta_bridge<B: BridgeControl>(&mut self, bridge: &mut B, actions: &mut EngineActions) {
        let Some(sta) = self.sta_ifname.clone() else {
            return;
        };
        let (peer_info, prev_role) = {
            let Some(pr) = self.ports.get(&sta) else {
                return;
            };
            if pr.kind != PortKind::WirelessSta {
                return;
            }
            let sess = pr.session.as_ref().map(|s| (s.peer_id, s.peer_pub));
            (sess, pr.role)
        };
        let Some((peer_id, peer_pub)) = peer_info else {
            // Invariant 3: never bridge bh-sta before Noise XX auth completes.
            let _ = bridge.quarantine(&sta);
            return;
        };
        if !self.wires.is_authorized(&peer_id, &peer_pub) {
            return;
        }
        // §12 UNVERIFIED: hot-standby Noise session survival
        if matches!(self.uplink_state, UplinkState::Wireless { .. }) {
            let _ =
                bridge.set_wireless_trunk(&sta, &self.config.vlans, self.config.mgmt_vlan, false);
            if prev_role != PortRole::Trunk {
                if let Some(pr) = self.ports.get_mut(&sta) {
                    pr.role = PortRole::Trunk;
                }
                self.emit_port_change(&sta, PortRole::Trunk, "wireless_failover", actions);
            }
        } else {
            let _ = bridge.quarantine(&sta);
            if prev_role != PortRole::Standby {
                if let Some(pr) = self.ports.get_mut(&sta) {
                    pr.role = PortRole::Standby;
                }
                self.emit_port_change(&sta, PortRole::Standby, "wireless_failback", actions);
            }
        }
    }

    /// Multi-WIRE root election and §5.5/§5.6 uplink state machine:
    /// - Eligible WIREs with active WAN advertise `(self, cost=0)`.
    /// - Only authenticated `PortKind::Wired` `Trunk` peers feed wired candidates.
    /// - Lower `root_id` wins ties; for the same `root_id`, lower `path_cost` wins.
    /// - Failover `WIRED -> CLAIM` is immediate; failback `WIRELESS -> WIRED` requires
    ///   `wireless_failback_stable` (30 s) of continuous finite wired cost.
    fn re_elect<B: BridgeControl>(
        &mut self,
        now: Instant,
        bridge: &mut B,
        actions: &mut EngineActions,
    ) {
        let my_id = self.config.identity.wire_id;

        let consider = |best: &mut Option<RootCandidate>, cand: RootCandidate| {
            let replace = match best {
                None => true,
                Some(cur) => (cand.root_id, cand.cost) < (cur.root_id, cur.cost),
            };
            if replace {
                *best = Some(cand);
            }
        };

        let mut self_cand: Option<RootCandidate> = None;
        if self.wan_present {
            if self.config.eligibility.gateway_eligible {
                let mut path = [[0u8; 6]; MAX_PATH_HOPS];
                path[0] = my_id;
                self_cand = Some(RootCandidate {
                    root_id: my_id,
                    cost: 0,
                    hop_count: 0,
                    path,
                    path_len: 1,
                    is_self: true,
                    is_wired: false,
                    upstream_peer_id: None,
                });
            } else if !self.ineligible_wan_alerted {
                self.ineligible_wan_alerted = true;
                self.push_alert(
                    "site fault: WAN present on gateway-ineligible WIRE (<128 MiB RAM)".to_string(),
                    actions,
                );
            }
        }

        let mut best_wired: Option<RootCandidate> = None;
        for pr in self.ports.values() {
            if pr.kind != PortKind::Wired || pr.role != PortRole::Trunk {
                continue;
            }
            let (Some(sess), Some((ann, _))) = (pr.session.as_ref(), pr.last_announce.as_ref())
            else {
                continue;
            };
            if ann.wire_id != sess.peer_id || !ann.is_finite_cost() || ann.root_id == [0u8; 6] {
                continue;
            }
            if ann.contains_in_path(&my_id) {
                continue;
            }
            let mut path = [[0u8; 6]; MAX_PATH_HOPS];
            path[0] = my_id;
            let copy_len = (ann.path_len as usize).min(MAX_PATH_HOPS - 1);
            path[1..1 + copy_len].copy_from_slice(&ann.path[..copy_len]);
            consider(
                &mut best_wired,
                RootCandidate {
                    root_id: ann.root_id,
                    cost: ann.path_cost.saturating_add(WIRED_HOP_COST),
                    hop_count: ann.hop_count.saturating_add(1),
                    path,
                    path_len: (1 + copy_len) as u8,
                    is_self: false,
                    is_wired: true,
                    upstream_peer_id: Some(sess.peer_id),
                },
            );
        }

        let mut best_non_wireless = self_cand.clone();
        if let Some(wc) = best_wired.clone() {
            consider(&mut best_non_wireless, wc);
        }

        let wireless_cand = self.valid_wireless_candidate();
        let wireless_parent_id = wireless_cand.as_ref().and_then(|c| c.upstream_peer_id);
        let prev_uplink = self.uplink_state;

        match self.uplink_state {
            UplinkState::Boot { since } => {
                if best_non_wireless.is_some() {
                    self.uplink_state = UplinkState::Wired;
                    if best_wired.is_some() && self_cand.is_none() {
                        self.had_wired_uplink = true;
                    }
                } else if wireless_cand.is_some() && now >= since + self.timings.boot_wired_wait {
                    self.enter_claim_or_wireless(now, wireless_parent_id, actions);
                }
            }
            UplinkState::Wired => {
                if best_non_wireless.is_some() {
                    if best_wired.is_some() && self_cand.is_none() {
                        self.had_wired_uplink = true;
                    }
                } else if wireless_cand.is_some() {
                    // Immediate failover (0 s) into CLAIM when wired cost drops (§5.5).
                    self.enter_claim_or_wireless(now, wireless_parent_id, actions);
                } else {
                    self.uplink_state = UplinkState::Boot { since: now };
                }
            }
            UplinkState::Claim { started, defer } => {
                if best_non_wireless.is_some() {
                    // Abort immediately to WIRED if a finite wired cost appears during defer (§5.6).
                    self.uplink_state = UplinkState::Wired;
                    if best_wired.is_some() && self_cand.is_none() {
                        self.had_wired_uplink = true;
                    }
                } else if wireless_cand.is_none() {
                    self.uplink_state = UplinkState::Boot { since: now };
                } else if now >= started + defer {
                    self.enter_wireless(wireless_parent_id, actions);
                }
            }
            UplinkState::Wireless { wired_stable_since } => {
                if self_cand.is_some() {
                    self.uplink_state = UplinkState::Wired;
                } else if best_wired.is_some() {
                    if wireless_cand.is_none() {
                        self.uplink_state = UplinkState::Wired;
                        self.had_wired_uplink = true;
                    } else {
                        match wired_stable_since {
                            None => {
                                self.uplink_state = UplinkState::Wireless {
                                    wired_stable_since: Some(now),
                                };
                            }
                            Some(s) if now >= s + self.timings.wireless_failback_stable => {
                                self.uplink_state = UplinkState::Wired;
                                self.had_wired_uplink = true;
                            }
                            Some(_) => {}
                        }
                    }
                } else if wireless_cand.is_some() {
                    if wired_stable_since.is_some() {
                        self.uplink_state = UplinkState::Wireless {
                            wired_stable_since: None,
                        };
                    }
                } else {
                    self.uplink_state = UplinkState::Boot { since: now };
                }
            }
        }

        let uplink_disc_changed =
            std::mem::discriminant(&self.uplink_state) != std::mem::discriminant(&prev_uplink);
        if uplink_disc_changed {
            self.sync_sta_bridge(bridge, actions);
        }

        let best = if matches!(self.uplink_state, UplinkState::Wireless { .. }) {
            wireless_cand
        } else {
            best_non_wireless
        };

        let prev_is_root = self.is_root;
        let prev_root = self.root_id;
        let prev_cost = self.path_cost;

        match best {
            Some(c) => {
                self.root_id = c.root_id;
                self.path_cost = c.cost;
                self.hop_count = c.hop_count;
                self.path = c.path;
                self.path_len = c.path_len;
                self.is_root = c.is_self;
                self.serving_dhcp = c.is_self;
                self.wired_uplink = c.is_wired;
                self.upstream_peer_id = c.upstream_peer_id;
            }
            None => {
                self.root_id = [0u8; 6];
                self.path_cost = PATH_COST_NONE;
                self.hop_count = 0;
                self.path = [[0u8; 6]; MAX_PATH_HOPS];
                self.path[0] = my_id;
                self.path_len = 1;
                self.is_root = false;
                self.serving_dhcp = false;
                self.wired_uplink = false;
                self.upstream_peer_id = None;
            }
        }

        if self.is_root != prev_is_root || self.root_id != prev_root {
            if self.is_root && !prev_is_root {
                if !self.config.sole_gateway_active {
                    actions.gateway_actions.push(GatewayAction::Promote);
                }
            } else if !self.is_root && prev_is_root {
                actions.gateway_actions.push(GatewayAction::Demote);
            }

            let root_hex = if self.root_id == [0u8; 6] {
                String::new()
            } else {
                hex::encode(self.root_id)
            };
            actions.notify(
                "role_change",
                json!({
                    "root_id": root_hex,
                    "is_root": self.is_root,
                    "serving_dhcp": self.serving_dhcp,
                    "path_cost": self.path_cost,
                    "uplink_state": self.uplink_state.as_str(),
                }),
            );
            self.next_announce_at = now;
        } else if uplink_disc_changed || self.path_cost != prev_cost {
            self.next_announce_at = now;
        }

        // Update dns.servers target for non-root WIREs (§5.9).
        let desired_dns = if !self.is_root && self.root_id != [0u8; 6] {
            Some(mgmt_addr_for_wire(
                &self.config.site_id,
                self.config.mgmt_vlan,
                &self.root_id,
            ))
        } else {
            None
        };
        if desired_dns != self.current_dns {
            self.current_dns = desired_dns;
            actions.dns_action = Some(match desired_dns {
                Some(addr) => DnsAction::Set(addr),
                None => DnsAction::Clear,
            });
        }
    }

    fn emit_port_change(
        &self,
        port: &str,
        role: PortRole,
        reason: &str,
        actions: &mut EngineActions,
    ) {
        actions.notify(
            "port_change",
            json!({
                "port": port,
                "role": role.as_str(),
                "reason": reason,
            }),
        );
    }

    fn push_alert(&mut self, msg: String, actions: &mut EngineActions) {
        if self.alerts.len() >= MAX_ALERTS {
            self.alerts.pop_front();
        }
        self.alerts.push_back(msg.clone());
        actions.notify("alert", json!({ "message": msg }));
    }

    fn alloc_session_id(&mut self) -> u32 {
        let id = self.next_session_id;
        self.next_session_id = self.next_session_id.wrapping_add(1);
        if self.next_session_id == 0 {
            self.next_session_id = 1;
        }
        id
    }

    fn is_neg_cached_id(&self, port: &str, id: &[u8; 6], now: Instant) -> bool {
        self.neg_cache_ids
            .iter()
            .any(|((p, cid), exp)| p == port && cid == id && *exp > now)
    }

    fn insert_neg_cache_id(
        &mut self,
        port: &str,
        peer_id: [u8; 6],
        expires_at: Instant,
        now: Instant,
    ) {
        self.neg_cache_ids.retain(|_, exp| *exp > now);
        if let Some((_, existing_exp)) = self
            .neg_cache_ids
            .iter_mut()
            .find(|((p, cid), _)| p == port && *cid == peer_id)
        {
            *existing_exp = expires_at;
            return;
        }
        loop {
            let count = self.neg_cache_ids.keys().filter(|(p, _)| p == port).count();
            if count < MAX_NEG_CACHE_ENTRIES {
                break;
            }
            let Some(oldest_key) = self
                .neg_cache_ids
                .iter()
                .filter(|((p, _), _)| p == port)
                .min_by_key(|(_, exp)| **exp)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            self.neg_cache_ids.remove(&oldest_key);
        }
        self.neg_cache_ids
            .insert((port.to_string(), peer_id), expires_at);
    }

    fn is_neg_cached_key(&self, pk: &[u8; 32], now: Instant) -> bool {
        self.neg_cache_keys.get(pk).is_some_and(|exp| *exp > now)
    }
}

fn encode_transport_frame(
    transport: &mut FabricTransport,
    session_id: u32,
    sender_wire_id: [u8; 6],
    msg: &LinkMsg,
) -> Result<Vec<u8>> {
    let ct = transport.encrypt_msg(msg)?;
    LinkFrame::Transport {
        session_id,
        sender_wire_id,
        ciphertext: ct,
    }
    .encode()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge::{PortBridgeState, RecordingBridgeControl};
    use crate::config::{FabricIdentity, RoleEligibility};
    use ed25519_dalek::SigningKey;
    use headwire_proto::id::{site_id8, wire_id};
    use headwire_proto::noise::generate_keypair;
    use headwire_proto::signed_list::{serialize_wires, sign, WireEntry};

    struct Node {
        engine: FabricEngine,
        bridge: RecordingBridgeControl,
    }

    fn make_node(
        sk: &SigningKey,
        site: &str,
        ports: &[&str],
        adoption: AdoptionPolicy,
        memtotal_kb: u64,
        wires_blob: Option<&[u8]>,
        now: Instant,
    ) -> Node {
        let kp = generate_keypair();
        let wid = wire_id(&kp.public);
        let site8 = site_id8(site);
        let vk = sk.verifying_key().to_bytes();
        let mut wires = WiresStore::default();
        if let Some(blob) = wires_blob {
            let (ver, entries) = wires.verify_candidate(blob, &vk, site8).unwrap().unwrap();
            wires.commit(blob.to_vec(), ver, entries);
        }
        let cfg = FabricConfig {
            site_id: site.to_string(),
            site8,
            head_verify: vk,
            mgmt_vlan: 99,
            meshing: false,
            adoption,
            wan_port: None,
            uplinks: Vec::new(),
            vlans: vec![10, 20],
            ports: ports.iter().map(|s| s.to_string()).collect(),
            port_profiles: BTreeMap::new(),
            profiles: BTreeMap::new(),
            eligibility: RoleEligibility::from_memtotal_kb(memtotal_kb),
            identity: FabricIdentity {
                keypair: kp,
                wire_id: wid,
            },
            sole_gateway_active: false,
        };
        let mut bridge = RecordingBridgeControl::new(None);
        let engine = FabricEngine::new(cfg, wires, FabricTimings::spec(), now, &mut bridge);
        Node { engine, bridge }
    }

    fn wires_blob(sk: &SigningKey, site: &str, version: u64, nodes: &[&Node]) -> Vec<u8> {
        let entries: Vec<WireEntry> = nodes
            .iter()
            .map(|n| WireEntry {
                wire_id: n.engine.config().identity.wire_id,
                flags: 0,
                pub_key: n.engine.config().identity.keypair.public,
            })
            .collect();
        sign(sk, serialize_wires(site_id8(site), version, &entries))
    }

    /// Pumps queued frames between two linked nodes until quiescent.
    fn pump_pair(
        a: &mut Node,
        port_a: &str,
        b: &mut Node,
        port_b: &str,
        mut a_tx: Vec<(String, Vec<u8>)>,
        mut b_tx: Vec<(String, Vec<u8>)>,
        now: Instant,
    ) -> (Vec<FabricEvent>, Vec<FabricEvent>) {
        let mut ev_a = Vec::new();
        let mut ev_b = Vec::new();
        for _ in 0..40 {
            if a_tx.is_empty() && b_tx.is_empty() {
                break;
            }
            let cur_a = std::mem::take(&mut a_tx);
            let cur_b = std::mem::take(&mut b_tx);
            for (p, frame) in cur_a {
                if p == port_a {
                    let act = b.engine.handle_frame(port_b, &frame, now, &mut b.bridge);
                    b_tx.extend(act.tx_frames);
                    ev_b.extend(act.notifications);
                }
            }
            for (p, frame) in cur_b {
                if p == port_b {
                    let act = a.engine.handle_frame(port_a, &frame, now, &mut a.bridge);
                    a_tx.extend(act.tx_frames);
                    ev_a.extend(act.notifications);
                }
            }
        }
        (ev_a, ev_b)
    }

    #[test]
    fn quarantine_then_silence_promotes_to_access_and_matching_site_required() {
        let sk = SigningKey::from_bytes(&[0x10; 32]);
        let t0 = Instant::now();
        let mut n = make_node(
            &sk,
            "site-a",
            &["lan1", "lan2"],
            AdoptionPolicy::Open,
            262_144,
            None,
            t0,
        );

        // Ports start quarantined before carrier up.
        assert_eq!(
            n.bridge.state().get("lan1"),
            Some(&PortBridgeState::Quarantined)
        );

        // Carrier up -> stays quarantined (not bridged).
        n.engine.set_carrier("lan1", true, t0, &mut n.bridge);
        assert_eq!(n.engine.port_role("lan1"), Some(PortRole::Quarantined));
        assert_eq!(
            n.bridge.state().get("lan1"),
            Some(&PortBridgeState::Quarantined)
        );

        // Announcement from a DIFFERENT site must be ignored.
        let foreign = HwAnnounce {
            flags: FLAG_GATEWAY_ELIGIBLE,
            wire_id: [0xff; 6],
            root_id: [0; 6],
            site_id: site_id8("other-site"),
            path_cost: PATH_COST_NONE,
            wires_version: 0,
            hop_count: 0,
            path_len: 1,
            path: [[0xff; 6], [0; 6], [0; 6], [0; 6]],
        };
        let act = n.engine.handle_frame(
            "lan1",
            &foreign.encode(),
            t0 + Duration::from_secs(1),
            &mut n.bridge,
        );
        assert!(act.tx_frames.is_empty());

        // After 1.9s still quarantined.
        n.engine
            .tick(t0 + Duration::from_millis(1900), &mut n.bridge);
        assert_eq!(n.engine.port_role("lan1"), Some(PortRole::Quarantined));

        // At 2.0s silence -> Access with default PVID 1.
        n.engine.tick(t0 + Duration::from_secs(2), &mut n.bridge);
        assert_eq!(n.engine.port_role("lan1"), Some(PortRole::Access));
        assert_eq!(
            n.bridge.state().get("lan1"),
            Some(&PortBridgeState::Access { pvid: 1 })
        );
    }

    #[test]
    fn authorized_peers_handshake_with_asymmetric_ports_and_become_trunk() {
        let sk = SigningKey::from_bytes(&[0x20; 32]);
        let t0 = Instant::now();
        let mut a = make_node(
            &sk,
            "site-a",
            &["lan1"],
            AdoptionPolicy::Open,
            262_144,
            None,
            t0,
        );
        let mut b = make_node(
            &sk,
            "site-a",
            &["lan3"],
            AdoptionPolicy::Open,
            262_144,
            None,
            t0,
        );
        let blob = wires_blob(&sk, "site-a", 1, &[&a, &b]);

        a.engine.update_wires(&blob, t0, &mut a.bridge).unwrap();
        b.engine.update_wires(&blob, t0, &mut b.bridge).unwrap();

        a.engine.set_carrier("lan1", true, t0, &mut a.bridge);
        b.engine.set_carrier("lan3", true, t0, &mut b.bridge);
        // Must NOT be bridged yet.
        assert_eq!(
            a.bridge.state().get("lan1"),
            Some(&PortBridgeState::Quarantined)
        );
        assert_eq!(
            b.bridge.state().get("lan3"),
            Some(&PortBridgeState::Quarantined)
        );

        let ta = a.engine.tick(t0, &mut a.bridge);
        let tb = b.engine.tick(t0, &mut b.bridge);
        pump_pair(
            &mut a,
            "lan1",
            &mut b,
            "lan3",
            ta.tx_frames,
            tb.tx_frames,
            t0,
        );

        assert_eq!(a.engine.port_role("lan1"), Some(PortRole::Trunk));
        assert_eq!(b.engine.port_role("lan3"), Some(PortRole::Trunk));
        assert_eq!(
            a.bridge.state().get("lan1"),
            Some(&PortBridgeState::Trunk {
                vlans: vec![10, 20, 99],
                mgmt_vlan: 99
            })
        );
        assert_eq!(
            b.bridge.state().get("lan3"),
            Some(&PortBridgeState::Trunk {
                vlans: vec![10, 20, 99],
                mgmt_vlan: 99
            })
        );
    }

    #[test]
    fn open_vs_strict_pending_isolation_arm_approval_and_revocation() {
        let sk = SigningKey::from_bytes(&[0x30; 32]);
        let t0 = Instant::now();

        // Open policy: unknown peer lands Pending with mgmt VLAN only + isolated=true.
        let mut a = make_node(&sk, "s", &["lan1"], AdoptionPolicy::Open, 262_144, None, t0);
        let mut b = make_node(&sk, "s", &["lan2"], AdoptionPolicy::Open, 262_144, None, t0);
        let v1_only_a = wires_blob(&sk, "s", 1, &[&a]);
        a.engine
            .update_wires(&v1_only_a, t0, &mut a.bridge)
            .unwrap();

        a.engine.set_carrier("lan1", true, t0, &mut a.bridge);
        b.engine.set_carrier("lan2", true, t0, &mut b.bridge);
        let ta = a.engine.tick(t0, &mut a.bridge);
        let tb = b.engine.tick(t0, &mut b.bridge);
        let (eva, _evb) = pump_pair(
            &mut a,
            "lan1",
            &mut b,
            "lan2",
            ta.tx_frames,
            tb.tx_frames,
            t0,
        );

        assert_eq!(a.engine.port_role("lan1"), Some(PortRole::Pending));
        assert_eq!(
            a.bridge.state().get("lan1"),
            Some(&PortBridgeState::Pending {
                mgmt_vlan: 99,
                isolated: true
            })
        );
        assert!(eva.iter().any(|e| e.method == "pending_wire"));
        assert_eq!(a.engine.pending_peers().len(), 1);

        // Approve B (v2) -> immediate promotion to Trunk (no hold-down).
        let v2_both = wires_blob(&sk, "s", 2, &[&a, &b]);
        a.engine.update_wires(&v2_both, t0, &mut a.bridge).unwrap();
        assert_eq!(a.engine.port_role("lan1"), Some(PortRole::Trunk));
        assert!(a.engine.pending_peers().is_empty());

        // Revoke B (v3) -> immediate demotion to Pending (isolated mgmt VLAN only).
        let v3_only_a = wires_blob(&sk, "s", 3, &[&a]);
        a.engine
            .update_wires(&v3_only_a, t0, &mut a.bridge)
            .unwrap();
        assert_eq!(a.engine.port_role("lan1"), Some(PortRole::Pending));
        assert_eq!(
            a.bridge.state().get("lan1"),
            Some(&PortBridgeState::Pending {
                mgmt_vlan: 99,
                isolated: true
            })
        );

        // Strict policy: unarmed unknown peer stays unbridged (Quarantined in bridge).
        let mut s = make_node(
            &sk,
            "s",
            &["lan1"],
            AdoptionPolicy::Strict,
            262_144,
            None,
            t0,
        );
        let mut u = make_node(
            &sk,
            "s",
            &["lan2"],
            AdoptionPolicy::Strict,
            262_144,
            None,
            t0,
        );
        let sv1 = wires_blob(&sk, "s", 1, &[&s]);
        s.engine.update_wires(&sv1, t0, &mut s.bridge).unwrap();

        s.engine.set_carrier("lan1", true, t0, &mut s.bridge);
        u.engine.set_carrier("lan2", true, t0, &mut u.bridge);
        let ts = s.engine.tick(t0, &mut s.bridge);
        let tu = u.engine.tick(t0, &mut u.bridge);
        pump_pair(
            &mut s,
            "lan1",
            &mut u,
            "lan2",
            ts.tx_frames,
            tu.tx_frames,
            t0,
        );

        assert_eq!(s.engine.port_role("lan1"), Some(PortRole::Pending));
        assert_eq!(
            s.bridge.state().get("lan1"),
            Some(&PortBridgeState::Quarantined)
        );

        // Arming the port immediately bridges mgmt VLAN only + isolated=true.
        s.engine.arm_port("lan1", 60, t0, &mut s.bridge).unwrap();
        assert_eq!(
            s.bridge.state().get("lan1"),
            Some(&PortBridgeState::Pending {
                mgmt_vlan: 99,
                isolated: true
            })
        );

        // After arm expires without approval, returns to unbridged quarantine.
        s.engine.tick(t0 + Duration::from_secs(61), &mut s.bridge);
        assert_eq!(
            s.bridge.state().get("lan1"),
            Some(&PortBridgeState::Quarantined)
        );
    }

    #[test]
    fn heartbeat_timeout_immediately_quarantines_after_three_misses() {
        let sk = SigningKey::from_bytes(&[0x40; 32]);
        let t0 = Instant::now();
        let mut a = make_node(
            &sk,
            "hb",
            &["lan1"],
            AdoptionPolicy::Open,
            262_144,
            None,
            t0,
        );
        let mut b = make_node(
            &sk,
            "hb",
            &["lan2"],
            AdoptionPolicy::Open,
            262_144,
            None,
            t0,
        );
        let blob = wires_blob(&sk, "hb", 1, &[&a, &b]);
        a.engine.update_wires(&blob, t0, &mut a.bridge).unwrap();
        b.engine.update_wires(&blob, t0, &mut b.bridge).unwrap();

        a.engine.set_carrier("lan1", true, t0, &mut a.bridge);
        b.engine.set_carrier("lan2", true, t0, &mut b.bridge);
        let ta = a.engine.tick(t0, &mut a.bridge);
        let tb = b.engine.tick(t0, &mut b.bridge);
        pump_pair(
            &mut a,
            "lan1",
            &mut b,
            "lan2",
            ta.tx_frames,
            tb.tx_frames,
            t0,
        );
        assert_eq!(a.engine.port_role("lan1"), Some(PortRole::Trunk));

        // Drop all frames from B to simulate silent tap / hung peer.
        let _ = a.engine.tick(t0 + Duration::from_secs(10), &mut a.bridge); // ping 1
        assert_eq!(a.engine.port_role("lan1"), Some(PortRole::Trunk));
        let _ = a.engine.tick(t0 + Duration::from_secs(20), &mut a.bridge); // miss 1, ping 2
        assert_eq!(a.engine.port_role("lan1"), Some(PortRole::Trunk));
        let _ = a.engine.tick(t0 + Duration::from_secs(30), &mut a.bridge); // miss 2, ping 3
        assert_eq!(a.engine.port_role("lan1"), Some(PortRole::Trunk));
        let act = a.engine.tick(t0 + Duration::from_secs(40), &mut a.bridge); // miss 3 -> quarantine!
        assert_eq!(a.engine.port_role("lan1"), Some(PortRole::Quarantined));
        assert_eq!(
            a.bridge.state().get("lan1"),
            Some(&PortBridgeState::Quarantined)
        );
        assert!(act.notifications.iter().any(|e| e.method == "alert"));
    }

    #[test]
    fn wires_gossip_propagates_revocation_over_noise_session() {
        let sk = SigningKey::from_bytes(&[0x50; 32]);
        let t0 = Instant::now();
        let mut a = make_node(
            &sk,
            "gossip",
            &["lan1"],
            AdoptionPolicy::Open,
            262_144,
            None,
            t0,
        );
        let mut b = make_node(
            &sk,
            "gossip",
            &["lan1", "lan2"],
            AdoptionPolicy::Open,
            262_144,
            None,
            t0,
        );
        let mut c = make_node(
            &sk,
            "gossip",
            &["lan1"],
            AdoptionPolicy::Open,
            262_144,
            None,
            t0,
        );
        let v1 = wires_blob(&sk, "gossip", 1, &[&a, &b, &c]);
        a.engine.update_wires(&v1, t0, &mut a.bridge).unwrap();
        b.engine.update_wires(&v1, t0, &mut b.bridge).unwrap();
        c.engine.update_wires(&v1, t0, &mut c.bridge).unwrap();

        a.engine.set_carrier("lan1", true, t0, &mut a.bridge);
        b.engine.set_carrier("lan1", true, t0, &mut b.bridge);
        b.engine.set_carrier("lan2", true, t0, &mut b.bridge);
        c.engine.set_carrier("lan1", true, t0, &mut c.bridge);
        let ta = a.engine.tick(t0, &mut a.bridge);
        let tb = b.engine.tick(t0, &mut b.bridge);
        let tc = c.engine.tick(t0, &mut c.bridge);
        pump_pair(
            &mut a,
            "lan1",
            &mut b,
            "lan1",
            ta.tx_frames,
            tb.tx_frames.clone(),
            t0,
        );
        pump_pair(
            &mut b,
            "lan2",
            &mut c,
            "lan1",
            tb.tx_frames,
            tc.tx_frames,
            t0,
        );
        assert_eq!(a.engine.port_role("lan1"), Some(PortRole::Trunk));
        assert_eq!(b.engine.port_role("lan1"), Some(PortRole::Trunk));
        assert_eq!(b.engine.port_role("lan2"), Some(PortRole::Trunk));
        assert_eq!(c.engine.port_role("lan1"), Some(PortRole::Trunk));

        // A learns v2 (revoking C; only A and B remain authorized). B and C still hold v1.
        let v2 = wires_blob(&sk, "gossip", 2, &[&a, &b]);
        a.engine
            .update_wires(&v2, t0 + Duration::from_secs(1), &mut a.bridge)
            .unwrap();
        assert_eq!(b.engine.wires().version, 1);
        assert_eq!(c.engine.wires().version, 1);

        // Next announce from A carries wires_version=2; B pulls v2 over Noise and
        // immediately revokes C on lan2.
        let t1 = t0 + Duration::from_secs(2);
        let ta1 = a.engine.tick(t1, &mut a.bridge);
        pump_pair(
            &mut a,
            "lan1",
            &mut b,
            "lan1",
            ta1.tx_frames,
            Vec::new(),
            t1,
        );
        assert_eq!(b.engine.wires().version, 2);
        assert_eq!(b.engine.port_role("lan1"), Some(PortRole::Trunk));
        assert_eq!(b.engine.port_role("lan2"), Some(PortRole::Pending));

        // Next announce from B carries wires_version=2; C pulls v2 transitively too.
        let t2 = t0 + Duration::from_secs(3);
        let tb2 = b.engine.tick(t2, &mut b.bridge);
        pump_pair(
            &mut b,
            "lan2",
            &mut c,
            "lan1",
            tb2.tx_frames,
            Vec::new(),
            t2,
        );
        assert_eq!(c.engine.wires().version, 2);
    }

    #[test]
    fn root_election_tie_break_failover_ineligible_and_rogue_dhcp_alert() {
        let sk = SigningKey::from_bytes(&[0x60; 32]);
        let t0 = Instant::now();
        let mut a = make_node(
            &sk,
            "el",
            &["lan1"],
            AdoptionPolicy::Open,
            262_144,
            None,
            t0,
        );
        let mut b = make_node(
            &sk,
            "el",
            &["lan1"],
            AdoptionPolicy::Open,
            262_144,
            None,
            t0,
        );

        // Ensure `low` has strictly lower wire_id than `high`.
        if a.engine.config().identity.wire_id > b.engine.config().identity.wire_id {
            std::mem::swap(&mut a, &mut b);
        }
        let low_id = a.engine.config().identity.wire_id;
        let high_id = b.engine.config().identity.wire_id;

        let v1 = wires_blob(&sk, "el", 1, &[&a, &b]);
        a.engine.update_wires(&v1, t0, &mut a.bridge).unwrap();
        b.engine.update_wires(&v1, t0, &mut b.bridge).unwrap();

        // Both gain WAN -> both initially promote locally.
        assert_eq!(
            a.engine
                .set_wan_present(true, t0, &mut a.bridge)
                .gateway_actions,
            vec![GatewayAction::Promote]
        );
        assert_eq!(
            b.engine
                .set_wan_present(true, t0, &mut b.bridge)
                .gateway_actions,
            vec![GatewayAction::Promote]
        );

        // Connect them -> lower wire_id wins; higher withdraws and demotes!
        a.engine.set_carrier("lan1", true, t0, &mut a.bridge);
        b.engine.set_carrier("lan1", true, t0, &mut b.bridge);
        let ta = a.engine.tick(t0, &mut a.bridge);
        let tb = b.engine.tick(t0, &mut b.bridge);
        pump_pair(
            &mut a,
            "lan1",
            &mut b,
            "lan1",
            ta.tx_frames,
            tb.tx_frames,
            t0,
        );

        let t1 = t0 + Duration::from_secs(1);
        let ta1 = a.engine.tick(t1, &mut a.bridge);
        let tb1 = b.engine.tick(t1, &mut b.bridge);
        pump_pair(
            &mut a,
            "lan1",
            &mut b,
            "lan1",
            ta1.tx_frames,
            tb1.tx_frames,
            t1,
        );

        assert!(a.engine.is_root());
        assert_eq!(a.engine.root_id(), low_id);
        assert_eq!(a.engine.path_cost(), 0);
        assert!(!b.engine.is_root());
        assert_eq!(b.engine.root_id(), low_id);
        assert_eq!(b.engine.path_cost(), WIRED_LINK_COST);
        assert_ne!(high_id, low_id);

        // Rogue DHCP alert if non-root peer advertises FLAG_SERVING_DHCP.
        let rogue = HwAnnounce {
            flags: FLAG_SERVING_DHCP | FLAG_GATEWAY_ELIGIBLE,
            wire_id: high_id,
            root_id: high_id,
            site_id: site_id8("el"),
            path_cost: 0,
            wires_version: 1,
            hop_count: 0,
            path_len: 1,
            path: [high_id, [0; 6], [0; 6], [0; 6]],
        };
        let r_act = a
            .engine
            .handle_frame("lan1", &rogue.encode(), t1, &mut a.bridge);
        assert!(r_act.notifications.iter().any(|e| {
            e.method == "alert"
                && e.data["message"]
                    .as_str()
                    .is_some_and(|m| m.contains("rogue DHCP"))
        }));

        // Low's WAN drops -> High takes over as root!
        let a_drop = a
            .engine
            .set_wan_present(false, t0 + Duration::from_secs(2), &mut a.bridge);
        assert_eq!(a_drop.gateway_actions, vec![GatewayAction::Demote]);
        let t2 = t0 + Duration::from_secs(2);
        let ta2 = a.engine.tick(t2, &mut a.bridge);
        pump_pair(
            &mut a,
            "lan1",
            &mut b,
            "lan1",
            ta2.tx_frames,
            Vec::new(),
            t2,
        );
        assert!(b.engine.is_root());
        assert_eq!(b.engine.root_id(), high_id);
        assert!(!a.engine.is_root());
        assert_eq!(a.engine.root_id(), high_id);

        // Ineligible WIRE (<128 MiB) with WAN emits site fault and never self-elects.
        let mut small = make_node(&sk, "el", &["lan1"], AdoptionPolicy::Open, 65_536, None, t0);
        let s_act = small.engine.set_wan_present(true, t0, &mut small.bridge);
        assert!(!small.engine.is_root());
        assert!(s_act.gateway_actions.is_empty());
        assert!(s_act.notifications.iter().any(|e| e.method == "alert"));
    }

    #[test]
    fn handshake_rate_limit_and_negative_cache() {
        let sk = SigningKey::from_bytes(&[0x70; 32]);
        let t0 = Instant::now();
        let mut a = make_node(
            &sk,
            "rl",
            &["lan1"],
            AdoptionPolicy::Open,
            262_144,
            None,
            t0,
        );
        let mut b = make_node(
            &sk,
            "rl",
            &["lan2"],
            AdoptionPolicy::Open,
            262_144,
            None,
            t0,
        );
        if a.engine.config().identity.wire_id > b.engine.config().identity.wire_id {
            std::mem::swap(&mut a, &mut b);
        }
        let a_port = a.engine.config().ports[0].clone();
        let b_id = b.engine.config().identity.wire_id;

        a.engine.set_carrier(&a_port, true, t0, &mut a.bridge);
        let ann = b.engine.build_announce().encode();

        // First announce triggers port-name probe.
        let act1 = a.engine.handle_frame(&a_port, &ann, t0, &mut a.bridge);
        assert_eq!(act1.tx_frames.len(), 1);

        // Immediate second announce within 2s rate-limit is suppressed.
        let act2 = a.engine.handle_frame(
            &a_port,
            &ann,
            t0 + Duration::from_millis(500),
            &mut a.bridge,
        );
        assert!(act2.tx_frames.is_empty());

        // Inject corrupt handshake step 2 -> Failed + negative cache for 15 minutes.
        a.engine.record_handshake_failure(
            &a_port,
            b_id,
            None,
            "corrupt step 2",
            t0 + Duration::from_secs(1),
            &mut a.bridge,
            &mut EngineActions::default(),
        );
        assert_eq!(a.engine.port_role(&a_port), Some(PortRole::Failed));
        assert_eq!(
            a.bridge.state().get(&a_port),
            Some(&PortBridgeState::Quarantined)
        );

        // Still suppressed at +10 min.
        let act3 =
            a.engine
                .handle_frame(&a_port, &ann, t0 + Duration::from_secs(600), &mut a.bridge);
        assert!(act3.tx_frames.is_empty());

        // Allowed again after 15 min negative cache expiry.
        let act4 =
            a.engine
                .handle_frame(&a_port, &ann, t0 + Duration::from_secs(902), &mut a.bridge);
        assert_eq!(act4.tx_frames.len(), 1);
    }

    #[test]
    fn rekey_rotates_keys_and_preserves_session() {
        let sk = SigningKey::from_bytes(&[0x80; 32]);
        let t0 = Instant::now();
        let mut a = make_node(
            &sk,
            "rk",
            &["lan1"],
            AdoptionPolicy::Open,
            262_144,
            None,
            t0,
        );
        let mut b = make_node(
            &sk,
            "rk",
            &["lan2"],
            AdoptionPolicy::Open,
            262_144,
            None,
            t0,
        );
        let blob = wires_blob(&sk, "rk", 1, &[&a, &b]);
        a.engine.update_wires(&blob, t0, &mut a.bridge).unwrap();
        b.engine.update_wires(&blob, t0, &mut b.bridge).unwrap();

        a.engine.set_carrier("lan1", true, t0, &mut a.bridge);
        b.engine.set_carrier("lan2", true, t0, &mut b.bridge);
        let ta = a.engine.tick(t0, &mut a.bridge);
        let tb = b.engine.tick(t0, &mut b.bridge);
        pump_pair(
            &mut a,
            "lan1",
            &mut b,
            "lan2",
            ta.tx_frames,
            tb.tx_frames,
            t0,
        );
        assert_eq!(a.engine.port_role("lan1"), Some(PortRole::Trunk));

        // Advance to 1h rekey; both sides rotate keys and exchange pings cleanly.
        let t1 = t0 + Duration::from_secs(3600);
        let ta1 = a.engine.tick(t1, &mut a.bridge);
        let tb1 = b.engine.tick(t1, &mut b.bridge);
        pump_pair(
            &mut a,
            "lan1",
            &mut b,
            "lan2",
            ta1.tx_frames,
            tb1.tx_frames,
            t1,
        );

        assert_eq!(a.engine.port_role("lan1"), Some(PortRole::Trunk));
        assert_eq!(b.engine.port_role("lan2"), Some(PortRole::Trunk));
    }

    #[test]
    fn sole_gateway_marker_skips_redundant_promote() {
        let sk = SigningKey::from_bytes(&[0x90; 32]);
        let t0 = Instant::now();
        let mut n = make_node(
            &sk,
            "solo",
            &["lan1"],
            AdoptionPolicy::Open,
            262_144,
            None,
            t0,
        );
        n.engine.config.sole_gateway_active = true;
        let act = n.engine.set_wan_present(true, t0, &mut n.bridge);
        assert!(n.engine.is_root());
        assert!(act.gateway_actions.is_empty());
    }

    #[test]
    fn access_port_holds_down_10s_before_switching_to_trunk_and_strict_status_reports_unbridged() {
        let sk = SigningKey::from_bytes(&[0x95; 32]);
        let t0 = Instant::now();
        let mut a = make_node(
            &sk,
            "hd",
            &["lan1"],
            AdoptionPolicy::Open,
            262_144,
            None,
            t0,
        );
        let mut b = make_node(
            &sk,
            "hd",
            &["lan2"],
            AdoptionPolicy::Open,
            262_144,
            None,
            t0,
        );
        let blob = wires_blob(&sk, "hd", 1, &[&a, &b]);
        a.engine.update_wires(&blob, t0, &mut a.bridge).unwrap();
        b.engine.update_wires(&blob, t0, &mut b.bridge).unwrap();

        // A sees 2s silence -> becomes Access.
        a.engine.set_carrier("lan1", true, t0, &mut a.bridge);
        a.engine.tick(t0 + Duration::from_secs(2), &mut a.bridge);
        assert_eq!(a.engine.port_role("lan1"), Some(PortRole::Access));

        // Now B comes up and completes Noise XX with A at t=3s.
        let t1 = t0 + Duration::from_secs(3);
        b.engine.set_carrier("lan2", true, t1, &mut b.bridge);
        let ta = a.engine.tick(t1, &mut a.bridge);
        let tb = b.engine.tick(t1, &mut b.bridge);
        pump_pair(
            &mut a,
            "lan1",
            &mut b,
            "lan2",
            ta.tx_frames,
            tb.tx_frames,
            t1,
        );

        // A stays Access during 10s hold-down even though Noise auth succeeded.
        assert_eq!(a.engine.port_role("lan1"), Some(PortRole::Access));
        a.engine.tick(t1 + Duration::from_secs(9), &mut a.bridge);
        assert_eq!(a.engine.port_role("lan1"), Some(PortRole::Access));
        a.engine.tick(t1 + Duration::from_secs(10), &mut a.bridge);
        assert_eq!(a.engine.port_role("lan1"), Some(PortRole::Trunk));

        // In strict mode, status_json accurately reports bridged=false for unarmed pending peer.
        let mut s = make_node(
            &sk,
            "hd",
            &["lan1"],
            AdoptionPolicy::Strict,
            262_144,
            None,
            t0,
        );
        let mut u = make_node(
            &sk,
            "hd",
            &["lan2"],
            AdoptionPolicy::Strict,
            262_144,
            None,
            t0,
        );
        let only_s = wires_blob(&sk, "hd", 1, &[&s]);
        s.engine.update_wires(&only_s, t0, &mut s.bridge).unwrap();
        s.engine.set_carrier("lan1", true, t0, &mut s.bridge);
        u.engine.set_carrier("lan2", true, t0, &mut u.bridge);
        let ts = s.engine.tick(t0, &mut s.bridge);
        let tu = u.engine.tick(t0, &mut u.bridge);
        pump_pair(
            &mut s,
            "lan1",
            &mut u,
            "lan2",
            ts.tx_frames,
            tu.tx_frames,
            t0,
        );
        let st = s.engine.status_json(&s.bridge);
        assert_eq!(st["ports"]["lan1"]["role"], "pending");
        assert_eq!(st["ports"]["lan1"]["bridged"], false);
        assert_eq!(st["hop_count"], 0);
        assert!(st["parent_id"].is_null());
    }

    fn make_mesh_node(
        sk: &SigningKey,
        site: &str,
        ports: &[&str],
        adoption: AdoptionPolicy,
        now: Instant,
    ) -> Node {
        let mut node = make_node(sk, site, ports, adoption, 262_144, None, now);
        node.engine.config.meshing = true;
        node
    }

    /// Pumps queued frames across multiple nodes connected on specified `(node_idx, port)` links.
    fn pump_mesh(
        nodes: &mut [&mut Node],
        links: &[(usize, &str, usize, &str)],
        mut queues: Vec<Vec<(String, Vec<u8>)>>,
        now: Instant,
    ) -> Vec<Vec<FabricEvent>> {
        let mut events: Vec<Vec<FabricEvent>> = (0..nodes.len()).map(|_| Vec::new()).collect();
        for _ in 0..60 {
            if queues.iter().all(Vec::is_empty) {
                break;
            }
            let cur: Vec<_> = queues.iter_mut().map(std::mem::take).collect();
            for (src_idx, frames) in cur.into_iter().enumerate() {
                for (src_port, frame) in frames {
                    for &(a, pa, b, pb) in links {
                        let dst = if a == src_idx && pa == src_port {
                            Some((b, pb))
                        } else if b == src_idx && pb == src_port {
                            Some((a, pa))
                        } else {
                            None
                        };
                        if let Some((dst_idx, dst_port)) = dst {
                            let act = nodes[dst_idx].engine.handle_frame(
                                dst_port,
                                &frame,
                                now,
                                &mut nodes[dst_idx].bridge,
                            );
                            queues[dst_idx].extend(act.tx_frames);
                            events[dst_idx].extend(act.notifications);
                        }
                    }
                }
            }
        }
        events
    }

    #[test]
    fn wireless_boot_waits_5s_and_requires_meshing() {
        let sk = SigningKey::from_bytes(&[0xa0; 32]);
        let t0 = Instant::now();
        let parent = [0x11, 0x22, 0x33, 0x44, 0x55, 0x66];

        // With meshing disabled (§5.8), wireless status never triggers claim or wireless uplink.
        let mut off = make_node(
            &sk,
            "wl",
            &["lan1"],
            AdoptionPolicy::Open,
            262_144,
            None,
            t0,
        );
        off.engine.set_wireless_status(
            WirelessStatus {
                associated: true,
                parent_id: Some(parent),
                parent_cost: Some(50),
                parent_hop_count: 0,
                parent_path: vec![parent],
                root_id: Some(parent),
                sta_ifname: Some("bh-sta".to_string()),
            },
            t0,
            &mut off.bridge,
        );
        off.engine
            .tick(t0 + Duration::from_secs(10), &mut off.bridge);
        assert_eq!(off.engine.uplink_state(), UplinkState::Boot { since: t0 });
        assert_eq!(off.engine.path_cost(), PATH_COST_NONE);
        assert!(!off.engine.build_announce().has_flag(FLAG_WIRELESS_UPLINK));

        // With meshing enabled, BOOT waits 5 s before claiming into WIRELESS (§5.5).
        let mut n = make_mesh_node(&sk, "wl", &["lan1"], AdoptionPolicy::Open, t0);
        n.engine.set_wireless_status(
            WirelessStatus {
                associated: true,
                parent_id: Some(parent),
                parent_cost: Some(50),
                parent_hop_count: 0,
                parent_path: vec![parent],
                root_id: Some(parent),
                sta_ifname: Some("bh-sta".to_string()),
            },
            t0,
            &mut n.bridge,
        );
        n.engine
            .tick(t0 + Duration::from_millis(4999), &mut n.bridge);
        assert_eq!(n.engine.uplink_state(), UplinkState::Boot { since: t0 });
        assert_eq!(n.engine.path_cost(), PATH_COST_NONE);

        n.engine.tick(t0 + Duration::from_secs(5), &mut n.bridge);
        assert_eq!(
            n.engine.uplink_state(),
            UplinkState::Wireless {
                wired_stable_since: None
            }
        );
        assert!(!n.engine.is_root());
        assert_eq!(n.engine.root_id(), parent);
        assert_eq!(n.engine.path_cost(), 50 + WIRELESS_HOP_COST);
        assert!(!n.engine.wired_uplink());
        let ann = n.engine.build_announce();
        assert!(ann.has_flag(FLAG_WIRELESS_UPLINK));
        assert!(!ann.has_flag(FLAG_CLAIMING));
        assert_eq!(ann.path_len, 2);
        assert_eq!(ann.path[0], n.engine.config().identity.wire_id);
        assert_eq!(ann.path[1], parent);
        assert_eq!(ann.hop_count, 1);
        // Without Noise auth on bh-sta, Invariant 3 keeps bh-sta unbridged.
        assert_eq!(
            n.bridge.state().get("bh-sta"),
            Some(&PortBridgeState::Quarantined)
        );

        // status_json exposes Phase 4 fields including decodable vendor_ie_hex.
        let st = n.engine.status_json(&n.bridge);
        assert_eq!(st["uplink_state"], "wireless");
        assert_eq!(st["hop_count"], 1);
        assert_eq!(st["parent_id"], hex::encode(parent));
        assert_eq!(st["meshing"], true);
        assert_eq!(st["downstream_count"], 0);
        assert_eq!(st["wireless"]["associated"], true);
        assert_eq!(st["wireless"]["parent_id"], hex::encode(parent));
        assert_eq!(st["sta_ports"], serde_json::json!([]));
        let ie_bytes = hex::decode(st["vendor_ie_hex"].as_str().unwrap()).unwrap();
        assert_eq!(
            headwire_proto::dpp::decode_vendor_ie(&ie_bytes).unwrap(),
            ann
        );
    }

    #[test]
    fn three_node_wired_segment_claim_tie_break_lowest_wins() {
        let sk = SigningKey::from_bytes(&[0xa1; 32]);
        let t0 = Instant::now();
        let mut ap = make_mesh_node(&sk, "clm", &["lan1"], AdoptionPolicy::Open, t0);
        let n1 = make_mesh_node(&sk, "clm", &["lan1", "lan2"], AdoptionPolicy::Open, t0);
        let n2 = make_mesh_node(&sk, "clm", &["lan1", "lan2"], AdoptionPolicy::Open, t0);
        let n3 = make_mesh_node(&sk, "clm", &["lan1", "lan2"], AdoptionPolicy::Open, t0);

        // Sort n1 < n2 < n3 by wire_id so rank(n1)=0, rank(n2)=1, rank(n3)=2.
        let mut trio = [n1, n2, n3];
        trio.sort_by_key(|n| n.engine.config().identity.wire_id);
        let [mut low, mut mid, mut high] = trio;
        let low_id = low.engine.config().identity.wire_id;
        let mid_id = mid.engine.config().identity.wire_id;
        let high_id = high.engine.config().identity.wire_id;
        assert!(low_id < mid_id && mid_id < high_id);

        let ap_id = ap.engine.config().identity.wire_id;
        let blob = wires_blob(&sk, "clm", 1, &[&ap, &low, &mid, &high]);
        for n in [&mut ap, &mut low, &mut mid, &mut high] {
            n.engine.update_wires(&blob, t0, &mut n.bridge).unwrap();
        }
        ap.engine.set_wan_present(true, t0, &mut ap.bridge);

        // Connect low/mid/high in a wired triangle (no wired path to AP).
        for n in [&mut low, &mut mid, &mut high] {
            n.engine.set_carrier("lan1", true, t0, &mut n.bridge);
            n.engine.set_carrier("lan2", true, t0, &mut n.bridge);
        }
        let wired_links = [
            (0, "lan1", 1, "lan1"),
            (1, "lan2", 2, "lan1"),
            (2, "lan2", 0, "lan2"),
        ];
        let q0 = vec![
            low.engine.tick(t0, &mut low.bridge).tx_frames,
            mid.engine.tick(t0, &mut mid.bridge).tx_frames,
            high.engine.tick(t0, &mut high.bridge).tx_frames,
        ];
        pump_mesh(&mut [&mut low, &mut mid, &mut high], &wired_links, q0, t0);
        assert_eq!(low.engine.port_role("lan1"), Some(PortRole::Trunk));
        assert_eq!(mid.engine.port_role("lan1"), Some(PortRole::Trunk));
        assert_eq!(high.engine.port_role("lan2"), Some(PortRole::Trunk));

        // All three hold hot-standby bh-sta associations to AP (with Noise XX authenticated).
        let wl_status = WirelessStatus {
            associated: true,
            parent_id: Some(ap_id),
            parent_cost: Some(0),
            parent_hop_count: 0,
            parent_path: vec![ap_id],
            root_id: Some(ap_id),
            sta_ifname: Some("bh-sta".to_string()),
        };
        for (idx, n) in [&mut low, &mut mid, &mut high].into_iter().enumerate() {
            let ap_sta = format!("bh-sta{idx}");
            ap.engine.add_sta_port(&ap_sta, t0, &mut ap.bridge).unwrap();
            n.engine
                .set_wireless_status(wl_status.clone(), t0, &mut n.bridge);
            let ta = ap.engine.tick(t0, &mut ap.bridge);
            let tn = n.engine.tick(t0, &mut n.bridge);
            pump_pair(
                &mut ap,
                &ap_sta,
                n,
                "bh-sta",
                ta.tx_frames,
                tn.tx_frames,
                t0,
            );
            assert_eq!(n.engine.port_role("bh-sta"), Some(PortRole::Standby));
            assert_eq!(
                n.bridge.state().get("bh-sta"),
                Some(&PortBridgeState::Quarantined)
            );
        }

        // At t0 + 5s: low (rank 0, defer 0ms) immediately wins CLAIM -> WIRELESS and bridges bh-sta;
        // mid (rank 1, defer 200ms) and high (rank 2, defer 400ms) enter CLAIM with FLAG_CLAIMING.
        let t5 = t0 + Duration::from_secs(5);
        let q_mid = mid.engine.tick(t5, &mut mid.bridge).tx_frames;
        let q_high = high.engine.tick(t5, &mut high.bridge).tx_frames;
        assert_eq!(
            mid.engine.uplink_state(),
            UplinkState::Claim {
                started: t5,
                defer: Duration::from_millis(200)
            }
        );
        assert_eq!(
            high.engine.uplink_state(),
            UplinkState::Claim {
                started: t5,
                defer: Duration::from_millis(400)
            }
        );
        assert!(mid.engine.build_announce().has_flag(FLAG_CLAIMING));
        assert!(high.engine.build_announce().has_flag(FLAG_CLAIMING));
        assert_eq!(
            mid.bridge.state().get("bh-sta"),
            Some(&PortBridgeState::Quarantined)
        );
        assert_eq!(
            high.bridge.state().get("bh-sta"),
            Some(&PortBridgeState::Quarantined)
        );

        let q_low = low.engine.tick(t5, &mut low.bridge).tx_frames;
        assert_eq!(
            low.engine.uplink_state(),
            UplinkState::Wireless {
                wired_stable_since: None
            }
        );
        assert_eq!(
            low.bridge.state().get("bh-sta"),
            Some(&PortBridgeState::WirelessTrunk {
                vlans: vec![10, 20, 99],
                mgmt_vlan: 99,
                is_ap_sta: false
            })
        );

        // Deliver low's finite wireless cost on the wired segment -> mid & high abort to WIRED!
        pump_mesh(
            &mut [&mut low, &mut mid, &mut high],
            &wired_links,
            vec![q_low, q_mid, q_high],
            t5,
        );
        assert_eq!(mid.engine.uplink_state(), UplinkState::Wired);
        assert_eq!(high.engine.uplink_state(), UplinkState::Wired);
        assert_eq!(low.engine.path_cost(), WIRELESS_HOP_COST);
        assert_eq!(mid.engine.path_cost(), WIRELESS_HOP_COST + WIRED_HOP_COST);
        assert_eq!(high.engine.path_cost(), WIRELESS_HOP_COST + WIRED_HOP_COST);
        assert_eq!(mid.engine.port_role("bh-sta"), Some(PortRole::Standby));
        assert_eq!(high.engine.port_role("bh-sta"), Some(PortRole::Standby));
        assert_eq!(
            mid.bridge.state().get("bh-sta"),
            Some(&PortBridgeState::Quarantined)
        );
        assert_eq!(
            high.bridge.state().get("bh-sta"),
            Some(&PortBridgeState::Quarantined)
        );
    }

    #[test]
    fn immediate_wired_to_wireless_failover_hot_standby_and_30s_failback_with_reset() {
        let sk = SigningKey::from_bytes(&[0xa2; 32]);
        let t0 = Instant::now();
        // Exercise both wire_id orderings so both gw-initiated and leaf-initiated
        // Noise handshakes on the recovered wired link are deterministically covered.
        for gw_is_initiator in [true, false] {
            let a = make_mesh_node(&sk, "fb", &["lan1"], AdoptionPolicy::Open, t0);
            let b = make_mesh_node(&sk, "fb", &["lan1"], AdoptionPolicy::Open, t0);
            let (mut gw, mut leaf) = if (a.engine.config().identity.wire_id
                < b.engine.config().identity.wire_id)
                == gw_is_initiator
            {
                (a, b)
            } else {
                (b, a)
            };
            let blob = wires_blob(&sk, "fb", 1, &[&gw, &leaf]);
            gw.engine.update_wires(&blob, t0, &mut gw.bridge).unwrap();
            leaf.engine
                .update_wires(&blob, t0, &mut leaf.bridge)
                .unwrap();
            gw.engine.set_wan_present(true, t0, &mut gw.bridge);
            let gw_id = gw.engine.config().identity.wire_id;

            // Bring up wired link first -> leaf enters WIRED.
            gw.engine.set_carrier("lan1", true, t0, &mut gw.bridge);
            leaf.engine.set_carrier("lan1", true, t0, &mut leaf.bridge);
            let tgw = gw.engine.tick(t0, &mut gw.bridge);
            let tleaf = leaf.engine.tick(t0, &mut leaf.bridge);
            pump_pair(
                &mut gw,
                "lan1",
                &mut leaf,
                "lan1",
                tgw.tx_frames,
                tleaf.tx_frames,
                t0,
            );
            assert_eq!(leaf.engine.uplink_state(), UplinkState::Wired);
            assert!(leaf.engine.wired_uplink());

            // Establish hot-standby bh-sta Noise XX session while unbridged in WIRED mode.
            gw.engine.add_sta_port("wds0", t0, &mut gw.bridge).unwrap();
            leaf.engine.set_wireless_status(
                WirelessStatus {
                    associated: true,
                    parent_id: Some(gw_id),
                    parent_cost: Some(0),
                    parent_hop_count: 0,
                    parent_path: vec![gw_id],
                    root_id: Some(gw_id),
                    sta_ifname: Some("bh-sta".to_string()),
                },
                t0,
                &mut leaf.bridge,
            );
            let tgw_s = gw.engine.tick(t0, &mut gw.bridge);
            let tleaf_s = leaf.engine.tick(t0, &mut leaf.bridge);
            pump_pair(
                &mut gw,
                "wds0",
                &mut leaf,
                "bh-sta",
                tgw_s.tx_frames,
                tleaf_s.tx_frames,
                t0,
            );
            assert_eq!(leaf.engine.port_role("bh-sta"), Some(PortRole::Standby));
            assert_eq!(
                leaf.bridge.state().get("bh-sta"),
                Some(&PortBridgeState::Quarantined)
            );
            let standby_sid = leaf.engine.ports["bh-sta"]
                .session
                .as_ref()
                .unwrap()
                .session_id;

            // 10 s heartbeat runs on unbridged hot-standby bh-sta and keeps the session alive.
            let t10 = t0 + Duration::from_secs(10);
            let tgw_hb = gw.engine.tick(t10, &mut gw.bridge);
            let tleaf_hb = leaf.engine.tick(t10, &mut leaf.bridge);
            pump_pair(
                &mut gw,
                "wds0",
                &mut leaf,
                "bh-sta",
                tgw_hb.tx_frames,
                tleaf_hb.tx_frames,
                t10,
            );
            assert_eq!(leaf.engine.port_role("bh-sta"), Some(PortRole::Standby));
            assert_eq!(
                leaf.engine.ports["bh-sta"]
                    .session
                    .as_ref()
                    .unwrap()
                    .missed_heartbeats,
                0
            );

            // Wired carrier drops on both ends -> IMMEDIATE (0 s) failover to WIRELESS, bridging
            // bh-sta using the exact same Noise session (zero re-handshake!), and emitting
            // wired_to_wireless.
            let t11 = t0 + Duration::from_secs(11);
            let fail_act = leaf
                .engine
                .set_carrier("lan1", false, t11, &mut leaf.bridge);
            gw.engine.set_carrier("lan1", false, t11, &mut gw.bridge);
            assert_eq!(
                leaf.engine.uplink_state(),
                UplinkState::Wireless {
                    wired_stable_since: None
                }
            );
            assert_eq!(
                leaf.bridge.state().get("bh-sta"),
                Some(&PortBridgeState::WirelessTrunk {
                    vlans: vec![10, 20, 99],
                    mgmt_vlan: 99,
                    is_ap_sta: false
                })
            );
            assert_eq!(
                leaf.engine.ports["bh-sta"]
                    .session
                    .as_ref()
                    .unwrap()
                    .session_id,
                standby_sid
            );
            assert!(fail_act.notifications.iter().any(|e| {
                e.method == "alert"
                    && e.data["message"]
                        .as_str()
                        .is_some_and(|m| m.contains("wired_to_wireless"))
            }));

            // Wired link returns at t20 -> starts 30 s stability timer (stays WIRELESS).
            let t20 = t0 + Duration::from_secs(20);
            leaf.engine.set_carrier("lan1", true, t20, &mut leaf.bridge);
            gw.engine.set_carrier("lan1", true, t20, &mut gw.bridge);
            let tgw_r = gw.engine.tick(t20, &mut gw.bridge);
            let tleaf_r = leaf.engine.tick(t20, &mut leaf.bridge);
            pump_pair(
                &mut gw,
                "lan1",
                &mut leaf,
                "lan1",
                tgw_r.tx_frames,
                tleaf_r.tx_frames,
                t20,
            );
            assert_eq!(
                leaf.engine.uplink_state(),
                UplinkState::Wireless {
                    wired_stable_since: Some(t20)
                }
            );

            // Blip at t40 (20 s into stability window) resets wired_stable_since to None.
            let t40 = t0 + Duration::from_secs(40);
            leaf.engine
                .set_carrier("lan1", false, t40, &mut leaf.bridge);
            gw.engine.set_carrier("lan1", false, t40, &mut gw.bridge);
            assert_eq!(
                leaf.engine.uplink_state(),
                UplinkState::Wireless {
                    wired_stable_since: None
                }
            );

            // Wired returns again at t45 -> 29 s later still WIRELESS; at 30 s fails back to WIRED,
            // unbridging bh-sta while keeping its hot-standby Noise session alive!
            let t45 = t0 + Duration::from_secs(45);
            leaf.engine.set_carrier("lan1", true, t45, &mut leaf.bridge);
            gw.engine.set_carrier("lan1", true, t45, &mut gw.bridge);
            let tgw_r2 = gw.engine.tick(t45, &mut gw.bridge);
            let tleaf_r2 = leaf.engine.tick(t45, &mut leaf.bridge);
            pump_pair(
                &mut gw,
                "lan1",
                &mut leaf,
                "lan1",
                tgw_r2.tx_frames,
                tleaf_r2.tx_frames,
                t45,
            );
            leaf.engine
                .tick(t45 + Duration::from_secs(29), &mut leaf.bridge);
            assert!(matches!(
                leaf.engine.uplink_state(),
                UplinkState::Wireless { .. }
            ));
            leaf.engine
                .tick(t45 + Duration::from_secs(30), &mut leaf.bridge);
            assert_eq!(leaf.engine.uplink_state(), UplinkState::Wired);
            assert!(leaf.engine.wired_uplink());
            assert_eq!(leaf.engine.port_role("bh-sta"), Some(PortRole::Standby));
            assert_eq!(
                leaf.bridge.state().get("bh-sta"),
                Some(&PortBridgeState::Quarantined)
            );
            assert_eq!(
                leaf.engine.ports["bh-sta"]
                    .session
                    .as_ref()
                    .unwrap()
                    .session_id,
                standby_sid
            );
        }
    }

    #[test]
    fn wireless_path_vector_loop_rejection_and_two_hop_cap() {
        let sk = SigningKey::from_bytes(&[0xa3; 32]);
        let t0 = Instant::now();
        let mut n = make_mesh_node(&sk, "pv", &["lan1"], AdoptionPolicy::Open, t0);
        let self_id = n.engine.config().identity.wire_id;
        let root = [0x01; 6];
        let p1 = [0x02; 6];

        // Loop: parent_path contains self_id -> rejected even after 5 s.
        n.engine.set_wireless_status(
            WirelessStatus {
                associated: true,
                parent_id: Some(p1),
                parent_cost: Some(WIRELESS_HOP_COST),
                parent_hop_count: 1,
                parent_path: vec![p1, self_id, root],
                root_id: Some(root),
                sta_ifname: Some("bh-sta".to_string()),
            },
            t0,
            &mut n.bridge,
        );
        n.engine.tick(t0 + Duration::from_secs(6), &mut n.bridge);
        assert_eq!(n.engine.path_cost(), PATH_COST_NONE);
        assert!(!matches!(
            n.engine.uplink_state(),
            UplinkState::Wireless { .. }
        ));

        // 2-hop cap: parent already at hop 2 -> child would be hop 3 -> rejected.
        n.engine.set_wireless_status(
            WirelessStatus {
                associated: true,
                parent_id: Some(p1),
                parent_cost: Some(2 * WIRELESS_HOP_COST),
                parent_hop_count: MAX_WIRELESS_HOPS,
                parent_path: vec![p1, [0x03; 6], root],
                root_id: Some(root),
                sta_ifname: Some("bh-sta".to_string()),
            },
            t0,
            &mut n.bridge,
        );
        n.engine.tick(t0 + Duration::from_secs(12), &mut n.bridge);
        assert_eq!(n.engine.path_cost(), PATH_COST_NONE);

        // Hop 1 parent (child becomes hop 2) -> accepted with path [self, p1, root].
        n.engine.set_wireless_status(
            WirelessStatus {
                associated: true,
                parent_id: Some(p1),
                parent_cost: Some(WIRELESS_HOP_COST),
                parent_hop_count: 1,
                parent_path: vec![p1, root],
                root_id: Some(root),
                sta_ifname: Some("bh-sta".to_string()),
            },
            t0,
            &mut n.bridge,
        );
        n.engine.tick(t0 + Duration::from_secs(18), &mut n.bridge);
        assert_eq!(n.engine.root_id(), root);
        assert_eq!(n.engine.path_cost(), 2 * WIRELESS_HOP_COST);
        let ann = n.engine.build_announce();
        assert_eq!(ann.hop_count, 2);
        assert_eq!(ann.path_len, 3);
        assert_eq!(&ann.path[..3], &[self_id, p1, root]);
        let st = n.engine.status_json(&n.bridge);
        assert_eq!(st["hop_count"], 2);
        assert_eq!(st["parent_id"], hex::encode(p1));
    }

    #[test]
    fn per_sta_4addr_netdev_quarantines_authenticates_and_tracks_downstream_count() {
        let sk = SigningKey::from_bytes(&[0xa4; 32]);
        let t0 = Instant::now();
        let mut ap = make_mesh_node(&sk, "ap", &["lan1"], AdoptionPolicy::Open, t0);
        let mut sta_ok = make_mesh_node(&sk, "ap", &[], AdoptionPolicy::Open, t0);
        let mut sta_unauth = make_mesh_node(&sk, "ap", &[], AdoptionPolicy::Open, t0);

        let blob = wires_blob(&sk, "ap", 1, &[&ap, &sta_ok]);
        ap.engine.update_wires(&blob, t0, &mut ap.bridge).unwrap();
        sta_ok
            .engine
            .update_wires(&blob, t0, &mut sta_ok.bridge)
            .unwrap();
        ap.engine.set_wan_present(true, t0, &mut ap.bridge);
        let ap_id = ap.engine.config().identity.wire_id;

        // Add per-STA netdev -> starts quarantined (never bridged before auth!).
        ap.engine
            .add_sta_port("bh-ap.sta1", t0, &mut ap.bridge)
            .unwrap();
        assert_eq!(
            ap.bridge.state().get("bh-ap.sta1"),
            Some(&PortBridgeState::Quarantined)
        );
        assert_eq!(ap.engine.downstream_count(), 0);
        // After >2 s silence, wireless AP STA netdev must NEVER become Access.
        ap.engine.tick(t0 + Duration::from_secs(5), &mut ap.bridge);
        assert_eq!(
            ap.engine.port_role("bh-ap.sta1"),
            Some(PortRole::Quarantined)
        );

        // Authenticate sta_ok -> WirelessTrunk { is_ap_sta: true } and downstream_count == 1.
        sta_ok.engine.set_wireless_status(
            WirelessStatus {
                associated: true,
                parent_id: Some(ap_id),
                parent_cost: Some(0),
                parent_hop_count: 0,
                parent_path: vec![ap_id],
                root_id: Some(ap_id),
                sta_ifname: Some("bh-sta".to_string()),
            },
            t0,
            &mut sta_ok.bridge,
        );
        let t_ap = ap.engine.tick(t0 + Duration::from_secs(6), &mut ap.bridge);
        let t_ok = sta_ok
            .engine
            .tick(t0 + Duration::from_secs(6), &mut sta_ok.bridge);
        pump_pair(
            &mut ap,
            "bh-ap.sta1",
            &mut sta_ok,
            "bh-sta",
            t_ap.tx_frames,
            t_ok.tx_frames,
            t0 + Duration::from_secs(6),
        );
        assert_eq!(ap.engine.port_role("bh-ap.sta1"), Some(PortRole::Trunk));
        assert_eq!(
            ap.bridge.state().get("bh-ap.sta1"),
            Some(&PortBridgeState::WirelessTrunk {
                vlans: vec![10, 20, 99],
                mgmt_vlan: 99,
                is_ap_sta: true
            })
        );
        assert_eq!(ap.engine.downstream_count(), 1);
        assert_eq!(ap.engine.sta_ports(), vec!["bh-ap.sta1"]);

        // Unauthorized STA on second netdev -> Pending (isolated mgmt VLAN only), downstream_count stays 1.
        ap.engine
            .add_sta_port("bh-ap.sta2", t0 + Duration::from_secs(7), &mut ap.bridge)
            .unwrap();
        sta_unauth.engine.set_wireless_status(
            WirelessStatus {
                associated: true,
                parent_id: Some(ap_id),
                parent_cost: Some(0),
                parent_hop_count: 0,
                parent_path: vec![ap_id],
                root_id: Some(ap_id),
                sta_ifname: Some("bh-sta".to_string()),
            },
            t0 + Duration::from_secs(7),
            &mut sta_unauth.bridge,
        );
        let t_ap2 = ap.engine.tick(t0 + Duration::from_secs(7), &mut ap.bridge);
        let t_u = sta_unauth
            .engine
            .tick(t0 + Duration::from_secs(7), &mut sta_unauth.bridge);
        pump_pair(
            &mut ap,
            "bh-ap.sta2",
            &mut sta_unauth,
            "bh-sta",
            t_ap2.tx_frames,
            t_u.tx_frames,
            t0 + Duration::from_secs(7),
        );
        assert_eq!(ap.engine.port_role("bh-ap.sta2"), Some(PortRole::Pending));
        assert_eq!(
            ap.bridge.state().get("bh-ap.sta2"),
            Some(&PortBridgeState::Pending {
                mgmt_vlan: 99,
                isolated: true
            })
        );
        assert_eq!(ap.engine.downstream_count(), 1);

        // Removing authorized STA netdev quarantines it and decrements downstream_count.
        ap.engine
            .remove_sta_port("bh-ap.sta1", t0 + Duration::from_secs(8), &mut ap.bridge)
            .unwrap();
        assert_eq!(
            ap.bridge.state().get("bh-ap.sta1"),
            Some(&PortBridgeState::Quarantined)
        );
        assert_eq!(ap.engine.downstream_count(), 0);
        assert_eq!(ap.engine.sta_ports(), vec!["bh-ap.sta2"]);
    }

    #[test]
    fn malformed_handshake_step1_does_not_drop_active_trunk() {
        let sk = SigningKey::from_bytes(&[0xb0; 32]);
        let t0 = Instant::now();
        let mut init = make_node(
            &sk,
            "hs1",
            &["lan1"],
            AdoptionPolicy::Open,
            262_144,
            None,
            t0,
        );
        let mut resp = make_node(
            &sk,
            "hs1",
            &["lan2"],
            AdoptionPolicy::Open,
            262_144,
            None,
            t0,
        );
        let mut init_port = "lan1";
        let mut resp_port = "lan2";
        if init.engine.config().identity.wire_id > resp.engine.config().identity.wire_id {
            std::mem::swap(&mut init, &mut resp);
            std::mem::swap(&mut init_port, &mut resp_port);
        }
        let blob = wires_blob(&sk, "hs1", 1, &[&init, &resp]);
        init.engine
            .update_wires(&blob, t0, &mut init.bridge)
            .unwrap();
        resp.engine
            .update_wires(&blob, t0, &mut resp.bridge)
            .unwrap();

        init.engine
            .set_carrier(init_port, true, t0, &mut init.bridge);
        resp.engine
            .set_carrier(resp_port, true, t0, &mut resp.bridge);
        let ti = init.engine.tick(t0, &mut init.bridge);
        let tr = resp.engine.tick(t0, &mut resp.bridge);
        pump_pair(
            &mut init,
            init_port,
            &mut resp,
            resp_port,
            ti.tx_frames,
            tr.tx_frames,
            t0,
        );
        assert_eq!(resp.engine.port_role(resp_port), Some(PortRole::Trunk));

        let sid = resp.engine.ports[resp_port]
            .session
            .as_ref()
            .unwrap()
            .session_id;
        let bad_step1 = LinkFrame::Handshake {
            session_id: sid.wrapping_add(1),
            step: 1,
            sender_wire_id: init.engine.config().identity.wire_id,
            sender_port: init_port.to_string(),
            payload: vec![0xde; 32],
        }
        .encode()
        .unwrap();

        let act = resp
            .engine
            .handle_frame(resp_port, &bad_step1, t0, &mut resp.bridge);
        assert!(act.tx_frames.is_empty());
        assert_eq!(resp.engine.port_role(resp_port), Some(PortRole::Trunk));
        assert!(resp.engine.ports[resp_port].session.is_some());
        assert_eq!(
            resp.bridge.state().get(resp_port),
            Some(&PortBridgeState::Trunk {
                vlans: vec![10, 20, 99],
                mgmt_vlan: 99,
            })
        );
    }

    #[test]
    fn single_corrupt_transport_frame_does_not_drop_active_trunk() {
        let sk = SigningKey::from_bytes(&[0xb1; 32]);
        let t0 = Instant::now();
        let mut a = make_node(
            &sk,
            "ct",
            &["lan1"],
            AdoptionPolicy::Open,
            262_144,
            None,
            t0,
        );
        let mut b = make_node(
            &sk,
            "ct",
            &["lan2"],
            AdoptionPolicy::Open,
            262_144,
            None,
            t0,
        );
        let blob = wires_blob(&sk, "ct", 1, &[&a, &b]);
        a.engine.update_wires(&blob, t0, &mut a.bridge).unwrap();
        b.engine.update_wires(&blob, t0, &mut b.bridge).unwrap();

        a.engine.set_carrier("lan1", true, t0, &mut a.bridge);
        b.engine.set_carrier("lan2", true, t0, &mut b.bridge);
        let ta = a.engine.tick(t0, &mut a.bridge);
        let tb = b.engine.tick(t0, &mut b.bridge);
        pump_pair(
            &mut a,
            "lan1",
            &mut b,
            "lan2",
            ta.tx_frames,
            tb.tx_frames,
            t0,
        );
        assert_eq!(a.engine.port_role("lan1"), Some(PortRole::Trunk));

        let sid = a.engine.ports["lan1"].session.as_ref().unwrap().session_id;
        let b_id = b.engine.config().identity.wire_id;
        let corrupt = LinkFrame::Transport {
            session_id: sid,
            sender_wire_id: b_id,
            ciphertext: vec![0xaa; 32],
        }
        .encode()
        .unwrap();

        // Single corrupt frame drops cleanly without tearing down the trunk.
        a.engine.handle_frame("lan1", &corrupt, t0, &mut a.bridge);
        assert_eq!(a.engine.port_role("lan1"), Some(PortRole::Trunk));
        assert_eq!(
            a.engine.ports["lan1"]
                .session
                .as_ref()
                .unwrap()
                .consecutive_decrypt_failures,
            1
        );

        // Up to threshold - 1 consecutive failures still keep the trunk alive.
        for expected in 2..MAX_CONSECUTIVE_DECRYPT_FAILURES {
            a.engine.handle_frame("lan1", &corrupt, t0, &mut a.bridge);
            assert_eq!(a.engine.port_role("lan1"), Some(PortRole::Trunk));
            assert_eq!(
                a.engine.ports["lan1"]
                    .session
                    .as_ref()
                    .unwrap()
                    .consecutive_decrypt_failures,
                expected
            );
        }

        // Valid heartbeat exchange resets consecutive failure counter back to 0.
        let t10 = t0 + Duration::from_secs(10);
        let ta10 = a.engine.tick(t10, &mut a.bridge);
        let tb10 = b.engine.tick(t10, &mut b.bridge);
        pump_pair(
            &mut a,
            "lan1",
            &mut b,
            "lan2",
            ta10.tx_frames,
            tb10.tx_frames,
            t10,
        );
        assert_eq!(a.engine.port_role("lan1"), Some(PortRole::Trunk));
        assert_eq!(
            a.engine.ports["lan1"]
                .session
                .as_ref()
                .unwrap()
                .consecutive_decrypt_failures,
            0
        );

        // Reaching MAX_CONSECUTIVE_DECRYPT_FAILURES consecutive bad frames quarantines the port.
        for _ in 0..MAX_CONSECUTIVE_DECRYPT_FAILURES {
            a.engine.handle_frame("lan1", &corrupt, t10, &mut a.bridge);
        }
        assert_eq!(a.engine.port_role("lan1"), Some(PortRole::Quarantined));
        assert!(a.engine.ports["lan1"].session.is_none());
        assert_eq!(
            a.bridge.state().get("lan1"),
            Some(&PortBridgeState::Quarantined)
        );
    }

    #[test]
    fn spoofed_handshake_failure_on_port_a_does_not_poison_port_b() {
        let sk = SigningKey::from_bytes(&[0xb2; 32]);
        let t0 = Instant::now();
        let mut a = make_node(
            &sk,
            "neg",
            &["lan1", "lan2"],
            AdoptionPolicy::Open,
            262_144,
            None,
            t0,
        );
        let mut b = make_node(
            &sk,
            "neg",
            &["lan3"],
            AdoptionPolicy::Open,
            262_144,
            None,
            t0,
        );
        if a.engine.config().identity.wire_id > b.engine.config().identity.wire_id {
            std::mem::swap(&mut a, &mut b);
            let mut a_ports = a.engine.config().ports.clone();
            if a_ports.len() < 2 {
                // Ensure `a` is the dual-port initiator.
                a_ports = vec!["lan1".to_string(), "lan2".to_string()];
                let mut cfg = a.engine.config().clone();
                cfg.ports = a_ports;
                a.engine.apply_reloaded_config(cfg, t0, &mut a.bridge);
            }
        }
        let b_id = b.engine.config().identity.wire_id;
        a.engine.set_carrier("lan1", true, t0, &mut a.bridge);
        a.engine.set_carrier("lan2", true, t0, &mut a.bridge);

        // Poison b_id on port lan1 only.
        a.engine.record_handshake_failure(
            "lan1",
            b_id,
            None,
            "spoofed failure",
            t0,
            &mut a.bridge,
            &mut EngineActions::default(),
        );
        let ann = b.engine.build_announce().encode();

        // Suppressed on lan1...
        let act_lan1 = a.engine.handle_frame("lan1", &ann, t0, &mut a.bridge);
        assert!(act_lan1.tx_frames.is_empty());

        // ...but still initiates normally on lan2.
        let act_lan2 = a.engine.handle_frame("lan2", &ann, t0, &mut a.bridge);
        assert_eq!(act_lan2.tx_frames.len(), 1);

        // Per-port negative cache stays bounded at MAX_NEG_CACHE_ENTRIES.
        for i in 0..(MAX_NEG_CACHE_ENTRIES + 20) {
            let fake_id = [0xaa, 0xbb, 0, 0, (i >> 8) as u8, i as u8];
            a.engine.record_handshake_failure(
                "lan1",
                fake_id,
                None,
                "flood",
                t0 + Duration::from_millis(i as u64),
                &mut a.bridge,
                &mut EngineActions::default(),
            );
        }
        let lan1_entries = a
            .engine
            .neg_cache_ids
            .keys()
            .filter(|(p, _)| p == "lan1")
            .count();
        assert_eq!(lan1_entries, MAX_NEG_CACHE_ENTRIES);
    }

    #[test]
    fn rogue_dhcp_flood_caps_tracked_entries_and_quarantine_rate_limits() {
        let sk = SigningKey::from_bytes(&[0xb3; 32]);
        let t0 = Instant::now();
        let mut n = make_node(
            &sk,
            "fld",
            &["lan1", "lan2"],
            AdoptionPolicy::Open,
            262_144,
            None,
            t0,
        );
        let site = site_id8("fld");

        // Promote lan1 to Access so announcements bypass quarantine rate limiting
        // and directly exercise the rogue_dhcp_reported cap.
        n.engine.set_carrier("lan1", true, t0, &mut n.bridge);
        let t2 = t0 + Duration::from_secs(2);
        n.engine.tick(t2, &mut n.bridge);
        assert_eq!(n.engine.port_role("lan1"), Some(PortRole::Access));

        for i in 0u16..200 {
            let wid = [0xde, 0xad, 0x00, 0x01, (i >> 8) as u8, i as u8];
            let ann = HwAnnounce {
                flags: FLAG_SERVING_DHCP | FLAG_GATEWAY_ELIGIBLE,
                wire_id: wid,
                root_id: wid,
                site_id: site,
                path_cost: 0,
                wires_version: 1,
                hop_count: 0,
                path_len: 1,
                path: [wid, [0; 6], [0; 6], [0; 6]],
            };
            n.engine
                .handle_frame("lan1", &ann.encode(), t2, &mut n.bridge);
        }
        assert!(n.engine.rogue_dhcp_reported.len() <= MAX_ROGUE_DHCP_TRACKED);
        assert_eq!(n.engine.rogue_dhcp_reported.len(), MAX_ROGUE_DHCP_TRACKED);
        assert!(n.engine.alerts().len() <= MAX_ALERTS);

        // On quarantined port lan2, >10 announcements within 1 s are dropped cheaply.
        n.engine.set_carrier("lan2", true, t2, &mut n.bridge);
        assert_eq!(n.engine.port_role("lan2"), Some(PortRole::Quarantined));
        for i in 0u16..50 {
            let wid = [0xfe, 0xed, 0x00, 0x02, (i >> 8) as u8, i as u8];
            let ann = HwAnnounce {
                flags: FLAG_GATEWAY_ELIGIBLE,
                wire_id: wid,
                root_id: wid,
                site_id: site,
                path_cost: 0,
                wires_version: 1,
                hop_count: 0,
                path_len: 1,
                path: [wid, [0; 6], [0; 6], [0; 6]],
            };
            n.engine
                .handle_frame("lan2", &ann.encode(), t2, &mut n.bridge);
        }
        let last_seen = n.engine.ports["lan2"]
            .last_announce
            .as_ref()
            .unwrap()
            .0
            .wire_id;
        assert_eq!(
            last_seen,
            [
                0xfe,
                0xed,
                0x00,
                0x02,
                0x00,
                (MAX_QUARANTINED_ANNOUNCES_PER_SEC - 1) as u8
            ]
        );
    }

    #[test]
    fn forged_announce_valid_site_unenrolled_key_denied_trunk() {
        let sk = SigningKey::from_bytes(&[0xc1; 32]);
        let t0 = Instant::now();
        let make_gt = |min_id: [u8; 6], adoption: AdoptionPolicy| loop {
            let n = make_node(&sk, "forge", &["lan1"], adoption, 262_144, None, t0);
            if n.engine.config().identity.wire_id > min_id {
                return n;
            }
        };
        let make_anchor = |adoption: AdoptionPolicy| loop {
            let n = make_node(&sk, "forge", &["lan1"], adoption, 262_144, None, t0);
            if n.engine.config().identity.wire_id[0] < 0x40 {
                return n;
            }
        };

        let mut a_open = make_anchor(AdoptionPolicy::Open);
        let mut a_strict = make_anchor(AdoptionPolicy::Strict);
        let max_a = a_open
            .engine
            .config()
            .identity
            .wire_id
            .max(a_strict.engine.config().identity.wire_id);
        let legit_b = make_gt(max_a, AdoptionPolicy::Open);
        let mut eve = make_gt(max_a, AdoptionPolicy::Open);
        let mut eve2 = make_gt(max_a, AdoptionPolicy::Open);

        let legit_id = legit_b.engine.config().identity.wire_id;
        assert_ne!(eve.engine.config().identity.wire_id, legit_id);
        assert_ne!(eve2.engine.config().identity.wire_id, legit_id);

        // Authorized list includes only a_open, a_strict, and legit_b (NOT eve).
        let blob = wires_blob(&sk, "forge", 1, &[&a_open, &a_strict, &legit_b]);
        a_open
            .engine
            .update_wires(&blob, t0, &mut a_open.bridge)
            .unwrap();
        a_strict
            .engine
            .update_wires(&blob, t0, &mut a_strict.bridge)
            .unwrap();

        let forged_ann = HwAnnounce {
            flags: FLAG_GATEWAY_ELIGIBLE,
            wire_id: legit_id,
            root_id: legit_id,
            site_id: site_id8("forge"),
            path_cost: 0,
            wires_version: 1,
            hop_count: 0,
            path_len: 1,
            path: [legit_id, [0; 6], [0; 6], [0; 6]],
        };

        // Open mode: forged announce + real handshake from eve's unenrolled static key
        // must NOT grant Trunk — lands isolated on mgmt VLAN only.
        a_open
            .engine
            .set_carrier("lan1", true, t0, &mut a_open.bridge);
        eve.engine.set_carrier("lan1", true, t0, &mut eve.bridge);
        let act = a_open
            .engine
            .handle_frame("lan1", &forged_ann.encode(), t0, &mut a_open.bridge);
        assert!(!act.tx_frames.is_empty());
        pump_pair(
            &mut a_open,
            "lan1",
            &mut eve,
            "lan1",
            act.tx_frames,
            Vec::new(),
            t0,
        );
        assert_eq!(a_open.engine.port_role("lan1"), Some(PortRole::Pending));
        assert_eq!(
            a_open.bridge.state().get("lan1"),
            Some(&PortBridgeState::Pending {
                mgmt_vlan: 99,
                isolated: true
            })
        );

        // Strict mode: forged announce + unenrolled static key stays completely Quarantined.
        a_strict
            .engine
            .set_carrier("lan1", true, t0, &mut a_strict.bridge);
        eve2.engine.set_carrier("lan1", true, t0, &mut eve2.bridge);
        let act_s =
            a_strict
                .engine
                .handle_frame("lan1", &forged_ann.encode(), t0, &mut a_strict.bridge);
        assert!(!act_s.tx_frames.is_empty());
        pump_pair(
            &mut a_strict,
            "lan1",
            &mut eve2,
            "lan1",
            act_s.tx_frames,
            Vec::new(),
            t0,
        );
        assert_eq!(a_strict.engine.port_role("lan1"), Some(PortRole::Pending));
        assert_eq!(
            a_strict.bridge.state().get("lan1"),
            Some(&PortBridgeState::Quarantined)
        );
    }

    #[test]
    fn dual_wan_simultaneous_boot_single_serving_dhcp() {
        let sk = SigningKey::from_bytes(&[0xc2; 32]);
        let t0 = Instant::now();
        let mut a = make_node(
            &sk,
            "dualwan",
            &["lan1"],
            AdoptionPolicy::Open,
            262_144,
            None,
            t0,
        );
        let mut b = make_node(
            &sk,
            "dualwan",
            &["lan1"],
            AdoptionPolicy::Open,
            262_144,
            None,
            t0,
        );
        if a.engine.config().identity.wire_id > b.engine.config().identity.wire_id {
            std::mem::swap(&mut a, &mut b);
        }
        let low_id = a.engine.config().identity.wire_id;

        let blob = wires_blob(&sk, "dualwan", 1, &[&a, &b]);
        a.engine.update_wires(&blob, t0, &mut a.bridge).unwrap();
        b.engine.update_wires(&blob, t0, &mut b.bridge).unwrap();

        // Both boot simultaneously with link up and WAN present before exchanging frames.
        a.engine.set_carrier("lan1", true, t0, &mut a.bridge);
        b.engine.set_carrier("lan1", true, t0, &mut b.bridge);
        a.engine.set_wan_present(true, t0, &mut a.bridge);
        b.engine.set_wan_present(true, t0, &mut b.bridge);

        let ta = a.engine.tick(t0, &mut a.bridge);
        let tb = b.engine.tick(t0, &mut b.bridge);
        pump_pair(
            &mut a,
            "lan1",
            &mut b,
            "lan1",
            ta.tx_frames,
            tb.tx_frames,
            t0,
        );
        let t1 = t0 + Duration::from_secs(1);
        let ta1 = a.engine.tick(t1, &mut a.bridge);
        let tb1 = b.engine.tick(t1, &mut b.bridge);
        pump_pair(
            &mut a,
            "lan1",
            &mut b,
            "lan1",
            ta1.tx_frames,
            tb1.tx_frames,
            t1,
        );

        assert!(a.engine.is_root());
        assert!(a.engine.serving_dhcp());
        assert_eq!(a.engine.root_id(), low_id);
        assert!(!b.engine.is_root());
        assert!(!b.engine.serving_dhcp());
        assert_eq!(b.engine.root_id(), low_id);
        assert_eq!(
            usize::from(a.engine.serving_dhcp()) + usize::from(b.engine.serving_dhcp()),
            1
        );
    }

    #[test]
    fn gateway_power_cut_promotes_second_wan_wire() {
        let sk = SigningKey::from_bytes(&[0xc3; 32]);
        let t0 = Instant::now();
        let mut a = make_node(
            &sk,
            "gwcut",
            &["lan1"],
            AdoptionPolicy::Open,
            262_144,
            None,
            t0,
        );
        let mut b = make_node(
            &sk,
            "gwcut",
            &["lan1"],
            AdoptionPolicy::Open,
            262_144,
            None,
            t0,
        );
        if a.engine.config().identity.wire_id > b.engine.config().identity.wire_id {
            std::mem::swap(&mut a, &mut b);
        }
        let low_id = a.engine.config().identity.wire_id;
        let high_id = b.engine.config().identity.wire_id;

        let blob = wires_blob(&sk, "gwcut", 1, &[&a, &b]);
        a.engine.update_wires(&blob, t0, &mut a.bridge).unwrap();
        b.engine.update_wires(&blob, t0, &mut b.bridge).unwrap();

        a.engine.set_wan_present(true, t0, &mut a.bridge);
        b.engine.set_wan_present(true, t0, &mut b.bridge);
        a.engine.set_carrier("lan1", true, t0, &mut a.bridge);
        b.engine.set_carrier("lan1", true, t0, &mut b.bridge);
        let ta = a.engine.tick(t0, &mut a.bridge);
        let tb = b.engine.tick(t0, &mut b.bridge);
        pump_pair(
            &mut a,
            "lan1",
            &mut b,
            "lan1",
            ta.tx_frames,
            tb.tx_frames,
            t0,
        );
        let t1 = t0 + Duration::from_secs(1);
        let ta1 = a.engine.tick(t1, &mut a.bridge);
        let tb1 = b.engine.tick(t1, &mut b.bridge);
        pump_pair(
            &mut a,
            "lan1",
            &mut b,
            "lan1",
            ta1.tx_frames,
            tb1.tx_frames,
            t1,
        );
        assert!(a.engine.is_root() && a.engine.serving_dhcp());
        assert_eq!(a.engine.root_id(), low_id);
        assert!(!b.engine.is_root() && !b.engine.serving_dhcp());

        // Power-cut on `low`: carrier drops on `high:lan1` -> exactly one Promote.
        let t_cut = t0 + Duration::from_secs(5);
        let cut_act = b.engine.set_carrier("lan1", false, t_cut, &mut b.bridge);
        assert_eq!(cut_act.gateway_actions, vec![GatewayAction::Promote]);
        assert!(b.engine.is_root());
        assert!(b.engine.serving_dhcp());
        assert_eq!(b.engine.root_id(), high_id);
        assert_eq!(b.engine.path_cost(), 0);

        // Subsequent ticks must NOT emit duplicate promotions.
        let follow = b
            .engine
            .tick(t_cut + Duration::from_secs(10), &mut b.bridge);
        assert!(follow.gateway_actions.is_empty());
        assert!(b.engine.serving_dhcp());
    }
}
