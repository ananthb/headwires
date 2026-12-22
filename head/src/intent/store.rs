use std::path::Path;
use std::sync::Mutex;

use anyhow::{bail, Context, Result};
use chrono::{SecondsFormat, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use super::Intent;

/// Returned by `Store::current` when no generations have been proposed yet.
#[derive(Debug, thiserror::Error)]
#[error("intent store is empty")]
pub struct NoGenerationsError;

/// Generation is one audit-trail entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Generation {
    pub gen: i64,
    pub created_at: String,
    pub author: String,
    pub comment: String,
}

/// StoredGeneration captures one complete row of `generations` for Raft snapshots (§7.4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredGeneration {
    pub gen: i64,
    pub created_at: String,
    pub author: String,
    pub comment: String,
    pub intent: String,
}

/// IntentSnapshot captures the full intent store state for Raft snapshots (§7.4).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct IntentSnapshot {
    pub generations: Vec<StoredGeneration>,
    pub current: Option<i64>,
}

/// Store is the generation-numbered intent store: SQLite in WAL mode (§7),
/// append-only.
pub struct Store {
    db: Mutex<Connection>,
}

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS generations (
	gen        INTEGER PRIMARY KEY AUTOINCREMENT,
	created_at TEXT NOT NULL,
	author     TEXT NOT NULL,
	comment    TEXT NOT NULL,
	intent     TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS current (
	id  INTEGER PRIMARY KEY CHECK (id = 1),
	gen INTEGER NOT NULL REFERENCES generations(gen)
);
"#;

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        let conn = Connection::open(path)?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA busy_timeout = 5000;
             PRAGMA foreign_keys = ON;
             PRAGMA synchronous = FULL;",
        )?;
        conn.execute_batch(SCHEMA).context("intent schema")?;
        Ok(Self {
            db: Mutex::new(conn),
        })
    }

    /// Validates an intent and writes it as the new current generation.
    pub fn propose(&self, it: &Intent, author: &str, comment: &str) -> Result<i64> {
        it.validate()?;
        if author.is_empty() {
            bail!("author is required — the audit trail is the point of the store");
        }

        let raw = serde_json::to_string(it)?;
        let ts = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);

        let mut conn = self.db.lock().expect("intent store mutex poisoned");
        let tx = conn.transaction()?;

        tx.execute(
            "INSERT INTO generations (created_at, author, comment, intent) VALUES (?1, ?2, ?3, ?4)",
            params![&ts, author, comment, &raw],
        )?;
        let gen = tx.last_insert_rowid();

        tx.execute(
            "INSERT INTO current (id, gen) VALUES (1, ?1) ON CONFLICT (id) DO UPDATE SET gen = excluded.gen",
            params![gen],
        )?;

        tx.commit()?;
        Ok(gen)
    }

    /// Returns the intent the site is being rendered from.
    pub fn current(&self) -> Result<(Intent, i64)> {
        let conn = self.db.lock().expect("intent store mutex poisoned");
        let gen: Option<i64> = conn
            .query_row("SELECT gen FROM current WHERE id = 1", [], |r| r.get(0))
            .optional()?;
        let Some(gen) = gen else {
            return Err(NoGenerationsError.into());
        };
        let it = get_with_conn(&conn, gen)?;
        Ok((it, gen))
    }

    /// Returns one generation's intent.
    pub fn get(&self, gen: i64) -> Result<Intent> {
        let conn = self.db.lock().expect("intent store mutex poisoned");
        get_with_conn(&conn, gen)
    }

    /// Makes generation `gen`'s content current as a new generation.
    pub fn rollback(&self, gen: i64, author: &str) -> Result<i64> {
        let it = self.get(gen)?;
        self.propose(&it, author, &format!("rollback to generation {}", gen))
    }

    /// Lists generations newest-first.
    pub fn history(&self, limit: usize) -> Result<Vec<Generation>> {
        let limit = if limit == 0 { 50 } else { limit };
        let conn = self.db.lock().expect("intent store mutex poisoned");
        let mut stmt = conn.prepare(
            "SELECT gen, created_at, author, comment FROM generations ORDER BY gen DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit as i64], |row| {
            Ok(Generation {
                gen: row.get(0)?,
                created_at: row.get(1)?,
                author: row.get(2)?,
                comment: row.get(3)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// Exports all generations and the current pointer as a consistent snapshot (§7.4).
    pub fn export_snapshot(&self) -> Result<IntentSnapshot> {
        let conn = self.db.lock().expect("intent store mutex poisoned");
        let mut stmt = conn.prepare(
            "SELECT gen, created_at, author, comment, intent FROM generations ORDER BY gen ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(StoredGeneration {
                gen: row.get(0)?,
                created_at: row.get(1)?,
                author: row.get(2)?,
                comment: row.get(3)?,
                intent: row.get(4)?,
            })
        })?;
        let mut generations = Vec::new();
        for r in rows {
            generations.push(r?);
        }
        let current: Option<i64> = conn
            .query_row("SELECT gen FROM current WHERE id = 1", [], |r| r.get(0))
            .optional()?;
        Ok(IntentSnapshot {
            generations,
            current,
        })
    }

    /// Atomically replaces `generations` and `current` from a Raft snapshot (§7.4).
    pub fn import_snapshot(&self, snap: &IntentSnapshot) -> Result<()> {
        let mut conn = self.db.lock().expect("intent store mutex poisoned");
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM current", [])?;
        tx.execute("DELETE FROM generations", [])?;
        let _ = tx.execute("DELETE FROM sqlite_sequence WHERE name = 'generations'", []);
        let mut max_gen: Option<i64> = None;
        for g in &snap.generations {
            tx.execute(
                "INSERT INTO generations (gen, created_at, author, comment, intent) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![g.gen, &g.created_at, &g.author, &g.comment, &g.intent],
            )?;
            max_gen = Some(max_gen.map_or(g.gen, |m| m.max(g.gen)));
        }
        if let Some(m) = max_gen {
            tx.execute("DELETE FROM sqlite_sequence WHERE name = 'generations'", [])?;
            tx.execute(
                "INSERT INTO sqlite_sequence (name, seq) VALUES ('generations', ?1)",
                params![m],
            )?;
        }
        if let Some(cur) = snap.current {
            tx.execute("INSERT INTO current (id, gen) VALUES (1, ?1)", params![cur])?;
        }
        tx.commit()?;
        Ok(())
    }
}

fn get_with_conn(conn: &Connection, gen: i64) -> Result<Intent> {
    let raw: Option<String> = conn
        .query_row(
            "SELECT intent FROM generations WHERE gen = ?1",
            params![gen],
            |r| r.get(0),
        )
        .optional()?;
    let Some(raw) = raw else {
        bail!("generation {} does not exist", gen);
    };
    let it: Intent =
        serde_json::from_str(&raw).with_context(|| format!("generation {} does not parse", gen))?;
    Ok(it)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use tempfile::TempDir;

    use super::*;
    use crate::intent::{
        DnsConfig, PortProfile, Site, SitePeer, SqmConfig, Ssid, TailscaleConfig, Uplink,
        UplinkKind, Vlan, Wire, Zone,
    };

    fn test_intent() -> Intent {
        let mut ports = BTreeMap::new();
        ports.insert("lan2".to_string(), "office".to_string());
        Intent {
            site: Site {
                site_id: "example-site".to_string(),
                name: "example".to_string(),
                domain: "lan".to_string(),
                country: "DE".to_string(),
                mgmt_vlan: 99,
                meshing: false,
                adoption: String::new(),
                dns: None,
            },
            vlans: vec![
                Vlan {
                    id: 10,
                    name: "office".to_string(),
                    ipv4_subnet: String::new(),
                    no_dhcp: false,
                },
                Vlan {
                    id: 20,
                    name: "guest".to_string(),
                    ipv4_subnet: "10.0.20.0/24".to_string(),
                    no_dhcp: false,
                },
            ],
            zones: vec![
                Zone {
                    name: "office".to_string(),
                    vlans: vec![10],
                    internet: true,
                    ..Default::default()
                },
                Zone {
                    name: "guest".to_string(),
                    vlans: vec![20],
                    internet: true,
                    ..Default::default()
                },
            ],
            ssids: vec![
                Ssid {
                    name: "Example".to_string(),
                    vlan: 10,
                    passphrase: "hunter22222".to_string(),
                    security: "sae-mixed".to_string(),
                    bands: vec![],
                    isolate: false,
                    ..Default::default()
                },
                Ssid {
                    name: "Example Guest".to_string(),
                    vlan: 20,
                    passphrase: "guests4ever".to_string(),
                    security: "psk2".to_string(),
                    bands: vec![],
                    isolate: true,
                    ..Default::default()
                },
            ],
            port_profiles: vec![PortProfile {
                name: "office".to_string(),
                pvid: 10,
                ..Default::default()
            }],
            wires: vec![Wire {
                wire_id: "a1b2c3d4e5f6".to_string(),
                pubkey: "k1".to_string(),
                name: "closet".to_string(),
                wan_port: "eth1".to_string(),
                uplinks: vec![],
                meshing: None,
                ports,
            }],
            tailscale: None,
        }
    }

    #[test]
    fn test_store_round_trip() {
        let dir = TempDir::new().unwrap();
        let s = Store::open(&dir.path().join("intent.db")).unwrap();

        let err = s.current().unwrap_err();
        assert!(
            err.downcast_ref::<NoGenerationsError>().is_some(),
            "empty store current() = {:?}, want NoGenerationsError",
            err
        );

        let gen1 = s.propose(&test_intent(), "op", "initial").unwrap();

        let mut it2 = test_intent();
        it2.ssids[0].passphrase = "changed-pass".to_string();
        let gen2 = s.propose(&it2, "op", "rotate office passphrase").unwrap();
        assert!(
            gen2 > gen1,
            "generations not monotonic: {} then {}",
            gen1,
            gen2
        );

        let (cur, gen) = s.current().unwrap();
        assert_eq!(gen, gen2);
        assert_eq!(cur.ssids[0].passphrase, "changed-pass");

        // Rollback is a new generation, not a pointer rewind.
        let gen3 = s.rollback(gen1, "op").unwrap();
        assert!(gen3 > gen2, "rollback reused a generation number: {}", gen3);
        let (cur, _) = s.current().unwrap();
        assert_eq!(cur.ssids[0].passphrase, "hunter22222");

        let hist = s.history(10).unwrap();
        assert_eq!(hist.len(), 3);
        assert!(
            hist[0].comment.contains("rollback to generation"),
            "rollback not on the audit trail: {:?}",
            hist[0].comment
        );
    }

    #[test]
    fn test_propose_refuses_invalid() {
        let dir = TempDir::new().unwrap();
        let s = Store::open(&dir.path().join("intent.db")).unwrap();

        let mut bad = test_intent();
        bad.ssids[0].vlan = 999; // dangling reference
        assert!(
            s.propose(&bad, "op", "broken").is_err(),
            "store accepted an intent with a dangling vlan reference"
        );

        // The failed propose must not have become a generation.
        let err = s.current().unwrap_err();
        assert!(
            err.downcast_ref::<NoGenerationsError>().is_some(),
            "failed propose left state behind: {:?}",
            err
        );
    }

    #[test]
    fn test_validate_catches() {
        type Mutator = Box<dyn Fn(&mut Intent)>;
        let cases: Vec<(&str, Mutator)> = vec![
            (
                "mgmt vlan collision",
                Box::new(|it| it.vlans[0].id = it.site.mgmt_vlan),
            ),
            (
                "vlan in two zones",
                Box::new(|it| it.zones[1].vlans = vec![10]),
            ),
            (
                "short passphrase",
                Box::new(|it| it.ssids[0].passphrase = "short".to_string()),
            ),
            (
                "bad security",
                Box::new(|it| it.ssids[0].security = "wep".to_string()),
            ),
            (
                "profile pvid missing",
                Box::new(|it| it.port_profiles[0].pvid = 30),
            ),
            (
                "port profile dangling",
                Box::new(|it| {
                    it.wires[0]
                        .ports
                        .insert("lan2".to_string(), "nope".to_string());
                }),
            ),
            (
                "profile on wan port",
                Box::new(|it| {
                    it.wires[0]
                        .ports
                        .insert("eth1".to_string(), "office".to_string());
                }),
            ),
            (
                "host bits in subnet",
                Box::new(|it| it.vlans[0].ipv4_subnet = "10.0.10.1/24".to_string()),
            ),
            (
                "lowercase country",
                Box::new(|it| it.site.country = "de".to_string()),
            ),
        ];

        for (name, break_fn) in cases {
            let mut it = test_intent();
            break_fn(&mut it);
            assert!(it.validate().is_err(), "{}: accepted", name);
        }
    }

    #[test]
    fn test_validate_uplinks_tailscale_dns() {
        let base_uplink = || Uplink {
            name: "wan".to_string(),
            kind: UplinkKind::Ethernet,
            device: "eth0".to_string(),
            ..Default::default()
        };

        type Mutator = Box<dyn Fn(&mut Intent)>;
        let cases: Vec<(&str, Mutator)> = vec![
            (
                "both wan_port and uplinks",
                Box::new(move |it| {
                    it.wires[0].uplinks.push(base_uplink());
                }),
            ),
            (
                "duplicate uplink name",
                Box::new(move |it| {
                    it.wires[0].wan_port.clear();
                    it.wires[0].uplinks = vec![
                        base_uplink(),
                        Uplink {
                            name: "wan".to_string(),
                            kind: UplinkKind::Ethernet,
                            device: "eth2".to_string(),
                            ..Default::default()
                        },
                    ];
                }),
            ),
            (
                "reserved uplink name",
                Box::new(|it| {
                    it.wires[0].wan_port.clear();
                    it.wires[0].uplinks = vec![Uplink {
                        name: "tailscale".to_string(),
                        kind: UplinkKind::Ethernet,
                        device: "eth0".to_string(),
                        ..Default::default()
                    }];
                }),
            ),
            (
                "zero uplink metric",
                Box::new(|it| {
                    it.wires[0].wan_port.clear();
                    it.wires[0].uplinks = vec![Uplink {
                        name: "wan".to_string(),
                        kind: UplinkKind::Ethernet,
                        device: "eth0".to_string(),
                        metric: Some(0),
                        ..Default::default()
                    }];
                }),
            ),
            (
                "uplink port profile collision",
                Box::new(|it| {
                    it.wires[0].wan_port.clear();
                    it.wires[0].uplinks = vec![Uplink {
                        name: "wan".to_string(),
                        kind: UplinkKind::Ethernet,
                        device: "lan2".to_string(),
                        ..Default::default()
                    }];
                }),
            ),
            (
                "pppoe missing password",
                Box::new(|it| {
                    it.wires[0].wan_port.clear();
                    it.wires[0].uplinks = vec![Uplink {
                        name: "wan".to_string(),
                        kind: UplinkKind::Pppoe,
                        device: "eth0".to_string(),
                        username: "user@isp".to_string(),
                        ..Default::default()
                    }];
                }),
            ),
            (
                "wifi_sta invalid band",
                Box::new(|it| {
                    it.wires[0].wan_port.clear();
                    it.wires[0].uplinks = vec![Uplink {
                        name: "wwan".to_string(),
                        kind: UplinkKind::WifiSta,
                        device: "eth0".to_string(),
                        ssid: "upstream-wifi".to_string(),
                        passphrase: "password123".to_string(),
                        security: "sae-mixed".to_string(),
                        ..Default::default()
                    }];
                }),
            ),
            (
                "wifi_sta short passphrase",
                Box::new(|it| {
                    it.wires[0].wan_port.clear();
                    it.wires[0].uplinks = vec![Uplink {
                        name: "wwan".to_string(),
                        kind: UplinkKind::WifiSta,
                        device: "5g".to_string(),
                        ssid: "upstream-wifi".to_string(),
                        passphrase: "short".to_string(),
                        security: "psk2".to_string(),
                        ..Default::default()
                    }];
                }),
            ),
            (
                "cellular non-sysfs device",
                Box::new(|it| {
                    it.wires[0].wan_port.clear();
                    it.wires[0].uplinks = vec![Uplink {
                        name: "usbwan".to_string(),
                        kind: UplinkKind::Cellular,
                        device: "wwan0".to_string(),
                        ..Default::default()
                    }];
                }),
            ),
            (
                "sqm zero bandwidth",
                Box::new(|it| {
                    it.wires[0].wan_port.clear();
                    it.wires[0].uplinks = vec![Uplink {
                        name: "wan".to_string(),
                        kind: UplinkKind::Ethernet,
                        device: "eth0".to_string(),
                        sqm: Some(SqmConfig {
                            download_kbps: 0,
                            upload_kbps: 10000,
                            overhead: None,
                            interface: None,
                        }),
                        ..Default::default()
                    }];
                }),
            ),
            (
                "tailscale invalid tailnet_domain",
                Box::new(|it| {
                    it.tailscale = Some(TailscaleConfig {
                        tailnet_domain: "not a domain!".to_string(),
                        ..Default::default()
                    });
                }),
            ),
            (
                "tailscale duplicate peer",
                Box::new(|it| {
                    it.tailscale = Some(TailscaleConfig {
                        peers: vec![
                            SitePeer {
                                name: "home".to_string(),
                                ..Default::default()
                            },
                            SitePeer {
                                name: "home".to_string(),
                                ..Default::default()
                            },
                        ],
                        ..Default::default()
                    });
                }),
            ),
            (
                "tailscale peer invalid ipv4 cidr",
                Box::new(|it| {
                    it.tailscale = Some(TailscaleConfig {
                        peers: vec![SitePeer {
                            name: "home".to_string(),
                            ipv4_cidrs: vec!["10.1.0.1/24".to_string()],
                            ..Default::default()
                        }],
                        ..Default::default()
                    });
                }),
            ),
            (
                "tailscale peer invalid ipv6 cidr",
                Box::new(|it| {
                    it.tailscale = Some(TailscaleConfig {
                        peers: vec![SitePeer {
                            name: "home".to_string(),
                            ipv6_cidrs: vec!["fd00::1/48".to_string()],
                            ..Default::default()
                        }],
                        ..Default::default()
                    });
                }),
            ),
            (
                "tailscale peer unknown allowed_zone",
                Box::new(|it| {
                    it.tailscale = Some(TailscaleConfig {
                        peers: vec![SitePeer {
                            name: "home".to_string(),
                            allowed_zones: vec!["nonexistent".to_string()],
                            ..Default::default()
                        }],
                        ..Default::default()
                    });
                }),
            ),
            (
                "tailscale peer dns_domains without servers",
                Box::new(|it| {
                    it.tailscale = Some(TailscaleConfig {
                        peers: vec![SitePeer {
                            name: "home".to_string(),
                            dns_domains: vec!["home".to_string()],
                            ..Default::default()
                        }],
                        ..Default::default()
                    });
                }),
            ),
            (
                "dns non-https upstream",
                Box::new(|it| {
                    it.site.dns = Some(DnsConfig {
                        doh_upstreams: vec!["http://1.1.1.1/dns-query".to_string()],
                        force_intercept: false,
                    });
                }),
            ),
            (
                "dns force_intercept without upstreams",
                Box::new(|it| {
                    it.site.dns = Some(DnsConfig {
                        doh_upstreams: vec![],
                        force_intercept: true,
                    });
                }),
            ),
        ];

        for (name, break_fn) in cases {
            let mut it = test_intent();
            break_fn(&mut it);
            assert!(it.validate().is_err(), "{}: accepted", name);
        }
    }

    #[test]
    fn test_legacy_json_round_trip() {
        let legacy = r#"{
            "site": {
                "site_id": "legacy-site",
                "name": "legacy",
                "domain": "lan",
                "country": "US",
                "mgmt_vlan": 99
            },
            "wires": [{
                "wire_id": "a1b2c3d4e5f6",
                "pubkey": "k1",
                "wan_port": "eth0"
            }]
        }"#;
        let it: Intent = serde_json::from_str(legacy).unwrap();
        it.validate().unwrap();
        assert!(it.site.dns.is_none());
        assert!(it.tailscale.is_none());
        assert!(it.wires[0].uplinks.is_empty());
    }

    #[test]
    fn test_snapshot_round_trip_preserves_monotonic_gens() {
        let dir1 = TempDir::new().unwrap();
        let dir2 = TempDir::new().unwrap();
        let s1 = Store::open(&dir1.path().join("intent.db")).unwrap();
        let s2 = Store::open(&dir2.path().join("intent.db")).unwrap();

        let g1 = s1.propose(&test_intent(), "op", "first").unwrap();
        let mut it2 = test_intent();
        it2.site.domain = "second".to_string();
        let g2 = s1.propose(&it2, "op", "second").unwrap();
        assert_eq!((g1, g2), (1, 2));

        let snap = s1.export_snapshot().unwrap();
        s2.import_snapshot(&snap).unwrap();

        let (cur, g) = s2.current().unwrap();
        assert_eq!(g, 2);
        assert_eq!(cur.site.domain, "second");
        assert_eq!(s2.history(10).unwrap().len(), 2);

        let g3 = s2.propose(&test_intent(), "op", "third").unwrap();
        assert_eq!(g3, 3);
    }
}
