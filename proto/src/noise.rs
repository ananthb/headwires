//! Noise_XX_25519_ChaChaPoly_BLAKE2s protocol constants, keypairs, prologue,
//! and synchronous framing / initiator handshake (§6.1).
//!
//! Wire format:
//! - Pattern: `Noise_XX_25519_ChaChaPoly_BLAKE2s`
//! - Prologue: `"headwire-mgmt-1:" || BLAKE2s256("hw-site:" || site_id)[0..8]` (24 bytes)
//! - Framing: `[u16 big-endian length][Noise message]` for both handshake and transport.

use std::fmt;
use std::io::{Read, Write};
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use rand::TryRng;
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::id::site_id8;

/// Management listener port on the HEAD (§6.1).
pub const MGMT_PORT: u16 = 7788;

/// Noise protocol pattern string.
pub const NOISE_PATTERN: &str = "Noise_XX_25519_ChaChaPoly_BLAKE2s";

/// Maximum Noise message length (65535 bytes, u16 max).
pub const MAX_NOISE_MSG: usize = 65535;

/// Poly1305 AEAD tag length.
pub const TAG_LEN: usize = 16;

/// In-session frame types (§6.1). Every encrypted payload starts with one type
/// byte. Data frames carry the multiplexed ubus stream (§6.2); the rest is
/// session plumbing and deliberately nothing more — no custom RPC.
pub const FRAME_DATA: u8 = 0x00;
pub const FRAME_PING: u8 = 0x01;
pub const FRAME_PONG: u8 = 0x02;
pub const FRAME_REKEY: u8 = 0x03;

/// Default keepalive interval (§6.1).
pub const DEFAULT_KEEPALIVE: Duration = Duration::from_secs(25);

/// Session is considered dead after this many silent keepalive intervals.
pub const MISSED_LIMIT: u32 = 3;

/// Interval between independent per-direction key rotations (§6.1).
pub const REKEY_EVERY: Duration = Duration::from_secs(3600);

/// Maximum plaintext payload bytes in a single data frame
/// (`65535 - 1 (frame type) - 16 (AEAD tag)`).
pub const MAX_FRAME_PAYLOAD: usize = MAX_NOISE_MSG - 1 - TAG_LEN;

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
    rand::rngs::SysRng
        .try_fill_bytes(&mut private)
        .expect("OS RNG unavailable");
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
pub fn prologue(site_id: &str) -> [u8; 24] {
    let site = site_id8(site_id);
    let mut out = [0u8; 24];
    out[..16].copy_from_slice(b"headwire-mgmt-1:");
    out[16..24].copy_from_slice(&site);
    out
}

/// Constant-time comparison of a slice against a 32-byte key.
pub fn bytes_equal_32(a: &[u8], b: &[u8; 32]) -> bool {
    if a.len() != 32 {
        return false;
    }
    let mut diff = 0u8;
    for i in 0..32 {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}

/// Write a length-prefixed Noise frame: `[u16 BE length][msg]`.
pub fn write_frame_sync<W: Write>(w: &mut W, msg: &[u8]) -> Result<()> {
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
    w.write_all(&buf)?;
    w.flush()?;
    Ok(())
}

/// Read a length-prefixed Noise frame: `[u16 BE length][msg]`.
pub fn read_frame_sync<R: Read>(r: &mut R) -> Result<Vec<u8>> {
    let mut hdr = [0u8; 2];
    r.read_exact(&mut hdr)?;
    let len = u16::from_be_bytes(hdr) as usize;
    let mut msg = vec![0u8; len];
    r.read_exact(&mut msg)?;
    Ok(msg)
}

/// Run the initiator side of Noise XX synchronously (the device's role).
///
/// The HEAD's static public key is pinned from the seed (§6.1) — no trust on
/// first use — so any responder presenting another key is refused after
/// message 2, before the initiator ever reveals its own static key in message 3.
pub fn dial_sync<S: Read + Write>(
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
    write_frame_sync(stream, &buf[..n]).context("send handshake message 1")?;

    // <- e, ee, s, es — responder's static arrives here, authenticated.
    let msg2 = read_frame_sync(stream).context("read handshake message 2")?;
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
    write_frame_sync(stream, &buf[..n]).context("send handshake message 3")?;

    let transport = hs
        .into_transport_mode()
        .context("enter Noise transport mode")?;

    Ok(transport)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixStream;
    use std::thread;

    #[test]
    fn keypair_debug_redacts_private() {
        let kp = generate_keypair();
        let dbg = format!("{kp:?}");
        assert!(dbg.contains("<redacted>"));
        assert!(!dbg.contains(&hex::encode(kp.private)));
    }

    #[test]
    fn prologue_has_expected_prefix_and_site() {
        let p = prologue("test-site");
        assert_eq!(&p[..16], b"headwire-mgmt-1:");
        assert_eq!(&p[16..24], &site_id8("test-site"));
    }

    #[test]
    fn dial_sync_handshakes_and_enforces_pin() {
        let head_kp = generate_keypair();
        let wire_kp = generate_keypair();
        let site = "site-sync-test";

        let (mut a, mut b) = UnixStream::pair().unwrap();
        let head_priv = head_kp.private;
        let expected_wire_pub = wire_kp.public;

        let server = thread::spawn(move || {
            let params: snow::params::NoiseParams = NOISE_PATTERN.parse().unwrap();
            let pro = prologue(site);
            let mut hs = snow::Builder::new(params)
                .local_private_key(&head_priv)
                .unwrap()
                .prologue(&pro)
                .unwrap()
                .build_responder()
                .unwrap();
            let mut buf = vec![0u8; MAX_NOISE_MSG];
            let m1 = read_frame_sync(&mut b).unwrap();
            hs.read_message(&m1, &mut buf).unwrap();
            let n = hs.write_message(&[], &mut buf).unwrap();
            write_frame_sync(&mut b, &buf[..n]).unwrap();
            let m3 = read_frame_sync(&mut b).unwrap();
            hs.read_message(&m3, &mut buf).unwrap();
            assert_eq!(hs.get_remote_static().unwrap(), &expected_wire_pub);
            let mut tr = hs.into_transport_mode().unwrap();
            let ct = read_frame_sync(&mut b).unwrap();
            let pt_len = tr.read_message(&ct, &mut buf).unwrap();
            assert_eq!(&buf[..pt_len], b"\x00hello");
        });

        let mut client_tr = dial_sync(&mut a, &wire_kp, &head_kp.public, site).unwrap();
        let mut ct = vec![0u8; 64];
        let n = client_tr.write_message(b"\x00hello", &mut ct).unwrap();
        write_frame_sync(&mut a, &ct[..n]).unwrap();
        server.join().unwrap();

        // Wrong pinned key must be rejected before msg 3.
        let wrong_kp = generate_keypair();
        let (mut a2, mut b2) = UnixStream::pair().unwrap();
        let head_priv = head_kp.private;
        let server2 = thread::spawn(move || {
            let params: snow::params::NoiseParams = NOISE_PATTERN.parse().unwrap();
            let pro = prologue(site);
            let mut hs = snow::Builder::new(params)
                .local_private_key(&head_priv)
                .unwrap()
                .prologue(&pro)
                .unwrap()
                .build_responder()
                .unwrap();
            let mut buf = vec![0u8; MAX_NOISE_MSG];
            let m1 = read_frame_sync(&mut b2).unwrap();
            hs.read_message(&m1, &mut buf).unwrap();
            let n = hs.write_message(&[], &mut buf).unwrap();
            write_frame_sync(&mut b2, &buf[..n]).unwrap();
            // Client must drop without sending msg 3.
            assert!(read_frame_sync(&mut b2).is_err());
        });

        let err = dial_sync(&mut a2, &wire_kp, &wrong_kp.public, site).unwrap_err();
        assert!(err.to_string().contains("pinned HEAD"));
        drop(a2);
        server2.join().unwrap();
    }
}
