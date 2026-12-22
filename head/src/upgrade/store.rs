//! SQLite WAL persistence for firmware upgrade runs and per-WIRE progress (design §8).

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::Mutex;

use anyhow::{Context, Result};
use chrono::{SecondsFormat, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use super::waves::{UpgradeWave, WireNode};

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS upgrade_runs (
	run_id         TEXT PRIMARY KEY,
	target_release TEXT NOT NULL,
	state          TEXT NOT NULL,
	current_wave   INTEGER NOT NULL,
	total_waves    INTEGER NOT NULL,
	started_at     TEXT NOT NULL,
	finished_at    TEXT,
	error          TEXT,
	plan_json      TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS upgrade_wire_status (
	run_id       TEXT NOT NULL,
	wire_id      TEXT NOT NULL,
	wave         INTEGER NOT NULL,
	state        TEXT NOT NULL,
	started_at   TEXT,
	finished_at  TEXT,
	from_version TEXT,
	to_version   TEXT,
	error        TEXT,
	PRIMARY KEY (run_id, wire_id),
	FOREIGN KEY (run_id) REFERENCES upgrade_runs (run_id) ON DELETE CASCADE
);
"#;

/// Persisted per-WIRE status inside an upgrade run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpgradeWireStatus {
    pub run_id: String,
    pub wire_id: String,
    pub wave: usize,
    pub state: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub from_version: Option<String>,
    pub to_version: Option<String>,
    pub error: Option<String>,
}

/// Persisted upgrade run header paired with per-WIRE statuses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpgradeRun {
    pub run_id: String,
    pub target_release: String,
    pub state: String,
    pub current_wave: usize,
    pub total_waves: usize,
    pub started_at: String,
    pub finished_at: Option<String>,
    pub error: Option<String>,
    pub plan_json: String,
    pub wires: Vec<UpgradeWireStatus>,
}

/// Persistent SQLite WAL store at `<state_dir>/upgrades.db`.
pub struct UpgradeStore {
    db: Mutex<Connection>,
}

impl UpgradeStore {
    /// Opens (or creates) `<state_dir>/upgrades.db` in WAL mode.
    pub fn open(state_dir: &Path) -> Result<Self> {
        create_dir_0700(state_dir)?;
        let conn = Connection::open(state_dir.join("upgrades.db"))?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA busy_timeout = 5000;
             PRAGMA synchronous = FULL;
             PRAGMA foreign_keys = ON;",
        )?;
        conn.execute_batch(SCHEMA).context("upgrades schema")?;
        Ok(Self {
            db: Mutex::new(conn),
        })
    }

    /// Creates a new upgrade run in `pending` state with one status row per WIRE in `waves`.
    pub fn create_run(
        &self,
        run_id: &str,
        target_release: &str,
        waves: &[UpgradeWave],
        nodes: &[WireNode],
    ) -> Result<UpgradeRun> {
        let plan_json = serde_json::to_string(waves).context("serialize upgrade plan")?;
        let started_at = now();
        let node_versions: HashMap<&str, Option<&str>> = nodes
            .iter()
            .map(|n| (n.wire_id.as_str(), n.current_version.as_deref()))
            .collect();

        let mut conn = self.db.lock().expect("upgrade store mutex poisoned");
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT INTO upgrade_runs (
                 run_id, target_release, state, current_wave, total_waves,
                 started_at, finished_at, error, plan_json
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL, NULL, ?7)",
            params![
                run_id,
                target_release,
                "pending",
                0i64,
                waves.len() as i64,
                &started_at,
                &plan_json,
            ],
        )
        .context("insert upgrade_runs")?;

        let mut wires = Vec::new();
        for w in waves {
            for wid in &w.wire_ids {
                let from_version = node_versions
                    .get(wid.as_str())
                    .copied()
                    .flatten()
                    .map(str::to_string);
                tx.execute(
                    "INSERT INTO upgrade_wire_status (
                         run_id, wire_id, wave, state, started_at, finished_at,
                         from_version, to_version, error
                     ) VALUES (?1, ?2, ?3, ?4, NULL, NULL, ?5, ?6, NULL)",
                    params![
                        run_id,
                        wid,
                        w.wave as i64,
                        "pending",
                        from_version.as_deref(),
                        target_release,
                    ],
                )
                .context("insert upgrade_wire_status")?;
                wires.push(UpgradeWireStatus {
                    run_id: run_id.to_string(),
                    wire_id: wid.clone(),
                    wave: w.wave,
                    state: "pending".to_string(),
                    started_at: None,
                    finished_at: None,
                    from_version,
                    to_version: Some(target_release.to_string()),
                    error: None,
                });
            }
        }
        tx.commit()?;

        Ok(UpgradeRun {
            run_id: run_id.to_string(),
            target_release: target_release.to_string(),
            state: "pending".to_string(),
            current_wave: 0,
            total_waves: waves.len(),
            started_at,
            finished_at: None,
            error: None,
            plan_json,
            wires,
        })
    }

    /// Updates a run's state, current wave index, optional error message, and optional completion timestamp.
    pub fn update_run_state(
        &self,
        run_id: &str,
        state: &str,
        current_wave: usize,
        error: Option<&str>,
        finished: bool,
    ) -> Result<()> {
        let finished_at = finished.then(now);
        let conn = self.db.lock().expect("upgrade store mutex poisoned");
        conn.execute(
            "UPDATE upgrade_runs
             SET state = ?1,
                 current_wave = ?2,
                 error = ?3,
                 finished_at = CASE WHEN ?4 IS NOT NULL THEN ?4 ELSE finished_at END
             WHERE run_id = ?5",
            params![
                state,
                current_wave as i64,
                error,
                finished_at.as_deref(),
                run_id
            ],
        )
        .context("update upgrade_runs")?;
        Ok(())
    }

    /// Updates a single WIRE's status within `run_id`.
    pub fn update_wire_state(
        &self,
        run_id: &str,
        wire_id: &str,
        state: &str,
        error: Option<&str>,
        mark_started: bool,
        mark_finished: bool,
    ) -> Result<()> {
        let started_at = mark_started.then(now);
        let finished_at = mark_finished.then(now);
        let conn = self.db.lock().expect("upgrade store mutex poisoned");
        conn.execute(
            "UPDATE upgrade_wire_status
             SET state = ?1,
                 error = ?2,
                 started_at = CASE WHEN started_at IS NULL AND ?3 IS NOT NULL THEN ?3 ELSE started_at END,
                 finished_at = CASE WHEN ?4 IS NOT NULL THEN ?4 ELSE finished_at END
             WHERE run_id = ?5 AND wire_id = ?6",
            params![
                state,
                error,
                started_at.as_deref(),
                finished_at.as_deref(),
                run_id,
                wire_id,
            ],
        )
        .context("update upgrade_wire_status")?;
        Ok(())
    }

    /// Returns a single run with its per-WIRE statuses ordered by `(wave, wire_id)`.
    pub fn get_run(&self, run_id: &str) -> Result<Option<UpgradeRun>> {
        let conn = self.db.lock().expect("upgrade store mutex poisoned");
        let header = conn
            .query_row(
                "SELECT run_id, target_release, state, current_wave, total_waves,
                        started_at, finished_at, error, plan_json
                 FROM upgrade_runs
                 WHERE run_id = ?1",
                params![run_id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, i64>(3)?,
                        r.get::<_, i64>(4)?,
                        r.get::<_, String>(5)?,
                        r.get::<_, Option<String>>(6)?,
                        r.get::<_, Option<String>>(7)?,
                        r.get::<_, String>(8)?,
                    ))
                },
            )
            .optional()?;

        let Some((
            run_id,
            target_release,
            state,
            current_wave,
            total_waves,
            started_at,
            finished_at,
            error,
            plan_json,
        )) = header
        else {
            return Ok(None);
        };

        let wires = load_wires(&conn, &run_id)?;
        Ok(Some(UpgradeRun {
            run_id,
            target_release,
            state,
            current_wave: current_wave.max(0) as usize,
            total_waves: total_waves.max(0) as usize,
            started_at,
            finished_at,
            error,
            plan_json,
            wires,
        }))
    }

    /// Returns up to `limit` most recent upgrade runs with their per-WIRE statuses.
    pub fn list_runs(&self, limit: usize) -> Result<Vec<UpgradeRun>> {
        let conn = self.db.lock().expect("upgrade store mutex poisoned");
        let mut stmt = conn.prepare(
            "SELECT run_id, target_release, state, current_wave, total_waves,
                    started_at, finished_at, error, plan_json
             FROM upgrade_runs
             ORDER BY started_at DESC, rowid DESC
             LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit as i64], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, Option<String>>(6)?,
                r.get::<_, Option<String>>(7)?,
                r.get::<_, String>(8)?,
            ))
        })?;

        let mut headers = Vec::new();
        for row in rows {
            headers.push(row?);
        }
        drop(stmt);

        let mut out = Vec::with_capacity(headers.len());
        for (
            run_id,
            target_release,
            state,
            current_wave,
            total_waves,
            started_at,
            finished_at,
            error,
            plan_json,
        ) in headers
        {
            let wires = load_wires(&conn, &run_id)?;
            out.push(UpgradeRun {
                run_id,
                target_release,
                state,
                current_wave: current_wave.max(0) as usize,
                total_waves: total_waves.max(0) as usize,
                started_at,
                finished_at,
                error,
                plan_json,
                wires,
            });
        }
        Ok(out)
    }
}

fn load_wires(conn: &Connection, run_id: &str) -> Result<Vec<UpgradeWireStatus>> {
    let mut stmt = conn.prepare(
        "SELECT run_id, wire_id, wave, state, started_at, finished_at,
                from_version, to_version, error
         FROM upgrade_wire_status
         WHERE run_id = ?1
         ORDER BY wave ASC, wire_id ASC",
    )?;
    let rows = stmt.query_map(params![run_id], |r| {
        Ok(UpgradeWireStatus {
            run_id: r.get(0)?,
            wire_id: r.get(1)?,
            wave: r.get::<_, i64>(2)?.max(0) as usize,
            state: r.get(3)?,
            started_at: r.get(4)?,
            finished_at: r.get(5)?,
            from_version: r.get(6)?,
            to_version: r.get(7)?,
            error: r.get(8)?,
        })
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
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
    use super::*;
    use crate::upgrade::waves::compute_waves;

    #[test]
    fn upgrade_store_crud_and_wal_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let store = UpgradeStore::open(dir.path()).unwrap();
        assert!(dir.path().join("upgrades.db").exists());
        assert!(store.get_run("missing").unwrap().is_none());
        assert!(store.list_runs(10).unwrap().is_empty());

        let nodes = vec![
            WireNode {
                wire_id: "gw".into(),
                parent_id: None,
                is_root: true,
                hop_count: 0,
                target: Some("mediatek/filogic".into()),
                profile: Some("glinet_gl-mt3000".into()),
                current_version: Some("25.12.5".into()),
                head_node_id: None,
                is_head: false,
                is_raft_leader: false,
            },
            WireNode {
                wire_id: "leaf".into(),
                parent_id: Some("gw".into()),
                is_root: false,
                hop_count: 1,
                target: Some("mediatek/filogic".into()),
                profile: Some("glinet_gl-mt3000".into()),
                current_version: Some("25.12.4".into()),
                head_node_id: None,
                is_head: false,
                is_raft_leader: false,
            },
        ];
        let waves = compute_waves(&nodes);
        let created = store
            .create_run("run-1", "25.12.6", &waves, &nodes)
            .unwrap();
        assert_eq!(created.state, "pending");
        assert_eq!(created.total_waves, 2);
        assert_eq!(created.wires.len(), 2);
        assert_eq!(created.wires[0].wire_id, "leaf");
        assert_eq!(created.wires[0].from_version.as_deref(), Some("25.12.4"));
        assert_eq!(created.wires[0].to_version.as_deref(), Some("25.12.6"));

        store
            .update_run_state("run-1", "running", 0, None, false)
            .unwrap();
        store
            .update_wire_state("run-1", "leaf", "staging", None, true, false)
            .unwrap();
        store
            .update_wire_state("run-1", "leaf", "failed", Some("boom"), false, true)
            .unwrap();
        store
            .update_run_state("run-1", "halted", 0, Some("wave 0 failed: boom"), true)
            .unwrap();

        let fetched = store.get_run("run-1").unwrap().unwrap();
        assert_eq!(fetched.state, "halted");
        assert_eq!(fetched.error.as_deref(), Some("wave 0 failed: boom"));
        assert!(fetched.finished_at.is_some());
        assert_eq!(fetched.wires[0].state, "failed");
        assert_eq!(fetched.wires[0].error.as_deref(), Some("boom"));
        assert!(fetched.wires[0].started_at.is_some());
        assert!(fetched.wires[0].finished_at.is_some());
        assert_eq!(fetched.wires[1].state, "pending");

        store
            .create_run("run-2", "25.12.7", &waves, &nodes)
            .unwrap();
        let list = store.list_runs(10).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].run_id, "run-2");
        assert_eq!(list[1].run_id, "run-1");
    }
}
