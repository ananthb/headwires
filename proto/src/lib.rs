//! Shared Headwires protocol primitives:
//! - [`id`]: device `wire_id`, `site_id8`, and human-readable `fingerprint`
//! - [`noise`]: Noise_XX_25519_ChaChaPoly_BLAKE2s constants, keypairs, prologue, and sync framing/handshake
//! - [`signed_list`]: signed membership list codec and verifier (`wires.signed`, `heads.signed`)
//! - [`fabric`]: `0x8899` fabric announcements, link framing, chunked gossip, and Noise_XX link sessions
//! - [`dpp`]: DPP P-384 identity & connector JWS, backhaul SSID derivation, beacon vendor IE codec, and OTA relay framing
//! - [`ubus`]: pure-Rust OpenWrt `blob`/`blobmsg` codec and sync `ubusd` client + object provider
//! - [`cosign`]: pure-Rust P-384 Sigstore cosign bundle verification

pub mod cosign;
pub mod dpp;
pub mod fabric;
pub mod id;
pub mod noise;
pub mod signed_list;
pub mod ubus;
