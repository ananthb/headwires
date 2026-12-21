//! Prometheus / OpenMetrics text exposition renderer for §9 telemetry metrics.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use super::{Alert, WireSnapshot};

/// Renders snapshots and active alerts in Prometheus 0.0.4 text exposition format.
pub fn render_prometheus(snapshots: &[WireSnapshot], active_alerts: &[Alert]) -> String {
    let mut sorted: Vec<&WireSnapshot> = snapshots.iter().collect();
    sorted.sort_by(|a, b| a.wire_id.cmp(&b.wire_id));

    let mut out = String::new();

    writeln_header(
        &mut out,
        "headwire_mem_available_bytes",
        "Available memory reported by the WIRE in bytes.",
        "gauge",
    );
    for s in &sorted {
        if let Some(avail_kb) = s.memavailable_kb {
            let wid = escape_label_value(&s.wire_id);
            let _ = writeln!(
                out,
                "headwire_mem_available_bytes{{wire_id=\"{wid}\"}} {}",
                avail_kb.saturating_mul(1024)
            );
        }
    }

    writeln_header(
        &mut out,
        "headwire_oom_kills_total",
        "Cumulative OOM kill count reported by the WIRE.",
        "counter",
    );
    for s in &sorted {
        let wid = escape_label_value(&s.wire_id);
        let _ = writeln!(
            out,
            "headwire_oom_kills_total{{wire_id=\"{wid}\"}} {}",
            s.oom_kill_count
        );
    }

    writeln_header(
        &mut out,
        "headwire_backhaul_phy_rate_mbps",
        "Achieved wireless backhaul PHY rate in Mbps.",
        "gauge",
    );
    for s in &sorted {
        if let Some(rate) = s.backhaul_phy_rate_mbps {
            let wid = escape_label_value(&s.wire_id);
            let _ = writeln!(
                out,
                "headwire_backhaul_phy_rate_mbps{{wire_id=\"{wid}\"}} {rate}"
            );
        }
    }

    writeln_header(
        &mut out,
        "headwire_tree_depth",
        "Backhaul tree depth in hops from the fabric root.",
        "gauge",
    );
    for s in &sorted {
        if let Some(hops) = s.hop_count {
            let wid = escape_label_value(&s.wire_id);
            let _ = writeln!(out, "headwire_tree_depth{{wire_id=\"{wid}\"}} {hops}");
        }
    }

    writeln_header(
        &mut out,
        "headwire_reparents_10m",
        "Number of wireless re-parent events recorded in the last 10 minutes.",
        "gauge",
    );
    for s in &sorted {
        let wid = escape_label_value(&s.wire_id);
        let _ = writeln!(
            out,
            "headwire_reparents_10m{{wire_id=\"{wid}\"}} {}",
            s.reparent_count_10m
        );
    }

    writeln_header(
        &mut out,
        "headwire_rstp_topology_changes_total",
        "Cumulative RSTP topology change count reported by the WIRE.",
        "counter",
    );
    for s in &sorted {
        let wid = escape_label_value(&s.wire_id);
        let _ = writeln!(
            out,
            "headwire_rstp_topology_changes_total{{wire_id=\"{wid}\"}} {}",
            s.rstp_tc_count
        );
    }

    writeln_header(
        &mut out,
        "headwire_config_drifted",
        "Whether the WIRE configuration is drifted from expected intent (1 = drifted, 0 = converged).",
        "gauge",
    );
    for s in &sorted {
        let wid = escape_label_value(&s.wire_id);
        let val = u8::from(s.config_drifted);
        let _ = writeln!(out, "headwire_config_drifted{{wire_id=\"{wid}\"}} {val}");
    }

    writeln_header(
        &mut out,
        "headwire_watchdog_rollbacks_total",
        "Cumulative commit-confirm watchdog rollback count reported by the WIRE.",
        "counter",
    );
    for s in &sorted {
        let wid = escape_label_value(&s.wire_id);
        let _ = writeln!(
            out,
            "headwire_watchdog_rollbacks_total{{wire_id=\"{wid}\"}} {}",
            s.rollback_count
        );
    }

    writeln_header(
        &mut out,
        "headwire_alerts_active",
        "Number of unacknowledged telemetry alerts grouped by WIRE, severity, and kind.",
        "gauge",
    );
    let mut counts: BTreeMap<(&str, &str, &str), u64> = BTreeMap::new();
    for a in active_alerts.iter().filter(|a| !a.acked) {
        *counts
            .entry((a.wire_id.as_str(), a.severity.as_str(), a.kind.as_str()))
            .or_insert(0) += 1;
    }
    for ((wire_id, severity, kind), count) in counts {
        let wid = escape_label_value(wire_id);
        let sev = escape_label_value(severity);
        let k = escape_label_value(kind);
        let _ = writeln!(
            out,
            "headwire_alerts_active{{wire_id=\"{wid}\",severity=\"{sev}\",kind=\"{k}\"}} {count}"
        );
    }

    out
}

fn writeln_header(out: &mut String, name: &str, help: &str, metric_type: &str) {
    let _ = writeln!(out, "# HELP {name} {help}");
    let _ = writeln!(out, "# TYPE {name} {metric_type}");
}

fn escape_label_value(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            other => out.push(other),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::telemetry::AlertSeverity;

    #[test]
    fn renders_all_metrics_and_escapes_labels() {
        let snaps = vec![WireSnapshot {
            wire_id: "w\"1\\\n".to_string(),
            memavailable_kb: Some(10_240),
            oom_kill_count: 2,
            backhaul_phy_rate_mbps: Some(433),
            hop_count: Some(1),
            reparent_count_10m: 3,
            rstp_tc_count: 4,
            config_drifted: true,
            rollback_count: 5,
            ..WireSnapshot::default()
        }];
        let alerts = vec![
            Alert {
                id: 1,
                at: "2026-12-21T06:00:00Z".to_string(),
                wire_id: "w\"1\\\n".to_string(),
                severity: AlertSeverity::Error,
                kind: "wired_to_wireless".to_string(),
                message: "transitioned".to_string(),
                acked: false,
            },
            Alert {
                id: 2,
                at: "2026-12-21T06:01:00Z".to_string(),
                wire_id: "w\"1\\\n".to_string(),
                severity: AlertSeverity::Error,
                kind: "wired_to_wireless".to_string(),
                message: "transitioned again".to_string(),
                acked: false,
            },
            Alert {
                id: 3,
                at: "2026-12-21T06:02:00Z".to_string(),
                wire_id: "w\"1\\\n".to_string(),
                severity: AlertSeverity::Warning,
                kind: "low_memory".to_string(),
                message: "acked".to_string(),
                acked: true,
            },
        ];

        let text = render_prometheus(&snaps, &alerts);
        let escaped = "w\\\"1\\\\\\n";
        assert!(text.contains("# HELP headwire_mem_available_bytes"));
        assert!(text.contains("# TYPE headwire_mem_available_bytes gauge"));
        assert!(text.contains(&format!(
            "headwire_mem_available_bytes{{wire_id=\"{escaped}\"}} 10485760\n"
        )));
        assert!(text.contains(&format!(
            "headwire_oom_kills_total{{wire_id=\"{escaped}\"}} 2\n"
        )));
        assert!(text.contains(&format!(
            "headwire_backhaul_phy_rate_mbps{{wire_id=\"{escaped}\"}} 433\n"
        )));
        assert!(text.contains(&format!("headwire_tree_depth{{wire_id=\"{escaped}\"}} 1\n")));
        assert!(text.contains(&format!(
            "headwire_reparents_10m{{wire_id=\"{escaped}\"}} 3\n"
        )));
        assert!(text.contains(&format!(
            "headwire_rstp_topology_changes_total{{wire_id=\"{escaped}\"}} 4\n"
        )));
        assert!(text.contains(&format!(
            "headwire_config_drifted{{wire_id=\"{escaped}\"}} 1\n"
        )));
        assert!(text.contains(&format!(
            "headwire_watchdog_rollbacks_total{{wire_id=\"{escaped}\"}} 5\n"
        )));
        assert!(text.contains(&format!(
            "headwire_alerts_active{{wire_id=\"{escaped}\",severity=\"error\",kind=\"wired_to_wireless\"}} 2\n"
        )));
        assert!(!text.contains("low_memory"));
        assert!(text.ends_with('\n'));
    }

    #[test]
    fn omits_none_gauges_and_keeps_headers() {
        let snaps = vec![WireSnapshot {
            wire_id: "w-empty".to_string(),
            ..WireSnapshot::default()
        }];
        let text = render_prometheus(&snaps, &[]);
        assert!(text.contains("# TYPE headwire_mem_available_bytes gauge"));
        assert!(!text.contains("headwire_mem_available_bytes{wire_id=\"w-empty\"}"));
        assert!(!text.contains("headwire_backhaul_phy_rate_mbps{wire_id=\"w-empty\"}"));
        assert!(!text.contains("headwire_tree_depth{wire_id=\"w-empty\"}"));
        assert!(text.contains("headwire_config_drifted{wire_id=\"w-empty\"} 0\n"));
        assert!(text.contains("# TYPE headwire_alerts_active gauge"));
        assert!(!text.contains("headwire_alerts_active{"));
    }
}
