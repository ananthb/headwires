# CLAUDE.md — Headwires

Read `doc/design.md` before writing code. It is the spec; this file is the
working agreement. Where they disagree, the design doc wins — and say so rather
than silently reconciling.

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
`headwire-agent`, `headwires-feed`.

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
  doc/design.md             the spec, section-numbered; cite §N in commits
  flake.nix                 every toolchain; `nix develop .#head` / `.#device`
  feed/                     OpenWrt package feed — the on-device half
    headwire-safety/        C + sh — commit-confirm watchdog, boot counter
    headwire-fabric/        C — announcements, port roles, uplink election, DPP glue
    headwire-agent/         C — Noise transport, ubus proxy
    headwire-wifi/          C — hostapd/wpa_supplicant glue, backhaul vifs
    headwire-base/          meta-package, uci-defaults, sysupgrade.conf
  head/                     Rust — the controller
    src/bin/
    src/{gateway,intent,render,rf,upgrade,asu,registry,controller,ubus,discovery,hcl,raft}
    ui/
  test/
    harness/                PDU + managed-switch control for hardware CI
    scenarios/              failure injection, see design §10
  deploy/                   container images, service units, release automation
```

On-device code is C against libubox/libubus/libuci. Do not introduce Go or Rust
on the device side without raising it first — §2 supports arbitrarily small
hardware and binary size is a live constraint.

The HEAD is Rust, single static binary, embedded UI, SQLite in WAL mode (via
`rusqlite`). It may run on external hardware or on a capable WIRE, alone or as
a Raft cluster (§7.3, §7.4). Its ASU client sends only the stateless subset of
the build API (§3): release, target, profile, packages. No `defaults`, no site
input, no device input — and no builder implementation here, ever; that is
upstream ASU's job.

## Hard invariants

These are the things that are easy to break while making something else work.
If a change would violate one, stop and raise it rather than working around it.

1. **The fabric must form with the HEAD unreachable.** Port roles, uplink
   election, the claim protocol, parent selection and link authentication are all
   local. Nothing in that path may block on, or degrade without, the HEAD. The
   management transport runs *over* the fabric — a circular dependency here is
   fatal, not merely inconvenient.

2. **The watchdog is independent of the transport.** `headwire-safety` must not
   link the agent, share its process, or depend on its state. A config that
   severs the transport must still roll back.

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

## Where things stand

Phase 1 (`headwire-safety`) is written: config store with the atomic symlink
swap, 90 s commit-confirm, persistent boot counter, one-way ubus confirm, and
both failure-injection fixtures.
`nix develop .#device --command sh test/safety/run.sh` runs the real daemon
against a real ubusd under a scratch root, through first apply, confirm,
prune, failed reload, the boot-6 path and a real 90 s expiry. The whole feed
builds with the OpenWrt 25.12.5 SDK for mediatek/filogic (`feed/sdk-build.sh`);
**nothing has run on hardware yet**. The bench is three GL.iNet Beryl AX
(GL-MT3000), driven by hand with `test/bench/hw-bench`.

Phase 0 is written: feed skeleton with `headwire-base` complete and the other
packages as declared skeletons, plus `head/src/asu` and `head/src/hcl`.
`head build` has built a GL-MT3000 image on the public ASU
(sysupgrade.openwrt.org) and verifies downloads against the result's sha256.

`headwire-agent` is written and end-to-end tested on the host:
`feed/headwire-agent/src/` — hwnoise (XX both roles over Monocypher plus
vendored BLAKE2s, §6.1's implementation choice), first-boot identity,
seed parsing, umdns browse (§6.5), dial-all with 1 s→60 s backoff, and the
§6.2 relay: each session is one ubusd client connection, byte-for-byte, no
RPC vocabulary of its own — the §6.4 confirm is a ubus call the HEAD makes
through it. `nix develop --command sh test/interop/run.sh` proves the core
against the Rust gateway *and* runs the full daemon against a second gateway
with a mock ubusd (RELAY_OK), and phase 3 calls a real C ubus object
through a real ubusd over the full tunnel with the Rust ubus client
(UBUS_OK). Builds in the SDK (77 KB installed); umdns browse still unverified.

Discovery is written and tested live: `head/src/discovery` — DNS-SD per
§6.5, `_headwire._tcp` announce/browse with site filtering. The device side
(umdns query via ubus) lands with `headwire-agent`.

The gateway transport is written and tested: `head/src/gateway` — Noise XX
responder per §6.1 over `snow` (port, prologue, framing, frame types now pinned
in the doc), registry-backed authorisation, session table with reconnect
replacement, keepalive, bidirectional rekey. The `Dial` side is the reference
the C agent must match. `head/src/ubus` is the ubus wire protocol client
(blob/blobmsg, hello/lookup/invoke) running over `gateway::StreamConn` or a
unix socket — proven against a real ubusd both ways.

The key registry is written and tested: `head/src/registry` — pending/approve/
revoke per §5.11, `wires.signed` and `heads.signed` issuance in the §5.10
binary format (signature over literal bytes, site-bound, monotonic), with
device-side verification helpers the C implementation must match byte for
byte.

The intent store, renderer, and controller loop are written and tested:
`head/src/intent` (SQLite WAL via `rusqlite`, append-only generations,
rollback-as-new-generation), `head/src/render` (deterministic UCI file sets per
§6.3's tarball layout, runtime state never rendered), and `head/src/controller`
(`head serve` — watches enrolled WIRE sessions, renders per-WIRE tarballs,
pushes them via `headwire.safety apply` using inline `tarball_b64`, and
confirms via `headwire.safety confirm` per §6.4). `head render` exercises the
path from a JSON intent file. `nix develop --command sh test/serve/run.sh`
exercises the full Phase 2 management loop end to end (Rust `head serve` ↔ C
`headwire-agent` ↔ `ubusd` ↔ C `headwire-safety` across generations 1 and 2).
Rendered output has never been applied to a real device.

Not started: `deploy/`, `test/harness/`, and everything in §5
(`headwire-fabric` and `headwire-wifi` are declared skeletons).

Phase 1 before Phase 2 was deliberate and the reason still applies to whatever
comes next: every later phase pushes configs that can sever access to a device,
and the watchdog is what makes each mistake cost 90 seconds instead of a drive.

Two things must be right from Phase 2 even though clustering lands at Phase 7
(§11): the bootstrap blob carries `head_endpoints` and `head_statics` as lists,
and the agent dials every endpoint it has rather than the first that answers.
Both are free now and expensive once there is a fleet.
