//! Shared Headwires protocol primitives:
//! - [`id`]: device `wire_id`, `site_id8`, and human-readable `fingerprint`
//! - [`noise`]: Noise_XX_25519_ChaChaPoly_BLAKE2s constants, keypairs, prologue, and sync framing/handshake
//! - [`ubus`]: pure-Rust OpenWrt `blob`/`blobmsg` codec and sync `ubusd` client + object provider

pub mod id;
pub mod noise;
pub mod ubus;
