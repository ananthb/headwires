//! headwire-safety — commit-confirm watchdog and boot counter (design §6.4).
//!
//! Deliberately self-contained: does not link `headwire-agent`, share its
//! process, or read its state. The only thing it accepts from the agent is a
//! one-way `confirm` over ubus, and the only thing it does with the absence of
//! one is roll back.

mod bootcount;
mod store;

use std::fs::{self, OpenOptions};
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use headwire_proto::ubus::{
    ArgSpec, BlobMsgType, Incoming, InvokeRequest, MethodSpec, UbusConn, STATUS_INVALID_ARGUMENT,
    STATUS_METHOD_NOT_FOUND, STATUS_NOT_SUPPORTED, STATUS_OK, STATUS_UNKNOWN_ERROR,
};
use serde_json::{Map, Value};

use crate::bootcount::{arm_stable, boot_sequence, bootcount_clear, bootcount_read};
use crate::store::{
    decode_tarball_b64, hw_reboot, link_target, manifest_read_generation, store_apply,
    store_commit, store_has_candidate, store_init, store_promote_bootstrap, store_prune,
    store_revert_lastgood, store_stage, write_file_0600, Paths,
};

/// Commit-confirm window (design §6.4).
const HW_CONFIRM_TIMEOUT_MS: u64 = 90 * 1000;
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

const APPLY_ARGS: &[ArgSpec] = &[
    ArgSpec {
        name: "tarball",
        typ: BlobMsgType::String,
    },
    ArgSpec {
        name: "tarball_b64",
        typ: BlobMsgType::String,
    },
];

const SAFETY_METHODS: &[MethodSpec] = &[
    MethodSpec {
        name: "apply",
        args: APPLY_ARGS,
    },
    MethodSpec {
        name: "confirm",
        args: &[],
    },
    MethodSpec {
        name: "status",
        args: &[],
    },
];

struct DaemonState {
    paths: Paths,
    confirm_deadline: Option<Instant>,
    stable_deadline: Option<Instant>,
}

impl DaemonState {
    fn confirm_pending(&self) -> bool {
        self.confirm_deadline.is_some()
    }

    fn arm_confirm(&mut self) {
        if OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&self.paths.pending)
            .is_err()
        {
            eprintln!(
                "headwire-safety: could not create {}",
                self.paths.pending.display()
            );
        }

        self.confirm_deadline = Some(Instant::now() + Duration::from_millis(HW_CONFIRM_TIMEOUT_MS));
        eprintln!("headwire-safety: commit-confirm armed, {HW_CONFIRM_TIMEOUT_MS} ms");
    }

    fn disarm_confirm(&mut self) {
        self.confirm_deadline = None;
        let _ = fs::remove_file(&self.paths.pending);
    }

    fn note_confirm(&mut self) {
        if self.confirm_pending() {
            eprintln!("headwire-safety: confirmed, disarming");
            self.disarm_confirm();
            store_promote_bootstrap(&self.paths);
            store_prune(&self.paths);
        }
    }

    fn confirm_expired(&mut self) {
        eprintln!(
            "headwire-safety: commit-confirm window expired with no confirm, rolling back"
        );
        self.confirm_deadline = None;
        let _ = fs::remove_file(&self.paths.pending);

        if store_revert_lastgood(&self.paths).is_err() {
            hw_reboot(&self.paths, "lastgood reload failed after rollback");
        }
    }

    fn handle_apply(&mut self, args: &Map<String, Value>) -> i32 {
        let tarball = args.get("tarball").and_then(Value::as_str);
        let tarball_b64 = args.get("tarball_b64").and_then(Value::as_str);

        if tarball.is_some() == tarball_b64.is_some() {
            return STATUS_INVALID_ARGUMENT;
        }

        if self.confirm_pending() {
            eprintln!("headwire-safety: apply refused, a confirm is still pending");
            return STATUS_NOT_SUPPORTED;
        }

        if let Some(b64) = tarball_b64 {
            let decoded = match decode_tarball_b64(b64) {
                Ok(buf) => buf,
                Err(e) => {
                    eprintln!("headwire-safety: {e}");
                    return STATUS_INVALID_ARGUMENT;
                }
            };

            if write_file_0600(&self.paths.apply_tmp, &decoded).is_err() {
                return STATUS_UNKNOWN_ERROR;
            }

            let tmp_str = self.paths.apply_tmp.to_string_lossy().into_owned();
            let rc = store_stage(&self.paths, &tmp_str);
            let _ = fs::remove_file(&self.paths.apply_tmp);
            if rc.is_err() {
                return STATUS_UNKNOWN_ERROR;
            }
        } else if let Some(tb) = tarball {
            if store_stage(&self.paths, tb).is_err() {
                return STATUS_UNKNOWN_ERROR;
            }
        }

        if store_commit(&self.paths).is_err() {
            return STATUS_UNKNOWN_ERROR;
        }

        // Arm before applying: applying is what may sever the management path.
        self.arm_confirm();

        if store_apply(&self.paths).is_err() {
            eprintln!("headwire-safety: apply of new running config failed, rolling back now");
            self.disarm_confirm();
            if store_revert_lastgood(&self.paths).is_err() {
                hw_reboot(&self.paths, "lastgood reload failed after a failed apply");
            }
            return STATUS_UNKNOWN_ERROR;
        }

        STATUS_OK
    }

    fn build_status(&self) -> Map<String, Value> {
        let mut out = Map::new();
        out.insert(
            "confirm_pending".to_string(),
            Value::Bool(self.confirm_pending()),
        );
        out.insert(
            "bootcount".to_string(),
            Value::Number((bootcount_read(&self.paths) as u64).into()),
        );
        out.insert(
            "candidate_staged".to_string(),
            Value::Bool(store_has_candidate(&self.paths)),
        );

        if let Some(running) = link_target(&self.paths.running) {
            let mpath = self
                .paths
                .config_dir
                .join(&running)
                .join("manifest.json");
            out.insert("running".to_string(), Value::String(running));
            if let Some(gen) = manifest_read_generation(&mpath) {
                out.insert("generation".to_string(), Value::Number(gen.into()));
            }
        }

        if let Some(lastgood) = link_target(&self.paths.lastgood) {
            out.insert("lastgood".to_string(), Value::String(lastgood));
        }

        out
    }

    fn handle_invoke(&mut self, conn: &mut UbusConn, req: &InvokeRequest) -> anyhow::Result<()> {
        match req.method.as_str() {
            "apply" => {
                let status = self.handle_apply(&req.args);
                conn.reply_status(req, status)?;
            }
            "confirm" => {
                self.note_confirm();
                conn.reply_status(req, STATUS_OK)?;
            }
            "status" => {
                let data = self.build_status();
                conn.reply_data(req, &data)?;
                conn.reply_status(req, STATUS_OK)?;
            }
            _ => {
                conn.reply_status(req, STATUS_METHOD_NOT_FOUND)?;
            }
        }
        Ok(())
    }
}

fn parse_args() -> Result<Option<PathBuf>, String> {
    let mut args = std::env::args().skip(1);
    let mut sock_override: Option<PathBuf> = None;

    while let Some(arg) = args.next() {
        if arg == "-s" {
            let Some(p) = args.next() else {
                return Err("missing argument for -s".to_string());
            };
            sock_override = Some(PathBuf::from(p));
        } else if let Some(rest) = arg.strip_prefix("-s") {
            if rest.is_empty() {
                return Err("missing argument for -s".to_string());
            }
            sock_override = Some(PathBuf::from(rest));
        } else {
            return Err(format!("unknown argument: {arg}"));
        }
    }

    Ok(sock_override)
}

fn connect_and_register(sock_path: &PathBuf) -> anyhow::Result<(UbusConn, u32)> {
    let mut conn = UbusConn::connect(sock_path)?;
    let obj_id = conn.add_object("headwire.safety", SAFETY_METHODS)?;
    Ok((conn, obj_id))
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
    let sock_override = match parse_args() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("headwire-safety: {e}");
            eprintln!("usage: headwire-safety [-s <ubus.sock>]");
            return ExitCode::from(2);
        }
    };

    install_signal_handlers();

    let paths = Paths::from_env();
    let sock_path = sock_override.unwrap_or_else(|| paths.ubus_sock.clone());

    if store_init(&paths).is_err() {
        eprintln!("headwire-safety: config store unusable, refusing to start");
        return ExitCode::FAILURE;
    }

    boot_sequence(&paths);
    let stable_deadline = arm_stable(&paths);

    let mut state = DaemonState {
        paths,
        confirm_deadline: None,
        stable_deadline,
    };

    let mut conn_state: Option<(UbusConn, u32)> = None;
    let mut reconnect_at: Option<Instant> = Some(Instant::now());

    while !STOP_REQUESTED.load(Ordering::SeqCst) {
        let now = Instant::now();

        if let Some(dl) = state.confirm_deadline {
            if now >= dl {
                state.confirm_expired();
            }
        }

        if let Some(dl) = state.stable_deadline {
            if now >= dl {
                state.stable_deadline = None;
                let _ = bootcount_clear(&state.paths);
            }
        }

        if conn_state.is_none() {
            if let Some(at) = reconnect_at {
                if Instant::now() >= at {
                    match connect_and_register(&sock_path) {
                        Ok((conn, obj_id)) => {
                            conn_state = Some((conn, obj_id));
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
            if conn_state.is_none() {
                reconnect_at
            } else {
                None
            },
        ]);

        if let Some((ref mut conn, _)) = conn_state {
            let mut pfd = libc::pollfd {
                fd: conn.raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            let rc = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
            if rc < 0 {
                let err = std::io::Error::last_os_error();
                if err.raw_os_error() == Some(libc::EINTR) {
                    continue;
                }
                eprintln!("headwire-safety: poll error: {err}");
                break;
            }
            if rc > 0 && (pfd.revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR)) != 0 {
                match conn.read_message() {
                    Ok(Incoming::Invoke(req)) => {
                        if let Err(e) = state.handle_invoke(conn, &req) {
                            eprintln!("headwire-safety: ubus reply failed: {e}");
                            conn_state = None;
                            reconnect_at = Some(Instant::now() + UBUS_RECONNECT_INTERVAL);
                        }
                    }
                    Ok(Incoming::Other(_)) => {}
                    Err(_) => {
                        conn_state = None;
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

    if let Some((mut conn, obj_id)) = conn_state {
        let _ = conn.remove_object(obj_id);
    }

    ExitCode::SUCCESS
}
