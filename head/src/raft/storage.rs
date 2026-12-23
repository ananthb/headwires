//! SQLite WAL-backed `RaftLogStorage` and `RaftStateMachine` (`openraft` storage-v2).

use std::fmt::Debug;
use std::io::{self, Cursor};
use std::ops::{Bound, RangeBounds};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use openraft::storage::{LogFlushed, RaftLogStorage, RaftStateMachine};
use openraft::{
    AnyError, Entry, EntryPayload, ErrorSubject, ErrorVerb, LogId, LogState, RaftLogReader,
    RaftSnapshotBuilder, Snapshot, SnapshotMeta, StorageError, StorageIOError, StoredMembership,
    Vote,
};
use rusqlite::{params, Connection, OptionalExtension};
use serde::de::DeserializeOwned;
use serde::Serialize;
use tokio::sync::broadcast;

use super::types::{
    AppliedEvent, ClusterCommand, ClusterResponse, ClusterSnapshot, HeadNodeMeta, TypeConfig,
};
use crate::intent;
use crate::registry::Registry;
use crate::rf;

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS logs (
    idx     INTEGER PRIMARY KEY,
    payload TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS meta (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS snapshots (
    id   INTEGER PRIMARY KEY CHECK (id = 1),
    meta TEXT NOT NULL,
    data BLOB NOT NULL
);
"#;

const META_VOTE: &str = "vote";
const META_COMMITTED: &str = "committed";
const META_LAST_PURGED: &str = "last_purged";
const META_LAST_APPLIED: &str = "last_applied";
const META_LAST_MEMBERSHIP: &str = "last_membership";
const META_SNAPSHOT_SEQ: &str = "snapshot_seq";
const META_KEYS_INITIALIZED: &str = "keys_initialized";

/// Opens `<state_dir>/raft.db` in WAL mode and returns paired log and state-machine stores.
pub fn open_stores(
    state_dir: &Path,
    registry: Arc<Registry>,
    intent: Arc<intent::Store>,
    rf: Arc<rf::RfStore>,
    applied_tx: broadcast::Sender<AppliedEvent>,
) -> Result<(LogStore, StateMachineStore)> {
    create_dir_0700(state_dir)?;
    let conn = Connection::open(state_dir.join("raft.db")).context("open raft.db")?;
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA busy_timeout = 5000;
         PRAGMA synchronous = FULL;",
    )?;
    conn.execute_batch(SCHEMA).context("raft schema")?;
    let already_initialized = read_meta::<bool>(&conn, META_KEYS_INITIALIZED)
        .map_err(|e| anyhow::anyhow!("read {META_KEYS_INITIALIZED}: {e}"))?
        .unwrap_or(false)
        || conn
            .query_row("SELECT 1 FROM snapshots WHERE id = 1", [], |r| {
                r.get::<_, i64>(0)
            })
            .optional()
            .context("check snapshots table")?
            .is_some();
    if already_initialized {
        write_meta(&conn, META_KEYS_INITIALIZED, &true, ErrorSubject::Store)
            .map_err(|e| anyhow::anyhow!("persist {META_KEYS_INITIALIZED}: {e}"))?;
    }
    let keys_initialized = Arc::new(AtomicBool::new(already_initialized));
    let db = Arc::new(Mutex::new(conn));
    Ok((
        LogStore { db: db.clone() },
        StateMachineStore {
            db,
            registry,
            intent,
            rf,
            state_dir: state_dir.to_path_buf(),
            applied_tx,
            keys_initialized,
        },
    ))
}

/// Persistent Raft log and vote store backed by `raft.db`.
#[derive(Clone)]
pub struct LogStore {
    db: Arc<Mutex<Connection>>,
}

/// Persistent Raft state machine and snapshot store delegating to local SQLite stores.
#[derive(Clone)]
pub struct StateMachineStore {
    db: Arc<Mutex<Connection>>,
    registry: Arc<Registry>,
    intent: Arc<intent::Store>,
    rf: Arc<rf::RfStore>,
    state_dir: PathBuf,
    applied_tx: broadcast::Sender<AppliedEvent>,
    keys_initialized: Arc<AtomicBool>,
}

impl StateMachineStore {
    pub(crate) fn keys_initialized(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.keys_initialized)
    }
}

impl RaftLogReader<TypeConfig> for LogStore {
    async fn try_get_log_entries<RB: RangeBounds<u64> + Clone + Debug + openraft::OptionalSend>(
        &mut self,
        range: RB,
    ) -> std::result::Result<Vec<Entry<TypeConfig>>, StorageError<u64>> {
        let start: u64 = match range.start_bound() {
            Bound::Included(&s) => s,
            Bound::Excluded(&s) => s.saturating_add(1),
            Bound::Unbounded => 0,
        };
        let end: u64 = match range.end_bound() {
            Bound::Included(&e) => e,
            Bound::Excluded(&e) => {
                if e == 0 {
                    return Ok(Vec::new());
                }
                e - 1
            }
            Bound::Unbounded => i64::MAX as u64,
        };
        if start > end {
            return Ok(Vec::new());
        }
        let start_i64 = start.min(i64::MAX as u64) as i64;
        let end_i64 = end.min(i64::MAX as u64) as i64;

        let conn = self.db.lock().expect("raft db mutex poisoned");
        let mut stmt = conn
            .prepare("SELECT payload FROM logs WHERE idx >= ?1 AND idx <= ?2 ORDER BY idx ASC")
            .map_err(|e| io_err(ErrorSubject::Logs, ErrorVerb::Read, e))?;
        let rows = stmt
            .query_map(params![start_i64, end_i64], |r| r.get::<_, String>(0))
            .map_err(|e| io_err(ErrorSubject::Logs, ErrorVerb::Read, e))?;

        let mut entries = Vec::new();
        for row in rows {
            let raw = row.map_err(|e| io_err(ErrorSubject::Logs, ErrorVerb::Read, e))?;
            let entry: Entry<TypeConfig> = serde_json::from_str(&raw)
                .map_err(|e| io_err(ErrorSubject::Logs, ErrorVerb::Read, e))?;
            entries.push(entry);
        }
        Ok(entries)
    }
}

impl RaftLogStorage<TypeConfig> for LogStore {
    type LogReader = LogStore;

    async fn get_log_state(
        &mut self,
    ) -> std::result::Result<LogState<TypeConfig>, StorageError<u64>> {
        let conn = self.db.lock().expect("raft db mutex poisoned");
        let last_purged_log_id: Option<LogId<u64>> = read_meta(&conn, META_LAST_PURGED)?;
        let last_payload: Option<String> = conn
            .query_row(
                "SELECT payload FROM logs ORDER BY idx DESC LIMIT 1",
                [],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| io_err(ErrorSubject::Logs, ErrorVerb::Read, e))?;

        let last_log_id = match last_payload {
            Some(raw) => {
                let entry: Entry<TypeConfig> = serde_json::from_str(&raw)
                    .map_err(|e| io_err(ErrorSubject::Logs, ErrorVerb::Read, e))?;
                Some(entry.log_id)
            }
            None => last_purged_log_id,
        };

        Ok(LogState {
            last_purged_log_id,
            last_log_id,
        })
    }

    async fn get_log_reader(&mut self) -> Self::LogReader {
        self.clone()
    }

    async fn save_vote(&mut self, vote: &Vote<u64>) -> std::result::Result<(), StorageError<u64>> {
        let conn = self.db.lock().expect("raft db mutex poisoned");
        write_meta(&conn, META_VOTE, vote, ErrorSubject::Vote)
    }

    async fn read_vote(&mut self) -> std::result::Result<Option<Vote<u64>>, StorageError<u64>> {
        let conn = self.db.lock().expect("raft db mutex poisoned");
        read_meta(&conn, META_VOTE)
    }

    async fn save_committed(
        &mut self,
        committed: Option<LogId<u64>>,
    ) -> std::result::Result<(), StorageError<u64>> {
        let conn = self.db.lock().expect("raft db mutex poisoned");
        match committed {
            Some(id) => write_meta(&conn, META_COMMITTED, &id, ErrorSubject::Store),
            None => {
                conn.execute("DELETE FROM meta WHERE key = ?1", params![META_COMMITTED])
                    .map_err(|e| io_err(ErrorSubject::Store, ErrorVerb::Delete, e))?;
                Ok(())
            }
        }
    }

    async fn read_committed(
        &mut self,
    ) -> std::result::Result<Option<LogId<u64>>, StorageError<u64>> {
        let conn = self.db.lock().expect("raft db mutex poisoned");
        read_meta(&conn, META_COMMITTED)
    }

    async fn append<I>(
        &mut self,
        entries: I,
        callback: LogFlushed<TypeConfig>,
    ) -> std::result::Result<(), StorageError<u64>>
    where
        I: IntoIterator<Item = Entry<TypeConfig>> + openraft::OptionalSend,
        I::IntoIter: openraft::OptionalSend,
    {
        let res = (|| -> std::result::Result<(), io::Error> {
            let mut conn = self.db.lock().expect("raft db mutex poisoned");
            let tx = conn.transaction().map_err(to_std_io)?;
            for entry in entries {
                let idx = entry.log_id.index.min(i64::MAX as u64) as i64;
                let payload = serde_json::to_string(&entry).map_err(to_std_io)?;
                tx.execute(
                    "INSERT OR REPLACE INTO logs (idx, payload) VALUES (?1, ?2)",
                    params![idx, payload],
                )
                .map_err(to_std_io)?;
            }
            tx.commit().map_err(to_std_io)?;
            Ok(())
        })();

        match res {
            Ok(()) => {
                callback.log_io_completed(Ok(()));
                Ok(())
            }
            Err(e) => {
                let storage_err = StorageError::from_io_error(
                    ErrorSubject::Logs,
                    ErrorVerb::Write,
                    io::Error::new(e.kind(), e.to_string()),
                );
                callback.log_io_completed(Err(e));
                Err(storage_err)
            }
        }
    }

    async fn truncate(&mut self, log_id: LogId<u64>) -> std::result::Result<(), StorageError<u64>> {
        let idx = log_id.index.min(i64::MAX as u64) as i64;
        let conn = self.db.lock().expect("raft db mutex poisoned");
        conn.execute("DELETE FROM logs WHERE idx >= ?1", params![idx])
            .map_err(|e| io_err(ErrorSubject::Logs, ErrorVerb::Delete, e))?;
        Ok(())
    }

    async fn purge(&mut self, log_id: LogId<u64>) -> std::result::Result<(), StorageError<u64>> {
        let idx = log_id.index.min(i64::MAX as u64) as i64;
        let mut conn = self.db.lock().expect("raft db mutex poisoned");
        let tx = conn
            .transaction()
            .map_err(|e| io_err(ErrorSubject::Logs, ErrorVerb::Delete, e))?;
        tx.execute("DELETE FROM logs WHERE idx <= ?1", params![idx])
            .map_err(|e| io_err(ErrorSubject::Logs, ErrorVerb::Delete, e))?;
        let val = serde_json::to_string(&log_id)
            .map_err(|e| io_err(ErrorSubject::Logs, ErrorVerb::Write, e))?;
        tx.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            params![META_LAST_PURGED, val],
        )
        .map_err(|e| io_err(ErrorSubject::Logs, ErrorVerb::Write, e))?;
        tx.commit()
            .map_err(|e| io_err(ErrorSubject::Logs, ErrorVerb::Delete, e))?;
        Ok(())
    }
}

impl RaftSnapshotBuilder<TypeConfig> for StateMachineStore {
    async fn build_snapshot(
        &mut self,
    ) -> std::result::Result<Snapshot<TypeConfig>, StorageError<u64>> {
        let (last_applied, last_membership, seq) = {
            let mut conn = self.db.lock().expect("raft db mutex poisoned");
            let tx = conn
                .transaction()
                .map_err(|e| io_err(ErrorSubject::Snapshot(None), ErrorVerb::Write, e))?;
            let last_applied: Option<LogId<u64>> = read_meta(&tx, META_LAST_APPLIED)?;
            let last_membership: StoredMembership<u64, HeadNodeMeta> =
                read_meta(&tx, META_LAST_MEMBERSHIP)?.unwrap_or_default();
            let prev_seq: u64 = read_meta(&tx, META_SNAPSHOT_SEQ)?.unwrap_or(0);
            let seq = prev_seq + 1;
            write_meta(&tx, META_SNAPSHOT_SEQ, &seq, ErrorSubject::Snapshot(None))?;
            tx.commit()
                .map_err(|e| io_err(ErrorSubject::Snapshot(None), ErrorVerb::Write, e))?;
            (last_applied, last_membership, seq)
        };

        let registry_snap = self
            .registry
            .export_snapshot()
            .map_err(|e| io_err(ErrorSubject::StateMachine, ErrorVerb::Read, e))?;
        let intent_snap = self
            .intent
            .export_snapshot()
            .map_err(|e| io_err(ErrorSubject::StateMachine, ErrorVerb::Read, e))?;
        let rf_plans = self
            .rf
            .export_snapshot()
            .map_err(|e| io_err(ErrorSubject::StateMachine, ErrorVerb::Read, e))?;

        let snap = ClusterSnapshot {
            signing_key_seed: self.registry.signing_key_seed(),
            dpp_csign_pkcs8_hex: self.registry.dpp_csign_pkcs8_hex(),
            ft_key: self.rf.ft_secret(),
            registry: registry_snap,
            intent: intent_snap,
            rf_plans,
        };
        let data = serde_json::to_vec(&snap)
            .map_err(|e| io_err(ErrorSubject::Snapshot(None), ErrorVerb::Write, e))?;

        let snapshot_id = match last_applied {
            Some(id) => format!("{}-{}-{}", id.leader_id.term, id.index, seq),
            None => format!("0-0-{seq}"),
        };
        let meta = SnapshotMeta {
            last_log_id: last_applied,
            last_membership,
            snapshot_id,
        };
        let meta_json = serde_json::to_string(&meta)
            .map_err(|e| io_err(ErrorSubject::Snapshot(None), ErrorVerb::Write, e))?;

        {
            let conn = self.db.lock().expect("raft db mutex poisoned");
            conn.execute(
                "INSERT INTO snapshots (id, meta, data) VALUES (1, ?1, ?2)
                 ON CONFLICT (id) DO UPDATE SET meta = excluded.meta, data = excluded.data",
                params![meta_json, &data],
            )
            .map_err(|e| io_err(ErrorSubject::Snapshot(None), ErrorVerb::Write, e))?;
        }

        Ok(Snapshot {
            meta,
            snapshot: Box::new(Cursor::new(data)),
        })
    }
}

impl RaftStateMachine<TypeConfig> for StateMachineStore {
    type SnapshotBuilder = StateMachineStore;

    async fn applied_state(
        &mut self,
    ) -> std::result::Result<
        (Option<LogId<u64>>, StoredMembership<u64, HeadNodeMeta>),
        StorageError<u64>,
    > {
        let conn = self.db.lock().expect("raft db mutex poisoned");
        let last_applied: Option<LogId<u64>> = read_meta(&conn, META_LAST_APPLIED)?;
        let last_membership: StoredMembership<u64, HeadNodeMeta> =
            read_meta(&conn, META_LAST_MEMBERSHIP)?.unwrap_or_default();
        Ok((last_applied, last_membership))
    }

    async fn apply<I>(
        &mut self,
        entries: I,
    ) -> std::result::Result<Vec<ClusterResponse>, StorageError<u64>>
    where
        I: IntoIterator<Item = Entry<TypeConfig>> + openraft::OptionalSend,
        I::IntoIter: openraft::OptionalSend,
    {
        let mut responses = Vec::new();
        for entry in entries {
            let log_id = entry.log_id;
            let mut new_membership: Option<StoredMembership<u64, HeadNodeMeta>> = None;
            let mut applied_event: Option<AppliedEvent> = None;

            let (resp, did_init_keys) = match entry.payload {
                EntryPayload::Blank => (ClusterResponse::Ok, false),
                EntryPayload::Normal(cmd) => {
                    let initialized = self.keys_initialized.load(Ordering::Acquire);
                    let (resp, did_init_keys) = apply_command(
                        &cmd,
                        &self.registry,
                        &self.intent,
                        &self.rf,
                        &self.state_dir,
                        initialized,
                    );
                    if !matches!(resp, ClusterResponse::Error(_)) {
                        applied_event = applied_event_for(&cmd, &resp);
                    }
                    (resp, did_init_keys)
                }
                EntryPayload::Membership(mem) => {
                    new_membership = Some(StoredMembership::new(Some(log_id), mem));
                    (ClusterResponse::Ok, false)
                }
            };

            let mut conn = self.db.lock().expect("raft db mutex poisoned");
            let tx = conn
                .transaction()
                .map_err(|e| io_err(ErrorSubject::Apply(log_id), ErrorVerb::Write, e))?;
            write_meta(&tx, META_LAST_APPLIED, &log_id, ErrorSubject::Apply(log_id))?;
            if let Some(mem) = &new_membership {
                write_meta(&tx, META_LAST_MEMBERSHIP, mem, ErrorSubject::Apply(log_id))?;
            }
            if did_init_keys {
                write_meta(
                    &tx,
                    META_KEYS_INITIALIZED,
                    &true,
                    ErrorSubject::Apply(log_id),
                )?;
            }
            tx.commit()
                .map_err(|e| io_err(ErrorSubject::Apply(log_id), ErrorVerb::Write, e))?;
            drop(conn);

            if did_init_keys {
                self.keys_initialized.store(true, Ordering::Release);
            }

            if let Some(ev) = applied_event {
                let _ = self.applied_tx.send(ev);
            }

            responses.push(resp);
        }
        Ok(responses)
    }

    async fn get_snapshot_builder(&mut self) -> Self::SnapshotBuilder {
        self.clone()
    }

    async fn begin_receiving_snapshot(
        &mut self,
    ) -> std::result::Result<Box<Cursor<Vec<u8>>>, StorageError<u64>> {
        Ok(Box::new(Cursor::new(Vec::new())))
    }

    async fn install_snapshot(
        &mut self,
        meta: &SnapshotMeta<u64, HeadNodeMeta>,
        snapshot: Box<Cursor<Vec<u8>>>,
    ) -> std::result::Result<(), StorageError<u64>> {
        let data = snapshot.into_inner();
        let snap: ClusterSnapshot = serde_json::from_slice(&data)
            .map_err(|e| io_err(ErrorSubject::Snapshot(None), ErrorVerb::Read, e))?;

        self.registry
            .replace_cluster_keys(
                snap.signing_key_seed,
                &snap.dpp_csign_pkcs8_hex,
                &self.state_dir,
            )
            .map_err(|e| io_err(ErrorSubject::StateMachine, ErrorVerb::Write, e))?;
        self.rf
            .replace_ft_secret(snap.ft_key, &self.state_dir)
            .map_err(|e| io_err(ErrorSubject::StateMachine, ErrorVerb::Write, e))?;
        self.registry
            .import_snapshot(&snap.registry)
            .map_err(|e| io_err(ErrorSubject::StateMachine, ErrorVerb::Write, e))?;
        self.intent
            .import_snapshot(&snap.intent)
            .map_err(|e| io_err(ErrorSubject::StateMachine, ErrorVerb::Write, e))?;
        self.rf
            .import_snapshot(&snap.rf_plans)
            .map_err(|e| io_err(ErrorSubject::StateMachine, ErrorVerb::Write, e))?;

        let meta_json = serde_json::to_string(meta)
            .map_err(|e| io_err(ErrorSubject::Snapshot(None), ErrorVerb::Write, e))?;
        let mut conn = self.db.lock().expect("raft db mutex poisoned");
        let tx = conn
            .transaction()
            .map_err(|e| io_err(ErrorSubject::Snapshot(None), ErrorVerb::Write, e))?;
        tx.execute(
            "INSERT INTO snapshots (id, meta, data) VALUES (1, ?1, ?2)
             ON CONFLICT (id) DO UPDATE SET meta = excluded.meta, data = excluded.data",
            params![meta_json, &data],
        )
        .map_err(|e| io_err(ErrorSubject::Snapshot(None), ErrorVerb::Write, e))?;
        match meta.last_log_id {
            Some(id) => write_meta(&tx, META_LAST_APPLIED, &id, ErrorSubject::StateMachine)?,
            None => {
                tx.execute(
                    "DELETE FROM meta WHERE key = ?1",
                    params![META_LAST_APPLIED],
                )
                .map_err(|e| io_err(ErrorSubject::StateMachine, ErrorVerb::Delete, e))?;
            }
        }
        write_meta(
            &tx,
            META_LAST_MEMBERSHIP,
            &meta.last_membership,
            ErrorSubject::StateMachine,
        )?;
        write_meta(
            &tx,
            META_KEYS_INITIALIZED,
            &true,
            ErrorSubject::StateMachine,
        )?;
        tx.commit()
            .map_err(|e| io_err(ErrorSubject::Snapshot(None), ErrorVerb::Write, e))?;
        self.keys_initialized.store(true, Ordering::Release);
        Ok(())
    }

    async fn get_current_snapshot(
        &mut self,
    ) -> std::result::Result<Option<Snapshot<TypeConfig>>, StorageError<u64>> {
        let conn = self.db.lock().expect("raft db mutex poisoned");
        let row: Option<(String, Vec<u8>)> = conn
            .query_row("SELECT meta, data FROM snapshots WHERE id = 1", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()
            .map_err(|e| io_err(ErrorSubject::Snapshot(None), ErrorVerb::Read, e))?;
        let Some((meta_json, data)) = row else {
            return Ok(None);
        };
        let meta: SnapshotMeta<u64, HeadNodeMeta> = serde_json::from_str(&meta_json)
            .map_err(|e| io_err(ErrorSubject::Snapshot(None), ErrorVerb::Read, e))?;
        Ok(Some(Snapshot {
            meta,
            snapshot: Box::new(Cursor::new(data)),
        }))
    }
}

fn apply_command(
    cmd: &ClusterCommand,
    registry: &Registry,
    intent: &intent::Store,
    rf: &rf::RfStore,
    state_dir: &Path,
    keys_initialized: bool,
) -> (ClusterResponse, bool) {
    match cmd {
        ClusterCommand::InitClusterKeys {
            signing_key_seed,
            dpp_csign_pkcs8_hex,
            ft_key,
            initial_state,
        } => {
            if keys_initialized {
                return (
                    ClusterResponse::Error("cluster keys already initialized".to_string()),
                    false,
                );
            }
            if let Err(e) =
                registry.replace_cluster_keys(*signing_key_seed, dpp_csign_pkcs8_hex, state_dir)
            {
                return (ClusterResponse::Error(e.to_string()), false);
            }
            if let Err(e) = rf.replace_ft_secret(*ft_key, state_dir) {
                return (ClusterResponse::Error(e.to_string()), false);
            }
            if let Some(state) = initial_state {
                if let Err(e) = registry.import_snapshot(&state.registry) {
                    return (ClusterResponse::Error(e.to_string()), false);
                }
                if let Err(e) = intent.import_snapshot(&state.intent) {
                    return (ClusterResponse::Error(e.to_string()), false);
                }
                if let Err(e) = rf.import_snapshot(&state.rf_plans) {
                    return (ClusterResponse::Error(e.to_string()), false);
                }
            }
            (ClusterResponse::Ok, true)
        }
        ClusterCommand::ProposeIntent {
            intent: it,
            author,
            comment,
        } => (
            match intent.propose(it, author, comment) {
                Ok(gen) => ClusterResponse::IntentGen(gen),
                Err(e) => ClusterResponse::Error(e.to_string()),
            },
            false,
        ),
        ClusterCommand::RollbackIntent { target_gen, author } => (
            match intent.rollback(*target_gen, author) {
                Ok(gen) => ClusterResponse::IntentGen(gen),
                Err(e) => ClusterResponse::Error(e.to_string()),
            },
            false,
        ),
        ClusterCommand::ReportPendingWire {
            pubkey,
            reported_by,
            observed_port,
        } => (
            match registry.report_pending(pubkey, reported_by, observed_port) {
                Ok(_) => ClusterResponse::Ok,
                Err(e) => ClusterResponse::Error(e.to_string()),
            },
            false,
        ),
        ClusterCommand::ApproveWire {
            wire_id,
            approved_by,
        } => (
            match registry.approve(wire_id, approved_by) {
                Ok((version, blob)) => ClusterResponse::SignedList { version, blob },
                Err(e) => ClusterResponse::Error(e.to_string()),
            },
            false,
        ),
        ClusterCommand::RevokeWire {
            wire_id,
            revoked_by,
        } => (
            match registry.revoke(wire_id, revoked_by) {
                Ok((version, blob)) => ClusterResponse::SignedList { version, blob },
                Err(e) => ClusterResponse::Error(e.to_string()),
            },
            false,
        ),
        ClusterCommand::RecordRevokedMac { mac, wire_id } => (
            match registry.record_revoked_mac(mac, wire_id) {
                Ok(()) => ClusterResponse::Ok,
                Err(e) => ClusterResponse::Error(e.to_string()),
            },
            false,
        ),
        ClusterCommand::SaveRfPlan { plan } => (
            match rf.save_plan(plan) {
                Ok(version) => ClusterResponse::RfPlanVersion(version),
                Err(e) => ClusterResponse::Error(e.to_string()),
            },
            false,
        ),
        ClusterCommand::AddHead {
            pubkey,
            endpoint,
            added_by,
        } => (
            match registry.add_head(pubkey, endpoint, added_by) {
                Ok((version, blob)) => ClusterResponse::SignedList { version, blob },
                Err(e) => ClusterResponse::Error(e.to_string()),
            },
            false,
        ),
        ClusterCommand::RemoveHead {
            head_id,
            removed_by,
        } => (
            match registry.remove_head(head_id, removed_by) {
                Ok((version, blob)) => ClusterResponse::SignedList { version, blob },
                Err(e) => ClusterResponse::Error(e.to_string()),
            },
            false,
        ),
    }
}

fn applied_event_for(cmd: &ClusterCommand, resp: &ClusterResponse) -> Option<AppliedEvent> {
    match (cmd, resp) {
        (
            ClusterCommand::ProposeIntent { .. } | ClusterCommand::RollbackIntent { .. },
            ClusterResponse::IntentGen(gen),
        ) => Some(AppliedEvent::IntentChanged(*gen)),
        (ClusterCommand::ApproveWire { .. }, ClusterResponse::SignedList { version, .. }) => {
            Some(AppliedEvent::WiresChanged {
                version: *version,
                revoked_wire_id: None,
            })
        }
        (
            ClusterCommand::RevokeWire { wire_id, .. },
            ClusterResponse::SignedList { version, .. },
        ) => Some(AppliedEvent::WiresChanged {
            version: *version,
            revoked_wire_id: Some(wire_id.clone()),
        }),
        (ClusterCommand::RecordRevokedMac { .. }, ClusterResponse::Ok) => {
            Some(AppliedEvent::RevokedMacRecorded)
        }
        (ClusterCommand::SaveRfPlan { .. }, ClusterResponse::RfPlanVersion(version)) => {
            Some(AppliedEvent::RfPlanChanged(*version))
        }
        (
            ClusterCommand::AddHead { .. } | ClusterCommand::RemoveHead { .. },
            ClusterResponse::SignedList { version, .. },
        ) => Some(AppliedEvent::HeadsChanged(*version)),
        _ => None,
    }
}

#[allow(clippy::result_large_err)]
fn read_meta<T: DeserializeOwned>(
    conn: &Connection,
    key: &str,
) -> std::result::Result<Option<T>, StorageError<u64>> {
    let raw: Option<String> = conn
        .query_row("SELECT value FROM meta WHERE key = ?1", params![key], |r| {
            r.get(0)
        })
        .optional()
        .map_err(|e| io_err(ErrorSubject::Store, ErrorVerb::Read, e))?;
    let Some(raw) = raw else {
        return Ok(None);
    };
    let val: T =
        serde_json::from_str(&raw).map_err(|e| io_err(ErrorSubject::Store, ErrorVerb::Read, e))?;
    Ok(Some(val))
}

#[allow(clippy::result_large_err)]
fn write_meta<T: Serialize>(
    conn: &Connection,
    key: &str,
    value: &T,
    subject: ErrorSubject<u64>,
) -> std::result::Result<(), StorageError<u64>> {
    let raw =
        serde_json::to_string(value).map_err(|e| io_err(subject.clone(), ErrorVerb::Write, e))?;
    conn.execute(
        "INSERT INTO meta (key, value) VALUES (?1, ?2)
         ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        params![key, raw],
    )
    .map_err(|e| io_err(subject, ErrorVerb::Write, e))?;
    Ok(())
}

fn io_err(
    subject: ErrorSubject<u64>,
    verb: ErrorVerb,
    err: impl std::fmt::Display,
) -> StorageError<u64> {
    StorageIOError::new(subject, verb, AnyError::error(err.to_string())).into()
}

fn to_std_io(err: impl std::fmt::Display) -> io::Error {
    io::Error::other(err.to_string())
}

fn create_dir_0700(dir: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(dir)?;
    }
    Ok(())
}
