# Headwires — design plan

An opinionated OpenWrt distribution with a central controller, a self-forming
wired/wireless fabric, and no per-device configuration surface.

**Terminology.** The system is *Headwires*, and the name decomposes: the
controller is the **HEAD**, and each managed unit is a **WIRE**. One HEAD, many
WIREs.

Casing is a convention, not a namespace: HEAD and WIRE are capitalised in prose
so the two roles are unmissable, while identifiers, paths and package names stay
lowercase (`wire_id`, `wires.signed`, `head_endpoint`, `headwire`,
`/etc/headwire/`, `headwires-feed`). Collective artifacts take the plural,
anything on a unit takes the singular.

One hazard worth naming, since half this document is about cabling: **"WIRE"
always means a unit, never a cable.** Physical links are always written "wired
link", "wired uplink", "wired trunk" — never bare "WIRE".

The HEAD is also distinct from the *gateway* or *root*, which is whichever WIRE
currently holds the WAN uplink (§5.9). Different things, never interchangeable.

---

## 1. Scope and non-goals

**Goals**

- Broad device support, inherited from upstream OpenWrt rather than maintained by hand.
- Zero per-device configuration. WIREs are interchangeable and disposable.
- Fabric formation is autonomous and works with the HEAD offline.
- Wired-first, with wireless backhaul as an explicit opt-in extension.
- IPv6-native: infrastructure addressing is derived ULA, client networks get
  delegated global prefixes by default, and IPv4 is a compatibility layer
  (§5.12). Nothing in the infrastructure depends on IPv4.
- One flat LAN and a many-VLAN site are the same design; VLANs are additive,
  not a mode switch (§5.12).
- The HEAD runs anywhere from an x86 box to a capable router, singly or as a
  replicated cluster, with no difference visible to a WIRE.

**Non-goals**

- LuCI, uhttpd, rpcd-over-HTTP, or any on-device UI.
- Kernel patches or a forked OpenWrt tree.
- Tunable knobs. If two behaviours are defensible, pick one and ship it.
- Multipath L2 mesh. The wireless topology is a tree; this is deliberate.

**Who this is for.** Everyone, which is a design constraint and not a slogan.
The project makes meaningful decisions convincingly so the result is seamless:
a beginner plugs things in and they work, and nothing asks them a question they
are not equipped to answer. The backhaul SSID is derived, not named (§5.4);
adoption is approve-a-fingerprint, not fill-a-form; roles are elected, not
assigned. Power users get power — clustering, self-hosted builders, strict
adoption — but every such feature holds the same bar: hard to misuse,
impossible to half-configure, and never a prerequisite for the simple path.
Anyone who wants more than that has the code, and the code is the intended
surface for it.

**Deliberate limits**

- Two wireless hops maximum. This bounds the path vector and convergence time;
  it is a structural limit, not a quality gate.
- One backhaul channel per site (see §7.1).
- No resource or capability gates at all. Anything that builds and boots is
  supported; roles others depend on are gated instead (§2).

---

## 2. Hardware policy

**No resource gates.** If an image builds and the device boots, it is supported.
How well it runs is the operator's problem, and the forums'.

Be clear-eyed about what that costs: the base install is **net heavier** than a
stock OpenWrt AP, not lighter. Dropping luci and uhttpd saves a few MB of flash
and very little RAM, since uhttpd only forks on request. Against that we add
full `wpad` rather than `wpad-basic`, concurrent hostapd *and* wpa_supplicant
on the backhaul radio, dnsmasq and odhcpd and fw4 on every WIRE, plus ustp,
lldpd, usteer, and the agent. Removing the web UI does not buy headroom; it
buys flash and a smaller attack surface.

So supporting small devices is not free — it is a feature that has to be
engineered. Three mechanisms do that work.

### 2.1 The line that does get held

Let people degrade **their own** experience freely. Never let a weak WIRE
degrade **someone else's**.

That distinction is the whole policy. A 32 MB WIRE running as a leaf AP that
occasionally OOMs is its owner's business. The same WIRE elected site gateway,
OOM-killing dnsmasq at 3 a.m. and taking DHCP down for every client on the site,
is not — one person's cheap hardware has become load-bearing for everyone.

### 2.2 Role eligibility

Gate **responsibility**, not membership. Any device may join. Not every device
may take on a role others depend on.

At first boot the WIRE reads `MemTotal` and sets two eligibility flags,
advertised in the announcement payload (§5.2):

| Detected RAM | Leaf AP | Backhaul parent | Site gateway |
|---|---|---|---|
| ≥128 MB | yes | yes | yes |
| 64–128 MB | yes | yes | no |
| <64 MB | yes | no | no |

`gateway_eligible` is consumed by root election (§5.9); `parent_eligible` by
parent selection (§5.4). Both fall out of machinery that already exists — an
ineligible WIRE is simply never chosen, with no separate enforcement path.

The thresholds are opinionated and not configurable. A WIRE can always be
*told* to take a role by explicit operator config; it will just never be
*elected* into one.

**Hosting a HEAD is not on this table**, and there is no `head_eligible` flag.
Nothing elects a HEAD — an operator places it (§7.3), and the eligibility
machinery exists specifically to keep *elections* from landing on weak
hardware. A device capable of hosting one is a published measurement (§2.5),
not a gate, which is the same distinction §2 draws everywhere else.

### 2.3 Graceful degradation

Below 64 MB, the WIRE trims itself rather than failing: usteer and lldpd off,
dnsmasq cache reduced, DNSSEC off, smaller conntrack table, `zram-swap` enabled.
Automatic, derived from `MemTotal`, no knob.

### 2.4 OOM ordering

The real substitute for a RAM floor. Rank what dies first, explicitly, in the
procd service definitions rather than leaving it to the kernel's heuristics:

```
most expendable   usteer, lldpd            purely optimisation
                  dnsmasq (non-root)       DNS falls back to root
protected         headwire, fabric daemon, netifd
                  hostapd, wpa_supplicant  clients drop if these die
most protected    dnsmasq (root only)      site-wide outage if this dies
```

`headwire` is protected alongside the fabric daemon and `netifd` because it
owns commit-confirm rollback (§6.4); if it is ever killed inside a confirm
window, `procd` respawns it and it rolls back immediately on seeing
`/var/run/headwire.pending`.

### 2.5 Published measurements, not a filter

The compatibility list stops being a pass/fail filter. For every profile, attempt
an ASU build and publish the result; for devices in the CI rig, publish measured
free RAM after boot under the Headwire base, and accept community-submitted
figures for the rest.

That gives people the number they need to make their own call, which is what the
"let the forums sort it out" position actually requires to work. A list with no
data behind it just moves the question to the forums without answering it.

The list also carries whether a profile can host a HEAD (§7.3). Same treatment:
published, not enforced. Someone who wants to run the control plane on a device
this says is marginal is welcome to find out, and the number in front of them is
what makes that an informed choice rather than a surprise.

The wireless backhaul uses 4-address AP/STA rather than 802.11s, so there is no
mesh-point or SAE-mesh driver requirement, and no radio capability floor: parent
selection already scores on negotiated PHY rate (§5.4), so a weak radio produces
a high link cost and is not chosen while a better path exists. The metric
handles it.

---

## 3. Build and release

No fork. A package feed plus an Attended Sysupgrade builder running against
upstream release branches.

**One repository.** Everything lives here, builds from here, and deploys from
here — the on-device feed, the HEAD, the test harness, and the deployment
tooling. There are no sibling repositories and no component versioned
independently of the others.

```
headwires/
  Cargo.toml      Rust workspace (`proto`, `head`, `feed/headwire-*`)
  doc/design.md   this document
  proto/          Rust — shared `headwire-proto` crate (identity, Noise, ubus wire)
  feed/           OpenWrt package feed — the on-device half
  head/           Rust — the controller
  test/           harness and failure-injection scenarios
  deploy/         container images, service units, release automation
  flake.nix       every toolchain the above needs
```

The reasoning is the same one that makes the design coherent at all: a change
that spans the WIRE and the HEAD is one change. §5.10's link authentication is
a WIRE daemon and a HEAD key registry sharing a wire format via `headwire-proto`;
§6.4's watchdog is a WIRE daemon and a HEAD push path agreeing on when a config
is confirmed. Splitting those across repositories turns every such change into a
version negotiation between two things that ship together anyway, and the
compatibility matrix that follows is pure cost — nobody runs a mixed pair on
purpose.

```
feed/
  headwire/           Rust + sh — unified daemon: watchdog (headwire.safety), sysupgrade (headwire.upgrade), Noise transport & ubus relay
  headwire-base/      meta-package, uci-defaults, sysupgrade.conf
  headwire-fabric/    Rust — fabric daemon, hotplug scripts, announcement protocol
  headwire-wifi/      Rust — hostapd/wpa_supplicant glue, backhaul vif management
```

`headwire` is a single stripped static Rust binary, eliminating duplicate
runtime and crypto overhead on flash-constrained WIREs. It starts early
(`START=09`) under `procd` respawn and runs the safety boot sequence before any
network or transport activity. Safety isolation is enforced structurally (§6.4):
the watchdog never reads agent session state and rolls back immediately if
respawned with `/var/run/headwire.pending` present.

**Image contents.** Standard OpenWrt plus the feed, minus `luci`, `uhttpd`,
`dropbear` (no SSH listener on WIREs), and the `rpcd` HTTP transport. Add
`wpad-openssl` (needed for 802.11r, SAE on client
SSIDs, and DPP on the backhaul; the binding constraint is the `full` variant,
since no `basic`/`mini`/`mesh` build has `CONFIG_DPP` — and `wpad-wolfssl` is
disqualified outright while `wpad-mbedtls` is a viable size optimisation once
its EC backend is checked at runtime, see §12), `ustp`,
`lldpd`, `usteer`, `dnsmasq`, `odhcpd`, `firewall4`. No WireGuard, no OpenSSL
for transport — the Noise implementation (§6.1) is the only crypto stack in the
management and fabric paths.

**One image per profile, role decided at runtime.** Every WIRE carries the
gateway software whether or not it is currently a gateway. There is no
"AP image" and "gateway image" — promoting a WIRE is a config flip and a service
start, not a reflash. This is what makes WIREs genuinely interchangeable and is
the main argument for shipping dnsmasq everywhere (§5.9).

**The builder is ASU — upstream's, not ours.** The HEAD holds build *policy* —
profile, package set, release, the cache — and drives an Attended Sysupgrade
server over its API. It does not contain a builder, and this project does not
write one: ASU already is the stateless image service described above, and
reimplementing it would violate the same tenet as forking OpenWrt. ImageBuilder
also wants serious CPU and gigabytes of scratch, far above the bar for running
a control plane (§7.3).

Which instance, in order of preference:

1. **Upstream's hosted ASU**, if headwires' usage is acceptable there — builds
   are cached by request, and the request carries the headwires feed through
   ASU's external-repository mechanism (§12 verifies the public instance
   permits that).
2. **A headwires-hosted ASU instance**, stood up for our users if the load
   would tax upstream or the feed mechanism is not accepted publicly. Same
   software, zero code of ours.
3. **A self-hosted ASU**, for air-gapped sites and anyone who prefers to own
   it. Point the HEAD at it; nothing else changes.

**Images are stateless.** The builder is a pure function of
`(release, target, profile, package_set)` and nothing else. No site data, no
device data, no secrets, no `defaults` fragment. Two operators on opposite sides
of the world asking for the same profile and release get byte-identical images,
so the cache key *is* the request and a hit is the overwhelmingly common case.
The service holds no state between requests and can be scaled, restarted or
thrown away at will.

**No private key is ever built into an image, because none needs to travel.**
The WIRE generates its X25519 static at first boot and never lets it leave. It
generates its **DPP network access key the same way**, and the HEAD signs a
connector over the public half — which is how DPP is designed to work: the
enrollee owns its key, the configurator signs a binding for it. Only public keys
go up for signature.

**Everything the device needs to know is public, and arrives as a seed.**
`site_id`, `head_endpoints`, `head_statics`, `head_verify`, `mgmt_vlan` — none
of it is secret. It reaches a device two ways:

1. **Over the fabric at adoption.** The WIRE is cabled to an adopted neighbour,
   lands pending, is approved by fingerprint, and the seed arrives over that
   session. This is the normal path and it covers every device at a site after
   the first.
2. **In the sysupgrade config archive**, when the HEAD re-images a WIRE it has
   already adopted. Stock OpenWrt mechanism, no image surgery.

**Adoption is trust on first contact, in both directions.** The operator
approves the WIRE by matching its key fingerprint against the device label; the
WIRE takes the `head_verify` key it is handed over its pending session. Neither
side had prior knowledge of the other, and the operator's confirmation is what
substitutes for it. The exposure is what it sounds like: someone who controls a
trunk port and goes unnoticed in the pending list can adopt a WIRE to
themselves. `strict` adoption policy (§5.11) narrows the window by requiring an
operator to arm the port first.

The first device at a site has no adopted neighbour to be cabled to, so it is
seeded by hand — the operator writes `bootstrap.json` and restarts the agent.
Once one WIRE is adopted, every subsequent one comes up through route 1.

**Bootstrap blob** — the only device-local persistent state, preserved across
sysupgrade via `sysupgrade.conf`:

```
/etc/headwire/bootstrap.json
  site_id
  head_endpoints         every member of the founding cluster; one is normal
  head_statics           X25519 public keys; the agent will talk to no others
  head_verify            Ed25519 public key, verifies signed WIRE and HEAD lists
  mgmt_vlan

/etc/headwire/identity/
  static.key             X25519 private, generated at first boot, never leaves
  static.pub             registered at adoption
  dpp_netaccesskey       DPP network access private, generated at first boot,
                         never leaves — same rule, same reason
  dpp_netaccesskey.pub   submitted for signing at adoption
  dpp_connector          JWS over the above, signed by the HEAD at approval
  dpp_csign              HEAD's configurator signing public key, from the seed

/etc/headwire/wires.signed   authorised WIREs, Ed25519-signed by the HEAD
/etc/headwire/heads.signed   HEAD cluster membership, same signature (§7.4)
```

The bootstrap blob is the seed. It holds nothing secret and pins the *founding*
cluster; `heads.signed` supersedes it as membership changes, so a HEAD added two
years later needs no reflash and no bootstrap edit — the same property
`wires.signed` gives on the other side.

Both private keys are generated on the device and neither is in any image, any
build request, or any backup. The only thing that leaves is a public key going
up for signature.

**Every WIRE credential is that WIRE's alone.** `site_id` is a plaintext
discriminator (§5.2), and each WIRE holds its own X25519 static and its own DPP
network access key. Compromising one WIRE yields that WIRE's credentials and
nothing else.

Two things sit outside that. Client SSID passphrases are user data — meant to be
shared, that is what they are for — and are not part of the infrastructure trust
model. And a HEAD cluster shares one signing key across its members (§7.4).

`wire_id` is the first 6 bytes of `BLAKE2s(static.pub)`, not a MAC. Identity is
bound to key material rather than to something spoofable, and the HEAD
rejects any WIRE whose `wire_id` collides with a different public key already
enrolled.

No X.509 anywhere. These devices have no battery-backed RTC, and certificate
validity checking needs a correct clock, which needs NTP, which needs a network,
which needs authentication — a genuine deadlock. Raw keys have no expiry, no
clock dependency, and no chain to validate. A spare WIRE in a cupboard for
eighteen months still joins.

Everything else is re-pushed by the HEAD after upgrade. There is no
config to migrate.

---

## 4. What runs on the WIRE

The WIRE is deliberately dumb, with one exception: **anything that must work
while the HEAD is unreachable runs locally**, because the management
tunnel runs over the fabric the WIRE is responsible for forming.

**Local (autonomous):**

- Fabric formation — port roles, uplink selection, claim protocol
- Fabric link authentication and peer list gossip (§5.10)
- Wireless parent selection
- Commit-confirm watchdog and boot-loop recovery
- Management session maintenance

**HEAD-side:**

- All config rendering
- RF planning, channel and power assignment
- 802.11r key distribution
- Upgrade sequencing
- Everything policy-shaped

**On-device implementation.** All on-device daemons (`headwire`,
`headwire-fabric`, and the Wi-Fi daemon) are pure Rust, sharing `headwire-proto`
with the HEAD. `headwire` unifies commit-confirm safety (`headwire.safety`),
`sysupgrade` verification and trigger (`headwire.upgrade`), hardware discovery
(`headwire.device.info`, reading `/etc/board.json`, `/etc/config/wireless`, and
falling back to `/sys/class/ieee80211/phy*`), Tailscale status
(`headwire.tailscale`), Wi-Fi scanning (`headwire.wifi`), and the Noise XX
management transport + `ubusd` relay in one binary. `headwire-fabric` owns
`br-fabric` port membership, raw `0x8899` announcements and Noise XX link
authentication, `wires.signed` peer gossip, multi-WIRE root election
(`headwire-promote`, `headwire-demote`, `headwire-degrade`), and exposes
`headwire.fabric` on ubus (methods `status`, `update_wires`, `arm_port`,
`pending`, `reload`, and `set_wireless`; notifications `pending_wire`,
`port_change`, `role_change`, `wires_updated`, and `alert`). The HEAD calls
`headwire.device.info` on first reconcile when no static device description is
configured and caches the result per `wire_id`. All daemons speak the OpenWrt
`ubus` binary wire protocol directly over `/var/run/ubus/ubus.sock` with zero C
FFI, and are cross-compiled as stripped static musl binaries
(`--profile release-device`) targeting Tier-2 musl architectures (`aarch64`,
`armv7`, `x86_64`). There is no SSH (`dropbear`) and no inbound listener on any
WIRE.

---

## 5. Fabric

### 5.1 Bridge model

One VLAN-filtering bridge, `br-fabric`, per WIRE.

- **Wired trunk ports** — tagged, all site VLANs, offloaded by DSA switchdev.
- **Access ports** — untagged, PVID from the port profile.
- **Backhaul STA** (`bh-sta`) — 4-addr, added to the bridge only when this WIRE
  has no wired path to the gateway.
- **Backhaul AP** (`bh-ap`) — carries no bridged traffic itself. Each associated
  downstream WIRE gets its own 4-addr netdev, bridged individually once
  authorised (§5.10). `bh-ap` is deliberately not a bridge port.

RSTP via `ustp`, OpenWrt's userspace STP daemon — the kernel bridge implements
802.1D-1998 STP, whose convergence timers are far too slow. netifd hands a
bridge with `option stp '1'` to ustpd rather than the kernel. Bridge priorities
are assigned deterministically by the HEAD and rendered as the bridge device's
`priority` option (`4096` for gateways, `32768` for leaves), so convergence is
deterministic rather than dependent on MAC ordering.

Unconditionally on the backhaul ports:

```sh
bridge link set dev bh-sta neigh_suppress on
bridge link set dev bh-ap  neigh_suppress on
ip link set dev bh-ap type bridge_slave multicast_to_unicast on
```

Broadcast crosses a wireless link at the lowest basic rate. ARP suppression and
multicast-to-unicast are not tuning; without them a twenty-WIRE site feels
broken.

### 5.2 Fabric announcement protocol

One payload, two transports. This carries uplink cost, loop-prevention state,
and neighbour identity — it is the substrate for everything in this section.

```
struct hw_announce {
  u8   magic[4];        "HWFA"
  u8   version;
  u8   _pad;
  u16  flags;           bit0 wired_uplink, bit1 wireless_uplink,
                        bit2 claiming, bit3 meshing_enabled,
                        bit4 wan_present, bit5 serving_dhcp,
                        bit6 gateway_eligible, bit7 parent_eligible
                        bits 8-15 reserved
  u8   wire_id[6];      BLAKE2s(static.pub)[0:6]
  u8   root_id[6];
  u8   site_id[8];      domain-separated BLAKE2s over the seed's site_id
                        string; plaintext discriminator, not a secret
  u32  path_cost;       0xFFFFFFFF = no path to gateway
  u32  wires_version;   highest signed peer list this WIRE holds (§5.10)
  u8   hop_count;
  u8   path_len;
  u8   path[4][6];      WIRE IDs from self toward root
}
```

- **Wired transport** — raw ethertype `0x8899` (local experimental) addressed to
  the link-local nearest-bridge multicast MAC `01:80:c2:00:00:0e` (never
  forwarded by compliant switches), 1 s interval. Frames on `0x8899` are
  demultiplexed by their 4-byte magic: `"HWFA"` carries the 62-byte
  unauthenticated `hw_announce` payload, while `"HWNL"` carries Noise link
  authentication handshake and encrypted transport frames (§5.10). Not LLDP:
  LLDP's timing is wrong for sub-second decisions and its TLV framing buys
  nothing here.
- **Wireless transport** — 68-byte vendor-specific IE in the backhaul SSID's
  beacon and probe responses: element ID `0xdd`, length byte `66`,
  locally-administered OUI `02:48:57`, subtype `0x01`, followed by the 62-byte
  `hw_announce` payload. This is what makes parent selection possible *before*
  associating, from scan results alone.

`lldpd` still runs, but for operator-facing neighbour visibility, not for
fabric decisions.

**Announcements are unauthenticated, deliberately.** They ride in a **beacon
IE**, broadcast in clear to anyone within range, so any signature over them is
observable and replayable verbatim by anyone who can scan. Making one
replay-resistant needs a nonce or a timestamp, and these devices have no RTC and
no shared counter. There is no cheap authentication to be had at this layer, and
a mechanism shaped like authentication that does not authenticate is worse than
none — someone will eventually rely on it.

Three things carry the weight instead:

- **`site_id` in plaintext.** Discards other sites sharing a broadcast domain,
  which is all a site-scoped check can honestly do.
- **Per-port handshake rate limiting**, one attempt per 2 s with exponential
  backoff on failure. This is what prevents announcement spam from triggering
  X25519 storms, which matters because arbitrarily weak CPUs are supported (§2).
- **Negative cache.** A static key that fails authorisation is not retried for
  15 minutes.

Authentication is not this layer's job. It belongs to the Noise handshake in
§5.10, which runs before any port is bridged and which no amount of forged
announcement traffic can substitute for.

Nothing in this payload is trusted. An announcement is a *hint* that a peer may
be present and worth handshaking; it is never evidence that one is ours.

### 5.3 Port role detection

On carrier up, the port enters quarantine — **not a bridge member**, raw socket
only:

1. Listen for `hw_announce` with a matching `site_id`, 2 s window.
2. Silence → **access**. Add to bridge, untagged, PVID from port profile.
3. Announcement seen → run the Noise handshake (§5.10) before bridging.
   Authorised peer → **trunk**, tagged, all site VLANs. Unknown peer →
   **pending**, mgmt VLAN only.

An announcement earns nothing on its own. It is an unauthenticated hint that
something worth handshaking may be present; the handshake proves possession of
an enrolled private key, and only that promotes a port.

Quarantine-first matters twice over: a default-trunk port leaks site VLANs into
a customer switch, and a default-bridged port can form a loop before ustp has
said anything. Two seconds is invisible to someone plugging in a laptop.

A 10 s hold-down applies before any role *change*, so a rebooting neighbour
doesn't flap the port.

### 5.4 Wireless backhaul

UniFi-shaped: a hidden backhaul SSID per participating WIRE, and downstream
WIREs associate to it as 4-address stations. The topology is a tree by
construction, so there is no loop for a mesh routing protocol to arbitrate and
no BPDU-carrying problem to solve.

**The backhaul SSID is not configurable and never shown.** It is derived:
`hw-` followed by the first 12 hex characters of `BLAKE2s(site_id)`. Every WIRE
computes the same name from the seed it already holds, no operator ever types
it, and no UI displays it. It is infrastructure in the same sense as a bridge
name — the SSID exists because 802.11 requires one, distinguishes co-located
sites because it is derived from `site_id`, and is hidden because clients have
no business seeing it. There is nothing to choose, so nothing is choosable.

Both vifs live on the backhaul radio: `bh-ap` (hostapd, hidden, DPP key
management) and `bh-sta` (wpa_supplicant, 4-addr). On a three-radio device the backhaul radio is
dedicated; on two-radio devices it is 5 GHz, shared with clients.

**Parent selection** — from scan results, scoring the 68-byte vendor IE:

```
WIRED_HOP_COST        = 10
WIRELESS_HOP_COST     = 1000
REPARENT_SCORE_MARGIN = 150

link_cost(rssi_dbm, phy_rate_mbps) =
  ((-30 - clamp(rssi_dbm, -95, -30)) * 4)
  + (400 if phy_rate_mbps == 0 else min(12000 / phy_rate_mbps, 400))

load_penalty(downstream_count) = downstream_count * 50

score = path_cost
      + link_cost(rssi_dbm, phy_rate_mbps)
      + load_penalty(downstream_count)
```

Two rules keep this safe without any consensus protocol:

- **Never select a parent whose advertised `path[]` contains your own WIRE ID.**
  Standard path-vector loop prevention — no count-to-infinity, no HEAD.
- **A WIRE with no path to the gateway advertises `path_cost = 0xFFFFFFFF`**, so
  orphaned islands cannot form a parasitic subtree around each other.

Candidates without `parent_eligible` (§2.2) or already at `hop_count >= 2` are
excluded outright, before scoring. A WIRE too small to run concurrent hostapd
and wpa_supplicant reliably still joins as a leaf; it just never becomes
something another WIRE depends on.

Re-parenting requires the candidate to beat the incumbent by
`REPARENT_SCORE_MARGIN` (150), sustained for 10 s. Without hysteresis the tree
reshuffles whenever someone walks past an AP.

`headwire-wifi` registers the ubus object `headwire.backhaul` (leaving
`headwire.wifi` owned by `headwire` for `scan`):

- **Methods:** `status`, `set_deny_macs` (`macs`), `reload`, `dpp_relay_tx`
  (`enrollee_mac`, `freq_mhz`, `frame_type`, `payload_b64`).
- **Notifications:** `parent_change`, `dpp_relay_rx`.

**Hot standby.** When meshing is enabled the STA stays *associated at all times*,
but is bridged only when there is no wired path. Association, DPP Network
Introduction, and key derivation are already complete, so failover is a single netlink operation
adding the port to the bridge — sub-100 ms rather than the seconds a fresh
association would cost. No loop while unbridged, because no traffic flows.

Losing a *wireless* parent is the slower case: scan, re-associate, one to three
seconds. Mitigate with continuous background scanning and a pre-ranked
candidate list, not with a second simultaneous association.

### 5.5 Uplink selection

**Reachability, not carrier.** Carrier is up in plenty of situations with no path
anywhere — an isolated switch, a dead upstream, a mis-patched VLAN. A WIRE using
carrier as its signal sits there wired and dark.

A WIRE has a wired uplink **iff it hears a finite `path_cost` from a wired
neighbour**. Same metric, same message, both transports. Wired links carry a
heavily weighted-down cost so they always win when both are available.

State machine:

```
BOOT
  └─> bridge up, all ports quarantined, bh-sta associating (if meshing)
       │
       ├─ finite cost on a wired port ──────> WIRED
       │     bh-sta stays associated, unbridged
       │     advertise cost = parent_cost + wired_weight
       │
       └─ no wired cost after 5 s ──────────> CLAIM (§5.6)
             └─ claim won ─────────────────> WIRELESS
                   bridge bh-sta
                   advertise cost = parent_cost + wireless_weight
             └─ claim lost ────────────────> WIRED (peer claimed; we hear its cost)

WIRED ── wired cost lost ──> immediate ─────> CLAIM
WIRELESS ── wired cost returns ──> 30 s stable ──> WIRED (unbridge bh-sta)
```

Failover is immediate; failback requires 30 s of stability. Asymmetric on
purpose — a dying cable or a renegotiating PoE injector would otherwise add and
remove the bridge port continuously.

### 5.6 Claim protocol

Two WIREs wired to each other, neither with a gateway path, both independently
deciding to go wireless and both bridging their STA: that closes a loop through
the parent's backhaul BSS.

Exactly one WIRE per wired segment may bridge a wireless uplink. They already
hear each other over the WIRE, so make it deterministic rather than a race:

1. Enter CLAIM, set `flags.claiming`, keep advertising.
2. Defer `node_id_rank × 200 ms`. Lowest WIRE ID on the segment defers zero.
3. During defer, a finite wired cost → abort, transition to WIRED.
4. Defer expires → bridge `bh-sta`, advertise the now-finite wireless-derived
   cost on the wired segment.
5. Deferring peers hear that cost and settle into WIRED.

Without the deferral you get a transient double-bridge, which is a broadcast
storm, not a cosmetic glitch.

**Standby chaining.** A hot-standby STA stays associated to a parent that may
itself be running on fallback wireless. A WIRE on a wireless uplink advertises
substantially elevated cost, so it stops looking attractive as a parent and
standby chains don't all collapse onto one wired root.

### 5.7 Loop prevention, layered

| Layer | Covers | Mechanism |
|---|---|---|
| Structural | Wireless topology | One uplink per WIRE; tree by construction |
| Path vector | Wireless cycles | Reject parent whose `path[]` contains self |
| Claim protocol | Wired segment + shared parent | Deterministic single claimer |
| RSTP | Wired loops, and backstop | `ustp`, HEAD-assigned priorities |

Unlike 802.11s, a 4-address backhaul is a normal bridged segment, so BPDUs
traverse it correctly and the port-granularity problem that makes RSTP useless
over a mesh doesn't apply. RSTP therefore works as a genuine backstop across the
whole fabric. It stays secondary — it catches a loop in seconds, whereas the
claim protocol prevents one from forming.

### 5.8 Meshing toggle

One flag, site-level default with per-WIRE override, **defaulting off**.

Off: no `bh-ap`, no `bh-sta`, no backhaul SSID. What remains is DSA plus RSTP,
fully offloaded, nothing exotic in the path. This reclaims an SSID slot per
band, the beacon and scan airtime, and — most significantly — the backhaul
channel constraint, freeing the RF planner across every radio.

Opt-in rather than opt-out because a WIRE with a marginal cable that silently
comes up on wireless and "works" is exactly the quiet degradation this project
exists to prevent.

Consequence: where meshing is off, adoption requires a cable. Acceptable — even
UniFi's practical guidance is to adopt over WIRE first.

### 5.9 Gateway role, DHCP and DNS

Every WIRE ships dnsmasq, odhcpd and fw4, so any WIRE can become a gateway
without a reflash. The hazard this creates is obvious and severe: **two DHCP
servers on one VLAN is a broken network**, and shipping the server everywhere
makes that a live risk rather than a theoretical one.

So the rule is that dnsmasq's DHCP function is bound to an elected role, and the
election reuses machinery that already exists.

**WAN designation is explicit, never inferred.** Port role detection (§5.3)
gains no third "WAN" outcome. A WIRE that self-promotes because someone plugged
it into the office LAN is exactly the failure mode to avoid. The WAN port is
named in locally persisted config so the decision survives HEAD absence,
but it is never guessed from a DHCP lease or a default route.

**Root election.** A WIRE with an active WAN port advertises `wan_present` and
`path_cost = 0`. If two WIREs both advertise zero, the lower `root_id` wins and
the other withdraws to a normal cost. This is already in the announcement
payload — the fabric root and the gateway are the same WIRE by construction.

WIREs without `gateway_eligible` (§2.2) never self-elect, even with a live WAN
port. An operator can still designate one explicitly; the point is only that a
small device is never *volunteered* into being the site's single point of
failure. If no eligible WIRE has a WAN, that is reported as a site fault rather
than silently resolved by promoting whatever is available.

**Address service runs iff you are the elected root**, per VLAN, all three
families at once: DHCPv4 pools, RAs and DHCPv6 (with the delegated prefix when
the WAN provides one, ULA always, §5.12). Non-root WIREs run dnsmasq with
`--no-dhcp-interface` on every fabric interface, DNS only, RAs off. The
transition is driven by the fabric daemon, not the HEAD, because failover
must work with the tunnel down.

The management VLAN is not served at all — management addresses are derived,
not leased (§5.12), so the management plane has no dependency on this
machinery.

Role switch is one script handling four things together, since a half-applied
promotion is worse than either state:

```
promote:   bring up WAN proto (v4 + DHCPv6-PD), load gateway fw4 ruleset
           (NAT + zones), enable dnsmasq DHCP pools, enable RA/DHCPv6 per
           VLAN, set flags.serving_dhcp
demote:    reverse, in reverse order — address service off first
```

Both rulesets are pre-staged on every WIRE so promotion needs no HEAD
round-trip: the rendered set carries `gateway/dhcp` and `gateway/firewall`
alongside the live config (§6.3), and `headwire-apply` stages them under
`/etc/headwire/gateway/`. In a single-WIRE site where that WIRE is the sole
gateway, the HEAD omits `option auto '0'` on its WAN interfaces in
`config/network` and emits `gateway/active`; `headwire-apply` then installs
`gateway/firewall` and `gateway/dhcp` into `/etc/config/` directly so the
router comes up forwarding without waiting for fabric root election. Multi-WIRE
sites omit `gateway/active` and leave promotion to `headwire-fabric`.

Pool shape is fixed, not configurable: DHCPv4 serves hosts `.100` through
`.249` of each VLAN's IPv4 subnet, 1 h leases. The gateway addresses itself at
each subnet's first host and `<vlan-ula>::1`, applied by the promote script —
gateway is a role, and roles are not rendered.

**Lease state across failover.** The new gateway does not have the old one's
lease file, which risks duplicate allocation. Three mitigations, in order of
how much they matter:

- `dhcp-authoritative`. A client renewing an address the new server doesn't know
  gets a prompt NAK and re-DISCOVERs, rather than sitting in limbo until lease
  expiry. This is the one that makes failover tolerable.
- Short leases — 1–2 h. State churns fast enough that the divergent window is
  small.
- Best-effort lease replication: the HEAD pulls the lease file
  periodically and stages it on WAN-capable WIREs. An optimisation only; the
  design must be correct without it, because the HEAD may be down during
  precisely the event that needs it.

**DNS.** Every WIRE runs dnsmasq as a caching forwarder pointed at the root's
fabric address; the root forwards upstream and is authoritative for the site
domain. Two-tier caching, and it means a WIRE's own resolution keeps working
during a root transition.

**Guard.** A WIRE observing `serving_dhcp` from any WIRE other than the current
root raises an immediate alert. This is a network-breaking condition and should
be loud, not inferred later from client complaints.

### 5.10 Fabric link authentication

Announcement frames are unauthenticated hints (§5.2) and prove nothing about the
data path, so every fabric link — wired trunk and wireless backhaul alike — is
authenticated the same way before it carries anything. One mechanism, both
transports.

**Handshake: `Noise_XX_25519_ChaChaPoly_BLAKE2s`**, run over the same ethertype
`0x8899` framing on the quarantined port, before any bridge membership exists.
No IP required, which matters because there is no IP yet.

XX rather than IK, despite IK's one fewer round trip: XX requires no prior
knowledge of the peer's static key, so known peers and brand-new unenrolled
WIREs take the identical code path. The extra message costs microseconds on a
link-up event that happens once. Between two peers on a link, the peer with the
lexicographically lower `wire_id` initiates the handshake, preventing
simultaneous-open races. Bind the Noise prologue to
`"headwire-link-1:" ‖ site_id[8] ‖ sorted (wire_id, port_ifname)` endpoint pairs
(each pair length-prefixed and ordered canonically so both ends derive the
identical prologue regardless of role), ensuring a captured handshake cannot be
replayed onto a different site or a different port.

ChaCha20-Poly1305 rather than AES: no AES-NI on these SoCs, and it is fast and
constant-time in software.

**Authorisation is a separate step from authentication.** Complete the
handshake, then check the peer's static key against `wires.signed`:

| Outcome | Action |
|---|---|
| Key in list | Bridge as trunk, tagged in `mgmt_vlan` and all site VLANs (`isolated off`) |
| Key unknown | Under `open` adoption (or an armed port), bridge `mgmt_vlan` only with `bridge link set dev <port> isolated on` and report as pending adoption; under `strict` adoption, leave quarantined until armed |
| Handshake fails | Do not bridge at all; log and alert |

Completing a handshake with an unknown peer is safe — it reveals nothing and
authorises nothing. It is also the entire wired adoption mechanism (§5.11).

**The link is authenticated, not encrypted.** Once the port is bridged, frames
flow in the clear and DSA hardware switching is fully preserved. This is the
802.1X trust model: it proves who is on the other end of the cable, and it does
not defend against passive tapping or an in-line device that forwards traffic.
Only MACsec does that, and MACsec forces every frame to the CPU, destroying
offload — most targets here (mt7530/7531, qca8k) have no MACsec engine anyway.
Offer it as opt-in for sites that want it, state the throughput cost plainly,
and never default it.

**Liveness, because carrier is not enough.** Carrier does not drop when someone
inserts a tap or swaps a device behind a media converter. Send an authenticated
heartbeat over the Noise session every 10 s; three missed heartbeats un-bridges
the port and returns it to quarantine. Rekey hourly.

**Wireless: DPP connectors.** SAE protects nothing here anymore — the backhaul
BSS uses Wi-Fi Easy Connect (DPP) key management instead of any password at all.
The HEAD is the DPP **configurator**. Every WIRE carries three things: a
`dpp_connector` (a compact JWS signed by the configurator, binding its network
access public key to a group), its `dpp_netaccesskey`, and `dpp_csign`, the
configurator's signing public key. Keys use **NIST P-384 (`secp384r1`)** —
`dpp_netaccesskey` as hex-encoded PKCS#8 DER, `dpp_csign` and
`dpp_netaccesskey.pub` as hex-encoded SPKI DER. Connectors are signed with
**`ES384`** (`typ = "dppCon"`, `kid = base64url(SHA-256(0x04 ‖ x ‖ y))` over
the uncompressed 97-byte P-384 `dpp_csign` point to match `hostap`, raw 96-byte
IEEE P1363 signature, P-384 JWK `netAccessKey`, and no `expiry` claim).

Two WIREs holding connectors from the same configurator run **DPP Network
Introduction** at association and derive a PMK directly. No password is
exchanged, and none exists.

```
# backhaul AP — identical on every WIRE, no per-peer entries
wpa_key_mgmt=DPP
dpp_connector=<this WIRE's connector>
dpp_netaccesskey=<this WIRE's private key>
dpp_csign=<HEAD configurator public key>
```

**This is O(1) per AP.** An AP validates any connector from the signature alone,
so it needs no knowledge of which WIREs exist. That eliminates the O(N²)
credential distribution that per-WIRE SAE would have required, and removes a
whole class of failure where one AP's credential list is stale relative to
another's. It also removes the ordering problem that forced a separate
credential identifier: the HEAD signs the connector at approval, over the
network access key the WIRE generated itself (§3), and it needs to know nothing
about the WIRE's Noise identity.

**Association is not bridging, over the air either.** With `wds_sta=1` hostapd
creates a per-STA 4-address netdev at association and adds it to a bridge
*itself*: `hostapd_set_wds_sta()` uses `wds_bridge` when set and otherwise falls
back to `bridge`. OpenWrt's stock wifi-scripts emit `bridge=<br>` with an empty
`wds_bridge`, so the fallback fires and a WIRE that merely completed DPP Network
Introduction is a bridge member before the handshake in this section has run.
That is §5.3's quarantine rule violated over the air, and it is silent.

The backhaul AP therefore sets **neither `bridge` nor `wds_bridge`**, leaving
hostapd to create the netdev and bridge nothing. `headwire-fabric` takes the
station event, runs the Noise handshake over the new netdev — a raw `0x8899`
socket, exactly as on a quarantined wired port — and adds it to `br-fabric` only
on an authorised result. The authorisation table above applies unchanged.

Pending STAs are never bridged to *each other*. A shared quarantine bridge is
the obvious simplification and it is wrong: it hands two unenrolled units an L2
path between them, which is precisely what quarantine is for.

**Connectors are issued without expiry**, deliberately, and for the same reason
there is no X.509 (§3): validating an expiry needs a clock, these devices have
no RTC, and a WIRE that has been in a cupboard for eighteen months must still
join. The consequence is that DPP alone cannot revoke.

That is acceptable because DPP is not the authorisation layer. The split is:

| Layer | Grants | Revocable without a clock |
|---|---|---|
| DPP connector | Association to the backhaul BSS | No |
| Noise + `wires.signed` | Bridging into the fabric | Yes |

A revoked WIRE with a still-valid connector can associate and reach nothing —
the same **pending** state as an unknown peer. To stop it consuming airtime and
association slots, the HEAD also pushes revoked MACs to `deny_mac_file` on
backhaul APs. That list is O(revoked), not O(N), and is a tidiness measure
rather than a security boundary.

Note this applies to the **backhaul SSID only**. Client SSIDs are unaffected and
keep normal PSK or SAE, since their credentials are user data. 802.11r is a
client-side feature (§7.2) and does not interact — the backhaul link does not
use fast transition, because re-parenting is a heavier event than a roam anyway.

A hot-standby STA (§5.4) maintains its Noise session while unbridged, so failover
remains a single bridge-add and stays sub-100 ms.

**WIRE list distribution and revocation.** The HEAD pushes
`wires.signed` — a monotonically versioned list of
`(wire_id, static.pub, flags)`, signed Ed25519. WIREs reject a version lower
than the one they hold, which prevents rollback.

The file format, which the HEAD's registry and the device daemons must agree
on byte for byte:

```
wires.signed, format 1, big-endian:
  "HWWS" ‖ format u8 = 1 ‖ pad u8[3] ‖ site_id u8[8] ‖ version u64
  ‖ count u32 ‖ count × ( wire_id u8[6] ‖ flags u16 ‖ static.pub u8[32] )
  ‖ Ed25519 signature over every preceding byte
```

Entries are sorted by `wire_id`, so issuance is deterministic. `flags` is
reserved and zero. The signature covers the literal serialized bytes — a
consumer verifies first and parses second, so there is no canonical-form
question — and it covers `site_id`, so a signed list cannot be replayed onto
a different site. `heads.signed` (§7.4) is the same container with magic
`"HWHS"` and entries `( head_id u8[6] ‖ static.pub u8[32] ‖ len u16 ‖
endpoint )`. The list carries no secrets —
DPP moved credential material out of it — so WIRE-to-WIRE relay is free, and the
Ed25519 signature is what makes relaying safe without trusting the relay.

Revocation is deleting a line and bumping the version. Because the list is
signed rather than merely transported securely, any WIRE can relay it: WIREs
advertise `wires_version` in their announcements and link heartbeats, and a WIRE
seeing a higher version than its own requests the list from that peer over the
established Noise session (`WiresRequest` / chunked `WiresChunk` frames sized to
1200-byte payloads so transfers fit within standard Ethernet MTU, verified
atomically before persistence). **Revocation therefore propagates across the
fabric with the HEAD down**, which matters, since the HEAD being unreachable is
a plausible correlate of the incident that motivated the revocation.

### 5.11 Adoption

Wired adoption falls out of §5.10 with no separate enrollment protocol:

1. New WIRE boots, generates its X25519 static *and its DPP network access key*
   (§3), begins announcing.
2. Adopted neighbour handshakes, finds the key unknown, bridges **mgmt VLAN
   only**, and reports the pending WIRE — key fingerprint, `wire_id`, observed
   port — to the HEAD over its own session.
3. Admin approves, matching the fingerprint against the device label.
4. HEAD issues `wires.signed` v(n+1); it propagates by push and by gossip.
5. Neighbour re-evaluates, promotes the port to a full trunk.
6. New WIRE reaches the HEAD and receives its config.

The pending state is a deliberate trade: an attacker with physical access to a
trunk port gets mgmt-VLAN L2 access and nothing else — no site VLANs, no
HEAD session, since their key is not enrolled. Rate-limit the mgmt VLAN
and keep nothing else on it. Sites wanting more can set adoption policy to
`strict`, where a pending peer gets no bridging at all and an operator must arm
the port from the HEAD first. Default is `open`, because it preserves
zero-touch and the residual exposure is small.

**Once adopted, a WIRE goes anywhere.** Approval is when the HEAD signs a
connector over the network access public key the device generated for itself,
and `identity/` survives sysupgrade (§3), so a WIRE adopted over a cable can be
unplugged and re-sited anywhere in the backhaul tree. Association, Noise
handshake, config — all of it works from then on with no cable and no reflash.
This is the ordinary lifecycle, and it needs no credential pre-propagated and no
build-time step.

**A never-cabled WIRE is the exception.** Images are stateless (§3), so a unit
that has never been on the fabric holds no connector, cannot associate, and
cannot be reached over the air to be given one. First contact is one of:

- **A cable, once.** §1 is wired-first; this costs one patch lead at
  commissioning and nothing afterwards.
- **Over-the-air DPP**, below, bootstrapped by QR code or PKEX, for sites that
  cannot cable a unit even once.

A useful side effect of images carrying nothing: a unit stolen in transit
arrives with no credentials at all, not even RF association.

**Over-the-air DPP** covers both the never-cabled case and re-adopting a WIRE to
a different HEAD without reflashing. The HEAD runs as DPP **Controller** and
WIREs act as **Relays**, tunnelling DPP frames from the enrollee over their
existing sessions — the Controller/Relay split added in DPP R2 maps onto the
HEAD/WIRE split exactly. Bootstrapping is by QR code or PKEX.

PKEX uses a code both sides know. It is bounded — the code authorises one
bootstrap exchange, not fabric membership, and the WIRE still lands **pending**
until its identity key is approved — but QR is the better default where someone
is physically present anyway, since the enrollee's own bootstrapping key is what
gets scanned and nothing is shared.

### 5.12 Addressing

Headwires is **IPv6-native**. Infrastructure addressing is ULA, derived rather
than configured; client networks are dual-stack with global IPv6 from upstream
prefix delegation; IPv4 is a compatibility layer for clients, and the
infrastructure itself never depends on it.

**The site ULA prefix is derived from `site_id`.** RFC 4193 wants a
pseudorandom 40-bit global ID — a domain-separated `BLAKE2s` over `site_id`
is exactly that (same derivation discipline as the backhaul SSID, §5.4),
giving `fdXX:XXXX:XXXX::/48`. Every WIRE computes it from the seed, nothing
configures it, and two sites sharing a broadcast domain derive different
prefixes. Each VLAN's ULA subnet is `<site-prefix>:<vlan-id>::/64`.

**Management addressing needs no protocol at all.** A WIRE's management
address is `<site-prefix>:<mgmt-vlan>::<wire_id>/64` — the 48-bit `wire_id` is
the interface identifier. Fully deterministic: no DHCP on the management VLAN,
no pool, no lease state, no dependency on the root election for a WIRE to be
reachable, and the HEAD can compute any WIRE's address from the peer list
alone. The management VLAN carries no IPv4.

**Client networks get three address families, in order of authority:**

- **Global IPv6 via prefix delegation**, on by default. The gateway requests a
  prefix on its WAN (DHCPv6-PD), subdivides per VLAN, and the elected root
  serves RAs and DHCPv6 per VLAN — role-gated exactly like DHCPv4 (§5.9).
- **ULA**, always present, from the derived /48. Local traffic and DNS keep
  working when the upstream — and its delegated prefix — is down.
- **IPv4** for compatibility: each VLAN's subnet defaults to
  `10.x.y.0/24` with `x.y` derived from `BLAKE2s(site_id ‖ vlan-id)`, and
  intent may override it where a site must interoperate with existing
  numbering. Derived defaults collide with nothing on-site by construction;
  cross-site collisions do not matter because sites are separate L2 domains.

**VLANs are optional.** A site with no declared VLANs is a valid site: one
implicit `lan` network (VLAN 1 internally — an implementation detail the
operator never sees), all access ports untagged into it, SSIDs bound to it,
one zone with internet access. Declaring a first VLAN later is additive, not a
migration. The management VLAN exists in both shapes and is invisible in both.
Creating a network is: name it, done — subnetting, addressing and firewalling
all follow from derivation and defaults, and every derived value can be read
back but none of them ask to be chosen.

### 5.13 Multi-uplink WAN, untrusted upstreams, and encrypted DNS

A gateway WIRE declares either the single-port shorthand `wan_port` (one
Ethernet DHCP/DHCPv6-PD uplink) or an ordered `uplinks` list; the two are
mutually exclusive. Each uplink specifies a lowercase UCI label, transport kind,
and device:

- **`ethernet`** — DHCPv4 plus DHCPv6-PD (`<name>6`) on a wired port.
- **`pppoe`** — PPPoE with operator credentials plus DHCPv6-PD (`reqprefix '56'`).
- **`wifi_sta`** — a client STA vif (`mode 'sta'`) on the matching radio band
  (`2g`, `5g`, or `6g`), bound to `<name>` for DHCPv4/DHCPv6. Supports
  `psk2`, `sae`, `sae-mixed`, or open `none` (passphrase omitted/empty), plus
  an optional `bssid` MAC pin (`XX:XX:XX:XX:XX:XX`).
- **`cellular`** — a ModemManager dual-stack interface (`iptype 'ipv4v6'`) on a
  sysfs USB path (`/sys/devices/...`), with optional `apn` and defaulting to MTU
  `1280`.

Metrics default to `20, 30, 40, ...` in list order unless overridden. When more
than one uplink is declared, the renderer pre-stages `gateway/mwan3` with
deterministic `failover_v4` and `failover_v6` policies ordered by metric. Any
uplink may attach CAKE SQM (`layer_cake.qos`, default overhead `40`), rendered
into `gateway/sqm`.

**Untrusted upstreams and captive-portal mode.** Marking an uplink `untrusted`
isolates client zones from the upstream's private address space (hotel, café,
or venue networks). On `gateway/firewall`, after any site-peering
leak-prevention rules (§5.14), the gateway allows TCP `80` and `443` to
RFC 1918, CGNAT (`100.64.0.0/10`), link-local, and ULA (`fc00::/7`,
`fe80::/10`) destinations for captive-portal login, and rejects all other
traffic to those ranges on `wan`. Toggling `captive_portal: true` on a
`wifi_sta` uplink emits `Allow-LAN-to-captive-portal-<zone>-v4` (TCP/UDP `53`,
`80`, `443` to RFC 1918, CGNAT, and `169.254.0.0/16`) before those reject
rules and omits `option noresolv '1'` on `gateway/dhcp` so upstream DHCP DNS
resolves captive-portal domains while signing in.

**Encrypted upstream DNS.** A site may declare `site.dns` with one or more
DNS-over-HTTPS (`https://...`) upstreams and an optional `force_intercept` flag.
The renderer emits `gateway/https-dns-proxy` (binding local resolvers on
`127.0.0.1` ports `5053`, `5054`, ..., with `force_dns` intercepting LAN TCP/UDP
`53` and `853` when enabled) and configures `gateway/dhcp` (`dnsmasq`) with
`noresolv '1'` forwarding to those loopback ports.

### 5.14 Opt-in site-to-site L3 mesh via Tailscale

Site-to-site connectivity between independent Headwires sites is opt-in and
layered strictly above the local fabric via native Tailscale (`intent.tailscale`).
Each site remains an independent L2 domain with its own derived ULA `/48` and
IPv4 subnets (§5.12); peering routes L3 prefixes between gateways without
stretching broadcast domains.

When enabled, the renderer emits:

- **`config/network`** — an unmanaged `tailscale` interface bound to
  `tailscale0` (omitted from the bootstrap config).
- **`gateway/tailscale.json`** — deterministic gateway parameters advertising
  the site's derived ULA `/48` and every LAN IPv4 subnet, optional `auth_key`
  for unattended first-boot `tailscale up` (never logged), `advertise_exit_node`,
  `ssh`, `accept_routes` (defaulting `true`), `policy_rule_pref: 500`, and
  `bypass_fwmark: "0x80000/0xff0000"`. When `tailscale.json` exists and
  `tailscaled` is not ready at boot, `headwire` retries reconciliation every
  5 s up to 12 times (60 s) in the background, and exposes `headwire.tailscale`
  `status` on ubus (`backend_state`, `auth_url`, `tailscale_ips`, `hostname`,
  or `backend_state: "Unavailable"`).
- **`gateway/firewall`** — a `tailscale` zone (`masq`, `masq6`, `mtu_fix`),
  bidirectional forwardings with each peer's `allowed_zones` (all LAN zones when
  empty), and `Reject-LAN-to-sites-via-upstream` rules (IPv4 and IPv6) blocking
  every peered site's CIDRs on `wan` so inter-site traffic never leaks to an
  upstream if the tunnel drops.
- **`gateway/mwan3`** — when multi-uplink failover is active, `ts_bypass_udp`
  and `ts_bypass_tcp` (`family 'ipv4'`, `100.64.0.0/10`) plus
  `ts_bypass_v6_udp` and `ts_bypass_v6_tcp` (`family 'ipv6'`,
  `fd7a:115c:a1e0::/48`) route Tailscale traffic via the `default` policy;
  `headwire-apply` flushes stale `ip`/`ip6` `mangle` nftables tables before
  `reload_config` when updating `/etc/config/mwan3`.
- **`gateway/dhcp`** — split-DNS `server` entries forwarding `tailnet_domain` to
  `100.100.100.100` and each peer's `dns_domains` to its `dns_servers`.

---

## 6. Management plane

### 6.1 Transport

`Noise_XX_25519_ChaChaPoly_BLAKE2s` over TCP on the management VLAN. Same
handshake, same key material, same library as fabric links (§5.10) — one crypto
implementation in the image and one identity system, not two.

- **Device dials out.** The HEAD may be remote or behind NAT, and a
  dialling device works from anywhere on the fabric. The session is
  bidirectional once established, so the HEAD can still issue requests.
- **The agent talks only to HEAD keys it holds** — from the seed at adoption,
  then from `heads.signed` as membership changes. With a cluster (§7.4) the
  device holds one session per member and treats them identically; it has no
  notion of which one is leader and never acquires one.
- Device presents its static; HEAD checks it against the adopted set.
- 25 s keepalive for liveness and NAT binding; rekey hourly; reconnect with
  exponential backoff, base 1 s, capped at 60 s.
- Framing is length-prefixed Noise transport messages. Nothing else — no TLS
  record layer, no ASN.1, no certificate chain.

The concrete values both ends implement:

- **Port 7788** on the HEAD's management ULA.
- **Prologue** `"headwire-mgmt-1:" ‖ site_id[8]` (§5.2's 8-byte form) — binds
  the handshake to the protocol revision and the site.
- **Framing** is `u16 length, big-endian` before every Noise message,
  handshake and transport alike.
- **Inside the session**, every plaintext starts with one type byte:
  `0x00` data (the multiplexed ubus stream, §6.2), `0x01` ping, `0x02` pong,
  `0x03` rekey. A rekey frame means the sender rotated its sending key;
  the receiver rotates its receiving key on receipt. Each direction rekeys
  independently on its own hourly clock — no negotiation.
- **Three missed keepalive intervals** close the session, the same
  missed-count shape as §5.10's fabric heartbeat.
- A frame that fails to decrypt closes the session. There is no skip-and-
  continue: a desynced or tampered stream is not this session anymore.
- An unknown static completes the handshake and is then refused — no
  session, and no pending report either, because adoption reports travel
  through neighbours (§5.11), never through a direct dial.

Why not WireGuard: it is an encapsulating L3 overlay riding on the very fabric
the WIRE is responsible for forming, and it brings a second identity system
alongside the one fabric links already need. Why not X.509 mTLS: it is a layer
*up* from WireGuard, not down — more userspace parser surface, plus the RTC
problem described in §3.

Both ends share one implementation in **`headwire-proto`** (`proto/src/noise.rs`,
built on `snow`): protocol constants, X25519 keypairs, BLAKE2s `wire_id`/
`site_id8`/prologue derivation, framing, and `Noise_XX_25519_ChaChaPoly_BLAKE2s`.
`headwire` uses the synchronous initiator directly; `head` wraps the same
constants and `snow` state machine in its async responder. Both roles live in
the same protocol crate: `headwire` initiates (§6.1), and the fabric daemon
responds (§5.10).

The two binaries are tested end-to-end against each other on every
`test/interop/run.sh` run — `headwire --agent-only` against the HEAD gateway, covering
the handshake, the pin check, data frames, ping/pong, rekey, byte relay, and
real `ubusd` object invocation. Byte agreement is guaranteed by the shared
crate and verified by the suite.

### 6.2 Control protocol

`ubus` multiplexed over the Noise session. No custom RPC protocol at all.

The agent implements that literally: each session's data channel is **one
ubusd client connection, relayed byte for byte**. The agent opens a unix
connection to ubusd when a session comes up and shovels bytes both ways; it
parses nothing, and the HEAD speaks the ubus wire protocol end to end. Every
management operation — config apply, the §6.4 confirm, subscriptions — is a
plain ubus call with the HEAD as the client, so the agent has no message
vocabulary that could drift. If ubusd hangs up, the session restarts to get a
fresh connection.

Because the device dials out, there is **no inbound listener anywhere on the
WIRE**.

**Subscribe, don't poll.** `ubus subscribe` on `network.interface`, `hostapd.*`,
and `headwire.fabric` gives event-driven link, station, and topology updates.
On session connect, the HEAD pushes the latest `wires.signed` via
`headwire.fabric update_wires`, pulls any queued `pending` peers, and subscribes
to `headwire.fabric` notifications (`pending_wire`, `port_change`,
`role_change`, `wires_updated`, `alert`). Operator actions such as arming a port
under `strict` adoption (`headwire.fabric arm_port`) and querying live fabric
state (`headwire.fabric status`, `reload`) travel over the same ubus tunnel.
Polling a few hundred WIREs for station lists will melt the HEAD and the airtime
alike.

### 6.3 Config application

The HEAD renders complete `/etc/config/*` file contents and ships a
tarball. The device swaps atomically. No merging, no diffing, no per-device
state worth preserving — wholesale replacement is only safe because of the
watchdog below, and it is much simpler than incremental UCI transactions.

Tarball layout:

```
config/            → /etc/config, wholesale
gateway/           → /etc/headwire/gateway, the pre-staged rulesets (§5.9)
bootstrap/config/  the bootstrap-only config, held for §6.4
manifest.json      generation number, wire_id, per-file sha256
```

The bootstrap-only config is the same render with every operator decision
removed: the fabric bridge with the management VLAN alone, the management
address, the radios with no SSIDs, the mgmt firewall zone, the fabric daemon's
site settings and no port profiles. It rides in every generation so that the
WIRE always holds a current one, including before anything was ever confirmed.

The manifest is what §9's drift detection compares: rendering is
deterministic — same intent, same WIRE, same hardware, same bytes — so config
drift is a hash mismatch, not a diff.

Rendered config carries only operator decisions and the anchors runtime state
attaches to. Bridge port membership, uplink choice, gateway role and backhaul
vifs never appear in it; those are the fabric daemon's, because they must keep
working with the HEAD unreachable.

### 6.4 Commit-confirm watchdog

The one piece that must be local, independent of the tunnel, and independent of
the HEAD.

```
/etc/headwire/config/
  gen/<n>/     unpacked generations
  running      -> gen/<n>, currently applied
  lastgood     -> gen/<m>, last confirmed-working
  candidate    -> gen/<k>, staged
  bootstrap    -> gen/<b>/bootstrap, the bootstrap-only config held
/etc/headwire/bootcount   persistent
```

The three names are symlinks rather than directories. A three-way directory
rename has no atomic form, and a power cut partway through one leaves a device
with no config at all; `rename(2)` over a symlink is atomic, so a reader sees
either the old generation or the new one and never nothing. Generations with
nothing pointing at them are pruned — no retention count, because there is no
defensible value to pick for one (invariant 5) and reachability answers the
question exactly.

Apply sequence:

1. Stage into `candidate/`.
2. Copy `running/` → `lastgood/`.
3. Swap `candidate/` → `running/`, apply, reload services.
4. Arm a 90 s procd timer, touch `/var/run/headwire.pending`.
5. Agent confirms (below) → clear pending, disarm.
6. Timer expires → restore `lastgood/`, reload, reboot if reload fails.

`bootstrap` moves on each confirm to that generation's own `bootstrap/`
subtree. On the first apply a WIRE ever takes there is no running generation
and nothing confirmed, so `lastgood` and `bootstrap` both point at the
candidate's own subtree; a generation that arrives without one, with nothing
held, is refused rather than applied with nowhere to roll back to.

**The confirm is one-way, and absence is the trigger.** `headwire` registers
`headwire.safety` on ubus (`apply`, `confirm`, `status`) and the watchdog never
calls out to anything or reads agent session state. The HEAD calls `confirm` —
a plain ubus call over the re-established session, which the agent thread
relays like any other byte (§6.2); the agent holds no confirmation logic at all
and cannot be wrong about it. The watchdog does not ask the agent whether the
tunnel is up and does not inspect its threads — it waits to be told over ubus,
and rolls back if it is not.

That direction and `HW_PENDING`-on-respawn make the unified binary fail-safe.
A severed transport, a wedged ubusd, and a HEAD that never acks all expire the
90 s timer and roll back. If `headwire` itself crashes or is OOM-killed inside
a confirm window, `procd` respawns it, `boot_sequence()` runs before any
network or agent activity, sees `/var/run/headwire.pending` still on disk, and
rolls back to `lastgood` immediately. The failure mode is a spurious rollback
to a config that was actually fine, which costs at most 90 s and is always
recoverable. The inverse arrangement — the watchdog satisfying itself by
observing transport state — makes it depend on the thing it exists to recover
from, and its failure mode is a device that stays broken.

The confirm expresses **the HEAD's judgment**, never the agent's liveness —
which the relay design makes structural: only the HEAD can originate the call,
and an agent that dials out successfully under a config that has broken
everything else confirms nothing, which is exactly the case commit-confirm
exists to catch.

Boot-loop recovery, because a bad config can reboot rather than merely
disconnect:

- Increment `bootcount` at boot; five minutes of uptime clears it. What is
  measured is that the device did not reboot, so the clear needs nothing from
  the HEAD: a counter that waited for a confirm would walk a site whose HEAD is
  down to bootstrap-only config one power cut at a time, and the site must run
  with the HEAD unreachable (invariant 1). The clock is uptime, not time since
  the watchdog started, so a respawn inside the five minutes does not restart
  it. A config that reboots the device later than that is caught by neither
  the counter nor the confirm window.

  The increment is per boot, not per daemon start, or a crash-looping watchdog
  would drive itself through both thresholds and revert a blameless config.
- `bootcount > 3` → revert to `lastgood/`.
- `bootcount > 5` → revert to bootstrap-only config: fabric formation and
  tunnel, nothing else. The WIRE comes back reachable and unconfigured, which is
  always recoverable.

### 6.5 Discovery

Management-plane discovery is **DNS-SD over mDNS**, the same shape as
Matter's operational discovery, and scoped the same way: it runs on an
already-formed network. Fabric formation stays on §5.2's L2 announcements —
quarantined ports have no bridge membership and no IP, and multicast across
an unauthenticated port is what quarantine exists to prevent. The two layers
do not blur.

**Every HEAD advertises `_headwire._tcp` on the management VLAN**: instance
name is the `head_id`, port is 7788, TXT carries `site=<site_id8 hex>` and
`id=<head_id hex>`. The `site` key is a discriminator for co-located sites,
exactly like the announcement field (§5.2) — not a secret and not
authentication.

**Discovery is a hint, never trust.** The agent merges discovered candidates
with the endpoints it holds from the seed and `heads.signed`, and dials all
of them (§7.4); the pinned HEAD statics decide which sockets are real. A
forged advertisement can point a WIRE at a socket that fails its handshake,
and nothing more — the same standing §5.2's announcements have, applied at
the IP layer.

What this buys, concretely: **`head_endpoints` in the seed becomes optional
when the HEAD is on-site.** A seeded first WIRE finds its HEAD with no
address in the seed at all; `heads.signed` then carries the endpoints
forward. Remote and NATed HEADs still need seeded endpoints — mDNS is
site-local by nature, and that limit is inherent, not a gap.

**WIREs advertise nothing.** There is no inbound listener anywhere on a WIRE
(§6.2), an mDNS responder is a listener, and nothing needs to find a WIRE —
management addresses are derived (§5.12), so the HEAD computes every WIRE's
address from the peer list alone.

Device-side resolution uses **umdns**, OpenWrt's own mDNS daemon, which the
agent queries over ubus — no new resolver code on the device. The HEAD's UI
is advertised as `_http._tcp` (`headwires.local`) so an operator's browser
finds it without being told an address; which networks the UI listens on is
settled with the UI itself (§7).

---

## 7. HEAD

Single static Rust binary, embedded UI, SQLite in WAL mode (via `rusqlite`).

**Where it runs.** x86 box, Pi, NAS, container — or a router with resources to
spare. A GL.iNet MT6000 or a Mikrotik with a container runtime is comfortably
above the line.

"Can it run a container runtime" is the proxy used for *enough resources*,
because it happens to bundle the right things: about a gigabyte of RAM, a real
writable filesystem, and storage that is not raw NOR flash. It is a proxy, not
a requirement. The HEAD is a single static binary and does not run *in* a
container unless someone wants it to — containers are a supported deployment
strategy, not the mechanism. Judging a router by its container support and then
not using containers on it is deliberate: the capability is a convenient
shorthand for a hardware class, and nothing more.

| Subsystem | Responsibility |
|---|---|
| Device gateway | Noise session termination, ubus client, subscriptions |
| Key registry | WIRE static keys, adoption approval, `wires.signed` issuance and signing |
| Intent store | Sites, SSIDs, VLANs, zones, port profiles — generation-numbered |
| Renderer | Intent → complete UCI file set per WIRE |
| ASU client | Image builds via upstream ASU, cached by release, target, profile and package set |
| Consensus | Raft membership, leader election, intent replication (§7.4) |
| RF planner | Channel and power assignment |
| Upgrade orchestrator | Topology-ordered waves |
| Telemetry | Event ingest, drift detection, alerting |

**Availability.** HEAD down means management stops, not networking. WIREs
run their last-applied config indefinitely and the fabric re-forms without it.
This is a hard invariant, not an aspiration — it is why §4 splits the way it
does.

Every intent change is a new generation with a full audit trail, which makes
whole-network rollback a single operation rather than a recovery project.

### 7.1 RF planning

Inputs come from `headwire.wifi survey` over ubus, aggregated across all WIREs:
`iw dev <if> survey dump` for per-channel active/busy time (`busy_pct`) and
noise floor, and un-deduplicated `iwinfo <dev> scan` for neighbour BSSIDs,
channel, band, and RSSI (preserving duplicate SSIDs and hidden BSSs). No single
AP can do this, which is most of the argument for a HEAD at all.

Country-aware channel pools and widths:

| Radio role | Band | Pool & width |
|---|---|---|
| Backhaul (non-DFS only) | `2g` | `[1, 6, 11]` (`HT20`) |
| Backhaul (non-DFS only) | `5g` | `[36, 149]` (`VHT80`) in UNII-3 countries (`US`, `CA`, `IN`, `AU`, `NZ`, `SG`, `CN`, `TW`, `KR`, `BR`, `MX`, `MY`, `TH`, `VN`, `HK`, `PH`, `SA`, `AE`, `ZA`); `[36]` (`VHT80`) elsewhere |
| Backhaul | `6g` | PSC `[5, 21, 37, 53, 69, 85, 101, 117, 133, 149, 165, 181, 197, 213]` (`HE80`) |
| Client | `2g` | `[1, 6, 11]` (`HT20`) |
| Client | `5g` | UNII-3 `[36, 149]` (`VHT80`) + DFS `[52, 100, 116, 132]` (`VHT80`) in UNII-3 countries; `[36]` (`VHT80`) + DFS `[52, 100, 116, 132]` (`VHT80`) + UNII-1 fallback `44` (`VHT40`) elsewhere |
| Client | `6g` | PSC `[5, 21, 37, 53, 69, 85, 101, 117, 133, 149, 165, 181, 197, 213]` (`HE80`) |

Order matters:

1. **Backhaul channel first**, if meshing is on anywhere in the site. A
   single-radio backhaul means a WIRE's STA and its own `bh-ap` share a channel,
   so the entire backhaul tree sits on one channel per site. Non-DFS only —
   radar detection on a backhaul link takes down the fabric, not just an AP. The
   selected channel is rendered as `option backhaul_channel` in
   `config/headwire` on meshing WIREs and applied by `headwire-wifi` when
   `headwire-apply` calls `headwire.backhaul reload`.
2. **Client radios** planned around it, greedy in descending peer-adjacency
   degree weighted by survey `busy_pct`, noise floor, external interference
   (ignoring site-owned client BSSIDs and backhaul MACs), and
   co-channel/overlap penalties between adjacent and non-adjacent WIREs.

**TX power targets and peer-RSSI step-down.** Base targets are `14` dBm on `2g`
and `20` dBm on `5g`/`6g`. Client radios step down based on the strongest
observed peer WIRE RSSI on the same band: `2g` steps to `12` dBm at `>= -75` dBm
and `11` dBm at `>= -65` dBm; `5g`/`6g` step to `17` dBm at `>= -75` dBm and
`15` dBm at `>= -65` dBm. Backhaul radios hold base TX power.

**Stability and cadence.** Unforced re-plans apply `HYSTERESIS_SCORE = 150`:
an already-assigned radio keeps its current channel unless the best alternative
improves its score by at least `150`. Re-plan runs nightly at `03:00 UTC`
(`NIGHTLY_REPLAN_HOUR_UTC = 3`), not continuously — continuous re-planning means
continuous client disruption.

**Persistence, CLI, and HTTP API.** Telemetry snapshots and monotonically
versioned plans persist in SQLite WAL (`rf.db`). `head rf status` and
`head rf plan [--device <path>] [--force]` inspect or run the planner offline.
`GET /api/rf` returns the latest plan, stored telemetry, and a redacted
`roaming_summary` (omitting `r0kh`/`r1kh` key strings). `POST /api/rf/replan`
accepts an optional `{ "force": bool }` body, polls `headwire.wifi survey` on
connected WIREs, saves a new plan version when assignments change, and
reconciles connected WIREs at the current intent generation via
`reconcile_epoch`.

### 7.2 Roaming

The headline feature, and the thing that is genuinely unmanageable by hand.

Each client BSS receives a deterministic locally-administered unicast
`client_bssid` derived from `BLAKE2s("hw-bssid:" ‖ wire_id ‖ ":" ‖ radio_name ‖ ":" ‖ ssid_name)`
(rendered as `option macaddr`).

- **802.11r** FT, one 4-lowercase-hex `mobility_domain` per SSID per site,
  derived from `BLAKE2s("hw-mdid:" ‖ site_id ‖ ":" ‖ ssid_name)`.
  `r0kh`/`r1kh` lists are O(N²) config — every AP needs an entry for every other
  AP. Generated and pushed on any membership change (including hardware or
  degraded-state changes via `reconcile_epoch`). `ft_psk_generate_local '0'`,
  `ft_over_ds '0'`, `reassociation_deadline '20000'`, explicit keys, and
  `nasid '<wire_id>'`. Each ordered `(r0_wire_id, r1_wire_id)` pair gets a
  unique 128-bit (32 lowercase hex char) key derived via
  `BLAKE2s("hw-ft-key:" ‖ ft_master ‖ ":" ‖ site_id ‖ ":" ‖ ssid_name ‖ ":" ‖ r0_wire_id ‖ ":" ‖ r1_wire_id)`
  from the controller's 32-byte `ft.key` (`0600`, zeroized on drop).
  `wpa_key_mgmt` maps per security mode: `FT-PSK WPA-PSK` (`psk2`),
  `FT-SAE SAE` (`sae`), or `FT-PSK WPA-PSK FT-SAE SAE` (`sae-mixed`).
- **802.11k** — `ieee80211k '1'`, `rrm_neighbor_report '1'`,
  `rrm_beacon_report '1'`. The neighbour list per AP is the same O(N²)
  generation problem as `r0kh`/`r1kh`: each `list rrm_neighbor` entry encodes
  `<peer_bssid>,<ssid_hex>,<nr_26hex>` where `<nr_26hex>` is the 13-byte IEEE
  802.11 Neighbor Report element body (6-byte BSSID, 4-byte LE BSSID
  Information, 1-byte Annex E operating class, 1-byte channel, 1-byte PHY type)
  for every peer BSS on the same SSID.
- **802.11v** — `ieee80211v '1'`, `bss_transition '1'`, paired with
  `config/usteer` on `mgmt` (`ipv6 '1'`, `local_mode '0'`, `syslog '1'`,
  `assoc_steering '1'`, `band_steering_interval '120000'`,
  `band_steering_min_snr '-60'`, `roam_scan_snr '-65'`,
  `roam_trigger_snr '-70'`, `roam_scan_interval '10000'`, `min_snr '-80'`,
  `signal_diff_threshold '10'`), listing client SSIDs (`ssid_list`) and the
  management ULA addresses (`peer_addr`) of non-degraded peer WIREs. WIREs below
  the 64 MiB RAM degraded threshold (§2.3) omit `config/usteer` and are
  excluded from peers' `peer_addr` lists, while retaining full 802.11r/k/v in
  `config/wireless`.

The three are a set. 11k without 11v gives clients information they won't act
on; 11v without 11r makes the transition it requests expensive enough that
clients ignore the hint. Ship all three or the feature doesn't land.

**One generator, all outputs.** `head/src/rf/roaming.rs` computes
`r0kh`/`r1kh` pairs, 802.11k `rrm_neighbor` entries, and `config/usteer` peer
lists from one site membership view and one trigger, rather than independent
code paths that can disagree about who is in the site.

Note the backhaul is *not* on this list: DPP connectors are validated by
signature, so backhaul AP config is O(1) and does not regenerate on membership
change at all (§5.10). Only client-facing roaming state scales quadratically.

### 7.3 The HEAD on a WIRE

A capable router can be both a WIRE and a HEAD. This is not a special mode and
needs no separate image — the HEAD binary runs alongside the agent on a device
that is otherwise an ordinary managed unit.

It looks circular and is not, for one reason: **the fabric already forms with
the HEAD unreachable**. Port roles, uplink election, the claim protocol, parent
selection and link authentication are all local, so a HEAD living inside the
fabric it manages depends on nothing that depends on it. Every argument for
that property was made before this deployment existed; this is the case that
collects the dividend.

The interesting failure is self-inflicted: the HEAD pushes a config to the WIRE
hosting it and severs its own reachability. §6.4 handles it without knowing
anything special is going on. No confirm arrives — it cannot, the HEAD just cut
its own path — the 90 s window expires, `lastgood` is restored, and the HEAD
comes back. A co-hosted HEAD is if anything *better* protected than a remote
one, because the config that breaks it and the watchdog that reverts it are on
the same device.

**What a router-hosted HEAD cannot do is build images**, and it never needs
to: the builder is ASU, driven over HTTP (§3). Images are stateless and seeds
travel over the fabric or the sysupgrade archive, so the HEAD's whole build
path is requesting a cached image from a server that is elsewhere — nothing
about it strains the hardware class §7.3 is about.

Two consequences worth stating rather than discovering:

- **Flash wear.** SQLite in WAL mode plus a Raft log (§7.4) on eMMC is a
  different proposition from the same thing on an SSD. Intent changes are rare
  and telemetry is deliberately not replicated, so the write rate should be
  low — but "should be" is doing work there, and §12 carries it.
- **OOM ordering.** §2.4 orders the kills on a WIRE. A co-hosted HEAD is a
  large resident process on that same WIRE and has to take its place in that
  order, below `headwire` and below the fabric daemon. A device that
  OOM-kills its own fabric to keep a management UI alive has the priorities
  exactly backwards.
- **First-boot and offline local UI.** In unified mode without an explicit
  seed path, `headwire` waits for `bootstrap.json` (checking every 5 s) so a
  co-hosted HEAD can bootstrap the local agent without a restart. The daemon
  also exposes `headwire.wifi.scan` over ubus (wrapping `iwinfo` with
  `(ssid, band)` deduplication) and `headwire.tailscale.status` (§5.14).
  Running `head serve --http <addr>` serves an embedded local UI and JSON API
  (`/`, `/api/status`, `/api/setup`, `/api/wifi/scan`, `/api/wifi/join`,
  `/api/wifi/captive-portal`, `/api/tailscale`, `/api/uplinks/cellular`) so a
  single-router deployment can be initialized (generation 1) and operated —
  upstream Wi-Fi STA joining, captive-portal toggling, Tailscale enrollment and
  status, and cellular uplink management — with zero SSH or CLI steps.
- **Zero-touch co-hosted HA boot.** `headwire-head.init` (`START=50`) waits
  for `headwire` to generate `static.pub`, derives a deterministic Raft
  `node_id` from the WIRE's `wire_id` (`head node-id`, clamped to `>= 1`) and
  management ULA advertise endpoints (`head mgmt-addr`), and selects founding
  vs. joiner mode: when `raft.db` is absent and no remote `bootstrap.json`
  exists, it writes a loopback seed, approves the local WIRE, and starts with
  `--raft-bootstrap`; when a remote `bootstrap.json` exists without `raft.db`,
  it starts without bootstrapping and waits to be assimilated; when `raft.db`
  already exists, it resumes the cluster. `head` writes the X25519 public key
  sidecar `head.pub` (mode `0644`, preserved across sysupgrade in
  `/etc/headwire/head`) beside `head.key` (mode `0600`). When `head.pub` and
  `/usr/sbin/head` are present on a router with at least 128 MiB RAM,
  `headwire.device info` reports `head_capable: true` along with `head_node_id`,
  `head_pubkey`, and (under prefixed test environments) `HW_HEAD_*` endpoint
  overrides. On connect, the Raft leader automatically assimilates any
  *approved* `head_capable` WIRE as a Raft learner without manual cluster API
  calls.

### 7.4 More than one HEAD

One HEAD is the common deployment and stays first-class. Beyond that, HEADs
form a **Raft cluster**: one leader takes writes, the rest replicate, and
leadership moves on failure without anyone being told.

**Cluster sizes are 1, 3, 5 or 7.** Even sizes (and counts outside this set)
are refused with HTTP `400` rather than discouraged: an even-sized quorum
tolerates the same number of failures as the odd size below it while adding a
node that can fail. For self-assimilating deployments, the leader scales the
voter count automatically based on approved WIRE fleet size:

- `<= 1,000` approved WIREs → target **3** voters
- `1,001–10,000` approved WIREs → target **5** voters
- `> 10,000` approved WIREs → target **7** voters

As assimilated learners catch up with the leader's Raft log (within 8 entries),
the leader promotes them in ascending `node_id` order to the largest valid odd
voter count up to the target. Additional `head_capable` routers stay as warm
non-voting learners (`change_membership(..., true)` retains learners rather
than evicting them). When an approved co-hosted WIRE is revoked, the leader
swaps a caught-up learner in to preserve quorum size — or steps down to the
largest odd voter count below the current size while keeping itself in the
quorum — before removing the revoked node from the cluster and pushing an
updated `heads.signed`.

**`openraft`** (`head/src/raft/`), with SQLite WAL-backed log and state machine
storage (`raft.db`) and HTTP inter-HEAD Raft RPCs on port `7789` (`/raft/vote`,
`/raft/append`, `/raft/snapshot`, `/raft/forward`, `/raft/add-member`,
`/raft/elect`). Clustering activates when `head serve` receives `--node-id`
(with `--raft-listen`, `--raft-advertise`, `--http-advertise`,
`--mgmt-advertise`, and `--raft-bootstrap` on the founding node). On co-hosted
OpenWrt routers, `headwire-head.init` supplies the deterministic `node_id`
from `wire_id` automatically. Founding bootstrap replicates the cluster signing
keys (`signing.key`, `dpp_csign.key`, `ft.key`) and any pre-existing
`registry`, `intent`, and `rf_plans` state so a standalone HEAD promotes
cleanly into a cluster. Consul and etcd both came up;
both are *services*, and bundling either would mean running a second daemon
in-process with its own RPC stack and dependency tree, which is not a single
static binary in any sense that matters. What is actually wanted from them is an
embedded consensus library. `openraft` provides an async Rust Raft core with
snapshotting, membership changes and pluggable network and storage traits. The
pattern of a SQLite state machine behind Raft is well-travelled; rqlite is
exactly this shape.

This is the HEAD's first external dependency of any weight, which is worth
noticing given how hard §3 works to keep the device side thin. The asymmetry is
intentional: the HEAD runs on hardware chosen for having resources, and the
constraint that governs the WIRE does not govern it.

**What is replicated, and what is emphatically not:**

| State | Replicated | Why |
|---|---|---|
| Intent — sites, SSIDs, VLANs, zones, port profiles | Yes | The durable, decision-shaped state; generation-numbered already |
| Key registry, adoption approvals, `wires.signed` version | Yes | Authorisation must not depend on which HEAD an operator happened to reach |
| RF plan | Yes | Site-wide by construction; two HEADs planning independently would fight |
| Telemetry, events, drift history | **No** | Volume, and it does not need agreement |
| Image cache | **No** | Reproducible from the cache key; replicating built images is absurd |

Pushing telemetry through Raft would turn a consensus log into an event
firehose, and consensus is the wrong tool for data nobody needs to agree about.
Instead: **every WIRE holds a session to every HEAD.** Sessions are cheap, the
device dials out already (§6.1), and a handful of sessions per WIRE (three in
a typical 3-voter site) at a few hundred WIREs is nothing. Each HEAD therefore
ingests the full event stream directly and holds complete telemetry locally,
with no replication and nothing lost when leadership moves.

**WIREs know nothing about any of this.** No leader discovery, no redirect
handling, no Raft awareness on the device — the agent dials the endpoints it
has and answers whoever asks. Only the leader issues config pushes; the others
hold their sessions open and listen. A WIRE cannot tell a leadership change
happened, which is the point: §4 keeps the device dumb, and consensus is exactly
the kind of thing that leaks into a client if you let it.

**Reads and writes.** Writes — intent changes, adoption approvals, RF plans —
forward transparently over port `7789` (`/raft/forward`) to the leader and
return once committed. Cluster membership and leadership control expose
`GET /api/cluster` (including `auto_ha`: `approved_wires`, `target_voters`,
`caught_up_learners`, and `max_voters`), `POST /api/cluster/add-member`,
`POST /api/cluster/promote-voters` (refusing even voter counts and sizes
outside `1, 3, 5, 7` with HTTP `400`), `POST /api/cluster/remove-member`, and
`POST /api/cluster/step-down` (graceful leadership handoff without dropping
WIRE sessions). Only the leader reconciles WIREs and pushes `wires.signed`,
`heads.signed`, and `deny_mac_file` updates.
Reads split: replicated state is served locally by whichever HEAD the operator
is talking to, so the UI works on any node; telemetry is local anyway. The
staleness on a follower is bounded by Raft apply latency and is invisible at
human timescales. Anything needing read-your-writes reads from the leader.

**Quorum loss is not an outage.** Lose the majority and writes return HTTP
`503`: no intent changes, no adoptions, no RF re-plans. Local reads
(`/api/status`, `/api/cluster`, `/api/telemetry`) continue returning HTTP `200`,
networking is untouched, WIREs run their last-applied config indefinitely, the
fabric re-forms without any HEAD at all, and telemetry keeps arriving at every
surviving node. This is the same degradation §7's availability note already
promised, arrived at from a different direction — a HEAD cluster that cannot
agree is exactly as harmful as no HEAD, which is to say barely.

**Cluster identity.** Each HEAD has its own X25519 static for Noise sessions;
nothing about that is shared. Membership reaches WIREs as **`heads.signed`** — a
monotonically versioned list of `(head_id, static.pub, endpoint)`, Ed25519
signed, rejected below the version already held. The leader pushes updates via
`headwire.device update_heads` (inspected via `headwire.device heads_status`),
and the agent persists `/etc/headwire/heads.signed` (preserved across
sysupgrade via `keep.d-headwire`) and immediately opens sessions to newly added
HEADs without restarting. That is deliberately the same machinery as
`wires.signed` (§5.10): it carries no secrets, so any WIRE can relay it, and
adding or removing a HEAD propagates across the fabric even while part of the
cluster is down.

The Ed25519 signing key behind both lists is **cluster-scoped and held by every
member**, established at cluster formation and replicated through Raft. This is
deliberate, and it is consistent with §3's per-WIRE credential rule: that rule
exists because a secret two WIREs share means one compromised WIRE compromises
the fabric and cannot be rotated without partitioning it. A key every HEAD
holds grants a HEAD nothing it did not already have — HEADs render all config
and approve all adoptions, so compromising one is already total — and the
cluster can rotate it by consensus without partitioning anything. Per-HEAD
signing keys would make list validation a chain rather than a signature check,
and chains want revocation, which wants a clock these devices do not have (§3).

---

## 8. Upgrades

Never the whole fabric at once, and never a parent before its children.

1. Compute tree depth from the `parent_id`, `is_root`, and `hop_count` fields
   the HEAD collects from `headwire.fabric status`.
2. Wave = WIREs at equal depth with no parent-child relationship between them.
3. Resolve firmware images for every participating WIRE (pre-staged local
   image/bundle sidecars or upstream ASU build cache plus `.sigstore.json`).
4. Verify every image's **P-384 Sigstore cosign signature** on the HEAD *before*
   staging or flashing any WIRE. A missing or invalid bundle halts the run with
   zero WIREs touched.
5. Upgrade deepest-first, gateway last.
6. Health gate between waves: WIRE reconnected (`session_seq` tracked so a
   reconnect restarts the timer), `firmware_version` matching `target_release`,
   `confirm_pending == false`, and finite fabric `path_cost`, held continuously
   for `60 s` (reconnect timeout `300 s`). Any failure halts the run without
   starting subsequent waves.

**Mandatory P-384 Sigstore cosign verification.** Both HEAD and WIRE verify
firmware images in pure Rust (`headwire-proto::cosign`) in a single streaming
pass computing SHA-256 and SHA-384 digests in O(1) memory, supporting Sigstore
Bundle v0.1/v0.2/v0.3 (`messageSignature`) and legacy cosign bundles
(`base64Signature`) with ASN.1 DER ECDSA-P384 signatures. Verification pins the
official `https://headwires.net/cosign.pub` P-384 SPKI PEM key; on a WIRE,
`/etc/headwire/cosign.pub` overrides the pinned key when present (for tests or
private signing domains).

**On-device config preservation (`keep_config=true`).** `head` invokes `flash`
with `keep_config=true` so OpenWrt `sysupgrade` preserves only the files listed
in `keep.d-headwire` (`/etc/headwire/bootstrap.json`, `/etc/headwire/identity`,
`/etc/headwire/wires.signed`, and `/etc/headwire/heads.signed`). `/etc/headwire/config/` and
`/etc/headwire/bootcount` are intentionally excluded from `keep.d-headwire`, and
the HEAD re-pushes `/etc/config/*` wholesale once the WIRE reconnects — so no
stale config generation or pre-upgrade boot counter survives a firmware upgrade.

**On-device upgrade control plane (`headwire.upgrade`).** `headwire` exposes
`headwire.upgrade` on ubus alongside `headwire.safety`:

- `stage_begin(sha256, total_size)`: refuses with `NOT_SUPPORTED` if a config
  commit-confirm window is pending, rejects sizes outside `(0, 128 MiB]`, and
  opens `/tmp/headwire-upgrade.bin.part` (`0600`).
- `stage_chunk(offset, data_b64)`: appends sequential base64-encoded chunks up
  to `256 KiB` decoded per call over the Noise/ubus tunnel while updating the
  streaming SHA-256 digest.
- `stage_finish(bundle_b64)`: verifies total size, streaming SHA-256, P-384
  Sigstore cosign signature (via `bundle_b64` or sidecar `.sigstore.json`),
  OpenWrt `fwtool` metadata trailer (`FWx0` / `FWIMAGE_INFO`), and board
  compatibility against `/tmp/sysinfo/board_name`; then writes
  `/tmp/headwire-upgrade.bin.sigstore.json` (`0600`) and atomically renames
  `.part` into `/tmp/headwire-upgrade.bin`.
- `stage_abort()`: discards any active staging session and deletes `.part`.
- `check(path, sha256, bundle_b64?)`: runs the single-pass cosign, SHA-256,
  `fwtool`, and board-compatibility verification pipeline and returns
  `{"compatible": true, "board": ..., "version": ..., "cosign_digest_alg": ...}`.
- `flash(path, sha256, keep_config=true, bundle_b64?)`: refuses with
  `NOT_SUPPORTED` if a config commit-confirm window is currently pending, runs
  the full `check` verification pipeline, and invokes `/sbin/sysupgrade`
  (passing `-n` when `keep_config` is `false`).

**Persistence, HTTP API, and CLI.** Upgrade runs and per-WIRE progress persist
locally in SQLite WAL (`<state_dir>/upgrades.db`, not replicated over Raft).
HTTP routes: `GET /api/upgrades`, `GET /api/upgrades/:run_id`,
`POST /api/upgrades/start` (returns HTTP `202` with the initial run record), and
`POST /api/upgrades/abort`. CLI: `head upgrade status [--run-id <id>] [--limit <n>]`
and `head upgrade plan [--nodes <path>]`.

**Upgrading the HEAD cluster** follows the same rule for the same reason: never
all at once. Co-hosted HEADs (§7.3) are scheduled after all non-HEAD WIREs, with
follower HEADs placed strictly one per wave (`head_role: "follower"`) ordered
deepest-first. Every HEAD wave is preceded by a quorum margin pre-flight check
(`caught_up_voters - 1 >= quorum`, where `quorum = voters.len() / 2 + 1`), and
each follower wave completes only once both the WIRE health gate and Raft log
catch-up (`is_node_caught_up`) hold continuously. The Raft leader HEAD runs in
the final wave by itself (`head_role: "leader"`), gracefully calling `step_down`
to an already-upgraded caught-up peer voter before flashing (`self_upgrading`),
so leadership moves on a schedule rather than on a timeout. Cluster upgrade runs
must be started on the leader; follower `POST /api/upgrades/start` requests
return HTTP `503`. A three-node cluster therefore keeps quorum throughout, and
an upgrade that breaks a node is caught while the other two still form a
majority.

---

## 9. Observability

Alert on the **wired → wireless transition**. This fires regardless of what
anyone configured and cannot be defeated by a forgotten flag: a WIRE that was
wired and is now on wireless means a cable or PoE injector died and the fabric
papered over it. Observed history beats declared intent for exactly this class
of fault.

**Collection and storage.** Each WIRE exposes `headwire.device telemetry` on ubus,
reporting `memtotal_kb`, `memavailable_kb`, `degraded`, `oom_kill_count` (from
`/proc/vmstat` `oom_kill`, falling back to parsed kill count), per-process
`oom_kills` (from `/var/run/headwire.oom_log` or `dmesg`), `rstp_tc_count` (from
`/var/run/headwire.rstp_tc` or `br-fabric` `topology_change_detected`),
`config_generation`, `config_drifted` and `drifted_files` (comparing
`/etc/config/*` SHA-256 hashes against `running/manifest.json`, allowing
`gateway/<name>` variants on promoted gateways), `rollback_count`,
`last_rollback_reason`, and `firmware_version`. The HEAD polls connected WIREs
every `60 s` (`TELEMETRY_POLL_INTERVAL_SECS = 60`), merges live fabric/backhaul
state, evaluates alerts, and stores snapshots, baselines, uplink history,
re-parent events, and alerts locally in SQLite WAL (`<state_dir>/telemetry.db`,
deliberately not replicated, §7.4).

Signals and concrete thresholds:

- **Wired → wireless transition** (`wired_to_wireless`) — fires whenever a WIRE
  with prior wired history transitions to wireless uplink.
- **Available memory and OOM kills** (`oom_kill`, `low_memory`) — OOM kill
  counter increases emit an `error` alert naming the killed process(es);
  available memory below `8 MiB` (`LOW_MEM_AVAILABLE_KB = 8192`) emits a
  deduplicated `warning`. With no RAM gate this is the primary signal that a
  device is out of its depth, and it is the number the forums will actually need.
- **Eligibility flag drop** — WIREs whose `gateway_eligible`, `parent_eligible`,
  or `degraded` baseline flags worsen after boot indicate a device that measured
  smaller than expected or degraded (§2.3) without anyone noticing.
- **Backhaul PHY rate** (`low_backhaul_phy_rate`) — any WIRE parenting
  downstream WIREs (`downstream_count > 0`) below `150 Mbps`
  (`BACKHAUL_MIN_PHY_RATE_MBPS = 150`) emits a deduplicated `warning`.
- **Backhaul tree depth** (`two_hop_cap`) — wireless backhaul depth at the
  2-hop cap (`MAX_WIRELESS_HOPS = 2`) emits a deduplicated `warning`.
- **Re-parent rate** (`high_reparent_rate`) — `3` or more wireless re-parent
  events within a sliding `10 min` window (`REPARENT_ALERT_THRESHOLD = 3`,
  `REPARENT_WINDOW_SECS = 600`) emits a deduplicated `warning`.
- **RSTP topology change counter** (`rstp_topology_change`) — should be near
  zero; increases emit a `warning` indicating the claim protocol or role
  detection let something through.
- **Config drift** (`config_drift`) — generation mismatch against current HEAD
  intent or SHA-256 mismatch on any `/etc/config/*` file emits a deduplicated
  `warning` naming the drifted files.
- **Watchdog rollbacks** (`watchdog_rollback`) — counter increases emit a
  `critical` alert with the recorded rollback reason.

**HTTP API, Prometheus exposition, and CLI.**

- `GET /api/telemetry[?collect=true]` — optionally triggers an immediate poll
  across connected WIREs and returns persisted `snapshots` and unacknowledged
  `alerts`.
- `GET /metrics` — serves Prometheus 0.0.4 text exposition
  (`headwire_mem_available_bytes`, `headwire_oom_kills_total`,
  `headwire_backhaul_phy_rate_mbps`, `headwire_tree_depth`,
  `headwire_reparents_10m`, `headwire_rstp_topology_changes_total`,
  `headwire_config_drifted`, `headwire_watchdog_rollbacks_total`, and
  `headwire_alerts_active`).
- `GET /api/alerts[?all=true][&limit=<n>]` and `POST /api/alerts/ack`
  (`{ "id": <n> }` or `{ "all": true }`) — list and acknowledge alerts.
- CLI: `head telemetry status [--all]` and `head telemetry metrics`.

---

## 10. Test strategy

Hardware CI is not optional for this project. Minimum viable rig: four WIREs, a
smart PDU for power cycling, and a managed switch whose ports can be
administratively downed via API to simulate cable failure.

Failure injection to automate:

- Cable pull on a WIRED WIRE → measure time to bridged wireless
- Parent power-cut → measure re-association and re-parent time
- Simultaneous cable pull on two WIRE-connected peers → verify the claim
  protocol produces exactly one bridger
- Corrupt config push → verify watchdog rollback
- Reboot-loop config → verify boot counter recovery
- Unenrolled device on a trunk port → verify mgmt-VLAN-only bridging and that no
  site VLAN is reachable
- Forged announcement with correct `site_id`, unenrolled static key → verify the
  handshake denies the trunk and mgmt-VLAN-only bridging applies
- Announcement flood on a quarantined port → verify rate limiting and negative
  cache hold CPU flat on the weakest target
- Tap inserted without dropping carrier → verify heartbeat loss un-bridges the
  port within 30 s
- Revoke a WIRE with the HEAD stopped → verify `wires.signed` gossip propagates
  and the revoked WIRE is un-bridged, and confirm it can still associate (an
  unexpired connector is expected) but reaches nothing
- Unapproved WIRE with a valid connector → verify it associates, reaches mgmt
  VLAN only, and gets no site VLAN until its identity key is approved
- Connector signed by a different configurator → verify association is refused
- Add a WIRE to the site → verify no backhaul AP config regenerates and no
  associated station is disturbed
- Replay a captured handshake onto a different port → verify prologue binding
  rejects it
- Rolling upgrade → verify wave ordering and that no parent precedes a child
- Gateway power-cut with a second WAN WIRE present → verify exactly one WIRE
  promotes, and measure client re-lease time under `dhcp-authoritative`
- Two WAN WIREs booted simultaneously → verify root election converges to one
  and only one `serving_dhcp`
- Partition the fabric mid-promotion → verify no split-brain DHCP, and that the
  guard alert fires

Tracked metrics, per commit: wired-to-wireless failover time, parent-loss
recovery time, RSTP topology change count during a run, upgrade wave duration.

---

## 11. Roadmap

| Phase | Deliverable |
|---|---|
| 0 | Feed skeleton, ASU integration, reference hardware selected, HCL generator (§2.5 — attempts an ASU build per profile and publishes the result alongside measured free RAM; a *published* hardware compatibility list, not a gate) |
| 1 | Watchdog and boot-counter recovery — **first**, so everything after is safe to iterate on |
| 2 | Noise transport, ubus proxy, adoption, config push |
| 3 | Wired fabric: announcement protocol, link authentication, port role detection, RSTP, VLANs |
| 4 | Wireless backhaul: AP/STA vifs, parent selection, hot standby, claim protocol |
| 5 | RF planner, 802.11r key distribution, usteer |
| 6 | Upgrade orchestration, telemetry, alerting |
| 7 | HEAD clustering: Raft, `heads.signed`, leader-forwarded writes (§7.4) |
| 8 | Device matrix expansion, hardware CI |

Phase 1 before Phase 2 is deliberate. The watchdog is what makes remote
iteration on everything else non-destructive.

Clustering lands late, and not because it is optional. Everything before it
assumes a store the HEAD writes to directly, and retrofitting consensus under a
store is much easier than retrofitting it under a store *and* the assumptions
its callers grew. The two things that must be right from Phase 2 are cheap: the
bootstrap blob carries `head_endpoints` and `head_statics` as lists from the
first release, and the agent dials every endpoint it has rather than the first
one that answers. Both are trivial before there is a fleet and neither is
trivial after — a WIRE in a cupboard for eighteen months has to be able to join
a cluster that did not exist when its image was built.

---

## 12. To verify before building on it

- **RSTP with DSA offload alongside a bridged 4-addr wireless port.** The
  offloaded and software paths coexisting in one bridge is the assumption under
  §5.1.
- **ustp honours the bridge priority.** Stock ustp does not: netifd passes the
  `priority` option only to the kernel bridge, and ustp has no way to take one,
  so every bridge runs at 32768 and the root is the lowest MAC. §5.1's
  HEAD-assigned priorities need two upstream patches — netifd passing
  `priority` in `stp_init`, ustp applying it to the CIST bridge identifier —
  kept in `feed/upstream/` until they merge. Confirm on hardware that the
  gateway wins root election against a lower-MAC leaf.
- **`multicast_to_unicast` on a 4-addr AP vif.** Well-established for normal AP
  vifs; confirm on 4-addr.
- **Hot-standby association stability.** An STA associated but idle for days —
  confirm parents don't age it out, and that adding the port to the bridge is
  genuinely sub-100 ms rather than triggering a re-key.
- **Beacon IE size headroom.** The `hw_announce` vendor IE is 68 bytes;
  confirm hostapd accepts it alongside RSN, FT, and WPS elements without
  truncation.
- **Announcement interval cost.** 1 s on wired is free. Confirm the beacon IE
  adds no measurable airtime at typical beacon intervals.
- **procd OOM score support.** Confirm the parameter name and that procd
  actually applies `oom_score_adj` per service — §2.4's entire kill ordering
  rests on it.
- **Behaviour of the smallest device that boots.** Take the least capable
  profile that builds, run it as a leaf AP under client load, and observe what
  the OOM ordering does in practice. This is now a supported configuration, so
  it needs to be a tested one.
- **Handshake latency on the slowest target.** X25519 on a low-end ath79 CPU is
  milliseconds, but §5.10 runs a handshake per port at link-up and per hourly
  rekey. Confirm a WIRE with eight ports coming up simultaneously doesn't stall.
- **Hot-standby Noise session survival.** §5.4's sub-100 ms failover now assumes
  the standby link holds a live Noise session while unbridged. Confirm the
  heartbeat keeps it alive and that bridge-add triggers no re-handshake.
- **The headwires feed through public ASU.** *Resolved.* Public
  `sysupgrade.openwrt.org` rejects third-party repositories with
  `"Repository not allowed"`; Headwires uses a self-hosted stateless ASU
  instance allowlisting `https://headwires.net/feed/`.
- **NDP, RA and mDNS across the 4-addr backhaul.** IPv6 leans on multicast —
  neighbour solicitation, router advertisement — and so does discovery
  (§6.5); the backhaul converts multicast to unicast (§5.1). Confirm ND, DAD,
  RAs and mDNS queries/responses traverse a bridged 4-addr link correctly
  under `multicast_to_unicast`, on real silicon; §5.12 makes the whole
  management plane depend on the first three, and §6.5's zero-endpoint
  bootstrap on the last.
- **DHCPv6-PD subdivision at promotion.** The gateway takes a delegated prefix
  and fans /64s out per VLAN at runtime (§5.9, §5.12). Confirm odhcpd handles
  acquiring, subdividing and withdrawing the prefix cleanly across promote and
  demote, including the failover case where the new root re-requests PD and
  the old prefix is still being advertised by hosts' cached RAs.
- **mbedtls EC coverage for DPP at runtime.** In OpenWrt's hostapd Makefile,
  `CONFIG_DPP` and `CONFIG_DPP2` are set only for the `full` variant, and there
  only for the **openssl** and **mbedtls** backends — wolfssl's `full` build
  omits DPP, and no `basic`/`mini`/`mesh`/`p2p` variant has it, which rules out
  the stock `wpad-basic-mbedtls`. `CONFIG_DPP3` is set nowhere. That much is
  from source; what needs hardware is whether mbedtls' EC backend covers DPP's
  curve operations at runtime — compiled-in is not working. Until measured,
  build against `wpad-openssl` and treat `wpad-mbedtls` as the size optimisation
  to try afterwards.
- **UCI expresses the backhaul BSS.** *Resolved from source.* OpenWrt's config
  generation (`package/network/config/wifi-scripts/files/lib/netifd/hostapd.sh`)
  handles `encryption 'dpp'` → `wpa_key_mgmt=DPP` and emits `dpp_connector`,
  `dpp_csign` and `dpp_netaccesskey` into both the AP's bss config and the
  supplicant's network block. No feed patch is needed to generate §5.10's config
  on either end. Use `encryption 'dpp'`, not the separate `option dpp` boolean —
  the boolean appends DPP *alongside* another AKM, a mixed-mode BSS this design
  does not want.
- **`wds_sta` with no bridge at all.** §5.10 requires the backhaul AP to set
  neither `bridge` nor `wds_bridge`, which leaves `hostapd_set_wds_sta()`
  passing a NULL bridge to the driver. Confirm nl80211 creates the per-STA
  netdev and skips the bridge add cleanly rather than erroring, and that the
  netdev is usable for a raw `0x8899` socket while unbridged.
- **DPP with 4-addr and a hidden SSID.** `wpa_key_mgmt=DPP` combined with
  4-address mode on a hidden BSS is an unusual combination and is the exact one
  the backhaul depends on. Test before anything else in §5.10 — and test it as
  three separable questions, so a failure localises:
  1. *DPP AKM against a hidden BSS, no 4-addr.* Network Introduction is a
     pre-association Public Action exchange, so the STA needs BSSID and channel
     before it can start; under `ignore_broadcast_ssid=1` those come from a
     directed probe response, not a beacon. Whether wpa_supplicant's DPP connect
     path drives off a probe-discovered BSS is the actual question, and it is
     the cheapest of the three to answer.
  2. *DPP AKM against a 4-addr BSS, not hidden.* The AP_VLAN iftype history on
     crypto-controlled devices means this wants the real target silicon, not
     whatever is on the bench.
  3. *All three together*, only once 1 and 2 pass.
  Use `test/bench/verify-dpp-4addr.sh` to run this 3-step P-384/ES384 DPP +
  4-addr + hidden BSS sequence across two OpenWrt WIREs built against
  `wpad-openssl`.
- **DPP Network Introduction timing.** Measure the PMK derivation cost on the
  weakest target; it is EC work on every association, and a re-parenting storm
  after a gateway failure will run many at once.
- **umdns browse output shape.** The agent's §6.5 browse parses umdns's ubus
  reply as observed, not as specified — service table, per-instance `port`,
  `txt`, `ipv6` fields, `array: true` for TXT records. Verify against the
  umdns version the images actually ship, on hardware; the parser is
  deliberately tolerant, and a shape mismatch degrades to seeded-endpoints-
  only, but silent degradation is still degradation.
- **ubus message size over the relay.** The relay chunks the ubusd stream
  into 4 KB data frames, which is fine for a stream — but confirm ubusd's
  max message size and the HEAD-side Rust ubus client agree on limits; a §6.3
  config tarball rides inside a ubus call and is the largest thing the channel
  carries.
- **On-device static binary footprint in the built image.** `headwire` is a
  single stripped static musl Rust binary (`--profile release-device`); measure
  its flash and RSS footprint in an actual image on the smallest Tier-2 musl
  target (`aarch64`/`armv7`/`x86_64`) against §2's flash budget.
- **Write volume of a co-hosted HEAD on eMMC.** §7.3 puts SQLite in WAL mode
  and a Raft log on router storage. Intent changes are rare and telemetry is not
  replicated, so the rate *should* be low — measure it over a week of normal
  operation on an MT6000 before trusting that. Flash wear is the failure that
  shows up in year three, not week one.
- **`openraft` in the HEAD binary.** Measure the size it adds. Not a
  device constraint, but §7 claims a single static binary and it is worth
  knowing what consensus costs before that claim gets load-bearing.
- **Three Noise sessions on the weakest WIRE.** §7.4 has every WIRE holding a
  session per HEAD, with 25 s keepalives and hourly rekeys on each. On a 32 MB
  device running a five-node cluster that is five sessions, and the memory and
  wakeup cost needs measuring rather than assuming.
- **Session survival across leader change.** §7.4 claims a WIRE cannot tell
  leadership moved. Host-verified by `test/cluster/run.sh`; confirm on hardware
  that no session is dropped, no reconnect happens, and no config push is lost
  mid-flight when the leader steps down.
- **A co-hosted HEAD under §2.4's OOM ordering.** The HEAD is a large resident
  process on a device whose OOM order was designed without it. Confirm it sits
  below `headwire` and the fabric daemon in practice and not merely in
  the configuration.
- **Gateway promotion time.** End-to-end from WAN loss on the old root to
  clients holding usable leases from the new one. Determines whether
  `dhcp-authoritative` plus short leases is sufficient or lease replication has
  to become load-bearing.

