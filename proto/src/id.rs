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
}
