//! Command `interop` is the Rust end of the C↔Rust transport interop test
//! (`test/interop/run.sh`). It stands up a real gateway with a real registry,
//! generates and enrolls a client identity, and echoes data frames — the C
//! dialler passing against it is the proof that the two Noise implementations
//! agree (§6.1).
//!
//! Test harness only. It generates the client's private key, which production
//! never does anywhere (§3) — the whole point of the harness is that both
//! sides derive the same public key from it.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use rand::TryRng;
use serde_json::{json, Map};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, UnixListener, UnixStream};
use tokio::sync::watch;

use head::{gateway, registry, ubus};

#[derive(Default)]
struct Opts {
    env_out: String,
    site: String,
    write_key: String,
    ubus_sock: String,
    status_out: String,
    ubus_call: String,
    ubus_direct: String,
}

/// Parses Go-style flags (accepting both `-flag` and `--flag`, with either
/// `-flag value` or `-flag=value`).
fn parse_opts() -> Result<Opts> {
    let mut opts = Opts {
        site: "example-site".to_string(),
        ..Default::default()
    };

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let trimmed = arg
            .strip_prefix("--")
            .or_else(|| arg.strip_prefix('-'))
            .ok_or_else(|| anyhow::anyhow!("unexpected positional argument: {arg}"))?;

        let (name, val) = match trimmed.split_once('=') {
            Some((k, v)) => (k, v.to_string()),
            None => {
                let v = args
                    .next()
                    .ok_or_else(|| anyhow::anyhow!("flag -{trimmed} requires a value"))?;
                (trimmed, v)
            }
        };

        match name {
            "env-out" => opts.env_out = val,
            "site" => opts.site = val,
            "write-key" => opts.write_key = val,
            "ubus-sock" => opts.ubus_sock = val,
            "status-out" => opts.status_out = val,
            "ubus-call" => opts.ubus_call = val,
            "ubus-direct" => opts.ubus_direct = val,
            other => bail!("unknown flag: -{other}"),
        }
    }

    Ok(opts)
}

#[tokio::main]
async fn main() {
    if let Err(err) = run().await {
        eprintln!("interop: {err:#}");
        std::process::exit(1);
    }
}

async fn run() -> Result<()> {
    let opts = parse_opts()?;

    if !opts.ubus_direct.is_empty() {
        let uc = UnixStream::connect(&opts.ubus_direct)
            .await
            .with_context(|| format!("connect {}", opts.ubus_direct))?;
        let cl = ubus::Client::connect(uc).await?;
        let mut args = Map::new();
        args.insert("msg".to_string(), json!("direct"));
        let reply = tokio::time::timeout(Duration::from_secs(5), cl.call("hwtest", "echo", args))
            .await
            .context("ubus direct call timed out")??;
        println!("direct reply: {reply:?}");
        if reply.get("msg") != Some(&json!("direct"))
            || reply.get("from") != Some(&json!("c-provider"))
        {
            bail!("unexpected reply: {reply:?}");
        }
        println!("UBUS_DIRECT_OK");
        return Ok(());
    }

    if opts.env_out.is_empty() {
        bail!("-env-out is required");
    }

    let dir = TempDir::new("hw-interop-")?;

    let reg = Arc::new(registry::Registry::open(dir.path(), &opts.site)?);
    let head_static = gateway::generate_keypair();

    // The client identity: private generated here (harness only), public
    // derived identically to Monocypher's crypto_x25519_public_key, then
    // enrolled through the real adoption path.
    let client_key = gateway::generate_keypair();
    let p = reg
        .report_pending(&client_key.public, "b0b1b2b3b4b5", "interop")?
        .ok_or_else(|| anyhow::anyhow!("report_pending returned None"))?;
    reg.approve(&p.wire_id, "interop")?;

    if !opts.write_key.is_empty() {
        write_file_0600(Path::new(&opts.write_key), &client_key.private)?;
    }

    // The mock ubusd: a unix stream echo. Skipped when -ubus-call is set —
    // that mode talks to a real ubusd the agent connects to on its own.
    if !opts.ubus_sock.is_empty() && opts.ubus_call.is_empty() {
        let _ = fs::remove_file(&opts.ubus_sock);
        let uln = UnixListener::bind(&opts.ubus_sock)
            .with_context(|| format!("listen unix {}", opts.ubus_sock))?;
        tokio::spawn(async move {
            while let Ok((mut c, _)) = uln.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    loop {
                        match c.read(&mut buf).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => {
                                if c.write_all(&buf[..n]).await.is_err() {
                                    return;
                                }
                            }
                        }
                    }
                });
            }
        });
    }

    const PROBE: &[u8] = b"hw-relay-probe";
    let feeder_slot: Arc<Mutex<Option<gateway::StreamFeeder>>> = Arc::new(Mutex::new(None));

    let feeder_data = Arc::clone(&feeder_slot);
    let status_out_data = opts.status_out.clone();
    let on_data: gateway::OnDataFn = Arc::new(move |s, b| {
        if let Some(feeder) = feeder_data.lock().unwrap().clone() {
            feeder.feed(b);
            return;
        }
        if !status_out_data.is_empty() && b == PROBE {
            let _ = write_file_0600(Path::new(&status_out_data), b"RELAY_OK\n");
            return;
        }
        let mut reply = Vec::with_capacity(4 + b.len());
        reply.extend_from_slice(b"re: ");
        reply.extend_from_slice(b);
        let _ = s.send(&reply);
    });

    let mut srv = gateway::Server::new(Arc::clone(&reg), head_static.clone(), opts.site.clone())
        .with_on_data(on_data);

    if !opts.ubus_call.is_empty() {
        let feeder_up = Arc::clone(&feeder_slot);
        let ubus_call = opts.ubus_call.clone();
        let status_out_up = opts.status_out.clone();
        let on_session_up: gateway::OnSessionUpFn = Arc::new(move |s| {
            let conn = gateway::StreamConn::new(Arc::clone(&s));
            *feeder_up.lock().unwrap() = Some(conn.feeder());
            let obj = ubus_call.clone();
            let status_path = status_out_up.clone();
            tokio::spawn(async move {
                let res = tokio::time::timeout(Duration::from_secs(10), async {
                    let cl = ubus::Client::connect(conn).await?;
                    let mut args = Map::new();
                    args.insert("msg".to_string(), json!("over the fabric"));
                    cl.call(&obj, "echo", args).await
                })
                .await;

                match res {
                    Ok(Ok(reply)) => {
                        if reply.get("msg") == Some(&json!("over the fabric"))
                            && reply.get("from") == Some(&json!("c-provider"))
                        {
                            if !status_path.is_empty() {
                                let _ = write_file_0600(Path::new(&status_path), b"UBUS_OK\n");
                            }
                        } else {
                            eprintln!("unexpected reply: {reply:?}");
                        }
                    }
                    Ok(Err(err)) => {
                        eprintln!("ubus call failed: {err:#}");
                    }
                    Err(_) => {
                        eprintln!("ubus call timed out");
                    }
                }
            });
        });
        srv = srv.with_on_session_up(on_session_up);
    } else if !opts.status_out.is_empty() {
        let on_session_up: gateway::OnSessionUpFn = Arc::new(move |s| {
            let _ = s.send(PROBE);
        });
        srv = srv.with_on_session_up(on_session_up);
    }

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let local_addr = listener.local_addr()?;

    let env = format!(
        "HW_HOST={}\nHW_PORT={}\nHW_SITE={}\nHW_PRIV={}\nHW_HEAD_PUB={}\nHW_HEAD_VERIFY={}\n",
        local_addr.ip(),
        local_addr.port(),
        opts.site,
        hex::encode(client_key.private),
        hex::encode(head_static.public),
        hex::encode(reg.verify_key().as_bytes()),
    );
    write_file_0600(Path::new(&opts.env_out), env.as_bytes())?;

    eprintln!(
        "interop gateway on {local_addr}, wire {} enrolled",
        p.wire_id
    );

    let (_shutdown_tx, shutdown_rx) = watch::channel(false);
    srv.serve(listener, shutdown_rx).await
}

fn write_file_0600(path: &Path, data: &[u8]) -> Result<()> {
    let mut opts = OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts
        .open(path)
        .with_context(|| format!("write {}", path.display()))?;
    file.write_all(data)?;
    Ok(())
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(prefix: &str) -> Result<Self> {
        let mut rnd = [0u8; 8];
        rand::rngs::SysRng
            .try_fill_bytes(&mut rnd)
            .expect("OS RNG unavailable");
        let path = std::env::temp_dir().join(format!(
            "{prefix}{}-{}",
            std::process::id(),
            hex::encode(rnd)
        ));
        fs::create_dir_all(&path)?;
        Ok(Self(path))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
