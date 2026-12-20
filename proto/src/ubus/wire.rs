//! Synchronous pure-Rust OpenWrt `ubusd` wire protocol client and object
//! provider over `std::os::unix::net::UnixStream`.
//!
//! Wire format verified against OpenWrt `ubus` (`ubusmsg.h`, `libubus-obj.c`,
//! `libubus-req.c`, `ubusd_obj.c`, `ubusd_proto.c`).

use std::collections::VecDeque;
use std::io::{ErrorKind, Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use serde_json::{Map, Value};

use crate::ubus::blob::{
    decode_msg, encode_msg, parse_attrs, put_attr, put_attr_string, put_attr_u32, put_blobmsg_raw,
    Attr, BlobMsgType, BLOB_LEN_MASK,
};

// Message types from ubusmsg.h.
pub const UBUS_MSG_HELLO: u8 = 0;
pub const UBUS_MSG_STATUS: u8 = 1;
pub const UBUS_MSG_DATA: u8 = 2;
pub const UBUS_MSG_PING: u8 = 3;
pub const UBUS_MSG_LOOKUP: u8 = 4;
pub const UBUS_MSG_INVOKE: u8 = 5;
pub const UBUS_MSG_ADD_OBJECT: u8 = 6;
pub const UBUS_MSG_REMOVE_OBJECT: u8 = 7;
pub const UBUS_MSG_SUBSCRIBE: u8 = 8;
pub const UBUS_MSG_UNSUBSCRIBE: u8 = 9;
pub const UBUS_MSG_NOTIFY: u8 = 10;
pub const UBUS_MSG_MONITOR: u8 = 11;

// Top-level ubus attribute tags from ubusmsg.h.
pub const UBUS_ATTR_UNSPEC: u8 = 0;
pub const UBUS_ATTR_STATUS: u8 = 1;
pub const UBUS_ATTR_OBJPATH: u8 = 2;
pub const UBUS_ATTR_OBJID: u8 = 3;
pub const UBUS_ATTR_METHOD: u8 = 4;
pub const UBUS_ATTR_OBJTYPE: u8 = 5;
pub const UBUS_ATTR_SIGNATURE: u8 = 6;
pub const UBUS_ATTR_DATA: u8 = 7;
pub const UBUS_ATTR_TARGET: u8 = 8;
pub const UBUS_ATTR_ACTIVE: u8 = 9;
pub const UBUS_ATTR_NO_REPLY: u8 = 10;
pub const UBUS_ATTR_SUBSCRIBERS: u8 = 11;
pub const UBUS_ATTR_USER: u8 = 12;
pub const UBUS_ATTR_GROUP: u8 = 13;

/// Maximum accepted ubus container length (1 MiB).
pub const MAX_CONTAINER_LEN: usize = 1 << 20;

// Status codes (ubusmsg.h). Zero is success.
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
pub const STATUS_NO_MEMORY: i32 = 11;
pub const STATUS_PARSE_ERROR: i32 = 12;
pub const STATUS_SYSTEM_ERROR: i32 = 13;

/// Non-zero ubus status: the bus worked, the call did not.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("{}", status_message(*.code))]
pub struct StatusError {
    pub code: i32,
}

pub fn status_message(code: i32) -> String {
    match code {
        STATUS_INVALID_COMMAND => "ubus: invalid command".to_string(),
        STATUS_INVALID_ARGUMENT => "ubus: invalid argument".to_string(),
        STATUS_METHOD_NOT_FOUND => "ubus: method not found".to_string(),
        STATUS_NOT_FOUND => "ubus: not found".to_string(),
        STATUS_NO_DATA => "ubus: no data".to_string(),
        STATUS_PERMISSION_DENIED => "ubus: permission denied".to_string(),
        STATUS_TIMEOUT => "ubus: timeout".to_string(),
        STATUS_NOT_SUPPORTED => "ubus: not supported".to_string(),
        STATUS_UNKNOWN_ERROR => "ubus: unknown error".to_string(),
        STATUS_CONNECTION_FAILED => "ubus: connection failed".to_string(),
        STATUS_NO_MEMORY => "ubus: no memory".to_string(),
        STATUS_PARSE_ERROR => "ubus: parse error".to_string(),
        STATUS_SYSTEM_ERROR => "ubus: system error".to_string(),
        other => format!("ubus: status {other}"),
    }
}

/// 8-byte `struct ubus_msghdr` wire header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UbusMsgHdr {
    pub version: u8,
    pub typ: u8,
    pub seq: u16,
    pub peer: u32,
}

/// Decoded raw ubus wire message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawMessage {
    pub hdr: UbusMsgHdr,
    pub attrs: Vec<Attr>,
}

/// One lookup result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Object {
    pub path: String,
    pub id: u32,
}

/// One method argument specification for `UBUS_ATTR_SIGNATURE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArgSpec {
    pub name: &'static str,
    pub typ: BlobMsgType,
}

/// One method specification for `UbusConn::add_object`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MethodSpec {
    pub name: &'static str,
    pub args: &'static [ArgSpec],
}

/// One incoming `UBUS_MSG_INVOKE` delivered by `ubusd` to a registered object.
#[derive(Debug, Clone, PartialEq)]
pub struct InvokeRequest {
    pub seq: u16,
    pub peer: u32,
    pub obj_id: u32,
    pub method: String,
    pub args: Map<String, Value>,
    pub no_reply: bool,
    pub user: Option<String>,
    pub group: Option<String>,
}

/// Next unsolicited message read from `ubusd`.
#[derive(Debug, Clone, PartialEq)]
pub enum Incoming {
    Invoke(InvokeRequest),
    Other(RawMessage),
}

/// Encode a ubus wire message: 8-byte `ubus_msghdr` + 4-byte container header + attrs.
pub fn encode_wire_msg(typ: u8, seq: u16, peer: u32, attrs: &[u8]) -> Vec<u8> {
    let mut buf = Vec::with_capacity(12 + attrs.len());
    buf.push(0); // version
    buf.push(typ);
    buf.extend_from_slice(&seq.to_be_bytes());
    buf.extend_from_slice(&peer.to_be_bytes());
    buf.extend_from_slice(&((4 + attrs.len()) as u32).to_be_bytes()); // container, id 0
    buf.extend_from_slice(attrs);
    buf
}

/// Read one ubus wire message synchronously from `r`.
pub fn read_wire_msg<R: Read>(r: &mut R) -> Result<RawMessage> {
    let mut hdr = [0u8; 12];
    r.read_exact(&mut hdr)?;

    if hdr[0] != 0 {
        bail!("ubus message version {}", hdr[0]);
    }

    let cont_len =
        (u32::from_be_bytes([hdr[8], hdr[9], hdr[10], hdr[11]]) & BLOB_LEN_MASK) as usize;
    if !(4..=MAX_CONTAINER_LEN).contains(&cont_len) {
        bail!("ubus container length {cont_len} out of range");
    }

    let mut body = vec![0u8; cont_len - 4];
    r.read_exact(&mut body)?;

    let attrs = parse_attrs(&body)?;

    Ok(RawMessage {
        hdr: UbusMsgHdr {
            version: hdr[0],
            typ: hdr[1],
            seq: u16::from_be_bytes([hdr[2], hdr[3]]),
            peer: u32::from_be_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]),
        },
        attrs,
    })
}

/// Synchronous ubus connection supporting both client RPCs (`lookup`, `call`)
/// and object hosting (`add_object`, `recv_invoke`, `reply_data`, `reply_status`).
pub struct UbusConn {
    stream: UnixStream,
    peer_id: u32,
    seq: u16,
    queued: VecDeque<Incoming>,
}

impl UbusConn {
    /// Connects to `ubusd` at `path` and completes the `UBUS_MSG_HELLO` handshake.
    pub fn connect(path: &Path) -> Result<Self> {
        let stream = UnixStream::connect(path)
            .with_context(|| format!("connect ubus socket {}", path.display()))?;
        Self::from_stream(stream)
    }

    /// Wraps an already-connected `UnixStream` and completes `UBUS_MSG_HELLO`.
    pub fn from_stream(mut stream: UnixStream) -> Result<Self> {
        let hello = read_wire_msg(&mut stream).context("ubus hello")?;
        if hello.hdr.typ != UBUS_MSG_HELLO {
            bail!("ubus: first message type {}, want hello", hello.hdr.typ);
        }
        Ok(Self {
            stream,
            peer_id: hello.hdr.peer,
            seq: 0,
            queued: VecDeque::new(),
        })
    }

    /// Underlying socket file descriptor (for `poll(2)` / event loops).
    pub fn raw_fd(&self) -> RawFd {
        self.stream.as_raw_fd()
    }

    /// Client peer id assigned by `ubusd` in `UBUS_MSG_HELLO`.
    pub fn peer_id(&self) -> u32 {
        self.peer_id
    }

    /// Sets the socket read timeout.
    pub fn set_read_timeout(&self, dur: Option<Duration>) -> Result<()> {
        self.stream
            .set_read_timeout(dur)
            .context("set ubus read timeout")
    }

    /// Sets the socket write timeout.
    pub fn set_write_timeout(&self, dur: Option<Duration>) -> Result<()> {
        self.stream
            .set_write_timeout(dur)
            .context("set ubus write timeout")
    }

    /// Resolves object paths. An empty path lists all objects.
    pub fn lookup(&mut self, path: &str) -> Result<Vec<Object>> {
        let mut attrs = Vec::new();
        if !path.is_empty() {
            put_attr_string(&mut attrs, UBUS_ATTR_OBJPATH, path);
        }

        let mut out = Vec::new();
        self.request(UBUS_MSG_LOOKUP, 0, &attrs, |m| {
            let mut obj = Object {
                path: String::new(),
                id: 0,
            };
            for a in &m.attrs {
                match a.id {
                    UBUS_ATTR_OBJPATH => {
                        obj.path = attr_cstr(&a.payload);
                    }
                    UBUS_ATTR_OBJID => {
                        if let Some(id) = attr_u32(&a.payload) {
                            obj.id = id;
                        }
                    }
                    _ => {}
                }
            }
            if obj.id != 0 {
                out.push(obj);
            }
        })?;

        Ok(out)
    }

    /// Invokes `path.method(args)` and returns the merged reply object.
    pub fn call(
        &mut self,
        path: &str,
        method: &str,
        args: Map<String, Value>,
    ) -> Result<Map<String, Value>> {
        let objs = self
            .lookup(path)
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
        put_attr_u32(&mut attrs, UBUS_ATTR_OBJID, obj);
        put_attr_string(&mut attrs, UBUS_ATTR_METHOD, method);
        put_attr(&mut attrs, UBUS_ATTR_DATA, &data);

        let mut reply = Map::new();
        self.request(UBUS_MSG_INVOKE, obj, &attrs, |m| {
            for a in &m.attrs {
                if a.id != UBUS_ATTR_DATA {
                    continue;
                }
                if let Ok(part) = decode_msg(&a.payload) {
                    for (k, v) in part {
                        reply.insert(k, v);
                    }
                }
            }
        })
        .with_context(|| format!("call {path}.{method}"))?;

        Ok(reply)
    }

    /// Registers a ubus object at `path` with the given method signatures and
    /// returns the assigned `obj_id`.
    ///
    /// Pass an empty `path` (or call [`Self::add_subscriber`]) to register an
    /// anonymous subscriber object with no path or signature, matching
    /// `libubus`'s `ubus_register_subscriber`.
    pub fn add_object(&mut self, path: &str, methods: &[MethodSpec]) -> Result<u32> {
        let mut attrs = Vec::new();
        if !path.is_empty() {
            let mut sig = Vec::new();
            for m in methods {
                let mut policy = Vec::new();
                for arg in m.args {
                    put_blobmsg_raw(
                        &mut policy,
                        BlobMsgType::Int32 as u8,
                        arg.name,
                        &(arg.typ as u32).to_be_bytes(),
                    )?;
                }
                put_blobmsg_raw(&mut sig, BlobMsgType::Table as u8, m.name, &policy)?;
            }
            put_attr_string(&mut attrs, UBUS_ATTR_OBJPATH, path);
            put_attr(&mut attrs, UBUS_ATTR_SIGNATURE, &sig);
        }

        let mut obj_id: Option<u32> = None;
        self.request(UBUS_MSG_ADD_OBJECT, 0, &attrs, |m| {
            for a in &m.attrs {
                if a.id == UBUS_ATTR_OBJID {
                    if let Some(id) = attr_u32(&a.payload) {
                        obj_id = Some(id);
                    }
                }
            }
        })
        .with_context(|| format!("add_object {path}"))?;

        match obj_id {
            Some(id) if id != 0 => Ok(id),
            _ => Err(StatusError {
                code: STATUS_NO_DATA,
            }
            .into()),
        }
    }

    /// Registers an anonymous ubus subscriber object and returns its `obj_id`
    /// (`libubus-sub.c` / `ubusd_obj.c`).
    pub fn add_subscriber(&mut self) -> Result<u32> {
        self.add_object("", &[])
    }

    /// Unregisters a previously added ubus object.
    pub fn remove_object(&mut self, obj_id: u32) -> Result<()> {
        let mut attrs = Vec::new();
        put_attr_u32(&mut attrs, UBUS_ATTR_OBJID, obj_id);
        self.request(UBUS_MSG_REMOVE_OBJECT, 0, &attrs, |_| {})
            .with_context(|| format!("remove_object {obj_id}"))
    }

    /// Subscribes `subscriber_obj_id` (owned by this connection) to notifications
    /// emitted by `target_obj_id` (`UBUS_MSG_SUBSCRIBE`, `libubus-sub.c` / `ubusd_proto.c`).
    ///
    /// Notifications from `target_obj_id` arrive as [`Incoming::Invoke`] messages
    /// addressed to `subscriber_obj_id`.
    pub fn subscribe(&mut self, subscriber_obj_id: u32, target_obj_id: u32) -> Result<()> {
        let mut attrs = Vec::new();
        put_attr_u32(&mut attrs, UBUS_ATTR_OBJID, subscriber_obj_id);
        put_attr_u32(&mut attrs, UBUS_ATTR_TARGET, target_obj_id);
        self.request(UBUS_MSG_SUBSCRIBE, 0, &attrs, |_| {})
            .with_context(|| format!("subscribe {subscriber_obj_id} -> {target_obj_id}"))
    }

    /// Removes a subscription previously created with [`Self::subscribe`]
    /// (`UBUS_MSG_UNSUBSCRIBE`).
    pub fn unsubscribe(&mut self, subscriber_obj_id: u32, target_obj_id: u32) -> Result<()> {
        let mut attrs = Vec::new();
        put_attr_u32(&mut attrs, UBUS_ATTR_OBJID, subscriber_obj_id);
        put_attr_u32(&mut attrs, UBUS_ATTR_TARGET, target_obj_id);
        self.request(UBUS_MSG_UNSUBSCRIBE, 0, &attrs, |_| {})
            .with_context(|| format!("unsubscribe {subscriber_obj_id} -> {target_obj_id}"))
    }

    /// Emits a fire-and-forget notification from `obj_id` (owned by this
    /// connection) to all subscribers (`UBUS_MSG_NOTIFY` with
    /// `UBUS_ATTR_NO_REPLY = 1`, matching `ubus_notify(..., -1)`).
    pub fn notify(&mut self, obj_id: u32, method: &str, data: &Map<String, Value>) -> Result<()> {
        let encoded = encode_msg(data)?;
        let mut attrs = Vec::new();
        put_attr_u32(&mut attrs, UBUS_ATTR_OBJID, obj_id);
        put_attr_string(&mut attrs, UBUS_ATTR_METHOD, method);
        put_attr(&mut attrs, UBUS_ATTR_DATA, &encoded);
        put_attr(&mut attrs, UBUS_ATTR_NO_REPLY, &[1]);

        self.seq = self.seq.wrapping_add(1);
        let seq = self.seq;
        self.write_msg(UBUS_MSG_NOTIFY, seq, obj_id, &attrs)
            .with_context(|| format!("notify {obj_id}.{method}"))
    }

    /// Reads the next incoming message from `ubusd` (draining any queued
    /// unsolicited messages that arrived during an earlier RPC first).
    pub fn read_message(&mut self) -> Result<Incoming> {
        if let Some(inc) = self.queued.pop_front() {
            return Ok(inc);
        }
        let msg = read_wire_msg(&mut self.stream)?;
        raw_to_incoming(msg)
    }

    /// Waits for the next `UBUS_MSG_INVOKE` message, skipping non-invoke
    /// unsolicited messages. Returns `Ok(None)` on clean EOF.
    pub fn recv_invoke(&mut self) -> Result<Option<InvokeRequest>> {
        loop {
            match self.read_message() {
                Ok(Incoming::Invoke(req)) => return Ok(Some(req)),
                Ok(Incoming::Other(_)) => continue,
                Err(e) => {
                    if let Some(io_err) = e.downcast_ref::<std::io::Error>() {
                        if io_err.kind() == ErrorKind::UnexpectedEof {
                            return Ok(None);
                        }
                    }
                    return Err(e);
                }
            }
        }
    }

    /// Sends one `UBUS_MSG_DATA` reply frame for an incoming invoke request.
    pub fn reply_data(&mut self, req: &InvokeRequest, data: &Map<String, Value>) -> Result<()> {
        if req.no_reply {
            return Ok(());
        }
        let encoded = encode_msg(data)?;
        let mut attrs = Vec::new();
        put_attr_u32(&mut attrs, UBUS_ATTR_OBJID, req.obj_id);
        put_attr(&mut attrs, UBUS_ATTR_DATA, &encoded);
        self.write_msg(UBUS_MSG_DATA, req.seq, req.peer, &attrs)
    }

    /// Sends the final `UBUS_MSG_STATUS` completion frame for an incoming
    /// invoke request.
    pub fn reply_status(&mut self, req: &InvokeRequest, status: i32) -> Result<()> {
        if req.no_reply {
            return Ok(());
        }
        let mut attrs = Vec::new();
        put_attr_u32(&mut attrs, UBUS_ATTR_STATUS, status as u32);
        put_attr_u32(&mut attrs, UBUS_ATTR_OBJID, req.obj_id);
        self.write_msg(UBUS_MSG_STATUS, req.seq, req.peer, &attrs)
    }

    fn write_msg(&mut self, typ: u8, seq: u16, peer: u32, attrs: &[u8]) -> Result<()> {
        let buf = encode_wire_msg(typ, seq, peer, attrs);
        self.stream.write_all(&buf)?;
        self.stream.flush()?;
        Ok(())
    }

    fn request<F>(&mut self, typ: u8, peer: u32, attrs: &[u8], mut on_data: F) -> Result<()>
    where
        F: FnMut(&RawMessage),
    {
        self.seq = self.seq.wrapping_add(1);
        let seq = self.seq;
        self.write_msg(typ, seq, peer, attrs)?;

        loop {
            let m = read_wire_msg(&mut self.stream)?;
            if m.hdr.seq == seq {
                match m.hdr.typ {
                    UBUS_MSG_DATA => {
                        on_data(&m);
                        continue;
                    }
                    UBUS_MSG_STATUS => {
                        for a in &m.attrs {
                            if a.id == UBUS_ATTR_STATUS {
                                if let Some(raw) = attr_u32(&a.payload) {
                                    let code = raw as i32;
                                    if code != STATUS_OK {
                                        return Err(StatusError { code }.into());
                                    }
                                    return Ok(());
                                }
                            }
                        }
                        return Ok(());
                    }
                    _ => {}
                }
            }
            // Buffer any interleaved invoke or unsolicited message for later.
            self.queued.push_back(raw_to_incoming(m)?);
        }
    }
}

fn raw_to_incoming(m: RawMessage) -> Result<Incoming> {
    if m.hdr.typ != UBUS_MSG_INVOKE {
        return Ok(Incoming::Other(m));
    }

    let mut obj_id: Option<u32> = None;
    let mut method: Option<String> = None;
    let mut args = Map::new();
    let mut no_reply = false;
    let mut user = None;
    let mut group = None;

    for a in &m.attrs {
        match a.id {
            UBUS_ATTR_OBJID => {
                obj_id = attr_u32(&a.payload);
            }
            UBUS_ATTR_METHOD => {
                method = Some(attr_cstr(&a.payload));
            }
            UBUS_ATTR_DATA => {
                if !a.payload.is_empty() {
                    args = decode_msg(&a.payload)?;
                }
            }
            UBUS_ATTR_NO_REPLY => {
                no_reply = !a.payload.is_empty() && a.payload[0] != 0;
            }
            UBUS_ATTR_USER => {
                user = Some(attr_cstr(&a.payload));
            }
            UBUS_ATTR_GROUP => {
                group = Some(attr_cstr(&a.payload));
            }
            _ => {}
        }
    }

    Ok(Incoming::Invoke(InvokeRequest {
        seq: m.hdr.seq,
        peer: m.hdr.peer,
        obj_id: obj_id.unwrap_or(0),
        method: method.unwrap_or_default(),
        args,
        no_reply,
        user,
        group,
    }))
}

fn attr_u32(payload: &[u8]) -> Option<u32> {
    if payload.len() >= 4 {
        Some(u32::from_be_bytes([
            payload[0], payload[1], payload[2], payload[3],
        ]))
    } else {
        None
    }
}

fn attr_cstr(payload: &[u8]) -> String {
    let slice = match payload.last() {
        Some(0) => &payload[..payload.len() - 1],
        _ => payload,
    };
    String::from_utf8_lossy(slice).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::thread;

    fn write_raw<W: Write>(w: &mut W, typ: u8, seq: u16, peer: u32, attrs: &[u8]) {
        let buf = encode_wire_msg(typ, seq, peer, attrs);
        w.write_all(&buf).unwrap();
        w.flush().unwrap();
    }

    #[test]
    fn sync_lookup_call_and_provider_mock() {
        let (client_sock, mut server_sock) = UnixStream::pair().unwrap();

        let server = thread::spawn(move || {
            // Send HELLO
            write_raw(&mut server_sock, UBUS_MSG_HELLO, 0, 7, &[]);

            // Expect ADD_OBJECT
            let add = read_wire_msg(&mut server_sock).unwrap();
            assert_eq!(add.hdr.typ, UBUS_MSG_ADD_OBJECT);
            let path = add
                .attrs
                .iter()
                .find(|a| a.id == UBUS_ATTR_OBJPATH)
                .unwrap();
            assert_eq!(attr_cstr(&path.payload), "headwire.test");
            let sig = add
                .attrs
                .iter()
                .find(|a| a.id == UBUS_ATTR_SIGNATURE)
                .unwrap();
            let decoded_sig = decode_msg(&sig.payload).unwrap();
            assert_eq!(
                decoded_sig.get("echo"),
                Some(&json!({ "msg": BlobMsgType::String as i32 }))
            );

            let mut data = Vec::new();
            put_attr_u32(&mut data, UBUS_ATTR_OBJID, 0x1234);
            put_attr_u32(&mut data, UBUS_ATTR_OBJTYPE, 0x5678);
            write_raw(&mut server_sock, UBUS_MSG_DATA, add.hdr.seq, 0, &data);
            let mut ok = Vec::new();
            put_attr_u32(&mut ok, UBUS_ATTR_STATUS, 0);
            write_raw(&mut server_sock, UBUS_MSG_STATUS, add.hdr.seq, 0, &ok);

            // Send an incoming INVOKE to the provider
            let mut inv_args = Map::new();
            inv_args.insert("msg".to_string(), json!("ping"));
            let inv_data = encode_msg(&inv_args).unwrap();
            let mut inv = Vec::new();
            put_attr_u32(&mut inv, UBUS_ATTR_OBJID, 0x1234);
            put_attr_string(&mut inv, UBUS_ATTR_METHOD, "echo");
            put_attr(&mut inv, UBUS_ATTR_DATA, &inv_data);
            write_raw(&mut server_sock, UBUS_MSG_INVOKE, 99, 42, &inv);

            // Read provider's DATA + STATUS reply
            let rep_data = read_wire_msg(&mut server_sock).unwrap();
            assert_eq!(rep_data.hdr.typ, UBUS_MSG_DATA);
            assert_eq!(rep_data.hdr.seq, 99);
            assert_eq!(rep_data.hdr.peer, 42);
            let rep_obj = rep_data
                .attrs
                .iter()
                .find(|a| a.id == UBUS_ATTR_OBJID)
                .unwrap();
            assert_eq!(attr_u32(&rep_obj.payload), Some(0x1234));
            let rep_payload = rep_data
                .attrs
                .iter()
                .find(|a| a.id == UBUS_ATTR_DATA)
                .unwrap();
            assert_eq!(
                decode_msg(&rep_payload.payload).unwrap().get("echo"),
                Some(&json!("ping"))
            );

            let rep_status = read_wire_msg(&mut server_sock).unwrap();
            assert_eq!(rep_status.hdr.typ, UBUS_MSG_STATUS);
            assert_eq!(rep_status.hdr.seq, 99);
            assert_eq!(rep_status.hdr.peer, 42);
            let st_attr = rep_status
                .attrs
                .iter()
                .find(|a| a.id == UBUS_ATTR_STATUS)
                .unwrap();
            assert_eq!(attr_u32(&st_attr.payload), Some(0));
        });

        let mut conn = UbusConn::from_stream(client_sock).unwrap();
        assert_eq!(conn.peer_id(), 7);
        const ECHO_ARGS: &[ArgSpec] = &[ArgSpec {
            name: "msg",
            typ: BlobMsgType::String,
        }];
        const METHODS: &[MethodSpec] = &[MethodSpec {
            name: "echo",
            args: ECHO_ARGS,
        }];
        let obj_id = conn.add_object("headwire.test", METHODS).unwrap();
        assert_eq!(obj_id, 0x1234);

        let req = conn.recv_invoke().unwrap().unwrap();
        assert_eq!(req.obj_id, 0x1234);
        assert_eq!(req.method, "echo");
        assert_eq!(req.args.get("msg"), Some(&json!("ping")));

        let mut out = Map::new();
        out.insert("echo".to_string(), req.args["msg"].clone());
        conn.reply_data(&req, &out).unwrap();
        conn.reply_status(&req, STATUS_OK).unwrap();

        // Clean EOF returns Ok(None)
        server.join().unwrap();
        assert!(conn.recv_invoke().unwrap().is_none());
    }

    #[test]
    fn real_ubusd_end_to_end() {
        use std::process::{Command, Stdio};

        let has_ubusd = Command::new("ubusd")
            .arg("-h")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok();
        let has_ubus = Command::new("ubus")
            .arg("-h")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok();
        if !has_ubusd || !has_ubus {
            eprintln!("skipping real_ubusd_end_to_end: ubusd/ubus not in PATH");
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

        // Wait for socket to appear
        for _ in 0..50 {
            if sock.exists() {
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        assert!(sock.exists(), "ubusd did not create {}", sock.display());

        let mut provider = UbusConn::connect(&sock).expect("provider connect");
        const ECHO_ARGS: &[ArgSpec] = &[
            ArgSpec {
                name: "msg",
                typ: BlobMsgType::String,
            },
            ArgSpec {
                name: "count",
                typ: BlobMsgType::Int32,
            },
        ];
        const METHODS: &[MethodSpec] = &[
            MethodSpec {
                name: "echo",
                args: ECHO_ARGS,
            },
            MethodSpec {
                name: "ping",
                args: &[],
            },
        ];
        let obj_id = provider
            .add_object("headwire.proto_test", METHODS)
            .expect("add_object");
        assert_ne!(obj_id, 0);

        // Serve invokes on a background thread (3 calls: CLI echo, UbusConn echo, UbusConn unknown)
        let provider_thread = thread::spawn(move || {
            for _ in 0..3 {
                let req = provider.recv_invoke().unwrap().unwrap();
                match req.method.as_str() {
                    "echo" => {
                        let mut out = Map::new();
                        if let Some(v) = req.args.get("msg") {
                            out.insert("echo".to_string(), v.clone());
                        }
                        if let Some(v) = req.args.get("count") {
                            out.insert("count".to_string(), v.clone());
                        }
                        provider.reply_data(&req, &out).unwrap();
                        provider.reply_status(&req, STATUS_OK).unwrap();
                    }
                    "ping" => {
                        let mut out = Map::new();
                        out.insert("pong".to_string(), json!(true));
                        provider.reply_data(&req, &out).unwrap();
                        provider.reply_status(&req, STATUS_OK).unwrap();
                    }
                    _ => {
                        provider
                            .reply_status(&req, STATUS_METHOD_NOT_FOUND)
                            .unwrap();
                    }
                }
            }
            provider
        });

        // 1. Verify `ubus list -v headwire.proto_test` sees our object and method signatures
        let list_out = Command::new("ubus")
            .arg("-s")
            .arg(&sock)
            .args(["list", "-v", "headwire.proto_test"])
            .output()
            .expect("run ubus list");
        assert!(
            list_out.status.success(),
            "ubus list failed: {}",
            String::from_utf8_lossy(&list_out.stderr)
        );
        let list_str = String::from_utf8_lossy(&list_out.stdout);
        assert!(
            list_str.contains("'headwire.proto_test'"),
            "got:\n{list_str}"
        );
        assert!(list_str.contains("\"echo\""), "got:\n{list_str}");
        assert!(list_str.contains("\"msg\":\"String\""), "got:\n{list_str}");
        assert!(
            list_str.contains("\"count\":\"Integer\""),
            "got:\n{list_str}"
        );
        assert!(list_str.contains("\"ping\""), "got:\n{list_str}");

        // 2. Verify `ubus call` invokes our pure-Rust provider and gets JSON back
        let call_out = Command::new("ubus")
            .arg("-s")
            .arg(&sock)
            .args([
                "call",
                "headwire.proto_test",
                "echo",
                r#"{"msg":"hello-ubusd","count":3}"#,
            ])
            .output()
            .expect("run ubus call");
        assert!(
            call_out.status.success(),
            "ubus call failed: {}",
            String::from_utf8_lossy(&call_out.stderr)
        );
        let cli_json: Value =
            serde_json::from_slice(&call_out.stdout).expect("parse ubus call JSON");
        assert_eq!(cli_json["echo"], json!("hello-ubusd"));
        assert_eq!(cli_json["count"], json!(3));

        // 3. Verify `UbusConn::lookup` + `UbusConn::call` against real ubusd + pure-Rust provider
        let mut client = UbusConn::connect(&sock).expect("client connect");
        let objs = client.lookup("headwire.proto_test").expect("lookup");
        assert_eq!(objs.len(), 1);
        assert_eq!(objs[0].path, "headwire.proto_test");
        assert_eq!(objs[0].id, obj_id);

        let mut args = Map::new();
        args.insert("msg".to_string(), json!("from-rust"));
        args.insert("count".to_string(), json!(42));
        let reply = client
            .call("headwire.proto_test", "echo", args)
            .expect("UbusConn::call echo");
        assert_eq!(reply.get("echo"), Some(&json!("from-rust")));
        assert_eq!(reply.get("count"), Some(&json!(42)));

        // 4. Unknown method returns STATUS_METHOD_NOT_FOUND
        let err = client
            .call("headwire.proto_test", "nope", Map::new())
            .unwrap_err();
        let st = err.downcast_ref::<StatusError>().expect("StatusError");
        assert_eq!(st.code, STATUS_METHOD_NOT_FOUND);

        // 5. remove_object unregisters from ubusd
        let mut provider = provider_thread.join().unwrap();
        provider.remove_object(obj_id).expect("remove_object");
        let err = client.lookup("headwire.proto_test").unwrap_err();
        let st = err.downcast_ref::<StatusError>().expect("StatusError");
        assert_eq!(st.code, STATUS_NOT_FOUND);
    }

    #[test]
    fn subscribe_unsubscribe_and_notify_mock() {
        let (client_sock, mut server_sock) = UnixStream::pair().unwrap();

        let server = thread::spawn(move || {
            write_raw(&mut server_sock, UBUS_MSG_HELLO, 0, 11, &[]);

            // Expect anonymous ADD_OBJECT (add_subscriber)
            let add = read_wire_msg(&mut server_sock).unwrap();
            assert_eq!(add.hdr.typ, UBUS_MSG_ADD_OBJECT);
            assert!(add.attrs.is_empty());
            let mut data = Vec::new();
            put_attr_u32(&mut data, UBUS_ATTR_OBJID, 0x200);
            write_raw(&mut server_sock, UBUS_MSG_DATA, add.hdr.seq, 0, &data);
            let mut ok = Vec::new();
            put_attr_u32(&mut ok, UBUS_ATTR_STATUS, 0);
            write_raw(&mut server_sock, UBUS_MSG_STATUS, add.hdr.seq, 0, &ok);

            // Expect SUBSCRIBE
            let sub = read_wire_msg(&mut server_sock).unwrap();
            assert_eq!(sub.hdr.typ, UBUS_MSG_SUBSCRIBE);
            assert_eq!(sub.hdr.peer, 0);
            assert_eq!(
                attr_u32(
                    &sub.attrs
                        .iter()
                        .find(|a| a.id == UBUS_ATTR_OBJID)
                        .unwrap()
                        .payload
                ),
                Some(0x200)
            );
            assert_eq!(
                attr_u32(
                    &sub.attrs
                        .iter()
                        .find(|a| a.id == UBUS_ATTR_TARGET)
                        .unwrap()
                        .payload
                ),
                Some(0x100)
            );
            write_raw(&mut server_sock, UBUS_MSG_STATUS, sub.hdr.seq, 0, &ok);

            // Expect NOTIFY (no_reply = 1, peer = obj_id)
            let ntf = read_wire_msg(&mut server_sock).unwrap();
            assert_eq!(ntf.hdr.typ, UBUS_MSG_NOTIFY);
            assert_eq!(ntf.hdr.peer, 0x200);
            assert_eq!(
                attr_u32(
                    &ntf.attrs
                        .iter()
                        .find(|a| a.id == UBUS_ATTR_OBJID)
                        .unwrap()
                        .payload
                ),
                Some(0x200)
            );
            assert_eq!(
                attr_cstr(
                    &ntf.attrs
                        .iter()
                        .find(|a| a.id == UBUS_ATTR_METHOD)
                        .unwrap()
                        .payload
                ),
                "peer.up"
            );
            let nr = ntf
                .attrs
                .iter()
                .find(|a| a.id == UBUS_ATTR_NO_REPLY)
                .unwrap();
            assert_eq!(nr.payload, vec![1]);
            let ndata = ntf.attrs.iter().find(|a| a.id == UBUS_ATTR_DATA).unwrap();
            assert_eq!(
                decode_msg(&ndata.payload).unwrap().get("port"),
                Some(&json!("lan1"))
            );

            // Expect UNSUBSCRIBE
            let unsub = read_wire_msg(&mut server_sock).unwrap();
            assert_eq!(unsub.hdr.typ, UBUS_MSG_UNSUBSCRIBE);
            assert_eq!(unsub.hdr.peer, 0);
            assert_eq!(
                attr_u32(
                    &unsub
                        .attrs
                        .iter()
                        .find(|a| a.id == UBUS_ATTR_OBJID)
                        .unwrap()
                        .payload
                ),
                Some(0x200)
            );
            assert_eq!(
                attr_u32(
                    &unsub
                        .attrs
                        .iter()
                        .find(|a| a.id == UBUS_ATTR_TARGET)
                        .unwrap()
                        .payload
                ),
                Some(0x100)
            );
            write_raw(&mut server_sock, UBUS_MSG_STATUS, unsub.hdr.seq, 0, &ok);
        });

        let mut conn = UbusConn::from_stream(client_sock).unwrap();
        let sub_id = conn.add_subscriber().unwrap();
        assert_eq!(sub_id, 0x200);
        conn.subscribe(sub_id, 0x100).unwrap();

        let mut payload = Map::new();
        payload.insert("port".to_string(), json!("lan1"));
        conn.notify(sub_id, "peer.up", &payload).unwrap();

        conn.unsubscribe(sub_id, 0x100).unwrap();
        server.join().unwrap();
    }

    #[test]
    fn real_ubusd_subscribe_and_notify() {
        use std::process::{Command, Stdio};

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
            thread::sleep(Duration::from_millis(20));
        }
        assert!(sock.exists(), "ubusd did not create {}", sock.display());

        let mut provider = UbusConn::connect(&sock).expect("provider connect");
        let target_id = provider
            .add_object("headwire.notify_test", &[])
            .expect("add_object");

        let mut subscriber = UbusConn::connect(&sock).expect("subscriber connect");
        let sub_id = subscriber.add_subscriber().expect("add_subscriber");
        let looked_up = subscriber
            .lookup("headwire.notify_test")
            .expect("lookup target");
        assert_eq!(looked_up[0].id, target_id);

        subscriber
            .subscribe(sub_id, target_id)
            .expect("subscribe to target");

        // ubusd notifies provider that it now has active subscribers.
        provider
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        match provider.read_message().expect("read active notify") {
            Incoming::Other(raw) => {
                assert_eq!(raw.hdr.typ, UBUS_MSG_NOTIFY);
                let active = raw
                    .attrs
                    .iter()
                    .find(|a| a.id == UBUS_ATTR_ACTIVE)
                    .expect("UBUS_ATTR_ACTIVE");
                assert_eq!(active.payload, vec![1]);
            }
            other => panic!("expected UBUS_MSG_NOTIFY active=1, got {other:?}"),
        }

        // Provider emits notification -> subscriber receives it as Invoke with no_reply=true.
        let mut data = Map::new();
        data.insert("wire_id".to_string(), json!("010203040506"));
        data.insert("port".to_string(), json!("lan2"));
        provider
            .notify(target_id, "peer.pending", &data)
            .expect("notify");

        subscriber
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let req = subscriber
            .recv_invoke()
            .expect("recv_invoke")
            .expect("notification invoke");
        assert_eq!(req.obj_id, sub_id);
        assert_eq!(req.method, "peer.pending");
        assert!(req.no_reply);
        assert_eq!(req.args.get("wire_id"), Some(&json!("010203040506")));
        assert_eq!(req.args.get("port"), Some(&json!("lan2")));

        // Unsubscribe -> provider receives active=0 and subsequent notify is not delivered.
        subscriber
            .unsubscribe(sub_id, target_id)
            .expect("unsubscribe");
        match provider.read_message().expect("read inactive notify") {
            Incoming::Other(raw) => {
                assert_eq!(raw.hdr.typ, UBUS_MSG_NOTIFY);
                let active = raw
                    .attrs
                    .iter()
                    .find(|a| a.id == UBUS_ATTR_ACTIVE)
                    .expect("UBUS_ATTR_ACTIVE");
                assert_eq!(active.payload, vec![0]);
            }
            other => panic!("expected UBUS_MSG_NOTIFY active=0, got {other:?}"),
        }

        provider
            .notify(target_id, "peer.after_unsub", &data)
            .expect("notify after unsub");
        subscriber
            .set_read_timeout(Some(Duration::from_millis(150)))
            .unwrap();
        assert!(subscriber.read_message().is_err());
    }
}
