//! §6.5 device side: browse `_headwire._tcp` through `umdns` over ubus and
//! return candidate endpoints matching `site_id8`.
//!
//! Everything here is a hint — a discovered endpoint is dialled like a seeded
//! one and authenticated by the same pins, so parsing is tolerant and failure
//! is quiet: a site with no `umdns` still dials its seed.

use std::path::Path;
use std::time::Duration;

use headwire_proto::ubus::UbusConn;
use serde_json::{Map, Value};

use super::seed::EndpointAddr;

const BROWSE_TIMEOUT: Duration = Duration::from_secs(3);

fn txt_site_matches(txt: &Value, site8: &[u8; 8]) -> bool {
    let want = format!("site={}", hex::encode(site8));
    match txt {
        Value::String(s) => s.contains(&want),
        Value::Array(arr) => arr.iter().any(|v| v.as_str() == Some(want.as_str())),
        _ => false,
    }
}

fn parse_browse_reply(reply: &Map<String, Value>, site8: &[u8; 8]) -> Vec<EndpointAddr> {
    let mut found = Vec::new();
    for (svc_name, svc_val) in reply {
        if !svc_name.starts_with("_headwire._tcp") {
            continue;
        }
        let Some(instances) = svc_val.as_object() else {
            continue;
        };
        for inst_val in instances.values() {
            let Some(inst) = inst_val.as_object() else {
                continue;
            };
            let port = inst
                .get("port")
                .and_then(|v| v.as_u64())
                .filter(|&p| p > 0 && p <= 65535);
            let site_ok = inst
                .get("txt")
                .map(|t| txt_site_matches(t, site8))
                .unwrap_or(false);
            let host = inst
                .get("ipv6")
                .and_then(|v| v.as_str())
                .or_else(|| inst.get("address").and_then(|v| v.as_str()));

            if let (true, Some(host), Some(port)) = (site_ok, host, port) {
                found.push(EndpointAddr {
                    host: host.to_string(),
                    port: port as u16,
                });
            }
        }
    }
    found
}

pub fn browse(ubus_path: &Path, site8: &[u8; 8]) -> Vec<EndpointAddr> {
    let Ok(mut conn) = UbusConn::connect(ubus_path) else {
        return Vec::new();
    };
    let _ = conn.set_read_timeout(Some(BROWSE_TIMEOUT));
    let _ = conn.set_write_timeout(Some(BROWSE_TIMEOUT));

    let mut args = Map::new();
    args.insert("array".to_string(), Value::Bool(true));

    match conn.call("umdns", "browse", args) {
        Ok(reply) => parse_browse_reply(&reply, site8),
        Err(_) => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_umdns_browse_and_filters_site() {
        let site8 = [0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef];
        let reply = json!({
            "_headwire._tcp": {
                "head-1": {
                    "ipv6": "fd00::10",
                    "port": 7788,
                    "txt": ["v=1", "site=0123456789abcdef"]
                },
                "head-2": {
                    "address": "10.0.0.2",
                    "port": 7789,
                    "txt": "site=0123456789abcdef"
                },
                "other-site": {
                    "address": "10.0.0.3",
                    "port": 7788,
                    "txt": ["site=0000000000000000"]
                }
            },
            "_http._tcp": {
                "web": {
                    "address": "10.0.0.4",
                    "port": 80,
                    "txt": ["site=0123456789abcdef"]
                }
            }
        })
        .as_object()
        .unwrap()
        .clone();

        let mut eps = parse_browse_reply(&reply, &site8);
        eps.sort_by(|a, b| a.host.cmp(&b.host));
        assert_eq!(
            eps,
            vec![
                EndpointAddr {
                    host: "10.0.0.2".into(),
                    port: 7789,
                },
                EndpointAddr {
                    host: "fd00::10".into(),
                    port: 7788,
                },
            ]
        );
    }
}
