//! SQLite WAL persistence for RF telemetry, RF plans, and the controller's
//! 32-byte FT master secret (`ft.key`, mode `0600`, zeroized on drop).

use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use anyhow::{bail, Context, Result};
use chrono::{SecondsFormat, Utc};
use rand::TryRng;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::rf::planner::{RfPlan, WireTelemetry};

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS telemetry (
	wire_id    TEXT PRIMARY KEY,
	payload    TEXT NOT NULL,
	updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS plans (
	version     INTEGER PRIMARY KEY,
	computed_at TEXT NOT NULL,
	plan_json   TEXT NOT NULL
);
"#;

#[derive(Zeroize, ZeroizeOnDrop)]
struct FtMasterKey([u8; 32]);

/// StoredRfPlan captures one row of the `plans` table for Raft snapshots (§7.4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredRfPlan {
    pub version: u64,
    pub computed_at: String,
    pub plan_json: String,
}

/// RfPlanSnapshot captures replicated RF plans ONLY; telemetry stays local (§7.4).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RfPlanSnapshot {
    pub plans: Vec<StoredRfPlan>,
}

/// Persistent store for §7.1 RF telemetry/plans and §7.2 FT key derivation material.
pub struct RfStore {
    db: Mutex<Connection>,
    ft_master: Mutex<FtMasterKey>,
}

impl RfStore {
    /// Opens SQLite WAL at `state_dir/rf.db` and loads or creates the 32-byte
    /// FT master key at `state_dir/ft.key` (mode `0600`).
    pub fn open(state_dir: &Path) -> Result<Self> {
        create_dir_0700(state_dir)?;
        let ft_master = load_or_create_ft_key(&state_dir.join("ft.key"))?;
        let conn = Connection::open(state_dir.join("rf.db"))?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA busy_timeout = 5000;
             PRAGMA synchronous = FULL;",
        )?;
        conn.execute_batch(SCHEMA).context("rf schema")?;
        Ok(Self {
            db: Mutex::new(conn),
            ft_master: Mutex::new(ft_master),
        })
    }

    /// Returns a copy of the 32-byte FT master secret used to derive pairwise R0/R1 keys.
    pub fn ft_secret(&self) -> [u8; 32] {
        self.ft_master.lock().expect("rf ft_key mutex poisoned").0
    }

    /// Atomically persists the cluster-shared FT master secret at `state_dir/ft.key`
    /// (mode `0600`) and updates the in-memory secret, zeroizing the old key.
    pub fn replace_ft_secret(&self, secret: [u8; 32], state_dir: &Path) -> Result<()> {
        create_dir_0700(state_dir)?;
        write_ft_key_atomic(&state_dir.join("ft.key"), &secret)?;
        let mut guard = self.ft_master.lock().expect("rf ft_key mutex poisoned");
        guard.0.zeroize();
        guard.0 = secret;
        Ok(())
    }

    /// Upserts the latest survey telemetry snapshot for `t.wire_id`.
    pub fn record_telemetry(&self, t: &WireTelemetry) -> Result<()> {
        let payload = serde_json::to_string(t)?;
        let ts = now();
        let conn = self.db.lock().expect("rf store mutex poisoned");
        conn.execute(
            "INSERT INTO telemetry (wire_id, payload, updated_at) VALUES (?1, ?2, ?3)
             ON CONFLICT (wire_id) DO UPDATE SET
                 payload = excluded.payload,
                 updated_at = excluded.updated_at",
            params![&t.wire_id, &payload, &ts],
        )?;
        Ok(())
    }

    /// Returns all persisted per-WIRE telemetry snapshots ordered by `wire_id`.
    pub fn all_telemetry(&self) -> Result<Vec<WireTelemetry>> {
        let conn = self.db.lock().expect("rf store mutex poisoned");
        let mut stmt = conn.prepare("SELECT payload FROM telemetry ORDER BY wire_id ASC")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        let mut out = Vec::new();
        for row in rows {
            let raw = row?;
            let item: WireTelemetry =
                serde_json::from_str(&raw).context("parse stored telemetry")?;
            out.push(item);
        }
        Ok(out)
    }

    /// Returns the highest-versioned RF plan, if any has been saved.
    pub fn latest_plan(&self) -> Result<Option<RfPlan>> {
        let conn = self.db.lock().expect("rf store mutex poisoned");
        let row: Option<(i64, String, String)> = conn
            .query_row(
                "SELECT version, computed_at, plan_json FROM plans ORDER BY version DESC LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((version, computed_at, raw)) = row else {
            return Ok(None);
        };
        let mut plan: RfPlan = serde_json::from_str(&raw).context("parse stored rf plan")?;
        plan.version = version as u64;
        plan.computed_at = computed_at;
        Ok(Some(plan))
    }

    /// Persists `plan` under the next monotonic version number and returns it.
    pub fn save_plan(&self, plan: &RfPlan) -> Result<u64> {
        let mut conn = self.db.lock().expect("rf store mutex poisoned");
        let tx = conn.transaction()?;
        let next_ver: i64 =
            tx.query_row("SELECT COALESCE(MAX(version), 0) + 1 FROM plans", [], |r| {
                r.get(0)
            })?;
        let version = next_ver as u64;
        let computed_at = if plan.computed_at.is_empty() {
            now()
        } else {
            plan.computed_at.clone()
        };
        let mut stored = plan.clone();
        stored.version = version;
        stored.computed_at = computed_at.clone();
        let raw = serde_json::to_string(&stored)?;
        tx.execute(
            "INSERT INTO plans (version, computed_at, plan_json) VALUES (?1, ?2, ?3)",
            params![next_ver, &computed_at, &raw],
        )?;
        tx.commit()?;
        Ok(version)
    }

    /// Exports only the replicated `plans` table; telemetry stays strictly local (§7.4).
    pub fn export_snapshot(&self) -> Result<RfPlanSnapshot> {
        let conn = self.db.lock().expect("rf store mutex poisoned");
        let mut stmt =
            conn.prepare("SELECT version, computed_at, plan_json FROM plans ORDER BY version ASC")?;
        let rows = stmt.query_map([], |row| {
            let version: i64 = row.get(0)?;
            Ok(StoredRfPlan {
                version: version as u64,
                computed_at: row.get(1)?,
                plan_json: row.get(2)?,
            })
        })?;
        let mut plans = Vec::new();
        for r in rows {
            plans.push(r?);
        }
        Ok(RfPlanSnapshot { plans })
    }

    /// Atomically replaces the `plans` table from a Raft snapshot; telemetry is untouched (§7.4).
    pub fn import_snapshot(&self, snap: &RfPlanSnapshot) -> Result<()> {
        let mut conn = self.db.lock().expect("rf store mutex poisoned");
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM plans", [])?;
        for p in &snap.plans {
            tx.execute(
                "INSERT INTO plans (version, computed_at, plan_json) VALUES (?1, ?2, ?3)",
                params![p.version as i64, &p.computed_at, &p.plan_json],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
}

fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
}

fn write_ft_key_atomic(path: &Path, secret: &[u8; 32]) -> Result<()> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    create_dir_0700(dir)?;

    let pid = std::process::id();
    let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp_path = dir.join(format!(".ft-key-{pid}-{seq}"));

    let write_res = (|| -> Result<()> {
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts
            .open(&tmp_path)
            .with_context(|| format!("create temp FT key {}", tmp_path.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(0o600))?;
        }
        file.write_all(secret)?;
        file.sync_all()?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err).with_context(|| format!("rename FT key to {}", path.display()));
    }
    Ok(())
}

fn load_or_create_ft_key(path: &Path) -> Result<FtMasterKey> {
    match fs::read(path) {
        Ok(mut raw) => {
            if raw.len() != 32 {
                raw.zeroize();
                bail!(
                    "{} is {} bytes, want 32-byte FT master secret",
                    path.display(),
                    raw.len()
                );
            }
            let mut key = FtMasterKey([0u8; 32]);
            key.0.copy_from_slice(&raw);
            raw.zeroize();
            Ok(key)
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {
            let mut key = FtMasterKey([0u8; 32]);
            rand::rngs::SysRng
                .try_fill_bytes(&mut key.0)
                .expect("OS RNG unavailable");
            write_ft_key_atomic(path, &key.0)?;
            Ok(key)
        }
        Err(e) => Err(e.into()),
    }
}

fn create_dir_0700(dir: &Path) -> Result<()> {
    if dir.as_os_str().is_empty() {
        return Ok(());
    }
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
    use std::collections::BTreeMap;

    use tempfile::TempDir;

    use super::*;
    use crate::rf::planner::{ChannelSurvey, NeighborObs, RadioAssignment, RadioTelemetry};

    #[test]
    fn store_persists_ft_key_telemetry_and_plans() {
        let dir = TempDir::new().unwrap();
        let store = RfStore::open(dir.path()).unwrap();
        let secret = store.ft_secret();
        assert_ne!(secret, [0u8; 32]);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(dir.path().join("ft.key"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }

        assert!(store.latest_plan().unwrap().is_none());
        assert!(store.all_telemetry().unwrap().is_empty());

        let t1 = WireTelemetry {
            wire_id: "010203040502".to_string(),
            radios: vec![RadioTelemetry {
                device: "radio1".to_string(),
                band: "5g".to_string(),
                surveys: vec![ChannelSurvey {
                    freq_mhz: 5180,
                    channel: 36,
                    in_use: true,
                    noise_dbm: Some(-90),
                    active_ms: 1000,
                    busy_ms: 150,
                    busy_pct: Some(15),
                }],
                neighbors: vec![NeighborObs {
                    bssid: "02:aa:bb:cc:dd:ee".to_string(),
                    ssid: "Ext".to_string(),
                    channel: 36,
                    freq_mhz: 5180,
                    band: "5g".to_string(),
                    signal_dbm: -64,
                }],
            }],
        };
        let t2 = WireTelemetry {
            wire_id: "010203040501".to_string(),
            radios: vec![],
        };
        store.record_telemetry(&t1).unwrap();
        store.record_telemetry(&t2).unwrap();

        let all = store.all_telemetry().unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].wire_id, "010203040501");
        assert_eq!(all[1], t1);

        // Overwriting telemetry for an existing wire_id replaces it.
        let mut t1_updated = t1.clone();
        t1_updated.radios[0].surveys[0].busy_pct = Some(40);
        store.record_telemetry(&t1_updated).unwrap();
        let all_after = store.all_telemetry().unwrap();
        assert_eq!(all_after.len(), 2);
        assert_eq!(all_after[1].radios[0].surveys[0].busy_pct, Some(40));

        let mut assignments = BTreeMap::new();
        let mut wmap = BTreeMap::new();
        wmap.insert(
            "radio1".to_string(),
            RadioAssignment {
                channel: 149,
                htmode: "VHT80".to_string(),
                txpower_dbm: 20,
            },
        );
        assignments.insert("010203040501".to_string(), wmap);
        let p1 = RfPlan {
            version: 0,
            computed_at: "2026-01-01T03:00:00Z".to_string(),
            backhaul_channel: Some(149),
            backhaul_band: Some("5g".to_string()),
            assignments,
        };
        let v1 = store.save_plan(&p1).unwrap();
        let v2 = store.save_plan(&p1).unwrap();
        assert_eq!(v1, 1);
        assert_eq!(v2, 2);

        let latest = store.latest_plan().unwrap().unwrap();
        assert_eq!(latest.version, 2);
        assert_eq!(latest.backhaul_channel, Some(149));
        assert_eq!(latest.assignments["010203040501"]["radio1"].channel, 149);

        // Re-opening preserves ft.key, telemetry, and plans.
        drop(store);
        let reopened = RfStore::open(dir.path()).unwrap();
        assert_eq!(reopened.ft_secret(), secret);
        assert_eq!(reopened.all_telemetry().unwrap().len(), 2);
        assert_eq!(reopened.latest_plan().unwrap().unwrap().version, 2);

        let mode: String = reopened
            .db
            .lock()
            .unwrap()
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))
            .unwrap();
        assert_eq!(mode.to_ascii_lowercase(), "wal");
    }

    #[test]
    fn store_rejects_wrong_length_ft_key() {
        let dir = TempDir::new().unwrap();
        fs::write(dir.path().join("ft.key"), [0u8; 16]).unwrap();
        assert!(RfStore::open(dir.path()).is_err());
    }

    #[test]
    fn store_snapshot_replicates_plans_only_and_replaces_ft_key() {
        let dir1 = TempDir::new().unwrap();
        let dir2 = TempDir::new().unwrap();
        let s1 = RfStore::open(dir1.path()).unwrap();
        let s2 = RfStore::open(dir2.path()).unwrap();

        let local_t = WireTelemetry {
            wire_id: "010203040509".to_string(),
            radios: vec![],
        };
        s2.record_telemetry(&local_t).unwrap();
        s1.record_telemetry(&WireTelemetry {
            wire_id: "010203040501".to_string(),
            radios: vec![],
        })
        .unwrap();

        let plan = RfPlan {
            version: 0,
            computed_at: "2026-01-02T03:00:00Z".to_string(),
            backhaul_channel: Some(149),
            backhaul_band: Some("5g".to_string()),
            assignments: BTreeMap::new(),
        };
        s1.save_plan(&plan).unwrap();

        let snap = s1.export_snapshot().unwrap();
        let shared_ft = s1.ft_secret();
        s2.replace_ft_secret(shared_ft, dir2.path()).unwrap();
        s2.import_snapshot(&snap).unwrap();

        assert_eq!(s2.ft_secret(), shared_ft);
        assert_eq!(s2.latest_plan().unwrap().unwrap().version, 1);
        // Telemetry on node 2 must remain strictly local.
        let t2 = s2.all_telemetry().unwrap();
        assert_eq!(t2.len(), 1);
        assert_eq!(t2[0].wire_id, "010203040509");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(dir2.path().join("ft.key"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }

        drop(s2);
        let reopened = RfStore::open(dir2.path()).unwrap();
        assert_eq!(reopened.ft_secret(), shared_ft);
    }
}
