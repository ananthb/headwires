//! Noise_XX_25519_ChaChaPoly_BLAKE2s transport framing and handshake (§6.1).
//!
//! Wire format is byte-for-byte compatible with the C agent (`hwnoise.c`, `session.c`):
//! - Pattern: `Noise_XX_25519_ChaChaPoly_BLAKE2s`
//! - Prologue: `"headwire-mgmt-1:" || BLAKE2s256("hw-site:" || site_id)[0..8]` (24 bytes)
//! - Framing: `[u16 big-endian length][Noise message]` for both handshake and transport.

use anyhow::{anyhow, bail, Context, Result};
use rand::RngCore;
use std::fmt;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use zeroize::{Zeroize, ZeroizeOnDrop};

/// Management listener port on the HEAD (§6.1).
pub const MGMT_PORT: u16 = 7788;

/// Noise protocol pattern string matching `hwnoise.c` and `noise.go`.
pub const NOISE_PATTERN: &str = "Noise_XX_25519_ChaChaPoly_BLAKE2s";

/// Maximum Noise message length (65535 bytes, u16 max).
pub const MAX_NOISE_MSG: usize = 65535;

/// Poly1305 AEAD tag length.
pub const TAG_LEN: usize = 16;

/// X25519 static keypair with automatic zeroization on drop.
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct Keypair {
    pub public: [u8; 32],
    pub private: [u8; 32],
}

impl fmt::Debug for Keypair {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Keypair")
            .field("public", &hex::encode(self.public))
            .field("private", &"<redacted>")
            .finish()
    }
}

/// Generate a fresh random X25519 static keypair using OS entropy.
pub fn generate_keypair() -> Keypair {
    let mut private = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut private);
    keypair_from_private(private)
}

/// Derive an X25519 keypair from an existing 32-byte private key.
pub fn keypair_from_private(private: [u8; 32]) -> Keypair {
    let secret = x25519_dalek::StaticSecret::from(private);
    let public = x25519_dalek::PublicKey::from(&secret);
    Keypair {
        public: *public.as_bytes(),
        private,
    }
}

/// Compute the 24-byte Noise prologue binding the handshake to the protocol
/// revision and the site (§6.1):
/// `"headwire-mgmt-1:" || BLAKE2s256("hw-site:" || site_id)[0..8]`
pub(crate) fn prologue(site_id: &str) -> [u8; 24] {
    let site = crate::registry::site_id8(site_id);
    let mut out = [0u8; 24];
    out[..16].copy_from_slice(b"headwire-mgmt-1:");
    out[16..24].copy_from_slice(&site);
    out
}

/// Write a length-prefixed Noise frame: `[u16 BE length][msg]`.
pub(crate) async fn write_frame<W: AsyncWrite + Unpin>(w: &mut W, msg: &[u8]) -> Result<()> {
    if msg.len() > MAX_NOISE_MSG {
        bail!(
            "frame of {} bytes exceeds maximum Noise message ({})",
            msg.len(),
            MAX_NOISE_MSG
        );
    }
    let len = msg.len() as u16;
    let mut buf = Vec::with_capacity(2 + msg.len());
    buf.extend_from_slice(&len.to_be_bytes());
    buf.extend_from_slice(msg);
    w.write_all(&buf).await?;
    w.flush().await?;
    Ok(())
}

/// Read a length-prefixed Noise frame: `[u16 BE length][msg]`.
pub(crate) async fn read_frame<R: AsyncRead + Unpin>(r: &mut R) -> Result<Vec<u8>> {
    let mut hdr = [0u8; 2];
    r.read_exact(&mut hdr).await?;
    let len = u16::from_be_bytes(hdr) as usize;
    let mut msg = vec![0u8; len];
    r.read_exact(&mut msg).await?;
    Ok(msg)
}

/// Run the responder side of Noise XX (the HEAD's role).
///
/// Returns `(transport_state, peer_static_pubkey)`. Authorisation against the
/// registry is the caller's responsibility.
pub(crate) async fn respond<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    static_key: &Keypair,
    site_id: &str,
) -> Result<(snow::TransportState, [u8; 32])> {
    let params: snow::params::NoiseParams = NOISE_PATTERN
        .parse()
        .context("parse Noise pattern")?;
    let pro = prologue(site_id);
    let mut hs = snow::Builder::new(params)
        .local_private_key(&static_key.private)
        .prologue(&pro)
        .build_responder()
        .context("build Noise responder")?;

    let mut buf = vec![0u8; MAX_NOISE_MSG];

    // <- e
    let msg1 = read_frame(stream).await.context("read handshake message 1")?;
    hs.read_message(&msg1, &mut buf)
        .context("handshake message 1")?;

    // -> e, ee, s, es
    let n = hs
        .write_message(&[], &mut buf)
        .context("write handshake message 2")?;
    write_frame(stream, &buf[..n])
        .await
        .context("send handshake message 2")?;

    // <- s, se
    let msg3 = read_frame(stream).await.context("read handshake message 3")?;
    hs.read_message(&msg3, &mut buf)
        .context("handshake message 3")?;

    let rs = hs
        .get_remote_static()
        .ok_or_else(|| anyhow!("missing peer static key after XX handshake"))?;
    let peer_static: [u8; 32] = rs
        .try_into()
        .map_err(|_| anyhow!("peer static key is {} bytes, want 32", rs.len()))?;

    let transport = hs
        .into_transport_mode()
        .context("enter Noise transport mode")?;

    Ok((transport, peer_static))
}

/// Run the initiator side of Noise XX (the device's role).
///
/// The HEAD's static public key is pinned from the seed (§6.1) — no trust on
/// first use — so any responder presenting another key is refused after
/// message 2, before the initiator ever reveals its own static key in message 3.
pub async fn dial<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    static_key: &Keypair,
    pinned_head: &[u8; 32],
    site_id: &str,
) -> Result<snow::TransportState> {
    let params: snow::params::NoiseParams = NOISE_PATTERN
        .parse()
        .context("parse Noise pattern")?;
    let pro = prologue(site_id);
    let mut hs = snow::Builder::new(params)
        .local_private_key(&static_key.private)
        .prologue(&pro)
        .build_initiator()
        .context("build Noise initiator")?;

    let mut buf = vec![0u8; MAX_NOISE_MSG];

    // -> e
    let n = hs
        .write_message(&[], &mut buf)
        .context("write handshake message 1")?;
    write_frame(stream, &buf[..n])
        .await
        .context("send handshake message 1")?;

    // <- e, ee, s, es — responder's static arrives here, authenticated.
    let msg2 = read_frame(stream).await.context("read handshake message 2")?;
    hs.read_message(&msg2, &mut buf)
        .context("handshake message 2")?;

    let rs = hs
        .get_remote_static()
        .ok_or_else(|| anyhow!("missing responder static key"))?;
    if !bytes_equal_32(rs, pinned_head) {
        bail!("responder static is not a pinned HEAD key; refusing to reveal identity");
    }

    // -> s, se
    let n = hs
        .write_message(&[], &mut buf)
        .context("write handshake message 3")?;
    write_frame(stream, &buf[..n])
        .await
        .context("send handshake message 3")?;

    let transport = hs
        .into_transport_mode()
        .context("enter Noise transport mode")?;

    Ok(transport)
}

fn bytes_equal_32(a: &[u8], b: &[u8; 32]) -> bool {
    if a.len() != 32 {
        return false;
    }
    let mut diff = 0u8;
    for i in 0..32 {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}
