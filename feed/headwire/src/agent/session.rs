//! Per-endpoint connection lifecycle:
//! `CONNECT -> HANDSHAKE -> UP -> (loss) -> BACKOFF -> CONNECT`.
//!
//! Exponential backoff from 1s capped at 60s (§6.1). While UP, the session is
//! one `ubusd` client connection relayed byte-for-byte in 4 KB chunks (§6.2);
//! frame types beyond data are session plumbing only (keepalive + hourly rekey).

use std::io::{ErrorKind, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, RwLock};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use headwire_proto::noise::{
    bytes_equal_32, dial_sync, prologue, read_frame_sync, write_frame_sync, Keypair,
    DEFAULT_KEEPALIVE, FRAME_DATA, FRAME_PING, FRAME_PONG, FRAME_REKEY, MAX_NOISE_MSG,
    MISSED_LIMIT, NOISE_PATTERN, REKEY_EVERY, TAG_LEN,
};

use super::seed::EndpointAddr;

pub const MAX_HEADS: usize = 8;
const HW_CHUNK: usize = 4096;
const BACKOFF_BASE: Duration = Duration::from_secs(1);
const BACKOFF_CAP: Duration = Duration::from_secs(60);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(30);
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);
const STOP_CHECK_INTERVAL: Duration = Duration::from_millis(200);

#[derive(Clone)]
pub struct SessionConfig {
    pub keypair: Keypair,
    pub site_id: String,
    pub pins: Arc<RwLock<Vec<[u8; 32]>>>,
    pub ubus_path: PathBuf,
    pub up_count: Arc<AtomicUsize>,
}

fn pin_allowed(pins: &RwLock<Vec<[u8; 32]>>, remote_static: &[u8; 32]) -> bool {
    let guard = pins.read().expect("pins rwlock poisoned");
    guard.iter().any(|pin| bytes_equal_32(remote_static, pin))
}

fn sleep_interruptible(dur: Duration, stop: &AtomicBool) -> bool {
    let deadline = Instant::now() + dur;
    while !stop.load(Ordering::Relaxed) {
        let now = Instant::now();
        if now >= deadline {
            return true;
        }
        thread::sleep((deadline - now).min(STOP_CHECK_INTERVAL));
    }
    false
}

struct UpGuard {
    counter: Arc<AtomicUsize>,
}

impl UpGuard {
    fn new(counter: Arc<AtomicUsize>) -> Self {
        counter.fetch_add(1, Ordering::Relaxed);
        Self { counter }
    }
}

impl Drop for UpGuard {
    fn drop(&mut self) {
        self.counter.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Initiator Noise XX handshake accepting any static key in `pins` before
/// revealing our own static key in message 3 (§6.1, §7.4).
///
/// Returns the transport state paired with the authenticated responder static key.
pub fn dial_any_pin<S: Read + Write>(
    stream: &mut S,
    static_key: &Keypair,
    pins: &[[u8; 32]],
    site_id: &str,
) -> Result<(snow::TransportState, [u8; 32])> {
    if pins.is_empty() {
        bail!("no pinned HEAD keys configured");
    }
    if pins.len() == 1 {
        let transport = dial_sync(stream, static_key, &pins[0], site_id)?;
        return Ok((transport, pins[0]));
    }

    let params: snow::params::NoiseParams = NOISE_PATTERN.parse().context("parse Noise pattern")?;
    let pro = prologue(site_id);
    let mut hs = snow::Builder::new(params)
        .local_private_key(&static_key.private)
        .context("set Noise local private key")?
        .prologue(&pro)
        .context("set Noise prologue")?
        .build_initiator()
        .context("build Noise initiator")?;

    let mut buf = vec![0u8; MAX_NOISE_MSG];

    // -> e
    let n = hs
        .write_message(&[], &mut buf)
        .context("write handshake message 1")?;
    write_frame_sync(stream, &buf[..n]).context("send handshake message 1")?;

    // <- e, ee, s, es
    let msg2 = read_frame_sync(stream).context("read handshake message 2")?;
    hs.read_message(&msg2, &mut buf)
        .context("handshake message 2")?;

    let rs = hs
        .get_remote_static()
        .ok_or_else(|| anyhow!("missing responder static key"))?;
    if !pins.iter().any(|pin| bytes_equal_32(rs, pin)) {
        bail!("responder static is not a pinned HEAD key; refusing to reveal identity");
    }
    let mut remote_static = [0u8; 32];
    remote_static.copy_from_slice(rs);

    // -> s, se
    let n = hs
        .write_message(&[], &mut buf)
        .context("write handshake message 3")?;
    write_frame_sync(stream, &buf[..n]).context("send handshake message 3")?;

    let transport = hs
        .into_transport_mode()
        .context("enter Noise transport mode")?;
    Ok((transport, remote_static))
}

fn send_typed(
    tcp: &mut TcpStream,
    transport: &mut snow::TransportState,
    typ: u8,
    payload: &[u8],
) -> Result<()> {
    if payload.len() > HW_CHUNK {
        bail!("payload length {} exceeds HW_CHUNK", payload.len());
    }
    let mut pt = [0u8; 1 + HW_CHUNK];
    let mut ct = [0u8; 1 + HW_CHUNK + TAG_LEN];
    pt[0] = typ;
    pt[1..1 + payload.len()].copy_from_slice(payload);
    let n = transport
        .write_message(&pt[..1 + payload.len()], &mut ct)
        .context("encrypt frame")?;
    write_frame_sync(tcp, &ct[..n]).context("send frame")
}

fn connect_tcp(ep: &EndpointAddr) -> Result<TcpStream> {
    let addrs: Vec<_> = (ep.host.as_str(), ep.port)
        .to_socket_addrs()
        .with_context(|| format!("resolve {}:{}", ep.host, ep.port))?
        .collect();
    if addrs.is_empty() {
        bail!("resolve {}:{} returned no addresses", ep.host, ep.port);
    }

    let mut last_err = None;
    for addr in addrs {
        match TcpStream::connect_timeout(&addr, HANDSHAKE_TIMEOUT) {
            Ok(stream) => return Ok(stream),
            Err(e) => last_err = Some(e),
        }
    }
    Err(last_err.unwrap()).context("connect failed")
}

fn run_once(
    ep: &EndpointAddr,
    discovered: bool,
    cfg: &SessionConfig,
    stop: &AtomicBool,
    backoff: &mut Duration,
) -> Result<()> {
    if stop.load(Ordering::Relaxed) {
        return Ok(());
    }

    let mut tcp = connect_tcp(ep)?;
    if stop.load(Ordering::Relaxed) {
        return Ok(());
    }
    let _ = tcp.set_nodelay(true);
    tcp.set_read_timeout(Some(HANDSHAKE_TIMEOUT))?;
    tcp.set_write_timeout(Some(WRITE_TIMEOUT))?;

    let pins_snapshot = cfg.pins.read().expect("pins rwlock poisoned").clone();
    let (mut transport, remote_static) =
        dial_any_pin(&mut tcp, &cfg.keypair, &pins_snapshot, &cfg.site_id)?;

    if stop.load(Ordering::Relaxed) {
        return Ok(());
    }
    if !pin_allowed(&cfg.pins, &remote_static) {
        bail!("HEAD static key removed from pins; closing session");
    }

    let mut ubus = UnixStream::connect(&cfg.ubus_path)
        .with_context(|| format!("cannot reach ubusd at {}", cfg.ubus_path.display()))?;
    ubus.set_write_timeout(Some(WRITE_TIMEOUT))?;
    tcp.set_read_timeout(Some(WRITE_TIMEOUT))?;

    let _up_guard = UpGuard::new(Arc::clone(&cfg.up_count));
    *backoff = Duration::ZERO;

    eprintln!(
        "headwire: session up with {}{}",
        ep.host,
        if discovered { " (discovered)" } else { "" }
    );

    let mut last_heard = Instant::now();
    let mut next_keepalive = last_heard + DEFAULT_KEEPALIVE;
    let mut next_rekey = last_heard + REKEY_EVERY;

    let mut rbuf: Vec<u8> = Vec::with_capacity(8192);
    let mut tmp = [0u8; 8192];
    let mut ubuf = [0u8; HW_CHUNK];
    let mut pt_buf = vec![0u8; MAX_NOISE_MSG];

    let tcp_fd = tcp.as_raw_fd();
    let ubus_fd = ubus.as_raw_fd();

    loop {
        if stop.load(Ordering::Relaxed) {
            eprintln!("headwire: stopping session with {}:{}", ep.host, ep.port);
            return Ok(());
        }
        if !pin_allowed(&cfg.pins, &remote_static) {
            bail!("HEAD static key removed from pins; closing session");
        }

        let now = Instant::now();
        let next_timer = next_keepalive.min(next_rekey);
        let timeout_ms = next_timer
            .saturating_duration_since(now)
            .min(STOP_CHECK_INTERVAL)
            .as_millis()
            .min(i32::MAX as u128) as i32;

        let mut fds = [
            libc::pollfd {
                fd: tcp_fd,
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: ubus_fd,
                events: libc::POLLIN,
                revents: 0,
            },
        ];

        let rc = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, timeout_ms) };
        if rc < 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() == ErrorKind::Interrupted {
                continue;
            }
            return Err(err).context("poll failed");
        }

        // Handle inbound TCP frames from HEAD.
        if fds[0].revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR) != 0 {
            match tcp.read(&mut tmp) {
                Ok(0) => bail!("HEAD closed the connection"),
                Ok(n) => {
                    rbuf.extend_from_slice(&tmp[..n]);
                    let mut consumed = 0usize;
                    while rbuf.len() - consumed >= 2 {
                        let frame_len =
                            u16::from_be_bytes([rbuf[consumed], rbuf[consumed + 1]]) as usize;
                        if rbuf.len() - consumed < 2 + frame_len {
                            break;
                        }
                        let ct = &rbuf[consumed + 2..consumed + 2 + frame_len];
                        let pt_len = transport
                            .read_message(ct, &mut pt_buf)
                            .context("frame failed to decrypt")?;
                        consumed += 2 + frame_len;
                        if pt_len < 1 {
                            bail!("empty decrypted frame");
                        }
                        last_heard = Instant::now();
                        match pt_buf[0] {
                            FRAME_DATA => {
                                ubus.write_all(&pt_buf[1..pt_len])
                                    .context("write to ubus failed")?;
                            }
                            FRAME_PING => {
                                send_typed(&mut tcp, &mut transport, FRAME_PONG, &[])
                                    .context("pong send failed")?;
                            }
                            FRAME_PONG => {}
                            FRAME_REKEY => {
                                transport.rekey_incoming();
                            }
                            other => bail!("unknown frame type 0x{other:02x}"),
                        }
                    }
                    if consumed > 0 {
                        rbuf.drain(..consumed);
                    }
                }
                Err(e)
                    if e.kind() == ErrorKind::Interrupted || e.kind() == ErrorKind::WouldBlock => {}
                Err(e) => return Err(e).context("TCP read error"),
            }
        }

        // Handle inbound bytes from local ubusd.
        if fds[1].revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR) != 0 {
            match ubus.read(&mut ubuf) {
                Ok(0) => bail!("ubus connection closed"),
                Ok(n) => {
                    send_typed(&mut tcp, &mut transport, FRAME_DATA, &ubuf[..n])
                        .context("send to HEAD failed")?;
                }
                Err(e)
                    if e.kind() == ErrorKind::Interrupted || e.kind() == ErrorKind::WouldBlock => {}
                Err(e) => return Err(e).context("ubus read error"),
            }
        }

        // Timers: keepalive and hourly rekey.
        let now = Instant::now();
        if now >= next_keepalive {
            if now.duration_since(last_heard) > DEFAULT_KEEPALIVE * MISSED_LIMIT {
                bail!("no traffic for {MISSED_LIMIT} keepalive intervals");
            }
            send_typed(&mut tcp, &mut transport, FRAME_PING, &[])
                .context("keepalive send failed")?;
            next_keepalive = now + DEFAULT_KEEPALIVE;
        }
        if now >= next_rekey {
            send_typed(&mut tcp, &mut transport, FRAME_REKEY, &[]).context("rekey send failed")?;
            transport.rekey_outgoing();
            next_rekey = now + REKEY_EVERY;
        }
    }
}

/// Spawns a background thread maintaining a Noise session + ubus relay to `ep`.
///
/// Setting `stop` to `true` tears down any active session and exits the dialer
/// thread promptly (within `STOP_CHECK_INTERVAL` when idle).
pub fn spawn_endpoint(
    ep: EndpointAddr,
    discovered: bool,
    cfg: SessionConfig,
    stop: Arc<AtomicBool>,
) -> thread::JoinHandle<()> {
    eprintln!(
        "headwire: dialling {}:{}{}",
        ep.host,
        ep.port,
        if discovered { " (discovered)" } else { "" }
    );

    thread::spawn(move || {
        let mut backoff = Duration::ZERO;
        while !stop.load(Ordering::Relaxed) {
            if let Err(e) = run_once(&ep, discovered, &cfg, &stop, &mut backoff) {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                eprintln!("headwire: {}:{}: {e:#}", ep.host, ep.port);
            }
            if stop.load(Ordering::Relaxed) {
                break;
            }
            backoff = if backoff.is_zero() {
                BACKOFF_BASE
            } else {
                (backoff * 2).min(BACKOFF_CAP)
            };
            if !sleep_interruptible(backoff, &stop) {
                break;
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use headwire_proto::noise::generate_keypair;
    use std::net::TcpListener;
    use std::os::unix::net::UnixListener;

    #[test]
    fn dial_any_pin_matches_second_pin_and_rejects_unpinned() {
        let head1 = generate_keypair();
        let head2 = generate_keypair();
        let rogue = generate_keypair();
        let wire = generate_keypair();
        let site = "multi-pin-site";
        let pins = vec![head1.public, head2.public];

        let (mut a, mut b) = UnixStream::pair().unwrap();
        let head2_priv = head2.private;
        let expected_wire_pub = wire.public;
        let srv = thread::spawn(move || {
            let params: snow::params::NoiseParams = NOISE_PATTERN.parse().unwrap();
            let pro = prologue(site);
            let mut hs = snow::Builder::new(params)
                .local_private_key(&head2_priv)
                .unwrap()
                .prologue(&pro)
                .unwrap()
                .build_responder()
                .unwrap();
            let mut buf = vec![0u8; MAX_NOISE_MSG];
            let m1 = read_frame_sync(&mut b).unwrap();
            hs.read_message(&m1, &mut buf).unwrap();
            let n = hs.write_message(&[], &mut buf).unwrap();
            write_frame_sync(&mut b, &buf[..n]).unwrap();
            let m3 = read_frame_sync(&mut b).unwrap();
            hs.read_message(&m3, &mut buf).unwrap();
            assert_eq!(hs.get_remote_static().unwrap(), &expected_wire_pub);
        });

        let (_, rs) = dial_any_pin(&mut a, &wire, &pins, site).unwrap();
        assert_eq!(rs, head2.public);
        srv.join().unwrap();

        let (mut a2, mut b2) = UnixStream::pair().unwrap();
        let rogue_priv = rogue.private;
        let srv2 = thread::spawn(move || {
            let params: snow::params::NoiseParams = NOISE_PATTERN.parse().unwrap();
            let pro = prologue(site);
            let mut hs = snow::Builder::new(params)
                .local_private_key(&rogue_priv)
                .unwrap()
                .prologue(&pro)
                .unwrap()
                .build_responder()
                .unwrap();
            let mut buf = vec![0u8; MAX_NOISE_MSG];
            let m1 = read_frame_sync(&mut b2).unwrap();
            hs.read_message(&m1, &mut buf).unwrap();
            let n = hs.write_message(&[], &mut buf).unwrap();
            write_frame_sync(&mut b2, &buf[..n]).unwrap();
            assert!(read_frame_sync(&mut b2).is_err());
        });

        let err = dial_any_pin(&mut a2, &wire, &pins, site).unwrap_err();
        assert!(err.to_string().contains("pinned HEAD"));
        drop(a2);
        srv2.join().unwrap();
    }

    fn spawn_mock_head(
        head_priv: [u8; 32],
        site: String,
    ) -> (EndpointAddr, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let ep = EndpointAddr {
            host: "127.0.0.1".to_string(),
            port,
        };
        let handle = thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let params: snow::params::NoiseParams = NOISE_PATTERN.parse().unwrap();
            let pro = prologue(&site);
            let mut hs = snow::Builder::new(params)
                .local_private_key(&head_priv)
                .unwrap()
                .prologue(&pro)
                .unwrap()
                .build_responder()
                .unwrap();
            let mut buf = vec![0u8; MAX_NOISE_MSG];
            let m1 = read_frame_sync(&mut sock).unwrap();
            hs.read_message(&m1, &mut buf).unwrap();
            let n = hs.write_message(&[], &mut buf).unwrap();
            write_frame_sync(&mut sock, &buf[..n]).unwrap();
            let m3 = read_frame_sync(&mut sock).unwrap();
            hs.read_message(&m3, &mut buf).unwrap();
            let _ = sock.set_read_timeout(Some(Duration::from_secs(5)));
            let mut discard = [0u8; 64];
            loop {
                match sock.read(&mut discard) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
            }
        });
        (ep, handle)
    }

    #[test]
    fn stop_flag_closes_removed_endpoint_without_disturbing_survivor() {
        let dir = tempfile::tempdir().unwrap();
        let ubus_path = dir.path().join("ubus.sock");
        let ubus_listener = UnixListener::bind(&ubus_path).unwrap();
        let ubus_srv = thread::spawn(move || {
            let mut kept = Vec::new();
            for stream in ubus_listener.incoming().take(2) {
                kept.push(stream.unwrap());
            }
            thread::sleep(Duration::from_secs(2));
        });

        let site = "live-reconcile-site".to_string();
        let head1 = generate_keypair();
        let head2 = generate_keypair();
        let wire = generate_keypair();
        let (ep1, srv1) = spawn_mock_head(head1.private, site.clone());
        let (ep2, srv2) = spawn_mock_head(head2.private, site.clone());

        let up_count = Arc::new(AtomicUsize::new(0));
        let cfg = SessionConfig {
            keypair: wire,
            site_id: site,
            pins: Arc::new(RwLock::new(vec![head1.public, head2.public])),
            ubus_path,
            up_count: Arc::clone(&up_count),
        };

        let stop1 = Arc::new(AtomicBool::new(false));
        let stop2 = Arc::new(AtomicBool::new(false));
        let h1 = spawn_endpoint(ep1, false, cfg.clone(), Arc::clone(&stop1));
        let h2 = spawn_endpoint(ep2, false, cfg.clone(), Arc::clone(&stop2));

        let wait_deadline = Instant::now() + Duration::from_secs(5);
        while up_count.load(Ordering::Relaxed) < 2 {
            assert!(
                Instant::now() < wait_deadline,
                "timed out waiting for sessions"
            );
            thread::sleep(Duration::from_millis(20));
        }

        // Remove head1 from pins and stop its dialer; head2 must remain UP.
        *cfg.pins.write().unwrap() = vec![head2.public];
        stop1.store(true, Ordering::Release);
        h1.join().unwrap();
        srv1.join().unwrap();

        thread::sleep(Duration::from_millis(400));
        assert_eq!(up_count.load(Ordering::Relaxed), 1);

        // Clean shutdown for head2.
        stop2.store(true, Ordering::Release);
        h2.join().unwrap();
        srv2.join().unwrap();
        assert_eq!(up_count.load(Ordering::Relaxed), 0);
        drop(ubus_srv);
    }

    #[test]
    fn pin_removal_closes_active_session_even_without_stop_flag() {
        let dir = tempfile::tempdir().unwrap();
        let ubus_path = dir.path().join("ubus.sock");
        let ubus_listener = UnixListener::bind(&ubus_path).unwrap();
        let ubus_srv = thread::spawn(move || {
            let Ok((s, _)) = ubus_listener.accept() else {
                return;
            };
            thread::sleep(Duration::from_secs(2));
            drop(s);
        });

        let site = "pin-revoke-site".to_string();
        let head1 = generate_keypair();
        let head2 = generate_keypair();
        let wire = generate_keypair();
        let (ep1, srv1) = spawn_mock_head(head1.private, site.clone());

        let up_count = Arc::new(AtomicUsize::new(0));
        let cfg = SessionConfig {
            keypair: wire,
            site_id: site,
            pins: Arc::new(RwLock::new(vec![head1.public])),
            ubus_path,
            up_count: Arc::clone(&up_count),
        };

        let stop1 = Arc::new(AtomicBool::new(false));
        let h1 = spawn_endpoint(ep1, false, cfg.clone(), Arc::clone(&stop1));

        let wait_deadline = Instant::now() + Duration::from_secs(5);
        while up_count.load(Ordering::Relaxed) < 1 {
            assert!(
                Instant::now() < wait_deadline,
                "timed out waiting for session"
            );
            thread::sleep(Duration::from_millis(20));
        }

        // Revoke head1's static key without setting stop1.
        *cfg.pins.write().unwrap() = vec![head2.public];
        let drop_deadline = Instant::now() + Duration::from_secs(3);
        while up_count.load(Ordering::Relaxed) > 0 {
            assert!(
                Instant::now() < drop_deadline,
                "timed out waiting for revoked session to close"
            );
            thread::sleep(Duration::from_millis(20));
        }

        stop1.store(true, Ordering::Release);
        h1.join().unwrap();
        srv1.join().unwrap();
        drop(ubus_srv);
    }
}
