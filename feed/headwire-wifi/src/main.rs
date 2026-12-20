//! `headwire-wifi` — on-device wireless backhaul daemon (design §5.4, §5.7, §5.8, §5.10, §5.11).
//!
//! Registers ubus object `headwire.backhaul` (leaving `headwire.wifi` owned by
//! `headwire` for `scan`), polls `headwire.fabric status`, manages `bh-ap` and
//! hot-standby `bh-sta`, runs deterministic loop-free parent selection, enforces
//! `deny_mac_file`, and bridges OTA DPP relay frames.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::Result;
use headwire_proto::dpp::backhaul_ssid;
use headwire_proto::id::site_id8;
use headwire_proto::ubus::{
    ArgSpec, BlobMsgType, Incoming, InvokeRequest, MethodSpec, UbusConn, STATUS_INVALID_ARGUMENT,
    STATUS_METHOD_NOT_FOUND, STATUS_OK, STATUS_UNKNOWN_ERROR,
};
use headwire_wifi::config::{
    fast_timers_enabled, load_bootstrap, load_dpp_credentials, load_headwire_uci, load_radios,
    load_wire_id, mac_from_wire_id, resolve_backhaul_channel_and_freq, select_backhaul_radio,
    DppCredentials, RadioDesc, WifiPaths, WifiUciConfig,
};
use headwire_wifi::parent::{ParentSelector, SelectedParent};
use headwire_wifi::wpa::{
    normalize_macs, BackhaulApConfig, BackhaulStaConfig, BackhaulStateSnapshot, LinuxWifiBackend,
    SimWifiBackend, StaNetdevEvent, WifiBackend,
};
use serde_json::{json, Map, Value};

const UBUS_RECONNECT_INTERVAL: Duration = Duration::from_millis(500);
const FABRIC_CLIENT_TIMEOUT: Duration = Duration::from_secs(2);
const REAL_FABRIC_POLL: Duration = Duration::from_secs(1);
const REAL_SCAN_INTERVAL: Duration = Duration::from_secs(5);
const REAL_POLL_CAP: Duration = Duration::from_millis(500);
const FAST_FABRIC_POLL: Duration = Duration::from_millis(200);
const FAST_SCAN_INTERVAL: Duration = Duration::from_millis(200);
const FAST_POLL_CAP: Duration = Duration::from_millis(100);

static STOP_REQUESTED: AtomicBool = AtomicBool::new(false);

extern "C" fn handle_signal(_sig: libc::c_int) {
    STOP_REQUESTED.store(true, Ordering::SeqCst);
}

fn install_signal_handlers() {
    unsafe {
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = handle_signal as *const () as usize;
        libc::sigemptyset(&mut sa.sa_mask);
        // No SA_RESTART so poll(2) wakes promptly on EINTR.
        sa.sa_flags = 0;
        libc::sigaction(libc::SIGTERM, &sa, std::ptr::null_mut());
        libc::sigaction(libc::SIGINT, &sa, std::ptr::null_mut());
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
    }
}

const SET_DENY_MACS_ARGS: &[ArgSpec] = &[ArgSpec {
    name: "macs",
    typ: BlobMsgType::Array,
}];

const DPP_RELAY_TX_ARGS: &[ArgSpec] = &[
    ArgSpec {
        name: "enrollee_mac",
        typ: BlobMsgType::String,
    },
    ArgSpec {
        name: "freq_mhz",
        typ: BlobMsgType::Int32,
    },
    ArgSpec {
        name: "frame_type",
        typ: BlobMsgType::Int32,
    },
    ArgSpec {
        name: "payload_b64",
        typ: BlobMsgType::String,
    },
];

const BACKHAUL_METHODS: &[MethodSpec] = &[
    MethodSpec {
        name: "status",
        args: &[],
    },
    MethodSpec {
        name: "set_deny_macs",
        args: SET_DENY_MACS_ARGS,
    },
    MethodSpec {
        name: "reload",
        args: &[],
    },
    MethodSpec {
        name: "dpp_relay_tx",
        args: DPP_RELAY_TX_ARGS,
    },
];

struct Opts {
    sock_override: Option<PathBuf>,
    state_dir_override: Option<PathBuf>,
    sim_air: Option<PathBuf>,
    radio_override: Option<String>,
    sta_ifname: String,
}

fn parse_args() -> Result<Opts, String> {
    let mut opts = Opts {
        sock_override: None,
        state_dir_override: None,
        sim_air: None,
        radio_override: None,
        sta_ifname: "bh-sta".to_string(),
    };

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-s" | "-u" => {
                let p = args
                    .next()
                    .ok_or_else(|| format!("missing argument for {arg}"))?;
                opts.sock_override = Some(PathBuf::from(p));
            }
            "-d" => {
                let p = args
                    .next()
                    .ok_or_else(|| "missing argument for -d".to_string())?;
                opts.state_dir_override = Some(PathBuf::from(p));
            }
            "--sim-air" => {
                let p = args
                    .next()
                    .ok_or_else(|| "missing argument for --sim-air".to_string())?;
                opts.sim_air = Some(PathBuf::from(p));
            }
            "--radio" => {
                let r = args
                    .next()
                    .ok_or_else(|| "missing argument for --radio".to_string())?;
                opts.radio_override = Some(r);
            }
            "--sta-ifname" => {
                let i = args
                    .next()
                    .ok_or_else(|| "missing argument for --sta-ifname".to_string())?;
                if !i.trim().is_empty() {
                    opts.sta_ifname = i.trim().to_string();
                }
            }
            s if s.starts_with("-s") && s.len() > 2 => {
                opts.sock_override = Some(PathBuf::from(&s[2..]));
            }
            s if s.starts_with("-u") && s.len() > 2 => {
                opts.sock_override = Some(PathBuf::from(&s[2..]));
            }
            s if s.starts_with("-d") && s.len() > 2 => {
                opts.state_dir_override = Some(PathBuf::from(&s[2..]));
            }
            _ => return Err(format!("unknown argument: {arg}")),
        }
    }

    Ok(opts)
}

struct RegisteredConn {
    conn: UbusConn,
    backhaul_id: u32,
}

fn connect_and_register(sock_path: &Path) -> Result<RegisteredConn> {
    let mut conn = UbusConn::connect(sock_path)?;
    let backhaul_id = conn.add_object("headwire.backhaul", BACKHAUL_METHODS)?;
    Ok(RegisteredConn { conn, backhaul_id })
}

fn connect_fabric_client(sock_path: &Path) -> Option<UbusConn> {
    let conn = UbusConn::connect(sock_path).ok()?;
    let _ = conn.set_read_timeout(Some(FABRIC_CLIENT_TIMEOUT));
    let _ = conn.set_write_timeout(Some(FABRIC_CLIENT_TIMEOUT));
    Some(conn)
}

fn parse_wire_id_hex(s: &str) -> Option<[u8; 6]> {
    let bytes = hex::decode(s.trim()).ok()?;
    if bytes.len() != 6 {
        return None;
    }
    let mut out = [0u8; 6];
    out.copy_from_slice(&bytes);
    Some(out)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ReportedWireless {
    associated: bool,
    parent_id: String,
    parent_cost: u32,
    parent_hop_count: u8,
    parent_path: Vec<String>,
    root_id: String,
}

struct DaemonState {
    paths: WifiPaths,
    radio_override: Option<String>,
    sta_ifname: String,
    ap_ifname: String,
    radio: RadioDesc,
    uci: WifiUciConfig,
    site_id: String,
    site8: [u8; 8],
    wire_id: [u8; 6],
    wire_id_hex: String,
    local_mac: String,
    ssid: String,
    meshing: bool,
    vendor_ie_hex: String,
    downstream_count: u32,
    deny_macs: Vec<String>,
    dpp_creds: Option<DppCredentials>,
    selector: ParentSelector,
    ap_active: bool,
    ap_vendor_ie: String,
    ap_downstream_count: u32,
    ap_connector: String,
    ap_ssid: String,
    ap_channel: u32,
    ap_freq_mhz: u32,
    sta_active: bool,
    sta_associated: bool,
    sta_target: Option<SelectedParent>,
    last_reported: Option<ReportedWireless>,
    state_dirty: bool,
    fast_timers: bool,
}

impl DaemonState {
    fn load(paths: WifiPaths, radio_override: Option<String>, sta_ifname: String) -> Self {
        let fast_timers = fast_timers_enabled(paths.is_prefixed());
        let uci = load_headwire_uci(&paths);
        let site_id = load_bootstrap(&paths.bootstrap)
            .map(|b| b.site_id)
            .ok()
            .or_else(|| uci.site_id.clone())
            .unwrap_or_default();
        let site8 = if site_id.is_empty() {
            [0u8; 8]
        } else {
            site_id8(&site_id)
        };
        let wire_id = load_wire_id(&paths).unwrap_or([0u8; 6]);
        let wire_id_hex = hex::encode(wire_id);
        let local_mac = mac_from_wire_id(&wire_id);
        let ssid = if site_id.is_empty() {
            String::new()
        } else {
            backhaul_ssid(&site_id)
        };
        let radios = load_radios(&paths);
        let radio = select_backhaul_radio(&radios, radio_override.as_deref());
        let dpp_creds = load_dpp_credentials(&paths);
        let selector = ParentSelector::from_env(wire_id, site8, paths.is_prefixed());
        let meshing = uci.meshing;

        Self {
            paths,
            radio_override,
            sta_ifname,
            ap_ifname: "bh-ap".to_string(),
            radio,
            uci,
            site_id,
            site8,
            wire_id,
            wire_id_hex,
            local_mac,
            ssid,
            meshing,
            vendor_ie_hex: String::new(),
            downstream_count: 0,
            deny_macs: Vec::new(),
            dpp_creds,
            selector,
            ap_active: false,
            ap_vendor_ie: String::new(),
            ap_downstream_count: 0,
            ap_connector: String::new(),
            ap_ssid: String::new(),
            ap_channel: 0,
            ap_freq_mhz: 0,
            sta_active: false,
            sta_associated: false,
            sta_target: None,
            last_reported: None,
            state_dirty: true,
            fast_timers,
        }
    }

    fn reload_disk(&mut self) {
        let uci = load_headwire_uci(&self.paths);
        let new_site_id = load_bootstrap(&self.paths.bootstrap)
            .map(|b| b.site_id)
            .ok()
            .or_else(|| uci.site_id.clone())
            .unwrap_or_else(|| self.site_id.clone());
        let new_wire_id = load_wire_id(&self.paths).unwrap_or(self.wire_id);
        let new_site8 = if new_site_id.is_empty() {
            [0u8; 8]
        } else {
            site_id8(&new_site_id)
        };

        if new_site_id != self.site_id || new_wire_id != self.wire_id {
            self.site_id = new_site_id;
            self.site8 = new_site8;
            self.wire_id = new_wire_id;
            self.wire_id_hex = hex::encode(new_wire_id);
            self.local_mac = mac_from_wire_id(&new_wire_id);
            self.ssid = if self.site_id.is_empty() {
                String::new()
            } else {
                backhaul_ssid(&self.site_id)
            };
            self.selector =
                ParentSelector::from_env(self.wire_id, self.site8, self.paths.is_prefixed());
        }

        let radios = load_radios(&self.paths);
        self.radio = select_backhaul_radio(&radios, self.radio_override.as_deref());
        self.meshing = uci.meshing;
        self.uci = uci;
        self.dpp_creds = load_dpp_credentials(&self.paths);
        self.state_dirty = true;
    }

    fn apply_fabric_status(&mut self, reply: &Map<String, Value>) {
        if let Some(m) = reply.get("meshing").and_then(Value::as_bool) {
            if m != self.meshing {
                self.meshing = m;
                self.state_dirty = true;
            }
        }
        if let Some(s) = reply
            .get("site_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if s != self.site_id {
                self.site_id = s.to_string();
                self.site8 = site_id8(s);
                self.ssid = backhaul_ssid(s);
                self.selector =
                    ParentSelector::from_env(self.wire_id, self.site8, self.paths.is_prefixed());
                self.state_dirty = true;
            }
        }
        if let Some(w_str) = reply.get("wire_id").and_then(Value::as_str) {
            if let Some(wid) = parse_wire_id_hex(w_str) {
                if wid != self.wire_id {
                    self.wire_id = wid;
                    self.wire_id_hex = hex::encode(wid);
                    self.local_mac = mac_from_wire_id(&wid);
                    self.selector = ParentSelector::from_env(
                        self.wire_id,
                        self.site8,
                        self.paths.is_prefixed(),
                    );
                    self.state_dirty = true;
                }
            }
        }
        if let Some(ie) = reply.get("vendor_ie_hex").and_then(Value::as_str) {
            let norm = ie.trim().to_ascii_lowercase();
            if norm != self.vendor_ie_hex {
                self.vendor_ie_hex = norm;
                self.state_dirty = true;
            }
        }
        if let Some(dc) = reply.get("downstream_count").and_then(Value::as_u64) {
            let dc_u32 = dc.min(u32::MAX as u64) as u32;
            if dc_u32 != self.downstream_count {
                self.downstream_count = dc_u32;
                self.state_dirty = true;
            }
        }
    }

    fn snapshot(&self) -> BackhaulStateSnapshot {
        let (resolved_channel, resolved_freq_mhz) =
            resolve_backhaul_channel_and_freq(&self.radio, self.uci.backhaul_channel);
        let ap_channel = if self.ap_channel > 0 {
            self.ap_channel
        } else {
            resolved_channel
        };
        let ap_freq_mhz = if self.ap_freq_mhz > 0 {
            self.ap_freq_mhz
        } else {
            resolved_freq_mhz
        };
        let bh_ap = self.ap_active.then(|| {
            json!({
                "active": true,
                "ifname": self.ap_ifname,
                "ssid": self.ap_ssid,
                "bssid": self.local_mac,
                "channel": ap_channel,
                "freq_mhz": ap_freq_mhz,
                "vendor_ie_hex": self.ap_vendor_ie,
                "deny_macs": self.deny_macs,
                "downstream_count": self.ap_downstream_count,
            })
        });
        let bh_sta = self.sta_active.then(|| {
            let t = self.sta_target.as_ref();
            json!({
                "active": true,
                "associated": self.sta_associated,
                "ifname": self.sta_ifname,
                "ssid": self.ssid,
                "bssid": t.map(|p| p.bssid.as_str()).unwrap_or(""),
                "freq_mhz": t.map(|p| p.freq_mhz).unwrap_or(resolved_freq_mhz),
                "target_wire_id": t.map(|p| p.wire_id.as_str()).unwrap_or(""),
            })
        });

        BackhaulStateSnapshot {
            wire_id: self.wire_id_hex.clone(),
            site_id: self.site_id.clone(),
            radio: self.radio.name.clone(),
            meshing: self.meshing,
            ssid: self.ssid.clone(),
            backhaul_channel: self.uci.backhaul_channel,
            vendor_ie_hex: self.vendor_ie_hex.clone(),
            incumbent_parent: self.selector.incumbent().cloned(),
            standby_parents: self.selector.standby().to_vec(),
            deny_macs: self.deny_macs.clone(),
            bh_ap,
            bh_sta,
        }
    }

    fn status_map(&self) -> Map<String, Value> {
        let mut map = match serde_json::to_value(self.snapshot()) {
            Ok(Value::Object(m)) => m,
            _ => Map::new(),
        };
        map.insert("has_dpp_creds".to_string(), json!(self.dpp_creds.is_some()));
        map.insert("sta_ifname".to_string(), json!(self.sta_ifname));
        map
    }

    fn maybe_write_state(&mut self, backend: &dyn WifiBackend) {
        if !self.state_dirty {
            return;
        }
        if let Err(e) = backend.write_state(&self.snapshot()) {
            eprintln!("headwire-wifi: failed to write state file: {e:#}");
        } else {
            self.state_dirty = false;
        }
    }
}

fn call_fabric_set_wireless(
    fabric_cli: &mut Option<UbusConn>,
    sock_path: &Path,
    args: Map<String, Value>,
) {
    if fabric_cli.is_none() {
        *fabric_cli = connect_fabric_client(sock_path);
    }
    let Some(conn) = fabric_cli.as_mut() else {
        return;
    };
    if let Err(e) = conn.call("headwire.fabric", "set_wireless", args) {
        eprintln!("headwire-wifi: headwire.fabric set_wireless failed: {e:#}");
        *fabric_cli = None;
    }
}

fn call_fabric_sta_port(
    fabric_cli: &mut Option<UbusConn>,
    sock_path: &Path,
    method: &str,
    ifname: &str,
) {
    if fabric_cli.is_none() {
        *fabric_cli = connect_fabric_client(sock_path);
    }
    let Some(conn) = fabric_cli.as_mut() else {
        return;
    };
    let mut args = Map::new();
    args.insert("ifname".to_string(), json!(ifname));
    if let Err(e) = conn.call("headwire.fabric", method, args) {
        eprintln!("headwire-wifi: headwire.fabric {method} failed: {e:#}");
        *fabric_cli = None;
    }
}

fn poll_fabric_status(
    fabric_cli: &mut Option<UbusConn>,
    sock_path: &Path,
    state: &mut DaemonState,
) {
    if fabric_cli.is_none() {
        *fabric_cli = connect_fabric_client(sock_path);
    }
    let Some(conn) = fabric_cli.as_mut() else {
        return;
    };
    match conn.call("headwire.fabric", "status", Map::new()) {
        Ok(reply) => {
            state.apply_fabric_status(&reply);
        }
        Err(_) => {
            *fabric_cli = None;
        }
    }
}

fn report_disassociated(
    state: &mut DaemonState,
    fabric_cli: &mut Option<UbusConn>,
    sock_path: &Path,
) {
    let needs_report = state.last_reported.as_ref().is_some_and(|r| r.associated);
    if !needs_report {
        return;
    }
    let mut args = Map::new();
    args.insert("associated".to_string(), json!(false));
    call_fabric_set_wireless(fabric_cli, sock_path, args);
    state.last_reported = Some(ReportedWireless {
        associated: false,
        parent_id: String::new(),
        parent_cost: 0,
        parent_hop_count: 0,
        parent_path: Vec::new(),
        root_id: String::new(),
    });
}

fn report_associated(
    state: &mut DaemonState,
    parent: &SelectedParent,
    fabric_cli: &mut Option<UbusConn>,
    sock_path: &Path,
) {
    let next = ReportedWireless {
        associated: true,
        parent_id: parent.wire_id.clone(),
        parent_cost: parent.path_cost,
        parent_hop_count: parent.hop_count,
        parent_path: parent.path.clone(),
        root_id: parent.root_id.clone(),
    };
    if state.last_reported.as_ref() == Some(&next) {
        return;
    }
    let mut args = Map::new();
    args.insert("associated".to_string(), json!(true));
    args.insert("parent_id".to_string(), json!(parent.wire_id));
    args.insert("parent_cost".to_string(), json!(parent.path_cost));
    args.insert("parent_hop_count".to_string(), json!(parent.hop_count));
    args.insert("parent_path".to_string(), json!(parent.path));
    args.insert("sta_ifname".to_string(), json!(state.sta_ifname));
    args.insert("root_id".to_string(), json!(parent.root_id));
    call_fabric_set_wireless(fabric_cli, sock_path, args);
    state.last_reported = Some(next);
}

fn notify_parent_change(
    reg: &mut Option<RegisteredConn>,
    parent: Option<&SelectedParent>,
    associated: bool,
) {
    let Some(ref mut r) = reg else {
        return;
    };
    let mut data = Map::new();
    data.insert("associated".to_string(), json!(associated));
    if let Some(p) = parent {
        data.insert("parent_id".to_string(), json!(p.wire_id));
        data.insert("bssid".to_string(), json!(p.bssid));
        data.insert("freq_mhz".to_string(), json!(p.freq_mhz));
        data.insert("path_cost".to_string(), json!(p.path_cost));
        data.insert("hop_count".to_string(), json!(p.hop_count));
        data.insert("root_id".to_string(), json!(p.root_id));
        data.insert("score".to_string(), json!(p.score));
    }
    if let Err(e) = r.conn.notify(r.backhaul_id, "parent_change", &data) {
        eprintln!("headwire-wifi: notify parent_change failed: {e:#}");
    }
}

fn reconcile_ap_sta(
    state: &mut DaemonState,
    backend: &mut dyn WifiBackend,
    fabric_cli: &mut Option<UbusConn>,
    sock_path: &Path,
    reg: &mut Option<RegisteredConn>,
    do_scan: bool,
) {
    // §5.8: meshing off tears down both bh-ap and bh-sta cleanly.
    if !state.meshing || state.ssid.is_empty() {
        if state.ap_active {
            if let Err(e) = backend.apply_ap(None) {
                eprintln!("headwire-wifi: tear down bh-ap failed: {e:#}");
            }
            state.ap_active = false;
            state.ap_vendor_ie.clear();
            state.ap_downstream_count = 0;
            state.ap_connector.clear();
            state.ap_ssid.clear();
            state.ap_channel = 0;
            state.ap_freq_mhz = 0;
            state.state_dirty = true;
        }
        if state.sta_active || state.sta_associated || state.selector.incumbent().is_some() {
            let _ = backend.apply_sta(None);
            state.sta_active = false;
            state.sta_associated = false;
            state.sta_target = None;
            state.selector.clear();
            report_disassociated(state, fabric_cli, sock_path);
            notify_parent_change(reg, None, false);
            state.state_dirty = true;
        }
        state.maybe_write_state(backend);
        return;
    }

    let Some(creds) = state.dpp_creds.clone() else {
        // Cannot form DPP backhaul before HEAD delivers dpp_connector/dpp_csign.
        if state.ap_active {
            let _ = backend.apply_ap(None);
            state.ap_active = false;
            state.ap_channel = 0;
            state.ap_freq_mhz = 0;
            state.state_dirty = true;
        }
        if state.sta_active || state.sta_associated {
            let _ = backend.apply_sta(None);
            state.sta_active = false;
            state.sta_associated = false;
            state.sta_target = None;
            state.selector.clear();
            report_disassociated(state, fabric_cli, sock_path);
            state.state_dirty = true;
        }
        state.maybe_write_state(backend);
        return;
    };

    // Maintain bh-ap + live vendor_ie_hex.
    let (channel, freq_mhz) =
        resolve_backhaul_channel_and_freq(&state.radio, state.uci.backhaul_channel);
    let need_full_ap = !state.ap_active
        || state.ap_ssid != state.ssid
        || state.ap_connector != creds.connector
        || state.ap_downstream_count != state.downstream_count
        || state.ap_channel != channel
        || state.ap_freq_mhz != freq_mhz;

    if need_full_ap {
        let ap_cfg = BackhaulApConfig {
            ifname: state.ap_ifname.clone(),
            wire_id_hex: state.wire_id_hex.clone(),
            ssid: state.ssid.clone(),
            bssid: state.local_mac.clone(),
            freq_mhz,
            channel,
            vendor_ie_hex: state.vendor_ie_hex.clone(),
            dpp_connector: creds.connector.clone(),
            dpp_csign: creds.csign.clone(),
            dpp_netaccesskey: creds.netaccesskey.clone(),
            deny_macs: state.deny_macs.clone(),
            downstream_count: state.downstream_count,
        };
        match backend.apply_ap(Some(&ap_cfg)) {
            Ok(()) => {
                state.ap_active = true;
                state.ap_ssid = ap_cfg.ssid;
                state.ap_connector = ap_cfg.dpp_connector;
                state.ap_vendor_ie = ap_cfg.vendor_ie_hex;
                state.ap_downstream_count = ap_cfg.downstream_count;
                state.ap_channel = ap_cfg.channel;
                state.ap_freq_mhz = ap_cfg.freq_mhz;
                state.state_dirty = true;
            }
            Err(e) => {
                eprintln!("headwire-wifi: apply_ap failed: {e:#}");
            }
        }
    } else if state.ap_vendor_ie != state.vendor_ie_hex {
        match backend.update_vendor_ie(&state.vendor_ie_hex) {
            Ok(()) => {
                state.ap_vendor_ie = state.vendor_ie_hex.clone();
                state.state_dirty = true;
            }
            Err(e) => {
                eprintln!("headwire-wifi: update_vendor_ie failed: {e:#}");
            }
        }
    }

    // Periodic scan & parent selection.
    if do_scan {
        let prev_incumbent = state.selector.incumbent().cloned();
        let candidates = match backend.scan() {
            Ok(c) => c,
            Err(e) => {
                eprintln!("headwire-wifi: scan failed: {e:#}");
                Vec::new()
            }
        };
        let now = Instant::now();
        let changed = state.selector.update(&candidates, now);
        let current = state.selector.incumbent().cloned();

        match current {
            None => {
                if state.sta_active || state.sta_associated || prev_incumbent.is_some() {
                    let _ = backend.apply_sta(None);
                    state.sta_active = false;
                    state.sta_associated = false;
                    state.sta_target = None;
                    report_disassociated(state, fabric_cli, sock_path);
                    notify_parent_change(reg, None, false);
                    state.state_dirty = true;
                }
            }
            Some(ref parent) => {
                let need_assoc = changed.is_some()
                    || !state.sta_associated
                    || state
                        .sta_target
                        .as_ref()
                        .is_none_or(|t| t.wire_id != parent.wire_id || t.bssid != parent.bssid);

                if need_assoc {
                    let sta_cfg = BackhaulStaConfig {
                        ifname: state.sta_ifname.clone(),
                        ssid: state.ssid.clone(),
                        bssid: parent.bssid.clone(),
                        freq_mhz: parent.freq_mhz,
                        target_wire_id: Some(parent.wire_id.clone()),
                        local_mac: state.local_mac.clone(),
                        dpp_connector: creds.connector.clone(),
                        dpp_csign: creds.csign.clone(),
                        dpp_netaccesskey: creds.netaccesskey.clone(),
                    };
                    match backend.apply_sta(Some(&sta_cfg)) {
                        Ok(()) => {
                            state.sta_active = true;
                            state.sta_associated = true;
                            state.sta_target = Some(parent.clone());
                            report_associated(state, parent, fabric_cli, sock_path);
                            notify_parent_change(reg, Some(parent), true);
                            state.state_dirty = true;
                        }
                        Err(e) => {
                            eprintln!(
                                "headwire-wifi: apply_sta to {} ({}) refused/failed: {e:#}",
                                parent.wire_id, parent.bssid
                            );
                            let was_assoc = state.sta_associated;
                            state.sta_active = false;
                            state.sta_associated = false;
                            state.sta_target = None;
                            report_disassociated(state, fabric_cli, sock_path);
                            if was_assoc {
                                notify_parent_change(reg, None, false);
                            }
                            state.state_dirty = true;
                        }
                    }
                } else {
                    // Same incumbent stayed associated; keep refreshed cost/hop/path synced.
                    state.sta_target = Some(parent.clone());
                    report_associated(state, parent, fabric_cli, sock_path);
                    if prev_incumbent.as_ref() != Some(parent) {
                        state.state_dirty = true;
                    }
                }
            }
        }
    }

    state.maybe_write_state(backend);
}

fn process_sta_events(
    backend: &mut dyn WifiBackend,
    fabric_cli: &mut Option<UbusConn>,
    sock_path: &Path,
    reg: &mut Option<RegisteredConn>,
) {
    let events = match backend.poll_sta_events() {
        Ok(evs) => evs,
        Err(e) => {
            eprintln!("headwire-wifi: poll_sta_events failed: {e:#}");
            return;
        }
    };
    for ev in events {
        match ev {
            StaNetdevEvent::StaConnected { ifname, mac: _ } => {
                call_fabric_sta_port(fabric_cli, sock_path, "add_sta_port", &ifname);
            }
            StaNetdevEvent::StaDisconnected { ifname, mac: _ } => {
                call_fabric_sta_port(fabric_cli, sock_path, "remove_sta_port", &ifname);
            }
            StaNetdevEvent::DppEnrolleeFrame(frame) => {
                if let Some(ref mut r) = reg {
                    let mut data = Map::new();
                    data.insert("enrollee_mac".to_string(), json!(frame.enrollee_mac));
                    data.insert("freq_mhz".to_string(), json!(frame.freq_mhz));
                    data.insert("frame_type".to_string(), json!(frame.frame_type));
                    data.insert(
                        "bootstrap_method".to_string(),
                        json!(frame.bootstrap_method),
                    );
                    data.insert("payload_b64".to_string(), json!(frame.payload_b64));
                    if let Err(e) = r.conn.notify(r.backhaul_id, "dpp_relay_rx", &data) {
                        eprintln!("headwire-wifi: notify dpp_relay_rx failed: {e:#}");
                    }
                }
            }
        }
    }
}

fn handle_invoke(
    req: &InvokeRequest,
    state: &mut DaemonState,
    backend: &mut dyn WifiBackend,
    conn: &mut UbusConn,
) -> Result<bool> {
    let mut trigger_reload = false;
    match req.method.as_str() {
        "status" => {
            let out = state.status_map();
            conn.reply_data(req, &out)?;
            conn.reply_status(req, STATUS_OK)?;
        }
        "set_deny_macs" => {
            let Some(arr) = req.args.get("macs").and_then(Value::as_array) else {
                conn.reply_status(req, STATUS_INVALID_ARGUMENT)?;
                return Ok(false);
            };
            let raw_macs: Vec<String> = arr
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect();
            let normalized = normalize_macs(&raw_macs);
            if let Err(e) = backend.update_deny_macs(&normalized) {
                eprintln!("headwire-wifi: set_deny_macs failed: {e:#}");
                conn.reply_status(req, STATUS_UNKNOWN_ERROR)?;
                return Ok(false);
            }
            state.deny_macs = normalized;
            state.state_dirty = true;
            state.maybe_write_state(backend);
            let mut out = Map::new();
            out.insert("ok".to_string(), json!(true));
            out.insert("count".to_string(), json!(state.deny_macs.len()));
            conn.reply_data(req, &out)?;
            conn.reply_status(req, STATUS_OK)?;
        }
        "reload" => {
            state.reload_disk();
            trigger_reload = true;
            let mut out = Map::new();
            out.insert("reloaded".to_string(), json!(true));
            out.insert(
                "has_dpp_creds".to_string(),
                json!(state.dpp_creds.is_some()),
            );
            out.insert("meshing".to_string(), json!(state.meshing));
            out.insert("ssid".to_string(), json!(state.ssid));
            out.insert(
                "backhaul_channel".to_string(),
                json!(state.uci.backhaul_channel),
            );
            conn.reply_data(req, &out)?;
            conn.reply_status(req, STATUS_OK)?;
        }
        "dpp_relay_tx" => {
            let Some(enrollee_mac) = req
                .args
                .get("enrollee_mac")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                conn.reply_status(req, STATUS_INVALID_ARGUMENT)?;
                return Ok(false);
            };
            let Some(freq_raw) = req.args.get("freq_mhz").and_then(Value::as_i64) else {
                conn.reply_status(req, STATUS_INVALID_ARGUMENT)?;
                return Ok(false);
            };
            let Some(ft_raw) = req.args.get("frame_type").and_then(Value::as_i64) else {
                conn.reply_status(req, STATUS_INVALID_ARGUMENT)?;
                return Ok(false);
            };
            let Some(payload_b64) = req
                .args
                .get("payload_b64")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                conn.reply_status(req, STATUS_INVALID_ARGUMENT)?;
                return Ok(false);
            };
            if freq_raw < 0 || !(0..=255).contains(&ft_raw) {
                conn.reply_status(req, STATUS_INVALID_ARGUMENT)?;
                return Ok(false);
            }
            match backend.send_dpp_relay(enrollee_mac, freq_raw as u32, ft_raw as u8, payload_b64) {
                Ok(()) => {
                    let mut out = Map::new();
                    out.insert("ok".to_string(), json!(true));
                    conn.reply_data(req, &out)?;
                    conn.reply_status(req, STATUS_OK)?;
                }
                Err(e) => {
                    eprintln!("headwire-wifi: dpp_relay_tx failed: {e:#}");
                    conn.reply_status(req, STATUS_UNKNOWN_ERROR)?;
                }
            }
        }
        _ => {
            conn.reply_status(req, STATUS_METHOD_NOT_FOUND)?;
        }
    }
    Ok(trigger_reload)
}

fn next_timeout_ms(deadlines: &[Option<Instant>], cap: Duration) -> i32 {
    let now = Instant::now();
    let capped = now + cap;
    let earliest = deadlines
        .iter()
        .copied()
        .flatten()
        .min()
        .map(|d| d.min(capped))
        .unwrap_or(capped);
    if earliest <= now {
        return 0;
    }
    let ms = earliest.duration_since(now).as_millis();
    if ms == 0 {
        1
    } else {
        ms.min(i32::MAX as u128) as i32
    }
}

fn main() -> ExitCode {
    let opts = match parse_args() {
        Ok(o) => o,
        Err(e) => {
            eprintln!("headwire-wifi: {e}");
            eprintln!(
                "usage: headwire-wifi [-s|-u <ubus.sock>] [-d <state_dir>] [--sim-air <dir>] [--radio <name>] [--sta-ifname <name>]"
            );
            return ExitCode::from(2);
        }
    };

    install_signal_handlers();

    let mut paths = WifiPaths::from_env();
    if let Some(ref dir) = opts.state_dir_override {
        paths = paths.with_state_dir(dir);
    }
    let sock_path = opts
        .sock_override
        .clone()
        .unwrap_or_else(|| paths.ubus_sock.clone());

    let mut state = DaemonState::load(paths.clone(), opts.radio_override, opts.sta_ifname);

    let mut backend: Box<dyn WifiBackend> = match opts.sim_air {
        Some(ref dir) => match SimWifiBackend::new(
            dir.clone(),
            paths.clone(),
            state.site_id.clone(),
            state.wire_id_hex.clone(),
        ) {
            Ok(b) => Box::new(b),
            Err(e) => {
                eprintln!("headwire-wifi: failed to init sim backend: {e:#}");
                return ExitCode::FAILURE;
            }
        },
        None => Box::new(LinuxWifiBackend::new(
            paths.clone(),
            state.sta_ifname.clone(),
        )),
    };

    let is_sim = opts.sim_air.is_some();
    let fabric_interval = if state.fast_timers || is_sim {
        FAST_FABRIC_POLL
    } else {
        REAL_FABRIC_POLL
    };
    let scan_interval = if state.fast_timers {
        FAST_SCAN_INTERVAL
    } else {
        REAL_SCAN_INTERVAL
    };
    let poll_cap = if state.fast_timers || is_sim {
        FAST_POLL_CAP
    } else {
        REAL_POLL_CAP
    };

    let mut reg: Option<RegisteredConn> = None;
    let mut fabric_cli: Option<UbusConn> = None;
    let mut reconnect_at: Option<Instant> = Some(Instant::now());
    let mut next_fabric_poll = Instant::now();
    let mut next_scan = Instant::now();

    state.maybe_write_state(backend.as_ref());

    while !STOP_REQUESTED.load(Ordering::SeqCst) {
        let now = Instant::now();

        if reg.is_none() {
            if let Some(at) = reconnect_at {
                if now >= at {
                    match connect_and_register(&sock_path) {
                        Ok(r) => {
                            reg = Some(r);
                            reconnect_at = None;
                        }
                        Err(_) => {
                            reconnect_at = Some(now + UBUS_RECONNECT_INTERVAL);
                        }
                    }
                }
            }
        }

        let mut do_scan = false;
        if now >= next_fabric_poll {
            poll_fabric_status(&mut fabric_cli, &sock_path, &mut state);
            next_fabric_poll = now + fabric_interval;
        }
        if now >= next_scan {
            do_scan = true;
            next_scan = now + scan_interval;
        }

        reconcile_ap_sta(
            &mut state,
            backend.as_mut(),
            &mut fabric_cli,
            &sock_path,
            &mut reg,
            do_scan,
        );
        process_sta_events(backend.as_mut(), &mut fabric_cli, &sock_path, &mut reg);

        let timeout_ms = next_timeout_ms(
            &[
                Some(next_fabric_poll),
                Some(next_scan),
                if reg.is_none() { reconnect_at } else { None },
            ],
            poll_cap,
        );

        let rc = if let Some(ref r) = reg {
            let mut pfd = libc::pollfd {
                fd: r.conn.raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            unsafe { libc::poll(&mut pfd, 1, timeout_ms) }
        } else {
            unsafe { libc::poll(std::ptr::null_mut(), 0, timeout_ms) }
        };
        if rc < 0 {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::EINTR) {
                continue;
            }
            eprintln!("headwire-wifi: poll error: {err}");
            break;
        }

        if rc > 0 {
            let mut drop_conn = false;
            let mut trigger_reload = false;
            if let Some(ref mut r) = reg {
                match r.conn.read_message() {
                    Ok(Incoming::Invoke(req)) if req.obj_id == r.backhaul_id => {
                        match handle_invoke(&req, &mut state, backend.as_mut(), &mut r.conn) {
                            Ok(reloaded) => trigger_reload = reloaded,
                            Err(e) => {
                                eprintln!("headwire-wifi: ubus reply failed: {e:#}");
                                drop_conn = true;
                            }
                        }
                    }
                    Ok(_) => {}
                    Err(_) => {
                        drop_conn = true;
                    }
                }
            }
            if drop_conn {
                reg = None;
                reconnect_at = Some(Instant::now() + UBUS_RECONNECT_INTERVAL);
            }
            if trigger_reload {
                // Immediately refresh from headwire.fabric and re-scan/reconcile.
                poll_fabric_status(&mut fabric_cli, &sock_path, &mut state);
                next_fabric_poll = Instant::now() + fabric_interval;
                next_scan = Instant::now() + scan_interval;
                reconcile_ap_sta(
                    &mut state,
                    backend.as_mut(),
                    &mut fabric_cli,
                    &sock_path,
                    &mut reg,
                    true,
                );
            }
        }
    }

    if is_sim {
        let _ = backend.apply_ap(None);
        let _ = backend.apply_sta(None);
    }
    if let Some(mut r) = reg {
        let _ = r.conn.remove_object(r.backhaul_id);
    }

    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;
    use headwire_proto::dpp::{sign_connector, DppKeypair};
    use headwire_wifi::parent::ScanCandidate;
    use std::fs;

    #[derive(Default)]
    struct RecordingBackend {
        ap_calls: Vec<Option<BackhaulApConfig>>,
    }

    impl WifiBackend for RecordingBackend {
        fn apply_ap(&mut self, cfg: Option<&BackhaulApConfig>) -> Result<()> {
            self.ap_calls.push(cfg.cloned());
            Ok(())
        }
        fn update_vendor_ie(&mut self, _vendor_ie_hex: &str) -> Result<()> {
            Ok(())
        }
        fn update_deny_macs(&mut self, _macs: &[String]) -> Result<()> {
            Ok(())
        }
        fn apply_sta(&mut self, _cfg: Option<&BackhaulStaConfig>) -> Result<()> {
            Ok(())
        }
        fn scan(&mut self) -> Result<Vec<ScanCandidate>> {
            Ok(Vec::new())
        }
        fn poll_sta_events(&mut self) -> Result<Vec<StaNetdevEvent>> {
            Ok(Vec::new())
        }
        fn send_dpp_relay(
            &mut self,
            _enrollee_mac: &str,
            _freq_mhz: u32,
            _frame_type: u8,
            _payload_b64: &str,
        ) -> Result<()> {
            Ok(())
        }
        fn write_state(&self, _snap: &BackhaulStateSnapshot) -> Result<()> {
            Ok(())
        }
    }

    #[test]
    fn backhaul_channel_reapplies_bh_ap_and_appears_in_status() {
        let dir = tempfile::tempdir().unwrap();
        let paths = WifiPaths::new(dir.path().to_str().unwrap());
        fs::create_dir_all(&paths.identity_dir).unwrap();
        fs::create_dir_all(paths.headwire_uci.parent().unwrap()).unwrap();

        fs::write(&paths.bootstrap, r#"{"site_id":"site-rf"}"#).unwrap();
        fs::write(&paths.static_pub, [0x42u8; 32]).unwrap();
        fs::write(
            &paths.wireless_uci,
            "config wifi-device 'radio1'\n\toption band '5g'\n\toption channel '36'\n",
        )
        .unwrap();
        fs::write(
            &paths.headwire_uci,
            "config headwire 'main'\n\toption site_id 'site-rf'\n\toption meshing '1'\n\toption backhaul_channel '44'\n",
        )
        .unwrap();

        let cfg = DppKeypair::generate();
        let dev = DppKeypair::generate();
        let conn = sign_connector(&cfg, "site-rf", &dev.public_spki_hex(), &["ap", "sta"]).unwrap();
        fs::write(&paths.dpp_netaccesskey, dev.private_pkcs8_hex()).unwrap();
        fs::write(&paths.dpp_netaccesskey_pub, dev.public_spki_hex()).unwrap();
        fs::write(&paths.dpp_csign, cfg.public_spki_hex()).unwrap();
        fs::write(&paths.dpp_connector, conn).unwrap();

        let mut state = DaemonState::load(paths.clone(), None, "bh-sta".to_string());
        let mut backend = RecordingBackend::default();
        let mut fabric_cli = None;
        let mut reg = None;

        reconcile_ap_sta(
            &mut state,
            &mut backend,
            &mut fabric_cli,
            &paths.ubus_sock,
            &mut reg,
            false,
        );
        assert_eq!(backend.ap_calls.len(), 1);
        let first = backend.ap_calls[0].as_ref().unwrap();
        assert_eq!(first.channel, 44);
        assert_eq!(first.freq_mhz, 5220);

        let status = state.status_map();
        assert_eq!(status.get("backhaul_channel"), Some(&json!(44)));
        assert_eq!(status["bh-ap"]["channel"], json!(44));
        assert_eq!(status["bh-ap"]["freq_mhz"], json!(5220));

        // Reconcile again with same channel: no redundant apply_ap.
        reconcile_ap_sta(
            &mut state,
            &mut backend,
            &mut fabric_cli,
            &paths.ubus_sock,
            &mut reg,
            false,
        );
        assert_eq!(backend.ap_calls.len(), 1);

        // Update backhaul_channel in UCI, reload, and reconcile -> re-applies bh-ap on ch 149 (5745 MHz).
        fs::write(
            &paths.headwire_uci,
            "config headwire 'main'\n\toption site_id 'site-rf'\n\toption meshing '1'\n\toption backhaul_channel '149'\n",
        )
        .unwrap();
        state.reload_disk();
        reconcile_ap_sta(
            &mut state,
            &mut backend,
            &mut fabric_cli,
            &paths.ubus_sock,
            &mut reg,
            false,
        );
        assert_eq!(backend.ap_calls.len(), 2);
        let second = backend.ap_calls[1].as_ref().unwrap();
        assert_eq!(second.channel, 149);
        assert_eq!(second.freq_mhz, 5745);

        let status2 = state.status_map();
        assert_eq!(status2.get("backhaul_channel"), Some(&json!(149)));
        assert_eq!(status2["bh-ap"]["channel"], json!(149));
        assert_eq!(status2["bh-ap"]["freq_mhz"], json!(5745));
    }
}
