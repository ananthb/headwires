//! Signed membership lists (`wires.signed` and `heads.signed`, design §5.10, §7.4).
//!
//! Wire format (format 1, big-endian):
//! - `wires.signed`:
//!   `"HWWS" || format(u8=1) || pad([0;3]) || site_id([u8;8]) || version(u64) || count(u32)`
//!   `|| count * (wire_id([u8;6]) || flags(u16) || pub_key([u8;32]))`
//!   `|| ed25519_sig([u8;64])`
//! - `heads.signed`:
//!   `"HWHS" || format(u8=1) || pad([0;3]) || site_id([u8;8]) || version(u64) || count(u32)`
//!   `|| count * (head_id([u8;6]) || pub_key([u8;32]) || endpoint_len(u16) || endpoint_utf8)`
//!   `|| ed25519_sig([u8;64])`

use anyhow::{bail, Context, Result};
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};

pub const WIRES_MAGIC: &[u8; 4] = b"HWWS";
pub const HEADS_MAGIC: &[u8; 4] = b"HWHS";
pub const FORMAT_V1: u8 = 1;

const HEADER_LEN: usize = 4 + 1 + 3 + 8 + 8 + 4;
const SIGNATURE_LEN: usize = 64;

/// One line of `wires.signed`: an authorised device (§5.10).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WireEntry {
    pub wire_id: [u8; 6],
    /// Reserved, zero (§5.10).
    pub flags: u16,
    pub pub_key: [u8; 32],
}

/// One line of `heads.signed`: a cluster member (§7.4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadEntry {
    pub head_id: [u8; 6],
    pub pub_key: [u8; 32],
    pub endpoint: String,
}

/// Produces the signed-over payload of `wires.signed`. Entries are sorted by
/// `wire_id` so issuance is deterministic (§5.10).
pub fn serialize_wires(site: [u8; 8], version: u64, entries: &[WireEntry]) -> Vec<u8> {
    let mut es = entries.to_vec();
    es.sort_by_key(|a| a.wire_id);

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

/// Produces the signed-over payload of `heads.signed`. Entries are sorted by
/// `head_id` so issuance is deterministic (§7.4).
pub fn serialize_heads(site: [u8; 8], version: u64, entries: &[HeadEntry]) -> Vec<u8> {
    let mut es = entries.to_vec();
    es.sort_by_key(|a| a.head_id);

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

/// Appends the raw 64-byte Ed25519 signature over `payload`.
pub fn sign(key: &SigningKey, mut payload: Vec<u8>) -> Vec<u8> {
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
    for chunk in body.as_chunks::<ENTRY_LEN>().0 {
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

/// Convenience wrapper around [`verify_wires`] accepting a raw 32-byte Ed25519
/// verifying key.
pub fn verify_wires_bytes(
    blob: &[u8],
    verify_key: &[u8; 32],
    site: [u8; 8],
    min_version: u64,
) -> Result<(Vec<WireEntry>, u64)> {
    let vk = VerifyingKey::from_bytes(verify_key).context("invalid ed25519 verifying key")?;
    verify_wires(blob, &vk, site, min_version)
}

/// [`verify_wires`] for the cluster membership list (`heads.signed`, §7.4).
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
        let endpoint = String::from_utf8(body[..elen].to_vec()).map_err(|e| {
            anyhow::anyhow!("heads.signed endpoint invalid utf-8 at entry {}: {}", i, e)
        })?;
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

/// Convenience wrapper around [`verify_heads`] accepting a raw 32-byte Ed25519
/// verifying key.
pub fn verify_heads_bytes(
    blob: &[u8],
    verify_key: &[u8; 32],
    site: [u8; 8],
    min_version: u64,
) -> Result<(Vec<HeadEntry>, u64)> {
    let vk = VerifyingKey::from_bytes(verify_key).context("invalid ed25519 verifying key")?;
    verify_heads(blob, &vk, site, min_version)
}

fn check_envelope<'a>(
    blob: &'a [u8],
    verify: &VerifyingKey,
    magic: &[u8; 4],
    site: [u8; 8],
) -> Result<&'a [u8]> {
    if blob.len() < HEADER_LEN + SIGNATURE_LEN {
        bail!("list is {} bytes, shorter than any valid list", blob.len());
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::id::{site_id8, wire_id};

    fn test_signing_key(seed: u8) -> SigningKey {
        SigningKey::from_bytes(&[seed; 32])
    }

    #[test]
    fn wires_sign_verify_round_trip_and_sorting() {
        let sk = test_signing_key(0x11);
        let vk_bytes = sk.verifying_key().to_bytes();
        let site = site_id8("alpha-site");

        let pk1 = [0xaa; 32];
        let pk2 = [0xbb; 32];
        let e1 = WireEntry {
            wire_id: wire_id(&pk1),
            flags: 0,
            pub_key: pk1,
        };
        let e2 = WireEntry {
            wire_id: wire_id(&pk2),
            flags: 0,
            pub_key: pk2,
        };

        // Pass in both orders; serialized bytes must be identical.
        let blob_a = sign(&sk, serialize_wires(site, 7, &[e1.clone(), e2.clone()]));
        let blob_b = sign(&sk, serialize_wires(site, 7, &[e2.clone(), e1.clone()]));
        assert_eq!(blob_a, blob_b);

        let (entries, ver) = verify_wires_bytes(&blob_a, &vk_bytes, site, 0).unwrap();
        assert_eq!(ver, 7);
        assert_eq!(entries.len(), 2);
        assert!(entries[0].wire_id < entries[1].wire_id);

        // Monotonicity check: holding 7 refuses 7 and 6, holding 6 accepts 7.
        assert!(verify_wires_bytes(&blob_a, &vk_bytes, site, 7).is_err());
        assert!(verify_wires_bytes(&blob_a, &vk_bytes, site, 8).is_err());
        let (_, ver2) = verify_wires_bytes(&blob_a, &vk_bytes, site, 6).unwrap();
        assert_eq!(ver2, 7);
    }

    #[test]
    fn heads_sign_verify_round_trip() {
        let sk = test_signing_key(0x22);
        let vk_bytes = sk.verifying_key().to_bytes();
        let site = site_id8("beta-site");

        let h1 = HeadEntry {
            head_id: [1, 2, 3, 4, 5, 6],
            pub_key: [0x33; 32],
            endpoint: "[fd00::1]:7788".to_string(),
        };
        let blob = sign(&sk, serialize_heads(site, 3, std::slice::from_ref(&h1)));

        let (entries, ver) = verify_heads_bytes(&blob, &vk_bytes, site, 0).unwrap();
        assert_eq!(ver, 3);
        assert_eq!(entries, vec![h1]);

        // Cross-type rejection: heads blob rejected by verify_wires.
        assert!(verify_wires_bytes(&blob, &vk_bytes, site, 0).is_err());
    }

    #[test]
    fn rejects_tampering_wrong_site_wrong_key_and_truncation() {
        let sk = test_signing_key(0x44);
        let other_sk = test_signing_key(0x55);
        let site = site_id8("site-one");

        let blob = sign(&sk, serialize_wires(site, 1, &[]));
        assert!(verify_wires(&blob, &other_sk.verifying_key(), site, 0).is_err());
        assert!(verify_wires(&blob, &sk.verifying_key(), site_id8("site-two"), 0).is_err());
        assert!(verify_wires(&blob[..10], &sk.verifying_key(), site, 0).is_err());

        let mut flipped = blob.clone();
        flipped[0] ^= 0xff;
        assert!(verify_wires(&flipped, &sk.verifying_key(), site, 0).is_err());
    }
}
