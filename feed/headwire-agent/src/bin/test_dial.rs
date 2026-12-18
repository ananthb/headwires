//! Interop proof: dial a real gateway (`head/src/gateway`) and run the whole
//! §6.1 surface against it — XX handshake, HEAD pinning, data frames,
//! ping/pong, and a client-initiated rekey.
//!
//! Test harness only; the agent daemon proper carries the production loop.
//!
//! Environment: `HW_HOST`, `HW_PORT`, `HW_SITE`, `HW_PRIV` (hex 32B),
//! `HW_HEAD_PUB` (hex 32B).

use std::env;
use std::net::TcpStream;
use std::process;

use anyhow::{bail, Context, Result};
use headwire_proto::noise::{
    dial_sync, keypair_from_private, read_frame_sync, write_frame_sync, FRAME_DATA, FRAME_PING,
    FRAME_PONG, FRAME_REKEY, MAX_NOISE_MSG,
};

fn decode_hex_32(var: &str) -> Result<[u8; 32]> {
    let val = env::var(var).with_context(|| format!("{var} unset"))?;
    if val.len() != 64 {
        bail!("{var} is not 32 hex bytes");
    }
    let bytes = hex::decode(&val).with_context(|| format!("{var} is not valid hex"))?;
    let mut out = [0u8; 32];
    out.copy_from_slice(&bytes);
    Ok(out)
}

fn send_typed(
    stream: &mut TcpStream,
    tr: &mut snow::TransportState,
    typ: u8,
    payload: &[u8],
) -> Result<()> {
    let mut pt = Vec::with_capacity(1 + payload.len());
    pt.push(typ);
    pt.extend_from_slice(payload);
    let mut ct = vec![0u8; pt.len() + 16];
    let n = tr.write_message(&pt, &mut ct).context("encrypt")?;
    write_frame_sync(stream, &ct[..n]).context("send frame")
}

fn recv_typed(stream: &mut TcpStream, tr: &mut snow::TransportState) -> Result<(u8, Vec<u8>)> {
    let ct = read_frame_sync(stream).context("recv frame")?;
    let mut pt = vec![0u8; MAX_NOISE_MSG];
    let n = tr.read_message(&ct, &mut pt).context("decrypt")?;
    if n < 1 {
        bail!("empty plaintext frame");
    }
    Ok((pt[0], pt[1..n].to_vec()))
}

fn run() -> Result<()> {
    let host = env::var("HW_HOST").context("HW_HOST unset")?;
    let port = env::var("HW_PORT").context("HW_PORT unset")?;
    let site = env::var("HW_SITE").context("HW_SITE unset")?;
    let s_priv = decode_hex_32("HW_PRIV")?;
    let head_pub = decode_hex_32("HW_HEAD_PUB")?;

    let kp = keypair_from_private(s_priv);
    let mut stream =
        TcpStream::connect(format!("{host}:{port}")).context("connect failed")?;

    let mut tr = dial_sync(&mut stream, &kp, &head_pub, &site)?;

    // Data echo.
    send_typed(&mut stream, &mut tr, FRAME_DATA, b"hello from rust")?;
    let (typ, payload) = recv_typed(&mut stream, &mut tr)?;
    if typ != FRAME_DATA || payload != b"re: hello from rust" {
        bail!("echo mismatch");
    }

    // Ping answered with pong.
    send_typed(&mut stream, &mut tr, FRAME_PING, &[])?;
    let (typ, _) = recv_typed(&mut stream, &mut tr)?;
    if typ != FRAME_PONG {
        bail!("no pong");
    }

    // Client-initiated rekey, then traffic must continue (§6.1).
    send_typed(&mut stream, &mut tr, FRAME_REKEY, &[])?;
    tr.rekey_outgoing();
    send_typed(&mut stream, &mut tr, FRAME_DATA, b"after rekey")?;
    let (typ, payload) = recv_typed(&mut stream, &mut tr)?;
    if typ != FRAME_DATA || payload != b"re: after rekey" {
        bail!("post-rekey echo mismatch");
    }

    println!("interop ok: handshake, pin, data, ping, rekey");
    Ok(())
}

fn main() {
    if let Err(e) = run() {
        eprintln!("test_dial: {e:#}");
        process::exit(1);
    }
}
