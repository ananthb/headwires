//! Management transport supervisor (design §6.1, §6.2, §6.5).
//!
//! Generates the device's Noise static at first boot, finds its HEADs (seed +
//! DNS-SD), holds one authenticated session per HEAD, and relays each session
//! to the local `ubusd` socket as one client connection.

pub mod identity;
pub mod seed;
pub mod session;
pub mod umdns;

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::thread;
use std::time::Duration;

use anyhow::{bail, Result};
use headwire_proto::signed_list::{verify_heads_bytes, HeadEntry};

use seed::{EndpointAddr, Seed};
use session::{SessionConfig, MAX_HEADS};

const BROWSE_INTERVAL: Duration = Duration::from_secs(60);
const SEED_WAIT_INTERVAL: Duration = Duration::from_secs(5);

#[derive(Debug, Clone)]
pub struct AgentOpts {
    pub state_dir: PathBuf,
    pub seed_path: Option<PathBuf>,
    pub ubus_path: PathBuf,
    pub no_browse: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadsUpdateResult {
    pub updated: bool,
    pub version: u64,
    pub count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadsStatus {
    pub version: u64,
    pub count: usize,
    pub endpoints: Vec<String>,
}

struct HeadsRuntime {
    initialized: bool,
    site8: [u8; 8],
    head_verify: [u8; 32],
    heads_version: u64,
    current_blob: Option<Vec<u8>>,
    pins: Arc<RwLock<Vec<[u8; 32]>>>,
    desired_endpoints: Vec<EndpointAddr>,
    generation: u64,
}

/// Thread-safe handle shared between the ubus control loop (`headwire.device`)
/// and the `agent::run` supervisor thread for live `heads.signed` updates (§7.4).
#[derive(Clone)]
pub struct AgentControl {
    heads_path: PathBuf,
    inner: Arc<(Mutex<HeadsRuntime>, Condvar)>,
}

struct ParsedHeads {
    version: u64,
    pins: Vec<[u8; 32]>,
    endpoints: Vec<EndpointAddr>,
}

fn dedup_endpoints(raw: Vec<EndpointAddr>) -> Vec<EndpointAddr> {
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(raw.len());
    for ep in raw {
        if seen.insert(ep.clone()) {
            out.push(ep);
        }
    }
    out
}

fn dedup_pins(raw: Vec<[u8; 32]>) -> Vec<[u8; 32]> {
    let mut out: Vec<[u8; 32]> = Vec::with_capacity(raw.len());
    for pin in raw {
        if !out.contains(&pin) {
            out.push(pin);
        }
    }
    out
}

fn parse_heads_entries(entries: &[HeadEntry]) -> Result<(Vec<[u8; 32]>, Vec<EndpointAddr>)> {
    if entries.is_empty() {
        bail!("heads.signed contains no HEAD entries");
    }
    if entries.len() > MAX_HEADS {
        bail!(
            "heads.signed has {} entries, exceeds MAX_HEADS ({MAX_HEADS})",
            entries.len()
        );
    }

    let mut pins = Vec::with_capacity(entries.len());
    let mut endpoints = Vec::with_capacity(entries.len());
    for (idx, entry) in entries.iter().enumerate() {
        let ep = seed::parse_endpoint(&entry.endpoint).ok_or_else(|| {
            anyhow::anyhow!(
                "heads.signed entry {idx} has invalid endpoint '{}'",
                entry.endpoint
            )
        })?;
        pins.push(entry.pub_key);
        endpoints.push(ep);
    }

    Ok((dedup_pins(pins), dedup_endpoints(endpoints)))
}

fn verify_and_parse_heads(
    blob: &[u8],
    head_verify: &[u8; 32],
    site8: [u8; 8],
) -> Result<ParsedHeads> {
    let (entries, version) = verify_heads_bytes(blob, head_verify, site8, 0)?;
    if version == 0 {
        bail!("heads.signed version must be > 0");
    }
    let (pins, endpoints) = parse_heads_entries(&entries)?;
    Ok(ParsedHeads {
        version,
        pins,
        endpoints,
    })
}

impl AgentControl {
    pub fn new(heads_path: PathBuf) -> Self {
        Self {
            heads_path,
            inner: Arc::new((
                Mutex::new(HeadsRuntime {
                    initialized: false,
                    site8: [0u8; 8],
                    head_verify: [0u8; 32],
                    heads_version: 0,
                    current_blob: None,
                    pins: Arc::new(RwLock::new(Vec::new())),
                    desired_endpoints: Vec::new(),
                    generation: 0,
                }),
                Condvar::new(),
            )),
        }
    }

    pub fn pins(&self) -> Arc<RwLock<Vec<[u8; 32]>>> {
        Arc::clone(
            &self
                .inner
                .0
                .lock()
                .expect("heads runtime mutex poisoned")
                .pins,
        )
    }

    /// Populate runtime membership from `bootstrap.json`, letting a valid
    /// persisted `heads.signed` supersede `bootstrap.json` endpoints and pins (§7.4).
    pub fn initialize_from_seed(&self, seed: &Seed) {
        let loaded = match fs::read(&self.heads_path) {
            Ok(raw) => match verify_and_parse_heads(&raw, &seed.head_verify, seed.site8) {
                Ok(parsed) => {
                    eprintln!(
                        "headwire: loaded heads.signed version {} ({} endpoints) from {}",
                        parsed.version,
                        parsed.endpoints.len(),
                        self.heads_path.display()
                    );
                    Some((raw, parsed))
                }
                Err(e) => {
                    eprintln!(
                        "headwire: warning: ignoring invalid {}: {e:#}; falling back to bootstrap.json",
                        self.heads_path.display()
                    );
                    None
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => {
                eprintln!(
                    "headwire: warning: could not read {}: {e}; falling back to bootstrap.json",
                    self.heads_path.display()
                );
                None
            }
        };

        let mut rt = self.inner.0.lock().expect("heads runtime mutex poisoned");
        rt.initialized = true;
        rt.site8 = seed.site8;
        rt.head_verify = seed.head_verify;
        match loaded {
            Some((raw, parsed)) => {
                rt.heads_version = parsed.version;
                rt.current_blob = Some(raw);
                *rt.pins.write().expect("pins rwlock poisoned") = parsed.pins;
                rt.desired_endpoints = parsed.endpoints;
            }
            None => {
                rt.heads_version = 0;
                rt.current_blob = None;
                *rt.pins.write().expect("pins rwlock poisoned") = dedup_pins(seed.pins.clone());
                rt.desired_endpoints = dedup_endpoints(seed.endpoints.clone());
            }
        }
        rt.generation = rt.generation.wrapping_add(1);
        self.inner.1.notify_all();
    }

    /// Verify, atomically persist, and apply a new `heads.signed` blob (§7.4).
    pub fn apply_heads_blob(&self, blob: &[u8]) -> Result<HeadsUpdateResult> {
        let mut rt = self.inner.0.lock().expect("heads runtime mutex poisoned");
        if !rt.initialized {
            bail!("bootstrap.json not yet loaded");
        }

        // Authenticate signature and site binding before idempotency or version checks.
        let (entries, version) = verify_heads_bytes(blob, &rt.head_verify, rt.site8, 0)?;
        if version == 0 {
            bail!("heads.signed version must be > 0");
        }

        if rt.current_blob.as_deref() == Some(blob) {
            return Ok(HeadsUpdateResult {
                updated: false,
                version: rt.heads_version,
                count: rt.desired_endpoints.len(),
            });
        }

        if version <= rt.heads_version {
            bail!(
                "heads.signed version {version} is not newer than held version {}",
                rt.heads_version
            );
        }

        let (pins, endpoints) = parse_heads_entries(&entries)?;
        identity::write_atomic(&self.heads_path, blob, 0o644)?;

        let count = endpoints.len();
        rt.heads_version = version;
        rt.current_blob = Some(blob.to_vec());
        *rt.pins.write().expect("pins rwlock poisoned") = pins;
        rt.desired_endpoints = endpoints;
        rt.generation = rt.generation.wrapping_add(1);
        self.inner.1.notify_all();

        Ok(HeadsUpdateResult {
            updated: true,
            version,
            count,
        })
    }

    pub fn status(&self) -> HeadsStatus {
        let rt = self.inner.0.lock().expect("heads runtime mutex poisoned");
        let endpoints: Vec<String> = rt
            .desired_endpoints
            .iter()
            .map(ToString::to_string)
            .collect();
        HeadsStatus {
            version: rt.heads_version,
            count: endpoints.len(),
            endpoints,
        }
    }

    fn snapshot_endpoints(&self) -> (Vec<EndpointAddr>, u64) {
        let rt = self.inner.0.lock().expect("heads runtime mutex poisoned");
        (rt.desired_endpoints.clone(), rt.generation)
    }

    fn wait_for_update(
        &self,
        seen_gen: u64,
        timeout: Option<Duration>,
    ) -> (Vec<EndpointAddr>, u64, bool) {
        let guard = self.inner.0.lock().expect("heads runtime mutex poisoned");
        let guard = match timeout {
            None => self
                .inner
                .1
                .wait_while(guard, |rt| rt.generation == seen_gen)
                .expect("heads runtime mutex poisoned"),
            Some(dur) => {
                self.inner
                    .1
                    .wait_timeout_while(guard, dur, |rt| rt.generation == seen_gen)
                    .expect("heads runtime mutex poisoned")
                    .0
            }
        };
        let changed = guard.generation != seen_gen;
        (guard.desired_endpoints.clone(), guard.generation, changed)
    }

    fn pins_len(&self) -> usize {
        let pins = self.pins();
        let len = pins.read().expect("pins rwlock poisoned").len();
        len
    }
}

/// Verify and persist `heads.signed` directly against `bootstrap.json` when no
/// live agent supervisor is running (`--safety-only` mode).
pub fn apply_heads_blob_offline(
    seed_path: &Path,
    heads_path: &Path,
    blob: &[u8],
) -> Result<HeadsUpdateResult> {
    let seed = seed::load(seed_path)?;
    let ctrl = AgentControl::new(heads_path.to_path_buf());
    ctrl.initialize_from_seed(&seed);
    ctrl.apply_heads_blob(blob)
}

/// Report HEAD membership status directly from disk when no live agent
/// supervisor is running (`--safety-only` mode).
pub fn heads_status_offline(seed_path: &Path, heads_path: &Path) -> HeadsStatus {
    let Ok(seed) = seed::load(seed_path) else {
        return HeadsStatus {
            version: 0,
            count: 0,
            endpoints: Vec::new(),
        };
    };
    let ctrl = AgentControl::new(heads_path.to_path_buf());
    ctrl.initialize_from_seed(&seed);
    ctrl.status()
}

pub(crate) struct ActiveDialer {
    pub(crate) stop: Arc<AtomicBool>,
    pub(crate) discovered: bool,
}

/// Reconcile running dialers against `desired` endpoints without disturbing
/// surviving endpoints (§12 invariant).
pub(crate) fn reconcile_endpoints<F>(
    active: &mut HashMap<EndpointAddr, ActiveDialer>,
    desired: &[EndpointAddr],
    mut spawn: F,
) where
    F: FnMut(EndpointAddr, bool, Arc<AtomicBool>),
{
    let desired_set: HashSet<&EndpointAddr> = desired.iter().collect();

    // Stop endpoints that came from bootstrap/heads.signed and were removed.
    let to_stop: Vec<EndpointAddr> = active
        .iter()
        .filter(|(ep, entry)| !entry.discovered && !desired_set.contains(ep))
        .map(|(ep, _)| ep.clone())
        .collect();
    for ep in to_stop {
        if let Some(entry) = active.remove(&ep) {
            entry.stop.store(true, Ordering::Release);
        }
    }

    for ep in desired {
        if let Some(entry) = active.get_mut(ep) {
            // Preserve the live session untouched; mark it as desired/signed.
            entry.discovered = false;
            continue;
        }
        if active.len() >= MAX_HEADS {
            let evict = active
                .iter()
                .find(|(k, v)| v.discovered && !desired_set.contains(k))
                .map(|(k, _)| k.clone());
            if let Some(evict_ep) = evict {
                if let Some(entry) = active.remove(&evict_ep) {
                    entry.stop.store(true, Ordering::Release);
                }
            }
        }
        if active.len() >= MAX_HEADS {
            eprintln!(
                "headwire: warning: endpoint {} dropped: already dialling {MAX_HEADS}",
                ep.host
            );
            continue;
        }
        let stop = Arc::new(AtomicBool::new(false));
        active.insert(
            ep.clone(),
            ActiveDialer {
                stop: Arc::clone(&stop),
                discovered: false,
            },
        );
        spawn(ep.clone(), false, stop);
    }
}

fn add_discovered_endpoint(
    active: &mut HashMap<EndpointAddr, ActiveDialer>,
    ep: EndpointAddr,
    cfg: &SessionConfig,
) {
    if active.contains_key(&ep) {
        return;
    }
    if active.len() >= MAX_HEADS {
        eprintln!(
            "headwire: warning: endpoint {} dropped: already dialling {MAX_HEADS}",
            ep.host
        );
        return;
    }
    let stop = Arc::new(AtomicBool::new(false));
    active.insert(
        ep.clone(),
        ActiveDialer {
            stop: Arc::clone(&stop),
            discovered: true,
        },
    );
    let _ = session::spawn_endpoint(ep, true, cfg.clone(), stop);
}

/// Run the agent supervisor loop.
///
/// When `allow_missing_seed` is true (unified mode on a fresh unseeded device),
/// an absent `bootstrap.json` is not an error: identity is generated and the
/// agent waits until `bootstrap.json` appears (for example, written by a
/// co-hosted HEAD on first boot) so it connects without requiring a restart.
pub fn run(opts: AgentOpts, allow_missing_seed: bool, control: Option<AgentControl>) -> Result<()> {
    let seed_path = opts
        .seed_path
        .unwrap_or_else(|| opts.state_dir.join("bootstrap.json"));
    let ctrl = control.unwrap_or_else(|| AgentControl::new(opts.state_dir.join("heads.signed")));

    let id = identity::load_or_create(&opts.state_dir)?;

    if allow_missing_seed && !seed_path.exists() {
        eprintln!(
            "headwire: no seed at {}; identity generated, waiting for bootstrap.json",
            seed_path.display()
        );
        while !seed_path.exists() {
            thread::sleep(SEED_WAIT_INTERVAL);
        }
        eprintln!("headwire: detected seed at {}", seed_path.display());
    }

    let seed = seed::load(&seed_path)?;
    ctrl.initialize_from_seed(&seed);

    let up_count = Arc::new(AtomicUsize::new(0));
    let cfg = SessionConfig {
        keypair: id.keypair,
        site_id: seed.site_id.clone(),
        pins: ctrl.pins(),
        ubus_path: opts.ubus_path.clone(),
        up_count: Arc::clone(&up_count),
    };

    let mut active: HashMap<EndpointAddr, ActiveDialer> = HashMap::new();
    let (desired, mut seen_gen) = ctrl.snapshot_endpoints();
    reconcile_endpoints(&mut active, &desired, |ep, discovered, stop| {
        let _ = session::spawn_endpoint(ep, discovered, cfg.clone(), stop);
    });

    if !opts.no_browse {
        for ep in umdns::browse(&opts.ubus_path, &seed.site8) {
            add_discovered_endpoint(&mut active, ep, &cfg);
        }
    }

    if active.is_empty() {
        eprintln!("headwire: warning: no endpoints seeded or discovered yet; will keep browsing");
    }

    loop {
        let timeout = if opts.no_browse {
            None
        } else {
            Some(BROWSE_INTERVAL)
        };
        let (desired, next_gen, changed) = ctrl.wait_for_update(seen_gen, timeout);
        if changed {
            seen_gen = next_gen;
            reconcile_endpoints(&mut active, &desired, |ep, discovered, stop| {
                let _ = session::spawn_endpoint(ep, discovered, cfg.clone(), stop);
            });
            continue;
        }
        if !opts.no_browse && up_count.load(Ordering::Relaxed) < ctrl.pins_len() {
            for ep in umdns::browse(&opts.ubus_path, &seed.site8) {
                add_discovered_endpoint(&mut active, ep, &cfg);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::SigningKey;
    use headwire_proto::id::site_id8;
    use headwire_proto::signed_list::{serialize_heads, sign};
    use std::os::unix::fs::PermissionsExt;

    fn test_signing_key(seed: u8) -> SigningKey {
        SigningKey::from_bytes(&[seed; 32])
    }

    fn make_seed(site_id: &str, head_verify: [u8; 32], pin: [u8; 32], endpoint: &str) -> Seed {
        Seed {
            site_id: site_id.to_string(),
            site8: site_id8(site_id),
            head_verify,
            pins: vec![pin],
            endpoints: vec![seed::parse_endpoint(endpoint).unwrap()],
            mgmt_vlan: None,
        }
    }

    fn sign_heads_list(
        sk: &SigningKey,
        site_id: &str,
        version: u64,
        entries: &[(u8, [u8; 32], &str)],
    ) -> Vec<u8> {
        let list: Vec<HeadEntry> = entries
            .iter()
            .map(|(id, pk, ep)| HeadEntry {
                head_id: [*id; 6],
                pub_key: *pk,
                endpoint: (*ep).to_string(),
            })
            .collect();
        sign(sk, serialize_heads(site_id8(site_id), version, &list))
    }

    #[test]
    fn startup_loads_valid_heads_signed_and_falls_back_on_corrupt() {
        let dir = tempfile::tempdir().unwrap();
        let heads_path = dir.path().join("heads.signed");
        let sk = test_signing_key(0x11);
        let seed = make_seed(
            "site-a",
            sk.verifying_key().to_bytes(),
            [0xaa; 32],
            "10.0.0.1:7788",
        );

        let blob = sign_heads_list(
            &sk,
            "site-a",
            2,
            &[
                (1, [0xbb; 32], "10.0.0.2:7788"),
                (2, [0xcc; 32], "[fd00::3]:7789"),
            ],
        );
        fs::write(&heads_path, &blob).unwrap();

        let ctrl = AgentControl::new(heads_path.clone());
        ctrl.initialize_from_seed(&seed);
        let status = ctrl.status();
        assert_eq!(status.version, 2);
        assert_eq!(status.count, 2);
        assert_eq!(status.endpoints, vec!["10.0.0.2:7788", "[fd00::3]:7789"]);
        assert_eq!(*ctrl.pins().read().unwrap(), vec![[0xbb; 32], [0xcc; 32]]);

        // Corrupt heads.signed falls back cleanly to bootstrap.json.
        let mut corrupt = blob;
        corrupt[0] ^= 0xff;
        fs::write(&heads_path, corrupt).unwrap();

        let ctrl2 = AgentControl::new(heads_path);
        ctrl2.initialize_from_seed(&seed);
        let status2 = ctrl2.status();
        assert_eq!(status2.version, 0);
        assert_eq!(status2.count, 1);
        assert_eq!(status2.endpoints, vec!["10.0.0.1:7788"]);
        assert_eq!(*ctrl2.pins().read().unwrap(), vec![[0xaa; 32]]);
    }

    #[test]
    fn apply_heads_blob_verifies_persists_rejects_bad_and_is_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let heads_path = dir.path().join("heads.signed");
        let sk = test_signing_key(0x22);
        let other_sk = test_signing_key(0x33);
        let seed = make_seed(
            "site-a",
            sk.verifying_key().to_bytes(),
            [0xaa; 32],
            "10.0.0.1:7788",
        );

        let ctrl = AgentControl::new(heads_path.clone());
        ctrl.initialize_from_seed(&seed);

        // Reject version 0, empty list, wrong key, wrong site, > MAX_HEADS, bad endpoint.
        let v0 = sign_heads_list(&sk, "site-a", 0, &[(1, [0xbb; 32], "10.0.0.2:7788")]);
        assert!(ctrl.apply_heads_blob(&v0).is_err());

        let empty = sign_heads_list(&sk, "site-a", 1, &[]);
        assert!(ctrl.apply_heads_blob(&empty).is_err());

        let wrong_key =
            sign_heads_list(&other_sk, "site-a", 1, &[(1, [0xbb; 32], "10.0.0.2:7788")]);
        assert!(ctrl.apply_heads_blob(&wrong_key).is_err());

        let wrong_site = sign_heads_list(&sk, "site-b", 1, &[(1, [0xbb; 32], "10.0.0.2:7788")]);
        assert!(ctrl.apply_heads_blob(&wrong_site).is_err());

        let too_many: Vec<(u8, [u8; 32], &str)> =
            (1..=9).map(|i| (i, [i; 32], "10.0.0.2:7788")).collect();
        let overflow = sign_heads_list(&sk, "site-a", 1, &too_many);
        assert!(ctrl.apply_heads_blob(&overflow).is_err());

        let bad_ep = sign_heads_list(&sk, "site-a", 1, &[(1, [0xbb; 32], "")]);
        assert!(ctrl.apply_heads_blob(&bad_ep).is_err());
        assert!(!heads_path.exists());

        // Accept valid v2.
        let v2 = sign_heads_list(
            &sk,
            "site-a",
            2,
            &[
                (1, [0xbb; 32], "10.0.0.2:7788"),
                (2, [0xcc; 32], "10.0.0.3:7788"),
            ],
        );
        let res = ctrl.apply_heads_blob(&v2).unwrap();
        assert_eq!(
            res,
            HeadsUpdateResult {
                updated: true,
                version: 2,
                count: 2,
            }
        );
        assert_eq!(fs::read(&heads_path).unwrap(), v2);
        let mode = fs::metadata(&heads_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o644);
        assert_eq!(*ctrl.pins().read().unwrap(), vec![[0xbb; 32], [0xcc; 32]]);

        // Tampered v2 must be rejected.
        let mut tampered = v2.clone();
        *tampered.last_mut().unwrap() ^= 0x01;
        assert!(ctrl.apply_heads_blob(&tampered).is_err());

        // Byte-identical v2 is idempotent.
        let idem = ctrl.apply_heads_blob(&v2).unwrap();
        assert_eq!(
            idem,
            HeadsUpdateResult {
                updated: false,
                version: 2,
                count: 2,
            }
        );

        // Rollback to v1 and conflicting v2 are rejected.
        let v1 = sign_heads_list(&sk, "site-a", 1, &[(1, [0xdd; 32], "10.0.0.4:7788")]);
        assert!(ctrl.apply_heads_blob(&v1).is_err());
        let conflict_v2 = sign_heads_list(&sk, "site-a", 2, &[(1, [0xdd; 32], "10.0.0.4:7788")]);
        assert!(ctrl.apply_heads_blob(&conflict_v2).is_err());
        assert_eq!(fs::read(&heads_path).unwrap(), v2);
    }

    #[test]
    fn reconcile_endpoints_preserves_survivors_and_stops_removed() {
        let ep1 = seed::parse_endpoint("10.0.0.1:7788").unwrap();
        let ep2 = seed::parse_endpoint("10.0.0.2:7788").unwrap();
        let ep3 = seed::parse_endpoint("10.0.0.3:7788").unwrap();

        let mut active = HashMap::new();
        let mut spawned = Vec::new();
        let mut stops: HashMap<EndpointAddr, Arc<AtomicBool>> = HashMap::new();

        reconcile_endpoints(
            &mut active,
            std::slice::from_ref(&ep1),
            |ep, _disc, stop| {
                spawned.push(ep.clone());
                stops.insert(ep, stop);
            },
        );
        assert_eq!(spawned, vec![ep1.clone()]);
        let stop1 = Arc::clone(&stops[&ep1]);
        assert!(!stop1.load(Ordering::Relaxed));

        // Adding ep2 must NOT disturb ep1.
        spawned.clear();
        reconcile_endpoints(
            &mut active,
            &[ep1.clone(), ep2.clone()],
            |ep, _disc, stop| {
                spawned.push(ep.clone());
                stops.insert(ep, stop);
            },
        );
        assert_eq!(spawned, vec![ep2.clone()]);
        assert!(!stop1.load(Ordering::Relaxed));
        let stop2 = Arc::clone(&stops[&ep2]);
        assert!(!stop2.load(Ordering::Relaxed));

        // Removing ep1 and adding ep3 must stop ep1 and leave ep2 running untouched.
        spawned.clear();
        reconcile_endpoints(
            &mut active,
            &[ep2.clone(), ep3.clone()],
            |ep, _disc, stop| {
                spawned.push(ep.clone());
                stops.insert(ep, stop);
            },
        );
        assert_eq!(spawned, vec![ep3.clone()]);
        assert!(stop1.load(Ordering::Relaxed));
        assert!(!stop2.load(Ordering::Relaxed));
        assert!(!stops[&ep3].load(Ordering::Relaxed));
        assert!(!active.contains_key(&ep1));
        assert!(active.contains_key(&ep2));
        assert!(active.contains_key(&ep3));
    }
}
