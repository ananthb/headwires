# Headwires — design plan

An opinionated OpenWrt distribution with a central controller, a self-forming
wired/wireless fabric, and no per-device configuration surface.

**Terminology.** The system is *Headwires*, and the name decomposes: the
controller is the **HEAD**, and each managed unit is a **WIRE**. One HEAD, many
WIREs.

Casing is a convention, not a namespace: HEAD and WIRE are capitalised in prose
so the two roles are unmissable, while identifiers, paths and package names stay
lowercase (`wire_id`, `wires.signed`, `head_endpoint`, `headwire-agent`,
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

**Non-goals**

- LuCI, uhttpd, rpcd-over-HTTP, or any on-device UI.
- Kernel patches or a forked OpenWrt tree.
- Tunable knobs. If two behaviours are defensible, pick one and ship it.
- Multipath L2 mesh. The wireless topology is a tree; this is deliberate.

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

One correction to the reasoning, because it changes what has to be built: the
base install is **net heavier** than a stock OpenWrt AP, not lighter. Dropping
luci and uhttpd saves a few MB of flash and very little RAM, since uhttpd only
forks on request. Against that we add full `wpad` rather than `wpad-basic`,
concurrent hostapd *and* wpa_supplicant on the backhaul radio, dnsmasq and
odhcpd and fw4 on every WIRE, plus mstpd, lldpd, usteer, and the agent. Removing
the web UI does not buy headroom; it buys flash and a smaller attack surface.

So supporting small devices is not free — it is a feature that has to be
engineered. Three mechanisms replace the policy that used to do this work.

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

### 2.3 Graceful degradation

Below 64 MB, the WIRE trims itself rather than failing: usteer and lldpd off,
dnsmasq cache reduced, DNSSEC off, smaller conntrack table, `zram-swap` enabled.
Automatic, derived from `MemTotal`, no knob.

### 2.4 OOM ordering

The real substitute for a RAM floor. Rank what dies first, explicitly, in the
procd service definitions rather than leaving it to the kernel's heuristics:

```
most expendable   usteer, lldpd            purely optimisation
                  headwire-agent           lose management, keep the network
                  dnsmasq (non-root)       DNS falls back to root
protected         fabric daemon, netifd
                  hostapd, wpa_supplicant  clients drop if these die
most protected    dnsmasq (root only)      site-wide outage if this dies
```

The agent being expendable is deliberate and consistent with §4: a WIRE that
loses its tunnel keeps forwarding traffic and reconnects later.

### 2.5 Published measurements, not a filter

The compatibility list stops being a pass/fail filter. For every profile, attempt
an ASU build and publish the result; for devices in the CI rig, publish measured
free RAM after boot under the Headwire base, and accept community-submitted
figures for the rest.

That gives people the number they need to make their own call, which is what the
"let the forums sort it out" position actually requires to work. A list with no
data behind it just moves the question to the forums without answering it.

The wireless backhaul uses 4-address AP/STA rather than 802.11s, so there is no
mesh-point or SAE-mesh driver requirement, and no radio capability floor: parent
selection already scores on negotiated PHY rate (§5.4), so a weak radio produces
a high link cost and is not chosen while a better path exists. The metric
handles it.

---

## 3. Build and release

No fork. A package feed plus a self-hosted Attended Sysupgrade server building
against upstream release branches.

```
headwires-feed/
  headwire-base/      meta-package, uci-defaults, sysupgrade.conf
  headwire-safety/    commit-confirm watchdog, boot counter — its own package
  headwire-agent/     C, libubox/libubus — Noise transport, ubus proxy
  headwire-fabric/    fabric daemon, hotplug scripts, announcement protocol
  headwire-wifi/      hostapd/wpa_supplicant glue, backhaul vif management
```

An earlier revision of this list folded the safety kernel into
`headwire-agent`. That was wrong and is the reason it is called out here: §6.4
requires the watchdog to be independent of the transport, and a config that
severs the tunnel must still roll back. Sharing a package invites sharing a
process, and sharing a process means the watchdog dies with the thing it is
supposed to recover from. It is built first, before the transport exists.

**Image contents.** Standard OpenWrt plus the feed, minus luci, uhttpd, and the
rpcd HTTP transport. Add `wpad-openssl` (needed for 802.11r, SAE on client
SSIDs, and DPP on the backhaul; the binding constraint is the `full` variant,
since no `basic`/`mini`/`mesh` build has `CONFIG_DPP` — and `wpad-wolfssl` is
disqualified outright while `wpad-mbedtls` is a viable size optimisation once
its EC backend is checked at runtime, see §12), `mstpd`,
`lldpd`, `usteer`, `dnsmasq`, `odhcpd`, `firewall4`. No WireGuard, no OpenSSL
for transport — the Noise implementation (§6.1) is the only crypto stack in the
management and fabric paths.

**One image per profile, role decided at runtime.** Every WIRE carries the
gateway software whether or not it is currently a gateway. There is no
"AP image" and "gateway image" — promoting a WIRE is a config flip and a service
start, not a reflash. This is what makes WIREs genuinely interchangeable and is
the main argument for shipping dnsmasq everywhere (§5.9).

**ASU integration.** The HEAD is the image builder. Device profile plus
package set plus a `uci-defaults` fragment carrying the bootstrap blob goes in;
a flashable image comes out. Cache by
`(release, target, profile, package_set_hash, defaults_hash)`.

An earlier revision of this key omitted `defaults_hash`, which was wrong.
§5.11 bakes each WIRE's DPP connector and network access key into its image at
build time — that is the whole point of the build being the out-of-band
channel — so two WIREs sharing a profile, package set and release still need
different images. Caching without the defaults term would have served one WIRE
the image built for another, connector included. `target` is in the key for a
duller reason: profile names are only unique within a target.

**Bootstrap blob** — the only device-local persistent state, preserved across
sysupgrade via `sysupgrade.conf`:

```
/etc/headwire/bootstrap.json
  site_id
  head_endpoint
  head_static            X25519 public key, pinned — no TOFU on first contact
  head_verify            Ed25519 public key, verifies signed WIRE lists
  backhaul_ssid          hidden; absent when meshing is off
  mgmt_vlan

/etc/headwire/identity/
  static.key             X25519 private, generated at first boot, never leaves
  static.pub             registered at adoption
  dpp_connector          DPP connector, signed by the HEAD's configurator key
  dpp_netaccesskey       this WIRE's DPP network access private key
  dpp_csign              HEAD's configurator signing public key

/etc/headwire/wires.signed   authorised WIREs, Ed25519-signed by the HEAD
```

**There are no shared secrets.** `site_id` is a plaintext discriminator (§5.2),
`backhaul_ssid` is hidden but not secret, and every credential is per-WIRE: its
own X25519 static for Noise, its own DPP network access key and connector for
the backhaul BSS. Nothing in the design is a password that two WIREs both know.
Compromising one WIRE yields that WIRE's credentials and nothing else.

The one thing this does *not* cover is client SSID passphrases. Those are user
data — they are meant to be shared, that is what they are for — and they sit
outside the infrastructure trust model entirely.

`wire_id` is the first 6 bytes of `BLAKE2s(static.pub)`, not a MAC. Identity is
bound to key material rather than to something spoofable, and the HEAD
rejects any WIRE whose `wire_id` collides with a different public key already
enrolled.

No X.509 anywhere. These devices have no battery-backed RTC, and certificate
validity checking needs a correct clock, which needs NTP, which needs a network,
which needs authentication — a genuine deadlock whose every workaround is
trust-on-first-use wearing a PKI costume. Raw keys have no expiry, no clock
dependency, and no chain to validate. A spare WIRE in a cupboard for eighteen
months still joins.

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

RSTP via `mstpd` — the kernel bridge implements 802.1D-1998 STP, whose
convergence timers are far too slow. Bridge priorities are assigned by the
HEAD (gateway lowest, leaves highest) so convergence is deterministic
rather than dependent on MAC ordering.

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
  u8   site_id[8];      plaintext discriminator, not a secret
  u32  path_cost;       0xFFFFFFFF = no path to gateway
  u32  wires_version;   highest signed peer list this WIRE holds (§5.10)
  u8   hop_count;
  u8   path_len;
  u8   path[4][6];      WIRE IDs from self toward root
}
```

- **Wired transport** — raw ethertype `0x8899` (local experimental) to a
  link-local multicast group, 1 s interval. Not LLDP: LLDP's timing is wrong for
  sub-second decisions and its TLV framing buys nothing here.
- **Wireless transport** — vendor-specific IE in the backhaul SSID's beacon and
  probe responses. This is what makes parent selection possible *before*
  associating, from scan results alone.

`lldpd` still runs, but for operator-facing neighbour visibility, not for
fabric decisions.

**Announcements are unauthenticated, deliberately.** An earlier revision carried
an HMAC keyed by a site-wide secret. It was removed because it did not work:
announcements ride in a **beacon IE**, broadcast in clear to anyone within
range, so the HMAC was observable and replayable verbatim by any attacker who
could scan. Making it replay-resistant needs a nonce or timestamp, and these
devices have no RTC and no shared counter — so the fix costs real machinery to
restore a property that was never there.

It was also the last site-wide shared secret outside the RF layer: unrotatable
without partitioning the fabric mid-rotation, leaked by any single WIRE
compromise, and — worst — shaped exactly like authentication, which someone
would eventually mistake it for.

What replaces it:

- **`site_id` in plaintext.** Discards other sites sharing a broadcast domain,
  which was the only thing the HMAC reliably achieved.
- **Per-port handshake rate limiting**, one attempt per 2 s with exponential
  backoff on failure. This is what actually prevents announcement spam from
  triggering X25519 storms — relevant now that arbitrarily weak CPUs are
  supported (§2).
- **Negative cache.** A static key that fails authorisation is not retried for
  15 minutes.

Authentication was never this layer's job. It belongs to the Noise handshake in
§5.10, which runs before any port is bridged and which no amount of forged
announcement traffic can substitute for. Removing the HMAC makes that boundary
legible instead of blurring it across two mechanisms.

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
a customer switch, and a default-bridged port can form a loop before mstpd has
said anything. Two seconds is invisible to someone plugging in a laptop.

A 10 s hold-down applies before any role *change*, so a rebooting neighbour
doesn't flap the port.

### 5.4 Wireless backhaul

UniFi-shaped: a hidden backhaul SSID per participating WIRE, and downstream
WIREs associate to it as 4-address stations. The topology is a tree by
construction, so there is no loop for a mesh routing protocol to arbitrate and
no BPDU-carrying problem to solve.

Both vifs live on the backhaul radio: `bh-ap` (hostapd, hidden, DPP key
management) and `bh-sta` (wpa_supplicant, 4-addr). On a three-radio device the backhaul radio is
dedicated; on two-radio devices it is 5 GHz, shared with clients.

**Parent selection** — from scan results, scoring the vendor IE:

```
score = path_cost
      + link_cost(rssi, negotiated_phy_rate)
      + load_penalty(downstream_count)
```

Two rules keep this safe without any consensus protocol:

- **Never select a parent whose advertised `path[]` contains your own WIRE ID.**
  Standard path-vector loop prevention — no count-to-infinity, no HEAD.
- **A WIRE with no path to the gateway advertises `path_cost = 0xFFFFFFFF`**, so
  orphaned islands cannot form a parasitic subtree around each other.

Candidates without `parent_eligible` (§2.2) are excluded outright, before
scoring. A WIRE too small to run concurrent hostapd and wpa_supplicant reliably
still joins as a leaf; it just never becomes something another WIRE depends on.

Re-parenting requires the candidate to beat the incumbent by a margin, sustained
for 10 s. Without hysteresis the tree reshuffles whenever someone walks past an
AP.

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
| RSTP | Wired loops, and backstop | `mstpd`, HEAD-assigned priorities |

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

**DHCP runs iff you are the elected root**, per VLAN. Non-root WIREs run
dnsmasq with `--no-dhcp-interface` on every fabric interface, DNS only. The
transition is driven by the fabric daemon, not the HEAD, because failover
must work with the tunnel down.

Role switch is one script handling three things together, since a half-applied
promotion is worse than either state:

```
promote:   bring up WAN proto, load gateway fw4 ruleset (NAT + zones),
           enable dnsmasq DHCP pools, set flags.serving_dhcp
demote:    reverse, in reverse order — DHCP off first
```

Both rulesets are pre-staged on every WIRE so promotion needs no HEAD
round-trip.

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

Before §5.10 the wireless backhaul was authenticated by a site-wide PSK and wired
trunks were authenticated by nothing — announcement frames are unauthenticated
hints (§5.2), and prove nothing about the data path. Anyone plugging into a
trunk port got every site VLAN. This closes that asymmetry, and treats both
transports identically.

**Handshake: `Noise_XX_25519_ChaChaPoly_BLAKE2s`**, run over the same ethertype
`0x8899` framing on the quarantined port, before any bridge membership exists.
No IP required, which matters because there is no IP yet.

XX rather than IK, despite IK's one fewer round trip: XX requires no prior
knowledge of the peer's static key, so known peers and brand-new unenrolled
WIREs take the identical code path. The extra message costs microseconds on a
link-up event that happens once. Bind the Noise prologue to
`site_id ‖ port_ifname ‖ both node_ids` so a captured handshake cannot be
replayed onto a different site or a different port.

ChaCha20-Poly1305 rather than AES: no AES-NI on these SoCs, and it is fast and
constant-time in software.

**Authorisation is a separate step from authentication.** Complete the
handshake, then check the peer's static key against `wires.signed`:

| Outcome | Action |
|---|---|
| Key in list | Bridge as trunk, all site VLANs |
| Key unknown | Bridge mgmt VLAN only, report as pending adoption |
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
`dpp_connector` (a JWS signed by the configurator, binding its network access
public key to a group), its `dpp_netaccesskey`, and `dpp_csign`, the
configurator's signing public key.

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
credential identifier: the connector is issued at image build, and needs to know
nothing about the WIRE's Noise identity.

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
than the one they hold, which prevents rollback. The list carries no secrets —
DPP moved credential material out of it — so WIRE-to-WIRE relay is free, and the
Ed25519 signature is what makes relaying safe without trusting the relay.

Revocation is deleting a line and bumping the version. Because the list is
signed rather than merely transported securely, any WIRE can relay it: WIREs
advertise `wires_version` in their announcements, and a WIRE seeing a higher
version than its own requests the list from that peer over the established Noise
session. **Revocation therefore propagates across the fabric with the HEAD
down**, which matters, since the HEAD being unreachable is a plausible
correlate of the incident that motivated the revocation.

### 5.11 Adoption

Wired adoption falls out of §5.10 with no separate enrollment protocol:

1. New WIRE boots, generates its X25519 static, begins announcing.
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

**Wireless adoption.** The connector is baked in at image build, so a WIRE
arrives already able to associate to the backhaul BSS. There is no credential to
pre-propagate and no ordering constraint — the HEAD signs the connector offline
with its configurator key, and every existing AP will validate it on sight.

Power-on is therefore zero-touch through the same funnel as the wired flow: the
WIRE associates via DPP Network Introduction, runs the Noise handshake, lands in
**pending** because its X25519 static is unknown, and waits for approval.

**The image build is the out-of-band channel.** DPP normally bootstraps by
scanning a QR code on the device label, but that label carries the *vendor's*
key, which is meaningless once the device is reflashed. Since the HEAD builds
the image, it can generate the connector and network access key itself and embed
them — which is strictly better than a QR scan, because it needs no physical
access and no camera.

The trust split is preserved and is worth being explicit about: the connector
grants RF access only. A unit stolen in transit can associate and reach the mgmt
VLAN; it cannot join the fabric, because nobody approved its identity key.

**Over-the-air DPP stays available** for the case the baked connector cannot
cover: re-adopting a WIRE to a different HEAD without reflashing. Here the HEAD
runs as DPP **Controller** and WIREs act as **Relays**, tunnelling DPP frames
from the enrollee over their existing sessions — the Controller/Relay split
added in DPP R2 maps onto the HEAD/WIRE split exactly. Bootstrapping is by QR
code or PKEX. This is a second-phase capability, not needed for first light.

---

## 6. Management plane

### 6.1 Transport

`Noise_XX_25519_ChaChaPoly_BLAKE2s` over TCP on the management VLAN. Same
handshake, same key material, same library as fabric links (§5.10) — one crypto
implementation in the image and one identity system, not two.

- **Device dials out.** The HEAD may be remote or behind NAT, and a
  dialling device works from anywhere on the fabric. The session is
  bidirectional once established, so the HEAD can still issue requests.
- **HEAD static key is pinned in the bootstrap blob**, so the device
  authenticates the HEAD on first contact. No trust-on-first-use in either
  direction.
- Device presents its static; HEAD checks it against the adopted set.
- 25 s keepalive for liveness and NAT binding; rekey hourly; reconnect with
  exponential backoff capped at 60 s.
- Framing is length-prefixed Noise transport messages. Nothing else — no TLS
  record layer, no ASN.1, no certificate chain.

Why not WireGuard: it is an encapsulating L3 overlay riding on the very fabric
the WIRE is responsible for forming, and it brings a second identity system
alongside the one fabric links already need. Why not X.509 mTLS: it is a layer
*up* from WireGuard, not down — more userspace parser surface, plus the RTC
problem described in §3.

Roughly 100 KB of code including the Noise implementation. Candidates: `noise-c`
for the protocol state machine, or Monocypher plus a hand-written state machine
where size is tighter.

### 6.2 Control protocol

`ubus` multiplexed over the Noise session. No custom RPC protocol at all.

A small C daemon proxies the ubus socket over the established session. Because
the device dials out, there is **no inbound listener anywhere on the WIRE** —
strictly better than the WireGuard arrangement it replaces, which required one.

**Subscribe, don't poll.** `ubus subscribe` on `network.interface`, `hostapd.*`,
and the fabric daemon's own object gives event-driven link, station, and
topology updates. Polling a few hundred WIREs for station lists will melt the
HEAD and the airtime alike.

### 6.3 Config application

The HEAD renders complete `/etc/config/*` file contents and ships a
tarball. The device swaps atomically. No merging, no diffing, no per-device
state worth preserving — wholesale replacement is only safe because of the
watchdog below, and it is much simpler than incremental UCI transactions.

### 6.4 Commit-confirm watchdog

The one piece that must be local, independent of the tunnel, and independent of
the HEAD.

```
/etc/headwire/config/
  gen/<n>/     unpacked generations
  running      -> gen/<n>, currently applied
  lastgood     -> gen/<m>, last confirmed-working
  candidate    -> gen/<k>, staged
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

**The confirm is one-way, and absence is the trigger.** `headwire-safety`
exposes a ubus object with a single `confirm` method and never calls out to
anything. When the HEAD acks over the re-established tunnel, `headwire-agent`
calls it. The watchdog does not ask the agent whether the tunnel is up, does not
read its state, and does not care whether it is running — it waits to be told,
and rolls back if it is not.

That direction is the whole point. A severed transport, a crashed agent, a
wedged ubusd and a HEAD that never acks are indistinguishable to the watchdog,
and all four produce a rollback. The failure mode is a spurious rollback to a
config that was actually fine, which costs 90 s and is always recoverable. The
inverse arrangement — the watchdog satisfying itself by observing transport
state — makes it depend on the thing it exists to recover from, and its failure
mode is a device that stays broken. Invariant: nothing in `headwire-safety`
links the agent, shares its process, or blocks on it.

The agent must confirm **the HEAD's ack**, never its own liveness. An agent that
dials out successfully under a config that has broken everything else is exactly
the case commit-confirm exists to catch.

Boot-loop recovery, because a bad config can reboot rather than merely
disconnect:

- Increment `bootcount` at boot. The first confirm after boot starts a 5-minute
  timer; surviving it clears the counter. Further confirms inside the window are
  not required and do not restart it — what is being measured is that the device
  did not reboot, not that the agent kept talking, and a counter that also
  tracked agent health would be depending on agent state through the back door.
  The increment is per boot, not per daemon start, or a crash-looping watchdog
  would drive itself through both thresholds and revert a blameless config.
- `bootcount > 3` → revert to `lastgood/`.
- `bootcount > 5` → revert to bootstrap-only config: fabric formation and
  tunnel, nothing else. The WIRE comes back reachable and unconfigured, which is
  always recoverable.

---

## 7. HEAD

Single static Go binary, embedded UI, SQLite in WAL mode. Runs on external
hardware — x86 box, Pi, container.

| Subsystem | Responsibility |
|---|---|
| Device gateway | Noise session termination, ubus client, subscriptions |
| Key registry | WIRE static keys, adoption approval, `wires.signed` issuance and signing |
| Intent store | Sites, SSIDs, VLANs, zones, port profiles — generation-numbered |
| Renderer | Intent → complete UCI file set per WIRE |
| ASU proxy | Image builds, cached by profile and package set |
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

Inputs: `iwinfo scan` for neighbour BSSIDs and RSSI, `iw dev X survey dump` for
channel utilisation and noise, aggregated across all WIREs. No single AP can do
this, which is most of the argument for a HEAD at all.

Order matters:

1. **Backhaul channel first**, if meshing is on anywhere in the site. A
   single-radio backhaul means a WIRE's STA and its own `bh-ap` share a channel,
   so the entire backhaul tree sits on one channel per site. Non-DFS only —
   radar detection on a backhaul link takes down the fabric, not just an AP.
2. **Client radios** planned around it, greedy assignment weighted by observed
   utilisation and WIRE adjacency.

Re-plan nightly on a schedule, not continuously. Continuous re-planning means
continuous client disruption.

### 7.2 Roaming

The headline feature, and the thing that is genuinely unmanageable by hand.

- **802.11r** FT, one mobility domain per SSID per site.
  `r0kh`/`r1kh` lists are O(N²) config — every AP needs an entry for every other
  AP. Generated and pushed on any membership change. `ft_psk_generate_local=0`,
  explicit keys, NAS identifier = `wire_id`. Key management is
  `FT-PSK WPA-PSK FT-SAE SAE` so WPA2 and WPA3 clients both get fast transition.
- **802.11k** — `rrm_neighbor_report=1`, `rrm_beacon_report=1`. The neighbour
  list per AP is the same O(N²) generation problem as `r0kh`/`r1kh`: BSSID,
  operating class, channel, and PHY type for every peer AP. One generator
  produces both, driven off the same membership change.
- **802.11v** — `bss_transition=1`, with `usteer` fed a live WIRE list to decide
  when to issue transition requests.

The three are a set. 11k without 11v gives clients information they won't act
on; 11v without 11r makes the transition it requests expensive enough that
clients ignore the hint. Ship all three or the feature doesn't land.

**One generator, two outputs.** `r0kh`/`r1kh` pairs and 802.11k neighbour lists
are both O(N²) over site membership and both invalidated by the same event.
Build them from one membership-change trigger rather than two independent code
paths that can disagree about who is in the site.

Note the backhaul is *not* on this list: DPP connectors are validated by
signature, so backhaul AP config is O(1) and does not regenerate on membership
change at all (§5.10). Only client-facing roaming state scales quadratically.

---

## 8. Upgrades

Never the whole fabric at once, and never a parent before its children.

1. Compute tree depth from the parent relationships the HEAD already
   tracks.
2. Wave = WIREs at equal depth with no parent-child relationship between them.
3. Upgrade deepest-first, gateway last.
4. Health gate between waves: WIRE back online, expected version, uplink stable
   60 s. Any failure halts the run.

Config is not preserved — only the bootstrap blob, via `sysupgrade.conf`. The
HEAD re-pushes everything once the WIRE reconnects.

---

## 9. Observability

Alert on the **wired → wireless transition**. This fires regardless of what
anyone configured and cannot be defeated by a forgotten flag: a WIRE that was
wired and is now on wireless means a cable or PoE injector died and the fabric
papered over it. Observed history beats declared intent for exactly this class
of fault.

Also worth surfacing:

- Available memory and OOM kill count per WIRE, with the killed process named.
  With no RAM gate this is the primary signal that a device is out of its depth,
  and it is the number the forums will actually need.
- WIREs whose eligibility flags dropped after boot — indicates a device that
  measured smaller than expected, or degraded (§2.3) without anyone noticing.
- Achieved backhaul PHY rate per WIRE, and any WIRE parenting others below a
  throughput threshold.
- Backhaul tree depth per WIRE, and any WIRE at the two-hop cap
- Re-parent rate — a WIRE re-parenting repeatedly indicates marginal RF
- RSTP topology change counter — should be near zero; non-zero means the claim
  protocol or role detection let something through
- Config generation drift: WIREs not at the current generation
- Watchdog rollbacks, as a hard error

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
| 0 | Feed skeleton, self-hosted ASU, reference hardware selected, HCL generator (§2.5 — attempts an ASU build per profile and publishes the result alongside measured free RAM; a *published* hardware compatibility list, not a gate) |
| 1 | Watchdog and boot-counter recovery — **first**, so everything after is safe to iterate on |
| 2 | Noise transport, ubus proxy, adoption, config push |
| 3 | Wired fabric: announcement protocol, link authentication, port role detection, RSTP, VLANs |
| 4 | Wireless backhaul: AP/STA vifs, parent selection, hot standby, claim protocol |
| 5 | RF planner, 802.11r key distribution, usteer |
| 6 | Upgrade orchestration, telemetry, alerting |
| 7 | Device matrix expansion, hardware CI |

Phase 1 before Phase 2 is deliberate. The watchdog is what makes remote
iteration on everything else non-destructive.

---

## 12. To verify before building on it

- **RSTP with DSA offload alongside a bridged 4-addr wireless port.** The
  offloaded and software paths coexisting in one bridge is the assumption under
  §5.1.
- **`multicast_to_unicast` on a 4-addr AP vif.** Well-established for normal AP
  vifs; confirm on 4-addr.
- **Hot-standby association stability.** An STA associated but idle for days —
  confirm parents don't age it out, and that adding the port to the bridge is
  genuinely sub-100 ms rather than triggering a re-key.
- **Beacon IE size headroom.** `hw_announce` is ~60 bytes; confirm hostapd
  accepts it alongside RSN, FT, and WPS elements without truncation.
- **Announcement interval cost.** 1 s on wired is free. Confirm the beacon IE
  adds no measurable airtime at typical beacon intervals.
- **procd OOM score support.** Confirm the parameter name and that procd
  actually applies `oom_score_adj` per service — §2.4 depends on it, and it is
  the mechanism that replaced the RAM floor.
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
- **DPP in OpenWrt's wpad.** *Resolved from source, not hardware.* An earlier
  revision of this list asserted DPP needed OpenSSL or wolfSSL and not mbedTLS.
  That was wrong in both halves. In OpenWrt's hostapd Makefile, `CONFIG_DPP` and
  `CONFIG_DPP2` are set only under `LOCAL_VARIANT=full`, and there only for the
  **openssl** and **mbedtls** backends — the wolfssl `full` block omits DPP
  entirely. So `wpad-wolfssl` is disqualified, `wpad-mbedtls` is viable, and the
  real constraint is `full`: no `basic`, `mini`, `mesh` or `p2p` variant has DPP,
  which rules out the stock `wpad-basic-mbedtls`. `CONFIG_DPP3` is set nowhere.
  What remains unverified is whether mbedtls' EC backend covers DPP's curve
  operations at *runtime* — compiled-in is not working. Until that is measured,
  build against `wpad-openssl` and treat `wpad-mbedtls` as the size optimisation
  to try afterwards.
- **UCI can express the backhaul BSS.** *Resolved from source.* Config
  generation moved out of the hostapd package into `wifi-scripts`
  (`package/network/config/wifi-scripts/files/lib/netifd/hostapd.sh`), which
  handles `encryption 'dpp'` → `wpa_key_mgmt=DPP` and emits `dpp_connector`,
  `dpp_csign` and `dpp_netaccesskey` into both the AP's bss config and the
  supplicant's network block. No feed patch is needed to generate §5.10's config
  on either end. Note the separate `option dpp` boolean, which appends DPP
  *alongside* another AKM — a mixed-mode BSS, and not what this design wants.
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
- **Backhaul SSID is fixed at image build.** The SSID travels in the DPP
  configuration object and the connector is baked into the image (§5.11), so
  changing the backhaul SSID is a reflash of every WIRE. This is a consequence
  rather than an assumption, but it was not stated anywhere and it should be
  agreed rather than discovered.
- **DPP Network Introduction timing.** Measure the PMK derivation cost on the
  weakest target; it is EC work on every association, and a re-parenting storm
  after a gateway failure will run many at once.
- **Noise library size and maintenance.** Measure `noise-c` versus Monocypher
  plus a hand-written state machine in the built image, and assess upstream
  maintenance status before committing.
- **Gateway promotion time.** End-to-end from WAN loss on the old root to
  clients holding usable leases from the new one. Determines whether
  `dhcp-authoritative` plus short leases is sufficient or lease replication has
  to become load-bearing.

---

## Appendix: decision log

| Decision | Rationale |
|---|---|
| No OpenWrt fork; ASU + feed | Device breadth is inherited, not maintained |
| No resource gates at all | If it builds and boots, it ships; the forums own the rest |
| Role eligibility instead | Self-inflicted degradation is fine; becoming load-bearing while weak is not |
| Explicit OOM ordering | Replaces the RAM floor with a defined failure order rather than a random one |
| dnsmasq on every WIRE | Gateway becomes a runtime role, not an image variant |
| DHCP bound to elected root | Shipping a DHCP server everywhere makes rogue DHCP a live risk |
| WAN designation explicit | Inferring WAN from a lease promotes a WIRE plugged into the office LAN |
| Wired: trunk + RSTP | Preserves DSA and flow offload |
| Wireless: 4-addr AP/STA tree | Tree by construction; no loop to arbitrate |
| Rejected: batman-adv | Software netdev defeats offload; multipath not needed for a tree |
| Rejected: 802.11s + RSTP | One bridge port hides N peerings; STP cannot see the topology it must fix |
| Thin agent, brains in HEAD | Except the safety kernel, which cannot depend on the tunnel |
| Noise_XX, one stack for links and management | Same code authenticates a cable and the HEAD session |
| Raw X25519 keys, no X.509 | No RTC, so cert validity needs a clock that needs the network that needs auth |
| Authenticate links, don't encrypt them | MACsec forces every frame to the CPU and kills DSA offload |
| Signed peer list, gossiped by version | Revocation must propagate with the HEAD down |
| No `site_key`; announcements unauthenticated | An HMAC broadcast in a beacon is replayable, so it secured nothing |
| DPP for the backhaul BSS | Removes the last shared secret without adding a distribution problem |
| DPP connectors, not per-WIRE SAE | Signature validation makes backhaul AP config O(1) instead of O(N) |
| Connectors issued without expiry | No RTC; revocation lives in the Noise layer where it needs no clock |
| Connector baked at image build | The HEAD builds images, so the build *is* the out-of-band channel |
| Image cache key includes the defaults fragment | The connector is baked per WIRE, so the image is per WIRE, not per profile |
| Safety is its own package, not part of the agent | A shared package invites a shared process, and the watchdog must outlive the transport |
| `running`/`lastgood`/`candidate` are symlinks | A three-way directory rename has no atomic form; a power cut mid-swap must not leave no config |
| Confirm is one-way; absence rolls back | The watchdog cannot depend on the transport it exists to recover from |
| Bridge membership never delegated to hostapd | `wds_sta` auto-bridges at association, before the handshake that authorises it |
| Backhaul AP is not a bridge port | Per-STA netdevs are bridged individually; a shared quarantine bridge would connect unenrolled peers |
| `wpad-openssl` for first light | DPP is `full`-variant only; wolfssl has none, mbedtls is unproven at runtime |
| Uplink from path cost, not carrier | Carrier up with no path is a real and silent failure |
| Meshing default off | Silent wireless fallback is the failure mode being designed against |
