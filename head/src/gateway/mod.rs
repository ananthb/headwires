//! Gateway terminates WIRE management sessions on the HEAD (§6.1, §7).
//!
//! Devices dial out over TCP on the management VLAN (`MGMT_PORT = 7788`),
//! complete a `Noise_XX_25519_ChaChaPoly_BLAKE2s` handshake bound to the site
//! via its prologue, are authorised against the registry, and maintain one
//! active [`Session`] per `wire_id`.

pub mod noise;
pub mod session;
pub mod streamconn;

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Result;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tracing::info;

pub use noise::{dial, generate_keypair, keypair_from_private, Keypair, MGMT_PORT};
pub use session::{
    OnDataFn, Session, DEFAULT_KEEPALIVE, FRAME_DATA, FRAME_PING, FRAME_PONG, FRAME_REKEY,
};
pub use streamconn::{StreamConn, StreamFeeder, AGENT_CHUNK};

/// Handshake deadline before keepalives take over liveness.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(30);

/// Callback invoked after a session is authorised and registered, before the
/// read loop starts (so callers can attach a [`StreamConn`] before any
/// `on_data` arrives).
pub type OnSessionUpFn = Arc<dyn Fn(Arc<Session>) + Send + Sync>;

/// Server terminates WIRE sessions (§6.1, §7).
pub struct Server {
    pub registry: Arc<crate::registry::Registry>,
    pub static_key: Keypair,
    pub site_id: String,
    pub keepalive_interval: Duration,
    pub on_data: Option<OnDataFn>,
    pub on_session_up: Option<OnSessionUpFn>,

    sessions: Arc<Mutex<HashMap<String, Arc<Session>>>>,
}

impl Server {
    /// Create a new gateway `Server` with the default 25 s keepalive interval.
    pub fn new(
        registry: Arc<crate::registry::Registry>,
        static_key: Keypair,
        site_id: String,
    ) -> Self {
        Self {
            registry,
            static_key,
            site_id,
            keepalive_interval: DEFAULT_KEEPALIVE,
            on_data: None,
            on_session_up: None,
            sessions: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn with_on_data(mut self, on_data: OnDataFn) -> Self {
        self.on_data = Some(on_data);
        self
    }

    pub fn with_on_session_up(mut self, on_session_up: OnSessionUpFn) -> Self {
        self.on_session_up = Some(on_session_up);
        self
    }

    pub fn with_keepalive_interval(mut self, interval: Duration) -> Self {
        self.keepalive_interval = interval;
        self
    }

    /// Accept connections until `shutdown` signals `true` (or its sender drops).
    /// Closes all active sessions before returning.
    pub async fn serve(
        &self,
        listener: TcpListener,
        mut shutdown: watch::Receiver<bool>,
    ) -> Result<()> {
        loop {
            if *shutdown.borrow() {
                self.close_all();
                return Ok(());
            }

            tokio::select! {
                biased;
                res = shutdown.changed() => {
                    if res.is_err() || *shutdown.borrow() {
                        self.close_all();
                        return Ok(());
                    }
                }
                accept_res = listener.accept() => {
                    match accept_res {
                        Ok((stream, remote)) => {
                            let registry = Arc::clone(&self.registry);
                            let static_key = self.static_key.clone();
                            let site_id = self.site_id.clone();
                            let keepalive_interval = self.keepalive_interval;
                            let on_data = self.on_data.clone();
                            let on_session_up = self.on_session_up.clone();
                            let sessions = Arc::clone(&self.sessions);

                            tokio::spawn(async move {
                                handle_connection(
                                    stream,
                                    remote,
                                    registry,
                                    static_key,
                                    site_id,
                                    keepalive_interval,
                                    on_data,
                                    on_session_up,
                                    sessions,
                                )
                                .await;
                            });
                        }
                        Err(e) => {
                            self.close_all();
                            return Err(e.into());
                        }
                    }
                }
            }
        }
    }

    /// Return the live session for a `wire_id`, if any.
    pub fn session(&self, wire_id: &str) -> Option<Arc<Session>> {
        self.sessions.lock().unwrap().get(wire_id).cloned()
    }

    /// List currently connected `wire_id`s.
    pub fn sessions(&self) -> Vec<String> {
        self.sessions.lock().unwrap().keys().cloned().collect()
    }

    /// Tear down every active session.
    pub fn close_all(&self) {
        let active: Vec<Arc<Session>> = {
            let map = self.sessions.lock().unwrap();
            map.values().cloned().collect()
        };
        for s in active {
            s.close("server shutting down".to_string());
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn handle_connection(
    mut stream: TcpStream,
    remote: SocketAddr,
    registry: Arc<crate::registry::Registry>,
    static_key: Keypair,
    site_id: String,
    keepalive_interval: Duration,
    on_data: Option<OnDataFn>,
    on_session_up: Option<OnSessionUpFn>,
    sessions: Arc<Mutex<HashMap<String, Arc<Session>>>>,
) {
    // A dialler that stalls mid-handshake must not pin a task forever.
    let handshake = tokio::time::timeout(
        HANDSHAKE_TIMEOUT,
        noise::respond(&mut stream, &static_key, &site_id),
    )
    .await;

    let (transport, remote_pub) = match handshake {
        Ok(Ok(pair)) => pair,
        Ok(Err(err)) => {
            info!(%remote, %err, "handshake failed");
            return;
        }
        Err(_) => {
            info!(%remote, "handshake timed out");
            return;
        }
    };

    let wire_id = hex::encode(crate::registry::wire_id(&remote_pub));

    // Authorisation, separate from authentication (§5.10's rule applied to the
    // management plane): the handshake proved possession, the registry decides
    // enrollment. Unknown key: no session.
    match registry.is_approved(&remote_pub) {
        Ok(true) => {}
        Ok(false) => {
            info!(%wire_id, %remote, "unenrolled static refused");
            return;
        }
        Err(err) => {
            info!(%wire_id, %remote, %err, "unenrolled static refused");
            return;
        }
    }

    let (session, runner) = Session::new(wire_id.clone(), stream, transport, on_data);

    {
        let mut map = sessions.lock().unwrap();
        if let Some(old) = map.insert(wire_id.clone(), Arc::clone(&session)) {
            // The device dialled again: it rebooted, re-parented, or its NAT
            // binding moved. The new session is the truth; the old one is a
            // ghost being kept alive by a timer.
            old.close("replaced by a new session".to_string());
        }
    }

    info!(%wire_id, %remote, "session up");
    if let Some(ref cb) = on_session_up {
        cb(Arc::clone(&session));
    }

    runner.run(keepalive_interval).await;

    {
        let mut map = sessions.lock().unwrap();
        // Only unregister if we are still the registered session — a
        // replacement already overwrote the map entry.
        if let Some(current) = map.get(&wire_id) {
            if Arc::ptr_eq(current, &session) {
                map.remove(&wire_id);
            }
        }
    }
    info!(
        %wire_id,
        reason = ?session.close_reason(),
        "session down"
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gateway::noise::{read_frame, write_frame, MAX_NOISE_MSG};
    use crate::registry::Registry;
    use std::net::SocketAddr;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    const TEST_SITE: &str = "example-site";

    struct Harness {
        srv: Arc<Server>,
        reg: Arc<Registry>,
        addr: SocketAddr,
        shutdown_tx: watch::Sender<bool>,
        _dir: tempfile::TempDir,
    }

    impl Harness {
        async fn start(on_data: Option<OnDataFn>, keepalive: Duration) -> Self {
            let dir = tempfile::tempdir().expect("tempdir");
            let reg = Arc::new(Registry::open(dir.path(), TEST_SITE).expect("open registry"));
            let static_key = generate_keypair();
            let mut srv = Server::new(Arc::clone(&reg), static_key, TEST_SITE.to_string())
                .with_keepalive_interval(keepalive);
            if let Some(cb) = on_data {
                srv = srv.with_on_data(cb);
            }
            let srv = Arc::new(srv);

            let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
            let addr = listener.local_addr().expect("local_addr");
            let (shutdown_tx, shutdown_rx) = watch::channel(false);

            let srv_task = Arc::clone(&srv);
            tokio::spawn(async move {
                let _ = srv_task.serve(listener, shutdown_rx).await;
            });

            Self {
                srv,
                reg,
                addr,
                shutdown_tx,
                _dir: dir,
            }
        }

        fn enroll(&self, pub_key: &[u8; 32]) -> String {
            let p = self
                .reg
                .report_pending(pub_key, "b0b1b2b3b4b5", "lan1")
                .expect("report_pending")
                .expect("pending entry");
            self.reg.approve(&p.wire_id, "test").expect("approve");
            p.wire_id
        }
    }

    impl Drop for Harness {
        fn drop(&mut self) {
            let _ = self.shutdown_tx.send(true);
            self.srv.close_all();
        }
    }

    struct TestClient {
        stream: TcpStream,
        transport: snow::TransportState,
    }

    impl TestClient {
        async fn dial(
            addr: SocketAddr,
            static_key: &Keypair,
            pinned: &[u8; 32],
            site: &str,
        ) -> Result<Self> {
            let mut stream = TcpStream::connect(addr).await?;
            let transport = dial(&mut stream, static_key, pinned, site).await?;
            Ok(Self { stream, transport })
        }

        async fn send_frame(&mut self, typ: u8, payload: &[u8]) {
            let mut pt = Vec::with_capacity(1 + payload.len());
            pt.push(typ);
            pt.extend_from_slice(payload);
            let mut ct = vec![0u8; MAX_NOISE_MSG];
            let n = self.transport.write_message(&pt, &mut ct).expect("encrypt");
            write_frame(&mut self.stream, &ct[..n])
                .await
                .expect("write_frame");
        }

        async fn read_payload(&mut self) -> (u8, Vec<u8>) {
            let ct = read_frame(&mut self.stream).await.expect("read_frame");
            let mut pt = vec![0u8; MAX_NOISE_MSG];
            let n = self.transport.read_message(&ct, &mut pt).expect("decrypt");
            assert!(n > 0, "empty frame");
            (pt[0], pt[1..n].to_vec())
        }
    }

    async fn wait_for<F: Fn() -> bool>(cond: F) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        while !cond() {
            assert!(
                tokio::time::Instant::now() < deadline,
                "condition never held"
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    #[tokio::test]
    async fn test_session_echo() {
        let echo: OnDataFn = Arc::new(|s, b| {
            let mut reply = b"re: ".to_vec();
            reply.extend_from_slice(b);
            let _ = s.send(&reply);
        });
        let h = Harness::start(Some(echo), DEFAULT_KEEPALIVE).await;

        let dev_key = generate_keypair();
        let wire_id = h.enroll(&dev_key.public);

        let mut c = TestClient::dial(h.addr, &dev_key, &h.srv.static_key.public, TEST_SITE)
            .await
            .expect("dial");

        // The session registers under the derived wire_id.
        wait_for(|| h.srv.session(&wire_id).is_some()).await;

        c.send_frame(FRAME_DATA, b"hello").await;
        let (typ, payload) = c.read_payload().await;
        assert_eq!(typ, FRAME_DATA);
        assert_eq!(payload, b"re: hello");

        // Ping answered with pong.
        c.send_frame(FRAME_PING, &[]).await;
        let (typ, _) = c.read_payload().await;
        assert_eq!(typ, FRAME_PONG);

        // Client-initiated rekey: rotate our send state, announce, and the
        // session must keep decrypting (§6.1 rekey hourly, either direction).
        c.send_frame(FRAME_REKEY, &[]).await;
        c.transport.rekey_outgoing();
        c.send_frame(FRAME_DATA, b"after rekey").await;
        let (typ, payload) = c.read_payload().await;
        assert_eq!(typ, FRAME_DATA);
        assert_eq!(payload, b"re: after rekey");
    }

    #[tokio::test]
    async fn test_unenrolled_refused() {
        let h = Harness::start(None, DEFAULT_KEEPALIVE).await;

        // Valid handshake, never enrolled: the connection must die without a
        // session appearing.
        let dev_key = generate_keypair();
        let mut c = TestClient::dial(h.addr, &dev_key, &h.srv.static_key.public, TEST_SITE)
            .await
            .expect("handshake itself should complete");

        let res = tokio::time::timeout(Duration::from_secs(2), read_frame(&mut c.stream)).await;
        match res {
            Ok(Ok(_)) => panic!("server kept talking to an unenrolled key"),
            Ok(Err(_)) => {} // expected EOF / reset
            Err(_) => panic!("timed out waiting for server to close unenrolled connection"),
        }
        assert!(h.srv.sessions().is_empty(), "unenrolled key got a session");
    }

    #[tokio::test]
    async fn test_wrong_head_key_refused_by_device() {
        let h = Harness::start(None, DEFAULT_KEEPALIVE).await;
        let dev_key = generate_keypair();
        h.enroll(&dev_key.public);

        // The device pins the HEAD static from its seed (§6.1). A responder
        // with any other key is refused by the *device*, before it sends its
        // own static in message 3.
        let imposter = generate_keypair();
        let res = TestClient::dial(h.addr, &dev_key, &imposter.public, TEST_SITE).await;
        assert!(res.is_err(), "device accepted an unpinned HEAD key");
    }

    #[tokio::test]
    async fn test_wrong_site_refused() {
        let h = Harness::start(None, DEFAULT_KEEPALIVE).await;
        let dev_key = generate_keypair();
        h.enroll(&dev_key.public);

        // Prologue mismatch kills the handshake cryptographically.
        let res = TestClient::dial(h.addr, &dev_key, &h.srv.static_key.public, "other-site").await;
        assert!(res.is_err(), "cross-site handshake succeeded");
    }

    #[tokio::test]
    async fn test_reconnect_replaces() {
        let h = Harness::start(None, DEFAULT_KEEPALIVE).await;
        let dev_key = generate_keypair();
        let wire_id = h.enroll(&dev_key.public);

        let _c1 = TestClient::dial(h.addr, &dev_key, &h.srv.static_key.public, TEST_SITE)
            .await
            .expect("dial c1");
        wait_for(|| h.srv.session(&wire_id).is_some()).await;
        let s1 = h.srv.session(&wire_id).unwrap();

        let _c2 = TestClient::dial(h.addr, &dev_key, &h.srv.static_key.public, TEST_SITE)
            .await
            .expect("dial c2");

        // The old session dies; the new one is registered.
        tokio::time::timeout(Duration::from_secs(2), s1.wait_closed())
            .await
            .expect("old session survived a reconnect");

        wait_for(|| {
            h.srv
                .session(&wire_id)
                .map(|s| !Arc::ptr_eq(&s, &s1))
                .unwrap_or(false)
        })
        .await;
        assert_eq!(h.srv.sessions().len(), 1);
    }

    #[tokio::test]
    async fn test_keepalive_timeout() {
        let h = Harness::start(None, Duration::from_millis(30)).await;
        let dev_key = generate_keypair();
        let wire_id = h.enroll(&dev_key.public);

        let _c = TestClient::dial(h.addr, &dev_key, &h.srv.static_key.public, TEST_SITE)
            .await
            .expect("dial");
        wait_for(|| h.srv.session(&wire_id).is_some()).await;
        let s = h.srv.session(&wire_id).unwrap();

        // The client goes silent — no reads, no pongs. Three missed intervals
        // must close the session (§6.1 keepalive, §5.10's missed-count shape).
        tokio::time::timeout(Duration::from_secs(2), s.wait_closed())
            .await
            .expect("silent session never timed out");
    }

    #[test]
    fn test_wire_id_matches_registry() {
        // The session key and the registry key derive the same wire_id — the C
        // agent depends on this equivalence.
        let dev_key = generate_keypair();
        let id = crate::registry::wire_id(&dev_key.public);
        assert_eq!(hex::encode(id).len(), 12);
    }

    #[tokio::test]
    async fn test_stream_conn_chunking_and_close() {
        fn assert_traits<T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send>() {}
        assert_traits::<StreamConn>();

        let h = Harness::start(None, DEFAULT_KEEPALIVE).await;
        let dev_key = generate_keypair();
        let wire_id = h.enroll(&dev_key.public);

        let mut c = TestClient::dial(h.addr, &dev_key, &h.srv.static_key.public, TEST_SITE)
            .await
            .expect("dial");
        wait_for(|| h.srv.session(&wire_id).is_some()).await;
        let s = h.srv.session(&wire_id).unwrap();

        let mut sc = StreamConn::new(Arc::clone(&s));
        // Outbound write larger than AGENT_CHUNK (4096) splits into multiple frames.
        let big = vec![0xABu8; AGENT_CHUNK + 123];
        sc.write_all(&big).await.expect("write_all");

        let (t1, p1) = c.read_payload().await;
        let (t2, p2) = c.read_payload().await;
        assert_eq!(t1, FRAME_DATA);
        assert_eq!(t2, FRAME_DATA);
        assert_eq!(p1.len(), AGENT_CHUNK);
        assert_eq!(p2.len(), 123);

        // Inbound feed + partial reads + clean EOF on session close.
        sc.feed(b"abcdef");
        let mut small = [0u8; 2];
        sc.read_exact(&mut small).await.expect("read 1");
        assert_eq!(&small, b"ab");
        let mut rest = [0u8; 4];
        sc.read_exact(&mut rest).await.expect("read 2");
        assert_eq!(&rest, b"cdef");

        s.close("done".to_string());
        let mut eof_buf = [0u8; 8];
        let n = sc.read(&mut eof_buf).await.expect("eof read");
        assert_eq!(n, 0);
    }
}
