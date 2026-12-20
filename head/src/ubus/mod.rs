//! HEAD's async ubus client (design §6.2).
//!
//! The agent relays each session to `ubusd` as a byte stream with no protocol
//! knowledge, so this module implements the async [`Client`] over any
//! `AsyncRead + AsyncWrite + Unpin + Send + 'static` stream, reusing the
//! `blob`/`blobmsg` codec and wire constants from `headwire-proto`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex as StdMutex};

use anyhow::{anyhow, bail, Context, Result};
use serde_json::{Map, Value};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{mpsc, Mutex as AsyncMutex};
use tokio::task::JoinHandle;

pub use headwire_proto::ubus::blob;
pub use headwire_proto::ubus::{
    decode_msg, encode_msg, Object, StatusError, STATUS_CONNECTION_FAILED, STATUS_INVALID_ARGUMENT,
    STATUS_INVALID_COMMAND, STATUS_METHOD_NOT_FOUND, STATUS_NOT_FOUND, STATUS_NOT_SUPPORTED,
    STATUS_NO_DATA, STATUS_OK, STATUS_PERMISSION_DENIED, STATUS_TIMEOUT, STATUS_UNKNOWN_ERROR,
};

use headwire_proto::ubus::blob::{
    parse_attrs, put_attr, put_attr_string, put_attr_u32, Attr, BLOB_LEN_MASK,
};
use headwire_proto::ubus::{
    MAX_CONTAINER_LEN, UBUS_ATTR_DATA as ATTR_DATA, UBUS_ATTR_METHOD as ATTR_METHOD,
    UBUS_ATTR_OBJID as ATTR_OBJ_ID, UBUS_ATTR_OBJPATH as ATTR_OBJ_PATH,
    UBUS_ATTR_STATUS as ATTR_STATUS, UBUS_ATTR_TARGET as ATTR_TARGET,
    UBUS_MSG_ADD_OBJECT as MSG_ADD_OBJECT, UBUS_MSG_DATA as MSG_DATA, UBUS_MSG_HELLO as MSG_HELLO,
    UBUS_MSG_INVOKE as MSG_INVOKE, UBUS_MSG_LOOKUP as MSG_LOOKUP, UBUS_MSG_STATUS as MSG_STATUS,
    UBUS_MSG_SUBSCRIBE as MSG_SUBSCRIBE,
};

/// One asynchronous notification delivered to a ubus subscriber (`UBUS_MSG_INVOKE`).
#[derive(Debug, Clone, PartialEq)]
pub struct UbusNotification {
    pub obj_id: u32,
    pub method: String,
    pub data: Map<String, Value>,
}

struct Message {
    typ: u8,
    seq: u16,
    #[allow(dead_code)]
    peer: u32,
    attrs: Vec<Attr>,
}

struct State {
    seq: u16,
    pending: HashMap<u16, mpsc::Sender<Message>>,
    subscribers: HashMap<u32, mpsc::Sender<UbusNotification>>,
    closed_err: Option<String>,
}

struct Inner {
    writer: AsyncMutex<Option<Box<dyn AsyncWrite + Unpin + Send>>>,
    state: StdMutex<State>,
}

impl Inner {
    fn fail(&self, err: impl Into<String>) {
        let mut state = self.state.lock().unwrap();
        if state.closed_err.is_none() {
            state.closed_err = Some(err.into());
            state.pending.clear();
            state.subscribers.clear();
        }
    }
}

/// One ubus client connection over a byte stream (a session's data channel in
/// production, or a unix socket to a real `ubusd` in tests).
pub struct Client {
    inner: Arc<Inner>,
    reader_task: StdMutex<Option<JoinHandle<()>>>,
}

impl Client {
    /// Completes the connection handshake: `ubusd` greets each client with a
    /// `MSG_HELLO` carrying its peer id, then spawns the background read loop.
    pub async fn connect<S>(stream: S) -> Result<Self>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let (mut reader, writer) = tokio::io::split(stream);

        let hello = read_msg(&mut reader).await.context("ubus hello")?;
        if hello.typ != MSG_HELLO {
            bail!("ubus: first message type {}, want hello", hello.typ);
        }

        let inner = Arc::new(Inner {
            writer: AsyncMutex::new(Some(Box::new(writer))),
            state: StdMutex::new(State {
                seq: 0,
                pending: HashMap::new(),
                subscribers: HashMap::new(),
                closed_err: None,
            }),
        });

        let task_inner = Arc::clone(&inner);
        let handle = tokio::spawn(async move {
            read_loop(reader, task_inner).await;
        });

        Ok(Self {
            inner,
            reader_task: StdMutex::new(Some(handle)),
        })
    }

    /// Closes the client and terminates the background read loop.
    pub fn close(&self) {
        self.inner.fail("client closed");
        if let Some(handle) = self.reader_task.lock().unwrap().take() {
            handle.abort();
        }
        // Dropping the writer closes the write half if it is not currently held.
        if let Ok(mut guard) = self.inner.writer.try_lock() {
            guard.take();
        }
    }

    /// Resolves object paths. An empty path lists all objects.
    pub async fn lookup(&self, path: &str) -> Result<Vec<Object>> {
        let mut attrs = Vec::new();
        if !path.is_empty() {
            put_attr_string(&mut attrs, ATTR_OBJ_PATH, path);
        }

        let mut out = Vec::new();
        self.request(MSG_LOOKUP, 0, &attrs, |m| {
            let mut obj = Object {
                path: String::new(),
                id: 0,
            };
            for a in &m.attrs {
                match a.id {
                    ATTR_OBJ_PATH if !a.payload.is_empty() => {
                        obj.path =
                            String::from_utf8_lossy(&a.payload[..a.payload.len() - 1]).into_owned();
                    }
                    ATTR_OBJ_ID if a.payload.len() >= 4 => {
                        obj.id = u32::from_be_bytes([
                            a.payload[0],
                            a.payload[1],
                            a.payload[2],
                            a.payload[3],
                        ]);
                    }
                    _ => {}
                }
            }
            if obj.id != 0 {
                out.push(obj);
            }
        })
        .await?;

        Ok(out)
    }

    /// Invokes `path.method(args)` and returns the merged reply.
    pub async fn call(
        &self,
        path: &str,
        method: &str,
        args: Map<String, Value>,
    ) -> Result<Map<String, Value>> {
        let objs = self
            .lookup(path)
            .await
            .with_context(|| format!("lookup {path}"))?;
        let Some(first) = objs.first() else {
            return Err(StatusError {
                code: STATUS_NOT_FOUND,
            }
            .into());
        };
        let obj = first.id;

        let data = encode_msg(&args)?;
        let mut attrs = Vec::new();
        put_attr_u32(&mut attrs, ATTR_OBJ_ID, obj);
        put_attr_string(&mut attrs, ATTR_METHOD, method);
        put_attr(&mut attrs, ATTR_DATA, &data);

        let mut reply = Map::new();
        self.request(MSG_INVOKE, obj, &attrs, |m| {
            for a in &m.attrs {
                if a.id != ATTR_DATA {
                    continue;
                }
                if let Ok(part) = decode_msg(&a.payload) {
                    for (k, v) in part {
                        reply.insert(k, v);
                    }
                }
            }
        })
        .await
        .with_context(|| format!("call {path}.{method}"))?;

        Ok(reply)
    }

    /// Subscribes to notifications emitted by the ubus object at `path`.
    ///
    /// Looks up `path` (returning [`StatusError`] with [`STATUS_NOT_FOUND`] if
    /// absent), registers an anonymous subscriber object (`UBUS_MSG_ADD_OBJECT`
    /// with empty attrs), and sends `UBUS_MSG_SUBSCRIBE`. Notifications arrive
    /// on the returned channel as [`UbusNotification`] values.
    pub async fn subscribe(&self, path: &str) -> Result<mpsc::Receiver<UbusNotification>> {
        let objs = self
            .lookup(path)
            .await
            .with_context(|| format!("lookup {path}"))?;
        let Some(first) = objs.first() else {
            return Err(StatusError {
                code: STATUS_NOT_FOUND,
            }
            .into());
        };
        let target_id = first.id;

        let mut sub_id: Option<u32> = None;
        self.request(MSG_ADD_OBJECT, 0, &[], |m| {
            for a in &m.attrs {
                if a.id == ATTR_OBJ_ID && a.payload.len() >= 4 {
                    sub_id = Some(u32::from_be_bytes([
                        a.payload[0],
                        a.payload[1],
                        a.payload[2],
                        a.payload[3],
                    ]));
                }
            }
        })
        .await
        .context("add ubus subscriber")?;

        let sub_id = match sub_id {
            Some(id) if id != 0 => id,
            _ => {
                return Err(StatusError {
                    code: STATUS_NO_DATA,
                }
                .into());
            }
        };

        let (tx, rx) = mpsc::channel(64);
        {
            let mut state = self.inner.state.lock().unwrap();
            if let Some(ref err) = state.closed_err {
                return Err(anyhow!("{err}"));
            }
            state.subscribers.insert(sub_id, tx);
        }

        let mut attrs = Vec::new();
        put_attr_u32(&mut attrs, ATTR_OBJ_ID, sub_id);
        put_attr_u32(&mut attrs, ATTR_TARGET, target_id);
        if let Err(err) = self
            .request(MSG_SUBSCRIBE, 0, &attrs, |_| {})
            .await
            .with_context(|| format!("subscribe {path}"))
        {
            self.inner.state.lock().unwrap().subscribers.remove(&sub_id);
            return Err(err);
        }

        Ok(rx)
    }

    async fn request<F>(&self, typ: u8, peer: u32, attrs: &[u8], mut on_data: F) -> Result<()>
    where
        F: FnMut(&Message),
    {
        let (seq, mut rx) = {
            let mut state = self.inner.state.lock().unwrap();
            if let Some(ref err) = state.closed_err {
                return Err(anyhow!("{err}"));
            }
            state.seq = state.seq.wrapping_add(1);
            let seq = state.seq;
            let (tx, rx) = mpsc::channel(8);
            state.pending.insert(seq, tx);
            (seq, rx)
        };

        // Ensure `seq` is removed from `pending` even if the future is cancelled.
        struct PendingGuard<'a> {
            inner: &'a Inner,
            seq: u16,
        }
        impl Drop for PendingGuard<'_> {
            fn drop(&mut self) {
                self.inner.state.lock().unwrap().pending.remove(&self.seq);
            }
        }
        let _guard = PendingGuard {
            inner: &self.inner,
            seq,
        };

        write_msg(&self.inner, typ, seq, peer, attrs).await?;

        while let Some(m) = rx.recv().await {
            match m.typ {
                MSG_DATA => on_data(&m),
                MSG_STATUS => {
                    for a in &m.attrs {
                        if a.id == ATTR_STATUS && a.payload.len() >= 4 {
                            let code = u32::from_be_bytes([
                                a.payload[0],
                                a.payload[1],
                                a.payload[2],
                                a.payload[3],
                            ]) as i32;
                            if code != STATUS_OK {
                                return Err(StatusError { code }.into());
                            }
                            return Ok(());
                        }
                    }
                    return Ok(());
                }
                _ => {}
            }
        }

        let err = self
            .inner
            .state
            .lock()
            .unwrap()
            .closed_err
            .clone()
            .unwrap_or_else(|| "client closed".to_string());
        Err(anyhow!("{err}"))
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.close();
    }
}

async fn read_loop<R>(mut reader: R, inner: Arc<Inner>)
where
    R: AsyncRead + Unpin,
{
    loop {
        let m = match read_msg(&mut reader).await {
            Ok(m) => m,
            Err(err) => {
                inner.fail(err.to_string());
                return;
            }
        };

        if m.typ == MSG_INVOKE {
            dispatch_notification(&inner, &m);
            continue;
        }

        let tx = {
            let state = inner.state.lock().unwrap();
            state.pending.get(&m.seq).cloned()
        };

        if let Some(tx) = tx {
            match tx.try_send(m) {
                Ok(()) => {}
                Err(mpsc::error::TrySendError::Full(m)) => {
                    inner.fail(format!("reply channel overflow on seq {}", m.seq));
                    return;
                }
                Err(mpsc::error::TrySendError::Closed(_)) => {
                    // Caller dropped its receiver (e.g. cancelled); ignore.
                }
            }
        }
        // Unsolicited traffic (pings, unsubscribed notices) is dropped.
    }
}

fn dispatch_notification(inner: &Inner, m: &Message) {
    let mut obj_id: Option<u32> = None;
    let mut method = String::new();
    let mut data = Map::new();

    for a in &m.attrs {
        match a.id {
            ATTR_OBJ_ID if a.payload.len() >= 4 => {
                obj_id = Some(u32::from_be_bytes([
                    a.payload[0],
                    a.payload[1],
                    a.payload[2],
                    a.payload[3],
                ]));
            }
            ATTR_METHOD => {
                let slice = match a.payload.last() {
                    Some(0) => &a.payload[..a.payload.len() - 1],
                    _ => &a.payload,
                };
                method = String::from_utf8_lossy(slice).into_owned();
            }
            ATTR_DATA if !a.payload.is_empty() => {
                if let Ok(part) = decode_msg(&a.payload) {
                    for (k, v) in part {
                        data.insert(k, v);
                    }
                }
            }
            _ => {}
        }
    }

    let Some(obj_id) = obj_id else {
        return;
    };

    let tx = {
        let state = inner.state.lock().unwrap();
        state.subscribers.get(&obj_id).cloned()
    };

    if let Some(tx) = tx {
        let note = UbusNotification {
            obj_id,
            method,
            data,
        };
        match tx.try_send(note) {
            Ok(()) | Err(mpsc::error::TrySendError::Full(_)) => {}
            Err(mpsc::error::TrySendError::Closed(_)) => {
                inner.state.lock().unwrap().subscribers.remove(&obj_id);
            }
        }
    }
}

/// Wire framing: 8-byte header (version, type, seq BE, peer BE) followed by
/// one container blob attr whose children are the message attributes.
async fn write_msg(inner: &Inner, typ: u8, seq: u16, peer: u32, attrs: &[u8]) -> Result<()> {
    let mut buf = Vec::with_capacity(12 + attrs.len());
    buf.push(0); // version
    buf.push(typ);
    buf.extend_from_slice(&seq.to_be_bytes());
    buf.extend_from_slice(&peer.to_be_bytes());
    buf.extend_from_slice(&((4 + attrs.len()) as u32).to_be_bytes()); // container, id 0
    buf.extend_from_slice(attrs);

    let mut guard = inner.writer.lock().await;
    let Some(writer) = guard.as_mut() else {
        bail!("client closed");
    };
    writer.write_all(&buf).await?;
    writer.flush().await?;
    Ok(())
}

async fn read_msg<R>(reader: &mut R) -> Result<Message>
where
    R: AsyncRead + Unpin,
{
    let mut hdr = [0u8; 12];
    reader.read_exact(&mut hdr).await?;

    if hdr[0] != 0 {
        bail!("ubus message version {}", hdr[0]);
    }

    let cont_len =
        (u32::from_be_bytes([hdr[8], hdr[9], hdr[10], hdr[11]]) & BLOB_LEN_MASK) as usize;
    if !(4..=MAX_CONTAINER_LEN).contains(&cont_len) {
        bail!("ubus container length {cont_len} out of range");
    }

    let mut body = vec![0u8; cont_len - 4];
    reader.read_exact(&mut body).await?;

    let attrs = parse_attrs(&body)?;

    Ok(Message {
        typ: hdr[1],
        seq: u16::from_be_bytes([hdr[2], hdr[3]]),
        peer: u32::from_be_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]),
        attrs,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    async fn write_raw_msg<W: AsyncWrite + Unpin>(
        w: &mut W,
        typ: u8,
        seq: u16,
        peer: u32,
        attrs: &[u8],
    ) {
        let mut buf = Vec::with_capacity(12 + attrs.len());
        buf.push(0);
        buf.push(typ);
        buf.extend_from_slice(&seq.to_be_bytes());
        buf.extend_from_slice(&peer.to_be_bytes());
        buf.extend_from_slice(&((4 + attrs.len()) as u32).to_be_bytes());
        buf.extend_from_slice(attrs);
        w.write_all(&buf).await.unwrap();
        w.flush().await.unwrap();
    }

    #[tokio::test]
    async fn client_lookup_and_call() {
        let (client_io, mut server_io) = tokio::io::duplex(4096);

        let server = tokio::spawn(async move {
            // Send HELLO
            write_raw_msg(&mut server_io, MSG_HELLO, 0, 1, &[]).await;

            // Handle LOOKUP
            let req = read_msg(&mut server_io).await.unwrap();
            assert_eq!(req.typ, MSG_LOOKUP);
            let mut data = Vec::new();
            put_attr_string(&mut data, ATTR_OBJ_PATH, "hwtest");
            put_attr_u32(&mut data, ATTR_OBJ_ID, 0x42);
            write_raw_msg(&mut server_io, MSG_DATA, req.seq, 0, &data).await;
            let mut status = Vec::new();
            put_attr_u32(&mut status, ATTR_STATUS, 0);
            write_raw_msg(&mut server_io, MSG_STATUS, req.seq, 0, &status).await;

            // Handle INVOKE
            let req = read_msg(&mut server_io).await.unwrap();
            assert_eq!(req.typ, MSG_INVOKE);
            assert_eq!(req.peer, 0x42);
            let data_attr = req.attrs.iter().find(|a| a.id == ATTR_DATA).unwrap();
            let args = decode_msg(&data_attr.payload).unwrap();
            assert_eq!(args.get("msg"), Some(&json!("hello")));

            let mut reply_map = Map::new();
            reply_map.insert("echo".to_string(), json!("hello"));
            let enc = encode_msg(&reply_map).unwrap();
            let mut resp = Vec::new();
            put_attr(&mut resp, ATTR_DATA, &enc);
            write_raw_msg(&mut server_io, MSG_DATA, req.seq, 0x42, &resp).await;
            write_raw_msg(&mut server_io, MSG_STATUS, req.seq, 0x42, &status).await;
        });

        let client = Client::connect(client_io).await.unwrap();
        let mut args = Map::new();
        args.insert("msg".to_string(), json!("hello"));
        let reply = client.call("hwtest", "echo", args).await.unwrap();
        assert_eq!(reply.get("echo"), Some(&json!("hello")));

        client.close();
        server.await.unwrap();
    }

    #[tokio::test]
    async fn client_status_error() {
        let (client_io, mut server_io) = tokio::io::duplex(4096);

        let server = tokio::spawn(async move {
            write_raw_msg(&mut server_io, MSG_HELLO, 0, 1, &[]).await;
            let req = read_msg(&mut server_io).await.unwrap();
            let mut status = Vec::new();
            put_attr_u32(&mut status, ATTR_STATUS, STATUS_PERMISSION_DENIED as u32);
            write_raw_msg(&mut server_io, MSG_STATUS, req.seq, 0, &status).await;
        });

        let client = Client::connect(client_io).await.unwrap();
        let err = client.lookup("restricted").await.unwrap_err();
        let st = err
            .downcast_ref::<StatusError>()
            .expect("expected StatusError");
        assert_eq!(st.code, STATUS_PERMISSION_DENIED);
        assert_eq!(st.to_string(), "ubus: permission denied");

        client.close();
        server.await.unwrap();
    }

    #[tokio::test]
    async fn client_subscribe_and_notifications() {
        let (client_io, mut server_io) = tokio::io::duplex(8192);

        let server = tokio::spawn(async move {
            write_raw_msg(&mut server_io, MSG_HELLO, 0, 1, &[]).await;

            let mut ok = Vec::new();
            put_attr_u32(&mut ok, ATTR_STATUS, 0);

            // 1. Lookup for absent object returns empty (STATUS_NOT_FOUND).
            let req = read_msg(&mut server_io).await.unwrap();
            assert_eq!(req.typ, MSG_LOOKUP);
            write_raw_msg(&mut server_io, MSG_STATUS, req.seq, 0, &ok).await;

            // 2. Lookup for "headwire.fabric" returns target_id = 0x55.
            let req = read_msg(&mut server_io).await.unwrap();
            assert_eq!(req.typ, MSG_LOOKUP);
            let mut ldata = Vec::new();
            put_attr_string(&mut ldata, ATTR_OBJ_PATH, "headwire.fabric");
            put_attr_u32(&mut ldata, ATTR_OBJ_ID, 0x55);
            write_raw_msg(&mut server_io, MSG_DATA, req.seq, 0, &ldata).await;
            write_raw_msg(&mut server_io, MSG_STATUS, req.seq, 0, &ok).await;

            // 3. Anonymous subscriber ADD_OBJECT with empty attrs -> sub_id = 0x99.
            let req = read_msg(&mut server_io).await.unwrap();
            assert_eq!(req.typ, MSG_ADD_OBJECT);
            assert!(req.attrs.is_empty());
            let mut add_data = Vec::new();
            put_attr_u32(&mut add_data, ATTR_OBJ_ID, 0x99);
            write_raw_msg(&mut server_io, MSG_DATA, req.seq, 0, &add_data).await;
            write_raw_msg(&mut server_io, MSG_STATUS, req.seq, 0, &ok).await;

            // 4. SUBSCRIBE with OBJID=0x99, TARGET=0x55.
            let req = read_msg(&mut server_io).await.unwrap();
            assert_eq!(req.typ, MSG_SUBSCRIBE);
            let sub_attr = req.attrs.iter().find(|a| a.id == ATTR_OBJ_ID).unwrap();
            let tgt_attr = req.attrs.iter().find(|a| a.id == ATTR_TARGET).unwrap();
            assert_eq!(
                u32::from_be_bytes(sub_attr.payload[..4].try_into().unwrap()),
                0x99
            );
            assert_eq!(
                u32::from_be_bytes(tgt_attr.payload[..4].try_into().unwrap()),
                0x55
            );
            write_raw_msg(&mut server_io, MSG_STATUS, req.seq, 0, &ok).await;

            // 5. Push two notifications (MSG_INVOKE addressed to 0x99).
            let mut note1 = Map::new();
            note1.insert("port".to_string(), json!("lan2"));
            let enc1 = encode_msg(&note1).unwrap();
            let mut inv1 = Vec::new();
            put_attr_u32(&mut inv1, ATTR_OBJ_ID, 0x99);
            put_attr_string(&mut inv1, ATTR_METHOD, "pending_wire");
            put_attr(&mut inv1, ATTR_DATA, &enc1);
            write_raw_msg(&mut server_io, MSG_INVOKE, 1, 0x55, &inv1).await;

            let mut note2 = Map::new();
            note2.insert("message".to_string(), json!("rogue dhcp"));
            let enc2 = encode_msg(&note2).unwrap();
            let mut inv2 = Vec::new();
            put_attr_u32(&mut inv2, ATTR_OBJ_ID, 0x99);
            put_attr_string(&mut inv2, ATTR_METHOD, "alert");
            put_attr(&mut inv2, ATTR_DATA, &enc2);
            write_raw_msg(&mut server_io, MSG_INVOKE, 2, 0x55, &inv2).await;

            // 6. Verify client stays healthy for subsequent lookup even after receiver drops.
            let req = read_msg(&mut server_io).await.unwrap();
            assert_eq!(req.typ, MSG_LOOKUP);
            write_raw_msg(&mut server_io, MSG_DATA, req.seq, 0, &ldata).await;
            write_raw_msg(&mut server_io, MSG_STATUS, req.seq, 0, &ok).await;
        });

        let client = Client::connect(client_io).await.unwrap();

        // Missing path returns STATUS_NOT_FOUND.
        let err = client.subscribe("headwire.missing").await.unwrap_err();
        let st = err.downcast_ref::<StatusError>().unwrap();
        assert_eq!(st.code, STATUS_NOT_FOUND);

        let mut rx = client.subscribe("headwire.fabric").await.unwrap();
        let n1 = rx.recv().await.unwrap();
        assert_eq!(n1.obj_id, 0x99);
        assert_eq!(n1.method, "pending_wire");
        assert_eq!(n1.data.get("port"), Some(&json!("lan2")));

        let n2 = rx.recv().await.unwrap();
        assert_eq!(n2.obj_id, 0x99);
        assert_eq!(n2.method, "alert");
        assert_eq!(n2.data.get("message"), Some(&json!("rogue dhcp")));

        drop(rx);
        let objs = client.lookup("headwire.fabric").await.unwrap();
        assert_eq!(objs.len(), 1);
        assert_eq!(objs[0].id, 0x55);

        client.close();
        server.await.unwrap();
    }

    #[tokio::test]
    async fn real_ubusd_subscribe_and_notify() {
        use std::process::{Command, Stdio};
        use std::time::Duration;

        let has_ubusd = Command::new("ubusd")
            .arg("-h")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok();
        if !has_ubusd {
            eprintln!("skipping real_ubusd_subscribe_and_notify: ubusd not in PATH");
            return;
        }

        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("ubus.sock");

        let ubusd = Command::new("ubusd")
            .arg("-s")
            .arg(&sock)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn ubusd");

        struct KillOnDrop(std::process::Child);
        impl Drop for KillOnDrop {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        let _guard = KillOnDrop(ubusd);

        for _ in 0..50 {
            if sock.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(sock.exists(), "ubusd did not create {}", sock.display());

        let mut provider = headwire_proto::ubus::UbusConn::connect(&sock).expect("provider");
        let obj_id = provider
            .add_object("headwire.sub_test", &[])
            .expect("add_object");

        let stream = tokio::net::UnixStream::connect(&sock)
            .await
            .expect("async connect");
        let client = Client::connect(stream).await.expect("ubus hello");
        let mut rx = client
            .subscribe("headwire.sub_test")
            .await
            .expect("subscribe");

        let mut payload = Map::new();
        payload.insert("message".to_string(), json!("hello-from-ubusd"));
        provider
            .notify(obj_id, "alert", &payload)
            .expect("provider notify");

        let note = tokio::time::timeout(Duration::from_secs(3), rx.recv())
            .await
            .expect("timed out waiting for notification")
            .expect("notification channel closed");
        assert_eq!(note.method, "alert");
        assert_eq!(note.data.get("message"), Some(&json!("hello-from-ubusd")));

        client.close();
    }
}
