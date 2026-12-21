//! `headwire` — unified on-device daemon (design §3, §4, §6.1, §6.2, §6.4, §8).
//!
//! Combines the commit-confirm watchdog (`headwire.safety`), the `sysupgrade`
//! verification/trigger control plane (`headwire.upgrade`), and the Noise XX
//! management transport + ubus relay in one stripped static Rust binary.
//!
//! Startup order: `safety::boot_sequence()` always runs first (before any
//! network or agent activity). On crash inside a confirm window, `procd`
//! respawns `headwire`, which sees `/var/run/headwire.pending` and rolls back
//! immediately.

mod agent;
mod device;
mod safety;
mod tailscale;
mod upgrade;
mod wifi;

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use headwire_proto::ubus::{Incoming, UbusConn};

use crate::agent::{AgentControl, AgentOpts};
use crate::device::DEVICE_METHODS;
use crate::safety::{
    arm_stable, boot_sequence, bootcount_clear, store_init, Paths, SafetyState, SAFETY_METHODS,
};
use crate::tailscale::TAILSCALE_METHODS;
use crate::upgrade::{UpgradeStagingState, UPGRADE_METHODS};
use crate::wifi::WIFI_METHODS;

/// Retry interval when `ubusd` is temporarily unavailable.
const UBUS_RECONNECT_INTERVAL: Duration = Duration::from_millis(500);

static STOP_REQUESTED: AtomicBool = AtomicBool::new(false);

extern "C" fn handle_signal(_sig: libc::c_int) {
    STOP_REQUESTED.store(true, Ordering::SeqCst);
}

fn install_signal_handlers() {
    unsafe {
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = handle_signal as *const () as usize;
        libc::sigemptyset(&mut sa.sa_mask);
        // No SA_RESTART so poll(2) wakes immediately with EINTR.
        sa.sa_flags = 0;
        libc::sigaction(libc::SIGTERM, &sa, std::ptr::null_mut());
        libc::sigaction(libc::SIGINT, &sa, std::ptr::null_mut());
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Unified,
    SafetyOnly,
    AgentOnly,
}

struct Opts {
    mode: Mode,
    sock_override: Option<PathBuf>,
    state_dir_override: Option<PathBuf>,
    seed_path: Option<PathBuf>,
    no_browse: bool,
}

fn parse_args() -> Result<Opts, String> {
    let mut opts = Opts {
        mode: Mode::Unified,
        sock_override: None,
        state_dir_override: None,
        seed_path: None,
        no_browse: false,
    };

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--safety-only" => {
                if opts.mode == Mode::AgentOnly {
                    return Err("cannot combine --safety-only and --agent-only".to_string());
                }
                opts.mode = Mode::SafetyOnly;
            }
            "--agent-only" => {
                if opts.mode == Mode::SafetyOnly {
                    return Err("cannot combine --safety-only and --agent-only".to_string());
                }
                opts.mode = Mode::AgentOnly;
            }
            "-s" | "-u" => {
                let Some(p) = args.next() else {
                    return Err(format!("missing argument for {arg}"));
                };
                opts.sock_override = Some(PathBuf::from(p));
            }
            "-d" => {
                let Some(p) = args.next() else {
                    return Err("missing argument for -d".to_string());
                };
                opts.state_dir_override = Some(PathBuf::from(p));
            }
            "-b" => {
                let Some(p) = args.next() else {
                    return Err("missing argument for -b".to_string());
                };
                opts.seed_path = Some(PathBuf::from(p));
            }
            "-B" => {
                opts.no_browse = true;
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
            s if s.starts_with("-b") && s.len() > 2 => {
                opts.seed_path = Some(PathBuf::from(&s[2..]));
            }
            _ => return Err(format!("unknown argument: {arg}")),
        }
    }

    Ok(opts)
}

struct RegisteredConn {
    conn: UbusConn,
    safety_id: u32,
    upgrade_id: u32,
    wifi_id: u32,
    tailscale_id: u32,
    device_id: u32,
}

fn connect_and_register(sock_path: &std::path::Path) -> anyhow::Result<RegisteredConn> {
    let mut conn = UbusConn::connect(sock_path)?;
    let safety_id = conn.add_object("headwire.safety", SAFETY_METHODS)?;
    let upgrade_id = conn.add_object("headwire.upgrade", UPGRADE_METHODS)?;
    let wifi_id = conn.add_object("headwire.wifi", WIFI_METHODS)?;
    let tailscale_id = conn.add_object("headwire.tailscale", TAILSCALE_METHODS)?;
    let device_id = conn.add_object("headwire.device", DEVICE_METHODS)?;
    Ok(RegisteredConn {
        conn,
        safety_id,
        upgrade_id,
        wifi_id,
        tailscale_id,
        device_id,
    })
}

fn next_timeout_ms(deadlines: &[Option<Instant>]) -> i32 {
    let now = Instant::now();
    let Some(earliest) = deadlines.iter().copied().flatten().min() else {
        return -1;
    };
    if earliest <= now {
        return 0;
    }
    let dur = earliest.duration_since(now);
    let ms = dur.as_millis();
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
            eprintln!("headwire: {e}");
            eprintln!(
                "usage: headwire [--safety-only | --agent-only] [-s|-u <ubus.sock>] [-d <state_dir>] [-b <bootstrap.json>] [-B]"
            );
            return ExitCode::from(2);
        }
    };

    let paths = Paths::from_env();
    let sock_path = opts
        .sock_override
        .unwrap_or_else(|| paths.ubus_sock.clone());
    let state_dir = opts
        .state_dir_override
        .unwrap_or_else(|| paths.root.clone());

    if opts.mode == Mode::AgentOnly {
        unsafe {
            libc::signal(libc::SIGPIPE, libc::SIG_IGN);
        }
        let agent_opts = AgentOpts {
            state_dir,
            seed_path: opts.seed_path,
            ubus_path: sock_path,
            no_browse: opts.no_browse,
        };
        if let Err(e) = agent::run(agent_opts, false, None) {
            eprintln!("headwire: {e:#}");
            return ExitCode::FAILURE;
        }
        return ExitCode::SUCCESS;
    }

    install_signal_handlers();

    // Safety boot sequence MUST run before any network or agent activity.
    if store_init(&paths).is_err() {
        eprintln!("headwire: config store unusable, refusing to start");
        return ExitCode::FAILURE;
    }

    boot_sequence(&paths);
    let stable_deadline = arm_stable(&paths);

    // In unified mode, spawn the management transport supervisor thread after
    // safety boot_sequence() has completed.
    let device_agent_ctrl = if opts.mode == Mode::Unified {
        if paths.root.join("gateway/tailscale.json").exists() {
            if let Err(e) = tailscale::reconcile(&paths) {
                eprintln!("headwire: tailscale reconcile: {e}; retrying in background");
                let retry_paths = paths.clone();
                thread::spawn(move || {
                    for attempt in 1..=12 {
                        thread::sleep(Duration::from_secs(5));
                        if STOP_REQUESTED.load(Ordering::SeqCst) {
                            return;
                        }
                        match tailscale::reconcile(&retry_paths) {
                            Ok(_) => return,
                            Err(e) => {
                                eprintln!("headwire: tailscale reconcile retry {attempt}/12: {e}");
                            }
                        }
                    }
                });
            }
        }
        let allow_missing_seed = opts.seed_path.is_none();
        let agent_ctrl = AgentControl::new(state_dir.join("heads.signed"));
        let agent_ctrl_bg = agent_ctrl.clone();
        let agent_opts = AgentOpts {
            state_dir,
            seed_path: opts.seed_path,
            ubus_path: sock_path.clone(),
            no_browse: opts.no_browse,
        };
        thread::spawn(move || {
            if let Err(e) = agent::run(agent_opts, allow_missing_seed, Some(agent_ctrl_bg)) {
                eprintln!("headwire: agent supervisor stopped: {e:#}");
            }
        });
        Some(agent_ctrl)
    } else {
        None
    };

    let mut state = SafetyState::new(paths, stable_deadline);
    let mut staging = UpgradeStagingState::default();
    let mut reg: Option<RegisteredConn> = None;
    let mut reconnect_at: Option<Instant> = Some(Instant::now());

    while !STOP_REQUESTED.load(Ordering::SeqCst) {
        let now = Instant::now();

        if let Some(dl) = state.confirm_deadline {
            if now >= dl {
                let rec = state.confirm_expired();
                if let Some(ref mut r) = reg {
                    let mut payload = serde_json::Map::new();
                    payload.insert(
                        "count".to_string(),
                        serde_json::Value::Number(rec.count.into()),
                    );
                    payload.insert(
                        "reason".to_string(),
                        serde_json::Value::String(
                            rec.last_reason
                                .unwrap_or_else(|| "confirm_timeout".to_string()),
                        ),
                    );
                    if let Err(e) = r.conn.notify(r.safety_id, "rollback", &payload) {
                        eprintln!("headwire: ubus rollback notify failed: {e}");
                        reg = None;
                        reconnect_at = Some(Instant::now() + UBUS_RECONNECT_INTERVAL);
                    }
                }
            }
        }

        if let Some(dl) = state.stable_deadline {
            if now >= dl {
                state.stable_deadline = None;
                let _ = bootcount_clear(&state.paths);
            }
        }

        if reg.is_none() {
            if let Some(at) = reconnect_at {
                if Instant::now() >= at {
                    match connect_and_register(&sock_path) {
                        Ok(r) => {
                            reg = Some(r);
                            reconnect_at = None;
                        }
                        Err(_) => {
                            reconnect_at = Some(Instant::now() + UBUS_RECONNECT_INTERVAL);
                        }
                    }
                }
            }
        }

        let timeout_ms = next_timeout_ms(&[
            state.confirm_deadline,
            state.stable_deadline,
            if reg.is_none() { reconnect_at } else { None },
        ]);

        if let Some(ref mut r) = reg {
            let mut pfd = libc::pollfd {
                fd: r.conn.raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            let rc = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
            if rc < 0 {
                let err = std::io::Error::last_os_error();
                if err.raw_os_error() == Some(libc::EINTR) {
                    continue;
                }
                eprintln!("headwire: poll error: {err}");
                break;
            }
            if rc > 0 && (pfd.revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR)) != 0 {
                match r.conn.read_message() {
                    Ok(Incoming::Invoke(req)) => {
                        let res = if req.obj_id == r.safety_id {
                            state.handle_invoke(&mut r.conn, &req)
                        } else if req.obj_id == r.upgrade_id {
                            upgrade::handle_invoke(
                                &state.paths,
                                state.confirm_pending(),
                                &mut staging,
                                &mut r.conn,
                                &req,
                            )
                        } else if req.obj_id == r.wifi_id {
                            wifi::handle_invoke(&mut r.conn, &req)
                        } else if req.obj_id == r.tailscale_id {
                            tailscale::handle_invoke(&state.paths, &mut r.conn, &req)
                        } else if req.obj_id == r.device_id {
                            device::handle_invoke(
                                &state.paths,
                                device_agent_ctrl.as_ref(),
                                &mut r.conn,
                                &req,
                            )
                        } else {
                            Ok(())
                        };
                        if let Err(e) = res {
                            eprintln!("headwire: ubus reply failed: {e}");
                            reg = None;
                            reconnect_at = Some(Instant::now() + UBUS_RECONNECT_INTERVAL);
                        }
                    }
                    Ok(Incoming::Other(_)) => {}
                    Err(_) => {
                        reg = None;
                        reconnect_at = Some(Instant::now() + UBUS_RECONNECT_INTERVAL);
                    }
                }
            }
        } else {
            let rc = unsafe { libc::poll(std::ptr::null_mut(), 0, timeout_ms) };
            if rc < 0 {
                let err = std::io::Error::last_os_error();
                if err.raw_os_error() == Some(libc::EINTR) {
                    continue;
                }
                break;
            }
        }
    }

    if let Some(mut r) = reg {
        let _ = r.conn.remove_object(r.device_id);
        let _ = r.conn.remove_object(r.tailscale_id);
        let _ = r.conn.remove_object(r.wifi_id);
        let _ = r.conn.remove_object(r.upgrade_id);
        let _ = r.conn.remove_object(r.safety_id);
    }

    ExitCode::SUCCESS
}
