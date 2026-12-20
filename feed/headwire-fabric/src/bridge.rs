//! Bridge membership and VLAN-filtering control for `br-fabric` (§5.1, §5.3, §5.10).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

use crate::config::write_atomic;

/// Bridge programming state of a single port on `br-fabric`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum PortBridgeState {
    /// Detached from `br-fabric` (raw `0x8899` socket only).
    Quarantined,
    /// Untrusted non-fabric port, untagged in `pvid`.
    Access { pvid: u16 },
    /// Authenticated but unknown peer: management VLAN only, isolated from
    /// other pending ports (§5.10).
    Pending { mgmt_vlan: u16, isolated: bool },
    /// Authorised wired peer: tagged in all site VLANs plus `mgmt_vlan`.
    Trunk { vlans: Vec<u16>, mgmt_vlan: u16 },
    /// Authorised wireless backhaul netdev (`bh-sta` or per-STA AP 4-addr netdev).
    WirelessTrunk {
        vlans: Vec<u16>,
        mgmt_vlan: u16,
        is_ap_sta: bool,
    },
}

/// Abstraction over kernel bridge programming (`LinuxBridgeControl` on device,
/// `RecordingBridgeControl` in host tests and `--sim-bus` mode).
pub trait BridgeControl {
    fn quarantine(&mut self, port: &str) -> Result<()>;
    fn set_access(&mut self, port: &str, pvid: u16) -> Result<()>;
    fn set_pending(&mut self, port: &str, mgmt_vlan: u16, isolated: bool) -> Result<()>;
    fn set_trunk(&mut self, port: &str, vlans: &[u16], mgmt_vlan: u16) -> Result<()>;
    fn set_wireless_trunk(
        &mut self,
        port: &str,
        vlans: &[u16],
        mgmt_vlan: u16,
        is_ap_sta: bool,
    ) -> Result<()>;
    fn state(&self) -> &BTreeMap<String, PortBridgeState>;
}

fn normalized_trunk_vlans(vlans: &[u16], mgmt_vlan: u16) -> Vec<u16> {
    let mut set = BTreeSet::new();
    for &v in vlans {
        if (1..=4094).contains(&v) {
            set.insert(v);
        }
    }
    if (1..=4094).contains(&mgmt_vlan) {
        set.insert(mgmt_vlan);
    }
    set.into_iter().collect()
}

/// Real Linux `ip` / `bridge` implementation for `br-fabric`.
pub struct LinuxBridgeControl {
    ip_bin: PathBuf,
    bridge_bin: PathBuf,
    bridge_name: String,
    states: BTreeMap<String, PortBridgeState>,
}

impl LinuxBridgeControl {
    pub fn new(ip_bin: PathBuf, bridge_bin: PathBuf, bridge_name: impl Into<String>) -> Self {
        Self {
            ip_bin,
            bridge_bin,
            bridge_name: bridge_name.into(),
            states: BTreeMap::new(),
        }
    }

    fn run_ok(bin: &Path, args: &[&str]) -> Result<()> {
        let out = Command::new(bin)
            .args(args)
            .output()
            .with_context(|| format!("exec {} {}", bin.display(), args.join(" ")))?;
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr);
            bail!(
                "{} {} failed ({}): {}",
                bin.display(),
                args.join(" "),
                out.status,
                stderr.trim()
            );
        }
        Ok(())
    }

    fn run_best_effort(bin: &Path, args: &[&str]) {
        let _ = Command::new(bin).args(args).output();
    }

    fn reattach_clean(&self, port: &str) -> Result<()> {
        // Detaching clears any stale VLANs, isolation, or neigh_suppress flags
        // from the port's previous role before programming the new one.
        Self::run_best_effort(&self.ip_bin, &["link", "set", "dev", port, "nomaster"]);
        Self::run_ok(
            &self.ip_bin,
            &["link", "set", "dev", port, "master", &self.bridge_name],
        )
    }

    fn apply_tagged_vlans(&self, port: &str, vids: &[u16]) -> Result<()> {
        if !vids.contains(&1) {
            Self::run_best_effort(&self.bridge_bin, &["vlan", "del", "dev", port, "vid", "1"]);
        }
        for &vid in vids {
            let v = vid.to_string();
            Self::run_ok(
                &self.bridge_bin,
                &["vlan", "add", "dev", port, "vid", &v, "tagged"],
            )?;
        }
        Ok(())
    }
}

impl BridgeControl for LinuxBridgeControl {
    fn quarantine(&mut self, port: &str) -> Result<()> {
        if self.states.get(port) == Some(&PortBridgeState::Quarantined) {
            return Ok(());
        }
        Self::run_best_effort(&self.ip_bin, &["link", "set", "dev", port, "nomaster"]);
        self.states
            .insert(port.to_string(), PortBridgeState::Quarantined);
        Ok(())
    }

    fn set_access(&mut self, port: &str, pvid: u16) -> Result<()> {
        let desired = PortBridgeState::Access { pvid };
        if self.states.get(port) == Some(&desired) {
            return Ok(());
        }
        self.reattach_clean(port)?;
        Self::run_ok(
            &self.bridge_bin,
            &["link", "set", "dev", port, "isolated", "off"],
        )?;
        if pvid != 1 {
            Self::run_best_effort(&self.bridge_bin, &["vlan", "del", "dev", port, "vid", "1"]);
        }
        let v = pvid.to_string();
        Self::run_ok(
            &self.bridge_bin,
            &["vlan", "add", "dev", port, "vid", &v, "pvid", "untagged"],
        )?;
        self.states.insert(port.to_string(), desired);
        Ok(())
    }

    fn set_pending(&mut self, port: &str, mgmt_vlan: u16, isolated: bool) -> Result<()> {
        let desired = PortBridgeState::Pending {
            mgmt_vlan,
            isolated,
        };
        if self.states.get(port) == Some(&desired) {
            return Ok(());
        }
        self.reattach_clean(port)?;
        let iso = if isolated { "on" } else { "off" };
        Self::run_ok(
            &self.bridge_bin,
            &["link", "set", "dev", port, "isolated", iso],
        )?;
        self.apply_tagged_vlans(port, &[mgmt_vlan])?;
        self.states.insert(port.to_string(), desired);
        Ok(())
    }

    fn set_trunk(&mut self, port: &str, vlans: &[u16], mgmt_vlan: u16) -> Result<()> {
        let vids = normalized_trunk_vlans(vlans, mgmt_vlan);
        let desired = PortBridgeState::Trunk {
            vlans: vids.clone(),
            mgmt_vlan,
        };
        if self.states.get(port) == Some(&desired) {
            return Ok(());
        }
        self.reattach_clean(port)?;
        Self::run_ok(
            &self.bridge_bin,
            &["link", "set", "dev", port, "isolated", "off"],
        )?;
        self.apply_tagged_vlans(port, &vids)?;
        self.states.insert(port.to_string(), desired);
        Ok(())
    }

    fn set_wireless_trunk(
        &mut self,
        port: &str,
        vlans: &[u16],
        mgmt_vlan: u16,
        is_ap_sta: bool,
    ) -> Result<()> {
        let vids = normalized_trunk_vlans(vlans, mgmt_vlan);
        let desired = PortBridgeState::WirelessTrunk {
            vlans: vids.clone(),
            mgmt_vlan,
            is_ap_sta,
        };
        if self.states.get(port) == Some(&desired) {
            return Ok(());
        }
        self.reattach_clean(port)?;
        Self::run_ok(
            &self.bridge_bin,
            &["link", "set", "dev", port, "isolated", "off"],
        )?;
        self.apply_tagged_vlans(port, &vids)?;
        // Unconditional on wireless backhaul ports (§5.1).
        Self::run_ok(
            &self.bridge_bin,
            &["link", "set", "dev", port, "neigh_suppress", "on"],
        )?;
        if is_ap_sta {
            Self::run_ok(
                &self.ip_bin,
                &[
                    "link",
                    "set",
                    "dev",
                    port,
                    "type",
                    "bridge_slave",
                    "multicast_to_unicast",
                    "on",
                ],
            )?;
        }
        self.states.insert(port.to_string(), desired);
        Ok(())
    }

    fn state(&self) -> &BTreeMap<String, PortBridgeState> {
        &self.states
    }
}

/// In-memory bridge recorder that optionally persists state atomically to JSON
/// (used in `--sim-bus` mode and unit tests).
pub struct RecordingBridgeControl {
    states: BTreeMap<String, PortBridgeState>,
    persist_path: Option<PathBuf>,
}

impl RecordingBridgeControl {
    pub fn new(persist_path: Option<PathBuf>) -> Self {
        Self {
            states: BTreeMap::new(),
            persist_path,
        }
    }

    fn persist(&self) -> Result<()> {
        if let Some(ref path) = self.persist_path {
            let mut bytes =
                serde_json::to_vec_pretty(&self.states).context("serialize bridge state")?;
            bytes.push(b'\n');
            write_atomic(path, &bytes, 0o644)?;
        }
        Ok(())
    }

    fn set_state(&mut self, port: &str, desired: PortBridgeState) -> Result<()> {
        if self.states.get(port) == Some(&desired) {
            return Ok(());
        }
        self.states.insert(port.to_string(), desired);
        self.persist()
    }
}

impl BridgeControl for RecordingBridgeControl {
    fn quarantine(&mut self, port: &str) -> Result<()> {
        self.set_state(port, PortBridgeState::Quarantined)
    }

    fn set_access(&mut self, port: &str, pvid: u16) -> Result<()> {
        self.set_state(port, PortBridgeState::Access { pvid })
    }

    fn set_pending(&mut self, port: &str, mgmt_vlan: u16, isolated: bool) -> Result<()> {
        self.set_state(
            port,
            PortBridgeState::Pending {
                mgmt_vlan,
                isolated,
            },
        )
    }

    fn set_trunk(&mut self, port: &str, vlans: &[u16], mgmt_vlan: u16) -> Result<()> {
        let vids = normalized_trunk_vlans(vlans, mgmt_vlan);
        self.set_state(
            port,
            PortBridgeState::Trunk {
                vlans: vids,
                mgmt_vlan,
            },
        )
    }

    fn set_wireless_trunk(
        &mut self,
        port: &str,
        vlans: &[u16],
        mgmt_vlan: u16,
        is_ap_sta: bool,
    ) -> Result<()> {
        let vids = normalized_trunk_vlans(vlans, mgmt_vlan);
        self.set_state(
            port,
            PortBridgeState::WirelessTrunk {
                vlans: vids,
                mgmt_vlan,
                is_ap_sta,
            },
        )
    }

    fn state(&self) -> &BTreeMap<String, PortBridgeState> {
        &self.states
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn recording_bridge_persists_states_atomically() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bridge.json");
        let mut br = RecordingBridgeControl::new(Some(path.clone()));

        br.quarantine("lan1").unwrap();
        br.set_access("lan2", 20).unwrap();
        br.set_pending("lan3", 99, true).unwrap();
        br.set_trunk("lan4", &[20, 10], 99).unwrap();
        br.set_wireless_trunk("bh-sta", &[10], 99, true).unwrap();

        let raw = fs::read_to_string(&path).unwrap();
        let decoded: BTreeMap<String, PortBridgeState> = serde_json::from_str(&raw).unwrap();
        assert_eq!(decoded.get("lan1"), Some(&PortBridgeState::Quarantined));
        assert_eq!(
            decoded.get("lan2"),
            Some(&PortBridgeState::Access { pvid: 20 })
        );
        assert_eq!(
            decoded.get("lan3"),
            Some(&PortBridgeState::Pending {
                mgmt_vlan: 99,
                isolated: true
            })
        );
        assert_eq!(
            decoded.get("lan4"),
            Some(&PortBridgeState::Trunk {
                vlans: vec![10, 20, 99],
                mgmt_vlan: 99
            })
        );
        assert_eq!(
            decoded.get("bh-sta"),
            Some(&PortBridgeState::WirelessTrunk {
                vlans: vec![10, 99],
                mgmt_vlan: 99,
                is_ap_sta: true
            })
        );
    }

    #[test]
    fn linux_bridge_invokes_expected_ip_and_bridge_commands() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("cmds.log");
        let fake_ip = dir.path().join("ip");
        let fake_bridge = dir.path().join("bridge");

        let make_shim = |p: &Path, name: &str| {
            let body = format!(
                "#!/bin/sh\nprintf '%s %s\\n' '{name}' \"$*\" >> '{}'\nexit 0\n",
                log.display()
            );
            fs::write(p, body).unwrap();
            fs::set_permissions(p, fs::Permissions::from_mode(0o755)).unwrap();
        };
        make_shim(&fake_ip, "ip");
        make_shim(&fake_bridge, "bridge");

        let mut br = LinuxBridgeControl::new(fake_ip, fake_bridge, "br-fabric");
        br.set_pending("lan1", 99, true).unwrap();
        br.set_wireless_trunk("wl0-sta1", &[10], 99, true).unwrap();
        br.quarantine("lan1").unwrap();

        let recorded = fs::read_to_string(&log).unwrap();
        assert!(recorded.contains("bridge link set dev lan1 isolated on"));
        assert!(recorded.contains("bridge vlan add dev lan1 vid 99 tagged"));
        assert!(recorded.contains("bridge link set dev wl0-sta1 neigh_suppress on"));
        assert!(
            recorded.contains("ip link set dev wl0-sta1 type bridge_slave multicast_to_unicast on")
        );
        assert!(recorded.contains("ip link set dev lan1 nomaster"));
    }
}
