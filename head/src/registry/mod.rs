//! Package `registry` is the HEAD's key registry (design §5.10, §7): WIRE
//! static keys, adoption approval, and issuance of the signed membership lists.
//!
//! This is not a certificate authority and must not grow into one. It signs
//! two lists — `wires.signed` and `heads.signed` — with a raw Ed25519 key.

mod list;

pub use list::{fingerprint, site_id8, verify_heads, verify_wires, wire_id, HeadEntry, WireEntry};

use std::fs;
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use anyhow::{bail, Context, Result};
use chrono::{SecondsFormat, Utc};
use ed25519_dalek::{SigningKey, VerifyingKey};
use headwire_proto::dpp::{sign_connector, DppKeypair};
use rand::TryRng;
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use serde::{Deserialize, Serialize};

use list::{serialize_heads, serialize_wires, sign};

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Returned by `wires_signed` / `heads_signed` when no list has been issued yet.
#[derive(Debug, thiserror::Error)]
#[error("no list issued yet")]
pub struct NoListError;

/// Pending is a device a neighbour reported: seen, handshaken, unknown (§5.11).
/// It holds until an operator approves or it is aged out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pending {
    pub wire_id: String,
    pub fingerprint: String,
    pub pubkey: String,
    pub first_seen: String,
    pub last_seen: String,
    pub reported_by: String,
    pub observed_port: String,
}

/// Approved is an enrolled device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Approved {
    pub wire_id: String,
    pub pubkey: String,
    pub approved_at: String,
    pub approved_by: String,
}

/// HeadMember is an enrolled HEAD cluster peer (§7.4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeadMember {
    pub head_id: String,
    pub pubkey: String,
    pub endpoint: String,
    pub added_at: String,
}

/// RevokedMacEntry is one revoked device wireless MAC persisted in `revoked_macs`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RevokedMacEntry {
    pub mac: String,
    pub wire_id: String,
    pub revoked_at: String,
}

/// ListSnapshot captures the latest signed list blob and version for one list kind.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListSnapshot {
    pub version: u64,
    pub blob: Vec<u8>,
    pub created_at: String,
}

/// RegistrySnapshot captures the replicated registry tables for Raft snapshots (§7.4).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegistrySnapshot {
    pub approved: Vec<Approved>,
    pub pending: Vec<Pending>,
    pub heads: Vec<HeadMember>,
    pub revoked_macs: Vec<RevokedMacEntry>,
    pub wires_list: Option<ListSnapshot>,
    pub heads_list: Option<ListSnapshot>,
}

/// Registry holds device identities, the DPP configurator signing key, and
/// issues the signed lists.
pub struct Registry {
    db: Mutex<Connection>,
    key: Mutex<SigningKey>,
    dpp_key: Mutex<DppKeypair>,
    site_id: String,
    site8: [u8; 8],
}

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS pending (
	wire_id       TEXT PRIMARY KEY,
	pubkey        BLOB NOT NULL,
	first_seen    TEXT NOT NULL,
	last_seen     TEXT NOT NULL,
	reported_by   TEXT NOT NULL,
	observed_port TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS approved (
	wire_id     TEXT PRIMARY KEY,
	pubkey      BLOB NOT NULL,
	approved_at TEXT NOT NULL,
	approved_by TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS heads (
	head_id  TEXT PRIMARY KEY,
	pubkey   BLOB NOT NULL,
	endpoint TEXT NOT NULL,
	added_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS lists (
	kind       TEXT NOT NULL,
	version    INTEGER NOT NULL,
	blob       BLOB NOT NULL,
	created_at TEXT NOT NULL,
	PRIMARY KEY (kind, version)
);
CREATE TABLE IF NOT EXISTS events (
	id      INTEGER PRIMARY KEY AUTOINCREMENT,
	at      TEXT NOT NULL,
	kind    TEXT NOT NULL,
	subject TEXT NOT NULL,
	actor   TEXT NOT NULL,
	detail  TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS revoked_macs (
	mac        TEXT PRIMARY KEY,
	wire_id    TEXT NOT NULL,
	revoked_at TEXT NOT NULL
);
"#;

impl Registry {
    /// Loads or creates the registry: SQLite at `dir/registry.db`, Ed25519
    /// signing key at `dir/signing.key`, and DPP configurator key at
    /// `dir/dpp_csign.key`.
    pub fn open(dir: &Path, site_id: &str) -> Result<Self> {
        create_dir_0700(dir)?;

        let key = load_or_create_key(&dir.join("signing.key"))?;
        let dpp_key = load_or_create_dpp_key(&dir.join("dpp_csign.key"))?;
        let conn = Connection::open(dir.join("registry.db"))?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA busy_timeout = 5000;
             PRAGMA synchronous = FULL;",
        )?;
        conn.execute_batch(SCHEMA).context("registry schema")?;

        Ok(Self {
            db: Mutex::new(conn),
            key: Mutex::new(key),
            dpp_key: Mutex::new(dpp_key),
            site_id: site_id.to_owned(),
            site8: site_id8(site_id),
        })
    }

    /// Public half of the signing key — `head_verify` in the seed (§3).
    pub fn verify_key(&self) -> VerifyingKey {
        self.key
            .lock()
            .expect("registry signing key mutex poisoned")
            .verifying_key()
    }

    /// Raw 32-byte Ed25519 signing key seed for Raft cluster key sync (§7.4).
    pub fn signing_key_seed(&self) -> [u8; 32] {
        self.key
            .lock()
            .expect("registry signing key mutex poisoned")
            .to_bytes()
    }

    /// Public DPP configurator signing key (`dpp_csign`, SPKI DER hex, §5.10).
    pub fn dpp_csign_hex(&self) -> String {
        self.dpp_key
            .lock()
            .expect("registry dpp key mutex poisoned")
            .public_spki_hex()
    }

    /// Private DPP configurator signing key (PKCS#8 DER hex) for Raft cluster key sync (§7.4).
    pub fn dpp_csign_pkcs8_hex(&self) -> String {
        self.dpp_key
            .lock()
            .expect("registry dpp key mutex poisoned")
            .private_pkcs8_hex()
    }

    /// Atomically persists cluster-shared Ed25519 and DPP configurator keys
    /// (`signing.key`, `dpp_csign.key`, mode `0600`) and updates in-memory copies.
    pub fn replace_cluster_keys(
        &self,
        signing_seed: [u8; 32],
        dpp_pkcs8_hex: &str,
        state_dir: &Path,
    ) -> Result<()> {
        let new_dpp = DppKeypair::from_pkcs8_hex(dpp_pkcs8_hex)
            .context("invalid cluster DPP configurator key")?;
        let new_key = SigningKey::from_bytes(&signing_seed);

        create_dir_0700(state_dir)?;
        write_file_0600_atomic(&state_dir.join("signing.key"), &signing_seed)?;
        write_file_0600_atomic(
            &state_dir.join("dpp_csign.key"),
            new_dpp.private_pkcs8_hex().as_bytes(),
        )?;

        // Hold db lock first to match the lock order in approve/revoke/add_head/remove_head.
        let _conn = self.db.lock().expect("registry mutex poisoned");
        *self
            .key
            .lock()
            .expect("registry signing key mutex poisoned") = new_key;
        *self
            .dpp_key
            .lock()
            .expect("registry dpp key mutex poisoned") = new_dpp;
        Ok(())
    }

    /// Signs a non-expiring DPP connector granting `["ap", "sta"]` membership
    /// in this registry's site for `device_pub_spki_hex` (§5.10).
    pub fn sign_dpp_connector(&self, device_pub_spki_hex: &str) -> Result<String> {
        let dpp_key = self
            .dpp_key
            .lock()
            .expect("registry dpp key mutex poisoned");
        sign_connector(&dpp_key, &self.site_id, device_pub_spki_hex, &["ap", "sta"])
    }

    /// Records a revoked device's wireless MAC for `deny_mac_file` distribution (§5.10).
    pub fn record_revoked_mac(&self, mac: &str, wire_id: &str) -> Result<()> {
        let norm_mac = mac.trim().to_ascii_lowercase();
        if norm_mac.is_empty() {
            bail!("revoked MAC must not be empty");
        }
        let conn = self.db.lock().expect("registry mutex poisoned");
        conn.execute(
            "INSERT INTO revoked_macs (mac, wire_id, revoked_at) VALUES (?1, ?2, ?3)
             ON CONFLICT (mac) DO UPDATE SET wire_id = excluded.wire_id, revoked_at = excluded.revoked_at",
            params![&norm_mac, wire_id.trim(), now()],
        )?;
        Ok(())
    }

    /// Lists all recorded revoked MAC addresses sorted ascending (§5.10).
    pub fn revoked_macs(&self) -> Result<Vec<String>> {
        let conn = self.db.lock().expect("registry mutex poisoned");
        let mut stmt = conn.prepare("SELECT mac FROM revoked_macs ORDER BY mac")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// Records a device a neighbour observed and handshook (§5.11 step 2).
    /// Idempotent per key: re-reports refresh `last_seen`. A `wire_id` already
    /// enrolled under a different key is rejected outright (§3).
    pub fn report_pending(
        &self,
        pubkey: &[u8],
        reported_by: &str,
        observed_port: &str,
    ) -> Result<Option<Pending>> {
        if pubkey.len() != 32 {
            bail!("pubkey is {} bytes, want 32", pubkey.len());
        }

        let id = wire_id(pubkey);
        let id_hex = hex::encode(id);
        let ts = now();

        let conn = self.db.lock().expect("registry mutex poisoned");

        let existing_approved: Option<Vec<u8>> = conn
            .query_row(
                "SELECT pubkey FROM approved WHERE wire_id = ?1",
                params![&id_hex],
                |row| row.get(0),
            )
            .optional()?;

        if let Some(existing) = existing_approved {
            if existing.as_slice() != pubkey {
                record_event(
                    &conn,
                    "collision",
                    &id_hex,
                    reported_by,
                    "wire_id collides with an enrolled key",
                );
                bail!(
                    "wire_id {} is enrolled under a different key; refusing (§3)",
                    id_hex
                );
            }
            // Already approved; a report is stale news, not an error.
            return Ok(None);
        }

        let existing_pending: Option<Vec<u8>> = conn
            .query_row(
                "SELECT pubkey FROM pending WHERE wire_id = ?1",
                params![&id_hex],
                |row| row.get(0),
            )
            .optional()?;

        match existing_pending {
            Some(existing) => {
                if existing.as_slice() != pubkey {
                    record_event(
                        &conn,
                        "collision",
                        &id_hex,
                        reported_by,
                        "wire_id collides with a pending key",
                    );
                    bail!(
                        "wire_id {} is pending under a different key; refusing (§3)",
                        id_hex
                    );
                }
                conn.execute(
                    "UPDATE pending SET last_seen = ?1, reported_by = ?2, observed_port = ?3 WHERE wire_id = ?4",
                    params![&ts, reported_by, observed_port, &id_hex],
                )?;
            }
            None => {
                conn.execute(
                    "INSERT INTO pending (wire_id, pubkey, first_seen, last_seen, reported_by, observed_port) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![&id_hex, pubkey, &ts, &ts, reported_by, observed_port],
                )?;
                record_event(
                    &conn,
                    "reported",
                    &id_hex,
                    reported_by,
                    &format!("port {}", observed_port),
                );
            }
        }

        pending_by_id(&conn, &id_hex)
    }

    /// Enrolls a pending device (§5.11 steps 3-4) and issues `wires.signed` at
    /// the next version.
    pub fn approve(&self, wire_id: &str, approved_by: &str) -> Result<(u64, Vec<u8>)> {
        let mut conn = self.db.lock().expect("registry mutex poisoned");
        let p = match pending_by_id(&conn, wire_id)? {
            Some(p) => p,
            None => bail!("wire {} is not pending", wire_id),
        };
        let pubkey = hex::decode(&p.pubkey)?;

        let tx = conn.transaction()?;
        tx.execute("DELETE FROM pending WHERE wire_id = ?1", params![wire_id])?;
        tx.execute(
            "INSERT INTO approved (wire_id, pubkey, approved_at, approved_by) VALUES (?1, ?2, ?3, ?4)",
            params![wire_id, &pubkey, now(), approved_by],
        )?;

        let (version, blob) = self.issue_wires(&tx)?;
        tx.commit()?;

        record_event(
            &conn,
            "approved",
            wire_id,
            approved_by,
            &format!("wires.signed v{}", version),
        );
        Ok((version, blob))
    }

    /// Removes an enrolled device and issues the next version (§5.10).
    pub fn revoke(&self, wire_id: &str, revoked_by: &str) -> Result<(u64, Vec<u8>)> {
        let mut conn = self.db.lock().expect("registry mutex poisoned");
        let tx = conn.transaction()?;

        let affected = tx.execute("DELETE FROM approved WHERE wire_id = ?1", params![wire_id])?;
        if affected == 0 {
            bail!("wire {} is not enrolled", wire_id);
        }

        let (version, blob) = self.issue_wires(&tx)?;
        tx.commit()?;

        record_event(
            &conn,
            "revoked",
            wire_id,
            revoked_by,
            &format!("wires.signed v{}", version),
        );
        Ok((version, blob))
    }

    /// Returns the current `wires.signed` list for pushing and gossip catch-up.
    pub fn wires_signed(&self) -> Result<(u64, Vec<u8>)> {
        self.latest("wires")
    }

    /// Returns the current cluster membership list `heads.signed` (§7.4).
    pub fn heads_signed(&self) -> Result<(u64, Vec<u8>)> {
        self.latest("heads")
    }

    fn latest(&self, kind: &str) -> Result<(u64, Vec<u8>)> {
        let conn = self.db.lock().expect("registry mutex poisoned");
        let row: Option<(i64, Vec<u8>)> = conn
            .query_row(
                "SELECT version, blob FROM lists WHERE kind = ?1 ORDER BY version DESC LIMIT 1",
                params![kind],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        match row {
            Some((v, blob)) => Ok((v as u64, blob)),
            None => Err(NoListError.into()),
        }
    }

    /// Enrolls a cluster member and issues `heads.signed` (§7.4).
    pub fn add_head(
        &self,
        pubkey: &[u8],
        endpoint: &str,
        added_by: &str,
    ) -> Result<(u64, Vec<u8>)> {
        if pubkey.len() != 32 {
            bail!("pubkey is {} bytes, want 32", pubkey.len());
        }
        let id = wire_id(pubkey);
        let id_hex = hex::encode(id);

        let mut conn = self.db.lock().expect("registry mutex poisoned");
        let tx = conn.transaction()?;

        tx.execute(
            "INSERT INTO heads (head_id, pubkey, endpoint, added_at) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (head_id) DO UPDATE SET endpoint = excluded.endpoint",
            params![&id_hex, pubkey, endpoint, now()],
        )?;

        let (version, blob) = self.issue_heads(&tx)?;
        tx.commit()?;

        record_event(&conn, "head-added", &id_hex, added_by, endpoint);
        Ok((version, blob))
    }

    /// Removes a cluster member and issues the next `heads.signed` (§7.4).
    pub fn remove_head(&self, head_id: &str, removed_by: &str) -> Result<(u64, Vec<u8>)> {
        let mut conn = self.db.lock().expect("registry mutex poisoned");
        let tx = conn.transaction()?;

        let affected = tx.execute("DELETE FROM heads WHERE head_id = ?1", params![head_id])?;
        if affected == 0 {
            bail!("head {} is not enrolled", head_id);
        }

        let (version, blob) = self.issue_heads(&tx)?;
        tx.commit()?;

        record_event(
            &conn,
            "head-removed",
            head_id,
            removed_by,
            &format!("heads.signed v{}", version),
        );
        Ok((version, blob))
    }

    /// Lists all enrolled HEAD cluster members ordered by `added_at, head_id`.
    pub fn heads_list(&self) -> Result<Vec<HeadMember>> {
        let conn = self.db.lock().expect("registry mutex poisoned");
        let mut stmt = conn.prepare(
            "SELECT head_id, pubkey, endpoint, added_at FROM heads ORDER BY added_at, head_id",
        )?;
        let rows = stmt.query_map([], |row| {
            let head_id: String = row.get(0)?;
            let pubkey: Vec<u8> = row.get(1)?;
            let endpoint: String = row.get(2)?;
            let added_at: String = row.get(3)?;
            Ok(HeadMember {
                head_id,
                pubkey: hex::encode(pubkey),
                endpoint,
                added_at,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// Exports all replicated registry tables and latest signed lists (§7.4).
    pub fn export_snapshot(&self) -> Result<RegistrySnapshot> {
        let conn = self.db.lock().expect("registry mutex poisoned");

        let mut pending = Vec::new();
        {
            let mut stmt = conn.prepare(
                "SELECT wire_id, pubkey, first_seen, last_seen, reported_by, observed_port FROM pending ORDER BY wire_id",
            )?;
            let rows = stmt.query_map([], scan_pending)?;
            for r in rows {
                pending.push(r?);
            }
        }

        let mut approved = Vec::new();
        {
            let mut stmt = conn.prepare(
                "SELECT wire_id, pubkey, approved_at, approved_by FROM approved ORDER BY wire_id",
            )?;
            let rows = stmt.query_map([], |row| {
                let wire_id: String = row.get(0)?;
                let pubkey: Vec<u8> = row.get(1)?;
                let approved_at: String = row.get(2)?;
                let approved_by: String = row.get(3)?;
                Ok(Approved {
                    wire_id,
                    pubkey: hex::encode(pubkey),
                    approved_at,
                    approved_by,
                })
            })?;
            for r in rows {
                approved.push(r?);
            }
        }

        let mut heads = Vec::new();
        {
            let mut stmt = conn.prepare(
                "SELECT head_id, pubkey, endpoint, added_at FROM heads ORDER BY head_id",
            )?;
            let rows = stmt.query_map([], |row| {
                let head_id: String = row.get(0)?;
                let pubkey: Vec<u8> = row.get(1)?;
                let endpoint: String = row.get(2)?;
                let added_at: String = row.get(3)?;
                Ok(HeadMember {
                    head_id,
                    pubkey: hex::encode(pubkey),
                    endpoint,
                    added_at,
                })
            })?;
            for r in rows {
                heads.push(r?);
            }
        }

        let mut revoked_macs = Vec::new();
        {
            let mut stmt =
                conn.prepare("SELECT mac, wire_id, revoked_at FROM revoked_macs ORDER BY mac")?;
            let rows = stmt.query_map([], |row| {
                Ok(RevokedMacEntry {
                    mac: row.get(0)?,
                    wire_id: row.get(1)?,
                    revoked_at: row.get(2)?,
                })
            })?;
            for r in rows {
                revoked_macs.push(r?);
            }
        }

        let latest_list = |kind: &str| -> Result<Option<ListSnapshot>> {
            let row: Option<(i64, Vec<u8>, String)> = conn
                .query_row(
                    "SELECT version, blob, created_at FROM lists WHERE kind = ?1 ORDER BY version DESC LIMIT 1",
                    params![kind],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            Ok(row.map(|(v, blob, created_at)| ListSnapshot {
                version: v as u64,
                blob,
                created_at,
            }))
        };

        Ok(RegistrySnapshot {
            approved,
            pending,
            heads,
            revoked_macs,
            wires_list: latest_list("wires")?,
            heads_list: latest_list("heads")?,
        })
    }

    /// Atomically replaces replicated registry tables and latest signed lists from a snapshot (§7.4).
    pub fn import_snapshot(&self, snap: &RegistrySnapshot) -> Result<()> {
        let mut conn = self.db.lock().expect("registry mutex poisoned");
        let tx = conn.transaction()?;

        tx.execute("DELETE FROM pending", [])?;
        tx.execute("DELETE FROM approved", [])?;
        tx.execute("DELETE FROM heads", [])?;
        tx.execute("DELETE FROM revoked_macs", [])?;
        tx.execute("DELETE FROM lists", [])?;

        for p in &snap.pending {
            let pk = decode_pubkey32(&p.pubkey, "pending")?;
            tx.execute(
                "INSERT INTO pending (wire_id, pubkey, first_seen, last_seen, reported_by, observed_port) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![&p.wire_id, &pk, &p.first_seen, &p.last_seen, &p.reported_by, &p.observed_port],
            )?;
        }
        for a in &snap.approved {
            let pk = decode_pubkey32(&a.pubkey, "approved")?;
            tx.execute(
                "INSERT INTO approved (wire_id, pubkey, approved_at, approved_by) VALUES (?1, ?2, ?3, ?4)",
                params![&a.wire_id, &pk, &a.approved_at, &a.approved_by],
            )?;
        }
        for h in &snap.heads {
            let pk = decode_pubkey32(&h.pubkey, "heads")?;
            tx.execute(
                "INSERT INTO heads (head_id, pubkey, endpoint, added_at) VALUES (?1, ?2, ?3, ?4)",
                params![&h.head_id, &pk, &h.endpoint, &h.added_at],
            )?;
        }
        for m in &snap.revoked_macs {
            tx.execute(
                "INSERT INTO revoked_macs (mac, wire_id, revoked_at) VALUES (?1, ?2, ?3)",
                params![&m.mac, &m.wire_id, &m.revoked_at],
            )?;
        }
        if let Some(w) = &snap.wires_list {
            tx.execute(
                "INSERT INTO lists (kind, version, blob, created_at) VALUES ('wires', ?1, ?2, ?3)",
                params![w.version as i64, &w.blob, &w.created_at],
            )?;
        }
        if let Some(h) = &snap.heads_list {
            tx.execute(
                "INSERT INTO lists (kind, version, blob, created_at) VALUES ('heads', ?1, ?2, ?3)",
                params![h.version as i64, &h.blob, &h.created_at],
            )?;
        }

        tx.commit()?;
        Ok(())
    }

    /// Reports whether a static public key belongs to an enrolled WIRE (§6.1).
    pub fn is_approved(&self, pubkey: &[u8]) -> Result<bool> {
        if pubkey.len() != 32 {
            return Ok(false);
        }
        let id = wire_id(pubkey);
        let id_hex = hex::encode(id);
        let conn = self.db.lock().expect("registry mutex poisoned");
        let stored: Option<Vec<u8>> = conn
            .query_row(
                "SELECT pubkey FROM approved WHERE wire_id = ?1",
                params![&id_hex],
                |row| row.get(0),
            )
            .optional()?;
        Ok(stored.as_deref() == Some(pubkey))
    }

    /// Lists all pending devices ordered by `first_seen`.
    pub fn pending_list(&self) -> Result<Vec<Pending>> {
        let conn = self.db.lock().expect("registry mutex poisoned");
        let mut stmt = conn.prepare(
            "SELECT wire_id, pubkey, first_seen, last_seen, reported_by, observed_port FROM pending ORDER BY first_seen",
        )?;
        let rows = stmt.query_map([], scan_pending)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// Lists all enrolled devices ordered by `approved_at`.
    pub fn approved_list(&self) -> Result<Vec<Approved>> {
        let conn = self.db.lock().expect("registry mutex poisoned");
        let mut stmt = conn.prepare(
            "SELECT wire_id, pubkey, approved_at, approved_by FROM approved ORDER BY approved_at",
        )?;
        let rows = stmt.query_map([], |row| {
            let wire_id: String = row.get(0)?;
            let pubkey: Vec<u8> = row.get(1)?;
            let approved_at: String = row.get(2)?;
            let approved_by: String = row.get(3)?;
            Ok(Approved {
                wire_id,
                pubkey: hex::encode(pubkey),
                approved_at,
                approved_by,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    fn issue_wires(&self, tx: &Transaction<'_>) -> Result<(u64, Vec<u8>)> {
        let mut entries = Vec::new();
        {
            let mut stmt = tx.prepare("SELECT wire_id, pubkey FROM approved")?;
            let rows = stmt.query_map([], |row| {
                let id_hex: String = row.get(0)?;
                let pubkey: Vec<u8> = row.get(1)?;
                Ok((id_hex, pubkey))
            })?;
            for r in rows {
                let (id_hex, pubkey) = r?;
                let id = hex::decode(&id_hex)
                    .map_err(|_| anyhow::anyhow!("corrupt registry row for {:?}", id_hex))?;
                if id.len() != 6 || pubkey.len() != 32 {
                    bail!("corrupt registry row for {:?}", id_hex);
                }
                let mut wid = [0u8; 6];
                wid.copy_from_slice(&id);
                let mut pk = [0u8; 32];
                pk.copy_from_slice(&pubkey);
                entries.push(WireEntry {
                    wire_id: wid,
                    flags: 0,
                    pub_key: pk,
                });
            }
        }

        let version: i64 = tx.query_row(
            "SELECT COALESCE(MAX(version), 0) + 1 FROM lists WHERE kind = 'wires'",
            [],
            |row| row.get(0),
        )?;
        let version = version as u64;

        let blob = {
            let key = self
                .key
                .lock()
                .expect("registry signing key mutex poisoned");
            sign(&key, serialize_wires(self.site8, version, &entries))
        };
        tx.execute(
            "INSERT INTO lists (kind, version, blob, created_at) VALUES ('wires', ?1, ?2, ?3)",
            params![version as i64, &blob, now()],
        )?;
        Ok((version, blob))
    }

    fn issue_heads(&self, tx: &Transaction<'_>) -> Result<(u64, Vec<u8>)> {
        let mut entries = Vec::new();
        {
            let mut stmt = tx.prepare("SELECT head_id, pubkey, endpoint FROM heads")?;
            let rows = stmt.query_map([], |row| {
                let id_hex: String = row.get(0)?;
                let pubkey: Vec<u8> = row.get(1)?;
                let endpoint: String = row.get(2)?;
                Ok((id_hex, pubkey, endpoint))
            })?;
            for r in rows {
                let (id_hex, pubkey, endpoint) = r?;
                let id = hex::decode(&id_hex)
                    .map_err(|_| anyhow::anyhow!("corrupt heads row for {:?}", id_hex))?;
                if id.len() != 6 || pubkey.len() != 32 {
                    bail!("corrupt heads row for {:?}", id_hex);
                }
                let mut hid = [0u8; 6];
                hid.copy_from_slice(&id);
                let mut pk = [0u8; 32];
                pk.copy_from_slice(&pubkey);
                entries.push(HeadEntry {
                    head_id: hid,
                    pub_key: pk,
                    endpoint,
                });
            }
        }

        let version: i64 = tx.query_row(
            "SELECT COALESCE(MAX(version), 0) + 1 FROM lists WHERE kind = 'heads'",
            [],
            |row| row.get(0),
        )?;
        let version = version as u64;

        let blob = {
            let key = self
                .key
                .lock()
                .expect("registry signing key mutex poisoned");
            sign(&key, serialize_heads(self.site8, version, &entries))
        };
        tx.execute(
            "INSERT INTO lists (kind, version, blob, created_at) VALUES ('heads', ?1, ?2, ?3)",
            params![version as i64, &blob, now()],
        )?;
        Ok((version, blob))
    }
}

fn scan_pending(row: &rusqlite::Row<'_>) -> rusqlite::Result<Pending> {
    let wire_id: String = row.get(0)?;
    let pubkey: Vec<u8> = row.get(1)?;
    let first_seen: String = row.get(2)?;
    let last_seen: String = row.get(3)?;
    let reported_by: String = row.get(4)?;
    let observed_port: String = row.get(5)?;

    let mut id = [0u8; 6];
    if let Ok(raw) = hex::decode(&wire_id) {
        let n = raw.len().min(6);
        id[..n].copy_from_slice(&raw[..n]);
    }
    Ok(Pending {
        wire_id,
        fingerprint: fingerprint(id),
        pubkey: hex::encode(pubkey),
        first_seen,
        last_seen,
        reported_by,
        observed_port,
    })
}

fn pending_by_id(conn: &Connection, wire_id: &str) -> Result<Option<Pending>> {
    let p = conn
        .query_row(
            "SELECT wire_id, pubkey, first_seen, last_seen, reported_by, observed_port FROM pending WHERE wire_id = ?1",
            params![wire_id],
            scan_pending,
        )
        .optional()?;
    Ok(p)
}

fn record_event(conn: &Connection, kind: &str, subject: &str, actor: &str, detail: &str) {
    let _ = conn.execute(
        "INSERT INTO events (at, kind, subject, actor, detail) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![now(), kind, subject, actor, detail],
    );
}

fn load_or_create_key(path: &Path) -> Result<SigningKey> {
    match fs::read(path) {
        Ok(seed) => {
            if seed.len() != 32 {
                bail!(
                    "{} is {} bytes, want an ed25519 seed",
                    path.display(),
                    seed.len()
                );
            }
            let arr: [u8; 32] = seed.try_into().unwrap();
            Ok(SigningKey::from_bytes(&arr))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let mut seed = [0u8; 32];
            rand::rngs::SysRng
                .try_fill_bytes(&mut seed)
                .expect("OS RNG unavailable");
            write_file_0600(path, &seed)?;
            Ok(SigningKey::from_bytes(&seed))
        }
        Err(e) => Err(e.into()),
    }
}

fn load_or_create_dpp_key(path: &Path) -> Result<DppKeypair> {
    match fs::read_to_string(path) {
        Ok(raw) => DppKeypair::from_pkcs8_hex(&raw)
            .with_context(|| format!("invalid DPP configurator key at {}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let kp = DppKeypair::generate();
            write_file_0600(path, kp.private_pkcs8_hex().as_bytes())?;
            Ok(kp)
        }
        Err(e) => Err(e.into()),
    }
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

fn decode_pubkey32(hex_str: &str, table: &str) -> Result<Vec<u8>> {
    let raw = hex::decode(hex_str).with_context(|| format!("invalid hex pubkey in {table}"))?;
    if raw.len() != 32 {
        bail!("{table} pubkey is {} bytes, want 32", raw.len());
    }
    Ok(raw)
}

fn write_file_0600(path: &Path, data: &[u8]) -> Result<()> {
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(path)?;
    file.write_all(data)?;
    Ok(())
}

fn write_file_0600_atomic(path: &Path, data: &[u8]) -> Result<()> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    create_dir_0700(dir)?;

    let pid = std::process::id();
    let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("key");
    let tmp_path = dir.join(format!(".{name}-{pid}-{seq}"));

    let write_res = (|| -> Result<()> {
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts
            .open(&tmp_path)
            .with_context(|| format!("create temp key {}", tmp_path.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(0o600))?;
        }
        file.write_all(data)?;
        file.sync_all()?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err).with_context(|| format!("rename key to {}", path.display()));
    }
    Ok(())
}

fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn open_temp() -> (TempDir, Registry) {
        let dir = TempDir::new().unwrap();
        let r = Registry::open(dir.path(), "example-site").unwrap();
        (dir, r)
    }

    fn pubkey() -> [u8; 32] {
        let mut k = [0u8; 32];
        rand::rngs::SysRng
            .try_fill_bytes(&mut k)
            .expect("OS RNG unavailable");
        k
    }

    #[test]
    fn test_adoption_flow() {
        let (_dir, r) = open_temp();
        let site = site_id8("example-site");

        let k1 = pubkey();
        let p = r
            .report_pending(&k1, "b0b1b2b3b4b5", "lan3")
            .unwrap()
            .expect("report did not land");
        assert_eq!(p.observed_port, "lan3");
        assert_eq!(
            p.fingerprint.len(),
            14,
            "fingerprint {:?} not in label form",
            p.fingerprint
        );

        // Re-report refreshes, does not duplicate.
        r.report_pending(&k1, "b0b1b2b3b4b5", "lan4").unwrap();
        let pending = r.pending_list().unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].observed_port, "lan4");

        let (v1, blob1) = r.approve(&p.wire_id, "operator").unwrap();

        // Device-side verification: signature, site binding, then parse (§5.10).
        let (entries, ver) = verify_wires(&blob1, &r.verify_key(), site, 0).unwrap();
        assert_eq!(ver, v1);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].pub_key, k1, "approved key not in the list");

        // Second device, then revoke the first: two more versions, final list
        // holds only the second key.
        let k2 = pubkey();
        let p2 = r
            .report_pending(&k2, "b0b1b2b3b4b5", "lan5")
            .unwrap()
            .unwrap();
        let (v2, _) = r.approve(&p2.wire_id, "operator").unwrap();
        let (v3, blob3) = r.revoke(&p.wire_id, "operator").unwrap();
        assert!(
            v1 < v2 && v2 < v3,
            "versions not monotonic: {} {} {}",
            v1,
            v2,
            v3
        );

        let (entries, _) = verify_wires(&blob3, &r.verify_key(), site, v2).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(
            entries[0].pub_key, k2,
            "revoked key still in the list, or survivor missing"
        );
    }

    #[test]
    fn test_verification_refusals() {
        let (_dir, r) = open_temp();
        let site = site_id8("example-site");

        let p = r
            .report_pending(&pubkey(), "b0b1b2b3b4b5", "lan1")
            .unwrap()
            .unwrap();
        let (v1, blob1) = r.approve(&p.wire_id, "op").unwrap();
        let p2 = r
            .report_pending(&pubkey(), "b0b1b2b3b4b5", "lan2")
            .unwrap()
            .unwrap();
        r.approve(&p2.wire_id, "op").unwrap();

        // A consumer holding v2 refuses v1 — rollback prevention.
        assert!(
            verify_wires(&blob1, &r.verify_key(), site, v1 + 1).is_err(),
            "older list accepted by a consumer holding a newer version"
        );

        // A list signed for this site is meaningless at another site.
        assert!(
            verify_wires(&blob1, &r.verify_key(), site_id8("other-site"), 0).is_err(),
            "cross-site replay accepted"
        );

        // Any flipped byte dies at the signature, before parsing.
        let mut tampered = blob1.clone();
        tampered[30] ^= 0x01;
        assert!(
            verify_wires(&tampered, &r.verify_key(), site, 0).is_err(),
            "tampered list accepted"
        );

        // A key that is not the site's verify key proves nothing.
        let other_dir = TempDir::new().unwrap();
        let other = Registry::open(other_dir.path(), "example-site").unwrap();
        assert!(
            verify_wires(&blob1, &other.verify_key(), site, 0).is_err(),
            "list accepted under a foreign verify key"
        );
    }

    #[test]
    fn test_collision_refused() {
        let (_dir, r) = open_temp();

        let k1 = pubkey();
        let p = r
            .report_pending(&k1, "b0b1b2b3b4b5", "lan1")
            .unwrap()
            .unwrap();
        r.approve(&p.wire_id, "op").unwrap();

        // Forge a different key claiming the same wire_id by writing the row
        // directly — the public API derives ids, so the collision has to be
        // simulated at the storage layer.
        let k2 = pubkey();
        {
            let conn = r.db.lock().unwrap();
            conn.execute(
                "UPDATE approved SET pubkey = ?1 WHERE wire_id = ?2",
                params![&k2[..], &p.wire_id],
            )
            .unwrap();
        }
        assert!(
            r.report_pending(&k1, "b0b1b2b3b4b5", "lan1").is_err(),
            "wire_id collision with a different enrolled key was accepted"
        );
    }

    #[test]
    fn test_heads_list() {
        let (_dir, r) = open_temp();
        let site = site_id8("example-site");

        let err = r.heads_signed().unwrap_err();
        assert!(
            err.downcast_ref::<NoListError>().is_some(),
            "empty registry heads_signed = {:?}, want NoListError",
            err
        );

        let hk = pubkey();
        let (v, blob) = r.add_head(&hk, "[fd00::1]:7788", "op").unwrap();

        let (entries, ver) = verify_heads(&blob, &r.verify_key(), site, 0).unwrap();
        assert_eq!(ver, v);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].endpoint, "[fd00::1]:7788");

        // Same head, moved endpoint: an update, not a duplicate.
        let (_, blob2) = r.add_head(&hk, "[fd00::2]:7788", "op").unwrap();
        let (entries, _) = verify_heads(&blob2, &r.verify_key(), site, v).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].endpoint, "[fd00::2]:7788");
    }

    #[test]
    fn test_key_persistence() {
        let dir = TempDir::new().unwrap();
        let r1 = Registry::open(dir.path(), "example-site").unwrap();
        let verify = r1.verify_key();
        let p = r1
            .report_pending(&pubkey(), "b0b1b2b3b4b5", "lan1")
            .unwrap()
            .unwrap();
        let (_, blob) = r1.approve(&p.wire_id, "op").unwrap();
        drop(r1);

        let r2 = Registry::open(dir.path(), "example-site").unwrap();
        assert_eq!(
            r2.verify_key().to_bytes(),
            verify.to_bytes(),
            "signing key changed across restart; every seeded device just lost its trust anchor"
        );
        verify_wires(&blob, &r2.verify_key(), site_id8("example-site"), 0).unwrap();
    }

    #[test]
    fn test_dpp_configurator_key_persistence_connector_and_revoked_macs() {
        let dir = TempDir::new().unwrap();
        let r1 = Registry::open(dir.path(), "example-site").unwrap();
        let csign1 = r1.dpp_csign_hex();
        assert!(!csign1.is_empty());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(dir.path().join("dpp_csign.key"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }

        let dev = DppKeypair::generate();
        let conn = r1.sign_dpp_connector(&dev.public_spki_hex()).unwrap();
        let verified =
            headwire_proto::dpp::verify_connector(&conn, &csign1, "example-site").unwrap();
        assert_eq!(verified.site_id, "example-site");
        assert_eq!(verified.roles, vec!["ap", "sta"]);
        assert_eq!(verified.pub_spki_hex, dev.public_spki_hex());

        r1.record_revoked_mac("AA:BB:CC:DD:EE:02", "010203040502")
            .unwrap();
        r1.record_revoked_mac("aa:bb:cc:dd:ee:01", "010203040501")
            .unwrap();
        r1.record_revoked_mac("aa:bb:cc:dd:ee:02", "010203040502")
            .unwrap();
        drop(r1);

        let r2 = Registry::open(dir.path(), "example-site").unwrap();
        assert_eq!(r2.dpp_csign_hex(), csign1);
        assert_eq!(
            r2.revoked_macs().unwrap(),
            vec![
                "aa:bb:cc:dd:ee:01".to_string(),
                "aa:bb:cc:dd:ee:02".to_string()
            ]
        );
    }

    #[test]
    fn test_heads_remove_replace_keys_and_snapshot_round_trip() {
        let (dir1, r1) = open_temp();
        let (dir2, r2) = open_temp();
        let site = site_id8("example-site");

        let hk1 = pubkey();
        let hk2 = pubkey();
        let h1_id = hex::encode(wire_id(&hk1));
        r1.add_head(&hk1, "10.0.0.1:7788", "op").unwrap();
        r1.add_head(&hk2, "10.0.0.2:7788", "op").unwrap();
        assert_eq!(r1.heads_list().unwrap().len(), 2);

        let (v_rem, rem_blob) = r1.remove_head(&h1_id, "op").unwrap();
        let (heads, ver) = verify_heads(&rem_blob, &r1.verify_key(), site, 0).unwrap();
        assert_eq!(ver, v_rem);
        assert_eq!(heads.len(), 1);
        assert_eq!(heads[0].pub_key, hk2);
        assert!(r1.remove_head(&h1_id, "op").is_err());

        let wk_pending = pubkey();
        let wk_approved = pubkey();
        r1.report_pending(&wk_pending, "peer", "lan1").unwrap();
        let pa = r1
            .report_pending(&wk_approved, "peer", "lan2")
            .unwrap()
            .unwrap();
        r1.approve(&pa.wire_id, "op").unwrap();
        r1.record_revoked_mac("AA:BB:CC:DD:EE:FF", &pa.wire_id)
            .unwrap();

        let seed = r1.signing_key_seed();
        let dpp_hex = r1.dpp_csign_pkcs8_hex();
        let snap = r1.export_snapshot().unwrap();

        r2.replace_cluster_keys(seed, &dpp_hex, dir2.path())
            .unwrap();
        r2.import_snapshot(&snap).unwrap();

        assert_eq!(r2.verify_key().to_bytes(), r1.verify_key().to_bytes());
        assert_eq!(r2.dpp_csign_hex(), r1.dpp_csign_hex());
        assert_eq!(r2.pending_list().unwrap().len(), 1);
        assert!(r2.is_approved(&wk_approved).unwrap());
        assert_eq!(r2.heads_list().unwrap().len(), 1);
        assert_eq!(
            r2.revoked_macs().unwrap(),
            vec!["aa:bb:cc:dd:ee:ff".to_string()]
        );
        assert_eq!(r2.wires_signed().unwrap(), r1.wires_signed().unwrap());
        assert_eq!(r2.heads_signed().unwrap(), r1.heads_signed().unwrap());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for name in ["signing.key", "dpp_csign.key"] {
                let mode = fs::metadata(dir2.path().join(name))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777;
                assert_eq!(mode, 0o600, "{name} mode");
            }
        }

        drop(r2);
        let r2_reopened = Registry::open(dir2.path(), "example-site").unwrap();
        assert_eq!(
            r2_reopened.verify_key().to_bytes(),
            r1.verify_key().to_bytes()
        );
        assert_eq!(r2_reopened.dpp_csign_hex(), r1.dpp_csign_hex());
        let _ = dir1;
    }
}
