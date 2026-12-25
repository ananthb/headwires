//! Management-plane DNS-SD service advertisement and browsing (design §6.5).
//!
//! Discovery is a hint, never trust: it produces candidate endpoints, and the
//! pinned Noise statics (§6.1) decide which of them are real. A forged
//! advertisement points a dialler at a socket that fails its handshake, and
//! nothing more. WIREs advertise nothing — the HEAD side announces, the
//! device side only resolves.

use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use mdns_sd::{ServiceDaemon, ServiceEvent, ServiceInfo};

/// DNS-SD service type every HEAD advertises on the management VLAN (§6.5).
pub const SERVICE: &str = "_headwire._tcp";

/// Full mDNS service type including the `.local.` domain required by `mdns-sd`.
const SERVICE_LOCAL: &str = "_headwire._tcp.local.";

/// Carries the §6.5 TXT record fields. Both are discriminators in the §5.2
/// sense — routing hints for co-located sites, not authentication.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Txt {
    pub site: [u8; 8],
    pub head_id: [u8; 6],
}

impl Txt {
    pub fn records(&self) -> Vec<String> {
        vec![
            format!("site={}", hex::encode(self.site)),
            format!("id={}", hex::encode(self.head_id)),
        ]
    }
}

/// Reads the §6.5 fields from a discovered TXT record set. Unknown keys are
/// ignored — additions must not break old resolvers.
pub fn parse_txt(records: &[String]) -> Result<Txt> {
    let mut site = [0u8; 8];
    let mut head_id = [0u8; 6];
    let mut have_site = false;
    let mut have_id = false;

    for r in records {
        let Some((k, v)) = r.split_once('=') else {
            continue;
        };
        match k {
            "site" => {
                let raw = hex::decode(v)
                    .map_err(|_| anyhow::anyhow!("site record {v:?} is not 8 hex bytes"))?;
                if raw.len() != 8 {
                    bail!("site record {v:?} is not 8 hex bytes");
                }
                site.copy_from_slice(&raw);
                have_site = true;
            }
            "id" => {
                let raw = hex::decode(v)
                    .map_err(|_| anyhow::anyhow!("id record {v:?} is not 6 hex bytes"))?;
                if raw.len() != 6 {
                    bail!("id record {v:?} is not 6 hex bytes");
                }
                head_id.copy_from_slice(&raw);
                have_id = true;
            }
            _ => {}
        }
    }

    if !have_site || !have_id {
        bail!("advertisement lacks site or id");
    }

    Ok(Txt { site, head_id })
}

/// One discovered HEAD: candidate endpoints to dial and the discriminator to
/// pre-filter on. Nothing here is authenticated; the Noise handshake against
/// pinned statics is what decides (§6.5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub head_id: [u8; 6],
    /// `host:port` endpoints, IPv6 preferred first (§5.12).
    pub endpoints: Vec<String>,
}

/// The HEAD's DNS-SD advertisement (§6.5): one service instance named by
/// `head_id` on the management port.
pub struct Announcer {
    daemon: Option<ServiceDaemon>,
    fullname: Option<String>,
}

impl Announcer {
    /// Unregisters the service and shuts down the mDNS daemon cleanly.
    pub fn close(&mut self) {
        if let Some(daemon) = self.daemon.take() {
            if let Some(fullname) = self.fullname.take() {
                if let Ok(rx) = daemon.unregister(&fullname) {
                    let _ = rx.recv_timeout(Duration::from_millis(500));
                }
            }
            let _ = daemon.shutdown();
        }
    }
}

impl Drop for Announcer {
    fn drop(&mut self) {
        self.close();
    }
}

/// Registers the `_headwire._tcp` mDNS service. `site_id` is the seed's string
/// form; `head_id` is this HEAD's 6-byte identity.
pub fn announce(instance_port: u16, site_id: &str, head_id: [u8; 6]) -> Result<Announcer> {
    let txt = Txt {
        site: crate::registry::site_id8(site_id),
        head_id,
    };

    let daemon = ServiceDaemon::new().context("mdns daemon")?;
    let instance = hex::encode(head_id);
    let host_name = format!("{instance}.local.");
    let site_hex = hex::encode(txt.site);
    let id_hex = hex::encode(txt.head_id);
    let properties = [("site", site_hex.as_str()), ("id", id_hex.as_str())];

    let service_info = ServiceInfo::new(
        SERVICE_LOCAL,
        &instance,
        &host_name,
        "",
        instance_port,
        &properties[..],
    )
    .context("mdns service info")?
    .enable_addr_auto();

    let fullname = service_info.get_fullname().to_string();
    daemon.register(service_info).context("mdns register")?;

    Ok(Announcer {
        daemon: Some(daemon),
        fullname: Some(fullname),
    })
}

/// Looks for HEADs of the given site until `timeout` expires.
///
/// The site filter discards co-located foreign sites the same way §5.2's
/// `site_id` does — advertisements that do not parse are skipped, not fatal,
/// because the mDNS namespace is shared with whatever else lives on the
/// network.
pub async fn browse(site_id: &str, timeout: Duration) -> Result<Vec<Candidate>> {
    let site = crate::registry::site_id8(site_id);

    tokio::task::spawn_blocking(move || browse_blocking(site, timeout))
        .await
        .context("mdns browse task panicked")?
}

fn browse_blocking(site: [u8; 8], timeout: Duration) -> Result<Vec<Candidate>> {
    let daemon = ServiceDaemon::new().context("mdns resolver")?;
    let receiver = daemon.browse(SERVICE_LOCAL).context("mdns browse")?;

    let deadline = Instant::now() + timeout;
    let mut out = Vec::new();

    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        match receiver.recv_timeout(remaining) {
            Ok(ServiceEvent::ServiceResolved(info)) => {
                let records: Vec<String> = info
                    .get_properties()
                    .iter()
                    .map(|p| p.to_string())
                    .collect();
                let Ok(txt) = parse_txt(&records) else {
                    continue;
                };
                if txt.site != site {
                    continue;
                }

                let port = info.get_port();
                let mut v6 = Vec::new();
                let mut v4 = Vec::new();
                for addr in info.get_addresses() {
                    let ip: IpAddr = addr.to_ip_addr();
                    match ip {
                        IpAddr::V6(_) => v6.push(SocketAddr::new(ip, port).to_string()),
                        IpAddr::V4(_) => v4.push(SocketAddr::new(ip, port).to_string()),
                    }
                }
                let mut endpoints = v6;
                endpoints.extend(v4);

                if !endpoints.is_empty() {
                    out.push(Candidate {
                        head_id: txt.head_id,
                        endpoints,
                    });
                }
            }
            Ok(_) => {}
            Err(_) => break,
        }
    }

    let _ = daemon.stop_browse(SERVICE_LOCAL);
    let _ = daemon.shutdown();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn txt_round_trip() {
        let txt = Txt {
            site: [0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88],
            head_id: [0xa1, 0xb2, 0xc3, 0xd4, 0xe5, 0xf6],
        };

        let got = parse_txt(&txt.records()).expect("parse_txt failed");
        assert_eq!(got, txt);

        // Unknown keys are ignored — additions must not break old resolvers.
        let mut extended = txt.records();
        extended.push("future=thing".to_string());
        extended.push("malformed".to_string());
        let got = parse_txt(&extended).expect("unknown keys broke parsing");
        assert_eq!(got, txt);
    }

    #[test]
    fn txt_refusals() {
        let cases: &[&[&str]] = &[
            &[],
            &["site=a1b2c3d4e5f6a1b2"],        // id missing
            &["id=a1b2c3d4e5f6"],              // site missing
            &["site=zz", "id=a1b2c3d4e5f6"],   // not hex
            &["site=a1b2", "id=a1b2c3d4e5f6"], // wrong length
        ];
        for records in cases {
            let owned: Vec<String> = records.iter().map(|s| (*s).to_string()).collect();
            assert!(parse_txt(&owned).is_err(), "accepted {records:?}");
        }
    }
}
