# Phase 8 Failure-Injection Harness (`test/harness`)

Automated runner for all 18 failure-injection scenarios from
[`doc/design.md` §10](../../doc/design.md#10-test-strategy) plus 4 security
regression scenarios.

## Drivers

- **`--driver sim`** (default): Runs in CI with zero hardware required. Builds
  the workspace test binaries once and executes all 22 scenarios against real
  compiled code, recording per-scenario timings and `metrics.json`.
- **`--driver rig`**: Delegates to [`rig.sh`](rig.sh) against the minimum
  viable hardware bench (four WIREs, a smart PDU, and a managed switch whose
  ports can be administratively toggled).

## Usage

```sh
# List all scenarios
sh test/harness/run.sh --list

# Run the full §10 + security suite in simulation mode
sh test/harness/run.sh --driver sim --metrics /tmp/hw-harness-metrics.json

# Run a single scenario
sh test/harness/run.sh --driver sim --scenario forged-announce-denied

# Run against a physical 4-WIRE hardware rig
HW_RIG_PDU_CMD='my-pdu "$HW_RIG_ACTION" "$HW_RIG_TARGET"' \
HW_RIG_SWITCH_CMD='my-switch "$HW_RIG_ACTION" "$HW_RIG_PORT"' \
HW_RIG_HEAD_URL='http://192.0.2.10:8080' \
sh test/harness/run.sh --driver rig --metrics /tmp/rig-metrics.json
```

### Hardware-rig environment variables

| Variable | Required | Purpose |
| --- | --- | --- |
| `HW_RIG_PDU_CMD` | yes | Shell command invoked with `HW_RIG_ACTION=off\|on\|cycle` and `HW_RIG_TARGET=<wire>` |
| `HW_RIG_SWITCH_CMD` | yes | Shell command invoked with `HW_RIG_ACTION=down\|up` and `HW_RIG_PORT=<port>` |
| `HW_RIG_HEAD_URL` | yes | Live HEAD HTTP API base URL |
| `HW_RIG_WIRED_WIRE` | no | Wired WIRE name for cable-pull failover (default `wire-b`) |
| `HW_RIG_PARENT_WIRE` | no | Parent WIRE name for power-cut test (default `wire-a`) |
| `HW_RIG_GW_WIRE` | no | Primary gateway WIRE name for gateway failover (default `wire-gw`) |
| `HW_RIG_WIRED_PORT` | no | Managed switch port for `HW_RIG_WIRED_WIRE` (default `port2`) |
| `HW_RIG_PEER_PORT_A` | no | First peer port for simultaneous cable pull (default `port3`) |
| `HW_RIG_PEER_PORT_B` | no | Second peer port for simultaneous cable pull (default `port4`) |
| `HW_RIG_UNENROLLED_PORT` | no | Switch port attached to an unenrolled device (default `port5`) |

## Scenarios (22)

### §10 Failure-injection scenarios (18)

| # | Scenario | Verification |
| --- | --- | --- |
| 1 | `cable-pull-failover` | Wired cable pull triggers wireless failover and hot standby failback (`wired_to_wireless_failover_ms`) |
| 2 | `parent-power-cut` | Parent loss triggers immediate fallback to standby parent (`parent_loss_recovery_ms`) |
| 3 | `simultaneous-cable-pull-claim` | Simultaneous cable pull claim protocol picks exactly one bridger |
| 4 | `corrupt-config-rollback` | `test/scenarios/sever-management` fixture + confirm-timeout watchdog rollback |
| 5 | `reboot-loop-recovery` | `test/scenarios/reboot-loop` fixture + persistent boot-counter recovery |
| 6 | `unenrolled-trunk-quarantine` | Unenrolled peer on trunk lands isolated on mgmt VLAN only (strict: quarantined) |
| 7 | `forged-announce-denied` | Forged announcement with valid `site_id` and unenrolled key is denied trunk |
| 8 | `announce-flood-rate-limit` | Flood on quarantined port is rate-limited with bounded negative/DHCP caches |
| 9 | `carrier-preserving-tap-heartbeat` | Silent tap without carrier drop quarantines after 3 missed heartbeats |
| 10 | `offline-head-revocation-gossip` | `wires.signed` gossip over Noise un-bridges revoked WIRE with HEAD stopped |
| 11 | `unapproved-valid-connector` | Valid DPP connector associates; unapproved peer gets mgmt VLAN only |
| 12 | `wrong-configurator-connector` | Connector signed by a different configurator is refused |
| 13 | `add-wire-no-ap-disruption` | Adding a WIRE leaves existing backhaul AP config byte-identical (O(1) DPP) |
| 14 | `handshake-replay-prologue` | Replayed handshake on a different port fails prologue binding |
| 15 | `rolling-upgrade-wave-order` | Deepest-first wire waves and followers-before-leader HEAD waves (`upgrade_wave_duration_ms`) |
| 16 | `gateway-power-cut-failover` | Gateway loss with second WAN WIRE triggers exactly one promotion |
| 17 | `dual-wan-simultaneous-boot` | Two WAN WIREs booted simultaneously converge to a single `serving_dhcp` |
| 18 | `split-brain-dhcp-guard` | Non-root `serving_dhcp` triggers rogue-DHCP guard alert |

### Security regression scenarios (4)

| # | Scenario | Verification |
| --- | --- | --- |
| 19 | `sec-raft-rpc-auth` | Unauthenticated/wrong-key/expired Raft RPCs rejected and duplicate `InitClusterKeys` blocked |
| 20 | `sec-fabric-l2-dos` | Malformed step-1, corrupt ciphertext, cross-port neg-cache poisoning, and floods resisted |
| 21 | `sec-uci-injection` | Newline/control-char UCI injection and invalid radio names rejected |
| 22 | `sec-upgrade-path-safety` | Flag injection (`-n`), `..` traversal, and symlink upgrade targets rejected |

## `metrics.json` Schema

```json
{
  "driver": "sim",
  "commit": "<git rev-parse --short HEAD>",
  "passed": 22,
  "failed": 0,
  "tracked_metrics": {
    "wired_to_wireless_failover_ms": 0,
    "parent_loss_recovery_ms": 0,
    "rstp_tc_count": 0,
    "upgrade_wave_duration_ms": 0
  },
  "scenarios": [
    { "name": "cable-pull-failover", "status": "pass", "duration_ms": 0 }
  ]
}
```
