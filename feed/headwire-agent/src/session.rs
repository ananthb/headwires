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
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use headwire_proto::noise::{
    bytes_equal_32, dial_sync, prologue, read_frame_sync, write_frame_sync, Keypair,
    DEFAULT_KEEPALIVE, FRAME_DATA, FRAME_PING, FRAME_PONG, FRAME_REKEY, MAX_NOISE_MSG,
    MISSED_LIMIT, NOISE_PATTERN, REKEY_EVERY, TAG_LEN,
};

use crate::seed::EndpointAddr;

pub const MAX_HEADS: usize = 8;
const HW_CHUNK: usize = 4096;
const BACKOFF_BASE: Duration = Duration::from_secs(1);
const BACKOFF_CAP: Duration = Duration::from_secs(60);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(30);
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Clone)]
pub struct SessionConfig {
    pub keypair: Keypair,
    pub site_id: String,
    pub pins: Vec<[u8; 32]>,
    pub ubus_path: PathBuf,
    pub up_count: Arc<AtomicUsize>,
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
pub fn dial_any_pin<S: Read + Write>(
    stream: &mut S,
    static_key: &Keypair,
    pins: &[[u8; 32]],
    site_id: &str,
) -> Result<snow::TransportState> {
    if pins.len() == 1 {
        return dial_sync(stream, static_key, &pins[0], site_id);
    }

    let params: snow::params::NoiseParams = NOISE_PATTERN
        .parse()
        .context("parse Noise pattern")?;
    let pro = prologue(site_id);
    let mut hs = snow::Builder::new(params)
        .local_private_key(&static_key.private)
        .prologue(&pro)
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

    // -> s, se
    let n = hs
        .write_message(&[], &mut buf)
        .context("write handshake message 3")?;
    write_frame_sync(stream, &buf[..n]).context("send handshake message 3")?;

    hs.into_transport_mode()
        .context("enter Noise transport mode")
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

fn run_once(ep: &EndpointAddr, discovered: bool, cfg: &SessionConfig, backoff: &mut Duration) -> Result<()> {
    let mut tcp = connect_tcp(ep)?;
    let _ = tcp.set_nodelay(true);
    tcp.set_read_timeout(Some(HANDSHAKE_TIMEOUT))?;
    tcp.set_write_timeout(Some(WRITE_TIMEOUT))?;

    let mut transport = dial_any_pin(&mut tcp, &cfg.keypair, &cfg.pins, &cfg.site_id)?;

    let mut ubus = UnixStream::connect(&cfg.ubus_path)
        .with_context(|| format!("cannot reach ubusd at {}", cfg.ubus_path.display()))?;
    ubus.set_write_timeout(Some(WRITE_TIMEOUT))?;
    tcp.set_read_timeout(Some(WRITE_TIMEOUT))?;

    let _up_guard = UpGuard::new(Arc::clone(&cfg.up_count));
    *backoff = Duration::ZERO;

    eprintln!(
        "headwire-agent: session up with {}{}",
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
        let now = Instant::now();
        let next_timer = next_keepalive.min(next_rekey);
        let timeout_ms = next_timer
            .saturating_duration_since(now)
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
                        let frame_len = u16::from_be_bytes([rbuf[consumed], rbuf[consumed + 1]]) as usize;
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
                Err(e) if e.kind() == ErrorKind::Interrupted || e.kind() == ErrorKind::WouldBlock => {}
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
                Err(e) if e.kind() == ErrorKind::Interrupted || e.kind() == ErrorKind::WouldBlock => {}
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
            send_typed(&mut tcp, &mut transport, FRAME_REKEY, &[])
                .context("rekey send failed")?;
            transport.rekey_outgoing();
            next_rekey = now + REKEY_EVERY;
        }
    }
}

/// Spawns a background thread maintaining a Noise session + ubus relay to `ep`.
pub fn spawn_endpoint(ep: EndpointAddr, discovered: bool, cfg: SessionConfig) {
    eprintln!(
        "headwire-agent: dialling {}:{}{}",
        ep.host,
        ep.port,
        if discovered { " (discovered)" } else { "" }
    );

    thread::spawn(move || {
        let mut backoff = Duration::ZERO;
        loop {
            if let Err(e) = run_once(&ep, discovered, &cfg, &mut backoff) {
                eprintln!("headwire-agent: {}:{}: {e:#}", ep.host, ep.port);
            }
            backoff = if backoff.is_zero() {
                BACKOFF_BASE
            } else {
                (backoff * 2).min(BACKOFF_CAP)
            };
            thread::sleep(backoff);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use headwire_proto::noise::generate_keypair;

    #[test]
    fn dial_any_pin_matches_second_pin_and_rejects_unpinned() {
        let head1 = generate_keypair();
        let head2 = generate_keypair();
        let rogue = generate_keypair();
        let wire = generate_keypair();
        let site = "multi-pin-site";
        let pins = vec![head1.public, head2.public];

        // Server presents head2 (second pin) -> succeeds.
        let (mut a, mut b) = UnixStream::pair().unwrap();
        let head2_priv = head2.private;
        let expected_wire_pub = wire.public;
        let srv = thread::spawn(move || {
            let params: snow::params::NoiseParams = NOISE_PATTERN.parse().unwrap();
            let pro = prologue(site);
            let mut hs = snow::Builder::new(params)
                .local_private_key(&head2_priv)
                .prologue(&pro)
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

        dial_any_pin(&mut a, &wire, &pins, site).unwrap();
        srv.join().unwrap();

        // Server presents rogue key -> rejected before msg3.
        let (mut a2, mut b2) = UnixStream::pair().unwrap();
        let rogue_priv = rogue.private;
        let srv2 = thread::spawn(move || {
            let params: snow::params::NoiseParams = NOISE_PATTERN.parse().unwrap();
            let pro = prologue(site);
            let mut hs = snow::Builder::new(params)
                .local_private_key(&rogue_priv)
                .prologue(&pro)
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
}
