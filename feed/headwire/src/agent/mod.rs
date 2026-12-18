//! Management transport supervisor (design §6.1, §6.2, §6.5).
//!
//! Generates the device's Noise static at first boot, finds its HEADs (seed +
//! DNS-SD), holds one authenticated session per HEAD, and relays each session
//! to the local `ubusd` socket as one client connection.

pub mod identity;
pub mod seed;
pub mod session;
pub mod umdns;

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use anyhow::Result;

use seed::EndpointAddr;
use session::{SessionConfig, MAX_HEADS};

const BROWSE_INTERVAL: Duration = Duration::from_secs(60);

#[derive(Debug, Clone)]
pub struct AgentOpts {
    pub state_dir: PathBuf,
    pub seed_path: Option<PathBuf>,
    pub ubus_path: PathBuf,
    pub no_browse: bool,
}

fn add_endpoint(
    known: &mut HashSet<EndpointAddr>,
    ep: EndpointAddr,
    discovered: bool,
    cfg: &SessionConfig,
) {
    if known.contains(&ep) {
        return;
    }
    if known.len() >= MAX_HEADS {
        eprintln!(
            "headwire: warning: endpoint {} dropped: already dialling {MAX_HEADS}",
            ep.host
        );
        return;
    }
    known.insert(ep.clone());
    session::spawn_endpoint(ep, discovered, cfg.clone());
}

/// Run the agent supervisor loop.
///
/// When `allow_missing_seed` is true (unified mode on a fresh unseeded device),
/// an absent `bootstrap.json` is not an error: identity is still generated and
/// the agent returns cleanly while safety + upgrade continue serving ubus.
pub fn run(opts: AgentOpts, allow_missing_seed: bool) -> Result<()> {
    let seed_path = opts
        .seed_path
        .unwrap_or_else(|| opts.state_dir.join("bootstrap.json"));

    let id = identity::load_or_create(&opts.state_dir)?;

    if allow_missing_seed && !seed_path.exists() {
        eprintln!(
            "headwire: no seed at {}; identity generated, agent idle until seeded",
            seed_path.display()
        );
        return Ok(());
    }

    let seed = seed::load(&seed_path)?;

    let up_count = Arc::new(AtomicUsize::new(0));
    let cfg = SessionConfig {
        keypair: id.keypair,
        site_id: seed.site_id.clone(),
        pins: seed.pins.clone(),
        ubus_path: opts.ubus_path.clone(),
        up_count: Arc::clone(&up_count),
    };

    let mut known: HashSet<EndpointAddr> = HashSet::new();
    for ep in seed.endpoints {
        add_endpoint(&mut known, ep, false, &cfg);
    }

    if !opts.no_browse {
        for ep in umdns::browse(&opts.ubus_path, &seed.site8) {
            add_endpoint(&mut known, ep, true, &cfg);
        }
    }

    if known.is_empty() {
        eprintln!("headwire: warning: no endpoints seeded or discovered yet; will keep browsing");
    }

    if opts.no_browse {
        loop {
            thread::park();
        }
    } else {
        loop {
            thread::sleep(BROWSE_INTERVAL);
            if up_count.load(Ordering::Relaxed) < seed.pins.len() {
                for ep in umdns::browse(&opts.ubus_path, &seed.site8) {
                    add_endpoint(&mut known, ep, true, &cfg);
                }
            }
        }
    }
}
