//! Noise_XX_25519_ChaChaPoly_BLAKE2s async transport framing and handshake (§6.1).
//!
//! Protocol constants, keypair helpers, and prologue derivation are shared with
//! `headwire-agent` via `headwire-proto`:
//! - Pattern: `Noise_XX_25519_ChaChaPoly_BLAKE2s`
//! - Prologue: `"headwire-mgmt-1:" || BLAKE2s256("hw-site:" || site_id)[0..8]` (24 bytes)
//! - Framing: `[u16 big-endian length][Noise message]` for both handshake and transport.

use anyhow::{anyhow, bail, Context, Result};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub(crate) use headwire_proto::noise::{bytes_equal_32, prologue};
pub use headwire_proto::noise::{
    generate_keypair, keypair_from_private, Keypair, MAX_NOISE_MSG, MGMT_PORT, NOISE_PATTERN,
    TAG_LEN,
};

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
    let params: snow::params::NoiseParams = NOISE_PATTERN.parse().context("parse Noise pattern")?;
    let pro = prologue(site_id);
    let mut hs = snow::Builder::new(params)
        .local_private_key(&static_key.private)
        .context("set Noise local private key")?
        .prologue(&pro)
        .context("set Noise prologue")?
        .build_responder()
        .context("build Noise responder")?;

    let mut buf = vec![0u8; MAX_NOISE_MSG];

    // <- e
    let msg1 = read_frame(stream)
        .await
        .context("read handshake message 1")?;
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
    let msg3 = read_frame(stream)
        .await
        .context("read handshake message 3")?;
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
    let params: snow::params::NoiseParams = NOISE_PATTERN.parse().context("parse Noise pattern")?;
    let pro = prologue(site_id);
    let mut hs = snow::Builder::new(params)
        .local_private_key(&static_key.private)
        .context("set Noise local private key")?
        .prologue(&pro)
        .context("set Noise prologue")?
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
    let msg2 = read_frame(stream)
        .await
        .context("read handshake message 2")?;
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
