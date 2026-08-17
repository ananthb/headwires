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

// Manifest identifies a rendered set: which intent generation, for which
// WIRE, hashing which files. §9's drift detection compares these hashes.
type Manifest struct {
	Generation int64             `json:"generation"`
	WireID     string            `json:"wire_id"`
	Files      map[string]string `json:"files"` // path → sha256
}

// Render produces the tarball contents for one WIRE: config/* applied
// wholesale to /etc/config, gateway/* pre-staged for promotion (§5.9), and
// manifest.json. Deterministic byte-for-byte.
func Render(it *intent.Intent, w *intent.Wire, dev *Device, gen int64) (map[string][]byte, error) {
	if err := it.Validate(); err != nil {
		return nil, fmt.Errorf("refusing to render an invalid intent: %w", err)
	}

	files := map[string][]byte{
		"config/system":    renderSystem(it, w),
		"config/network":   renderNetwork(it, w),
		"config/wireless":  renderWireless(it, dev),
		"config/dhcp":      renderDHCP(it, false),
		"config/firewall":  renderFirewall(it, false),
		"config/headwire":  renderHeadwire(it, w, gen),
		"gateway/dhcp":     renderDHCP(it, true),
		"gateway/firewall": renderFirewall(it, true),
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

func renderNetwork(it *intent.Intent, w *intent.Wire) []byte {
	var f uciFile

	f.section("interface", "loopback")
	f.option("device", "lo")
	f.option("proto", "static")
	f.option("ipaddr", "127.0.0.1")
	f.option("netmask", "255.0.0.0")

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
	for _, v := range it.VLANs {
		vlanIDs = append(vlanIDs, v.ID)
	}
	sort.Ints(vlanIDs)
	for _, id := range vlanIDs {
		f.section("bridge-vlan", "")
		f.option("device", "br-fabric")
		f.optionInt("vlan", id)
	}

	// Management interface: DHCP client toward the elected root (§5.9).
	f.section("interface", "mgmt")
	f.option("device", fmt.Sprintf("br-fabric.%d", it.Site.MgmtVLAN))
	f.option("proto", "dhcp")
	f.option("hostname", hostname(w))

	// One anchor interface per VLAN: proto none, no addressing. Wireless
	// ifaces and firewall zones attach here; traffic switches, it does not
	// route, except at the gateway.
	for _, v := range sortedVLANs(it) {
		f.section("interface", vlanIfname(v.ID))
		f.option("device", fmt.Sprintf("br-fabric.%d", v.ID))
		f.option("proto", "none")
	}

	// The WAN interface exists wherever a WAN port is designated (§5.9),
	// down until promotion brings it up. Explicit designation only — port
	// role detection has no WAN outcome.
	if w.WANPort != "" {
		f.section("interface", "wan")
		f.option("device", w.WANPort)
		f.option("proto", "dhcp")
		f.optionBool("auto", false)
	}

	return f.bytes()
}

func renderWireless(it *intent.Intent, dev *Device) []byte {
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

	ssids := append([]intent.SSID(nil), it.SSIDs...)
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
			f.option("network", vlanIfname(s.VLAN))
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
func renderDHCP(it *intent.Intent, gateway bool) []byte {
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

	// The mgmt VLAN pool: WIREs themselves are the clients (§5.9).
	f.section("dhcp", "mgmt")
	f.option("interface", "mgmt")
	f.optionInt("start", 100)
	f.optionInt("limit", 150)
	f.option("leasetime", "1h")
	f.optionBool("ignore", !gateway)

	for _, v := range sortedVLANs(it) {
		if !v.DHCP {
			continue
		}
		f.section("dhcp", vlanIfname(v.ID))
		f.option("interface", vlanIfname(v.ID))
		f.optionInt("start", 100)
		f.optionInt("limit", 150)
		f.option("leasetime", "1h")
		f.optionBool("ignore", !gateway)
	}

	return f.bytes()
}

// renderFirewall emits fw4 config. Baseline: mgmt accepts input, user zones
// forward only within themselves. The gateway variant adds the wan zone with
// NAT and forwards internet-flagged zones out (§5.9). Both are in every
// tarball so promotion needs no HEAD round-trip.
func renderFirewall(it *intent.Intent, gateway bool) []byte {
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

	zones := append([]intent.Zone(nil), it.Zones...)
	sort.Slice(zones, func(a, b int) bool { return zones[a].Name < zones[b].Name })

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
func renderHeadwire(it *intent.Intent, w *intent.Wire, gen int64) []byte {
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

func sortedVLANs(it *intent.Intent) []intent.VLAN {
	vs := append([]intent.VLAN(nil), it.VLANs...)
	sort.Slice(vs, func(a, b int) bool { return vs[a].ID < vs[b].ID })
	return vs
}

func vlanIfname(id int) string {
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
