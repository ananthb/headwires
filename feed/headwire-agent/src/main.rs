//! `headwire-agent` — the management transport (design §6.1, §6.2, §6.5).
//!
//! Generates the device's Noise static at first boot, finds its HEADs (seed +
//! DNS-SD), holds one authenticated session per HEAD, and relays each session
//! to the local `ubusd` socket as one client connection.

mod identity;
mod seed;
mod session;
mod umdns;

use std::collections::HashSet;
use std::path::PathBuf;
use std::process;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use seed::EndpointAddr;
use session::{SessionConfig, MAX_HEADS};

const BROWSE_INTERVAL: Duration = Duration::from_secs(60);

struct Opts {
    state_dir: PathBuf,
    seed_path: Option<PathBuf>,
    ubus_path: PathBuf,
    no_browse: bool,
}

fn usage() -> ! {
    eprintln!("usage: headwire-agent [-d state_dir] [-b bootstrap.json] [-u ubus_socket] [-B]");
    process::exit(2);
}

fn parse_opts() -> Opts {
    let mut opts = Opts {
        state_dir: PathBuf::from("/etc/headwire"),
        seed_path: None,
        ubus_path: PathBuf::from("/var/run/ubus/ubus.sock"),
        no_browse: false,
    };

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-d" => {
                opts.state_dir = PathBuf::from(args.next().unwrap_or_else(|| usage()));
            }
            "-b" => {
                opts.seed_path = Some(PathBuf::from(args.next().unwrap_or_else(|| usage())));
            }
            "-u" => {
                opts.ubus_path = PathBuf::from(args.next().unwrap_or_else(|| usage()));
            }
            "-B" => {
                opts.no_browse = true;
            }
            s if s.starts_with("-d") && s.len() > 2 => {
                opts.state_dir = PathBuf::from(&s[2..]);
            }
            s if s.starts_with("-b") && s.len() > 2 => {
                opts.seed_path = Some(PathBuf::from(&s[2..]));
            }
            s if s.starts_with("-u") && s.len() > 2 => {
                opts.ubus_path = PathBuf::from(&s[2..]);
            }
            _ => usage(),
        }
    }

    opts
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
            "headwire-agent: warning: endpoint {} dropped: already dialling {MAX_HEADS}",
            ep.host
        );
        return;
    }
    known.insert(ep.clone());
    session::spawn_endpoint(ep, discovered, cfg.clone());
}

fn main() {
    let opts = parse_opts();
    let seed_path = opts
        .seed_path
        .unwrap_or_else(|| opts.state_dir.join("bootstrap.json"));

    let id = match identity::load_or_create(&opts.state_dir) {
        Ok(id) => id,
        Err(e) => {
            eprintln!("headwire-agent: {e:#}");
            process::exit(1);
        }
    };

    let seed = match seed::load(&seed_path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("headwire-agent: {e:#}");
            process::exit(1);
        }
    };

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
        eprintln!("headwire-agent: warning: no endpoints seeded or discovered yet; will keep browsing");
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
