//! SQLite WAL persistence for per-WIRE observability snapshots, baseline flags,
//! uplink history, re-parent events, and alerts (design §7.4, §9).

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::str::FromStr;
use std::sync::Mutex;

use anyhow::{Context, Result};
use chrono::{DateTime, SecondsFormat, Utc};
use rusqlite::{params, Connection, OptionalExtension, Transaction};

use super::{
    Alert, AlertSeverity, OomKillEntry, WireSnapshot, BACKHAUL_MIN_PHY_RATE_MBPS,
    LOW_MEM_AVAILABLE_KB, MAX_WIRELESS_HOPS, REPARENT_ALERT_THRESHOLD, REPARENT_WINDOW_SECS,
};

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS wire_snapshots (
	wire_id    TEXT PRIMARY KEY,
	payload    TEXT NOT NULL,
	updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS alerts (
	id       INTEGER PRIMARY KEY AUTOINCREMENT,
	at       TEXT NOT NULL,
	wire_id  TEXT NOT NULL,
	severity TEXT NOT NULL,
	kind     TEXT NOT NULL,
	message  TEXT NOT NULL,
	acked    INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_alerts_active ON alerts (acked, wire_id, kind);
CREATE TABLE IF NOT EXISTS reparent_events (
	id         INTEGER PRIMARY KEY AUTOINCREMENT,
	wire_id    TEXT NOT NULL,
	at_epoch   INTEGER NOT NULL,
	at         TEXT NOT NULL,
	old_parent TEXT,
	new_parent TEXT
);
CREATE INDEX IF NOT EXISTS idx_reparent_wire_epoch ON reparent_events (wire_id, at_epoch);
CREATE TABLE IF NOT EXISTS eligibility_baseline (
	wire_id          TEXT PRIMARY KEY,
	gateway_eligible INTEGER,
	parent_eligible  INTEGER,
	degraded         INTEGER,
	recorded_at      TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS uplink_history (
	wire_id        TEXT PRIMARY KEY,
	ever_wired     INTEGER NOT NULL DEFAULT 0,
	last_state     TEXT,
	last_change_at TEXT NOT NULL
);
"#;

/// Local per-HEAD SQLite WAL telemetry and alerting store at `<state_dir>/telemetry.db`.
pub struct TelemetryStore {
    db: Mutex<Connection>,
}

impl TelemetryStore {
    /// Opens (or creates) `<state_dir>/telemetry.db` in WAL mode.
    pub fn open(state_dir: &Path) -> Result<Self> {
        create_dir_0700(state_dir)?;
        let conn = Connection::open(state_dir.join("telemetry.db"))?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA busy_timeout = 5000;
             PRAGMA synchronous = FULL;",
        )?;
        conn.execute_batch(SCHEMA).context("telemetry schema")?;
        Ok(Self {
            db: Mutex::new(conn),
        })
    }

    /// Evaluates all §9 observability signals for `snap`, updates baseline/history
    /// and persisted snapshot state atomically, and returns newly emitted alerts.
    pub fn ingest_snapshot(&self, snap: &mut WireSnapshot) -> Result<Vec<Alert>> {
        if snap.collected_at.is_empty() {
            snap.collected_at = now_rfc3339();
        }
        let collected_at = snap.collected_at.clone();
        let snap_epoch = parse_rfc3339_epoch(&collected_at);

        let mut conn = self.db.lock().expect("telemetry store mutex poisoned");
        let tx = conn.transaction()?;

        let prev = load_snapshot_tx(&tx, &snap.wire_id)?;
        let mut emitted = Vec::new();

        // 1. Wired -> wireless transition (fires regardless of config, §9).
        if let Some(alert) = eval_uplink_history(&tx, snap, &collected_at)? {
            emitted.push(alert);
        }

        // 2. OOM kill increases (counter alert) and low available memory (steady-state).
        let prev_oom_count = prev.as_ref().map(|p| p.oom_kill_count).unwrap_or(0);
        if snap.oom_kill_count > prev_oom_count {
            let delta = snap.oom_kill_count - prev_oom_count;
            let prev_entries = prev.as_ref().map(|p| p.oom_kills.as_slice()).unwrap_or(&[]);
            let procs = format_oom_kill_processes(prev_entries, &snap.oom_kills);
            let msg = if procs.is_empty() {
                format!(
                    "WIRE {} experienced {} new OOM kill(s) (total {})",
                    snap.wire_id, delta, snap.oom_kill_count
                )
            } else {
                format!(
                    "WIRE {} experienced {} new OOM kill(s) (total {}): {}",
                    snap.wire_id, delta, snap.oom_kill_count, procs
                )
            };
            emitted.push(insert_alert_tx(
                &tx,
                &collected_at,
                &snap.wire_id,
                AlertSeverity::Error,
                "oom_kill",
                &msg,
            )?);
        }
        if let Some(avail_kb) = snap.memavailable_kb {
            if avail_kb < LOW_MEM_AVAILABLE_KB {
                let msg = format!(
                    "WIRE {} available memory {} KiB is below {} KiB threshold",
                    snap.wire_id, avail_kb, LOW_MEM_AVAILABLE_KB
                );
                if let Some(alert) = insert_deduped_alert_tx(
                    &tx,
                    &collected_at,
                    &snap.wire_id,
                    AlertSeverity::Warning,
                    "low_memory",
                    &msg,
                )? {
                    emitted.push(alert);
                }
            }
        }

        // 3. Post-boot eligibility drop vs recorded baseline (steady-state).
        if let Some(alert) = eval_eligibility_baseline(&tx, snap, &collected_at)? {
            emitted.push(alert);
        }

        // 4. Low backhaul PHY rate while parenting downstream WIREs (steady-state).
        if snap.downstream_count > 0 {
            if let Some(rate) = snap.backhaul_phy_rate_mbps {
                if rate < BACKHAUL_MIN_PHY_RATE_MBPS {
                    let msg = format!(
                        "WIRE {} backhaul PHY rate {} Mbps is below {} Mbps threshold with {} downstream WIRE(s)",
                        snap.wire_id, rate, BACKHAUL_MIN_PHY_RATE_MBPS, snap.downstream_count
                    );
                    if let Some(alert) = insert_deduped_alert_tx(
                        &tx,
                        &collected_at,
                        &snap.wire_id,
                        AlertSeverity::Warning,
                        "low_backhaul_phy_rate",
                        &msg,
                    )? {
                        emitted.push(alert);
                    }
                }
            }
        }

        // 5. Wireless backhaul tree depth at 2-hop cap (steady-state).
        if snap.hop_count.is_some_and(|h| h >= MAX_WIRELESS_HOPS)
            && snap.uplink_state.as_deref() == Some("wireless")
        {
            let hops = snap.hop_count.unwrap_or(MAX_WIRELESS_HOPS);
            let msg = format!(
                "WIRE {} reached wireless backhaul depth cap ({} >= {} hops)",
                snap.wire_id, hops, MAX_WIRELESS_HOPS
            );
            if let Some(alert) = insert_deduped_alert_tx(
                &tx,
                &collected_at,
                &snap.wire_id,
                AlertSeverity::Warning,
                "two_hop_cap",
                &msg,
            )? {
                emitted.push(alert);
            }
        }

        // 6. Re-parent rate within the sliding 10-minute window (steady-state).
        let recent_reparents = count_recent_reparents_tx(&tx, &snap.wire_id, snap_epoch)?;
        snap.reparent_count_10m = recent_reparents;
        if recent_reparents >= REPARENT_ALERT_THRESHOLD {
            let msg = format!(
                "WIRE {} re-parented {} times within {} minutes (threshold {})",
                snap.wire_id,
                recent_reparents,
                REPARENT_WINDOW_SECS / 60,
                REPARENT_ALERT_THRESHOLD
            );
            if let Some(alert) = insert_deduped_alert_tx(
                &tx,
                &collected_at,
                &snap.wire_id,
                AlertSeverity::Warning,
                "high_reparent_rate",
                &msg,
            )? {
                emitted.push(alert);
            }
        }

        // 7. RSTP topology change counter increase (counter alert).
        let prev_tc = prev.as_ref().map(|p| p.rstp_tc_count).unwrap_or(0);
        if snap.rstp_tc_count > prev_tc {
            let delta = snap.rstp_tc_count - prev_tc;
            let msg = format!(
                "WIRE {} RSTP topology change counter increased by {} ({} -> {})",
                snap.wire_id, delta, prev_tc, snap.rstp_tc_count
            );
            emitted.push(insert_alert_tx(
                &tx,
                &collected_at,
                &snap.wire_id,
                AlertSeverity::Warning,
                "rstp_topology_change",
                &msg,
            )?);
        }

        // 8. Config generation drift (steady-state) and watchdog rollbacks (hard error).
        let gen_mismatch = match (snap.config_generation, snap.expected_generation) {
            (Some(actual), Some(expected)) => {
                i64::try_from(actual).map(|a| a != expected).unwrap_or(true)
            }
            _ => false,
        };
        if gen_mismatch {
            snap.config_drifted = true;
        }
        if gen_mismatch || snap.config_drifted {
            let mut details = Vec::new();
            if gen_mismatch {
                if let (Some(actual), Some(expected)) =
                    (snap.config_generation, snap.expected_generation)
                {
                    details.push(format!("generation {actual} != expected {expected}"));
                }
            }
            if !snap.drifted_files.is_empty() {
                details.push(format!("drifted files: {}", snap.drifted_files.join(", ")));
            }
            let msg = if details.is_empty() {
                format!("WIRE {} configuration drifted", snap.wire_id)
            } else {
                format!(
                    "WIRE {} configuration drifted ({})",
                    snap.wire_id,
                    details.join("; ")
                )
            };
            if let Some(alert) = insert_deduped_alert_tx(
                &tx,
                &collected_at,
                &snap.wire_id,
                AlertSeverity::Warning,
                "config_drift",
                &msg,
            )? {
                emitted.push(alert);
            }
        }

        let prev_rollbacks = prev.as_ref().map(|p| p.rollback_count).unwrap_or(0);
        if snap.rollback_count > prev_rollbacks {
            let delta = snap.rollback_count - prev_rollbacks;
            let msg = match snap.last_rollback_reason.as_deref() {
                Some(reason) if !reason.is_empty() => format!(
                    "WIRE {} watchdog rollback count increased by {} ({} -> {}): {}",
                    snap.wire_id, delta, prev_rollbacks, snap.rollback_count, reason
                ),
                _ => format!(
                    "WIRE {} watchdog rollback count increased by {} ({} -> {})",
                    snap.wire_id, delta, prev_rollbacks, snap.rollback_count
                ),
            };
            emitted.push(insert_alert_tx(
                &tx,
                &collected_at,
                &snap.wire_id,
                AlertSeverity::Critical,
                "watchdog_rollback",
                &msg,
            )?);
        }

        save_snapshot_tx(&tx, snap, &collected_at)?;
        tx.commit()?;
        Ok(emitted)
    }

    /// Records a wireless re-parent event, updates the stored snapshot's
    /// `reparent_count_10m` if present, and returns a newly created
    /// `high_reparent_rate` alert when the count reaches [`REPARENT_ALERT_THRESHOLD`]
    /// (or `None` when below threshold or already unacked).
    pub fn record_reparent(
        &self,
        wire_id: &str,
        old_parent: Option<&str>,
        new_parent: Option<&str>,
    ) -> Result<Option<Alert>> {
        self.record_reparent_at(wire_id, old_parent, new_parent, Utc::now())
    }

    fn record_reparent_at(
        &self,
        wire_id: &str,
        old_parent: Option<&str>,
        new_parent: Option<&str>,
        at_dt: DateTime<Utc>,
    ) -> Result<Option<Alert>> {
        let at = at_dt.to_rfc3339_opts(SecondsFormat::Secs, true);
        let at_epoch = at_dt.timestamp();

        let mut conn = self.db.lock().expect("telemetry store mutex poisoned");
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT INTO reparent_events (wire_id, at_epoch, at, old_parent, new_parent)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![wire_id, at_epoch, &at, old_parent, new_parent],
        )
        .context("insert reparent_events")?;

        let count = count_recent_reparents_tx(&tx, wire_id, at_epoch)?;
        if let Some(mut snap) = load_snapshot_tx(&tx, wire_id)? {
            snap.reparent_count_10m = count;
            save_snapshot_tx(&tx, &snap, &at)?;
        }

        let alert = if count >= REPARENT_ALERT_THRESHOLD {
            let msg = format!(
                "WIRE {} re-parented {} times within {} minutes (threshold {})",
                wire_id,
                count,
                REPARENT_WINDOW_SECS / 60,
                REPARENT_ALERT_THRESHOLD
            );
            insert_deduped_alert_tx(
                &tx,
                &at,
                wire_id,
                AlertSeverity::Warning,
                "high_reparent_rate",
                &msg,
            )?
        } else {
            None
        };

        tx.commit()?;
        Ok(alert)
    }

    /// Directly records an alert (for subscribed ubus notifications such as
    /// `headwire.safety rollback` or `headwire.fabric alert`).
    pub fn record_alert(
        &self,
        wire_id: &str,
        severity: AlertSeverity,
        kind: &str,
        message: &str,
    ) -> Result<Alert> {
        let at = now_rfc3339();
        let conn = self.db.lock().expect("telemetry store mutex poisoned");
        insert_alert_conn(&conn, &at, wire_id, severity, kind, message)
    }

    /// Returns all persisted WIRE snapshots ordered by `wire_id`.
    pub fn snapshots(&self) -> Result<Vec<WireSnapshot>> {
        let conn = self.db.lock().expect("telemetry store mutex poisoned");
        let mut stmt = conn.prepare("SELECT payload FROM wire_snapshots ORDER BY wire_id ASC")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        let mut out = Vec::new();
        for row in rows {
            let raw = row?;
            let snap: WireSnapshot =
                serde_json::from_str(&raw).context("parse stored wire snapshot")?;
            out.push(snap);
        }
        Ok(out)
    }

    /// Returns the persisted snapshot for `wire_id`, if any.
    pub fn snapshot(&self, wire_id: &str) -> Result<Option<WireSnapshot>> {
        let conn = self.db.lock().expect("telemetry store mutex poisoned");
        load_snapshot_conn(&conn, wire_id)
    }

    /// Returns persisted alerts newest-first, optionally including acknowledged ones.
    pub fn alerts(&self, include_acked: bool, limit: usize) -> Result<Vec<Alert>> {
        let conn = self.db.lock().expect("telemetry store mutex poisoned");
        let sql = if include_acked {
            "SELECT id, at, wire_id, severity, kind, message, acked
             FROM alerts
             ORDER BY id DESC
             LIMIT ?1"
        } else {
            "SELECT id, at, wire_id, severity, kind, message, acked
             FROM alerts
             WHERE acked = 0
             ORDER BY id DESC
             LIMIT ?1"
        };
        let mut stmt = conn.prepare(sql)?;
        let rows = stmt.query_map(params![limit as i64], |r| {
            let sev_raw: String = r.get(3)?;
            let severity = AlertSeverity::from_str(&sev_raw).map_err(|e| {
                rusqlite::Error::FromSqlConversionFailure(
                    3,
                    rusqlite::types::Type::Text,
                    Box::new(std::io::Error::new(std::io::ErrorKind::InvalidData, e)),
                )
            })?;
            Ok(Alert {
                id: r.get(0)?,
                at: r.get(1)?,
                wire_id: r.get(2)?,
                severity,
                kind: r.get(4)?,
                message: r.get(5)?,
                acked: r.get::<_, i64>(6)? != 0,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Acknowledges a single alert by `id`. Returns `true` if an unacked row was updated.
    pub fn ack_alert(&self, id: i64) -> Result<bool> {
        let conn = self.db.lock().expect("telemetry store mutex poisoned");
        let changed = conn
            .execute(
                "UPDATE alerts SET acked = 1 WHERE id = ?1 AND acked = 0",
                params![id],
            )
            .context("ack alert")?;
        Ok(changed > 0)
    }

    /// Acknowledges all unacked alerts and returns the number of updated rows.
    pub fn ack_all_alerts(&self) -> Result<usize> {
        let conn = self.db.lock().expect("telemetry store mutex poisoned");
        let changed = conn
            .execute("UPDATE alerts SET acked = 1 WHERE acked = 0", [])
            .context("ack all alerts")?;
        Ok(changed)
    }
}

fn eval_uplink_history(
    tx: &Transaction<'_>,
    snap: &WireSnapshot,
    collected_at: &str,
) -> Result<Option<Alert>> {
    let row: Option<(i64, Option<String>, String)> = tx
        .query_row(
            "SELECT ever_wired, last_state, last_change_at
             FROM uplink_history
             WHERE wire_id = ?1",
            params![&snap.wire_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;

    let (ever_wired, last_state, last_change_at) = match row {
        Some((ew, ls, lc)) => (ew != 0, ls, lc),
        None => (false, None, collected_at.to_string()),
    };

    let Some(curr_state) = snap.uplink_state.as_deref() else {
        return Ok(None);
    };

    let alert =
        if ever_wired && curr_state == "wireless" && last_state.as_deref() != Some("wireless") {
            let prev_label = last_state.as_deref().unwrap_or("wired");
            let msg = format!(
                "WIRE {} transitioned from {} to wireless uplink",
                snap.wire_id, prev_label
            );
            Some(insert_alert_tx(
                tx,
                collected_at,
                &snap.wire_id,
                AlertSeverity::Error,
                "wired_to_wireless",
                &msg,
            )?)
        } else {
            None
        };

    let new_ever_wired = ever_wired || curr_state == "wired";
    let new_change_at = if last_state.as_deref() != Some(curr_state) {
        collected_at
    } else {
        &last_change_at
    };
    tx.execute(
        "INSERT INTO uplink_history (wire_id, ever_wired, last_state, last_change_at)
         VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (wire_id) DO UPDATE SET
             ever_wired = excluded.ever_wired,
             last_state = excluded.last_state,
             last_change_at = excluded.last_change_at",
        params![
            &snap.wire_id,
            i64::from(new_ever_wired),
            curr_state,
            new_change_at
        ],
    )
    .context("upsert uplink_history")?;

    Ok(alert)
}

fn eval_eligibility_baseline(
    tx: &Transaction<'_>,
    snap: &WireSnapshot,
    collected_at: &str,
) -> Result<Option<Alert>> {
    let existing: Option<(Option<i64>, Option<i64>, Option<i64>)> = tx
        .query_row(
            "SELECT gateway_eligible, parent_eligible, degraded
             FROM eligibility_baseline
             WHERE wire_id = ?1",
            params![&snap.wire_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;

    let Some((base_gw_raw, base_parent_raw, base_deg_raw)) = existing else {
        tx.execute(
            "INSERT INTO eligibility_baseline (
                 wire_id, gateway_eligible, parent_eligible, degraded, recorded_at
             ) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                &snap.wire_id,
                snap.gateway_eligible.map(i64::from),
                snap.parent_eligible.map(i64::from),
                snap.degraded.map(i64::from),
                collected_at,
            ],
        )
        .context("insert eligibility_baseline")?;
        return Ok(None);
    };

    let base_gw = base_gw_raw.map(|v| v != 0);
    let base_parent = base_parent_raw.map(|v| v != 0);
    let base_deg = base_deg_raw.map(|v| v != 0);

    let mut drops = Vec::new();
    if base_gw == Some(true) && snap.gateway_eligible == Some(false) {
        drops.push("gateway_eligible dropped true -> false");
    }
    if base_parent == Some(true) && snap.parent_eligible == Some(false) {
        drops.push("parent_eligible dropped true -> false");
    }
    if base_deg == Some(false) && snap.degraded == Some(true) {
        drops.push("degraded flipped false -> true");
    }

    // Fill any previously unobserved (NULL) baseline columns without overwriting known ones.
    let updated_gw = base_gw.or(snap.gateway_eligible);
    let updated_parent = base_parent.or(snap.parent_eligible);
    let updated_deg = base_deg.or(snap.degraded);
    if updated_gw != base_gw || updated_parent != base_parent || updated_deg != base_deg {
        tx.execute(
            "UPDATE eligibility_baseline
             SET gateway_eligible = ?1, parent_eligible = ?2, degraded = ?3
             WHERE wire_id = ?4",
            params![
                updated_gw.map(i64::from),
                updated_parent.map(i64::from),
                updated_deg.map(i64::from),
                &snap.wire_id,
            ],
        )
        .context("update eligibility_baseline")?;
    }

    if drops.is_empty() {
        return Ok(None);
    }
    let msg = format!(
        "WIRE {} post-boot eligibility changed: {}",
        snap.wire_id,
        drops.join("; ")
    );
    insert_deduped_alert_tx(
        tx,
        collected_at,
        &snap.wire_id,
        AlertSeverity::Warning,
        "eligibility_drop",
        &msg,
    )
}

fn count_recent_reparents_tx(tx: &Transaction<'_>, wire_id: &str, now_epoch: i64) -> Result<usize> {
    let cutoff = now_epoch.saturating_sub(REPARENT_WINDOW_SECS);
    let count: i64 = tx.query_row(
        "SELECT COUNT(*) FROM reparent_events WHERE wire_id = ?1 AND at_epoch >= ?2",
        params![wire_id, cutoff],
        |r| r.get(0),
    )?;
    Ok(count.max(0) as usize)
}

fn load_snapshot_tx(tx: &Transaction<'_>, wire_id: &str) -> Result<Option<WireSnapshot>> {
    load_snapshot_conn(tx, wire_id)
}

fn load_snapshot_conn(conn: &Connection, wire_id: &str) -> Result<Option<WireSnapshot>> {
    let raw: Option<String> = conn
        .query_row(
            "SELECT payload FROM wire_snapshots WHERE wire_id = ?1",
            params![wire_id],
            |r| r.get(0),
        )
        .optional()?;
    let Some(raw) = raw else {
        return Ok(None);
    };
    let snap: WireSnapshot = serde_json::from_str(&raw).context("parse stored wire snapshot")?;
    Ok(Some(snap))
}

fn save_snapshot_tx(tx: &Transaction<'_>, snap: &WireSnapshot, updated_at: &str) -> Result<()> {
    let payload = serde_json::to_string(snap).context("serialize wire snapshot")?;
    tx.execute(
        "INSERT INTO wire_snapshots (wire_id, payload, updated_at)
         VALUES (?1, ?2, ?3)
         ON CONFLICT (wire_id) DO UPDATE SET
             payload = excluded.payload,
             updated_at = excluded.updated_at",
        params![&snap.wire_id, &payload, updated_at],
    )
    .context("upsert wire_snapshots")?;
    Ok(())
}

fn insert_deduped_alert_tx(
    tx: &Transaction<'_>,
    at: &str,
    wire_id: &str,
    severity: AlertSeverity,
    kind: &str,
    message: &str,
) -> Result<Option<Alert>> {
    let exists: Option<i64> = tx
        .query_row(
            "SELECT id FROM alerts WHERE acked = 0 AND wire_id = ?1 AND kind = ?2 LIMIT 1",
            params![wire_id, kind],
            |r| r.get(0),
        )
        .optional()?;
    if exists.is_some() {
        return Ok(None);
    }
    Ok(Some(insert_alert_tx(
        tx, at, wire_id, severity, kind, message,
    )?))
}

fn insert_alert_tx(
    tx: &Transaction<'_>,
    at: &str,
    wire_id: &str,
    severity: AlertSeverity,
    kind: &str,
    message: &str,
) -> Result<Alert> {
    insert_alert_conn(tx, at, wire_id, severity, kind, message)
}

fn insert_alert_conn(
    conn: &Connection,
    at: &str,
    wire_id: &str,
    severity: AlertSeverity,
    kind: &str,
    message: &str,
) -> Result<Alert> {
    conn.execute(
        "INSERT INTO alerts (at, wire_id, severity, kind, message, acked)
         VALUES (?1, ?2, ?3, ?4, ?5, 0)",
        params![at, wire_id, severity.as_str(), kind, message],
    )
    .context("insert alert")?;
    let id = conn.last_insert_rowid();
    Ok(Alert {
        id,
        at: at.to_string(),
        wire_id: wire_id.to_string(),
        severity,
        kind: kind.to_string(),
        message: message.to_string(),
        acked: false,
    })
}

fn format_oom_kill_processes(prev: &[OomKillEntry], curr: &[OomKillEntry]) -> String {
    let prev_map: HashMap<&str, u64> = prev.iter().map(|e| (e.process.as_str(), e.count)).collect();
    let mut parts: Vec<String> = curr
        .iter()
        .filter_map(|e| {
            let before = prev_map.get(e.process.as_str()).copied().unwrap_or(0);
            if e.count > before {
                Some(format!("{} ({})", e.process, e.count - before))
            } else {
                None
            }
        })
        .collect();
    if parts.is_empty() && !curr.is_empty() {
        parts = curr
            .iter()
            .filter(|e| e.count > 0)
            .map(|e| format!("{} ({})", e.process, e.count))
            .collect();
    }
    parts.join(", ")
}

fn now_rfc3339() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
}

fn parse_rfc3339_epoch(ts: &str) -> i64 {
    DateTime::parse_from_rfc3339(ts)
        .map(|dt| dt.timestamp())
        .unwrap_or_else(|_| Utc::now().timestamp())
}

fn create_dir_0700(dir: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
    }
    #[cfg(not(unix))]
    {
        fs::create_dir_all(dir)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use chrono::Duration;

    use super::*;

    fn base_snap(wire_id: &str) -> WireSnapshot {
        WireSnapshot {
            wire_id: wire_id.to_string(),
            collected_at: "2026-12-21T06:00:00Z".to_string(),
            connected: true,
            memtotal_kb: Some(262_144),
            memavailable_kb: Some(65_536),
            oom_kill_count: 0,
            oom_kills: Vec::new(),
            gateway_eligible: Some(true),
            parent_eligible: Some(true),
            degraded: Some(false),
            uplink_state: Some("wired".to_string()),
            path_cost: Some(10),
            parent_id: None,
            hop_count: Some(0),
            downstream_count: 0,
            backhaul_phy_rate_mbps: None,
            reparent_count_10m: 0,
            rstp_tc_count: 0,
            config_generation: Some(5),
            expected_generation: Some(5),
            config_drifted: false,
            drifted_files: Vec::new(),
            rollback_count: 0,
            last_rollback_reason: None,
            firmware_version: Some("25.12.5".to_string()),
        }
    }

    #[test]
    fn signal_1_wired_to_wireless_transition_and_persistence() {
        let dir = tempfile::tempdir().unwrap();
        let store = TelemetryStore::open(dir.path()).unwrap();

        // Purely wireless WIRE that was never wired must NOT alert.
        let mut wireless_only = base_snap("w-only");
        wireless_only.uplink_state = Some("wireless".to_string());
        assert!(store
            .ingest_snapshot(&mut wireless_only)
            .unwrap()
            .is_empty());

        // Wired WIRE transitions to wireless -> Error alert.
        let mut s = base_snap("w1");
        assert!(store.ingest_snapshot(&mut s).unwrap().is_empty());

        s.collected_at = "2026-12-21T06:01:00Z".to_string();
        s.uplink_state = Some("wireless".to_string());
        let alerts = store.ingest_snapshot(&mut s).unwrap();
        assert_eq!(alerts.len(), 1);
        assert_eq!(alerts[0].severity, AlertSeverity::Error);
        assert_eq!(alerts[0].kind, "wired_to_wireless");

        // Staying on wireless does not re-fire.
        s.collected_at = "2026-12-21T06:02:00Z".to_string();
        assert!(store.ingest_snapshot(&mut s).unwrap().is_empty());

        // Reopen store and verify uplink_history survives restart.
        drop(store);
        let store = TelemetryStore::open(dir.path()).unwrap();

        // Recover to wired, then drop to wireless again -> ALWAYS emits new alert even while first is unacked.
        s.collected_at = "2026-12-21T06:03:00Z".to_string();
        s.uplink_state = Some("wired".to_string());
        assert!(store.ingest_snapshot(&mut s).unwrap().is_empty());

        s.collected_at = "2026-12-21T06:04:00Z".to_string();
        s.uplink_state = Some("wireless".to_string());
        let alerts2 = store.ingest_snapshot(&mut s).unwrap();
        assert_eq!(alerts2.len(), 1);
        assert_eq!(alerts2[0].kind, "wired_to_wireless");
        assert_eq!(store.alerts(false, 10).unwrap().len(), 2);

        // Passing None uplink_state does not overwrite history.
        s.collected_at = "2026-12-21T06:05:00Z".to_string();
        s.uplink_state = None;
        assert!(store.ingest_snapshot(&mut s).unwrap().is_empty());
        s.collected_at = "2026-12-21T06:06:00Z".to_string();
        s.uplink_state = Some("wireless".to_string());
        assert!(store.ingest_snapshot(&mut s).unwrap().is_empty());
    }

    #[test]
    fn signal_2_oom_kills_and_low_memory() {
        let dir = tempfile::tempdir().unwrap();
        let store = TelemetryStore::open(dir.path()).unwrap();

        let mut s = base_snap("w1");
        s.memavailable_kb = Some(LOW_MEM_AVAILABLE_KB - 1);
        let alerts = store.ingest_snapshot(&mut s).unwrap();
        assert_eq!(alerts.len(), 1);
        assert_eq!(alerts[0].severity, AlertSeverity::Warning);
        assert_eq!(alerts[0].kind, "low_memory");

        // Steady-state dedup for low_memory.
        assert!(store.ingest_snapshot(&mut s).unwrap().is_empty());

        // Acking low_memory allows it to fire again if condition persists.
        assert!(store.ack_alert(alerts[0].id).unwrap());
        let re_alert = store.ingest_snapshot(&mut s).unwrap();
        assert_eq!(re_alert.len(), 1);
        assert_eq!(re_alert[0].kind, "low_memory");

        // OOM kill increase always emits a new Error alert naming killed processes.
        s.memavailable_kb = Some(65_536);
        s.oom_kill_count = 2;
        s.oom_kills = vec![
            OomKillEntry {
                process: "dnsmasq".to_string(),
                count: 1,
            },
            OomKillEntry {
                process: "usteer".to_string(),
                count: 1,
            },
        ];
        let oom1 = store.ingest_snapshot(&mut s).unwrap();
        assert_eq!(oom1.len(), 1);
        assert_eq!(oom1[0].severity, AlertSeverity::Error);
        assert_eq!(oom1[0].kind, "oom_kill");
        assert!(oom1[0].message.contains("dnsmasq (1)"));
        assert!(oom1[0].message.contains("usteer (1)"));

        // Further increase emits a second unacked oom_kill alert naming only the new delta.
        s.oom_kill_count = 4;
        s.oom_kills[1].count = 3;
        let oom2 = store.ingest_snapshot(&mut s).unwrap();
        assert_eq!(oom2.len(), 1);
        assert_eq!(oom2[0].kind, "oom_kill");
        assert!(oom2[0].message.contains("usteer (2)"));
        assert!(!oom2[0].message.contains("dnsmasq"));
    }

    #[test]
    fn signal_3_post_boot_eligibility_drop() {
        let dir = tempfile::tempdir().unwrap();
        let store = TelemetryStore::open(dir.path()).unwrap();

        let mut s = base_snap("w1");
        s.gateway_eligible = None;
        assert!(store.ingest_snapshot(&mut s).unwrap().is_empty());

        // Filling previously unobserved baseline field does not alert.
        s.gateway_eligible = Some(true);
        assert!(store.ingest_snapshot(&mut s).unwrap().is_empty());

        // Dropping eligibility and flipping degraded emits a single deduped Warning.
        s.gateway_eligible = Some(false);
        s.parent_eligible = Some(false);
        s.degraded = Some(true);
        let alerts = store.ingest_snapshot(&mut s).unwrap();
        assert_eq!(alerts.len(), 1);
        assert_eq!(alerts[0].severity, AlertSeverity::Warning);
        assert_eq!(alerts[0].kind, "eligibility_drop");
        assert!(alerts[0].message.contains("gateway_eligible"));
        assert!(alerts[0].message.contains("parent_eligible"));
        assert!(alerts[0].message.contains("degraded"));

        // Deduped on repeat.
        assert!(store.ingest_snapshot(&mut s).unwrap().is_empty());
    }

    #[test]
    fn signal_4_and_5_backhaul_phy_rate_and_two_hop_cap() {
        let dir = tempfile::tempdir().unwrap();
        let store = TelemetryStore::open(dir.path()).unwrap();

        // Low PHY rate with 0 downstream WIREs must NOT alert.
        let mut s = base_snap("w1");
        s.backhaul_phy_rate_mbps = Some(BACKHAUL_MIN_PHY_RATE_MBPS - 10);
        s.downstream_count = 0;
        assert!(store.ingest_snapshot(&mut s).unwrap().is_empty());

        // Wired WIRE at hop_count 2 must NOT trigger two_hop_cap.
        s.hop_count = Some(MAX_WIRELESS_HOPS);
        assert!(store.ingest_snapshot(&mut s).unwrap().is_empty());

        // Parenting downstream WIREs at low PHY rate triggers low_backhaul_phy_rate.
        s.downstream_count = 2;
        let a1 = store.ingest_snapshot(&mut s).unwrap();
        assert_eq!(a1.len(), 1);
        assert_eq!(a1[0].kind, "low_backhaul_phy_rate");
        assert_eq!(a1[0].severity, AlertSeverity::Warning);

        // Deduped on repeat.
        assert!(store.ingest_snapshot(&mut s).unwrap().is_empty());

        // Wireless uplink at hop_count >= MAX_WIRELESS_HOPS triggers two_hop_cap.
        let mut w = base_snap("w-leaf");
        w.uplink_state = Some("wireless".to_string());
        w.hop_count = Some(MAX_WIRELESS_HOPS);
        let a2 = store.ingest_snapshot(&mut w).unwrap();
        assert_eq!(a2.len(), 1);
        assert_eq!(a2[0].kind, "two_hop_cap");
        assert_eq!(a2[0].severity, AlertSeverity::Warning);
        assert!(store.ingest_snapshot(&mut w).unwrap().is_empty());
    }

    #[test]
    fn signal_6_reparent_window_and_alert() {
        let dir = tempfile::tempdir().unwrap();
        let store = TelemetryStore::open(dir.path()).unwrap();

        let base = DateTime::parse_from_rfc3339("2026-12-21T06:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let mut s = base_snap("w1");
        s.uplink_state = Some("wireless".to_string());
        s.collected_at = base.to_rfc3339_opts(SecondsFormat::Secs, true);
        assert!(store.ingest_snapshot(&mut s).unwrap().is_empty());

        // Event well outside the 10-minute window at every subsequent timestamp must not count.
        let old = base - Duration::seconds(REPARENT_WINDOW_SECS + 180);
        assert!(store
            .record_reparent_at("w1", Some("p0"), Some("p1"), old)
            .unwrap()
            .is_none());

        assert!(store
            .record_reparent_at("w1", Some("p1"), Some("p2"), base - Duration::seconds(120))
            .unwrap()
            .is_none());
        assert!(store
            .record_reparent_at("w1", Some("p2"), Some("p3"), base - Duration::seconds(60))
            .unwrap()
            .is_none());

        let alert = store
            .record_reparent_at("w1", Some("p3"), Some("p4"), base)
            .unwrap()
            .expect("3rd reparent in window should alert");
        assert_eq!(alert.severity, AlertSeverity::Warning);
        assert_eq!(alert.kind, "high_reparent_rate");

        // Snapshot updated with count = 3 (old event excluded).
        assert_eq!(store.snapshot("w1").unwrap().unwrap().reparent_count_10m, 3);

        // 4th event in window is deduped.
        assert!(store
            .record_reparent_at("w1", Some("p4"), Some("p5"), base)
            .unwrap()
            .is_none());
        assert_eq!(store.snapshot("w1").unwrap().unwrap().reparent_count_10m, 4);

        // Boundary check: snapshot 1s after the 10-minute window drops all 4 events.
        s.reparent_count_10m = 0;
        s.collected_at = (base + Duration::seconds(REPARENT_WINDOW_SECS + 1))
            .to_rfc3339_opts(SecondsFormat::Secs, true);
        assert!(store.ingest_snapshot(&mut s).unwrap().is_empty());
        assert_eq!(s.reparent_count_10m, 0);

        // Snapshot exactly at the window boundary still includes the events at `base`.
        s.collected_at = (base + Duration::seconds(REPARENT_WINDOW_SECS))
            .to_rfc3339_opts(SecondsFormat::Secs, true);
        assert!(store.ingest_snapshot(&mut s).unwrap().is_empty()); // deduped while unacked
        assert_eq!(s.reparent_count_10m, 2);
    }

    #[test]
    fn signal_7_rstp_topology_change_counter() {
        let dir = tempfile::tempdir().unwrap();
        let store = TelemetryStore::open(dir.path()).unwrap();

        // Non-zero on first observation triggers immediately.
        let mut s = base_snap("w1");
        s.rstp_tc_count = 1;
        let a1 = store.ingest_snapshot(&mut s).unwrap();
        assert_eq!(a1.len(), 1);
        assert_eq!(a1[0].severity, AlertSeverity::Warning);
        assert_eq!(a1[0].kind, "rstp_topology_change");

        // Unchanged counter does not alert.
        assert!(store.ingest_snapshot(&mut s).unwrap().is_empty());

        // Increase always creates a new alert even while prior is unacked.
        s.rstp_tc_count = 3;
        let a2 = store.ingest_snapshot(&mut s).unwrap();
        assert_eq!(a2.len(), 1);
        assert_eq!(a2[0].kind, "rstp_topology_change");
        assert!(a2[0].message.contains("1 -> 3"));
        assert_eq!(store.alerts(false, 10).unwrap().len(), 2);
    }

    #[test]
    fn signal_8_config_drift_and_watchdog_rollback() {
        let dir = tempfile::tempdir().unwrap();
        let store = TelemetryStore::open(dir.path()).unwrap();

        let mut s = base_snap("w1");
        s.config_generation = Some(4);
        s.expected_generation = Some(5);
        s.drifted_files = vec!["/etc/config/wireless".to_string()];
        let a1 = store.ingest_snapshot(&mut s).unwrap();
        assert_eq!(a1.len(), 1);
        assert_eq!(a1[0].severity, AlertSeverity::Warning);
        assert_eq!(a1[0].kind, "config_drift");
        assert!(s.config_drifted);
        assert!(a1[0].message.contains("/etc/config/wireless"));

        // Steady-state dedup.
        assert!(store.ingest_snapshot(&mut s).unwrap().is_empty());

        // Flag-only drift also alerts.
        let mut s2 = base_snap("w2");
        s2.config_drifted = true;
        let a2 = store.ingest_snapshot(&mut s2).unwrap();
        assert_eq!(a2.len(), 1);
        assert_eq!(a2[0].kind, "config_drift");

        // Watchdog rollback is Critical and never deduplicated.
        s.rollback_count = 1;
        s.last_rollback_reason = Some("confirm timeout".to_string());
        let rb1 = store.ingest_snapshot(&mut s).unwrap();
        assert_eq!(rb1.len(), 1);
        assert_eq!(rb1[0].severity, AlertSeverity::Critical);
        assert_eq!(rb1[0].kind, "watchdog_rollback");
        assert!(rb1[0].message.contains("confirm timeout"));

        s.rollback_count = 2;
        s.last_rollback_reason = Some("crash in window".to_string());
        let rb2 = store.ingest_snapshot(&mut s).unwrap();
        assert_eq!(rb2.len(), 1);
        assert_eq!(rb2[0].severity, AlertSeverity::Critical);
        assert_eq!(rb2[0].kind, "watchdog_rollback");
    }

    #[test]
    fn record_alert_ack_filtering_and_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let store = TelemetryStore::open(dir.path()).unwrap();

        let a1 = store
            .record_alert("w1", AlertSeverity::Info, "info_evt", "hello")
            .unwrap();
        let a2 = store
            .record_alert("w2", AlertSeverity::Critical, "rollback", "watchdog fired")
            .unwrap();

        let unacked = store.alerts(false, 10).unwrap();
        assert_eq!(unacked.len(), 2);
        assert_eq!(unacked[0].id, a2.id); // newest first
        assert_eq!(unacked[1].id, a1.id);

        assert_eq!(store.alerts(false, 1).unwrap().len(), 1);
        assert!(store.ack_alert(a1.id).unwrap());
        assert!(!store.ack_alert(a1.id).unwrap());
        assert!(!store.ack_alert(9999).unwrap());
        assert_eq!(store.alerts(false, 10).unwrap().len(), 1);
        assert_eq!(store.alerts(true, 10).unwrap().len(), 2);

        drop(store);
        let reopened = TelemetryStore::open(dir.path()).unwrap();
        assert_eq!(reopened.ack_all_alerts().unwrap(), 1);
        assert!(reopened.alerts(false, 10).unwrap().is_empty());
        assert_eq!(reopened.alerts(true, 10).unwrap().len(), 2);
        assert!(reopened.snapshots().unwrap().is_empty());
    }
}
