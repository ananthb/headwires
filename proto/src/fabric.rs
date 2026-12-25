//! Shared fabric protocol primitives (§5.2, §5.3, §5.4, §5.10):
//! - Raw ethertype `0x8899` announcements ([`HwAnnounce`]) and demultiplexed
//!   link framing ([`LinkFrame`])
//! - Encrypted in-session messages ([`LinkMsg`]) including chunked
//!   `wires.signed` gossip ([`split_wires_chunks`], [`WiresReassembler`])
//! - Canonical Noise_XX link handshake ([`fabric_prologue`],
//!   [`is_handshake_initiator`], [`FabricHandshake`]) and transport
//!   ([`FabricTransport`])

use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};

use crate::id::wire_id;
use crate::noise::{Keypair, MAX_NOISE_MSG, NOISE_PATTERN, TAG_LEN};

/// Raw ethertype for wired fabric announcements and Noise link sessions (§5.2, §5.10).
pub const FABRIC_ETHERTYPE: u16 = 0x8899;

/// IEEE 802.1AB / link-local nearest-bridge multicast MAC (never forwarded by compliant switches).
pub const FABRIC_MCAST_MAC: [u8; 6] = [0x01, 0x80, 0xc2, 0x00, 0x00, 0x0e];

/// Announcement frame magic (`"HWFA"`, §5.2).
pub const ANNOUNCE_MAGIC: [u8; 4] = *b"HWFA";
/// Announcement format version (§5.2).
pub const ANNOUNCE_VERSION: u8 = 1;
/// Exact wire size of [`HwAnnounce`] in bytes (§5.2).
pub const ANNOUNCE_LEN: usize = 62;

/// Noise link frame magic (`"HWNL"`, §5.10).
pub const LINK_MAGIC: [u8; 4] = *b"HWNL";
/// Noise link frame format version.
pub const LINK_VERSION: u8 = 1;

/// Sentinel `path_cost` advertising no path to the gateway (§5.2, §5.4).
pub const PATH_COST_NONE: u32 = u32::MAX;

/// Maximum entries in [`HwAnnounce::path`] (§5.2).
pub const MAX_PATH_HOPS: usize = 4;
/// Maximum wireless backhaul hops (§5.4).
pub const MAX_WIRELESS_HOPS: u8 = 2;

/// Periodic fabric announcement interval (§5.2).
pub const ANNOUNCE_INTERVAL: Duration = Duration::from_secs(1);
/// Port quarantine listen window on carrier up (§5.3).
pub const QUARANTINE_LISTEN_WINDOW: Duration = Duration::from_secs(2);
/// Hold-down before changing a port's role (§5.3).
pub const ROLE_CHANGE_HOLDDOWN: Duration = Duration::from_secs(10);
/// Per-port Noise handshake rate-limit floor (§5.2).
pub const HANDSHAKE_RATE_LIMIT: Duration = Duration::from_secs(2);
/// Negative cache TTL for keys that fail authorisation (§5.2).
pub const NEGATIVE_CACHE_TTL: Duration = Duration::from_secs(15 * 60);
/// Authenticated link heartbeat interval (§5.10).
pub const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(10);
/// Consecutive missed heartbeats before returning port to quarantine (§5.10).
pub const HEARTBEAT_MISSED_LIMIT: u32 = 3;
/// Link session rekey interval (§5.10).
pub const LINK_REKEY_INTERVAL: Duration = Duration::from_secs(3600);
/// Time to wait in BOOT for a finite wired path cost before entering CLAIM (§5.5).
pub const BOOT_WIRED_WAIT: Duration = Duration::from_secs(5);
/// Continuous finite wired cost required before failing back from WIRELESS to WIRED (§5.5).
pub const WIRELESS_FAILBACK_STABLE: Duration = Duration::from_secs(30);
/// Per-rank deferral step in the wired-segment claim protocol (§5.6).
pub const CLAIM_RANK_STEP: Duration = Duration::from_millis(200);
/// Hysteresis duration before re-parenting to a better wireless parent (§5.4).
pub const REPARENT_HYSTERESIS: Duration = Duration::from_secs(10);
/// Additive path cost for one authenticated wired hop (§5.5).
pub const WIRED_HOP_COST: u32 = 10;
/// Additive path cost for one wireless backhaul hop (§5.5, §5.6).
pub const WIRELESS_HOP_COST: u32 = 1000;
/// Score margin a candidate wireless parent must sustain over the incumbent (§5.4).
pub const REPARENT_SCORE_MARGIN: u32 = 150;

// Announcement flag bits (§5.2).
pub const FLAG_WIRED_UPLINK: u16 = 1 << 0;
pub const FLAG_WIRELESS_UPLINK: u16 = 1 << 1;
pub const FLAG_CLAIMING: u16 = 1 << 2;
pub const FLAG_MESHING_ENABLED: u16 = 1 << 3;
pub const FLAG_WAN_PRESENT: u16 = 1 << 4;
pub const FLAG_SERVING_DHCP: u16 = 1 << 5;
pub const FLAG_GATEWAY_ELIGIBLE: u16 = 1 << 6;
pub const FLAG_PARENT_ELIGIBLE: u16 = 1 << 7;

/// Maximum accepted raw `0x8899` payload length (standard Ethernet MTU).
pub const MAX_LINK_FRAME_LEN: usize = 1500;
/// Maximum interface/port name length carried in handshake frames.
pub const MAX_PORT_NAME_LEN: usize = 64;
/// Maximum reassembled `wires.signed` blob size (256 KiB).
pub const MAX_WIRES_BLOB_LEN: usize = 256 * 1024;
/// Default chunk payload size for `wires.signed` relay over Ethernet MTU.
pub const DEFAULT_WIRES_CHUNK_SIZE: usize = 1200;

/// Minimum Ethernet payload length (excluding 14-byte header and 4-byte FCS).
const ETH_MIN_PAYLOAD_LEN: usize = 46;

const LINK_KIND_HANDSHAKE: u8 = 1;
const LINK_KIND_TRANSPORT: u8 = 2;

const LINK_HANDSHAKE_HDR_LEN: usize = 20; // magic(4)+ver(1)+kind(1)+sid(4)+wid(6)+step(1)+plen(1)+dlen(2)
const LINK_TRANSPORT_HDR_LEN: usize = 18; // magic(4)+ver(1)+kind(1)+sid(4)+wid(6)+clen(2)

const MSG_HEARTBEAT_PING: u8 = 1;
const MSG_HEARTBEAT_PONG: u8 = 2;
const MSG_REKEY: u8 = 3;
const MSG_WIRES_REQUEST: u8 = 4;
const MSG_WIRES_CHUNK: u8 = 5;

const LINK_PROLOGUE_PREFIX: &[u8] = b"headwire-link-1:";

/// Unauthenticated fabric announcement payload (`doc/design.md` §5.2).
///
/// Wire layout (62 bytes, big-endian):
/// - `[0..4]`   `magic = "HWFA"`
/// - `[4]`      `version = 1`
/// - `[5]`      `_pad = 0`
/// - `[6..8]`   `flags: u16`
/// - `[8..14]`  `wire_id: [u8; 6]`
/// - `[14..20]` `root_id: [u8; 6]`
/// - `[20..28]` `site_id: [u8; 8]`
/// - `[28..32]` `path_cost: u32`
/// - `[32..36]` `wires_version: u32`
/// - `[36]`     `hop_count: u8`
/// - `[37]`     `path_len: u8`
/// - `[38..62]` `path: [[u8; 6]; 4]`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HwAnnounce {
    pub flags: u16,
    pub wire_id: [u8; 6],
    pub root_id: [u8; 6],
    pub site_id: [u8; 8],
    pub path_cost: u32,
    pub wires_version: u32,
    pub hop_count: u8,
    pub path_len: u8,
    pub path: [[u8; 6]; MAX_PATH_HOPS],
}

impl HwAnnounce {
    /// Encodes this announcement into the exact 62-byte big-endian wire format.
    pub fn encode(&self) -> [u8; ANNOUNCE_LEN] {
        let mut out = [0u8; ANNOUNCE_LEN];
        out[0..4].copy_from_slice(&ANNOUNCE_MAGIC);
        out[4] = ANNOUNCE_VERSION;
        out[5] = 0; // _pad
        out[6..8].copy_from_slice(&self.flags.to_be_bytes());
        out[8..14].copy_from_slice(&self.wire_id);
        out[14..20].copy_from_slice(&self.root_id);
        out[20..28].copy_from_slice(&self.site_id);
        out[28..32].copy_from_slice(&self.path_cost.to_be_bytes());
        out[32..36].copy_from_slice(&self.wires_version.to_be_bytes());
        out[36] = self.hop_count;
        let path_len = self.path_len.min(MAX_PATH_HOPS as u8);
        out[37] = path_len;
        for (i, hop) in self.path.iter().enumerate() {
            let start = 38 + i * 6;
            out[start..start + 6].copy_from_slice(hop);
        }
        out
    }

    /// Decodes a 62-byte big-endian `hw_announce` frame.
    pub fn decode(buf: &[u8]) -> Result<Self> {
        if buf.len() != ANNOUNCE_LEN {
            bail!(
                "hw_announce length is {} bytes, want {}",
                buf.len(),
                ANNOUNCE_LEN
            );
        }
        if buf[0..4] != ANNOUNCE_MAGIC {
            bail!("hw_announce invalid magic {:?}", &buf[0..4]);
        }
        if buf[4] != ANNOUNCE_VERSION {
            bail!("hw_announce unsupported version {}", buf[4]);
        }
        let path_len = buf[37];
        if path_len as usize > MAX_PATH_HOPS {
            bail!(
                "hw_announce path_len {} exceeds max {}",
                path_len,
                MAX_PATH_HOPS
            );
        }

        let mut wire_id = [0u8; 6];
        wire_id.copy_from_slice(&buf[8..14]);
        let mut root_id = [0u8; 6];
        root_id.copy_from_slice(&buf[14..20]);
        let mut site_id = [0u8; 8];
        site_id.copy_from_slice(&buf[20..28]);

        let mut path = [[0u8; 6]; MAX_PATH_HOPS];
        for (i, slot) in path.iter_mut().enumerate() {
            let start = 38 + i * 6;
            slot.copy_from_slice(&buf[start..start + 6]);
        }

        Ok(Self {
            flags: u16::from_be_bytes([buf[6], buf[7]]),
            wire_id,
            root_id,
            site_id,
            path_cost: u32::from_be_bytes([buf[28], buf[29], buf[30], buf[31]]),
            wires_version: u32::from_be_bytes([buf[32], buf[33], buf[34], buf[35]]),
            hop_count: buf[36],
            path_len,
            path,
        })
    }

    /// Returns true if all bits in `bit` are set in `self.flags`.
    #[inline]
    pub fn has_flag(&self, bit: u16) -> bool {
        (self.flags & bit) == bit && bit != 0
    }

    /// Returns true if `id` appears within the active `path[..path_len]` entries.
    pub fn contains_in_path(&self, id: &[u8; 6]) -> bool {
        let len = (self.path_len as usize).min(MAX_PATH_HOPS);
        self.path[..len].iter().any(|hop| hop == id)
    }

    /// Returns true when this announcement advertises a finite gateway path cost.
    #[inline]
    pub fn is_finite_cost(&self) -> bool {
        self.path_cost != PATH_COST_NONE
    }
}

/// Demultiplexed frame carried on ethertype `0x8899` (§5.2, §5.10).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkFrame {
    /// Unauthenticated periodic announcement (`"HWFA"`).
    Announce(HwAnnounce),
    /// Noise_XX handshake frame (`"HWNL"`, ver=1, kind=1).
    Handshake {
        session_id: u32,
        step: u8,
        sender_wire_id: [u8; 6],
        sender_port: String,
        payload: Vec<u8>,
    },
    /// Encrypted Noise transport frame (`"HWNL"`, ver=1, kind=2).
    Transport {
        session_id: u32,
        sender_wire_id: [u8; 6],
        ciphertext: Vec<u8>,
    },
}

impl LinkFrame {
    /// Encodes a [`LinkFrame`] into bytes ready for an ethertype `0x8899` payload.
    pub fn encode(&self) -> Result<Vec<u8>> {
        match self {
            LinkFrame::Announce(ann) => Ok(ann.encode().to_vec()),
            LinkFrame::Handshake {
                session_id,
                step,
                sender_wire_id,
                sender_port,
                payload,
            } => {
                if !(1..=3).contains(step) {
                    bail!("handshake step {step} out of range 1..=3");
                }
                let port_bytes = sender_port.as_bytes();
                if port_bytes.len() > MAX_PORT_NAME_LEN {
                    bail!(
                        "sender_port length {} exceeds max {}",
                        port_bytes.len(),
                        MAX_PORT_NAME_LEN
                    );
                }
                let total = LINK_HANDSHAKE_HDR_LEN
                    .checked_add(port_bytes.len())
                    .and_then(|n| n.checked_add(payload.len()))
                    .ok_or_else(|| anyhow!("handshake frame length overflow"))?;
                if total > MAX_LINK_FRAME_LEN {
                    bail!("handshake frame of {total} bytes exceeds max {MAX_LINK_FRAME_LEN}");
                }
                let payload_len =
                    u16::try_from(payload.len()).context("handshake payload length exceeds u16")?;

                let mut buf = Vec::with_capacity(total);
                buf.extend_from_slice(&LINK_MAGIC);
                buf.push(LINK_VERSION);
                buf.push(LINK_KIND_HANDSHAKE);
                buf.extend_from_slice(&session_id.to_be_bytes());
                buf.extend_from_slice(sender_wire_id);
                buf.push(*step);
                buf.push(port_bytes.len() as u8);
                buf.extend_from_slice(&payload_len.to_be_bytes());
                buf.extend_from_slice(port_bytes);
                buf.extend_from_slice(payload);
                Ok(buf)
            }
            LinkFrame::Transport {
                session_id,
                sender_wire_id,
                ciphertext,
            } => {
                let total = LINK_TRANSPORT_HDR_LEN
                    .checked_add(ciphertext.len())
                    .ok_or_else(|| anyhow!("transport frame length overflow"))?;
                if total > MAX_LINK_FRAME_LEN {
                    bail!("transport frame of {total} bytes exceeds max {MAX_LINK_FRAME_LEN}");
                }
                let ct_len = u16::try_from(ciphertext.len())
                    .context("transport ciphertext length exceeds u16")?;

                let mut buf = Vec::with_capacity(total);
                buf.extend_from_slice(&LINK_MAGIC);
                buf.push(LINK_VERSION);
                buf.push(LINK_KIND_TRANSPORT);
                buf.extend_from_slice(&session_id.to_be_bytes());
                buf.extend_from_slice(sender_wire_id);
                buf.extend_from_slice(&ct_len.to_be_bytes());
                buf.extend_from_slice(ciphertext);
                Ok(buf)
            }
        }
    }

    /// Decodes a raw `0x8899` payload into a [`LinkFrame`].
    ///
    /// Accepts trailing all-zero Ethernet minimum-frame padding up to 46 bytes
    /// on short `HWNL` frames, and rejects malformed, truncated, or oversized frames.
    pub fn decode(buf: &[u8]) -> Result<Self> {
        if buf.len() > MAX_LINK_FRAME_LEN {
            bail!(
                "link frame length {} exceeds max {}",
                buf.len(),
                MAX_LINK_FRAME_LEN
            );
        }
        if buf.len() < 4 {
            bail!("link frame truncated ({} bytes)", buf.len());
        }

        if buf[0..4] == ANNOUNCE_MAGIC {
            return Ok(LinkFrame::Announce(HwAnnounce::decode(buf)?));
        }

        if buf[0..4] != LINK_MAGIC {
            bail!("unknown fabric frame magic {:?}", &buf[0..4]);
        }
        if buf.len() < 16 {
            bail!("HWNL header truncated ({} bytes)", buf.len());
        }
        if buf[4] != LINK_VERSION {
            bail!("HWNL unsupported version {}", buf[4]);
        }

        let kind = buf[5];
        let session_id = u32::from_be_bytes([buf[6], buf[7], buf[8], buf[9]]);
        let mut sender_wire_id = [0u8; 6];
        sender_wire_id.copy_from_slice(&buf[10..16]);

        match kind {
            LINK_KIND_HANDSHAKE => {
                if buf.len() < LINK_HANDSHAKE_HDR_LEN {
                    bail!("HWNL handshake header truncated ({} bytes)", buf.len());
                }
                let step = buf[16];
                if !(1..=3).contains(&step) {
                    bail!("HWNL handshake step {step} out of range 1..=3");
                }
                let port_len = buf[17] as usize;
                if port_len > MAX_PORT_NAME_LEN {
                    bail!("HWNL sender_port length {port_len} exceeds max {MAX_PORT_NAME_LEN}");
                }
                let payload_len = u16::from_be_bytes([buf[18], buf[19]]) as usize;
                let port_end = LINK_HANDSHAKE_HDR_LEN + port_len;
                let needed = port_end
                    .checked_add(payload_len)
                    .ok_or_else(|| anyhow!("HWNL handshake length overflow"))?;
                check_frame_len(buf, needed)?;

                let sender_port = std::str::from_utf8(&buf[LINK_HANDSHAKE_HDR_LEN..port_end])
                    .context("HWNL sender_port invalid utf-8")?
                    .to_string();
                let payload = buf[port_end..needed].to_vec();

                Ok(LinkFrame::Handshake {
                    session_id,
                    step,
                    sender_wire_id,
                    sender_port,
                    payload,
                })
            }
            LINK_KIND_TRANSPORT => {
                if buf.len() < LINK_TRANSPORT_HDR_LEN {
                    bail!("HWNL transport header truncated ({} bytes)", buf.len());
                }
                let ct_len = u16::from_be_bytes([buf[16], buf[17]]) as usize;
                let needed = LINK_TRANSPORT_HDR_LEN
                    .checked_add(ct_len)
                    .ok_or_else(|| anyhow!("HWNL transport length overflow"))?;
                check_frame_len(buf, needed)?;

                let ciphertext = buf[LINK_TRANSPORT_HDR_LEN..needed].to_vec();
                Ok(LinkFrame::Transport {
                    session_id,
                    sender_wire_id,
                    ciphertext,
                })
            }
            other => bail!("HWNL unknown kind {other}"),
        }
    }
}

fn check_frame_len(buf: &[u8], needed: usize) -> Result<()> {
    if buf.len() < needed {
        bail!(
            "HWNL frame truncated: got {} bytes, need {needed}",
            buf.len()
        );
    }
    if buf.len() > needed {
        // Allow standard Ethernet minimum-frame zero padding up to 46 bytes.
        let is_eth_zero_pad = needed < ETH_MIN_PAYLOAD_LEN
            && buf.len() <= ETH_MIN_PAYLOAD_LEN
            && buf[needed..].iter().all(|&b| b == 0);
        if !is_eth_zero_pad {
            bail!(
                "HWNL frame has {} unexpected trailing bytes",
                buf.len() - needed
            );
        }
    }
    Ok(())
}

/// Plaintext application message carried inside [`LinkFrame::Transport`] (§5.10).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkMsg {
    /// Authenticated liveness ping carrying the sender's current `wires.signed` version.
    HeartbeatPing { seq: u32, wires_version: u64 },
    /// Authenticated liveness pong echoing `seq` and carrying the responder's `wires.signed` version.
    HeartbeatPong { seq: u32, wires_version: u64 },
    /// Signals that the sender is rotating its outgoing Noise transport key immediately after this message.
    Rekey,
    /// Requests the peer's `wires.signed` blob if newer than `held_version`.
    WiresRequest { held_version: u64 },
    /// One chunk of a `wires.signed` blob being relayed peer-to-peer.
    WiresChunk {
        version: u64,
        total_len: u32,
        offset: u32,
        data: Vec<u8>,
    },
}

impl LinkMsg {
    /// Encodes this plaintext message for encryption inside [`LinkFrame::Transport`].
    pub fn encode(&self) -> Result<Vec<u8>> {
        match self {
            LinkMsg::HeartbeatPing { seq, wires_version } => {
                let mut buf = Vec::with_capacity(13);
                buf.push(MSG_HEARTBEAT_PING);
                buf.extend_from_slice(&seq.to_be_bytes());
                buf.extend_from_slice(&wires_version.to_be_bytes());
                Ok(buf)
            }
            LinkMsg::HeartbeatPong { seq, wires_version } => {
                let mut buf = Vec::with_capacity(13);
                buf.push(MSG_HEARTBEAT_PONG);
                buf.extend_from_slice(&seq.to_be_bytes());
                buf.extend_from_slice(&wires_version.to_be_bytes());
                Ok(buf)
            }
            LinkMsg::Rekey => Ok(vec![MSG_REKEY]),
            LinkMsg::WiresRequest { held_version } => {
                let mut buf = Vec::with_capacity(9);
                buf.push(MSG_WIRES_REQUEST);
                buf.extend_from_slice(&held_version.to_be_bytes());
                Ok(buf)
            }
            LinkMsg::WiresChunk {
                version,
                total_len,
                offset,
                data,
            } => {
                if *total_len as usize > MAX_WIRES_BLOB_LEN {
                    bail!(
                        "wires chunk total_len {} exceeds max {}",
                        total_len,
                        MAX_WIRES_BLOB_LEN
                    );
                }
                let end = (*offset as usize)
                    .checked_add(data.len())
                    .ok_or_else(|| anyhow!("wires chunk offset overflow"))?;
                if end > *total_len as usize {
                    bail!(
                        "wires chunk range {}..{} exceeds total_len {}",
                        offset,
                        end,
                        total_len
                    );
                }
                let data_len =
                    u16::try_from(data.len()).context("wires chunk data length exceeds u16")?;

                let mut buf = Vec::with_capacity(19 + data.len());
                buf.push(MSG_WIRES_CHUNK);
                buf.extend_from_slice(&version.to_be_bytes());
                buf.extend_from_slice(&total_len.to_be_bytes());
                buf.extend_from_slice(&offset.to_be_bytes());
                buf.extend_from_slice(&data_len.to_be_bytes());
                buf.extend_from_slice(data);
                Ok(buf)
            }
        }
    }

    /// Decodes a decrypted plaintext message from [`LinkFrame::Transport`].
    pub fn decode(buf: &[u8]) -> Result<Self> {
        let Some((&typ, rest)) = buf.split_first() else {
            bail!("empty link message");
        };
        match typ {
            MSG_HEARTBEAT_PING => {
                if rest.len() != 12 {
                    bail!("HeartbeatPing length {}, want 12", rest.len());
                }
                Ok(LinkMsg::HeartbeatPing {
                    seq: u32::from_be_bytes(rest[0..4].try_into().unwrap()),
                    wires_version: u64::from_be_bytes(rest[4..12].try_into().unwrap()),
                })
            }
            MSG_HEARTBEAT_PONG => {
                if rest.len() != 12 {
                    bail!("HeartbeatPong length {}, want 12", rest.len());
                }
                Ok(LinkMsg::HeartbeatPong {
                    seq: u32::from_be_bytes(rest[0..4].try_into().unwrap()),
                    wires_version: u64::from_be_bytes(rest[4..12].try_into().unwrap()),
                })
            }
            MSG_REKEY => {
                if !rest.is_empty() {
                    bail!("Rekey has {} trailing bytes", rest.len());
                }
                Ok(LinkMsg::Rekey)
            }
            MSG_WIRES_REQUEST => {
                if rest.len() != 8 {
                    bail!("WiresRequest length {}, want 8", rest.len());
                }
                Ok(LinkMsg::WiresRequest {
                    held_version: u64::from_be_bytes(rest[0..8].try_into().unwrap()),
                })
            }
            MSG_WIRES_CHUNK => {
                if rest.len() < 18 {
                    bail!("WiresChunk header truncated ({} bytes)", rest.len());
                }
                let version = u64::from_be_bytes(rest[0..8].try_into().unwrap());
                let total_len = u32::from_be_bytes(rest[8..12].try_into().unwrap());
                let offset = u32::from_be_bytes(rest[12..16].try_into().unwrap());
                let data_len = u16::from_be_bytes(rest[16..18].try_into().unwrap()) as usize;
                let data_slice = &rest[18..];
                if data_slice.len() != data_len {
                    bail!(
                        "WiresChunk data length mismatch: header says {data_len}, got {}",
                        data_slice.len()
                    );
                }
                if total_len as usize > MAX_WIRES_BLOB_LEN {
                    bail!(
                        "WiresChunk total_len {} exceeds max {}",
                        total_len,
                        MAX_WIRES_BLOB_LEN
                    );
                }
                let end = (offset as usize)
                    .checked_add(data_len)
                    .ok_or_else(|| anyhow!("WiresChunk offset overflow"))?;
                if end > total_len as usize {
                    bail!(
                        "WiresChunk range {}..{} exceeds total_len {}",
                        offset,
                        end,
                        total_len
                    );
                }
                Ok(LinkMsg::WiresChunk {
                    version,
                    total_len,
                    offset,
                    data: data_slice.to_vec(),
                })
            }
            other => bail!("unknown link message type {other}"),
        }
    }
}

/// Splits a signed `wires.signed` blob into [`LinkMsg::WiresChunk`] messages
/// bounded by `max_chunk_size` bytes of chunk data each.
pub fn split_wires_chunks(version: u64, blob: &[u8], max_chunk_size: usize) -> Vec<LinkMsg> {
    if blob.is_empty() {
        return Vec::new();
    }
    let chunk_size = max_chunk_size.max(1);
    let total_len = blob.len() as u32;
    let mut out = Vec::with_capacity(blob.len().div_ceil(chunk_size));
    let mut offset = 0usize;
    for chunk in blob.chunks(chunk_size) {
        out.push(LinkMsg::WiresChunk {
            version,
            total_len,
            offset: offset as u32,
            data: chunk.to_vec(),
        });
        offset += chunk.len();
    }
    out
}

/// Safely reassembles chunked `wires.signed` blobs received over a fabric link.
///
/// Enforces [`MAX_WIRES_BLOB_LEN`], tolerates out-of-order and duplicate chunks,
/// ignores chunks for older versions than the in-progress transfer, and resets
/// automatically when a newer version starts arriving.
#[derive(Debug, Default)]
pub struct WiresReassembler {
    version: Option<u64>,
    total_len: usize,
    buf: Vec<u8>,
    bitmap: Vec<u8>,
    filled: usize,
}

impl WiresReassembler {
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the version currently being reassembled, if any.
    pub fn current_version(&self) -> Option<u64> {
        self.version
    }

    /// Clears any in-progress reassembly state.
    pub fn reset(&mut self) {
        self.version = None;
        self.total_len = 0;
        self.buf.clear();
        self.bitmap.clear();
        self.filled = 0;
    }

    /// Feeds a [`LinkMsg::WiresChunk`] directly into the reassembler.
    pub fn push_msg(&mut self, msg: &LinkMsg) -> Result<Option<(u64, Vec<u8>)>> {
        match msg {
            LinkMsg::WiresChunk {
                version,
                total_len,
                offset,
                data,
            } => self.push(*version, *total_len, *offset, data),
            _ => bail!("expected WiresChunk message"),
        }
    }

    /// Feeds one chunk. Returns `Ok(Some((version, blob)))` once every byte of
    /// `0..total_len` has been received, resetting internal state for the next transfer.
    pub fn push(
        &mut self,
        version: u64,
        total_len: u32,
        offset: u32,
        data: &[u8],
    ) -> Result<Option<(u64, Vec<u8>)>> {
        let total = total_len as usize;
        if total == 0 {
            bail!("wires chunk has zero total_len");
        }
        if total > MAX_WIRES_BLOB_LEN {
            bail!("wires blob size {total} exceeds max {MAX_WIRES_BLOB_LEN}");
        }
        let start = offset as usize;
        let end = start
            .checked_add(data.len())
            .ok_or_else(|| anyhow!("wires chunk offset overflow"))?;
        if end > total {
            bail!("wires chunk {start}..{end} exceeds total_len {total}");
        }

        match self.version {
            Some(cur) if version < cur => {
                // Ignore stale chunks from an older version.
                return Ok(None);
            }
            Some(cur) if version == cur => {
                if total != self.total_len {
                    bail!(
                        "inconsistent total_len {total} for wires version {version} (expected {})",
                        self.total_len
                    );
                }
            }
            _ => {
                // New or newer version: allocate fresh reassembly buffers.
                self.version = Some(version);
                self.total_len = total;
                self.buf = vec![0u8; total];
                self.bitmap = vec![0u8; total.div_ceil(8)];
                self.filled = 0;
            }
        }

        for (i, &byte) in data.iter().enumerate() {
            let pos = start + i;
            let bit = 1u8 << (pos & 7);
            let slot = &mut self.bitmap[pos >> 3];
            if (*slot & bit) == 0 {
                *slot |= bit;
                self.buf[pos] = byte;
                self.filled += 1;
            } else if self.buf[pos] != byte {
                bail!("conflicting byte at offset {pos} for wires version {version}");
            }
        }

        if self.filled == self.total_len {
            let completed = std::mem::take(&mut self.buf);
            self.reset();
            Ok(Some((version, completed)))
        } else {
            Ok(None)
        }
    }
}

/// Computes the canonical fabric link Noise prologue (§5.10).
///
/// Sorts the two `(wire_id, port)` endpoints lexicographically so both peers
/// derive identical prologue bytes regardless of role:
/// `"headwire-link-1:" || site_id8 || low_id || u16_be(low_port.len()) || low_port || high_id || u16_be(high_port.len()) || high_port`
pub fn fabric_prologue(
    site_id8: &[u8; 8],
    id_a: &[u8; 6],
    port_a: &str,
    id_b: &[u8; 6],
    port_b: &str,
) -> Vec<u8> {
    let ((low_id, low_port), (high_id, high_port)) = if (id_a, port_a) <= (id_b, port_b) {
        ((id_a, port_a), (id_b, port_b))
    } else {
        ((id_b, port_b), (id_a, port_a))
    };

    let low_bytes = low_port.as_bytes();
    let high_bytes = high_port.as_bytes();

    let mut out = Vec::with_capacity(
        LINK_PROLOGUE_PREFIX.len() + 8 + 6 + 2 + low_bytes.len() + 6 + 2 + high_bytes.len(),
    );
    out.extend_from_slice(LINK_PROLOGUE_PREFIX);
    out.extend_from_slice(site_id8);
    out.extend_from_slice(low_id);
    out.extend_from_slice(&(low_bytes.len() as u16).to_be_bytes());
    out.extend_from_slice(low_bytes);
    out.extend_from_slice(high_id);
    out.extend_from_slice(&(high_bytes.len() as u16).to_be_bytes());
    out.extend_from_slice(high_bytes);
    out
}

/// Deterministic initiator election for a pair of WIREs on a fabric link:
/// the peer with the lexicographically lower `wire_id` initiates so both sides
/// never race as dual initiators.
#[inline]
pub fn is_handshake_initiator(local_id: &[u8; 6], peer_id: &[u8; 6]) -> bool {
    local_id < peer_id
}

/// Message-driven Noise_XX_25519_ChaChaPoly_BLAKE2s handshake state machine for
/// authenticating a fabric link over ethertype `0x8899` (§5.10).
pub struct FabricHandshake {
    state: snow::HandshakeState,
    initiator: bool,
    step: u8,
}

impl FabricHandshake {
    /// Creates an initiator handshake bound to `site_id8` and both `(wire_id, port)` endpoints.
    pub fn new_initiator(
        local_key: &Keypair,
        site_id8: &[u8; 8],
        local_id: &[u8; 6],
        local_port: &str,
        peer_id: &[u8; 6],
        peer_port: &str,
    ) -> Result<Self> {
        let params: snow::params::NoiseParams =
            NOISE_PATTERN.parse().context("parse Noise pattern")?;
        let pro = fabric_prologue(site_id8, local_id, local_port, peer_id, peer_port);
        let state = snow::Builder::new(params)
            .local_private_key(&local_key.private)
            .context("set fabric Noise local private key")?
            .prologue(&pro)
            .context("set fabric Noise prologue")?
            .build_initiator()
            .context("build fabric Noise initiator")?;
        Ok(Self {
            state,
            initiator: true,
            step: 0,
        })
    }

    /// Creates a responder handshake bound to `site_id8` and both `(wire_id, port)` endpoints.
    pub fn new_responder(
        local_key: &Keypair,
        site_id8: &[u8; 8],
        local_id: &[u8; 6],
        local_port: &str,
        peer_id: &[u8; 6],
        peer_port: &str,
    ) -> Result<Self> {
        let params: snow::params::NoiseParams =
            NOISE_PATTERN.parse().context("parse Noise pattern")?;
        let pro = fabric_prologue(site_id8, local_id, local_port, peer_id, peer_port);
        let state = snow::Builder::new(params)
            .local_private_key(&local_key.private)
            .context("set fabric Noise local private key")?
            .prologue(&pro)
            .context("set fabric Noise prologue")?
            .build_responder()
            .context("build fabric Noise responder")?;
        Ok(Self {
            state,
            initiator: false,
            step: 0,
        })
    }

    pub fn is_initiator(&self) -> bool {
        self.initiator
    }

    /// Last completed handshake step (`0` before msg 1, `3` when complete).
    pub fn step(&self) -> u8 {
        self.step
    }

    pub fn is_handshake_finished(&self) -> bool {
        self.state.is_handshake_finished()
    }

    /// Produces the next outgoing Noise handshake message and its step number (`1`, `2`, or `3`).
    pub fn write_message(&mut self) -> Result<(u8, Vec<u8>)> {
        let next_step = self.step + 1;
        if next_step > 3 {
            bail!("fabric handshake already complete");
        }
        let mut buf = vec![0u8; 256];
        let n = self
            .state
            .write_message(&[], &mut buf)
            .with_context(|| format!("fabric handshake write step {next_step}"))?;
        buf.truncate(n);
        self.step = next_step;
        Ok((next_step, buf))
    }

    /// Processes an incoming Noise handshake message at `step` (`1`, `2`, or `3`).
    pub fn read_message(&mut self, step: u8, payload: &[u8]) -> Result<()> {
        let expected = self.step + 1;
        if step != expected {
            bail!("unexpected fabric handshake step {step}, want {expected}");
        }
        let mut buf = vec![0u8; 256];
        self.state
            .read_message(payload, &mut buf)
            .with_context(|| format!("fabric handshake read step {step}"))?;
        self.step = step;
        Ok(())
    }

    /// Returns the authenticated remote static X25519 public key once received
    /// (after step 2 for the initiator, after step 3 for the responder).
    pub fn remote_static(&self) -> Option<[u8; 32]> {
        self.state
            .get_remote_static()
            .and_then(|s| s.try_into().ok())
    }

    /// Transitions a completed handshake into [`FabricTransport`].
    pub fn into_transport(self) -> Result<FabricTransport> {
        if !self.state.is_handshake_finished() {
            bail!("fabric handshake is not finished (at step {})", self.step);
        }
        let remote_static: [u8; 32] = self
            .state
            .get_remote_static()
            .ok_or_else(|| anyhow!("missing remote static key after Noise_XX"))?
            .try_into()
            .map_err(|_| anyhow!("remote static key is not 32 bytes"))?;
        let state = self
            .state
            .into_transport_mode()
            .context("enter fabric Noise transport mode")?;
        Ok(FabricTransport {
            state,
            remote_static,
        })
    }
}

/// Established Noise transport session for a fabric link (§5.10).
///
/// Encrypting or decrypting [`LinkMsg::Rekey`] automatically rotates the
/// outgoing or incoming cipher state respectively.
pub struct FabricTransport {
    state: snow::TransportState,
    remote_static: [u8; 32],
}

impl FabricTransport {
    /// Authenticated remote static X25519 public key.
    pub fn remote_static(&self) -> &[u8; 32] {
        &self.remote_static
    }

    /// Derived 6-byte `wire_id` of the authenticated peer.
    pub fn remote_wire_id(&self) -> [u8; 6] {
        wire_id(&self.remote_static)
    }

    /// Encodes and encrypts `msg` into a Noise transport ciphertext.
    ///
    /// When `msg` is [`LinkMsg::Rekey`], rotates the outgoing cipher state
    /// immediately after encrypting the frame.
    pub fn encrypt_msg(&mut self, msg: &LinkMsg) -> Result<Vec<u8>> {
        let pt = msg.encode()?;
        if pt.len() + TAG_LEN > MAX_NOISE_MSG {
            bail!(
                "link message plaintext {} bytes exceeds Noise limit",
                pt.len()
            );
        }
        let mut out = vec![0u8; pt.len() + TAG_LEN];
        let n = self
            .state
            .write_message(&pt, &mut out)
            .context("fabric transport encrypt")?;
        out.truncate(n);
        if matches!(msg, LinkMsg::Rekey) {
            self.state.rekey_outgoing();
        }
        Ok(out)
    }

    /// Decrypts and decodes a Noise transport ciphertext into a [`LinkMsg`].
    ///
    /// When the decrypted message is [`LinkMsg::Rekey`], rotates the incoming
    /// cipher state immediately so subsequent frames decrypt under the new key.
    pub fn decrypt_msg(&mut self, ciphertext: &[u8]) -> Result<LinkMsg> {
        if ciphertext.len() < TAG_LEN || ciphertext.len() > MAX_NOISE_MSG {
            bail!("fabric ciphertext length {} out of range", ciphertext.len());
        }
        let mut pt = vec![0u8; ciphertext.len()];
        let n = self
            .state
            .read_message(ciphertext, &mut pt)
            .context("fabric transport decrypt")?;
        let msg = LinkMsg::decode(&pt[..n])?;
        if matches!(msg, LinkMsg::Rekey) {
            self.state.rekey_incoming();
        }
        Ok(msg)
    }

    /// Encrypts a [`LinkMsg::Rekey`] frame under the current outgoing key and
    /// immediately rotates the outgoing cipher state (§5.10 hourly rekey).
    pub fn rekey(&mut self) -> Result<Vec<u8>> {
        self.encrypt_msg(&LinkMsg::Rekey)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::id::site_id8;
    use crate::noise::generate_keypair;

    fn sample_announce() -> HwAnnounce {
        HwAnnounce {
            flags: FLAG_WIRED_UPLINK | FLAG_GATEWAY_ELIGIBLE | FLAG_PARENT_ELIGIBLE,
            wire_id: [0x01, 0x02, 0x03, 0x04, 0x05, 0x06],
            root_id: [0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff],
            site_id: site_id8("fabric-test-site"),
            path_cost: 100,
            wires_version: 42,
            hop_count: 2,
            path_len: 2,
            path: [
                [0x01, 0x02, 0x03, 0x04, 0x05, 0x06],
                [0x10, 0x20, 0x30, 0x40, 0x50, 0x60],
                [0; 6],
                [0; 6],
            ],
        }
    }

    #[test]
    fn announce_wire_layout_and_round_trip() {
        let ann = sample_announce();
        let bytes = ann.encode();
        assert_eq!(bytes.len(), ANNOUNCE_LEN);
        assert_eq!(&bytes[0..4], b"HWFA");
        assert_eq!(bytes[4], 1);
        assert_eq!(bytes[5], 0);
        assert_eq!(
            u16::from_be_bytes([bytes[6], bytes[7]]),
            FLAG_WIRED_UPLINK | FLAG_GATEWAY_ELIGIBLE | FLAG_PARENT_ELIGIBLE
        );
        assert_eq!(&bytes[8..14], &ann.wire_id);
        assert_eq!(&bytes[14..20], &ann.root_id);
        assert_eq!(&bytes[20..28], &ann.site_id);
        assert_eq!(
            u32::from_be_bytes([bytes[28], bytes[29], bytes[30], bytes[31]]),
            100
        );
        assert_eq!(
            u32::from_be_bytes([bytes[32], bytes[33], bytes[34], bytes[35]]),
            42
        );
        assert_eq!(bytes[36], 2);
        assert_eq!(bytes[37], 2);
        assert_eq!(&bytes[38..44], &ann.path[0]);
        assert_eq!(&bytes[44..50], &ann.path[1]);

        let decoded = HwAnnounce::decode(&bytes).unwrap();
        assert_eq!(decoded, ann);
        assert!(decoded.has_flag(FLAG_WIRED_UPLINK));
        assert!(decoded.has_flag(FLAG_GATEWAY_ELIGIBLE));
        assert!(!decoded.has_flag(FLAG_CLAIMING));
        assert!(!decoded.has_flag(0));
        assert!(decoded.is_finite_cost());
        assert!(decoded.contains_in_path(&[0x10, 0x20, 0x30, 0x40, 0x50, 0x60]));
        assert!(!decoded.contains_in_path(&[0; 6]));

        let mut infinite = ann;
        infinite.path_cost = PATH_COST_NONE;
        assert!(!infinite.is_finite_cost());
    }

    #[test]
    fn announce_rejects_malformed() {
        let valid = sample_announce().encode();
        assert!(HwAnnounce::decode(&valid[..61]).is_err());

        let mut bad_magic = valid;
        bad_magic[0] = b'X';
        assert!(HwAnnounce::decode(&bad_magic).is_err());

        let mut bad_ver = valid;
        bad_ver[4] = 2;
        assert!(HwAnnounce::decode(&bad_ver).is_err());

        let mut bad_path_len = valid;
        bad_path_len[37] = 5;
        assert!(HwAnnounce::decode(&bad_path_len).is_err());
    }

    #[test]
    fn link_frame_round_trip_and_eth_padding() {
        let ann = sample_announce();
        let f_ann = LinkFrame::Announce(ann);
        let enc = f_ann.encode().unwrap();
        assert_eq!(LinkFrame::decode(&enc).unwrap(), f_ann);

        let f_hs = LinkFrame::Handshake {
            session_id: 0xdead_beef,
            step: 1,
            sender_wire_id: [1, 2, 3, 4, 5, 6],
            sender_port: "lan3".to_string(),
            payload: vec![0xab; 32],
        };
        let enc_hs = f_hs.encode().unwrap();
        assert_eq!(LinkFrame::decode(&enc_hs).unwrap(), f_hs);

        // Short transport frame padded with zeros to 46-byte Ethernet minimum payload.
        let f_tr = LinkFrame::Transport {
            session_id: 7,
            sender_wire_id: [6, 5, 4, 3, 2, 1],
            ciphertext: vec![0x55; 17],
        };
        let mut enc_tr = f_tr.encode().unwrap();
        assert!(enc_tr.len() < ETH_MIN_PAYLOAD_LEN);
        enc_tr.resize(ETH_MIN_PAYLOAD_LEN, 0);
        assert_eq!(LinkFrame::decode(&enc_tr).unwrap(), f_tr);

        // Non-zero trailing garbage must be rejected.
        let mut bad_pad = enc_tr.clone();
        *bad_pad.last_mut().unwrap() = 1;
        assert!(LinkFrame::decode(&bad_pad).is_err());

        // Oversized frame must be rejected on both encode and decode.
        let oversized = LinkFrame::Transport {
            session_id: 1,
            sender_wire_id: [0; 6],
            ciphertext: vec![0; MAX_LINK_FRAME_LEN],
        };
        assert!(oversized.encode().is_err());
        assert!(LinkFrame::decode(&vec![0u8; MAX_LINK_FRAME_LEN + 1]).is_err());

        // Invalid handshake step must be rejected.
        let bad_step = LinkFrame::Handshake {
            session_id: 1,
            step: 4,
            sender_wire_id: [0; 6],
            sender_port: "lan0".to_string(),
            payload: vec![],
        };
        assert!(bad_step.encode().is_err());
    }

    #[test]
    fn link_msg_round_trip_and_reassembly() {
        let msgs = [
            LinkMsg::HeartbeatPing {
                seq: 11,
                wires_version: 99,
            },
            LinkMsg::HeartbeatPong {
                seq: 11,
                wires_version: 100,
            },
            LinkMsg::Rekey,
            LinkMsg::WiresRequest { held_version: 5 },
            LinkMsg::WiresChunk {
                version: 6,
                total_len: 10,
                offset: 4,
                data: vec![1, 2, 3, 4],
            },
        ];
        for m in &msgs {
            let enc = m.encode().unwrap();
            let dec = LinkMsg::decode(&enc).unwrap();
            assert_eq!(&dec, m);
        }

        // Chunk splitting + out-of-order + duplicate + version preemption reassembly.
        let blob: Vec<u8> = (0..5000).map(|i| (i % 251) as u8).collect();
        let chunks = split_wires_chunks(10, &blob, 1200);
        assert_eq!(chunks.len(), 5);

        let mut reasm = WiresReassembler::new();
        // Start with an older partial transfer (v9)
        let old_chunks = split_wires_chunks(9, &[0xff; 200], 100);
        assert!(reasm.push_msg(&old_chunks[0]).unwrap().is_none());
        assert_eq!(reasm.current_version(), Some(9));

        // Newer version (v10) arrives out of order and preempts v9.
        assert!(reasm.push_msg(&chunks[4]).unwrap().is_none());
        assert_eq!(reasm.current_version(), Some(10));
        // Stale v9 chunk is ignored.
        assert!(reasm.push_msg(&old_chunks[1]).unwrap().is_none());
        // Duplicate chunk is idempotent.
        assert!(reasm.push_msg(&chunks[4]).unwrap().is_none());
        assert!(reasm.push_msg(&chunks[1]).unwrap().is_none());
        assert!(reasm.push_msg(&chunks[3]).unwrap().is_none());
        assert!(reasm.push_msg(&chunks[0]).unwrap().is_none());
        let done = reasm.push_msg(&chunks[2]).unwrap().unwrap();
        assert_eq!(done.0, 10);
        assert_eq!(done.1, blob);
        assert_eq!(reasm.current_version(), None);

        // Guard against oversized blobs (> 256 KiB).
        assert!(reasm
            .push(11, (MAX_WIRES_BLOB_LEN + 1) as u32, 0, &[1, 2])
            .is_err());
    }

    #[test]
    fn fabric_prologue_is_symmetric_and_binds_site_and_ports() {
        let site = site_id8("my-site");
        let id_a = [0x01, 0x02, 0x03, 0x04, 0x05, 0x06];
        let id_b = [0x01, 0x02, 0x03, 0x04, 0x05, 0x07];

        assert!(is_handshake_initiator(&id_a, &id_b));
        assert!(!is_handshake_initiator(&id_b, &id_a));
        assert!(!is_handshake_initiator(&id_a, &id_a));

        let p_ab = fabric_prologue(&site, &id_a, "lan1", &id_b, "lan2");
        let p_ba = fabric_prologue(&site, &id_b, "lan2", &id_a, "lan1");
        assert_eq!(p_ab, p_ba);
        assert!(p_ab.starts_with(b"headwire-link-1:"));

        // Different port or different site changes the prologue.
        assert_ne!(p_ab, fabric_prologue(&site, &id_a, "lan9", &id_b, "lan2"));
        assert_ne!(
            p_ab,
            fabric_prologue(&site_id8("other"), &id_a, "lan1", &id_b, "lan2")
        );
    }

    #[test]
    fn fabric_handshake_transport_and_rekey_round_trip() {
        let site = site_id8("link-test");
        let kp_a = generate_keypair();
        let kp_b = generate_keypair();
        let id_a = wire_id(&kp_a.public);
        let id_b = wire_id(&kp_b.public);

        let (init_kp, init_id, init_port, resp_kp, resp_id, resp_port) =
            if is_handshake_initiator(&id_a, &id_b) {
                (&kp_a, id_a, "lan1", &kp_b, id_b, "lan2")
            } else {
                (&kp_b, id_b, "lan2", &kp_a, id_a, "lan1")
            };

        let mut init = FabricHandshake::new_initiator(
            init_kp, &site, &init_id, init_port, &resp_id, resp_port,
        )
        .unwrap();
        let mut resp = FabricHandshake::new_responder(
            resp_kp, &site, &resp_id, resp_port, &init_id, init_port,
        )
        .unwrap();

        let (s1, m1) = init.write_message().unwrap();
        assert_eq!(s1, 1);
        resp.read_message(s1, &m1).unwrap();

        let (s2, m2) = resp.write_message().unwrap();
        assert_eq!(s2, 2);
        init.read_message(s2, &m2).unwrap();
        assert_eq!(init.remote_static(), Some(resp_kp.public));

        let (s3, m3) = init.write_message().unwrap();
        assert_eq!(s3, 3);
        resp.read_message(s3, &m3).unwrap();
        assert_eq!(resp.remote_static(), Some(init_kp.public));

        assert!(init.is_handshake_finished());
        assert!(resp.is_handshake_finished());

        let mut tr_init = init.into_transport().unwrap();
        let mut tr_resp = resp.into_transport().unwrap();
        assert_eq!(tr_init.remote_static(), &resp_kp.public);
        assert_eq!(tr_init.remote_wire_id(), resp_id);
        assert_eq!(tr_resp.remote_static(), &init_kp.public);
        assert_eq!(tr_resp.remote_wire_id(), init_id);

        // Heartbeat ping/pong
        let ping = LinkMsg::HeartbeatPing {
            seq: 1,
            wires_version: 5,
        };
        let ct = tr_init.encrypt_msg(&ping).unwrap();
        assert_eq!(tr_resp.decrypt_msg(&ct).unwrap(), ping);

        let pong = LinkMsg::HeartbeatPong {
            seq: 1,
            wires_version: 6,
        };
        let ct_pong = tr_resp.encrypt_msg(&pong).unwrap();
        assert_eq!(tr_init.decrypt_msg(&ct_pong).unwrap(), pong);

        // Hourly rekey in initiator -> responder direction
        let ct_rekey = tr_init.rekey().unwrap();
        assert_eq!(tr_resp.decrypt_msg(&ct_rekey).unwrap(), LinkMsg::Rekey);

        // Traffic continues seamlessly after rekey
        let req = LinkMsg::WiresRequest { held_version: 5 };
        let ct_req = tr_init.encrypt_msg(&req).unwrap();
        assert_eq!(tr_resp.decrypt_msg(&ct_req).unwrap(), req);

        // Rekey in responder -> initiator direction
        let ct_rekey2 = tr_resp.rekey().unwrap();
        assert_eq!(tr_init.decrypt_msg(&ct_rekey2).unwrap(), LinkMsg::Rekey);
        let chunk = LinkMsg::WiresChunk {
            version: 6,
            total_len: 3,
            offset: 0,
            data: vec![7, 8, 9],
        };
        let ct_chunk = tr_resp.encrypt_msg(&chunk).unwrap();
        assert_eq!(tr_init.decrypt_msg(&ct_chunk).unwrap(), chunk);
    }

    #[test]
    fn fabric_handshake_fails_on_mismatched_prologue() {
        let site = site_id8("site-a");
        let kp_a = generate_keypair();
        let kp_b = generate_keypair();
        let id_a = wire_id(&kp_a.public);
        let id_b = wire_id(&kp_b.public);

        // Mismatched port name in prologue must fail authentication at msg 2.
        let mut init =
            FabricHandshake::new_initiator(&kp_a, &site, &id_a, "lan1", &id_b, "lan2").unwrap();
        let mut resp =
            FabricHandshake::new_responder(&kp_b, &site, &id_b, "lan9", &id_a, "lan1").unwrap();

        let (s1, m1) = init.write_message().unwrap();
        resp.read_message(s1, &m1).unwrap();
        let (s2, m2) = resp.write_message().unwrap();
        assert!(init.read_message(s2, &m2).is_err());
    }
}
