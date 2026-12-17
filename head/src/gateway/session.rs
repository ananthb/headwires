//! Active WIRE session lifecycle: framing, keepalives, and hourly rekeying (§6.1).

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{bail, Result};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, watch};

use crate::gateway::noise::{read_frame, write_frame, MAX_NOISE_MSG, TAG_LEN};

/// In-session frame types (§6.1). Every encrypted payload starts with one type
/// byte. Data frames carry the multiplexed ubus stream (§6.2); the rest is
/// session plumbing and deliberately nothing more — no custom RPC.
pub const FRAME_DATA: u8 = 0x00;
pub const FRAME_PING: u8 = 0x01;
pub const FRAME_PONG: u8 = 0x02;
pub const FRAME_REKEY: u8 = 0x03;

/// Default keepalive interval (§6.1).
pub const DEFAULT_KEEPALIVE: Duration = Duration::from_secs(25);

/// Session is considered dead after this many silent keepalive intervals.
pub const MISSED_LIMIT: u32 = 3;

/// Interval between independent per-direction key rotations (§6.1).
pub const REKEY_EVERY: Duration = Duration::from_secs(3600);

/// Maximum plaintext payload bytes in a single data frame
/// (`65535 - 1 (frame type) - 16 (AEAD tag)`).
pub const MAX_FRAME_PAYLOAD: usize = MAX_NOISE_MSG - 1 - TAG_LEN;

/// Callback invoked for every decrypted `FRAME_DATA` payload.
pub type OnDataFn = Arc<dyn Fn(&Arc<Session>, &[u8]) + Send + Sync>;

enum Outbound {
    Frame(u8, Vec<u8>),
    Rekey,
}

/// One established, authorised WIRE session.
pub struct Session {
    pub wire_id: String,
    out_tx: mpsc::UnboundedSender<Outbound>,
    close_tx: watch::Sender<Option<String>>,
    last_heard: Mutex<Instant>,
}

/// Owns the TCP stream and Noise transport state until `run` is invoked.
pub(crate) struct SessionRunner {
    session: Arc<Session>,
    stream: TcpStream,
    transport: snow::TransportState,
    out_rx: mpsc::UnboundedReceiver<Outbound>,
    on_data: Option<OnDataFn>,
}

impl Session {
    pub(crate) fn new(
        wire_id: String,
        stream: TcpStream,
        transport: snow::TransportState,
        on_data: Option<OnDataFn>,
    ) -> (Arc<Self>, SessionRunner) {
        let (out_tx, out_rx) = mpsc::unbounded_channel();
        let (close_tx, _close_rx) = watch::channel(None);
        let session = Arc::new(Self {
            wire_id,
            out_tx,
            close_tx,
            last_heard: Mutex::new(Instant::now()),
        });
        let runner = SessionRunner {
            session: Arc::clone(&session),
            stream,
            transport,
            out_rx,
            on_data,
        };
        (session, runner)
    }

    /// Encrypt and send one `FRAME_DATA` frame.
    pub fn send(&self, payload: &[u8]) -> Result<()> {
        if payload.len() > MAX_FRAME_PAYLOAD {
            bail!(
                "payload of {} bytes exceeds maximum frame payload ({})",
                payload.len(),
                MAX_FRAME_PAYLOAD
            );
        }
        self.send_frame(FRAME_DATA, payload)
    }

    fn send_frame(&self, typ: u8, payload: &[u8]) -> Result<()> {
        if self.is_closed() {
            bail!("session with {} is closed", self.wire_id);
        }
        self.out_tx
            .send(Outbound::Frame(typ, payload.to_vec()))
            .map_err(|_| anyhow::anyhow!("session with {} is closed", self.wire_id))
    }

    fn send_rekey(&self) -> Result<()> {
        if self.is_closed() {
            bail!("session with {} is closed", self.wire_id);
        }
        self.out_tx
            .send(Outbound::Rekey)
            .map_err(|_| anyhow::anyhow!("session with {} is closed", self.wire_id))
    }

    /// Tear the session down. Safe from any task, idempotent; preserves the
    /// first close reason.
    pub fn close(&self, reason: String) {
        self.close_tx.send_if_modified(|slot| {
            if slot.is_none() {
                *slot = Some(reason);
                true
            } else {
                false
            }
        });
    }

    /// Returns true once `close` has been called.
    pub fn is_closed(&self) -> bool {
        self.close_tx.borrow().is_some()
    }

    /// Returns the close reason if the session has terminated.
    pub fn close_reason(&self) -> Option<String> {
        self.close_tx.borrow().clone()
    }

    /// Wait until this session is closed.
    pub async fn wait_closed(&self) {
        let mut rx = self.close_tx.subscribe();
        wait_for_close(&mut rx).await;
    }

    pub(crate) fn subscribe_closed(&self) -> watch::Receiver<Option<String>> {
        self.close_tx.subscribe()
    }
}

async fn wait_for_close(rx: &mut watch::Receiver<Option<String>>) {
    if rx.borrow().is_some() {
        return;
    }
    while rx.changed().await.is_ok() {
        if rx.borrow().is_some() {
            return;
        }
    }
}

impl SessionRunner {
    /// Run the read loop, writer task, keepalive clock, and hourly rekey until
    /// the session closes.
    pub(crate) async fn run(self, keepalive_interval: Duration) {
        let interval = if keepalive_interval.is_zero() {
            DEFAULT_KEEPALIVE
        } else {
            keepalive_interval
        };

        let SessionRunner {
            session,
            stream,
            transport,
            mut out_rx,
            on_data,
        } = self;

        let (mut reader, mut writer) = stream.into_split();
        let transport = Arc::new(Mutex::new(transport));

        // Dedicated writer task guarantees strict nonce ordering and atomic
        // FRAME_REKEY + rekey_outgoing() transitions.
        let writer_session = Arc::clone(&session);
        let writer_transport = Arc::clone(&transport);
        let mut writer_closed = session.subscribe_closed();
        let writer_handle = tokio::spawn(async move {
            let mut ct_buf = vec![0u8; MAX_NOISE_MSG];
            loop {
                let msg = tokio::select! {
                    biased;
                    _ = wait_for_close(&mut writer_closed) => break,
                    msg = out_rx.recv() => match msg {
                        Some(m) => m,
                        None => break,
                    },
                };

                match msg {
                    Outbound::Frame(typ, payload) => {
                        let mut pt = Vec::with_capacity(1 + payload.len());
                        pt.push(typ);
                        pt.extend_from_slice(&payload);

                        let ct_len = {
                            let mut t = writer_transport.lock().unwrap();
                            match t.write_message(&pt, &mut ct_buf) {
                                Ok(n) => n,
                                Err(e) => {
                                    writer_session.close(format!("encrypt: {e}"));
                                    break;
                                }
                            }
                        };
                        if let Err(e) = write_frame(&mut writer, &ct_buf[..ct_len]).await {
                            writer_session.close(format!("write: {e}"));
                            break;
                        }
                    }
                    Outbound::Rekey => {
                        // Announce first, then rotate outgoing key, all in this
                        // single serialized task so no data frame slips between.
                        let ct_len = {
                            let mut t = writer_transport.lock().unwrap();
                            match t.write_message(&[FRAME_REKEY], &mut ct_buf) {
                                Ok(n) => n,
                                Err(e) => {
                                    writer_session.close(format!("rekey encrypt: {e}"));
                                    break;
                                }
                            }
                        };
                        if let Err(e) = write_frame(&mut writer, &ct_buf[..ct_len]).await {
                            writer_session.close(format!("rekey write: {e}"));
                            break;
                        }
                        writer_transport.lock().unwrap().rekey_outgoing();
                    }
                }
            }
        });

        // Keepalive and hourly rekey timers.
        let timer_session = Arc::clone(&session);
        let mut timer_closed = session.subscribe_closed();
        let timer_handle = tokio::spawn(async move {
            let mut ka_tick = tokio::time::interval(interval);
            ka_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            ka_tick.tick().await;

            let mut rekey_tick = tokio::time::interval(REKEY_EVERY);
            rekey_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            rekey_tick.tick().await;

            loop {
                tokio::select! {
                    biased;
                    _ = wait_for_close(&mut timer_closed) => break,
                    _ = ka_tick.tick() => {
                        let elapsed = timer_session.last_heard.lock().unwrap().elapsed();
                        if elapsed > interval * MISSED_LIMIT {
                            timer_session.close(format!(
                                "no traffic for {} keepalive intervals",
                                MISSED_LIMIT
                            ));
                            break;
                        }
                        if let Err(e) = timer_session.send_frame(FRAME_PING, &[]) {
                            timer_session.close(format!("keepalive send: {e}"));
                            break;
                        }
                    }
                    _ = rekey_tick.tick() => {
                        if let Err(e) = timer_session.send_rekey() {
                            timer_session.close(format!("rekey: {e}"));
                            break;
                        }
                    }
                }
            }
        });

        // Read loop.
        let mut read_closed = session.subscribe_closed();
        let mut pt_buf = vec![0u8; MAX_NOISE_MSG];
        loop {
            let ct = tokio::select! {
                biased;
                _ = wait_for_close(&mut read_closed) => break,
                res = read_frame(&mut reader) => match res {
                    Ok(ct) => ct,
                    Err(e) => {
                        session.close(format!("read: {e}"));
                        break;
                    }
                },
            };

            let pt_len = {
                let mut t = transport.lock().unwrap();
                match t.read_message(&ct, &mut pt_buf) {
                    Ok(n) => n,
                    Err(e) => {
                        // A frame that does not decrypt is not this session
                        // anymore: tampering, desync, or an attacker. Never
                        // skip and continue.
                        session.close(format!("decrypt: {e}"));
                        break;
                    }
                }
            };

            if pt_len == 0 {
                session.close("empty frame".to_string());
                break;
            }

            *session.last_heard.lock().unwrap() = Instant::now();

            match pt_buf[0] {
                FRAME_DATA => {
                    if let Some(ref cb) = on_data {
                        cb(&session, &pt_buf[1..pt_len]);
                    }
                }
                FRAME_PING => {
                    let _ = session.send_frame(FRAME_PONG, &[]);
                }
                FRAME_PONG => {
                    // last_heard already updated; that is a pong's whole job.
                }
                FRAME_REKEY => {
                    // Peer rekeyed its send state; ours for receiving follows.
                    transport.lock().unwrap().rekey_incoming();
                }
                typ => {
                    session.close(format!("unknown frame type 0x{:02x}", typ));
                    break;
                }
            }
        }

        drop(reader);
        let _ = writer_handle.await;
        let _ = timer_handle.await;
    }
}
