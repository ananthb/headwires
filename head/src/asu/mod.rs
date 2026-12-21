//! HEAD's client and content-addressed cache for an Attended Sysupgrade (ASU)
//! server (design §3).
//!
//! This client sends only the stateless subset of the build API — release,
//! target, profile, package set — so images are a pure function of the request
//! and cache identically everywhere. Device state never enters a build (§3).

pub mod cache;
pub mod client;

pub use cache::{cache_key, package_set_hash, Cache, CachedImage};
pub use client::{BuildError, BuildRequest, BuildResult, Client, Image};
