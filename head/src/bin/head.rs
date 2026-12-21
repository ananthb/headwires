//! Command `head` is the Headwires controller (design §7).

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Write};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use clap::{Args, Parser, Subcommand};
use serde::de::DeserializeOwned;
use serde::Serialize;
use tokio::sync::watch;
use tracing_subscriber::EnvFilter;

use head::{asu, controller, gateway, hcl, intent, raft, registry, render, rf, telemetry, upgrade};

#[derive(Parser)]
#[command(name = "head", about = "Headwires controller")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Run the HEAD controller gateway and reconciliation loop (§6, §7)
    Serve(ServeArgs),
    /// Emit bootstrap.json seed for WIRE devices (§3)
    Bootstrap(BootstrapArgs),
    /// Manage WIRE device enrollment (list|pending|approve|revoke|add-pending)
    Registry(RegistryArgs),
    /// Manage site intent generations (propose|current|history|rollback)
    Intent(IntentArgs),
    /// Render one WIRE's config set from an intent file (§7)
    Render(RenderArgs),
    /// Build one image via ASU (§3)
    Build(BuildArgs),
    /// Generate the hardware compatibility list (§2.5)
    Hcl(HclArgs),
    /// Inspect or compute site-wide RF plans (§7.1)
    Rf(RfArgs),
    /// Inspect persisted telemetry snapshots, alerts, and Prometheus metrics (§9)
    Telemetry(TelemetryArgs),
    /// Inspect persisted firmware upgrade runs or compute upgrade waves (§8)
    Upgrade(UpgradeArgs),
}

#[derive(Args)]
struct ServeArgs {
    /// Controller state directory
    #[arg(long)]
    state: PathBuf,
    /// Site ID
    #[arg(long)]
    site: String,
    /// TCP listen address
    #[arg(long, default_value_t = format!(":{}", gateway::MGMT_PORT))]
    listen: String,
    /// Optional local HTTP UI/API listen address (e.g. 127.0.0.1:8080 or :8080)
    #[arg(long)]
    http: Option<String>,
    /// Optional fallback device JSON file (radios)
    #[arg(long)]
    device: Option<PathBuf>,
    /// Disable mDNS service announcement
    #[arg(long = "no-mdns")]
    no_mdns: bool,
    /// Raft node ID (enables multi-HEAD clustering when set)
    #[arg(long = "node-id")]
    node_id: Option<u64>,
    /// TCP listen address for inter-HEAD Raft RPCs
    #[arg(long = "raft-listen", default_value_t = SocketAddr::from(([0, 0, 0, 0], raft::DEFAULT_RAFT_PORT)))]
    raft_listen: SocketAddr,
    /// Advertised host:port for inter-HEAD Raft RPCs (defaults to --raft-listen, using 127.0.0.1 if unspecified)
    #[arg(long = "raft-advertise")]
    raft_advertise: Option<String>,
    /// Advertised host:port for the local HTTP API (defaults to --http)
    #[arg(long = "http-advertise")]
    http_advertise: Option<String>,
    /// Advertised host:port for WIRE management connections (defaults to --listen)
    #[arg(long = "mgmt-advertise")]
    mgmt_advertise: Option<String>,
    /// Initialize a single-node Raft cluster on first boot if Raft state is empty
    #[arg(long = "raft-bootstrap")]
    raft_bootstrap: bool,
}

#[derive(Args)]
struct BootstrapArgs {
    /// Controller state directory
    #[arg(long)]
    state: PathBuf,
    /// Site ID
    #[arg(long)]
    site: String,
    /// HEAD endpoint host:port (repeatable or comma-separated)
    #[arg(long = "endpoint", value_delimiter = ',')]
    endpoints: Vec<String>,
    /// Management VLAN ID
    #[arg(long = "mgmt-vlan", default_value_t = 4094)]
    mgmt_vlan: u16,
}

#[derive(Args)]
struct RegistryArgs {
    /// Controller state directory
    #[arg(long, global = true)]
    state: Option<PathBuf>,
    /// Site ID
    #[arg(long, global = true)]
    site: Option<String>,
    #[command(subcommand)]
    action: RegistryAction,
}

#[derive(Subcommand)]
enum RegistryAction {
    /// List approved WIREs
    List,
    /// List pending WIREs
    Pending,
    /// Approve a pending WIRE
    Approve {
        /// wire_id (12 hex chars)
        #[arg(long)]
        wire: String,
        /// Actor name for audit trail
        #[arg(long, default_value = "operator")]
        by: String,
    },
    /// Revoke an approved WIRE
    Revoke {
        /// wire_id (12 hex chars)
        #[arg(long)]
        wire: String,
        /// Actor name for audit trail
        #[arg(long, default_value = "operator")]
        by: String,
    },
    /// Add a WIRE public key to the pending queue
    AddPending {
        /// WIRE X25519 public key (64 hex chars)
        #[arg(long)]
        pubkey: String,
        /// Actor name for audit trail
        #[arg(long, default_value = "operator")]
        by: String,
    },
}

#[derive(Args)]
struct IntentArgs {
    /// Controller state directory
    #[arg(long, global = true)]
    state: Option<PathBuf>,
    #[command(subcommand)]
    action: IntentAction,
}

#[derive(Subcommand)]
enum IntentAction {
    /// Propose a new intent generation from a JSON file
    Propose {
        /// Intent JSON file
        #[arg(long)]
        file: PathBuf,
        /// Author for audit trail
        #[arg(long, default_value = "operator")]
        author: String,
        /// Comment for audit trail
        #[arg(long, default_value = "")]
        comment: String,
    },
    /// Show the current intent generation
    Current,
    /// Show recent intent generations
    History,
    /// Roll back to a previous generation
    Rollback {
        /// Generation number
        #[arg(long)]
        gen: i64,
        /// Author for audit trail
        #[arg(long, default_value = "operator")]
        author: String,
    },
}

#[derive(Args)]
struct RenderArgs {
    /// Intent JSON file
    #[arg(long)]
    intent: PathBuf,
    /// wire_id to render for
    #[arg(long)]
    wire: String,
    /// Device JSON file (radios)
    #[arg(long)]
    device: PathBuf,
    /// Generation number to stamp
    #[arg(long = "gen", alias = "generation", default_value_t = 0)]
    gen: i64,
    /// Output directory
    #[arg(long)]
    out: PathBuf,
}

#[derive(Args)]
struct BuildArgs {
    /// OpenWrt release to build against
    #[arg(long = "release", alias = "version")]
    release: String,
    /// Target, e.g. ath79/generic
    #[arg(long)]
    target: String,
    /// Device profile
    #[arg(long)]
    profile: String,
    /// Comma-separated package set
    #[arg(long, default_value = "headwire-base")]
    packages: String,
    /// ASU base URL
    #[arg(long)]
    server: String,
    /// Image cache directory
    #[arg(long)]
    cache: PathBuf,
    /// Optional output path to copy the built image to
    #[arg(long)]
    out: Option<PathBuf>,
}

#[derive(Args)]
struct HclArgs {
    /// JSON file listing profiles to attempt
    #[arg(long)]
    profiles: PathBuf,
    /// JSON file of free-RAM measurements (optional)
    #[arg(long = "measurements", alias = "measured")]
    measurements: Option<PathBuf>,
    /// OpenWrt release to build against
    #[arg(long = "release", alias = "version")]
    release: String,
    /// Comma-separated package set
    #[arg(long, default_value = "headwire-base")]
    packages: String,
    /// ASU base URL
    #[arg(long)]
    server: String,
    /// Concurrent build attempts
    #[arg(long = "concurrency", alias = "parallel", default_value_t = 4)]
    concurrency: usize,
    /// Output format: markdown or json
    #[arg(long, default_value = "markdown")]
    format: String,
    /// Optional output file (defaults to stdout)
    #[arg(long)]
    out: Option<PathBuf>,
}

#[derive(Args)]
struct RfArgs {
    /// Controller state directory
    #[arg(long, global = true)]
    state: Option<PathBuf>,
    #[command(subcommand)]
    action: RfAction,
}

#[derive(Subcommand)]
enum RfAction {
    /// Print the latest RF plan and stored telemetry as JSON
    Status,
    /// Run the offline RF planner against the current intent and stored telemetry
    Plan {
        /// Optional device JSON file applied to WIREs in the intent
        #[arg(long)]
        device: Option<PathBuf>,
        /// Ignore hysteresis and switch to the lowest-score channels
        #[arg(long)]
        force: bool,
    },
}

#[derive(Args)]
struct TelemetryArgs {
    /// Controller state directory
    #[arg(long, global = true)]
    state: Option<PathBuf>,
    #[command(subcommand)]
    action: TelemetryAction,
}

#[derive(Subcommand)]
enum TelemetryAction {
    /// Print persisted WIRE snapshots and alerts as JSON
    Status {
        /// Include acknowledged alerts
        #[arg(long)]
        all: bool,
    },
    /// Render persisted telemetry and active alerts in Prometheus 0.0.4 format
    Metrics,
}

#[derive(Args)]
struct UpgradeArgs {
    /// Controller state directory
    #[arg(long, global = true)]
    state: Option<PathBuf>,
    #[command(subcommand)]
    action: UpgradeAction,
}

#[derive(Subcommand)]
enum UpgradeAction {
    /// Print persisted upgrade runs as JSON
    Status {
        /// Specific run_id to display
        #[arg(long = "run-id")]
        run_id: Option<String>,
        /// Maximum runs to return when listing
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// Compute and verify depth-ordered upgrade waves offline
    Plan {
        /// Optional JSON file containing an array of WireNode objects
        #[arg(long)]
        nodes: Option<PathBuf>,
    },
}

#[tokio::main]
async fn main() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(io::stderr)
        .init();

    let cli = Cli::parse();

    let res = match cli.command {
        Commands::Serve(args) => run_serve(args).await,
        Commands::Bootstrap(args) => run_bootstrap(args).await,
        Commands::Registry(args) => run_registry(args),
        Commands::Intent(args) => run_intent(args),
        Commands::Render(args) => run_render(args),
        Commands::Build(args) => run_build(args).await,
        Commands::Hcl(args) => run_hcl(args).await,
        Commands::Rf(args) => run_rf(args),
        Commands::Telemetry(args) => run_telemetry(args),
        Commands::Upgrade(args) => run_upgrade(args),
    };

    if let Err(err) = res {
        eprintln!("head: {err:#}");
        std::process::exit(1);
    }
}

async fn run_serve(args: ServeArgs) -> Result<()> {
    let device = match args.device {
        Some(path) => Some(read_json::<render::Device>(&path)?),
        None => None,
    };

    let cluster = args.node_id.map(|node_id| {
        let raft_listen = args.raft_listen.to_string();
        let raft_advertise = args
            .raft_advertise
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| derive_advertise_addr(&raft_listen));
        let http_advertise = args
            .http_advertise
            .clone()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| args.http.as_deref().map(derive_advertise_addr))
            .unwrap_or_default();
        let mgmt_advertise = args
            .mgmt_advertise
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| derive_advertise_addr(&args.listen));
        raft::ClusterConfig {
            node_id,
            site_id: args.site.clone(),
            state_dir: args.state.clone(),
            raft_listen,
            raft_advertise,
            http_advertise,
            mgmt_advertise,
            head_pubkey: [0u8; 32],
            bootstrap: args.raft_bootstrap,
        }
    });

    let ctrl = std::sync::Arc::new(
        controller::Controller::open(controller::Config {
            state_dir: args.state,
            site_id: args.site,
            device,
            device_for: None,
            disable_discovery: args.no_mdns,
            cluster,
        })
        .await?,
    );

    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let signal_tx = shutdown_tx.clone();
    tokio::spawn(async move {
        wait_for_shutdown_signal().await;
        let _ = signal_tx.send(true);
    });

    let http_task = args.http.map(|http_addr| {
        let http_ctrl = std::sync::Arc::clone(&ctrl);
        let http_rx = shutdown_rx.clone();
        tokio::spawn(async move { head::http::serve(http_ctrl, &http_addr, http_rx).await })
    });

    let res = if let Some(mut http_handle) = http_task {
        let ctrl_serve = std::sync::Arc::clone(&ctrl);
        let listen = args.listen.clone();
        let ctrl_rx = shutdown_rx.clone();
        let mut ctrl_handle = tokio::spawn(async move { ctrl_serve.serve(&listen, ctrl_rx).await });

        tokio::select! {
            ctrl_res = &mut ctrl_handle => {
                let _ = shutdown_tx.send(true);
                let http_res = http_handle.await.unwrap_or_else(|e| Err(anyhow::anyhow!(e)));
                ctrl_res.unwrap_or_else(|e| Err(anyhow::anyhow!(e))).and(http_res)
            }
            http_res = &mut http_handle => {
                let _ = shutdown_tx.send(true);
                let ctrl_res = ctrl_handle.await.unwrap_or_else(|e| Err(anyhow::anyhow!(e)));
                http_res.unwrap_or_else(|e| Err(anyhow::anyhow!(e))).and(ctrl_res)
            }
        }
    } else {
        ctrl.serve(&args.listen, shutdown_rx).await
    };

    ctrl.close();
    res
}

async fn wait_for_shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let mut sigterm = signal(SignalKind::terminate()).expect("install SIGTERM handler");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = sigterm.recv() => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

fn derive_advertise_addr(listen: &str) -> String {
    let trimmed = listen.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed.starts_with(':') {
        return format!("127.0.0.1{trimmed}");
    }
    if let Ok(addr) = trimmed.parse::<SocketAddr>() {
        if addr.ip().is_unspecified() {
            return if addr.is_ipv6() {
                format!("[::1]:{}", addr.port())
            } else {
                format!("127.0.0.1:{}", addr.port())
            };
        }
    }
    trimmed.to_string()
}

async fn run_bootstrap(args: BootstrapArgs) -> Result<()> {
    let ctrl = controller::Controller::open(controller::Config {
        state_dir: args.state,
        site_id: args.site.clone(),
        device: None,
        device_for: None,
        disable_discovery: true,
        cluster: None,
    })
    .await?;

    let endpoints: Vec<String> = args
        .endpoints
        .into_iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();

    let raw = controller::bootstrap_json(
        &args.site,
        &ctrl.static_key.public,
        &ctrl.registry.verify_key(),
        &endpoints,
        args.mgmt_vlan,
    )?;

    io::stdout().write_all(&raw)?;
    Ok(())
}

fn run_registry(args: RegistryArgs) -> Result<()> {
    let state = args
        .state
        .ok_or_else(|| anyhow::anyhow!("--state and --site are required"))?;
    let site = args
        .site
        .ok_or_else(|| anyhow::anyhow!("--state and --site are required"))?;

    let reg = registry::Registry::open(&state, &site)?;

    match args.action {
        RegistryAction::List => {
            let approved = reg.approved_list()?;
            write_json(&approved)
        }
        RegistryAction::Pending => {
            let pending = reg.pending_list()?;
            write_json(&pending)
        }
        RegistryAction::Approve { wire, by } => {
            let (ver, _) = reg.approve(&wire, &by)?;
            println!("approved {wire} (wires.signed v{ver})");
            Ok(())
        }
        RegistryAction::Revoke { wire, by } => {
            let (ver, _) = reg.revoke(&wire, &by)?;
            println!("revoked {wire} (wires.signed v{ver})");
            Ok(())
        }
        RegistryAction::AddPending { pubkey, by } => {
            let pub_bytes = hex::decode(pubkey.trim())
                .map_err(|_| anyhow::anyhow!("--pubkey must be 64 hex characters (32 bytes)"))?;
            if pub_bytes.len() != 32 {
                bail!("--pubkey must be 64 hex characters (32 bytes)");
            }
            match reg.report_pending(&pub_bytes, &by, "cli")? {
                Some(p) => write_json(&p),
                None => {
                    let id = registry::wire_id(&pub_bytes);
                    println!("wire {} is already approved", hex::encode(id));
                    Ok(())
                }
            }
        }
    }
}

fn run_intent(args: IntentArgs) -> Result<()> {
    let state = args
        .state
        .ok_or_else(|| anyhow::anyhow!("--state is required"))?;

    create_dir_0700(&state)?;
    let store = intent::Store::open(&state.join("intent.db"))?;

    match args.action {
        IntentAction::Propose {
            file,
            author,
            comment,
        } => {
            let it: intent::Intent = read_json(&file)?;
            let gen = store.propose(&it, &author, &comment)?;
            println!("generation {gen}");
            Ok(())
        }
        IntentAction::Current => {
            let (it, gen) = store.current()?;
            #[derive(Serialize)]
            struct CurrentOut {
                generation: i64,
                intent: intent::Intent,
            }
            write_json(&CurrentOut {
                generation: gen,
                intent: it,
            })
        }
        IntentAction::History => {
            let hist = store.history(50)?;
            write_json(&hist)
        }
        IntentAction::Rollback { gen, author } => {
            if gen <= 0 {
                bail!("--gen must be positive for rollback");
            }
            let new_gen = store.rollback(gen, &author)?;
            println!("generation {new_gen} (rolled back to {gen})");
            Ok(())
        }
    }
}

fn run_render(args: RenderArgs) -> Result<()> {
    let it: intent::Intent = read_json(&args.intent)?;
    let dev: render::Device = read_json(&args.device)?;

    let Some(w) = it.wire_by_id(&args.wire) else {
        bail!("wire {} is not in the intent", args.wire);
    };

    let files = render::render(&it, w, &dev, args.gen)?;

    for (rel, content) in &files {
        let dst = args.out.join(rel);
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&dst, content)?;
        println!("{}", dst.display());
    }
    Ok(())
}

async fn run_build(args: BuildArgs) -> Result<()> {
    let req = asu::BuildRequest {
        version: args.release,
        target: args.target,
        profile: args.profile,
        packages: split_packages(&args.packages),
    };

    let client = asu::Client::new(args.server);
    let cache = asu::Cache::new(args.cache);
    let path = client.build_cached(&cache, &req).await?;

    if let Some(out) = args.out {
        if let Some(parent) = out.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        fs::copy(&path, &out)
            .with_context(|| format!("copy {} to {}", path.display(), out.display()))?;
        println!("{}", out.display());
    } else {
        println!("{}", path.display());
    }
    Ok(())
}

async fn run_hcl(args: HclArgs) -> Result<()> {
    let list: Vec<hcl::Profile> = read_json(&args.profiles)?;
    let measurements: Vec<hcl::Measurement> = match args.measurements {
        Some(path) => read_json(&path)?,
        None => Vec::new(),
    };

    let mut gen = hcl::Generator::new(
        asu::Client::new(args.server),
        args.release,
        split_packages(&args.packages),
    );
    gen.concurrency = args.concurrency;

    let entries = gen.generate(&list, &measurements).await?;

    let mut out_writer: Box<dyn Write> = match args.out {
        Some(path) => {
            if let Some(parent) = path.parent() {
                if !parent.as_os_str().is_empty() {
                    fs::create_dir_all(parent)?;
                }
            }
            Box::new(File::create(&path)?)
        }
        None => Box::new(io::stdout().lock()),
    };

    if args.format == "json" {
        hcl::write_json(&mut out_writer, &entries)
    } else {
        hcl::write_markdown(&mut out_writer, &entries)
    }
}

fn run_rf(args: RfArgs) -> Result<()> {
    let state = args
        .state
        .ok_or_else(|| anyhow::anyhow!("--state is required"))?;

    create_dir_0700(&state)?;
    let rf_store = rf::RfStore::open(&state)?;

    match args.action {
        RfAction::Status => {
            #[derive(Serialize)]
            struct RfStatusOut {
                plan: Option<rf::RfPlan>,
                telemetry: Vec<rf::WireTelemetry>,
            }
            write_json(&RfStatusOut {
                plan: rf_store.latest_plan()?,
                telemetry: rf_store.all_telemetry()?,
            })
        }
        RfAction::Plan { device, force } => {
            let intent_store = intent::Store::open(&state.join("intent.db"))?;
            let (it, _gen) = intent_store.current()?;
            let dev = device
                .map(|path| read_json::<render::Device>(&path))
                .transpose()?
                .unwrap_or_default();
            let mut devices = BTreeMap::new();
            for w in &it.wires {
                devices.insert(w.wire_id.clone(), dev.clone());
            }
            let all_telemetry = rf_store.all_telemetry()?;
            let prev = rf_store.latest_plan()?;
            let mut new_plan = rf::plan(&it, &devices, &all_telemetry, prev.as_ref(), force);
            let changed = match prev.as_ref() {
                None => true,
                Some(p) => !rf::plan_assignments_equal(p, &new_plan),
            };
            if changed {
                let version = rf_store.save_plan(&new_plan)?;
                new_plan.version = version;
            } else if let Some(existing) = prev {
                new_plan = existing;
            }
            #[derive(Serialize)]
            struct RfPlanOut {
                plan: rf::RfPlan,
                changed: bool,
                telemetry_count: usize,
            }
            write_json(&RfPlanOut {
                plan: new_plan,
                changed,
                telemetry_count: all_telemetry.len(),
            })
        }
    }
}

fn run_telemetry(args: TelemetryArgs) -> Result<()> {
    let state = args
        .state
        .ok_or_else(|| anyhow::anyhow!("--state is required"))?;
    create_dir_0700(&state)?;
    let store = telemetry::TelemetryStore::open(&state)?;

    match args.action {
        TelemetryAction::Status { all } => {
            #[derive(Serialize)]
            struct TelemetryStatusOut {
                snapshots: Vec<telemetry::WireSnapshot>,
                alerts: Vec<telemetry::Alert>,
            }
            write_json(&TelemetryStatusOut {
                snapshots: store.snapshots()?,
                alerts: store.alerts(all, 200)?,
            })
        }
        TelemetryAction::Metrics => {
            let snapshots = store.snapshots()?;
            let alerts = store.alerts(false, 1000)?;
            let body = telemetry::render_prometheus(&snapshots, &alerts);
            io::stdout().write_all(body.as_bytes())?;
            Ok(())
        }
    }
}

fn run_upgrade(args: UpgradeArgs) -> Result<()> {
    let state = args
        .state
        .ok_or_else(|| anyhow::anyhow!("--state is required"))?;
    create_dir_0700(&state)?;

    match args.action {
        UpgradeAction::Status { run_id, limit } => {
            let store = upgrade::UpgradeStore::open(&state)?;
            if let Some(id) = run_id {
                match store.get_run(&id)? {
                    Some(run) => write_json(&run),
                    None => bail!("upgrade run {id} not found"),
                }
            } else {
                #[derive(Serialize)]
                struct UpgradeListOut {
                    runs: Vec<upgrade::UpgradeRun>,
                }
                write_json(&UpgradeListOut {
                    runs: store.list_runs(limit)?,
                })
            }
        }
        UpgradeAction::Plan { nodes } => {
            let node_list: Vec<upgrade::WireNode> = match nodes {
                Some(path) => read_json(&path)?,
                None => {
                    let tel = telemetry::TelemetryStore::open(&state)?;
                    tel.snapshots()?
                        .into_iter()
                        .map(|s| upgrade::WireNode {
                            wire_id: s.wire_id,
                            is_root: s.parent_id.is_none() && s.hop_count.unwrap_or(0) == 0,
                            parent_id: s.parent_id,
                            hop_count: s.hop_count.unwrap_or(0),
                            target: None,
                            profile: None,
                            current_version: s.firmware_version,
                        })
                        .collect()
                }
            };
            let waves = upgrade::compute_waves(&node_list);
            upgrade::verify_wave_order(&waves, &node_list)?;
            #[derive(Serialize)]
            struct UpgradePlanOut {
                nodes: Vec<upgrade::WireNode>,
                waves: Vec<upgrade::UpgradeWave>,
            }
            write_json(&UpgradePlanOut {
                nodes: node_list,
                waves,
            })
        }
    }
}

fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T> {
    let raw = fs::read(path).with_context(|| format!("read {}", path.display()))?;
    serde_json::from_slice(&raw).with_context(|| format!("parse {}", path.display()))
}

fn write_json<T: Serialize>(v: &T) -> Result<()> {
    let mut raw = serde_json::to_vec_pretty(v)?;
    raw.push(b'\n');
    io::stdout().write_all(&raw)?;
    Ok(())
}

fn split_packages(s: &str) -> Vec<String> {
    s.split(',')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(str::to_string)
        .collect()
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

    #[test]
    fn serve_cli_parses_cluster_flags() {
        let cli = Cli::try_parse_from([
            "head",
            "serve",
            "--state",
            "/tmp/s",
            "--site",
            "site1",
            "--listen",
            ":7788",
            "--http",
            "0.0.0.0:8080",
            "--node-id",
            "2",
            "--raft-listen",
            "0.0.0.0:7799",
            "--raft-advertise",
            "10.0.0.2:7799",
            "--http-advertise",
            "10.0.0.2:8080",
            "--mgmt-advertise",
            "10.0.0.2:7788",
            "--raft-bootstrap",
        ])
        .unwrap();

        let Commands::Serve(args) = cli.command else {
            panic!("expected Serve subcommand");
        };
        assert_eq!(args.node_id, Some(2));
        assert_eq!(args.raft_listen.to_string(), "0.0.0.0:7799");
        assert_eq!(args.raft_advertise.as_deref(), Some("10.0.0.2:7799"));
        assert_eq!(args.http_advertise.as_deref(), Some("10.0.0.2:8080"));
        assert_eq!(args.mgmt_advertise.as_deref(), Some("10.0.0.2:7788"));
        assert!(args.raft_bootstrap);
    }

    #[test]
    fn derive_advertise_addr_normalizes_unspecified() {
        assert_eq!(derive_advertise_addr(":7788"), "127.0.0.1:7788");
        assert_eq!(derive_advertise_addr("0.0.0.0:7789"), "127.0.0.1:7789");
        assert_eq!(derive_advertise_addr("[::]:7789"), "[::1]:7789");
        assert_eq!(derive_advertise_addr("10.0.0.1:7789"), "10.0.0.1:7789");
        assert_eq!(derive_advertise_addr(""), "");
    }
}
