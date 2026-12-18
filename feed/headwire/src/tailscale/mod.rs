//! On-device Tailscale gateway reconciler and status provider (`headwire.tailscale`).
//!
//! Reads `<HW_PREFIX>/etc/headwire/gateway/tailscale.json` (rendered by HEAD),
//! queries `tailscale status --json`, enrolls via `tailscale up --auth-key=...`
//! when unauthenticated with an `auth_key`, applies `tailscale set` flags when
//! running, and reconciles idempotent IPv4/IPv6 policy routing bypass rules
//! for table 52.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{bail, Context, Result};
use headwire_proto::ubus::{
    InvokeRequest, MethodSpec, UbusConn, STATUS_METHOD_NOT_FOUND, STATUS_OK,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::safety::Paths;

pub const TAILSCALE_METHODS: &[MethodSpec] = &[MethodSpec {
    name: "status",
    args: &[],
}];

/// Desired Tailscale runtime settings rendered into `gateway/tailscale.json`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct TailscaleDesired {
    #[serde(default)]
    pub advertise_routes: Vec<String>,
    #[serde(default)]
    pub auth_key: Option<String>,
    #[serde(default)]
    pub advertise_exit_node: bool,
    #[serde(default)]
    pub ssh: bool,
    #[serde(default)]
    pub accept_routes: bool,
    pub policy_rule_pref: u32,
    pub bypass_fwmark: String,
}

/// Normalized status returned by `headwire.tailscale` `status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TailscaleStatus {
    pub backend_state: String,
    pub auth_url: String,
    pub tailscale_ips: Vec<String>,
    pub hostname: String,
}

#[derive(Debug, Deserialize)]
struct RawTailscaleStatus {
    #[serde(rename = "BackendState")]
    backend_state: Option<String>,
    #[serde(rename = "AuthURL", default)]
    auth_url: Option<String>,
    #[serde(rename = "TailscaleIPs", default)]
    tailscale_ips: Option<Vec<String>>,
    #[serde(rename = "Self", default)]
    self_node: Option<RawTailscaleSelf>,
}

#[derive(Debug, Deserialize)]
struct RawTailscaleSelf {
    #[serde(rename = "HostName", default)]
    hostname: Option<String>,
}

fn resolve_tailscale_bin(paths: &Paths) -> PathBuf {
    if let Ok(bin) = std::env::var("HW_TAILSCALE_BIN") {
        if !bin.is_empty() {
            return PathBuf::from(bin);
        }
    }
    paths.tailscale_bin.clone()
}

/// Parse `tailscale status --json` output into normalized fields.
pub fn parse_status_json(raw: &[u8]) -> Result<TailscaleStatus> {
    let parsed: RawTailscaleStatus =
        serde_json::from_slice(raw).context("parse tailscale status JSON")?;
    let Some(backend_state) = parsed.backend_state.filter(|s| !s.is_empty()) else {
        bail!("tailscale status JSON missing BackendState");
    };
    Ok(TailscaleStatus {
        backend_state,
        auth_url: parsed.auth_url.unwrap_or_default(),
        tailscale_ips: parsed.tailscale_ips.unwrap_or_default(),
        hostname: parsed
            .self_node
            .and_then(|s| s.hostname)
            .unwrap_or_default(),
    })
}

fn run_tailscale_status(bin: &Path) -> Result<TailscaleStatus> {
    let out = Command::new(bin)
        .args(["status", "--json"])
        .output()
        .with_context(|| format!("exec {} status --json", bin.display()))?;

    if let Ok(status) = parse_status_json(&out.stdout) {
        return Ok(status);
    }

    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        bail!(
            "tailscale status --json failed ({}): {}",
            out.status,
            stderr.trim()
        );
    }

    bail!("tailscale status --json returned invalid JSON")
}

/// Query current Tailscale status via `HW_TAILSCALE_BIN` or `paths.tailscale_bin`.
pub fn query_status(paths: &Paths) -> Result<TailscaleStatus> {
    let ts_bin = resolve_tailscale_bin(paths);
    run_tailscale_status(&ts_bin)
}

/// Dispatch an incoming ubus invoke for `headwire.tailscale`.
pub fn handle_invoke(paths: &Paths, conn: &mut UbusConn, req: &InvokeRequest) -> Result<()> {
    match req.method.as_str() {
        "status" => {
            let mut out = Map::new();
            match query_status(paths) {
                Ok(st) => {
                    out.insert("backend_state".to_string(), Value::String(st.backend_state));
                    out.insert("auth_url".to_string(), Value::String(st.auth_url));
                    out.insert(
                        "tailscale_ips".to_string(),
                        serde_json::to_value(st.tailscale_ips)
                            .unwrap_or_else(|_| Value::Array(Vec::new())),
                    );
                    out.insert("hostname".to_string(), Value::String(st.hostname));
                }
                Err(_) => {
                    out.insert(
                        "backend_state".to_string(),
                        Value::String("Unavailable".to_string()),
                    );
                }
            }
            conn.reply_data(req, &out)?;
            conn.reply_status(req, STATUS_OK)?;
        }
        _ => {
            conn.reply_status(req, STATUS_METHOD_NOT_FOUND)?;
        }
    }
    Ok(())
}

/// Reconcile Tailscale settings and policy routing rules if
/// `<paths.root>/gateway/tailscale.json` is present.
///
/// Returns `Ok(false)` when `tailscale.json` does not exist or login is needed
/// without an `auth_key`, and `Ok(true)` when flags and rules are applied.
pub fn reconcile(paths: &Paths) -> Result<bool> {
    let cfg_path = paths.root.join("gateway/tailscale.json");
    let raw = match fs::read(&cfg_path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e).with_context(|| format!("read {}", cfg_path.display())),
    };

    let desired: TailscaleDesired =
        serde_json::from_slice(&raw).with_context(|| format!("parse {}", cfg_path.display()))?;

    let pref_before = desired
        .policy_rule_pref
        .checked_sub(1)
        .ok_or_else(|| anyhow::anyhow!("policy_rule_pref must be >= 1"))?;
    let pref_after = desired
        .policy_rule_pref
        .checked_add(1)
        .ok_or_else(|| anyhow::anyhow!("policy_rule_pref overflow"))?;

    let ts_bin = resolve_tailscale_bin(paths);
    let status = run_tailscale_status(&ts_bin)?;
    let routes = desired.advertise_routes.join(",");

    match status.backend_state.as_str() {
        "NeedsLogin" | "NoState" | "Stopped" => {
            if let Some(key) = desired.auth_key.as_deref().filter(|k| !k.is_empty()) {
                let ts_out = Command::new(&ts_bin)
                    .arg("up")
                    .arg(format!("--auth-key={key}"))
                    .arg(format!("--advertise-routes={routes}"))
                    .arg(format!(
                        "--advertise-exit-node={}",
                        desired.advertise_exit_node
                    ))
                    .arg(format!("--ssh={}", desired.ssh))
                    .arg(format!("--accept-routes={}", desired.accept_routes))
                    .arg("--stateful-filtering=false")
                    .output()
                    .with_context(|| format!("exec {} up", ts_bin.display()))?;

                if !ts_out.status.success() {
                    let stderr = String::from_utf8_lossy(&ts_out.stderr).replace(key, "[redacted]");
                    bail!("tailscale up failed ({}): {}", ts_out.status, stderr.trim());
                }
            } else {
                if status.auth_url.is_empty() {
                    eprintln!("headwire: tailscale needs login");
                } else {
                    eprintln!("headwire: tailscale needs login ({})", status.auth_url);
                }
                return Ok(false);
            }
        }
        _ => {
            let ts_out = Command::new(&ts_bin)
                .arg("set")
                .arg(format!("--advertise-routes={routes}"))
                .arg(format!(
                    "--advertise-exit-node={}",
                    desired.advertise_exit_node
                ))
                .arg(format!("--ssh={}", desired.ssh))
                .arg(format!("--accept-routes={}", desired.accept_routes))
                .arg("--stateful-filtering=false")
                .output()
                .with_context(|| format!("exec {} set", ts_bin.display()))?;

            if !ts_out.status.success() {
                let stderr = String::from_utf8_lossy(&ts_out.stderr);
                bail!(
                    "tailscale set failed ({}): {}",
                    ts_out.status,
                    stderr.trim()
                );
            }
        }
    }

    for family in ["-4", "-6"] {
        reconcile_family_rules(
            paths,
            family,
            pref_before,
            desired.policy_rule_pref,
            pref_after,
            &desired.bypass_fwmark,
        )?;
    }

    Ok(true)
}

fn reconcile_family_rules(
    paths: &Paths,
    family: &str,
    pref_before: u32,
    pref_main: u32,
    pref_after: u32,
    bypass_fwmark: &str,
) -> Result<()> {
    let show_out = Command::new(&paths.ip_bin)
        .args([family, "rule", "show"])
        .output()
        .with_context(|| format!("exec {} {family} rule show", paths.ip_bin.display()))?;

    if !show_out.status.success() {
        let stderr = String::from_utf8_lossy(&show_out.stderr);
        bail!(
            "ip {family} rule show failed ({}): {}",
            show_out.status,
            stderr.trim()
        );
    }

    let existing = String::from_utf8_lossy(&show_out.stdout);
    let before_s = pref_before.to_string();
    let main_s = pref_main.to_string();
    let after_s = pref_after.to_string();

    let has_bypass = has_rule(&existing, pref_before, |line| {
        line.contains("fwmark")
            && line.contains(bypass_fwmark)
            && line.contains(&format!("goto {pref_after}"))
    });
    if !has_bypass {
        run_ip_rule_add(
            paths,
            &[
                family,
                "rule",
                "add",
                "pref",
                &before_s,
                "fwmark",
                bypass_fwmark,
                "goto",
                &after_s,
            ],
        )?;
    }

    let has_lookup = has_rule(&existing, pref_main, |line| line.contains("lookup 52"));
    if !has_lookup {
        run_ip_rule_add(
            paths,
            &[family, "rule", "add", "pref", &main_s, "lookup", "52"],
        )?;
    }

    let has_nop = has_rule(&existing, pref_after, |line| {
        line.split_whitespace().any(|tok| tok == "nop")
    });
    if !has_nop {
        run_ip_rule_add(paths, &[family, "rule", "add", "pref", &after_s, "nop"])?;
    }

    Ok(())
}

fn has_rule<F>(rule_show_output: &str, pref: u32, predicate: F) -> bool
where
    F: Fn(&str) -> bool,
{
    let prefix = format!("{pref}:");
    rule_show_output.lines().any(|line| {
        let trimmed = line.trim();
        trimmed.starts_with(&prefix) && predicate(trimmed)
    })
}

fn run_ip_rule_add(paths: &Paths, args: &[&str]) -> Result<()> {
    let out = Command::new(&paths.ip_bin)
        .args(args)
        .output()
        .with_context(|| format!("exec {} {}", paths.ip_bin.display(), args.join(" ")))?;

    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        bail!(
            "ip {} failed ({}): {}",
            args.join(" "),
            out.status,
            stderr.trim()
        );
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::Mutex;

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    fn write_executable(path: &Path, script: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, script).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn make_mock_env(status_json: &str, status_exit: i32) -> (tempfile::TempDir, Paths) {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path();
        fs::create_dir_all(p.join("etc/headwire/gateway")).unwrap();

        let ts_log = p.join("ts.log");
        let ts_script = format!(
            r#"#!/bin/sh
echo "$*" >> "{ts_log}"
if [ "$1" = "status" ] && [ "$2" = "--json" ]; then
    printf '%s\n' '{status_json}'
    exit {status_exit}
fi
exit 0
"#,
            ts_log = ts_log.display(),
            status_json = status_json,
            status_exit = status_exit,
        );
        write_executable(&p.join("usr/bin/tailscale"), &ts_script);

        let ip_log = p.join("ip.log");
        let rules_v4 = p.join("rules_v4.txt");
        let rules_v6 = p.join("rules_v6.txt");
        fs::write(
            &rules_v4,
            "0:\tfrom all lookup local\n32766:\tfrom all lookup main\n",
        )
        .unwrap();
        fs::write(
            &rules_v6,
            "0:\tfrom all lookup local\n32766:\tfrom all lookup main\n",
        )
        .unwrap();

        let ip_script = format!(
            r#"#!/bin/sh
echo "$*" >> "{ip_log}"
family="$1"
shift
if [ "$family" = "-4" ]; then
    rules="{rules_v4}"
else
    rules="{rules_v6}"
fi
if [ "$1" = "rule" ] && [ "$2" = "show" ]; then
    cat "$rules"
    exit 0
fi
if [ "$1" = "rule" ] && [ "$2" = "add" ] && [ "$3" = "pref" ]; then
    pref="$4"
    shift 4
    echo "$pref:	from all $*" >> "$rules"
    exit 0
fi
exit 1
"#,
            ip_log = ip_log.display(),
            rules_v4 = rules_v4.display(),
            rules_v6 = rules_v6.display(),
        );
        write_executable(&p.join("sbin/ip"), &ip_script);

        let paths = Paths::new(p.to_str().unwrap());
        (dir, paths)
    }

    fn sample_tailscale_json(auth_key: Option<&str>) -> String {
        let mut obj = serde_json::json!({
            "advertise_routes": [
                "fd12:3456:789a::/48",
                "10.0.10.0/24",
                "10.0.20.0/24"
            ],
            "advertise_exit_node": true,
            "ssh": true,
            "accept_routes": true,
            "policy_rule_pref": 500,
            "bypass_fwmark": "0x80000/0xff0000"
        });
        if let Some(key) = auth_key {
            obj["auth_key"] = Value::String(key.to_string());
        }
        serde_json::to_string_pretty(&obj).unwrap()
    }

    const RUNNING_STATUS_JSON: &str = r#"{"BackendState":"Running","AuthURL":"","TailscaleIPs":["100.64.0.10","fd7a:115c:a1e0::10"],"Self":{"HostName":"travel-gw"}}"#;
    const NEEDS_LOGIN_JSON: &str = r#"{"BackendState":"NeedsLogin","AuthURL":"https://login.tailscale.com/a/example","TailscaleIPs":null,"Self":{"HostName":"travel-gw"}}"#;
    const STOPPED_JSON: &str =
        r#"{"BackendState":"Stopped","AuthURL":"","TailscaleIPs":null,"Self":null}"#;

    #[test]
    fn missing_tailscale_json_is_noop_without_invoking_binaries() {
        let _guard = ENV_LOCK.lock().unwrap();
        let (dir, paths) = make_mock_env(RUNNING_STATUS_JSON, 0);

        let applied = reconcile(&paths).unwrap();
        assert!(!applied);
        assert!(!dir.path().join("ts.log").exists());
        assert!(!dir.path().join("ip.log").exists());
    }

    #[test]
    fn valid_tailscale_json_running_invokes_tailscale_set_and_adds_v4_and_v6_rules() {
        let _guard = ENV_LOCK.lock().unwrap();
        let (dir, paths) = make_mock_env(RUNNING_STATUS_JSON, 0);
        fs::write(
            paths.root.join("gateway/tailscale.json"),
            sample_tailscale_json(None),
        )
        .unwrap();

        let applied = reconcile(&paths).unwrap();
        assert!(applied);

        let ts_log = fs::read_to_string(dir.path().join("ts.log")).unwrap();
        let ts_lines: Vec<&str> = ts_log.lines().collect();
        assert_eq!(
            ts_lines,
            vec![
                "status --json",
                "set --advertise-routes=fd12:3456:789a::/48,10.0.10.0/24,10.0.20.0/24 --advertise-exit-node=true --ssh=true --accept-routes=true --stateful-filtering=false",
            ]
        );

        let ip_log = fs::read_to_string(dir.path().join("ip.log")).unwrap();
        let ip_lines: Vec<&str> = ip_log.lines().collect();
        assert_eq!(
            ip_lines,
            vec![
                "-4 rule show",
                "-4 rule add pref 499 fwmark 0x80000/0xff0000 goto 501",
                "-4 rule add pref 500 lookup 52",
                "-4 rule add pref 501 nop",
                "-6 rule show",
                "-6 rule add pref 499 fwmark 0x80000/0xff0000 goto 501",
                "-6 rule add pref 500 lookup 52",
                "-6 rule add pref 501 nop",
            ]
        );
    }

    #[test]
    fn needs_login_with_auth_key_runs_tailscale_up_and_adds_rules() {
        let _guard = ENV_LOCK.lock().unwrap();
        let (dir, paths) = make_mock_env(NEEDS_LOGIN_JSON, 0);
        fs::write(
            paths.root.join("gateway/tailscale.json"),
            sample_tailscale_json(Some("tskey-auth-secret-123")),
        )
        .unwrap();

        let applied = reconcile(&paths).unwrap();
        assert!(applied);

        let ts_log = fs::read_to_string(dir.path().join("ts.log")).unwrap();
        let ts_lines: Vec<&str> = ts_log.lines().collect();
        assert_eq!(
            ts_lines,
            vec![
                "status --json",
                "up --auth-key=tskey-auth-secret-123 --advertise-routes=fd12:3456:789a::/48,10.0.10.0/24,10.0.20.0/24 --advertise-exit-node=true --ssh=true --accept-routes=true --stateful-filtering=false",
            ]
        );

        let ip_log = fs::read_to_string(dir.path().join("ip.log")).unwrap();
        assert!(ip_log.contains("-4 rule add pref 500 lookup 52"));
        assert!(ip_log.contains("-6 rule add pref 500 lookup 52"));
    }

    #[test]
    fn stopped_with_nonzero_status_exit_and_auth_key_runs_tailscale_up() {
        let _guard = ENV_LOCK.lock().unwrap();
        let (dir, paths) = make_mock_env(STOPPED_JSON, 1);
        fs::write(
            paths.root.join("gateway/tailscale.json"),
            sample_tailscale_json(Some("tskey-auth-456")),
        )
        .unwrap();

        let applied = reconcile(&paths).unwrap();
        assert!(applied);

        let ts_log = fs::read_to_string(dir.path().join("ts.log")).unwrap();
        assert!(ts_log.contains("up --auth-key=tskey-auth-456 "));
    }

    #[test]
    fn needs_login_without_auth_key_skips_gracefully() {
        let _guard = ENV_LOCK.lock().unwrap();
        let (dir, paths) = make_mock_env(NEEDS_LOGIN_JSON, 0);
        fs::write(
            paths.root.join("gateway/tailscale.json"),
            sample_tailscale_json(None),
        )
        .unwrap();

        let applied = reconcile(&paths).unwrap();
        assert!(!applied);

        let ts_log = fs::read_to_string(dir.path().join("ts.log")).unwrap();
        let ts_lines: Vec<&str> = ts_log.lines().collect();
        assert_eq!(ts_lines, vec!["status --json"]);
        assert!(!dir.path().join("ip.log").exists());
    }

    #[test]
    fn hw_tailscale_bin_override_is_used_for_reconcile_and_status() {
        let _guard = ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path();
        fs::create_dir_all(p.join("etc/headwire/gateway")).unwrap();
        fs::write(
            p.join("etc/headwire/gateway/tailscale.json"),
            sample_tailscale_json(Some("tskey-override")),
        )
        .unwrap();

        let override_bin = p.join("custom-tailscale");
        let ts_log = p.join("override.log");
        let script = format!(
            r#"#!/bin/sh
echo "$*" >> "{ts_log}"
if [ "$1" = "status" ] && [ "$2" = "--json" ]; then
    printf '%s\n' '{NEEDS_LOGIN_JSON}'
    exit 0
fi
exit 0
"#,
            ts_log = ts_log.display(),
        );
        write_executable(&override_bin, &script);

        let ip_script = "#!/bin/sh\nif [ \"$2\" = \"rule\" ] && [ \"$3\" = \"show\" ]; then\n  printf '499:\\tfrom all fwmark 0x80000/0xff0000 goto 501\\n500:\\tfrom all lookup 52\\n501:\\tfrom all nop\\n'\nfi\nexit 0\n";
        write_executable(&p.join("sbin/ip"), ip_script);

        let paths = Paths::new(p.to_str().unwrap());
        std::env::set_var("HW_TAILSCALE_BIN", &override_bin);
        let status = query_status(&paths).unwrap();
        let applied = reconcile(&paths).unwrap();
        std::env::remove_var("HW_TAILSCALE_BIN");

        assert!(applied);
        assert_eq!(status.backend_state, "NeedsLogin");
        assert_eq!(status.auth_url, "https://login.tailscale.com/a/example");
        assert!(status.tailscale_ips.is_empty());
        assert_eq!(status.hostname, "travel-gw");

        let log = fs::read_to_string(&ts_log).unwrap();
        assert!(log.contains("up --auth-key=tskey-override "));
    }

    #[test]
    fn reconcile_is_idempotent_when_rules_already_exist() {
        let _guard = ENV_LOCK.lock().unwrap();
        let (dir, paths) = make_mock_env(RUNNING_STATUS_JSON, 0);
        fs::write(
            paths.root.join("gateway/tailscale.json"),
            sample_tailscale_json(None),
        )
        .unwrap();

        assert!(reconcile(&paths).unwrap());

        // Clear ip.log before the second reconcile so we only inspect the second run's calls.
        fs::write(dir.path().join("ip.log"), "").unwrap();

        assert!(reconcile(&paths).unwrap());

        let ip_log = fs::read_to_string(dir.path().join("ip.log")).unwrap();
        let ip_lines: Vec<&str> = ip_log.lines().collect();
        assert_eq!(ip_lines, vec!["-4 rule show", "-6 rule show"]);
    }

    #[test]
    fn parse_status_json_variants() {
        let running = parse_status_json(RUNNING_STATUS_JSON.as_bytes()).unwrap();
        assert_eq!(
            running,
            TailscaleStatus {
                backend_state: "Running".to_string(),
                auth_url: String::new(),
                tailscale_ips: vec!["100.64.0.10".to_string(), "fd7a:115c:a1e0::10".to_string()],
                hostname: "travel-gw".to_string(),
            }
        );

        let needs_login = parse_status_json(NEEDS_LOGIN_JSON.as_bytes()).unwrap();
        assert_eq!(
            needs_login,
            TailscaleStatus {
                backend_state: "NeedsLogin".to_string(),
                auth_url: "https://login.tailscale.com/a/example".to_string(),
                tailscale_ips: Vec::new(),
                hostname: "travel-gw".to_string(),
            }
        );

        let stopped = parse_status_json(STOPPED_JSON.as_bytes()).unwrap();
        assert_eq!(stopped.backend_state, "Stopped");
        assert!(stopped.hostname.is_empty());
        assert!(stopped.tailscale_ips.is_empty());

        assert!(parse_status_json(br#"{}"#).is_err());
        assert!(parse_status_json(b"not json").is_err());
    }

    #[test]
    fn up_failure_redacts_auth_key() {
        let _guard = ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path();
        fs::create_dir_all(p.join("etc/headwire/gateway")).unwrap();
        fs::write(
            p.join("etc/headwire/gateway/tailscale.json"),
            sample_tailscale_json(Some("tskey-top-secret")),
        )
        .unwrap();

        let ts_script = format!(
            r#"#!/bin/sh
if [ "$1" = "status" ] && [ "$2" = "--json" ]; then
    printf '%s\n' '{NEEDS_LOGIN_JSON}'
    exit 0
fi
echo "bad key tskey-top-secret" >&2
exit 1
"#
        );
        write_executable(&p.join("usr/bin/tailscale"), &ts_script);

        let paths = Paths::new(p.to_str().unwrap());
        let err = reconcile(&paths).unwrap_err().to_string();
        assert!(!err.contains("tskey-top-secret"));
        assert!(err.contains("[redacted]"));
    }
}
