# AGENTS.md — Headwires

Read `doc/design.md` before writing code. It is the spec; this file is the
working agreement for agents working in this repo. Where they disagree,
`doc/design.md` wins — flag the discrepancy rather than silently reconciling.

## What this is

An opinionated OpenWrt distribution. One **HEAD** (controller — external
hardware or a capable WIRE, singly or clustered) manages many **WIREs**
(managed units). Images are built by upstream **ASU** — hosted, ours, or
self-hosted; there is no builder code in this repo and none should appear (§3).
The fabric forms itself over wired trunks and a 4-address wireless backhaul
tree. There is no on-device UI and no per-device configuration. IPv6-native:
infrastructure addressing is derived ULA (§5.12), management addresses embed
`wire_id`, and IPv4 is a client compatibility layer — never add an
infrastructure dependency on IPv4.

The end result must be approachable by a complete beginner: meaningful
decisions are made convincingly in the design, not deferred to the operator
(§1). If a change surfaces a choice a beginner cannot answer, the choice is
wrong, not the beginner. Power-user features are welcome and held to the same
bar — hard to misuse, never a prerequisite for the simple path. The escape
hatch for people who want more is the code itself, not a config option.

Caps are a prose convention only. Identifiers, paths and package names stay
lowercase: `wire_id`, `wires.signed`, `head_endpoint`, `/etc/headwire/`,
`headwire`, `headwires-feed`.

**"WIRE" always means a unit, never a cable.** Physical links are written "wired
link", "wired uplink", "wired trunk". This matters in code comments and log
strings as much as in prose.

## Repo layout

**This is a monorepo (§3).** Everything lives here, builds here, deploys from
here. No sibling repos, nothing versioned independently. A change spanning the
WIRE and the HEAD is one commit — if you find yourself wanting a compatibility
shim between two things in this tree, you have misread the layout.

```
headwires/
  Cargo.toml                Rust workspace (`proto`, `head`, `feed/headwire`, `feed/headwire-fabric`, `feed/headwire-wifi`)
  doc/design.md             the spec, section-numbered; cite §N in commits
  flake.nix                 dev shells (`nix develop .#head` / `.#device`) and OpenWrt SDK (`nix run .#sdk`)
  proto/                    Rust — shared `headwire-proto` crate (identity, Noise, P-384 Sigstore cosign, P-384/ES384 DPP & beacon IE codec, signed peer lists, fabric framing, pure-Rust ubus wire codec/client/provider)
  feed/                     OpenWrt package feed — the on-device half
    head/                   OpenWrt package for co-hosted HEAD controller on capable WIREs
    headwire/               Rust + sh — unified daemon: commit-confirm watchdog (`headwire.safety`), cosign-verified chunked `sysupgrade` verifier/trigger (`headwire.upgrade`), hardware discovery, DPP connector install & telemetry (`headwire.device`), Tailscale status (`headwire.tailscale`), Wi-Fi scan/survey (`headwire.wifi`), Noise transport & ubus relay
    headwire-fabric/        Rust + sh — on-device fabric daemon (`headwire.fabric`): quarantine-before-bridging, `0x8899` announcements & Noise_XX link auth, `wires.signed` gossip, multi-WIRE root election, uplink claim protocol, hot-standby `bh-sta` & per-STA 4-addr netdev lifecycle, promote/demote/degrade hooks
    headwire-wifi/          Rust — on-device wireless backhaul daemon (`headwire.backhaul`): `hostapd`/`wpa_supplicant` runtime glue (`bh-ap`, hot-standby `bh-sta`), 68-byte beacon vendor IE, deterministic loop-free parent selection, `deny_mac_file`, OTA DPP relay
    headwire-base/          meta-package, uci-defaults, sysupgrade.conf
  head/                     Rust + Elm — the controller and embedded local web UI
    frontend/               Elm 0.19.2 SPA (`src/Main.elm`, compiled via `scripts/build-frontend.sh` into `src/http/app.js`)
    scripts/                `build-frontend.sh` (compiles the embedded Elm web app)
    src/bin/                `head` CLI/daemon and `interop` test binary
    src/{asu,controller,discovery,gateway,hcl,http,intent,raft,registry,render,rf,telemetry,ubus,upgrade}
  site/                     Elm + static assets — project site and documentation
  test/
    auto-ha/                zero-touch self-assimilating HA E2E suite (3 co-hosted HEAD+WIRE routers, zero `/api/cluster/*` calls)
    bench/                  manual hardware bench drivers (`hw-bench`, `verify-dpp-4addr.sh`)
    cluster/                full Phase 7 HEAD clustering E2E suite (3-node Raft cluster ↔ `ubusd` ↔ unified `headwire`)
    cluster-upgrade/        cluster rolling upgrade E2E suite (3 co-hosted HEAD+WIRE routers, follower 503 refusal, serial follower waves, graceful leader step-down)
    fabric/                 full Phase 3 wired fabric E2E suite (`head serve` ↔ `headwire` ↔ two `headwire-fabric` daemons on `--sim-bus`)
    harness/                Phase 8 §10 automated failure-injection & security regression harness (`run.sh --driver sim|rig`, `rig.sh`, `metrics.json`)
    interop/                Noise + agent relay + ubus host integration suite
    phase6/                 full Phase 6 cosign-verified depth-ordered upgrade & telemetry E2E suite (3-level chain `gw` → `mid` → `leaf`)
    rf/                     full Phase 5 RF planner, 802.11r/k/v roaming, and `usteer` E2E suite
    safety/                 watchdog + bootcount + cosign upgrade check + 90 s rollback host suite
    serve/                  full Phase 2 E2E suite (`head serve` ↔ unified `headwire` ↔ `ubusd`)
    wifi/                   full Phase 4 wireless backhaul E2E suite (`head serve` ↔ three `headwire`/`headwire-fabric`/`headwire-wifi` stacks on `--sim-bus` + `--sim-air`)
    scenarios/              failure injection fixtures, see design §10
  deploy/                   OpenWrt feed build & release automation
```

The entire monorepo (`proto/`, `head/`, `feed/`) is **pure Rust**
(`headwire-proto`, `head`, `headwire`, `headwire-fabric`, `headwire-wifi`). The on-device daemons
communicate with OpenWrt `ubusd` directly over `/var/run/ubus/ubus.sock`
with zero C FFI, and are built as stripped static musl binaries
(`--profile release-device`) targeting Tier-2 musl architectures
(`aarch64`/`armv7`/`x86_64`). Binary size remains a live constraint (§2).

The HEAD is Rust, single static binary, embedded local HTTP UI/API (`head/src/http/`),
SQLite in WAL mode (via `rusqlite`). It may run on external hardware or co-hosted
on a capable WIRE, alone or as a Raft cluster (§7.3, §7.4). Its ASU client sends
only the stateless subset of the build API (§3): release, target, profile, packages.
No `defaults`, no site input, no device input — and no builder implementation here,
ever; that is upstream ASU's job.

## Build & test commands

| Check | Command |
|---|---|
| All unit tests | `cargo test --workspace` |
| Device release binaries | `cargo build --profile release-device -p headwire --bin headwire -p headwire-fabric --bin headwire-fabric -p headwire-wifi --bin headwire-wifi` |
| Watchdog & rollback suite | `nix develop .#device --command sh test/safety/run.sh` |
| Noise & ubus relay suite | `nix develop --command sh test/interop/run.sh` |
| Full Phase 2 E2E suite | `nix develop --command sh test/serve/run.sh` |
| Full Phase 3 fabric E2E suite | `nix develop --command sh test/fabric/run.sh` |
| Full Phase 4 wifi backhaul E2E suite | `nix develop --command sh test/wifi/run.sh` |
| Full Phase 5 RF & roaming E2E suite | `nix develop --command sh test/rf/run.sh` |
| Full Phase 6 upgrades & telemetry E2E suite | `nix develop --command sh test/phase6/run.sh` |
| Full Phase 7 HEAD clustering E2E suite | `nix develop --command sh test/cluster/run.sh` |
| Zero-touch auto-HA clustering E2E suite | `nix develop --command sh test/auto-ha/run.sh` |
| Cluster rolling upgrade E2E suite | `nix develop --command sh test/cluster-upgrade/run.sh` |
| Phase 8 §10 failure-injection harness | `sh test/harness/run.sh --driver sim` |
| OpenWrt `.apk` packaging | `nix run .#sdk -- feed/sdk-build.sh` |
| HEAD embedded web app | `./head/scripts/build-frontend.sh` |
| Shell lint | `shellcheck test/safety/run.sh test/interop/run.sh test/serve/run.sh test/fabric/run.sh test/wifi/run.sh test/rf/run.sh test/phase6/run.sh test/cluster/run.sh test/auto-ha/run.sh test/cluster-upgrade/run.sh test/harness/run.sh test/harness/rig.sh test/bench/verify-dpp-4addr.sh feed/sdk-build.sh deploy/feed/build-feed.sh site/scripts/build-frontend.sh head/scripts/build-frontend.sh feed/head/files/headwire-head.init feed/headwire/files/headwire-apply feed/headwire-fabric/files/headwire-promote feed/headwire-fabric/files/headwire-demote feed/headwire-fabric/files/headwire-degrade` |

## Hard invariants

These are the things that are easy to break while making something else work.
If a change would violate one, stop and raise it rather than working around it.

1. **The fabric must form with the HEAD unreachable.** Port roles, uplink
   election, the claim protocol, parent selection and link authentication are all
   local. Nothing in that path may block on, or degrade without, the HEAD. The
   management transport runs *over* the fabric — a circular dependency here is
   fatal, not merely inconvenient.

2. **The watchdog never trusts transport state.** Inside the unified `headwire`
   daemon, the safety loop runs `boot_sequence()` before any network or agent
   activity and accepts only a one-way `confirm` over ubus — never reading
   agent session state. If `headwire` crashes inside a confirm window, `procd`
   respawns it, it sees `/var/run/headwire.pending` on startup, and rolls back
   to `lastgood` immediately. A config that severs the transport must still
   roll back.

3. **Never bridge a port before authentication.** Quarantine → announcement seen
   → Noise handshake → *then* bridge membership. An announcement is an
   unauthenticated hint (§5.2). Unknown peer means mgmt VLAN only, never a trunk.

4. **The HEAD renders config; the WIRE applies it wholesale.** No merging, no
   diffing, no device-side templating. If you find yourself writing a merge
   algorithm, the design has been misread.

5. **No tunables.** If two behaviours are both defensible, pick one and write
   down why in the design doc. Adding a UCI option to defer a decision is the
   failure mode this project exists to avoid.

6. **No shared secrets.** Every credential is per-WIRE. If a design question
   seems to need something two WIREs both know, it is wrong — check §5.10.

7. **Roles others depend on are gated, membership is not.** Any device may join.
   `gateway_eligible` and `parent_eligible` (§2.2) gate election into roles.
   Never gate on resources anywhere else.

8. **Images are stateless and private keys are generated on the device.** The
   builder is a pure function of `(release, target, profile, package_set)` — no
   site input, no device input, no `defaults` fragment (§3). Both private keys a
   WIRE holds, its Noise static *and* its DPP network access key, are generated
   at first boot and never leave; only public keys go up for signature. If a
   change would put device state into a build request, it is reintroducing the
   per-WIRE image this design deliberately removed.

## Conventions

- Commits reference the spec section: `fabric: quarantine before bridging (§5.3)`.
- When implementation reveals the design is wrong, **update `doc/design.md` in
  the same commit**. The doc states the current design only — no "an earlier
  revision did X", no decision log, no strikethroughs. History and reversals
  live in git; write commit messages good enough to carry them.
- Timers, intervals and thresholds come from the spec. Do not invent them; if one
  is missing, flag it.
- Log strings and metric names use the spec's vocabulary exactly.

## Do not guess

`doc/design.md` §12 lists assumptions that are unverified on real hardware —
DPP with 4-addr on a hidden BSS, procd `oom_score_adj` support, WED coverage,
hot-standby session survival. Several later sections depend on these.

If code needs one of these answered, say so and stop. Do not implement around an
assumption and leave it unmarked.

## Current status

- **Workspace (`proto/`, `head/`, `feed/headwire`, `feed/headwire-fabric`, `feed/headwire-wifi`):**
  Pure Rust, zero warnings, `cargo test --workspace` green.
  `headwire-proto` is the single source of truth for device/site IDs (`wire_id`,
  `site_id8`, `fingerprint`), `Noise_XX_25519_ChaChaPoly_BLAKE2s` over `snow`,
  NIST P-384 / `ES384` DPP connectors and 68-byte beacon vendor IEs (`dpp`),
  Ed25519-signed peer/HEAD lists (`wires.signed`, `heads.signed`), `0x8899`
  fabric announcements and Noise link framing (`fabric`), and the pure-Rust
  OpenWrt `ubus` codec, sync client, and object provider.
- **Phase 0 (Feed & ASU):** `headwire-base` and `feed/head` complete,
  `head/src/asu` and `head/src/hcl` working; `head build` builds and
  SHA-256-verifies GL-MT3000 images via public ASU; `deploy/feed/build-feed.sh`
  and `site/` publish the feed and project site.
- **Phase 1 & 2 (`headwire` + `head`):**
  - Unified `headwire` binary combining `headwire.safety` (atomic symlink store,
    90 s commit-confirm, persistent boot counter + 300 s `CLOCK_BOOTTIME` clear,
    `HW_PENDING` crash-in-window rollback, inline `tarball_b64` apply, runtime
    `HW_PREFIX`), `headwire.upgrade` (`sysupgrade` SHA-256 + `fwtool` `FWx0`
    verification and trigger), `headwire.device` (hardware discovery),
    `headwire.tailscale`, `headwire.wifi` (scan), and the Noise XX management
    transport + `ubusd` relay.
  - Controller (`head`): DNS-SD `_headwire._tcp` discovery, SQLite WAL key
    registry (`wires.signed` / `heads.signed`), SQLite WAL intent store,
    deterministic UCI renderer (including multi-uplink WAN `ethernet`/`pppoe`/
    `wifi_sta`/`cellular`, captive-portal toggle, encrypted DNS, opt-in
    Tailscale L3 mesh, and deterministic `br-fabric` RSTP bridge priorities),
    co-hosted local HTTP UI/API (`head/src/http/`), and `head serve` reconciler
    (`apply` → `confirm`).
  Verified by `test/safety/run.sh`, `test/interop/run.sh`, and `test/serve/run.sh`.
- **Phase 3 (Wired Fabric — `headwire-fabric` + HEAD fabric control):**
  - `headwire-fabric` daemon implementing quarantine-before-bridging on
    `br-fabric`, raw `0x8899` (`01:80:c2:00:00:0e`) `"HWFA"` announcements and
    `"HWNL"` Noise_XX link authentication with canonical prologue binding,
    `open`/`strict` adoption (`isolated on` pending ports, `arm_port`),
    heartbeat liveness and hourly rekey, chunked `wires.signed` gossip over
    established Noise sessions, multi-WIRE root election with `headwire-promote`/
    `headwire-demote`/`headwire-degrade` hooks and rogue-DHCP alerts, and ubus
    object `headwire.fabric`.
  - HEAD controller integration: `wires.signed` push on connect/approve/revoke,
    `headwire.fabric` ubus subscriptions (`pending_wire`, `alert`), and HTTP API
    routes (`GET /api/fabric`, `POST /api/wires/approve`,
    `POST /api/wires/revoke`, `POST /api/fabric/arm-port`).
  Verified by `test/fabric/run.sh`.
- **Phase 4 (Wireless Backhaul — `headwire-wifi` + P-384/ES384 DPP):**
  - `proto/src/dpp.rs` providing NIST P-384 (`secp384r1`) keypairs, non-expiring
    `ES384` compact JWS connectors (`typ = "dppCon"`, `hostap`-compatible
    `kid = base64url(SHA-256(0x04 || x || y))`, raw 96-byte signature), derived
    hidden backhaul SSID (`hw-...`), 68-byte vendor beacon IE codec (`0xdd`,
    OUI `02:48:57`, subtype `0x01`, 62-byte `hw_announce`), and OTA DPP relay
    framing.
  - Zero-SSH P-384 DPP provisioning: `headwire` generates `dpp_netaccesskey` at
    first boot, exposes `dpp_netaccesskey_pub` on `headwire.device info`, and
    installs signed connectors via `headwire.device install_dpp`; `head` owns
    `dpp_csign.key`, tracks revoked MACs for `deny_mac_file`, subscribes to
    `headwire.backhaul`, and exposes `GET /api/backhaul` and
    `POST /api/fabric/meshing`.
  - `headwire-wifi` daemon (`headwire.backhaul`): `hostapd`/`wpa_supplicant`
    runtime glue omitting `bridge=`/`wds_bridge=`, deterministic loop-free parent
    selection (`WIRED_HOP_COST = 10`, `WIRELESS_HOP_COST = 1000`,
    `REPARENT_SCORE_MARGIN = 150`, 10 s hysteresis, 2-hop cap), `deny_mac_file`,
    OTA DPP relay, and `--sim-air` RF simulator.
  - `headwire-fabric` wireless uplink extensions: meshing toggle (off by
    default), immediate wired-to-wireless failover via the wired-segment claim
    protocol, 30 s asymmetric failback keeping hot-standby `bh-sta`, and
    per-STA 4-addr netdev quarantine → Noise_XX → `wireless_trunk` bridging.
  Verified on host by `test/wifi/run.sh`; §12 hardware tests (P-384/ES384 DPP +
  4-addr + hidden BSS, `wds_sta=1` without bridges, `multicast_to_unicast`,
  hot-standby Noise survival, beacon IE headroom, `wpad-openssl`) remain pending
  on bench via `test/bench/verify-dpp-4addr.sh`.
- **Phase 5 (RF Planning & 802.11r/k/v Roaming — `head/src/rf/`):**
  - `headwire.wifi survey` collects per-radio `iw dev <if> survey dump`
    utilization/noise and un-deduplicated `iwinfo <dev> scan` neighbor BSSIDs
    (preserving duplicate SSIDs and hidden BSSs); `headwire.device info` reports
    `memtotal_kb` and `degraded` (`<64 MiB` RAM, §2.3).
  - `head/src/rf/{planner,roaming,store}.rs` implements country-aware non-DFS
    backhaul-first channel planning (`HYSTERESIS_SCORE = 150`, nightly `03:00 UTC`
    re-plan, peer-RSSI TX power step-down), SQLite WAL `rf.db` + `0600`
    zeroized `ft.key` persistence, and unified 802.11r (`r0kh`/`r1kh`),
    802.11k (`rrm_neighbor`), 802.11v (`bss_transition`), and `config/usteer`
    generation (omitting `config/usteer` on `<64 MiB` degraded WIREs while
    keeping backhaul O(1) and untouched).
  - `headwire-wifi` honors `option backhaul_channel` in `config/headwire` on
    `headwire.backhaul reload` (invoked by `headwire-apply`); `head` exposes
    `GET /api/rf` (redacting FT keys), `POST /api/rf/replan`, and CLI
    `head rf status` / `head rf plan`.
  Verified on host by `test/rf/run.sh`.
- **Phase 6 (Upgrades & Telemetry — `proto/src/cosign.rs`, `head/src/upgrade/`, `head/src/telemetry/`):**
  - `proto/src/cosign.rs` provides pure-Rust streaming P-384 Sigstore cosign
    verification (Bundle v0.1–v0.3 `messageSignature` and legacy
    `base64Signature`), pinning the `headwires.net` P-384 key with
    `/etc/headwire/cosign.pub` override on WIREs.
  - `headwire.upgrade` adds chunked 256 KiB Noise/ubus staging (`stage_begin`,
    `stage_chunk`, `stage_finish`, `stage_abort`) verifying size, SHA-256,
    cosign signature, `fwtool` `FWx0` metadata, and board compatibility before
    atomically placing `/tmp/headwire-upgrade.bin` and its sidecar; `flash`
    runs with `keep_config=true` so `keep.d-headwire` survives while HEAD
    re-pushes `/etc/config/*` wholesale.
  - `head/src/upgrade/` persists runs in SQLite WAL (`upgrades.db`), verifies
    every image's P-384 cosign signature before touching any WIRE, executes
    waves deepest-first (gateway last) with a continuous 60 s stability health
    gate, and exposes `/api/upgrades`, `/api/upgrades/:run_id`,
    `/api/upgrades/start`, `/api/upgrades/abort`, `head upgrade status`, and
    `head upgrade plan`.
  - `headwire.device telemetry` reports memory, OOM kills (naming processes),
    RSTP topology changes, config manifest drift, watchdog rollbacks, and
    firmware version; `head/src/telemetry/` polls every 60 s into SQLite WAL
    (`telemetry.db`), evaluates §9 alerts (`wired_to_wireless`, `oom_kill`,
    `low_memory` < 8 MiB, eligibility drop, `low_backhaul_phy_rate` < 150 Mbps,
    `two_hop_cap`, `high_reparent_rate` ≥ 3 in 10 min, `rstp_topology_change`,
    `config_drift`, `watchdog_rollback`), and exposes
    `GET /api/telemetry[?collect=true]`, `GET /metrics` (Prometheus 0.0.4),
    `GET /api/alerts`, `POST /api/alerts/ack`, `head telemetry status`, and
    `head telemetry metrics`.
  Verified on host by `test/phase6/run.sh`.
- **Phase 7 (HEAD Clustering — `head/src/raft/`, `heads.signed`):**
  - `openraft` Raft cluster (`1`/`3`/`5`/`7` voters; even sizes and counts
    outside this set refused with HTTP `400`), SQLite WAL log and state machine
    storage (`raft.db`), and HTTP inter-HEAD RPCs + write forwarding on port
    `7789`.
  - Founding bootstrap replicates cluster keys (`signing.key`, `dpp_csign.key`,
    `ft.key`) and any pre-existing `registry`, `intent`, and `rf_plans` state;
    telemetry and image caches remain local per node.
  - Zero-touch self-assimilating co-hosted HA: `headwire-head.init` (`START=50`)
    derives deterministic `node_id` (`head node-id`) and management ULA
    advertise endpoints (`head mgmt-addr`) from `static.pub` and chooses
    founding vs. joiner mode automatically; `head` persists `head.pub`
    alongside `head.key`; `headwire.device info` reports `head_capable` (128 MiB
    RAM + `/usr/sbin/head` + `head.pub`, or `HW_HEAD_*` overrides in prefixed
    tests). Approved `head_capable` WIREs are assimilated as Raft learners on
    connect, promoted automatically based on approved fleet size (`<= 1,000` →
    3 voters, `1,001–10,000` → 5 voters, `> 10,000` → 7 voters) while retaining
    extra nodes as warm non-voting learners, and replaced (or stepped down to
    an odd count keeping the leader) before removal on revocation.
  - Dynamic `heads.signed` push via `headwire.device update_heads` (inspected
    via `headwire.device heads_status`), persisted at
    `/etc/headwire/heads.signed` (kept in `keep.d-headwire`), opening sessions
    to newly added HEADs without restarting `headwire`.
  - Leader-only reconciliation and signed-list/deny-MAC pushes, follower write
    forwarding, HTTP `503` on writes under quorum loss (with local reads
    returning `200`), and graceful leadership transfer via
    `POST /api/cluster/step-down` without dropping WIRE sessions.
  - HTTP API: `GET /api/cluster` (including `auto_ha` status),
    `POST /api/cluster/add-member`, `POST /api/cluster/promote-voters`,
    `POST /api/cluster/remove-member`, and `POST /api/cluster/step-down`; CLI
    flags: `--node-id`, `--raft-listen`, `--raft-advertise`,
    `--http-advertise`, `--mgmt-advertise`, and `--raft-bootstrap`.
  Verified on host by `test/cluster/run.sh`, `test/auto-ha/run.sh`, and
  `test/cluster-upgrade/run.sh`.
- **Phase 8 (Failure-Injection Harness & Pre-Hardware Security Hardening):**
  - `test/harness/run.sh` (`--driver sim|rig`) and `test/harness/rig.sh` automate all 18 §10 failure-injection scenarios plus 4 security regression scenarios and emit per-commit tracked `metrics.json`.
  - Pre-hardware security hardening: Ed25519-authenticated inter-HEAD Raft RPCs (with 60 s replay window and `InitClusterKeys` one-shot guard), L2 `headwire-fabric` DoS/session/neg-cache hardening, UCI newline/control-char injection prevention, HTTP security headers and body limits, `O_NOFOLLOW`/path-traversal-safe upgrade staging, and `0600` secret file modes.
- **Hardware:** OpenWrt 25.12.5 SDK `.apk` packaging (`feed/sdk-build.sh`)
  targets `mediatek/filogic` (packaging `headwire`, `headwire-fabric`,
  `headwire-wifi`, `headwire-base`, and co-hosted `head`); bench is three
  GL-MT3000 units with `test/bench/hw-bench` and `test/bench/verify-dpp-4addr.sh`.

Phase 1 before Phase 2 was deliberate and still applies to everything next:
every later phase pushes configs that can sever access to a device, and the
watchdog is what makes each mistake cost 90 seconds instead of a drive.

Two things must stay right even though clustering lands at Phase 7 (§11): the
bootstrap blob carries `head_endpoints` and `head_statics` as lists, and the
agent dials every endpoint it has rather than the first that answers.
