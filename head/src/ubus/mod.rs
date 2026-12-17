//! HEAD's async ubus client (design §6.2).
//!
//! The agent relays each session to `ubusd` as a byte stream with no protocol
//! knowledge, so this module implements the ubus wire protocol on the HEAD
//! side: `blob`/`blobmsg` encoding, message framing, and an async [`Client`]
//! over any `AsyncRead + AsyncWrite + Unpin + Send + 'static` stream.

pub mod blob;

use std::collections::HashMap;
use std::sync::{Arc, Mutex as StdMutex};

use anyhow::{anyhow, bail, Context, Result};
use serde_json::{Map, Value};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{mpsc, Mutex as AsyncMutex};
use tokio::task::JoinHandle;

pub use blob::{decode_msg, encode_msg};

use blob::{parse_attrs, put_attr, put_attr_string, put_attr_u32, Attr, BLOB_LEN_MASK};

// Message types from ubusmsg.h.
const MSG_HELLO: u8 = 0;
const MSG_STATUS: u8 = 1;
const MSG_DATA: u8 = 2;
#[allow(dead_code)]
const MSG_PING: u8 = 3;
const MSG_LOOKUP: u8 = 4;
const MSG_INVOKE: u8 = 5;
#[allow(dead_code)]
const MSG_ADD_OBJECT: u8 = 6;
#[allow(dead_code)]
const MSG_REMOVE_OBJ: u8 = 7;
#[allow(dead_code)]
const MSG_SUBSCRIBE: u8 = 8;
#[allow(dead_code)]
const MSG_UNSUBSCRIBE: u8 = 9;
#[allow(dead_code)]
const MSG_NOTIFY: u8 = 10;
#[allow(dead_code)]
const MSG_MONITOR: u8 = 11;

// Top-level ubus attribute tags from ubusmsg.h.
const ATTR_STATUS: u8 = 1;
const ATTR_OBJ_PATH: u8 = 2;
const ATTR_OBJ_ID: u8 = 3;
const ATTR_METHOD: u8 = 4;
#[allow(dead_code)]
const ATTR_OBJ_TYPE: u8 = 5;
#[allow(dead_code)]
const ATTR_SIGNATURE: u8 = 6;
const ATTR_DATA: u8 = 7;
#[allow(dead_code)]
const ATTR_ACTIVE: u8 = 9;
#[allow(dead_code)]
const ATTR_NO_REPLY: u8 = 10;
#[allow(dead_code)]
const ATTR_USER: u8 = 12;
#[allow(dead_code)]
const ATTR_GROUP: u8 = 13;

/// Maximum accepted ubus container length (1 MiB).
const MAX_CONTAINER_LEN: usize = 1 << 20;

// Status codes (ubus.h). Zero is success; the rest matter mostly for telling
// "no such object" from "the object said no".
pub const STATUS_OK: i32 = 0;
pub const STATUS_INVALID_COMMAND: i32 = 1;
pub const STATUS_INVALID_ARGUMENT: i32 = 2;
pub const STATUS_METHOD_NOT_FOUND: i32 = 3;
pub const STATUS_NOT_FOUND: i32 = 4;
pub const STATUS_NO_DATA: i32 = 5;
pub const STATUS_PERMISSION_DENIED: i32 = 6;
pub const STATUS_TIMEOUT: i32 = 7;
pub const STATUS_NOT_SUPPORTED: i32 = 8;
pub const STATUS_UNKNOWN_ERROR: i32 = 9;
pub const STATUS_CONNECTION_FAILED: i32 = 10;

/// Non-zero ubus status: the bus worked, the call did not.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("{}", status_message(*.code))]
pub struct StatusError {
    pub code: i32,
}

fn status_message(code: i32) -> String {
    match code {
        STATUS_INVALID_COMMAND => "ubus: invalid command".to_string(),
        STATUS_INVALID_ARGUMENT => "ubus: invalid argument".to_string(),
        STATUS_METHOD_NOT_FOUND => "ubus: method not found".to_string(),
        STATUS_NOT_FOUND => "ubus: not found".to_string(),
        STATUS_NO_DATA => "ubus: no data".to_string(),
        STATUS_PERMISSION_DENIED => "ubus: permission denied".to_string(),
        STATUS_TIMEOUT => "ubus: timeout".to_string(),
        STATUS_NOT_SUPPORTED => "ubus: not supported".to_string(),
        other => format!("ubus: status {other}"),
    }
}

/// One lookup result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Object {
    pub path: String,
    pub id: u32,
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
                    ATTR_OBJ_PATH => {
                        if !a.payload.is_empty() {
                            obj.path = String::from_utf8_lossy(&a.payload[..a.payload.len() - 1])
                                .into_owned();
                        }
                    }
                    ATTR_OBJ_ID => {
                        if a.payload.len() >= 4 {
                            obj.id = u32::from_be_bytes([
                                a.payload[0],
                                a.payload[1],
                                a.payload[2],
                                a.payload[3],
                            ]);
                        }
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
        // Unsolicited traffic (notifications, pings) is dropped.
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

    let cont_len = (u32::from_be_bytes([hdr[8], hdr[9], hdr[10], hdr[11]]) & BLOB_LEN_MASK) as usize;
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
        let st = err.downcast_ref::<StatusError>().expect("expected StatusError");
        assert_eq!(st.code, STATUS_PERMISSION_DENIED);
        assert_eq!(st.to_string(), "ubus: permission denied");

        client.close();
        server.await.unwrap();
    }
}
