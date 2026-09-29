// Package render turns an intent generation into the complete UCI file set
// for one WIRE (design §7, §6.3).
//
// The output is the whole config: the WIRE applies it wholesale and never
// merges (invariant 4). Two rules shape everything here:
//
//   - Runtime state is not rendered. Bridge port membership, uplink choice,
//     gateway role, backhaul vifs — all decided on the device by the fabric
//     daemon, because they must keep working with the HEAD unreachable
//     (invariant 1). The renderer emits the decisions an operator made, and
//     the anchors the fabric daemon attaches runtime state to.
//
//   - Nothing secret for the backhaul. The backhaul vifs need the WIRE's DPP
//     keys, which never leave the device (§3), so those vifs are created by
//     headwire-wifi locally. The rendered wireless config carries client
//     SSIDs only — their credentials are user data.
package render

import (
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"net/netip"
	"sort"

	"golang.org/x/crypto/blake2s"

	"github.com/headwires/head/internal/intent"
)

// Radio is one physical radio on the device, learned from board info at
// adoption, never from intent — hardware is observed, not declared.
type Radio struct {
	Name string `json:"name"` // e.g. radio0
	Path string `json:"path"` // devicetree/PCI path, stable across reboots
	Band string `json:"band"` // 2g, 5g, 6g
}

// Device is what adoption learned about the hardware.
type Device struct {
	Radios []Radio `json:"radios"`
}

// scope is how much of the intent a render carries. The full config carries
// every operator decision; the bootstrap config carries none of them: no VLAN
// but mgmt, no zones, no client SSIDs, no port profiles.
type scope struct {
	vlans []intent.VLAN
	zones []intent.Zone
	ssids []intent.SSID
	ports bool
}

// Manifest identifies a rendered set: which intent generation, for which
// WIRE, hashing which files. §9's drift detection compares these hashes.
type Manifest struct {
	Generation int64             `json:"generation"`
	WireID     string            `json:"wire_id"`
	Files      map[string]string `json:"files"` // path → sha256
}

// Render produces the tarball contents for one WIRE: config/* applied
// wholesale to /etc/config, gateway/* pre-staged for promotion (§5.9),
// bootstrap/config/* as the WIRE's last-resort fallback (§6.4), and
// manifest.json. Deterministic byte-for-byte.
func Render(it *intent.Intent, w *intent.Wire, dev *Device, gen int64) (map[string][]byte, error) {
	if err := it.Validate(); err != nil {
		return nil, fmt.Errorf("refusing to render an invalid intent: %w", err)
	}
	mgmtAddr, err := MgmtAddr(it.Site.SiteID, it.Site.MgmtVLAN, w.WireID)
	if err != nil {
		return nil, err
	}

	full := scope{
		vlans: effectiveVLANs(it),
		zones: effectiveZones(it),
		ssids: it.SSIDs,
		ports: true,
	}

	// The bootstrap config is the empty scope: fabric formation and the
	// tunnel, nothing else (§6.4). Rendered into every generation so the
	// WIRE always holds a current one, including before anything was ever
	// confirmed.
	var boot scope

	files := map[string][]byte{
		"config/system":             renderSystem(it, w),
		"config/network":            renderNetwork(it, w, mgmtAddr, full),
		"config/wireless":           renderWireless(it, dev, full),
		"config/dhcp":               renderDHCP(it, full, false),
		"config/firewall":           renderFirewall(it, full, false),
		"config/headwire":           renderHeadwire(it, w, gen, full),
		"gateway/dhcp":              renderDHCP(it, full, true),
		"gateway/firewall":          renderFirewall(it, full, true),
		"bootstrap/config/system":   renderSystem(it, w),
		"bootstrap/config/network":  renderNetwork(it, w, mgmtAddr, boot),
		"bootstrap/config/wireless": renderWireless(it, dev, boot),
		"bootstrap/config/dhcp":     renderDHCP(it, boot, false),
		"bootstrap/config/firewall": renderFirewall(it, boot, false),
		"bootstrap/config/headwire": renderHeadwire(it, w, gen, boot),
	}

	m := Manifest{Generation: gen, WireID: w.WireID, Files: make(map[string]string, len(files))}
	for path, content := range files {
		sum := sha256.Sum256(content)
		m.Files[path] = hex.EncodeToString(sum[:])
	}

	// encoding/json sorts map keys, so the manifest is deterministic too.
	raw, err := json.MarshalIndent(&m, "", "  ")
	if err != nil {
		return nil, err
	}
	files["manifest.json"] = append(raw, '\n')

	return files, nil
}

// BackhaulSSID derives the hidden backhaul SSID from the site identity:
// hw- plus the first 12 hex characters of BLAKE2s(site_id). Nothing
// configures it and nothing displays it (§5.4) — every WIRE computes the same
// name from the seed it already holds.
func BackhaulSSID(siteID string) string {
	sum := blake2s.Sum256([]byte(siteID))
	return "hw-" + hex.EncodeToString(sum[:])[:12]
}

// ULAPrefix derives the site's RFC 4193 /48 from site_id (§5.12): fd plus a
// 40-bit global ID from the same well as the backhaul SSID. The RFC wants the
// global ID pseudorandom; a hash of the site identity is exactly that, and it
// makes the prefix derivable everywhere instead of configured anywhere.
func ULAPrefix(siteID string) netip.Prefix {
	sum := blake2s.Sum256([]byte("hw-ula:" + siteID))
	var a [16]byte
	a[0] = 0xfd
	copy(a[1:6], sum[:5])
	return netip.PrefixFrom(netip.AddrFrom16(a), 48)
}

// VLANULA is a VLAN's /64 inside the site prefix: <site>:<vlan-id>::/64.
func VLANULA(siteID string, vlan int) netip.Prefix {
	a := ULAPrefix(siteID).Addr().As16()
	a[6] = byte(vlan >> 8)
	a[7] = byte(vlan)
	return netip.PrefixFrom(netip.AddrFrom16(a), 64)
}

// MgmtAddr is a WIRE's management address: the 48-bit wire_id as the
// interface identifier in the management VLAN's ULA /64 (§5.12). Derived on
// both ends — no DHCP, no lease, and the HEAD computes any WIRE's address
// from the peer list alone.
func MgmtAddr(siteID string, mgmtVLAN int, wireID string) (netip.Addr, error) {
	raw, err := hex.DecodeString(wireID)
	if err != nil || len(raw) != 6 {
		return netip.Addr{}, fmt.Errorf("wire_id %q is not 12 hex characters", wireID)
	}
	a := VLANULA(siteID, mgmtVLAN).Addr().As16()
	copy(a[10:16], raw)
	return netip.AddrFrom16(a), nil
}

// IPv4Subnet is a VLAN's derived compatibility subnet: 10.x.y.0/24 with x.y
// from BLAKE2s(site_id ‖ vlan-id) (§5.12). Intent may override it; the
// infrastructure itself never depends on it.
func IPv4Subnet(siteID string, vlan int) string {
	sum := blake2s.Sum256([]byte(fmt.Sprintf("hw-v4:%s:%d", siteID, vlan)))
	return fmt.Sprintf("10.%d.%d.0/24", sum[0], sum[1])
}

func hostname(w *intent.Wire) string {
	if w.Name != "" {
		return w.Name
	}
	return "wire-" + w.WireID
}

func renderSystem(it *intent.Intent, w *intent.Wire) []byte {
	var f uciFile
	f.section("system", "")
	f.option("hostname", hostname(w))
	f.option("timezone", "UTC")
	f.option("zonename", "UTC")
	return f.bytes()
}

func renderNetwork(it *intent.Intent, w *intent.Wire, mgmtAddr netip.Addr, s scope) []byte {
	var f uciFile

	f.section("interface", "loopback")
	f.option("device", "lo")
	f.option("proto", "static")
	f.option("ipaddr", "127.0.0.1")
	f.option("netmask", "255.0.0.0")

	// The derived site ULA (§5.12). netifd assigns per-interface /64s from
	// it; the value is computable from the seed and is written here so every
	// consumer on the device agrees without re-deriving.
	f.section("globals", "globals")
	f.option("ula_prefix", ULAPrefix(it.Site.SiteID).String())

	// One VLAN-filtering bridge (§5.1). No ports are rendered: membership is
	// runtime state owned by headwire-fabric — quarantine first, bridge after
	// authentication (§5.3), never from static config.
	f.section("device", "")
	f.comment("ports are managed by headwire-fabric at runtime (§5.3); do not add any here")
	f.option("name", "br-fabric")
	f.option("type", "bridge")
	f.optionBool("vlan_filtering", true)

	// bridge-vlan sections declare the VLAN set so the fabric daemon knows
	// what a trunk carries; port lists stay runtime.
	vlanIDs := []int{it.Site.MgmtVLAN}
	for _, v := range s.vlans {
		vlanIDs = append(vlanIDs, v.ID)
	}
	sort.Ints(vlanIDs)
	for _, id := range vlanIDs {
		f.section("bridge-vlan", "")
		f.option("device", "br-fabric")
		f.optionInt("vlan", id)
	}

	// Management interface: static derived ULA, wire_id as the interface
	// identifier (§5.12). No DHCP, no lease, no dependency on the root
	// election — a WIRE is reachable the moment its trunk authenticates.
	f.section("interface", "mgmt")
	f.option("device", fmt.Sprintf("br-fabric.%d", it.Site.MgmtVLAN))
	f.option("proto", "static")
	f.option("ip6addr", mgmtAddr.String()+"/64")

	// One anchor interface per VLAN: proto none, no addressing. Wireless
	// ifaces and firewall zones attach here; traffic switches, it does not
	// route, except at the gateway — where promotion adds the addresses at
	// runtime (§5.9).
	for _, v := range s.vlans {
		f.section("interface", vlanIfname(v.ID))
		f.option("device", fmt.Sprintf("br-fabric.%d", v.ID))
		f.option("proto", "none")
	}

	// WAN interfaces exist wherever a WAN port is designated (§5.9), down
	// until promotion brings them up. Explicit designation only — port role
	// detection has no WAN outcome. wan6 requests prefix delegation (§5.12).
	if w.WANPort != "" {
		f.section("interface", "wan")
		f.option("device", w.WANPort)
		f.option("proto", "dhcp")
		f.optionBool("auto", false)

		f.section("interface", "wan6")
		f.option("device", w.WANPort)
		f.option("proto", "dhcpv6")
		f.option("reqaddress", "try")
		f.option("reqprefix", "auto")
		f.optionBool("auto", false)
	}

	return f.bytes()
}

func renderWireless(it *intent.Intent, dev *Device, s scope) []byte {
	var f uciFile

	f.comment("client SSIDs only; backhaul vifs are created by headwire-wifi with")
	f.comment("device-local key material (§3, §5.4) and never appear in rendered config")

	radios := append([]Radio(nil), dev.Radios...)
	sort.Slice(radios, func(a, b int) bool { return radios[a].Name < radios[b].Name })

	for _, r := range radios {
		f.section("wifi-device", r.Name)
		f.option("type", "mac80211")
		f.option("path", r.Path)
		f.option("band", r.Band)
		// Channel is owned by the RF planner (§7.1); auto until it exists.
		f.option("channel", "auto")
		f.option("country", it.Site.Country)
		f.optionBool("disabled", false)
	}

	ssids := append([]intent.SSID(nil), s.ssids...)
	sort.Slice(ssids, func(a, b int) bool { return ssids[a].Name < ssids[b].Name })

	for i, s := range ssids {
		for _, r := range radios {
			if !ssidOnBand(&s, r.Band) {
				continue
			}
			f.section("wifi-iface", fmt.Sprintf("ssid%d_%s", i, r.Name))
			f.option("device", r.Name)
			f.option("mode", "ap")
			f.option("ssid", s.Name)
			f.option("encryption", s.Security)
			f.option("key", s.Passphrase)
			// VLAN 0 is an SSID on the implicit lan network (§5.12).
			net := s.VLAN
			if net == 0 {
				net = 1
			}
			f.option("network", vlanIfname(net))
			if s.Isolate {
				f.optionBool("isolate", true)
			}
		}
	}

	return f.bytes()
}

// renderDHCP emits the dnsmasq config. Pools are rendered everywhere and
// ignored everywhere except on the elected root: baseline carries ignore=1,
// the gateway variant ignore=0, and promotion swaps which file is live
// (§5.9). DNS-wise every WIRE is a caching forwarder; the servers file is
// runtime state written by the fabric daemon as the root moves.
func renderDHCP(it *intent.Intent, s scope, gateway bool) []byte {
	var f uciFile

	f.section("dnsmasq", "")
	f.optionBool("domainneeded", true)
	f.optionBool("localise_queries", true)
	if it.Site.Domain != "" {
		f.option("local", "/"+it.Site.Domain+"/")
		f.option("domain", it.Site.Domain)
	}
	f.option("serversfile", "/var/run/headwire/dns.servers")
	if gateway {
		// A client renewing a lease this server does not know gets a NAK and
		// re-DISCOVERs promptly — the mitigation that makes gateway failover
		// tolerable (§5.9).
		f.optionBool("authoritative", true)
	}

	// No pool for the management VLAN: management addresses are derived, not
	// leased (§5.12).

	for _, v := range s.vlans {
		if v.NoDHCP {
			continue
		}
		f.section("dhcp", vlanIfname(v.ID))
		f.option("interface", vlanIfname(v.ID))
		f.optionInt("start", 100)
		f.optionInt("limit", 150)
		f.option("leasetime", "1h")
		f.optionBool("ignore", !gateway)
		if gateway {
			// The elected root is the site's router advertisement and
			// DHCPv6 source, delegated prefix plus ULA (§5.12). Role-gated
			// exactly like the v4 pool.
			f.option("ra", "server")
			f.option("dhcpv6", "server")
		}
	}

	return f.bytes()
}

// renderFirewall emits fw4 config. Baseline: mgmt accepts input, user zones
// forward only within themselves. The gateway variant adds the wan zone with
// NAT and forwards internet-flagged zones out (§5.9). Both are in every
// tarball so promotion needs no HEAD round-trip.
func renderFirewall(it *intent.Intent, s scope, gateway bool) []byte {
	var f uciFile

	f.section("defaults", "")
	f.option("input", "REJECT")
	f.option("output", "ACCEPT")
	f.option("forward", "REJECT")
	f.optionBool("synflood_protect", true)

	f.section("zone", "")
	f.option("name", "mgmt")
	f.list("network", "mgmt")
	f.option("input", "ACCEPT")
	f.option("output", "ACCEPT")
	f.option("forward", "REJECT")

	zones := s.zones

	for _, z := range zones {
		f.section("zone", "")
		f.option("name", z.Name)
		ids := append([]int(nil), z.VLANs...)
		sort.Ints(ids)
		for _, id := range ids {
			f.list("network", vlanIfname(id))
		}
		f.option("input", "REJECT")
		f.option("output", "ACCEPT")
		// Forwarding within a zone; between zones stays REJECT by default
		// policy, with no exception mechanism — zones are the isolation
		// boundary, not a suggestion.
		f.option("forward", "ACCEPT")

		// Clients need DHCP and DNS from their gateway regardless of zone
		// input policy.
		f.section("rule", "")
		f.option("name", "allow-dhcp-dns-"+z.Name)
		f.option("src", z.Name)
		f.option("dest_port", "53 67")
		f.option("target", "ACCEPT")
	}

	if gateway {
		f.section("zone", "")
		f.option("name", "wan")
		f.list("network", "wan")
		f.list("network", "wan6")
		f.option("input", "REJECT")
		f.option("output", "ACCEPT")
		f.option("forward", "REJECT")
		f.optionBool("masq", true)
		f.optionBool("mtu_fix", true)

		for _, z := range zones {
			if !z.Internet {
				continue
			}
			f.section("forwarding", "")
			f.option("src", z.Name)
			f.option("dest", "wan")
		}
	}

	return f.bytes()
}

// renderHeadwire is the fabric daemon's own config: the operator decisions it
// enforces locally, and the generation number that §9's drift detection
// reports back.
func renderHeadwire(it *intent.Intent, w *intent.Wire, gen int64, s scope) []byte {
	var f uciFile

	f.section("headwire", "main")
	f.option("generation", fmt.Sprintf("%d", gen))
	f.option("site_id", it.Site.SiteID)
	f.optionInt("mgmt_vlan", it.Site.MgmtVLAN)
	f.optionBool("meshing", it.MeshingFor(w))
	adoption := it.Site.Adoption
	if adoption == "" {
		adoption = "open"
	}
	f.option("adoption", adoption)
	if w.WANPort != "" {
		f.option("wan_port", w.WANPort)
	}

	if !s.ports {
		return f.bytes()
	}

	ports := make([]string, 0, len(w.Ports))
	for p := range w.Ports {
		ports = append(ports, p)
	}
	sort.Strings(ports)
	for _, p := range ports {
		f.section("port", "")
		f.option("name", p)
		f.option("profile", w.Ports[p])
	}

	profiles := append([]intent.PortProfile(nil), it.PortProfiles...)
	sort.Slice(profiles, func(a, b int) bool { return profiles[a].Name < profiles[b].Name })
	for _, p := range profiles {
		f.section("profile", p.Name)
		f.optionInt("pvid", p.PVID)
	}

	return f.bytes()
}

// effectiveVLANs is the VLAN set the renderer works from: the declared VLANs,
// or the implicit lan network when the site declares none (§5.12). VLAN 1 is
// internal to that synthesis and never operator-visible.
func effectiveVLANs(it *intent.Intent) []intent.VLAN {
	if len(it.VLANs) == 0 {
		return []intent.VLAN{{ID: 1, Name: "lan"}}
	}
	vs := append([]intent.VLAN(nil), it.VLANs...)
	sort.Slice(vs, func(a, b int) bool { return vs[a].ID < vs[b].ID })
	return vs
}

// effectiveZones is the declared zones, or a default that matches why anyone
// declares a VLAN at all: each VLAN its own zone with internet access.
// Separation is the default, sharing is a declaration — a VLAN created and
// not zoned must not silently forward into its neighbours (§5.12).
func effectiveZones(it *intent.Intent) []intent.Zone {
	if len(it.Zones) > 0 {
		zs := append([]intent.Zone(nil), it.Zones...)
		sort.Slice(zs, func(a, b int) bool { return zs[a].Name < zs[b].Name })
		return zs
	}
	var zs []intent.Zone
	for _, v := range effectiveVLANs(it) {
		zs = append(zs, intent.Zone{Name: v.Name, VLANs: []int{v.ID}, Internet: true})
	}
	return zs
}

func vlanIfname(id int) string {
	if id == 1 {
		return "lan"
	}
	return fmt.Sprintf("vlan%d", id)
}

func ssidOnBand(s *intent.SSID, band string) bool {
	if len(s.Bands) == 0 {
		return true
	}
	for _, b := range s.Bands {
		if b == band {
			return true
		}
	}
	return false
}

// GatewayAddr is the address the gateway takes on a VLAN when promoted: the
// subnet's first host (§5.9). Derived, not configured — the promote script
// applies it at runtime, since gateway is a role and roles are not rendered.
func GatewayAddr(subnet string) (string, error) {
	p, err := netip.ParsePrefix(subnet)
	if err != nil {
		return "", err
	}
	return p.Masked().Addr().Next().String(), nil
}
