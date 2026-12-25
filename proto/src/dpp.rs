//! Wi-Fi Easy Connect (DPP R2) P-384 primitives, connector JWS signing/verification,
//! backhaul SSID derivation, beacon vendor IE codec, and OTA relay framing
//! (`doc/design.md` §5.2, §5.4, §5.10, §5.11).
//!
//! Pure Rust (zero C dependencies) so static musl device builds stay clean.
//!
//! // §12 UNVERIFIED: mbedtls EC coverage for DPP at runtime; build against wpad-openssl until measured
//! // §12 UNVERIFIED: DPP with 4-addr and a hidden SSID

use std::fmt;

use anyhow::{anyhow, bail, Context, Result};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use blake2::{Blake2s256, Digest};
use p384::ecdsa::signature::{Signer, Verifier};
use p384::ecdsa::{Signature, SigningKey, VerifyingKey};
use p384::elliptic_curve::rand_core::OsRng;
use p384::elliptic_curve::sec1::FromEncodedPoint;
use p384::pkcs8::{DecodePrivateKey, DecodePublicKey, EncodePrivateKey, EncodePublicKey};
use p384::{EncodedPoint, PublicKey, SecretKey};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::fabric::{HwAnnounce, ANNOUNCE_LEN};

/// Locally-administered vendor OUI (`"HW"` tag) for backhaul beacon IEs (§5.2, §5.4).
pub const HW_VENDOR_OUI: [u8; 3] = [0x02, 0x48, 0x57];
/// Vendor IE subtype carrying a 62-byte [`HwAnnounce`] payload.
pub const HW_VENDOR_SUBTYPE: u8 = 0x01;
/// IEEE 802.11 Vendor-Specific element ID.
pub const VENDOR_IE_ID: u8 = 0xdd;
/// Exact encoded length of a Headwires beacon vendor IE (`0xdd`, len=66, OUI 3B, subtype 1B, announce 62B).
// §12 UNVERIFIED: beacon IE size headroom ~68 bytes alongside RSN/FT/WPS
pub const VENDOR_IE_LEN: usize = 2 + 3 + 1 + ANNOUNCE_LEN;
const VENDOR_IE_BODY_LEN: u8 = (3 + 1 + ANNOUNCE_LEN) as u8;
const P384_COORD_LEN: usize = 48;
const P384_UNCOMPRESSED_POINT_LEN: usize = 1 + 2 * P384_COORD_LEN;
const ES384_RAW_SIG_LEN: usize = 2 * P384_COORD_LEN;

/// NIST P-384 (`secp384r1`) keypair for DPP configurator (`dpp_csign`) or device
/// network access identity (`dpp_netaccesskey`, §3, §5.10).
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct DppKeypair {
    pkcs8_der: Vec<u8>,
    #[zeroize(skip)]
    spki_der: Vec<u8>,
    #[zeroize(skip)]
    uncompressed_point: Vec<u8>,
}

impl fmt::Debug for DppKeypair {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DppKeypair")
            .field("kid", &self.kid())
            .field("pub_spki_hex", &self.public_spki_hex())
            .finish()
    }
}

impl DppKeypair {
    /// Generates a fresh P-384 keypair from OS randomness.
    pub fn generate() -> Self {
        let secret = SecretKey::random(&mut OsRng);
        Self::from_secret_key(&secret).expect("encode generated P-384 DPP keypair")
    }

    /// Loads and validates a P-384 keypair from hex-encoded PKCS#8 DER.
    pub fn from_pkcs8_hex(hex_str: &str) -> Result<Self> {
        let der = hex::decode(hex_str.trim()).context("decode DPP PKCS#8 hex")?;
        let secret = SecretKey::from_pkcs8_der(&der)
            .map_err(|e| anyhow!("invalid P-384 PKCS#8 DER key: {e}"))?;
        Self::from_secret_key(&secret)
    }

    fn from_secret_key(secret: &SecretKey) -> Result<Self> {
        let pkcs8 = secret
            .to_pkcs8_der()
            .map_err(|e| anyhow!("encode P-384 PKCS#8 DER: {e}"))?;
        let pub_key = secret.public_key();
        let spki = pub_key
            .to_public_key_der()
            .map_err(|e| anyhow!("encode P-384 SPKI DER: {e}"))?;
        let vk = VerifyingKey::from(&pub_key);
        let point = vk.to_encoded_point(false);
        let uncompressed_point = point.as_bytes().to_vec();
        if uncompressed_point.len() != P384_UNCOMPRESSED_POINT_LEN || uncompressed_point[0] != 0x04
        {
            bail!(
                "unexpected P-384 uncompressed point encoding ({} bytes)",
                uncompressed_point.len()
            );
        }
        Ok(Self {
            pkcs8_der: pkcs8.as_bytes().to_vec(),
            spki_der: spki.as_bytes().to_vec(),
            uncompressed_point,
        })
    }

    /// Returns lowercase hex-encoded PKCS#8 DER for `hostapd`/`wpa_supplicant` `dpp_netaccesskey`.
    pub fn private_pkcs8_hex(&self) -> String {
        hex::encode(&self.pkcs8_der)
    }

    /// Returns lowercase hex-encoded SPKI DER for `dpp_csign` and `dpp_netaccesskey.pub`.
    pub fn public_spki_hex(&self) -> String {
        hex::encode(&self.spki_der)
    }

    /// Returns the DPP connector key identifier matching upstream `hostap`:
    /// `base64url_nopad(SHA-256(0x04 || x_48B || y_48B))`.
    pub fn kid(&self) -> String {
        kid_from_uncompressed_point(&self.uncompressed_point)
    }

    fn signing_key(&self) -> Result<SigningKey> {
        let secret = SecretKey::from_pkcs8_der(&self.pkcs8_der)
            .map_err(|e| anyhow!("decode stored P-384 PKCS#8 key: {e}"))?;
        Ok(SigningKey::from(secret))
    }
}

/// Verified DPP connector claims extracted by [`verify_connector`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedConnector {
    pub site_id: String,
    pub roles: Vec<String>,
    pub pub_spki_hex: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct DppJwsHeader {
    typ: String,
    kid: String,
    alg: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct DppGroup {
    #[serde(rename = "groupId")]
    group_id: String,
    #[serde(rename = "netRole")]
    net_role: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct EcJwk {
    kty: String,
    crv: String,
    x: String,
    y: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct DppConnectorPayload {
    groups: Vec<DppGroup>,
    #[serde(rename = "netAccessKey")]
    net_access_key: EcJwk,
}

/// OTA DPP Controller/Relay tunnel frame (§5.11).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DppRelayFrame {
    pub enrollee_mac: String,
    pub freq_mhz: u32,
    pub frame_type: u8,
    pub bootstrap_method: String,
    pub payload_b64: String,
}

/// Computes `hostap`-compatible DPP `kid`: 32-byte `SHA-256` of the uncompressed EC public key
/// point (`0x04 || x || y`, 97 bytes for P-384), base64url-encoded without padding.
fn kid_from_uncompressed_point(uncompressed_point: &[u8]) -> String {
    let digest = Sha256::digest(uncompressed_point);
    URL_SAFE_NO_PAD.encode(digest)
}

fn kid_from_verifying_key(vk: &VerifyingKey) -> Result<String> {
    let point = vk.to_encoded_point(false);
    let bytes = point.as_bytes();
    if bytes.len() != P384_UNCOMPRESSED_POINT_LEN || bytes[0] != 0x04 {
        bail!(
            "unexpected P-384 uncompressed point encoding ({} bytes)",
            bytes.len()
        );
    }
    Ok(kid_from_uncompressed_point(bytes))
}

fn decode_spki_hex(hex_str: &str) -> Result<VerifyingKey> {
    let der = hex::decode(hex_str.trim()).context("decode P-384 SPKI hex")?;
    VerifyingKey::from_public_key_der(&der).map_err(|e| anyhow!("invalid P-384 SPKI DER: {e}"))
}

fn public_key_to_jwk(vk: &VerifyingKey) -> Result<EcJwk> {
    let point = vk.to_encoded_point(false);
    let x = point
        .x()
        .ok_or_else(|| anyhow!("P-384 public key missing X coordinate"))?;
    let y = point
        .y()
        .ok_or_else(|| anyhow!("P-384 public key missing Y coordinate"))?;
    Ok(EcJwk {
        kty: "EC".to_string(),
        crv: "P-384".to_string(),
        x: URL_SAFE_NO_PAD.encode(x),
        y: URL_SAFE_NO_PAD.encode(y),
    })
}

fn jwk_to_public_key(jwk: &EcJwk) -> Result<PublicKey> {
    if jwk.kty != "EC" {
        bail!("unsupported netAccessKey kty {:?}, want \"EC\"", jwk.kty);
    }
    if jwk.crv != "P-384" {
        bail!("unsupported netAccessKey crv {:?}, want \"P-384\"", jwk.crv);
    }
    let x = URL_SAFE_NO_PAD
        .decode(&jwk.x)
        .context("decode netAccessKey.x base64url")?;
    let y = URL_SAFE_NO_PAD
        .decode(&jwk.y)
        .context("decode netAccessKey.y base64url")?;
    if x.len() != P384_COORD_LEN || y.len() != P384_COORD_LEN {
        bail!(
            "invalid P-384 JWK coordinate lengths: x={}, y={} (want {P384_COORD_LEN} each)",
            x.len(),
            y.len()
        );
    }
    let point =
        EncodedPoint::from_affine_coordinates(x.as_slice().into(), y.as_slice().into(), false);
    Option::from(PublicKey::from_encoded_point(&point))
        .ok_or_else(|| anyhow!("netAccessKey JWK point is not on curve P-384"))
}

/// Signs a Wi-Fi Easy Connect / DPP R2 connector compact JWS with **no expiry** (§5.10).
///
/// Format: `<b64url(header)>.<b64url(payload)>.<b64url(raw_96B_ES384_sig)>`.
pub fn sign_connector(
    configurator: &DppKeypair,
    site_id: &str,
    device_pub_spki_hex: &str,
    roles: &[&str],
) -> Result<String> {
    if site_id.trim().is_empty() {
        bail!("connector site_id must not be empty");
    }
    if roles.is_empty() {
        bail!("connector must specify at least one netRole");
    }
    let device_vk = decode_spki_hex(device_pub_spki_hex)?;
    let net_access_key = public_key_to_jwk(&device_vk)?;

    let header = DppJwsHeader {
        typ: "dppCon".to_string(),
        kid: configurator.kid(),
        alg: "ES384".to_string(),
    };
    let groups = roles
        .iter()
        .map(|&r| DppGroup {
            group_id: site_id.to_string(),
            net_role: r.to_string(),
        })
        .collect();
    // Intentionally omit `expiry`: devices have no RTC and connectors are non-expiring (§5.10).
    let payload = DppConnectorPayload {
        groups,
        net_access_key,
    };

    let header_json = serde_json::to_vec(&header).context("serialize DPP JWS header")?;
    let payload_json = serde_json::to_vec(&payload).context("serialize DPP JWS payload")?;
    let header_b64 = URL_SAFE_NO_PAD.encode(&header_json);
    let payload_b64 = URL_SAFE_NO_PAD.encode(&payload_json);
    let signing_input = format!("{header_b64}.{payload_b64}");

    let signing_key = configurator.signing_key()?;
    let sig: Signature = signing_key.sign(signing_input.as_bytes());
    let sig_b64 = URL_SAFE_NO_PAD.encode(sig.to_bytes());
    Ok(format!("{signing_input}.{sig_b64}"))
}

/// Verifies a DPP R2 connector compact JWS against `csign_spki_hex` and `expected_site_id`.
///
/// Checks `typ`, `alg` (`ES384`), `kid` (32-byte SHA-256 of uncompressed P-384 `csign` point),
/// ES384 signature (raw 96-byte IEEE P1363 format), P-384 curve validity of `netAccessKey`, and
/// membership in `expected_site_id`. Intentionally does not enforce expiry (§5.10).
pub fn verify_connector(
    connector: &str,
    csign_spki_hex: &str,
    expected_site_id: &str,
) -> Result<VerifiedConnector> {
    let trimmed = connector.trim();
    let mut parts = trimmed.split('.');
    let (Some(header_b64), Some(payload_b64), Some(sig_b64), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        bail!("DPP connector must have exactly 3 dot-separated JWS segments");
    };

    let csign_vk = decode_spki_hex(csign_spki_hex)?;
    let expected_kid = kid_from_verifying_key(&csign_vk)?;

    let header_bytes = URL_SAFE_NO_PAD
        .decode(header_b64)
        .context("decode DPP JWS header base64url")?;
    let header: DppJwsHeader =
        serde_json::from_slice(&header_bytes).context("parse DPP JWS header JSON")?;
    if header.typ != "dppCon" {
        bail!(
            "invalid DPP connector typ {:?}, want \"dppCon\"",
            header.typ
        );
    }
    if header.alg != "ES384" {
        bail!("invalid DPP connector alg {:?}, want \"ES384\"", header.alg);
    }
    if header.kid != expected_kid {
        bail!(
            "DPP connector kid mismatch: got {:?}, expected {:?}",
            header.kid,
            expected_kid
        );
    }

    let sig_bytes = URL_SAFE_NO_PAD
        .decode(sig_b64)
        .context("decode DPP JWS signature base64url")?;
    if sig_bytes.len() != ES384_RAW_SIG_LEN {
        bail!(
            "invalid ES384 signature length {} bytes, want {ES384_RAW_SIG_LEN}",
            sig_bytes.len()
        );
    }
    let sig = Signature::from_slice(&sig_bytes).map_err(|e| anyhow!("invalid ES384 sig: {e}"))?;
    let signing_input = format!("{header_b64}.{payload_b64}");
    csign_vk
        .verify(signing_input.as_bytes(), &sig)
        .map_err(|_| anyhow!("DPP connector ES384 signature verification failed"))?;

    let payload_bytes = URL_SAFE_NO_PAD
        .decode(payload_b64)
        .context("decode DPP JWS payload base64url")?;
    let payload: DppConnectorPayload =
        serde_json::from_slice(&payload_bytes).context("parse DPP JWS payload JSON")?;

    let roles: Vec<String> = payload
        .groups
        .into_iter()
        .filter(|g| g.group_id == expected_site_id)
        .map(|g| g.net_role)
        .collect();
    if roles.is_empty() {
        bail!("DPP connector does not grant membership in site {expected_site_id:?}");
    }

    let device_pub = jwk_to_public_key(&payload.net_access_key)?;
    let device_spki_der = device_pub
        .to_public_key_der()
        .map_err(|e| anyhow!("encode verified netAccessKey SPKI DER: {e}"))?;

    Ok(VerifiedConnector {
        site_id: expected_site_id.to_string(),
        roles,
        pub_spki_hex: hex::encode(device_spki_der.as_bytes()),
    })
}

/// Derives the hidden backhaul SSID from the site identity:
/// `hw-` plus the first 12 hex characters of `BLAKE2s(site_id)` (§5.4).
pub fn backhaul_ssid(site_id: &str) -> String {
    let sum = Blake2s256::digest(site_id.as_bytes());
    let h = hex::encode(sum);
    format!("hw-{}", &h[..12])
}

/// Encodes an [`HwAnnounce`] into a 68-byte 802.11 Vendor-Specific beacon IE (§5.2, §5.4).
///
/// Layout: `0xdd` | `66` | `HW_VENDOR_OUI` (3B) | `HW_VENDOR_SUBTYPE` (1B) | `HwAnnounce` (62B).
// §12 UNVERIFIED: beacon IE size headroom ~68 bytes alongside RSN/FT/WPS
pub fn encode_vendor_ie(ann: &HwAnnounce) -> Vec<u8> {
    let mut out = Vec::with_capacity(VENDOR_IE_LEN);
    out.push(VENDOR_IE_ID);
    out.push(VENDOR_IE_BODY_LEN);
    out.extend_from_slice(&HW_VENDOR_OUI);
    out.push(HW_VENDOR_SUBTYPE);
    out.extend_from_slice(&ann.encode());
    out
}

/// Encodes an [`HwAnnounce`] as lowercase hex suitable for `hostapd` `vendor_elements`.
// §12 UNVERIFIED: beacon IE size headroom ~68 bytes alongside RSN/FT/WPS
pub fn encode_vendor_ie_hex(ann: &HwAnnounce) -> String {
    hex::encode(encode_vendor_ie(ann))
}

/// Decodes a single 68-byte Headwires 802.11 Vendor-Specific beacon IE.
// §12 UNVERIFIED: beacon IE size headroom ~68 bytes alongside RSN/FT/WPS
pub fn decode_vendor_ie(ie: &[u8]) -> Result<HwAnnounce> {
    if ie.len() != VENDOR_IE_LEN {
        bail!("vendor IE length {} bytes, want {VENDOR_IE_LEN}", ie.len());
    }
    if ie[0] != VENDOR_IE_ID {
        bail!(
            "vendor IE element id 0x{:02x}, want 0x{:02x}",
            ie[0],
            VENDOR_IE_ID
        );
    }
    if ie[1] != VENDOR_IE_BODY_LEN {
        bail!("vendor IE length byte {}, want {VENDOR_IE_BODY_LEN}", ie[1]);
    }
    if ie[2..5] != HW_VENDOR_OUI {
        bail!("vendor IE OUI mismatch: {:?}", &ie[2..5]);
    }
    if ie[5] != HW_VENDOR_SUBTYPE {
        bail!(
            "vendor IE subtype 0x{:02x}, want 0x{:02x}",
            ie[5],
            HW_VENDOR_SUBTYPE
        );
    }
    HwAnnounce::decode(&ie[6..])
}

/// Scans concatenated raw 802.11 TLV information elements (from scan results) and
/// returns the first valid Headwires [`HwAnnounce`] vendor IE found.
// §12 UNVERIFIED: beacon IE size headroom ~68 bytes alongside RSN/FT/WPS
pub fn extract_announce_from_ies(ies: &[u8]) -> Option<HwAnnounce> {
    let mut pos = 0usize;
    while pos + 2 <= ies.len() {
        let id = ies[pos];
        let len = ies[pos + 1] as usize;
        let end = pos.checked_add(2)?.checked_add(len)?;
        if end > ies.len() {
            return None;
        }
        if id == VENDOR_IE_ID {
            if let Ok(ann) = decode_vendor_ie(&ies[pos..end]) {
                return Some(ann);
            }
        }
        pos = end;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fabric::{FLAG_GATEWAY_ELIGIBLE, FLAG_PARENT_ELIGIBLE};

    fn sample_announce() -> HwAnnounce {
        HwAnnounce {
            flags: FLAG_GATEWAY_ELIGIBLE | FLAG_PARENT_ELIGIBLE,
            wire_id: [0x01, 0x02, 0x03, 0x04, 0x05, 0x06],
            root_id: [0x0a, 0x0b, 0x0c, 0x0d, 0x0e, 0x0f],
            site_id: [0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88],
            path_cost: 10,
            wires_version: 7,
            hop_count: 1,
            path_len: 2,
            path: [
                [0x01, 0x02, 0x03, 0x04, 0x05, 0x06],
                [0x0a, 0x0b, 0x0c, 0x0d, 0x0e, 0x0f],
                [0; 6],
                [0; 6],
            ],
        }
    }

    // Valid NIST P-256 (prime256v1) generator point G SPKI DER and scalar=1 PKCS#8 DER,
    // used to verify P-256 keys are rejected.
    const P256_SPKI_HEX: &str = "3059301306072a8648ce3d020106082a8648ce3d030107034200046b17d1f2e12c4247f8bce6e563a440f277037d812deb33a0f4a13945d898c2964fe342e2fe1a7f9b8ee7eb4a7c0f9e162bce33576b315ececbb6406837bf51f5";
    const P256_PKCS8_HEX: &str = "3041020100301306072a8648ce3d020106082a8648ce3d0301070427302502010104200000000000000000000000000000000000000000000000000000000000000001";

    #[test]
    fn keygen_and_pkcs8_hex_reload_roundtrip() {
        let kp1 = DppKeypair::generate();
        let priv_hex = kp1.private_pkcs8_hex();
        let pub_hex = kp1.public_spki_hex();
        let kid = kp1.kid();

        assert!(!priv_hex.is_empty());
        assert!(!pub_hex.is_empty());
        assert_eq!(kid.len(), 43); // 32-byte SHA-256 base64url nopad
        assert!(!format!("{kp1:?}").contains(&priv_hex));

        // Verify hostap-compatible kid = base64url_nopad(SHA-256(0x04 || x_48B || y_48B)).
        let spki_der = hex::decode(&pub_hex).unwrap();
        let vk = VerifyingKey::from_public_key_der(&spki_der).unwrap();
        let uncompressed = vk.to_encoded_point(false);
        assert_eq!(uncompressed.as_bytes().len(), 97);
        assert_eq!(uncompressed.as_bytes()[0], 0x04);
        assert_eq!(uncompressed.x().unwrap().len(), 48);
        assert_eq!(uncompressed.y().unwrap().len(), 48);
        let expected_kid = URL_SAFE_NO_PAD.encode(Sha256::digest(uncompressed.as_bytes()));
        assert_eq!(kid, expected_kid);
        assert_ne!(kid, URL_SAFE_NO_PAD.encode(Sha256::digest(&spki_der)));

        let kp2 = DppKeypair::from_pkcs8_hex(&priv_hex).unwrap();
        assert_eq!(kp2.private_pkcs8_hex(), priv_hex);
        assert_eq!(kp2.public_spki_hex(), pub_hex);
        assert_eq!(kp2.kid(), kid);

        assert!(DppKeypair::from_pkcs8_hex("not-hex").is_err());
        assert!(DppKeypair::from_pkcs8_hex("deadbeef").is_err());
        // Reject weaker P-256 PKCS#8 key.
        assert!(DppKeypair::from_pkcs8_hex(P256_PKCS8_HEX).is_err());
    }

    #[test]
    fn connector_sign_verify_no_expiry_and_rejections() {
        let configurator = DppKeypair::generate();
        let other_cfg = DppKeypair::generate();
        let device = DppKeypair::generate();

        let conn = sign_connector(
            &configurator,
            "site-alpha",
            &device.public_spki_hex(),
            &["ap", "sta"],
        )
        .unwrap();

        let parts: Vec<&str> = conn.split('.').collect();
        assert_eq!(parts.len(), 3);

        // Header, hostap-compatible 32-byte SHA-256 kid, and raw 96-byte ES384 signature.
        let hdr_json: serde_json::Value =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[0]).unwrap()).unwrap();
        assert_eq!(hdr_json["typ"], "dppCon");
        assert_eq!(hdr_json["alg"], "ES384");
        assert_eq!(hdr_json["kid"], configurator.kid());
        assert_eq!(
            URL_SAFE_NO_PAD
                .decode(hdr_json["kid"].as_str().unwrap())
                .unwrap()
                .len(),
            32
        );
        assert_eq!(URL_SAFE_NO_PAD.decode(parts[2]).unwrap().len(), 96);

        // Payload must contain P-384 JWK (48-byte x/y) and no `expiry` field (§5.10).
        let payload_json: serde_json::Value =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[1]).unwrap()).unwrap();
        assert!(payload_json.get("expiry").is_none());
        let jwk = &payload_json["netAccessKey"];
        assert_eq!(jwk["kty"], "EC");
        assert_eq!(jwk["crv"], "P-384");
        let x_bytes = URL_SAFE_NO_PAD.decode(jwk["x"].as_str().unwrap()).unwrap();
        let y_bytes = URL_SAFE_NO_PAD.decode(jwk["y"].as_str().unwrap()).unwrap();
        assert_eq!(x_bytes.len(), 48);
        assert_eq!(y_bytes.len(), 48);

        // Verify configurator kid matches SHA-256(0x04 || x_48B || y_48B).
        let cfg_vk = decode_spki_hex(&configurator.public_spki_hex()).unwrap();
        let cfg_pt = cfg_vk.to_encoded_point(false);
        let mut raw_point = vec![0x04u8];
        raw_point.extend_from_slice(cfg_pt.x().unwrap());
        raw_point.extend_from_slice(cfg_pt.y().unwrap());
        assert_eq!(raw_point.len(), 97);
        assert_eq!(
            hdr_json["kid"].as_str().unwrap(),
            URL_SAFE_NO_PAD.encode(Sha256::digest(&raw_point))
        );

        // Valid verification.
        let verified =
            verify_connector(&conn, &configurator.public_spki_hex(), "site-alpha").unwrap();
        assert_eq!(verified.site_id, "site-alpha");
        assert_eq!(verified.roles, vec!["ap", "sta"]);
        assert_eq!(verified.pub_spki_hex, device.public_spki_hex());

        // Wrong csign rejected.
        assert!(verify_connector(&conn, &other_cfg.public_spki_hex(), "site-alpha").is_err());

        // Wrong site_id rejected.
        assert!(verify_connector(&conn, &configurator.public_spki_hex(), "site-beta").is_err());

        // Tampered payload rejected.
        let tampered_payload = URL_SAFE_NO_PAD.encode(
            serde_json::to_vec(&serde_json::json!({
                "groups": [{"groupId": "site-alpha", "netRole": "configurator"}],
                "netAccessKey": payload_json["netAccessKey"],
            }))
            .unwrap(),
        );
        let tampered = format!("{}.{}.{}", parts[0], tampered_payload, parts[2]);
        assert!(
            verify_connector(&tampered, &configurator.public_spki_hex(), "site-alpha").is_err()
        );

        // Tampered signature byte rejected.
        let mut sig = URL_SAFE_NO_PAD.decode(parts[2]).unwrap();
        sig[0] ^= 0x01;
        let bad_sig = format!("{}.{}.{}", parts[0], parts[1], URL_SAFE_NO_PAD.encode(sig));
        assert!(verify_connector(&bad_sig, &configurator.public_spki_hex(), "site-alpha").is_err());

        // Downgraded alg="ES256" rejected even if signed by configurator.
        let sk = configurator.signing_key().unwrap();
        let es256_hdr = URL_SAFE_NO_PAD.encode(
            serde_json::to_vec(&serde_json::json!({
                "typ": "dppCon",
                "kid": configurator.kid(),
                "alg": "ES256",
            }))
            .unwrap(),
        );
        let es256_input = format!("{es256_hdr}.{}", parts[1]);
        let es256_sig: Signature = sk.sign(es256_input.as_bytes());
        let es256_conn = format!(
            "{es256_input}.{}",
            URL_SAFE_NO_PAD.encode(es256_sig.to_bytes())
        );
        assert!(
            verify_connector(&es256_conn, &configurator.public_spki_hex(), "site-alpha").is_err()
        );

        // Downgraded netAccessKey crv="P-256" rejected even with a valid ES384 signature.
        let p256_payload = URL_SAFE_NO_PAD.encode(
            serde_json::to_vec(&serde_json::json!({
                "groups": [{"groupId": "site-alpha", "netRole": "ap"}],
                "netAccessKey": {
                    "kty": "EC",
                    "crv": "P-256",
                    "x": URL_SAFE_NO_PAD.encode(hex::decode("6b17d1f2e12c4247f8bce6e563a440f277037d812deb33a0f4a13945d898c296").unwrap()),
                    "y": URL_SAFE_NO_PAD.encode(hex::decode("4fe342e2fe1a7f9b8ee7eb4a7c0f9e162bce33576b315ececbb6406837bf51f5").unwrap()),
                }
            }))
            .unwrap(),
        );
        let p256_input = format!("{}.{p256_payload}", parts[0]);
        let p256_sig: Signature = sk.sign(p256_input.as_bytes());
        let p256_conn = format!(
            "{p256_input}.{}",
            URL_SAFE_NO_PAD.encode(p256_sig.to_bytes())
        );
        assert!(
            verify_connector(&p256_conn, &configurator.public_spki_hex(), "site-alpha").is_err()
        );

        // P-256 SPKI rejected as csign and as device_pub_spki_hex.
        assert!(verify_connector(&conn, P256_SPKI_HEX, "site-alpha").is_err());
        assert!(sign_connector(&configurator, "site-alpha", P256_SPKI_HEX, &["ap"]).is_err());

        // Reject empty roles / wrong segment count.
        assert!(
            sign_connector(&configurator, "site-alpha", &device.public_spki_hex(), &[]).is_err()
        );
        assert!(verify_connector("a.b", &configurator.public_spki_hex(), "site-alpha").is_err());
    }

    #[test]
    fn vendor_ie_encode_decode_and_scan_extraction() {
        let ann = sample_announce();
        let ie = encode_vendor_ie(&ann);
        assert_eq!(ie.len(), 68);
        assert_eq!(ie[0], 0xdd);
        assert_eq!(ie[1], 66);
        assert_eq!(&ie[2..5], &[0x02, 0x48, 0x57]);
        assert_eq!(ie[5], 0x01);
        assert_eq!(decode_vendor_ie(&ie).unwrap(), ann);
        assert_eq!(encode_vendor_ie_hex(&ann), hex::encode(&ie));

        // Corrupt OUI / subtype / len rejected.
        let mut bad_oui = ie.clone();
        bad_oui[2] ^= 0xff;
        assert!(decode_vendor_ie(&bad_oui).is_err());
        let mut bad_sub = ie.clone();
        bad_sub[5] = 0x02;
        assert!(decode_vendor_ie(&bad_sub).is_err());
        assert!(decode_vendor_ie(&ie[..67]).is_err());

        // Multi-IE scan blob with SSID IE, unrelated vendor IE, then Headwires vendor IE.
        let mut blob = Vec::new();
        blob.extend_from_slice(&[0x00, 0x04, b't', b'e', b's', b't']); // SSID
        blob.extend_from_slice(&[0xdd, 0x05, 0x00, 0x50, 0xf2, 0x01, 0x01]); // Other vendor IE
        blob.extend_from_slice(&ie);
        blob.extend_from_slice(&[0x01, 0x01, 0x82]); // Trailing IE
        assert_eq!(extract_announce_from_ies(&blob), Some(ann));

        // Without Headwires vendor IE or truncated tail returns None.
        assert_eq!(extract_announce_from_ies(&blob[..13]), None);
        assert_eq!(extract_announce_from_ies(&[0xdd, 0x10, 0x02]), None);
    }

    #[test]
    fn backhaul_ssid_is_deterministic_and_site_scoped() {
        let a = backhaul_ssid("site-a");
        let b = backhaul_ssid("site-b");
        assert!(a.starts_with("hw-"));
        assert_eq!(a.len(), 15);
        assert_eq!(backhaul_ssid("site-a"), a);
        assert_ne!(a, b);
    }
}
