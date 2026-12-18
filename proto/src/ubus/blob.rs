//! OpenWrt libubox `blob` / `blobmsg` binary encoder and decoder.
//!
//! Wire format: 4-byte big-endian blob headers (bit 31 extended, bits 30-24 id,
//! bits 23-0 length including the header, payload padded to 4 bytes), and
//! blobmsg's name-tagged variant with a 16-bit big-endian name length followed
//! by the NUL-terminated name padded to 4 bytes.

use anyhow::{bail, Result};
use serde_json::{Map, Number, Value};

/// OpenWrt `enum blobmsg_type` values (`libubox/blobmsg.h`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum BlobMsgType {
    Unspec = 0,
    Array = 1,
    Table = 2,
    String = 3,
    Int64 = 4,
    Int32 = 5,
    Int16 = 6,
    Int8 = 7,
    Double = 8,
}

impl BlobMsgType {
    /// OpenWrt aliases `BLOBMSG_TYPE_BOOL = BLOBMSG_TYPE_INT8`.
    pub const BOOL: Self = Self::Int8;
}

// blobmsg value types (blobmsg.h).
const BM_UNSPEC: u8 = BlobMsgType::Unspec as u8;
const BM_ARRAY: u8 = BlobMsgType::Array as u8;
const BM_TABLE: u8 = BlobMsgType::Table as u8;
const BM_STRING: u8 = BlobMsgType::String as u8;
const BM_INT64: u8 = BlobMsgType::Int64 as u8;
const BM_INT32: u8 = BlobMsgType::Int32 as u8;
const BM_INT16: u8 = BlobMsgType::Int16 as u8;
const BM_INT8: u8 = BlobMsgType::Int8 as u8;
const BM_DOUBLE: u8 = BlobMsgType::Double as u8;

pub const BLOB_EXTENDED: u32 = 0x8000_0000;
pub const BLOB_ID_MASK: u32 = 0x7f00_0000;
pub const BLOB_LEN_MASK: u32 = 0x00ff_ffff;

#[inline]
pub fn pad4(n: usize) -> usize {
    (n + 3) & !3
}

/// Appends one plain blob attr (ubus top-level attributes).
pub fn put_attr(buf: &mut Vec<u8>, id: u8, payload: &[u8]) {
    let hdr = ((id as u32) << 24) | ((4 + payload.len()) as u32 & BLOB_LEN_MASK);
    buf.extend_from_slice(&hdr.to_be_bytes());
    buf.extend_from_slice(payload);
    let rem = payload.len() % 4;
    if rem != 0 {
        buf.resize(buf.len() + (4 - rem), 0);
    }
}

pub fn put_attr_string(buf: &mut Vec<u8>, id: u8, s: &str) {
    let mut payload = Vec::with_capacity(s.len() + 1);
    payload.extend_from_slice(s.as_bytes());
    payload.push(0);
    put_attr(buf, id, &payload);
}

pub fn put_attr_u32(buf: &mut Vec<u8>, id: u8, v: u32) {
    put_attr(buf, id, &v.to_be_bytes());
}

/// One parsed blob attribute with owned payload bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attr {
    pub id: u8,
    pub extended: bool,
    pub payload: Vec<u8>,
}

/// Walks a sequence of blob attrs (the payload of a container).
pub fn parse_attrs(mut b: &[u8]) -> Result<Vec<Attr>> {
    let mut out = Vec::new();

    while !b.is_empty() {
        if b.len() < 4 {
            bail!("blob truncated at header");
        }
        let hdr = u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
        let alen = (hdr & BLOB_LEN_MASK) as usize;
        if alen < 4 || alen > b.len() {
            bail!("blob attr length {alen} out of range");
        }
        out.push(Attr {
            id: ((hdr & BLOB_ID_MASK) >> 24) as u8,
            extended: (hdr & BLOB_EXTENDED) != 0,
            payload: b[4..alen].to_vec(),
        });
        let adv = pad4(alen).min(b.len());
        b = &b[adv..];
    }

    Ok(out)
}

/// Appends one extended blobmsg attribute with raw type id, name, and value bytes.
pub fn put_blobmsg_raw(buf: &mut Vec<u8>, typ: u8, name: &str, val: &[u8]) -> Result<()> {
    let name_bytes = name.as_bytes();
    if name_bytes.len() > u16::MAX as usize {
        bail!("blobmsg name length {} exceeds u16", name_bytes.len());
    }

    // blobmsg header: u16 namelen (BE), name, NUL, padded to 4.
    let name_hdr_unpadded = 2 + name_bytes.len() + 1;
    let name_hdr_len = pad4(name_hdr_unpadded);
    let payload_len = name_hdr_len + val.len();
    let total_len = 4 + payload_len;
    if total_len > BLOB_LEN_MASK as usize {
        bail!("blobmsg attribute length {total_len} exceeds 24-bit limit");
    }

    let hdr = BLOB_EXTENDED | ((typ as u32) << 24) | (total_len as u32);
    buf.extend_from_slice(&hdr.to_be_bytes());
    buf.extend_from_slice(&(name_bytes.len() as u16).to_be_bytes());
    buf.extend_from_slice(name_bytes);
    buf.push(0);
    buf.resize(buf.len() + (name_hdr_len - name_hdr_unpadded), 0);
    buf.extend_from_slice(val);

    let rem = payload_len % 4;
    if rem != 0 {
        buf.resize(buf.len() + (4 - rem), 0);
    }

    Ok(())
}

/// Encodes a JSON object into a blobmsg attribute sequence — the payload of
/// `UBUS_ATTR_DATA`.
///
/// JSON values map onto blobmsg the way libubus callers use it: `bool` as
/// `int8`, integers as `int32`/`int64` by size, floats as `double`, nested
/// objects and arrays as tables and arrays, and `null` as `unspec`.
pub fn encode_msg(m: &Map<String, Value>) -> Result<Vec<u8>> {
    let mut keys: Vec<&str> = m.keys().map(String::as_str).collect();
    keys.sort_unstable();

    let mut buf = Vec::new();
    for k in keys {
        put_blobmsg(&mut buf, k, &m[k])?;
    }
    Ok(buf)
}

fn put_blobmsg(buf: &mut Vec<u8>, name: &str, v: &Value) -> Result<()> {
    let (typ, val): (u8, Vec<u8>) = match v {
        Value::Bool(b) => (BM_INT8, vec![u8::from(*b)]),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                if (i32::MIN as i64..=i32::MAX as i64).contains(&i) {
                    (BM_INT32, (i as i32).to_be_bytes().to_vec())
                } else {
                    (BM_INT64, i.to_be_bytes().to_vec())
                }
            } else if let Some(u) = n.as_u64() {
                if u <= i32::MAX as u64 {
                    (BM_INT32, (u as i32).to_be_bytes().to_vec())
                } else {
                    (BM_INT64, u.to_be_bytes().to_vec())
                }
            } else if let Some(f) = n.as_f64() {
                (BM_DOUBLE, f.to_bits().to_be_bytes().to_vec())
            } else {
                bail!("cannot encode number {n} into blobmsg");
            }
        }
        Value::String(s) => {
            let mut bytes = Vec::with_capacity(s.len() + 1);
            bytes.extend_from_slice(s.as_bytes());
            bytes.push(0);
            (BM_STRING, bytes)
        }
        Value::Object(map) => (BM_TABLE, encode_msg(map)?),
        Value::Array(arr) => {
            let mut nested = Vec::new();
            for e in arr {
                put_blobmsg(&mut nested, "", e)?;
            }
            (BM_ARRAY, nested)
        }
        Value::Null => (BM_UNSPEC, Vec::new()),
    };

    put_blobmsg_raw(buf, typ, name, &val)
}

/// Parses a blobmsg attribute sequence into a JSON object.
pub fn decode_msg(b: &[u8]) -> Result<Map<String, Value>> {
    let attrs = parse_attrs(b)?;
    let mut out = Map::with_capacity(attrs.len());
    for a in &attrs {
        let (name, v) = decode_blobmsg(a)?;
        out.insert(name, v);
    }
    Ok(out)
}

fn decode_blobmsg(a: &Attr) -> Result<(String, Value)> {
    if !a.extended {
        bail!("plain blob attr where blobmsg expected");
    }
    if a.payload.len() < 2 {
        bail!("blobmsg header truncated");
    }

    let name_len = u16::from_be_bytes([a.payload[0], a.payload[1]]) as usize;
    let hdr_len = pad4(2 + name_len + 1);
    if hdr_len > a.payload.len() {
        bail!("blobmsg name truncated");
    }

    let name = String::from_utf8_lossy(&a.payload[2..2 + name_len]).into_owned();
    let val = &a.payload[hdr_len..];

    let v = match a.id {
        BM_STRING => {
            if val.is_empty() {
                Value::String(String::new())
            } else {
                Value::String(String::from_utf8_lossy(&val[..val.len() - 1]).into_owned())
            }
        }
        BM_INT8 => Value::Bool(!val.is_empty() && val[0] != 0),
        BM_INT16 => {
            if val.len() < 2 {
                bail!("int16 truncated");
            }
            let n = i16::from_be_bytes([val[0], val[1]]);
            Value::Number(Number::from(n))
        }
        BM_INT32 => {
            if val.len() < 4 {
                bail!("int32 truncated");
            }
            let n = i32::from_be_bytes([val[0], val[1], val[2], val[3]]);
            Value::Number(Number::from(n))
        }
        BM_INT64 => {
            if val.len() < 8 {
                bail!("int64 truncated");
            }
            let n = i64::from_be_bytes(val[..8].try_into().unwrap());
            Value::Number(Number::from(n))
        }
        BM_DOUBLE => {
            if val.len() < 8 {
                bail!("double truncated");
            }
            let f = f64::from_bits(u64::from_be_bytes(val[..8].try_into().unwrap()));
            match Number::from_f64(f) {
                Some(n) => Value::Number(n),
                None => Value::Null,
            }
        }
        BM_TABLE => Value::Object(decode_msg(val)?),
        BM_ARRAY => {
            let attrs = parse_attrs(val)?;
            let mut arr = Vec::with_capacity(attrs.len());
            for e in &attrs {
                let (_, elem) = decode_blobmsg(e)?;
                arr.push(elem);
            }
            Value::Array(arr)
        }
        BM_UNSPEC => Value::Null,
        other => bail!("blobmsg type {other} unknown"),
    };

    Ok((name, v))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn blobmsg_round_trip() {
        let input = json!({
            "str": "value",
            "empty": "",
            "yes": true,
            "no": false,
            "num": 42,
            "neg": -7,
            "big": 1i64 << 40,
            "pi": 3.5,
            "nested": { "inner": "x", "n": 1 },
            "list": ["a", "b"],
        })
        .as_object()
        .unwrap()
        .clone();

        let enc = encode_msg(&input).expect("encode_msg failed");
        let out = decode_msg(&enc).expect("decode_msg failed");

        assert_eq!(out, input);
    }

    #[test]
    fn blobmsg_alignment() {
        // Names of every length mod 4 exercise the header padding.
        for name in ["a", "ab", "abc", "abcd", "abcde"] {
            let mut m = Map::new();
            m.insert(name.to_string(), Value::String("v".to_string()));
            let enc = encode_msg(&m).expect("encode_msg failed");
            assert_eq!(
                enc.len() % 4,
                0,
                "name {name:?}: encoded length {} not 4-aligned",
                enc.len()
            );
            let out = decode_msg(&enc).expect("decode_msg failed");
            assert_eq!(out.get(name), Some(&Value::String("v".to_string())));
        }
    }

    #[test]
    fn decode_refuses_garbage() {
        let cases: &[&[u8]] = &[
            &[0x01],                         // truncated header
            &[0xff, 0xff, 0xff, 0xff],       // absurd length
            &[0x80, 0x00, 0x00, 0x05, 0x00], // extended attr with truncated name header
        ];
        for b in cases {
            assert!(decode_msg(b).is_err(), "accepted {:x?}", b);
        }
    }
}
