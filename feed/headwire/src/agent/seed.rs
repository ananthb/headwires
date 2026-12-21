//! `bootstrap.json` (§3): the seed.
//!
//! Everything in it is public; endpoints are optional when the HEAD is on-site
//! (§6.5), pins are not — a device with no pinned HEAD statics has nobody it
//! can trust and refuses to start rather than trusting whoever answers first.

use std::fs;
use std::path::Path;

use anyhow::{bail, Context, Result};
use headwire_proto::id::site_id8;
use headwire_proto::noise::MGMT_PORT;
use serde::Deserialize;

pub const MAX_PINS: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct EndpointAddr {
    pub host: String,
    pub port: u16,
}

impl std::fmt::Display for EndpointAddr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.host.contains(':') {
            write!(f, "[{}]:{}", self.host, self.port)
        } else {
            write!(f, "{}:{}", self.host, self.port)
        }
    }
}

#[derive(Debug, Clone)]
pub struct Seed {
    pub site_id: String,
    pub site8: [u8; 8],
    pub head_verify: [u8; 32],
    pub pins: Vec<[u8; 32]>,
    pub endpoints: Vec<EndpointAddr>,
    #[allow(dead_code)]
    pub mgmt_vlan: Option<i32>,
}

#[derive(Deserialize)]
struct RawSeed {
    site_id: Option<String>,
    head_endpoints: Option<Vec<serde_json::Value>>,
    head_statics: Option<Vec<serde_json::Value>>,
    head_verify: Option<String>,
    mgmt_vlan: Option<i32>,
}

fn decode_hex_32(s: &str) -> Option<[u8; 32]> {
    if s.len() != 64 {
        return None;
    }
    let bytes = hex::decode(s).ok()?;
    let mut out = [0u8; 32];
    out.copy_from_slice(&bytes);
    Some(out)
}

/// Parses `"host"`, `"host:port"`, or `"[v6addr]:port"` — §6.1's port (7788)
/// is the default.
pub fn parse_endpoint(s: &str) -> Option<EndpointAddr> {
    if s.is_empty() {
        return None;
    }

    if let Some(rest) = s.strip_prefix('[') {
        let end = rest.find(']')?;
        let host = &rest[..end];
        if host.is_empty() {
            return None;
        }
        let after = &rest[end + 1..];
        let port = if after.is_empty() {
            MGMT_PORT
        } else {
            let pstr = after.strip_prefix(':')?;
            let p: u16 = pstr.parse().ok()?;
            if p == 0 {
                return None;
            }
            p
        };
        return Some(EndpointAddr {
            host: host.to_string(),
            port,
        });
    }

    if let Some(first_colon) = s.find(':') {
        // A second colon means a bare IPv6 address, no port.
        if s[first_colon + 1..].contains(':') {
            return Some(EndpointAddr {
                host: s.to_string(),
                port: MGMT_PORT,
            });
        }
        let host = &s[..first_colon];
        if host.is_empty() {
            return None;
        }
        let p: u16 = s[first_colon + 1..].parse().ok()?;
        if p == 0 {
            return None;
        }
        return Some(EndpointAddr {
            host: host.to_string(),
            port: p,
        });
    }

    Some(EndpointAddr {
        host: s.to_string(),
        port: MGMT_PORT,
    })
}

pub fn load(path: &Path) -> Result<Seed> {
    let raw_bytes =
        fs::read(path).with_context(|| format!("seed {} missing or unreadable", path.display()))?;
    let raw: RawSeed = serde_json::from_slice(&raw_bytes)
        .with_context(|| format!("seed {} is not valid JSON", path.display()))?;

    let (Some(site_id), Some(raw_statics), Some(raw_verify)) =
        (raw.site_id, raw.head_statics, raw.head_verify)
    else {
        bail!("seed lacks site_id, head_statics or head_verify");
    };

    let site8 = site_id8(&site_id);

    let head_verify = decode_hex_32(&raw_verify)
        .ok_or_else(|| anyhow::anyhow!("head_verify is not 32 hex bytes"))?;

    let mut pins = Vec::new();
    for item in raw_statics {
        let Some(hex_str) = item.as_str() else {
            continue;
        };
        if pins.len() >= MAX_PINS {
            eprintln!("headwire: warning: more than {MAX_PINS} head_statics; ignoring the rest");
            break;
        }
        let pin = decode_hex_32(hex_str)
            .ok_or_else(|| anyhow::anyhow!("head_statics[{}] is not 32 hex bytes", pins.len()))?;
        pins.push(pin);
    }

    if pins.is_empty() {
        bail!("seed pins no HEAD statics; refusing to trust on first use");
    }

    let mut endpoints = Vec::new();
    if let Some(raw_eps) = raw.head_endpoints {
        for item in raw_eps {
            let Some(ep_str) = item.as_str() else {
                continue;
            };
            match parse_endpoint(ep_str) {
                Some(ep) => endpoints.push(ep),
                None => {
                    eprintln!("headwire: warning: unparseable endpoint '{ep_str}' dropped");
                }
            }
        }
    }

    Ok(Seed {
        site_id,
        site8,
        head_verify,
        pins,
        endpoints,
        mgmt_vlan: raw.mgmt_vlan,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_endpoint_formats() {
        assert_eq!(
            parse_endpoint("10.0.0.1"),
            Some(EndpointAddr {
                host: "10.0.0.1".into(),
                port: 7788,
            })
        );
        assert_eq!(
            parse_endpoint("127.0.0.1:9999"),
            Some(EndpointAddr {
                host: "127.0.0.1".into(),
                port: 9999,
            })
        );
        assert_eq!(
            parse_endpoint("[fd00::1]:8888"),
            Some(EndpointAddr {
                host: "fd00::1".into(),
                port: 8888,
            })
        );
        assert_eq!(
            parse_endpoint("fd00::1"),
            Some(EndpointAddr {
                host: "fd00::1".into(),
                port: 7788,
            })
        );
        assert_eq!(parse_endpoint("127.0.0.1:0"), None);
        assert_eq!(parse_endpoint(""), None);
    }

    #[test]
    fn load_valid_and_invalid_seeds() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("bootstrap.json");
        let hex32 = "aa".repeat(32);
        fs::write(
            &p,
            format!(
                r#"{{
                    "site_id": "site-1",
                    "head_endpoints": ["127.0.0.1:7788", "[::1]:7799"],
                    "head_statics": ["{hex32}"],
                    "head_verify": "{hex32}",
                    "mgmt_vlan": 99
                }}"#
            ),
        )
        .unwrap();

        let seed = load(&p).unwrap();
        assert_eq!(seed.site_id, "site-1");
        assert_eq!(seed.pins.len(), 1);
        assert_eq!(seed.endpoints.len(), 2);
        assert_eq!(seed.mgmt_vlan, Some(99));

        let p2 = dir.path().join("no-pins.json");
        fs::write(
            &p2,
            format!(
                r#"{{
                    "site_id": "site-1",
                    "head_statics": [],
                    "head_verify": "{hex32}"
                }}"#
            ),
        )
        .unwrap();
        assert!(load(&p2).is_err());
    }
}
