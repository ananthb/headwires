//! Device and site identity derivation (§3, §5.2, §5.10, §5.11).

use blake2::{Blake2s256, Digest};

/// Derives a device identity from its X25519 static public key:
/// `BLAKE2s(static.pub)[0..6]` (§3).
pub fn wire_id(pub_key: &[u8]) -> [u8; 6] {
    let sum = Blake2s256::digest(pub_key);
    let mut id = [0u8; 6];
    id.copy_from_slice(&sum[..6]);
    id
}

/// Returns the 8-byte wire form of the seed's `site_id` string, used in
/// announcements (§5.2), Noise prologues (§6.1), and as the replay binding in
/// signed lists (§5.10).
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
/// approval UI (§5.11): grouped lowercase hex (`xxxx-xxxx-xxxx`).
pub fn fingerprint(id: [u8; 6]) -> String {
    let h = hex::encode(id);
    format!("{}-{}-{}", &h[0..4], &h[4..8], &h[8..12])
}

/// Derives a deterministic Raft `node_id` from a 6-byte `wire_id` using
/// big-endian byte order, clamping `0` to `1` so the result is always `>= 1`.
pub fn node_id_from_wire_id(wire_id: [u8; 6]) -> u64 {
    let id = ((wire_id[0] as u64) << 40)
        | ((wire_id[1] as u64) << 32)
        | ((wire_id[2] as u64) << 24)
        | ((wire_id[3] as u64) << 16)
        | ((wire_id[4] as u64) << 8)
        | (wire_id[5] as u64);
    if id == 0 {
        1
    } else {
        id
    }
}

/// Parses a 12-hex-character `wire_id` string and derives its Raft `node_id`.
pub fn node_id_from_wire_id_hex(wire_id_hex: &str) -> Result<u64, String> {
    let bytes = hex::decode(wire_id_hex)
        .map_err(|e| format!("invalid wire_id hex {wire_id_hex:?}: {e}"))?;
    let raw: [u8; 6] = bytes
        .try_into()
        .map_err(|_| format!("wire_id hex {wire_id_hex:?} must be 12 hex characters"))?;
    Ok(node_id_from_wire_id(raw))
}

/// Derives a deterministic Raft `node_id` from an X25519 static public key.
pub fn node_id_from_pubkey(pub_key: &[u8]) -> u64 {
    node_id_from_wire_id(wire_id(pub_key))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_id_is_deterministic_6_bytes() {
        let a = wire_id(&[0x42u8; 32]);
        let b = wire_id(&[0x42u8; 32]);
        let c = wire_id(&[0x43u8; 32]);
        assert_eq!(a, b);
        assert_ne!(a, c);
    }

    #[test]
    fn site_id8_is_domain_separated() {
        let s1 = site_id8("alpha");
        let s2 = site_id8("beta");
        assert_ne!(s1, s2);
        assert_eq!(s1, site_id8("alpha"));
    }

    #[test]
    fn fingerprint_formats_grouped_lowercase_hex() {
        assert_eq!(
            fingerprint([0xab, 0xcd, 0x01, 0x23, 0x45, 0xef]),
            "abcd-0123-45ef"
        );
    }

    #[test]
    fn node_id_derivation_is_deterministic_nonzero_and_roundtrips_hex() {
        let raw = [0x01, 0x02, 0x03, 0x04, 0x05, 0x06];
        assert_eq!(node_id_from_wire_id(raw), 0x0102_0304_0506);
        assert_eq!(node_id_from_wire_id([0u8; 6]), 1);
        assert_eq!(node_id_from_wire_id_hex("000000000000"), Ok(1));

        let hex_lower = hex::encode(raw);
        let hex_upper = hex_lower.to_ascii_uppercase();
        assert_eq!(node_id_from_wire_id_hex(&hex_lower), Ok(0x0102_0304_0506));
        assert_eq!(node_id_from_wire_id_hex(&hex_upper), Ok(0x0102_0304_0506));
        assert!(node_id_from_wire_id_hex("0102").is_err());
        assert!(node_id_from_wire_id_hex("01020304050607").is_err());
        assert!(node_id_from_wire_id_hex("zzzzzzzzzzzz").is_err());

        let pubkey = [0x42u8; 32];
        let wid = wire_id(&pubkey);
        let nid = node_id_from_pubkey(&pubkey);
        assert_eq!(nid, node_id_from_wire_id(wid));
        assert_eq!(Ok(nid), node_id_from_wire_id_hex(&hex::encode(wid)));
        assert_eq!(nid, node_id_from_pubkey(&pubkey));
        assert!(nid >= 1);
    }
}
