//! `headwire-fabric` — on-device fabric daemon (design §2.2–§2.4, §5.1–§5.3, §5.9–§5.12).
//!
//! Owns `br-fabric` membership with quarantine-before-bridging, raw `0x8899`
//! announcements and Noise_XX link authentication, `wires.signed` gossip,
//! multi-WIRE root election with promote/demote scripts, and ubus object
//! `headwire.fabric`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::Result;
use base64::engine::general_purpose::STANDARD as B64_STANDARD;
use base64::Engine;
use headwire_fabric::bridge::{BridgeControl, LinuxBridgeControl, RecordingBridgeControl};
use headwire_fabric::config::{read_wan_up, write_atomic, FabricConfig, FabricPaths, WiresStore};
use headwire_fabric::engine::{
    DnsAction, EngineActions, FabricEngine, FabricTimings, GatewayAction, WirelessStatus,
};
use headwire_fabric::transport::{AfPacketTransport, L2Transport, SimTransport};
use headwire_proto::fabric::MAX_WIRES_BLOB_LEN;
use headwire_proto::ubus::{
    ArgSpec, BlobMsgType, Incoming, InvokeRequest, MethodSpec, UbusConn, STATUS_INVALID_ARGUMENT,
    STATUS_METHOD_NOT_FOUND, STATUS_OK, STATUS_UNKNOWN_ERROR,
};
use serde_json::{json, Map, Value};

const MAX_WIRES_BLOB_B64_LEN: usize = MAX_WIRES_BLOB_LEN.div_ceil(3) * 4;

const UBUS_RECONNECT_INTERVAL: Duration = Duration::from_millis(500);
const SIM_POLL_CAP: Duration = Duration::from_millis(100);
const REAL_POLL_CAP: Duration = Duration::from_millis(500);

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

const UPDATE_WIRES_ARGS: &[ArgSpec] = &[ArgSpec {
    name: "blob_b64",
    typ: BlobMsgType::String,
}];

const ARM_PORT_ARGS: &[ArgSpec] = &[
    ArgSpec {
        name: "port",
        typ: BlobMsgType::String,
    },
    ArgSpec {
        name: "duration_s",
        typ: BlobMsgType::Int32,
    },
];

const SET_WIRELESS_ARGS: &[ArgSpec] = &[
    ArgSpec {
        name: "associated",
        typ: BlobMsgType::BOOL,
    },
    ArgSpec {
        name: "parent_id",
        typ: BlobMsgType::String,
    },
    ArgSpec {
        name: "parent_cost",
        typ: BlobMsgType::Int32,
    },
    ArgSpec {
        name: "parent_hop_count",
        typ: BlobMsgType::Int32,
    },
    ArgSpec {
        name: "parent_path",
        typ: BlobMsgType::Array,
    },
    ArgSpec {
        name: "sta_ifname",
        typ: BlobMsgType::String,
    },
    ArgSpec {
        name: "root_id",
        typ: BlobMsgType::String,
    },
];

const STA_PORT_ARGS: &[ArgSpec] = &[ArgSpec {
    name: "ifname",
    typ: BlobMsgType::String,
}];

const FABRIC_METHODS: &[MethodSpec] = &[
    MethodSpec {
        name: "status",
        args: &[],
    },
    MethodSpec {
        name: "update_wires",
        args: UPDATE_WIRES_ARGS,
    },
    MethodSpec {
        name: "arm_port",
        args: ARM_PORT_ARGS,
    },
    MethodSpec {
        name: "pending",
        args: &[],
    },
    MethodSpec {
        name: "reload",
        args: &[],
    },
    MethodSpec {
        name: "set_wireless",
        args: SET_WIRELESS_ARGS,
    },
    MethodSpec {
        name: "add_sta_port",
        args: STA_PORT_ARGS,
    },
    MethodSpec {
        name: "remove_sta_port",
        args: STA_PORT_ARGS,
    },
];

struct Opts {
    sock_override: Option<PathBuf>,
    state_dir_override: Option<PathBuf>,
    ports_override: Option<Vec<String>>,
    sim_bus: Option<PathBuf>,
    wan_up: bool,
}

fn parse_args() -> Result<Opts, String> {
    let mut opts = Opts {
        sock_override: None,
        state_dir_override: None,
        ports_override: None,
        sim_bus: None,
        wan_up: false,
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
            "--ports" => {
                let list = args
                    .next()
                    .ok_or_else(|| "missing argument for --ports".to_string())?;
                let parsed: Vec<String> = list
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect();
                opts.ports_override = Some(parsed);
            }
            "--sim-bus" => {
                let p = args
                    .next()
                    .ok_or_else(|| "missing argument for --sim-bus".to_string())?;
                opts.sim_bus = Some(PathBuf::from(p));
            }
            "--wan-up" => {
                opts.wan_up = true;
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
    fabric_id: u32,
}

fn connect_and_register(sock_path: &Path) -> Result<RegisteredConn> {
    let mut conn = UbusConn::connect(sock_path)?;
    let fabric_id = conn.add_object("headwire.fabric", FABRIC_METHODS)?;
    Ok(RegisteredConn { conn, fabric_id })
}

fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path)
        .map(|m| m.is_file() && (m.permissions().mode() & 0o111) != 0)
        .unwrap_or(false)
}

fn run_script(path: &Path, label: &str) {
    if !is_executable(path) {
        return;
    }
    match Command::new(path).status() {
        Ok(st) if st.success() => {}
        Ok(st) => {
            eprintln!("headwire-fabric: {label} ({}) exited {st}", path.display());
        }
        Err(e) => {
            eprintln!(
                "headwire-fabric: failed to exec {label} ({}): {e}",
                path.display()
            );
        }
    }
}

fn apply_dns_action(paths: &FabricPaths, action: DnsAction) {
    match action {
        DnsAction::Set(addr) => {
            let body = format!("{addr}\n");
            if let Err(e) = write_atomic(&paths.dns_servers, body.as_bytes(), 0o644) {
                eprintln!(
                    "headwire-fabric: failed to write {}: {e:#}",
                    paths.dns_servers.display()
                );
            }
        }
        DnsAction::Clear => {
            let _ = fs::remove_file(&paths.dns_servers);
        }
    }
}

fn drain_actions(
    actions: EngineActions,
    paths: &FabricPaths,
    transport: &dyn L2Transport,
    reg: &mut Option<RegisteredConn>,
) {
    if let Some(blob) = actions.persist_wires {
        if let Err(e) = write_atomic(&paths.wires_signed, &blob, 0o644) {
            eprintln!(
                "headwire-fabric: failed to persist {}: {e:#}",
                paths.wires_signed.display()
            );
        }
    }

    for (port, frame) in actions.tx_frames {
        if let Err(e) = transport.send(&port, &frame) {
            eprintln!("headwire-fabric: tx on {port} failed: {e:#}");
        }
    }

    for gw in actions.gateway_actions {
        match gw {
            GatewayAction::Promote => run_script(&paths.promote_bin, "headwire-promote"),
            GatewayAction::Demote => run_script(&paths.demote_bin, "headwire-demote"),
        }
    }

    if let Some(dns) = actions.dns_action {
        apply_dns_action(paths, dns);
    }

    if let Some(ref mut r) = reg {
        for ev in actions.notifications {
            if let Err(e) = r.conn.notify(r.fabric_id, ev.method, &ev.data) {
                eprintln!("headwire-fabric: ubus notify {} failed: {e:#}", ev.method);
            }
        }
    }
}

fn parse_wire_id_hex(s: &str) -> Option<[u8; 6]> {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return None;
    }
    let bytes = hex::decode(trimmed).ok()?;
    if bytes.len() != 6 {
        return None;
    }
    let mut out = [0u8; 6];
    out.copy_from_slice(&bytes);
    Some(out)
}

fn handle_invoke<B: BridgeControl>(
    req: &InvokeRequest,
    paths: &FabricPaths,
    cli_ports: Option<&[String]>,
    engine: &mut FabricEngine,
    bridge: &mut B,
    transport: &mut dyn L2Transport,
    conn: &mut UbusConn,
) -> Result<EngineActions> {
    let now = Instant::now();
    let mut deferred = EngineActions::default();

    match req.method.as_str() {
        "status" => {
            let out = engine.status_json(bridge);
            conn.reply_data(req, &out)?;
            conn.reply_status(req, STATUS_OK)?;
        }
        "update_wires" => {
            let Some(b64) = req.args.get("blob_b64").and_then(Value::as_str) else {
                conn.reply_status(req, STATUS_INVALID_ARGUMENT)?;
                return Ok(deferred);
            };
            let trimmed = b64.trim();
            if trimmed.is_empty() || trimmed.len() > MAX_WIRES_BLOB_B64_LEN {
                eprintln!("headwire-fabric: update_wires rejected: invalid blob_b64 size");
                conn.reply_status(req, STATUS_INVALID_ARGUMENT)?;
                return Ok(deferred);
            }
            let Ok(blob) = B64_STANDARD.decode(trimmed) else {
                conn.reply_status(req, STATUS_INVALID_ARGUMENT)?;
                return Ok(deferred);
            };
            if blob.len() > MAX_WIRES_BLOB_LEN {
                eprintln!("headwire-fabric: update_wires rejected: blob exceeds maximum size");
                conn.reply_status(req, STATUS_INVALID_ARGUMENT)?;
                return Ok(deferred);
            }
            let verified = engine.wires().verify_candidate(
                &blob,
                &engine.config().head_verify,
                engine.config().site8,
            );
            match verified {
                Ok(None) => {
                    let mut out = Map::new();
                    out.insert("updated".to_string(), json!(false));
                    out.insert("version".to_string(), json!(engine.wires().version));
                    conn.reply_data(req, &out)?;
                    conn.reply_status(req, STATUS_OK)?;
                }
                Ok(Some((version, entries))) => {
                    if let Err(e) = write_atomic(&paths.wires_signed, &blob, 0o644) {
                        eprintln!(
                            "headwire-fabric: failed to persist {}: {e:#}",
                            paths.wires_signed.display()
                        );
                        conn.reply_status(req, STATUS_UNKNOWN_ERROR)?;
                        return Ok(deferred);
                    }
                    deferred = engine.commit_wires(blob, version, entries, now, bridge);
                    let mut out = Map::new();
                    out.insert("updated".to_string(), json!(true));
                    out.insert("version".to_string(), json!(version));
                    conn.reply_data(req, &out)?;
                    conn.reply_status(req, STATUS_OK)?;
                }
                Err(e) => {
                    eprintln!("headwire-fabric: update_wires rejected: {e:#}");
                    conn.reply_status(req, STATUS_INVALID_ARGUMENT)?;
                }
            }
        }
        "arm_port" => {
            let Some(port) = req.args.get("port").and_then(Value::as_str) else {
                conn.reply_status(req, STATUS_INVALID_ARGUMENT)?;
                return Ok(deferred);
            };
            let duration_s = req
                .args
                .get("duration_s")
                .and_then(Value::as_i64)
                .map(|v| v.clamp(i32::MIN as i64, i32::MAX as i64) as i32)
                .unwrap_or(0);
            match engine.arm_port(port, duration_s, now, bridge) {
                Ok(act) => {
                    deferred = act;
                    let mut out = Map::new();
                    out.insert("armed".to_string(), json!(true));
                    out.insert("port".to_string(), json!(port));
                    conn.reply_data(req, &out)?;
                    conn.reply_status(req, STATUS_OK)?;
                }
                Err(e) => {
                    eprintln!("headwire-fabric: arm_port failed: {e:#}");
                    conn.reply_status(req, STATUS_INVALID_ARGUMENT)?;
                }
            }
        }
        "pending" => {
            let list: Vec<Value> = engine
                .pending_peers()
                .into_iter()
                .map(|p| json!(p))
                .collect();
            let mut out = Map::new();
            out.insert("pending".to_string(), Value::Array(list));
            conn.reply_data(req, &out)?;
            conn.reply_status(req, STATUS_OK)?;
        }
        "reload" => {
            let mut new_cfg = engine.config().clone();
            new_cfg.reload(paths, cli_ports);
            deferred = engine.apply_reloaded_config(new_cfg, now, bridge);
            let watched = engine.watched_ports();
            let _ = transport.watch_ports(&watched);
            let ports = engine.wired_ports();
            let mut out = Map::new();
            out.insert("reloaded".to_string(), json!(true));
            out.insert("ports".to_string(), json!(ports));
            conn.reply_data(req, &out)?;
            conn.reply_status(req, STATUS_OK)?;
        }
        "set_wireless" => {
            let associated = req
                .args
                .get("associated")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let parent_id = req
                .args
                .get("parent_id")
                .and_then(Value::as_str)
                .and_then(parse_wire_id_hex);
            let parent_cost = req.args.get("parent_cost").and_then(|v| {
                v.as_u64()
                    .map(|c| c.min(u32::MAX as u64) as u32)
                    .or_else(|| {
                        v.as_i64()
                            .filter(|&c| c >= 0)
                            .map(|c| c.min(u32::MAX as i64) as u32)
                    })
            });
            let parent_hop_count = req
                .args
                .get("parent_hop_count")
                .and_then(|v| {
                    v.as_u64().map(|c| c.min(u8::MAX as u64) as u8).or_else(|| {
                        v.as_i64()
                            .filter(|&c| c >= 0)
                            .map(|c| c.min(u8::MAX as i64) as u8)
                    })
                })
                .unwrap_or(0);
            let parent_path = req
                .args
                .get("parent_path")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .filter_map(parse_wire_id_hex)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let root_id = req
                .args
                .get("root_id")
                .and_then(Value::as_str)
                .and_then(parse_wire_id_hex);
            let sta_ifname = req
                .args
                .get("sta_ifname")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            deferred = engine.set_wireless_status(
                WirelessStatus {
                    associated,
                    parent_id,
                    parent_cost,
                    parent_hop_count,
                    parent_path,
                    root_id,
                    sta_ifname,
                },
                now,
                bridge,
            );
            let _ = transport.watch_ports(&engine.watched_ports());
            let mut out = Map::new();
            out.insert("ok".to_string(), json!(true));
            conn.reply_data(req, &out)?;
            conn.reply_status(req, STATUS_OK)?;
        }
        "add_sta_port" => {
            let Some(ifname) = req.args.get("ifname").and_then(Value::as_str) else {
                conn.reply_status(req, STATUS_INVALID_ARGUMENT)?;
                return Ok(deferred);
            };
            match engine.add_sta_port(ifname, now, bridge) {
                Ok(act) => {
                    deferred = act;
                    let _ = transport.watch_ports(&engine.watched_ports());
                    let mut out = Map::new();
                    out.insert("ok".to_string(), json!(true));
                    out.insert("ifname".to_string(), json!(ifname.trim()));
                    conn.reply_data(req, &out)?;
                    conn.reply_status(req, STATUS_OK)?;
                }
                Err(e) => {
                    eprintln!("headwire-fabric: add_sta_port failed: {e:#}");
                    conn.reply_status(req, STATUS_INVALID_ARGUMENT)?;
                }
            }
        }
        "remove_sta_port" => {
            let Some(ifname) = req.args.get("ifname").and_then(Value::as_str) else {
                conn.reply_status(req, STATUS_INVALID_ARGUMENT)?;
                return Ok(deferred);
            };
            match engine.remove_sta_port(ifname, now, bridge) {
                Ok(act) => {
                    deferred = act;
                    let _ = transport.watch_ports(&engine.watched_ports());
                    let mut out = Map::new();
                    out.insert("ok".to_string(), json!(true));
                    out.insert("ifname".to_string(), json!(ifname.trim()));
                    conn.reply_data(req, &out)?;
                    conn.reply_status(req, STATUS_OK)?;
                }
                Err(e) => {
                    eprintln!("headwire-fabric: remove_sta_port failed: {e:#}");
                    conn.reply_status(req, STATUS_INVALID_ARGUMENT)?;
                }
            }
        }
        _ => {
            conn.reply_status(req, STATUS_METHOD_NOT_FOUND)?;
        }
    }

    Ok(deferred)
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

fn run_loop<B: BridgeControl>(
    opts: Opts,
    paths: FabricPaths,
    mut engine: FabricEngine,
    mut bridge: B,
    mut transport: Box<dyn L2Transport>,
    sock_path: PathBuf,
) -> ExitCode {
    let poll_cap = if opts.sim_bus.is_some() {
        SIM_POLL_CAP
    } else {
        REAL_POLL_CAP
    };
    let mut reg: Option<RegisteredConn> = None;
    let mut reconnect_at: Option<Instant> = Some(Instant::now());

    // Initial carrier and WAN sync.
    let init_now = Instant::now();
    for port in engine.wired_ports() {
        let up = transport.carrier_up(&port);
        let act = engine.set_carrier(&port, up, init_now, &mut bridge);
        drain_actions(act, &paths, transport.as_ref(), &mut reg);
    }
    let wan_up = read_wan_up(
        &paths,
        opts.wan_up,
        engine.config().wan_port.as_deref(),
        |p| transport.carrier_up(p),
    );
    let wan_act = engine.set_wan_present(wan_up, init_now, &mut bridge);
    drain_actions(wan_act, &paths, transport.as_ref(), &mut reg);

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

        // Sync carrier state for wired ports and dynamic WAN flag.
        let ports = engine.wired_ports();
        for port in &ports {
            let up = transport.carrier_up(port);
            let act = engine.set_carrier(port, up, now, &mut bridge);
            if !act.is_empty() {
                drain_actions(act, &paths, transport.as_ref(), &mut reg);
            }
        }
        let wan_now = read_wan_up(
            &paths,
            opts.wan_up,
            engine.config().wan_port.as_deref(),
            |p| transport.carrier_up(p),
        );
        let wan_act = engine.set_wan_present(wan_now, now, &mut bridge);
        if !wan_act.is_empty() {
            drain_actions(wan_act, &paths, transport.as_ref(), &mut reg);
        }

        // Drain all queued L2 frames without blocking.
        while let Ok(Some(frame)) = transport.recv() {
            let act = engine.handle_frame(&frame.port, &frame.payload, Instant::now(), &mut bridge);
            if !act.is_empty() {
                drain_actions(act, &paths, transport.as_ref(), &mut reg);
            }
        }

        // Advance timers.
        let tick_act = engine.tick(Instant::now(), &mut bridge);
        if !tick_act.is_empty() {
            drain_actions(tick_act, &paths, transport.as_ref(), &mut reg);
        }

        let timeout_ms = next_timeout_ms(
            &[
                engine.next_deadline(),
                if reg.is_none() { reconnect_at } else { None },
            ],
            poll_cap,
        );

        let mut pollfds: Vec<libc::pollfd> = Vec::new();
        let ubus_idx = if let Some(ref r) = reg {
            let idx = pollfds.len();
            pollfds.push(libc::pollfd {
                fd: r.conn.raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            });
            Some(idx)
        } else {
            None
        };
        for fd in transport.poll_fds() {
            pollfds.push(libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            });
        }

        let rc = if pollfds.is_empty() {
            unsafe { libc::poll(std::ptr::null_mut(), 0, timeout_ms) }
        } else {
            unsafe {
                libc::poll(
                    pollfds.as_mut_ptr(),
                    pollfds.len() as libc::nfds_t,
                    timeout_ms,
                )
            }
        };
        if rc < 0 {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::EINTR) {
                continue;
            }
            eprintln!("headwire-fabric: poll error: {err}");
            break;
        }

        if let Some(idx) = ubus_idx {
            if (pollfds[idx].revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR)) != 0 {
                let mut drop_conn = false;
                let mut deferred = EngineActions::default();
                if let Some(ref mut r) = reg {
                    match r.conn.read_message() {
                        Ok(Incoming::Invoke(req)) if req.obj_id == r.fabric_id => {
                            match handle_invoke(
                                &req,
                                &paths,
                                opts.ports_override.as_deref(),
                                &mut engine,
                                &mut bridge,
                                transport.as_mut(),
                                &mut r.conn,
                            ) {
                                Ok(act) => deferred = act,
                                Err(e) => {
                                    eprintln!("headwire-fabric: ubus reply failed: {e:#}");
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
                if !deferred.is_empty() {
                    drain_actions(deferred, &paths, transport.as_ref(), &mut reg);
                }
            }
        }
    }

    if let Some(mut r) = reg {
        let _ = r.conn.remove_object(r.fabric_id);
    }

    ExitCode::SUCCESS
}

fn main() -> ExitCode {
    let opts = match parse_args() {
        Ok(o) => o,
        Err(e) => {
            eprintln!("headwire-fabric: {e}");
            eprintln!(
                "usage: headwire-fabric [-s|-u <ubus.sock>] [-d <state_dir>] [--ports p1,p2] [--sim-bus <dir>] [--wan-up]"
            );
            return ExitCode::from(2);
        }
    };

    install_signal_handlers();

    let mut paths = FabricPaths::from_env();
    if let Some(ref dir) = opts.state_dir_override {
        paths = paths.with_state_dir(dir);
    }
    let sock_path = opts
        .sock_override
        .clone()
        .unwrap_or_else(|| paths.ubus_sock.clone());

    let cfg = match FabricConfig::load(&paths, opts.ports_override.as_deref()) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("headwire-fabric: failed to load config: {e:#}");
            return ExitCode::FAILURE;
        }
    };

    // §2.3 graceful degradation on <64 MiB devices.
    if cfg.eligibility.degraded {
        run_script(&paths.degrade_bin, "headwire-degrade");
    }

    let wires = WiresStore::load(&paths.wires_signed, &cfg.head_verify, cfg.site8);
    let timings = FabricTimings::from_env(paths.is_prefixed());
    let now = Instant::now();

    let mut transport: Box<dyn L2Transport> = match opts.sim_bus {
        Some(ref dir) => match SimTransport::new(dir.clone(), cfg.identity.wire_id) {
            Ok(t) => Box::new(t),
            Err(e) => {
                eprintln!("headwire-fabric: failed to init sim transport: {e:#}");
                return ExitCode::FAILURE;
            }
        },
        None => Box::new(AfPacketTransport::new(paths.sys_class_net.clone())),
    };
    if let Err(e) = transport.watch_ports(&cfg.ports) {
        eprintln!("headwire-fabric: watch_ports failed: {e:#}");
        return ExitCode::FAILURE;
    }

    if opts.sim_bus.is_some() {
        let mut br = RecordingBridgeControl::new(Some(paths.bridge_state.clone()));
        let engine = FabricEngine::new(cfg, wires, timings, now, &mut br);
        log_startup(&engine);
        run_loop(opts, paths, engine, br, transport, sock_path)
    } else {
        let mut br =
            LinuxBridgeControl::new(paths.ip_bin.clone(), paths.bridge_bin.clone(), "br-fabric");
        let engine = FabricEngine::new(cfg, wires, timings, now, &mut br);
        log_startup(&engine);
        run_loop(opts, paths, engine, br, transport, sock_path)
    }
}

fn log_startup(engine: &FabricEngine) {
    eprintln!(
        "headwire-fabric: wire_id {} site {} ports {:?} adoption {} gateway_eligible={} parent_eligible={} degraded={}",
        hex::encode(engine.config().identity.wire_id),
        engine.config().site_id,
        engine.config().ports,
        engine.config().adoption.as_str(),
        engine.config().eligibility.gateway_eligible,
        engine.config().eligibility.parent_eligible,
        engine.config().eligibility.degraded,
    );
}
