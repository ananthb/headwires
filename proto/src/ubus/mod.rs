//! Pure-Rust OpenWrt `blob`/`blobmsg` codec and synchronous `ubusd` wire
//! protocol client + object provider.

pub mod blob;
pub mod wire;

pub use blob::{decode_msg, encode_msg, BlobMsgType};
pub use wire::*;
