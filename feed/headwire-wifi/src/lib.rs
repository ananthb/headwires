//! `headwire-wifi` — pure-Rust wireless backhaul daemon (design §5.4, §5.7, §5.8, §5.10, §5.11).
//!
//! Manages the hidden DPP backhaul AP (`bh-ap`) and hot-standby 4-address STA
//! (`bh-sta`), deterministic loop-free parent selection, beacon vendor IEs,
//! `deny_mac_file` enforcement, and OTA DPP relay forwarding.

pub mod config;
pub mod parent;
pub mod wpa;
