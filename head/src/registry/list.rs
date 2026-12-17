use anyhow::{bail, Result};
use blake2::{Blake2s256, Digest};
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};

pub(crate) const WIRES_MAGIC: &[u8; 4] = b"HWWS";
pub(crate) const HEADS_MAGIC: &[u8; 4] = b"HWHS";
pub(crate) const FORMAT_V1: u8 = 1;
const HEADER_LEN: usize = 4 + 1 + 3 + 8 + 8 + 4;
const SIGNATURE_LEN: usize = 64;

/// WireEntry is one line of wires.signed: an authorised device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WireEntry {
    pub wire_id: [u8; 6],
    /// Reserved, zero (§5.10).
    pub flags: u16,
    pub pub_key: [u8; 32],
}

/// HeadEntry is one line of heads.signed: a cluster member (§7.4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadEntry {
    pub head_id: [u8; 6],
    pub pub_key: [u8; 32],
    pub endpoint: String,
}

/// Derives a device identity from its X25519 static public key:
/// `BLAKE2s(static.pub)[0..6]` (§3).
pub fn wire_id(pub_key: &[u8]) -> [u8; 6] {
    let sum = Blake2s256::digest(pub_key);
    let mut id = [0u8; 6];
    id.copy_from_slice(&sum[..6]);
    id
}

/// Returns the 8-byte wire form of the seed's `site_id` string, used in
/// announcements (§5.2) and as the replay binding in signed lists (§5.10).
pub fn site_id8(site_id: &str) -> [u8; 8] {
    let mut hasher = Blake2s256::new();
    hasher.update(b"hw-site:");
    hasher.update(site_id.as_bytes());
    let sum = hasher.finalize();
    let mut out = [0u8; 8];
    out.copy_from_slice(&sum[..8]);
    out
}

/// Renders a `wire_id` the way it appears on a device label and in the
/// approval UI (§5.11): grouped lowercase hex.
pub fn fingerprint(id: [u8; 6]) -> String {
    let h = hex::encode(id);
    format!("{}-{}-{}", &h[0..4], &h[4..8], &h[8..12])
}

/// Produces the signed-over payload of `wires.signed`. Entries are sorted by
/// `wire_id` so issuance is deterministic (§5.10).
pub(crate) fn serialize_wires(site: [u8; 8], version: u64, entries: &[WireEntry]) -> Vec<u8> {
    let mut es = entries.to_vec();
    es.sort_by(|a, b| a.wire_id.cmp(&b.wire_id));

    let mut buf = Vec::with_capacity(HEADER_LEN + es.len() * 40 + SIGNATURE_LEN);
    buf.extend_from_slice(WIRES_MAGIC);
    buf.push(FORMAT_V1);
    buf.extend_from_slice(&[0u8; 3]);
    buf.extend_from_slice(&site);
    buf.extend_from_slice(&version.to_be_bytes());
    buf.extend_from_slice(&(es.len() as u32).to_be_bytes());
    for e in &es {
        buf.extend_from_slice(&e.wire_id);
        buf.extend_from_slice(&e.flags.to_be_bytes());
        buf.extend_from_slice(&e.pub_key);
    }
    buf
}

pub(crate) fn serialize_heads(site: [u8; 8], version: u64, entries: &[HeadEntry]) -> Vec<u8> {
    let mut es = entries.to_vec();
    es.sort_by(|a, b| a.head_id.cmp(&b.head_id));

    let mut buf = Vec::with_capacity(HEADER_LEN + es.len() * 64 + SIGNATURE_LEN);
    buf.extend_from_slice(HEADS_MAGIC);
    buf.push(FORMAT_V1);
    buf.extend_from_slice(&[0u8; 3]);
    buf.extend_from_slice(&site);
    buf.extend_from_slice(&version.to_be_bytes());
    buf.extend_from_slice(&(es.len() as u32).to_be_bytes());
    for e in &es {
        buf.extend_from_slice(&e.head_id);
        buf.extend_from_slice(&e.pub_key);
        buf.extend_from_slice(&(e.endpoint.len() as u16).to_be_bytes());
        buf.extend_from_slice(e.endpoint.as_bytes());
    }
    buf
}

pub(crate) fn sign(key: &SigningKey, mut payload: Vec<u8>) -> Vec<u8> {
    let sig = key.sign(&payload);
    payload.extend_from_slice(&sig.to_bytes());
    payload
}

/// Checks and parses a `wires.signed` blob the way a device does: signature
/// over the literal bytes first, site binding second, version monotonicity
/// third, and only then parse (§5.10). `min_version` is the version the
/// consumer already holds; pass 0 on first contact.
pub fn verify_wires(
    blob: &[u8],
    verify: &VerifyingKey,
    site: [u8; 8],
    min_version: u64,
) -> Result<(Vec<WireEntry>, u64)> {
    let payload = check_envelope(blob, verify, WIRES_MAGIC, site)?;

    let version = u64::from_be_bytes(payload[16..24].try_into().unwrap());
    if version <= min_version && min_version != 0 {
        bail!(
            "wires.signed version {} is not newer than held version {}",
            version,
            min_version
        );
    }

    let count = u32::from_be_bytes(payload[24..28].try_into().unwrap()) as usize;
    let body = &payload[28..];
    const ENTRY_LEN: usize = 6 + 2 + 32;
    if (body.len() as u64) != (count as u64) * (ENTRY_LEN as u64) {
        bail!(
            "wires.signed body is {} bytes, want {} entries",
            body.len(),
            count
        );
    }

    let mut entries = Vec::with_capacity(count);
    for chunk in body.chunks_exact(ENTRY_LEN) {
        let mut wire_id = [0u8; 6];
        wire_id.copy_from_slice(&chunk[0..6]);
        let flags = u16::from_be_bytes([chunk[6], chunk[7]]);
        let mut pub_key = [0u8; 32];
        pub_key.copy_from_slice(&chunk[8..40]);
        entries.push(WireEntry {
            wire_id,
            flags,
            pub_key,
        });
    }
    Ok((entries, version))
}

/// `verify_wires` for the cluster membership list (§7.4).
pub fn verify_heads(
    blob: &[u8],
    verify: &VerifyingKey,
    site: [u8; 8],
    min_version: u64,
) -> Result<(Vec<HeadEntry>, u64)> {
    let payload = check_envelope(blob, verify, HEADS_MAGIC, site)?;

    let version = u64::from_be_bytes(payload[16..24].try_into().unwrap());
    if version <= min_version && min_version != 0 {
        bail!(
            "heads.signed version {} is not newer than held version {}",
            version,
            min_version
        );
    }

    let count = u32::from_be_bytes(payload[24..28].try_into().unwrap());
    let mut body = &payload[28..];

    let mut entries = Vec::with_capacity(count as usize);
    for i in 0..count {
        if body.len() < 6 + 32 + 2 {
            bail!("heads.signed truncated at entry {}", i);
        }
        let mut head_id = [0u8; 6];
        head_id.copy_from_slice(&body[0..6]);
        let mut pub_key = [0u8; 32];
        pub_key.copy_from_slice(&body[6..38]);
        let elen = u16::from_be_bytes([body[38], body[39]]) as usize;
        body = &body[40..];
        if body.len() < elen {
            bail!("heads.signed endpoint truncated at entry {}", i);
        }
        let endpoint = String::from_utf8(body[..elen].to_vec())
            .map_err(|e| anyhow::anyhow!("heads.signed endpoint invalid utf-8 at entry {}: {}", i, e))?;
        body = &body[elen..];
        entries.push(HeadEntry {
            head_id,
            pub_key,
            endpoint,
        });
    }
    if !body.is_empty() {
        bail!("heads.signed has {} trailing bytes", body.len());
    }
    Ok((entries, version))
}

fn check_envelope<'a>(
    blob: &'a [u8],
    verify: &VerifyingKey,
    magic: &[u8; 4],
    site: [u8; 8],
) -> Result<&'a [u8]> {
    if blob.len() < HEADER_LEN + SIGNATURE_LEN {
        bail!(
            "list is {} bytes, shorter than any valid list",
            blob.len()
        );
    }

    let (payload, sig_slice) = blob.split_at(blob.len() - SIGNATURE_LEN);
    let sig_bytes: [u8; SIGNATURE_LEN] = sig_slice.try_into().unwrap();
    let sig = Signature::from_bytes(&sig_bytes);

    // Signature before anything else: nothing below this line runs on
    // unauthenticated input.
    if verify.verify(payload, &sig).is_err() {
        bail!("signature verification failed");
    }

    if &payload[0..4] != magic {
        bail!(
            "magic {:?}, want {:?}",
            String::from_utf8_lossy(&payload[0..4]),
            String::from_utf8_lossy(magic)
        );
    }
    if payload[4] != FORMAT_V1 {
        bail!("format {} unknown", payload[4]);
    }
    if payload[8..16] != site[..] {
        bail!("list is signed for a different site");
    }
    Ok(payload)
}
