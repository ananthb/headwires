# CLAUDE.md — Headwires

Read `doc/design.md` before writing code. It is the spec; this file is the
working agreement. Where they disagree, the design doc wins — and say so rather
than silently reconciling.

## What this is

An opinionated OpenWrt distribution. One **HEAD** (controller, external
hardware) manages many **WIREs** (managed units). The fabric forms itself over
wired trunks and a 4-address wireless backhaul tree. There is no on-device UI
and no per-device configuration.

Caps are a prose convention only. Identifiers, paths and package names stay
lowercase: `wire_id`, `wires.signed`, `head_endpoint`, `/etc/headwire/`,
`headwire-agent`, `headwires-feed`.

**"WIRE" always means a unit, never a cable.** Physical links are written "wired
link", "wired uplink", "wired trunk". This matters in code comments and log
strings as much as in prose.

## Repo layout

```
headwires/
  doc/design.md            the spec, section-numbered; cite §N in commits
  feed/                     OpenWrt package feed
    headwire-safety/        C + sh — commit-confirm watchdog, boot counter
    headwire-fabric/        C — announcements, port roles, uplink election, DPP glue
    headwire-agent/         C — Noise transport, ubus proxy
    headwire-base/          meta-package, uci-defaults, sysupgrade.conf
  head/                     Go — the HEAD
    cmd/head/
    internal/{gateway,intent,render,rf,upgrade,asu,store,ca}
    ui/
  test/
    harness/                PDU + managed-switch control for hardware CI
    scenarios/              failure injection, see design §10
```

On-device code is C against libubox/libubus/libuci. Do not introduce Go or Rust
on the device side without raising it first — §2 supports arbitrarily small
hardware and binary size is a live constraint.

The HEAD is Go, single static binary, embedded UI, SQLite in WAL mode.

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

## Conventions

- Commits reference the spec section: `fabric: quarantine before bridging (§5.3)`.
- When implementation reveals the design is wrong, **update `doc/design.md` in
  the same commit** and add a line to its decision log. The doc has been wrong
  before and the log records those reversals deliberately.
- Timers, intervals and thresholds come from the spec. Do not invent them; if one
  is missing, flag it.
- Log strings and metric names use the spec's vocabulary exactly.

## Do not guess

`doc/design.md` §12 lists assumptions that are unverified on real hardware —
DPP with 4-addr on a hidden BSS, procd `oom_score_adj` support, WED coverage,
hot-standby session survival. Several later sections depend on these.

If code needs one of these answered, say so and stop. Do not implement around an
assumption and leave it unmarked.

## Where to start

Phase 1 is `headwire-safety`, before the transport and before any fabric work.
This is deliberate: every later phase pushes configs that can sever access to a
device, and without rollback each mistake is a site visit.

1. Config directory layout: `running/`, `lastgood/`, `candidate/` under
   `/etc/headwire/config/`.
2. Apply sequence with the 90 s procd confirm timer (§6.4).
3. Persistent boot counter with the 3-strike and 5-strike thresholds.
4. A deliberately broken config as a test fixture — one that severs management,
   one that reboot-loops.

Phase 0 work (feed skeleton, self-hosted ASU, HCL generator) can proceed in
parallel; it has no dependency on the above.
