//! Pure-Rust P-384 Sigstore cosign bundle verification (design §8).
//!
//! Supports both Sigstore Bundle v0.1/v0.2/v0.3 (`messageSignature`) and legacy
//! cosign bundles (`base64Signature`) with ASN.1 DER ECDSA-P384 signatures.
//! Streams image bytes once computing both SHA-256 and SHA-384 digests in O(1)
//! memory so small routers can verify full sysupgrade images safely.

use std::fs::File;
use std::io::{Cursor, Read};
use std::path::Path;

use anyhow::{anyhow, bail, Context, Result};
use base64::engine::general_purpose::STANDARD as B64_STANDARD;
use base64::Engine;
use p384::ecdsa::signature::hazmat::{PrehashSigner, PrehashVerifier};
use p384::ecdsa::Signature;
pub use p384::ecdsa::{SigningKey, VerifyingKey};
use p384::elliptic_curve::rand_core::OsRng;
use p384::pkcs8::{DecodePublicKey, EncodePublicKey, LineEnding};
use p384::{PublicKey, SecretKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256, Sha384};

/// Official `https://headwires.net/cosign.pub` P-384 SPKI PEM public key.
pub const DEFAULT_COSIGN_PUB_PEM: &str = "\
-----BEGIN PUBLIC KEY-----
MHYwEAYHKoZIzj0CAQYFK4EEACIDYgAE+GrrX8Me5M5ZeYUdkTLSajT26EiXlwgi
m5L7E0jtC3/Yt7GSWGIds+wJzeQ41VT4oR9qG2gWbQ3vgai7bquxNh2ASXMPSjCQ
c2Ay8Neuw+b37b3MyqJi7L1nr+7sWXM6
-----END PUBLIC KEY-----
";

/// Maximum accepted Sigstore bundle JSON size (1 MiB).
pub const MAX_COSIGN_BUNDLE_BYTES: usize = 1024 * 1024;

/// Sigstore bundle media type emitted by [`sign_cosign_bundle`].
pub const SIGSTORE_BUNDLE_V03_MEDIA_TYPE: &str = "application/vnd.dev.sigstore.bundle.v0.3+json";

/// Digest algorithm labels in Sigstore bundles.
pub const DIGEST_ALG_SHA2_256: &str = "SHA2_256";
pub const DIGEST_ALG_SHA2_384: &str = "SHA2_384";

/// Verification summary returned after validating a cosign bundle against image bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CosignVerified {
    /// Digest algorithm that authenticated the signature (`"SHA2_256"` or `"SHA2_384"`).
    pub digest_alg: String,
    /// Lowercase hex SHA-256 digest of the verified image stream.
    pub sha256_hex: String,
    /// Lowercase hex SHA-384 digest of the verified image stream.
    pub sha384_hex: String,
}

#[derive(Debug, Deserialize)]
struct BundleEnvelope {
    #[serde(rename = "messageSignature")]
    message_signature: Option<serde_json::Value>,
    #[serde(rename = "base64Signature")]
    base64_signature: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
struct MessageSignature {
    #[serde(rename = "messageDigest")]
    message_digest: Option<MessageDigest>,
    signature: Option<String>,
}

#[derive(Debug, Deserialize)]
struct MessageDigest {
    algorithm: Option<String>,
    digest: Option<String>,
}

enum ParsedBundle {
    SigstoreV1 {
        algorithm: String,
        digest: Vec<u8>,
        signature: Signature,
    },
    Legacy {
        signature: Signature,
    },
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff: u8 = 0;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn decode_der_signature(b64: &str) -> Result<Signature> {
    let trimmed = b64.trim();
    if trimmed.is_empty() {
        bail!("cosign bundle signature is empty");
    }
    let sig_bytes = B64_STANDARD
        .decode(trimmed)
        .context("decode cosign signature base64")?;
    Signature::from_der(&sig_bytes).map_err(|e| anyhow!("invalid ASN.1 DER P-384 signature: {e}"))
}

fn parse_bundle(bundle_json: &[u8]) -> Result<ParsedBundle> {
    if bundle_json.is_empty() {
        bail!("cosign bundle is empty");
    }
    if bundle_json.len() > MAX_COSIGN_BUNDLE_BYTES {
        bail!(
            "cosign bundle exceeds {} bytes ({})",
            MAX_COSIGN_BUNDLE_BYTES,
            bundle_json.len()
        );
    }

    let env: BundleEnvelope =
        serde_json::from_slice(bundle_json).context("parse cosign bundle JSON")?;

    if let Some(ms_val) = env.message_signature {
        let ms: MessageSignature =
            serde_json::from_value(ms_val).context("parse messageSignature in cosign bundle")?;
        let md = ms
            .message_digest
            .ok_or_else(|| anyhow!("cosign bundle messageSignature missing messageDigest"))?;
        let algorithm = md
            .algorithm
            .ok_or_else(|| anyhow!("cosign bundle messageDigest missing algorithm"))?;
        let expected_len = match algorithm.as_str() {
            DIGEST_ALG_SHA2_256 => 32,
            DIGEST_ALG_SHA2_384 => 48,
            other => bail!("unsupported cosign messageDigest algorithm '{other}'"),
        };
        let digest_b64 = md
            .digest
            .ok_or_else(|| anyhow!("cosign bundle messageDigest missing digest"))?;
        let digest = B64_STANDARD
            .decode(digest_b64.trim())
            .context("decode cosign messageDigest base64")?;
        if digest.len() != expected_len {
            bail!(
                "cosign bundle {algorithm} digest length mismatch: expected {expected_len}, got {}",
                digest.len()
            );
        }
        let sig_b64 = ms
            .signature
            .ok_or_else(|| anyhow!("cosign bundle messageSignature missing signature"))?;
        let signature = decode_der_signature(&sig_b64)?;
        return Ok(ParsedBundle::SigstoreV1 {
            algorithm,
            digest,
            signature,
        });
    }

    if let Some(sig_val) = env.base64_signature {
        let sig_b64 = sig_val
            .as_str()
            .ok_or_else(|| anyhow!("cosign bundle base64Signature must be a string"))?;
        let signature = decode_der_signature(sig_b64)?;
        return Ok(ParsedBundle::Legacy { signature });
    }

    bail!("cosign bundle missing both messageSignature and base64Signature")
}

/// Parse and validate a P-384 SubjectPublicKeyInfo (SPKI) PEM public key.
///
/// Rejects empty input, malformed PEM, private keys, and non-P-384 keys.
pub fn parse_cosign_pub_pem(pem: &str) -> Result<VerifyingKey> {
    let trimmed = pem.trim();
    if trimmed.is_empty() {
        bail!("cosign public key PEM is empty");
    }
    let pk = PublicKey::from_public_key_pem(trimmed)
        .map_err(|e| anyhow!("invalid P-384 SPKI public key PEM: {e}"))?;
    Ok(VerifyingKey::from(&pk))
}

/// Verify a Sigstore cosign bundle against a stream of firmware bytes in O(1) RAM.
///
/// Validates both the public key and bundle structure before streaming `reader`.
pub fn verify_cosign_bundle_reader<R: Read>(
    reader: &mut R,
    bundle_json: &[u8],
    pub_key_pem: &str,
) -> Result<CosignVerified> {
    let verifying_key = parse_cosign_pub_pem(pub_key_pem)?;
    let parsed = parse_bundle(bundle_json)?;

    let mut sha256 = Sha256::new();
    let mut sha384 = Sha384::new();
    let mut buf = [0u8; 8192];
    loop {
        let n = reader.read(&mut buf).context("read image stream")?;
        if n == 0 {
            break;
        }
        sha256.update(&buf[..n]);
        sha384.update(&buf[..n]);
    }
    let actual_sha256 = sha256.finalize();
    let actual_sha384 = sha384.finalize();

    let digest_alg = match parsed {
        ParsedBundle::SigstoreV1 {
            algorithm,
            digest,
            signature,
        } => {
            let actual: &[u8] = match algorithm.as_str() {
                DIGEST_ALG_SHA2_256 => &actual_sha256,
                DIGEST_ALG_SHA2_384 => &actual_sha384,
                other => bail!("unsupported cosign messageDigest algorithm '{other}'"),
            };
            if !constant_time_eq(&digest, actual) {
                bail!("cosign bundle {algorithm} messageDigest mismatch");
            }
            verifying_key
                .verify_prehash(actual, &signature)
                .map_err(|e| anyhow!("cosign P-384 signature verification failed: {e}"))?;
            algorithm
        }
        ParsedBundle::Legacy { signature } => {
            if verifying_key
                .verify_prehash(&actual_sha384, &signature)
                .is_ok()
            {
                DIGEST_ALG_SHA2_384.to_string()
            } else if verifying_key
                .verify_prehash(&actual_sha256, &signature)
                .is_ok()
            {
                DIGEST_ALG_SHA2_256.to_string()
            } else {
                bail!(
                    "legacy cosign P-384 signature verification failed (tried SHA-384 and SHA-256)"
                );
            }
        }
    };

    Ok(CosignVerified {
        digest_alg,
        sha256_hex: hex::encode(actual_sha256),
        sha384_hex: hex::encode(actual_sha384),
    })
}

/// Verify a Sigstore cosign bundle against a firmware image file on disk.
pub fn verify_cosign_bundle_file(
    path: &Path,
    bundle_json: &[u8],
    pub_key_pem: &str,
) -> Result<CosignVerified> {
    // Validate key and bundle before opening/streaming a potentially large file.
    let _ = parse_cosign_pub_pem(pub_key_pem)?;
    let _ = parse_bundle(bundle_json)?;
    let mut file = File::open(path).with_context(|| format!("open {}", path.display()))?;
    verify_cosign_bundle_reader(&mut file, bundle_json, pub_key_pem)
}

/// Verify a Sigstore cosign bundle against an in-memory byte slice.
pub fn verify_cosign_bundle_bytes(
    data: &[u8],
    bundle_json: &[u8],
    pub_key_pem: &str,
) -> Result<CosignVerified> {
    let mut cursor = Cursor::new(data);
    verify_cosign_bundle_reader(&mut cursor, bundle_json, pub_key_pem)
}

/// Generate a fresh P-384 signing keypair and its SPKI PEM public key for tests.
pub fn generate_test_cosign_keypair() -> (SigningKey, String) {
    let secret = SecretKey::random(&mut OsRng);
    let pub_pem = secret
        .public_key()
        .to_public_key_pem(LineEnding::LF)
        .expect("encode P-384 public key PEM");
    let signing_key = SigningKey::from(&secret);
    (signing_key, pub_pem)
}

/// Sign `data` into a Sigstore Bundle v0.3 JSON document using ECDSA-P384-SHA384.
pub fn sign_cosign_bundle(signing_key: &SigningKey, data: &[u8]) -> Result<String> {
    let digest = Sha384::digest(data);
    let sig: Signature = signing_key
        .sign_prehash(&digest)
        .map_err(|e| anyhow!("sign SHA-384 prehash with P-384 key: {e}"))?;
    let der = sig.to_der();
    let json = serde_json::json!({
        "mediaType": SIGSTORE_BUNDLE_V03_MEDIA_TYPE,
        "messageSignature": {
            "messageDigest": {
                "algorithm": DIGEST_ALG_SHA2_384,
                "digest": B64_STANDARD.encode(digest),
            },
            "signature": B64_STANDARD.encode(der.as_bytes()),
        }
    });
    serde_json::to_string_pretty(&json).context("serialize Sigstore v0.3 bundle")
}

/// Sign `data` into a legacy cosign JSON bundle (`{"base64Signature": ...}`) using ECDSA-P384-SHA384.
pub fn sign_legacy_cosign_bundle(signing_key: &SigningKey, data: &[u8]) -> Result<String> {
    let digest = Sha384::digest(data);
    let sig: Signature = signing_key
        .sign_prehash(&digest)
        .map_err(|e| anyhow!("sign SHA-384 prehash with P-384 key: {e}"))?;
    let der = sig.to_der();
    let json = serde_json::json!({
        "base64Signature": B64_STANDARD.encode(der.as_bytes()),
    });
    serde_json::to_string_pretty(&json).context("serialize legacy cosign bundle")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sign_v03_sha256(signing_key: &SigningKey, data: &[u8]) -> String {
        let digest = Sha256::digest(data);
        let sig: Signature = signing_key.sign_prehash(&digest).unwrap();
        serde_json::json!({
            "mediaType": SIGSTORE_BUNDLE_V03_MEDIA_TYPE,
            "messageSignature": {
                "messageDigest": {
                    "algorithm": DIGEST_ALG_SHA2_256,
                    "digest": B64_STANDARD.encode(digest),
                },
                "signature": B64_STANDARD.encode(sig.to_der().as_bytes()),
            }
        })
        .to_string()
    }

    fn sign_legacy_sha256(signing_key: &SigningKey, data: &[u8]) -> String {
        let digest = Sha256::digest(data);
        let sig: Signature = signing_key.sign_prehash(&digest).unwrap();
        serde_json::json!({
            "base64Signature": B64_STANDARD.encode(sig.to_der().as_bytes()),
        })
        .to_string()
    }

    #[test]
    fn parses_default_headwires_cosign_pub_pem() {
        let vk = parse_cosign_pub_pem(DEFAULT_COSIGN_PUB_PEM).unwrap();
        // Verify it round-trips to the exact uncompressed P-384 point length (97 bytes).
        assert_eq!(vk.to_encoded_point(false).as_bytes().len(), 97);
    }

    #[test]
    fn rejects_invalid_and_non_p384_public_keys() {
        assert!(parse_cosign_pub_pem("").is_err());
        assert!(parse_cosign_pub_pem("not a pem").is_err());
        // Ed25519 SPKI PEM must be rejected.
        let ed25519_pem = "\
-----BEGIN PUBLIC KEY-----
MCowBQYDK2VwAyEAuV0+2C2k9k9k9k9k9k9k9k9k9k9k9k9k9k9k9k9k9k8=
-----END PUBLIC KEY-----
";
        assert!(parse_cosign_pub_pem(ed25519_pem).is_err());
        // P-256 SPKI PEM (prime256v1 generator point) must be rejected.
        let p256_pem = "\
-----BEGIN PUBLIC KEY-----
MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEa7bQ5J+lC1+kM2r5gK5w3cG6y3E8
yY+9vY+dC+nP6qE4xZ1uZ8jR4L1fW9kX0qA5tG2hN8mP1vC6wQ9rY3zB2A==
-----END PUBLIC KEY-----
";
        assert!(parse_cosign_pub_pem(p256_pem).is_err());
    }

    #[test]
    fn v03_sha384_and_sha256_roundtrip_and_file_verify() {
        let (sk, pub_pem) = generate_test_cosign_keypair();
        let data = b"headwires sysupgrade payload 25.12.6";
        let expect_sha256 = hex::encode(Sha256::digest(data));
        let expect_sha384 = hex::encode(Sha384::digest(data));

        let bundle384 = sign_cosign_bundle(&sk, data).unwrap();
        let v384 = verify_cosign_bundle_bytes(data, bundle384.as_bytes(), &pub_pem).unwrap();
        assert_eq!(v384.digest_alg, DIGEST_ALG_SHA2_384);
        assert_eq!(v384.sha256_hex, expect_sha256);
        assert_eq!(v384.sha384_hex, expect_sha384);

        let bundle256 = sign_v03_sha256(&sk, data);
        let v256 = verify_cosign_bundle_bytes(data, bundle256.as_bytes(), &pub_pem).unwrap();
        assert_eq!(v256.digest_alg, DIGEST_ALG_SHA2_256);
        assert_eq!(v256.sha256_hex, expect_sha256);
        assert_eq!(v256.sha384_hex, expect_sha384);

        let dir = tempfile::tempdir().unwrap();
        let img = dir.path().join("fw.bin");
        std::fs::write(&img, data).unwrap();
        let vf = verify_cosign_bundle_file(&img, bundle384.as_bytes(), &pub_pem).unwrap();
        assert_eq!(vf, v384);
    }

    #[test]
    fn legacy_sha384_and_sha256_fallback_roundtrip() {
        let (sk, pub_pem) = generate_test_cosign_keypair();
        let data = b"legacy cosign payload";

        let legacy384 = sign_legacy_cosign_bundle(&sk, data).unwrap();
        let v384 = verify_cosign_bundle_bytes(data, legacy384.as_bytes(), &pub_pem).unwrap();
        assert_eq!(v384.digest_alg, DIGEST_ALG_SHA2_384);

        let legacy256 = sign_legacy_sha256(&sk, data);
        let v256 = verify_cosign_bundle_bytes(data, legacy256.as_bytes(), &pub_pem).unwrap();
        assert_eq!(v256.digest_alg, DIGEST_ALG_SHA2_256);
    }

    #[test]
    fn rejects_tampered_bytes_wrong_key_digest_mismatch_and_malformed_bundles() {
        let (sk, pub_pem) = generate_test_cosign_keypair();
        let (_other_sk, other_pub_pem) = generate_test_cosign_keypair();
        let data = b"authentic firmware image";
        let bundle = sign_cosign_bundle(&sk, data).unwrap();
        let legacy = sign_legacy_cosign_bundle(&sk, data).unwrap();

        // Tampered firmware bytes.
        assert!(verify_cosign_bundle_bytes(
            b"authentic firmware imagE",
            bundle.as_bytes(),
            &pub_pem
        )
        .is_err());
        assert!(verify_cosign_bundle_bytes(
            b"authentic firmware imagE",
            legacy.as_bytes(),
            &pub_pem
        )
        .is_err());

        // Wrong public key.
        assert!(verify_cosign_bundle_bytes(data, bundle.as_bytes(), &other_pub_pem).is_err());
        assert!(verify_cosign_bundle_bytes(data, legacy.as_bytes(), &other_pub_pem).is_err());

        // Valid signature over other bytes -> digest mismatch.
        let other_bundle = sign_cosign_bundle(&sk, b"other bytes").unwrap();
        assert!(verify_cosign_bundle_bytes(data, other_bundle.as_bytes(), &pub_pem).is_err());

        // Malformed / incomplete JSON bundles.
        for bad in [
            b"".as_slice(),
            b"{}",
            b"not json",
            br#"{"mediaType":"application/vnd.dev.sigstore.bundle.v0.3+json"}"#,
            br#"{"messageSignature":{"messageDigest":{"algorithm":"SHA2_512","digest":"AAAA"},"signature":"AAAA"}}"#,
            br#"{"messageSignature":{"messageDigest":{"algorithm":"SHA2_384","digest":"AAAA"},"signature":"AAAA"}}"#,
            br#"{"messageSignature":{"messageDigest":{"algorithm":"SHA2_384","digest":""}}}"#,
            br#"{"base64Signature":""}"#,
            br#"{"base64Signature":"!!!not-b64!!!"}"#,
            br#"{"base64Signature":"AQID"}"#,
        ] {
            assert!(
                verify_cosign_bundle_bytes(data, bad, &pub_pem).is_err(),
                "expected rejection for bundle: {}",
                String::from_utf8_lossy(bad)
            );
        }

        // Default official key must not verify a random test signature.
        assert!(
            verify_cosign_bundle_bytes(data, bundle.as_bytes(), DEFAULT_COSIGN_PUB_PEM).is_err()
        );
    }
}
