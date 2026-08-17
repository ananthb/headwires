// Package intent is the HEAD's intent store (design §7).
//
// Intent is everything an operator decides: the site, its VLANs, zones, SSIDs,
// port profiles, and the adopted WIREs. It is generation-numbered and
// append-only — every change is a new generation, the audit trail is the
// generation table itself, and whole-network rollback is one insert pointing
// at an old generation's content (§7). Nothing here is device-observed state;
// that arrives over telemetry and is deliberately not in this store.
package intent

import (
	"fmt"
	"net/netip"
	"regexp"
	"strings"
)

// Intent is one complete generation of operator decisions. It is stored and
// replicated as a document, whole: the renderer consumes all of it, a
// generation is immutable once written, and cross-references are validated at
// the boundary rather than by the schema.
type Intent struct {
	Site         Site          `json:"site"`
	VLANs        []VLAN        `json:"vlans"`
	Zones        []Zone        `json:"zones"`
	SSIDs        []SSID        `json:"ssids"`
	PortProfiles []PortProfile `json:"port_profiles"`
	Wires        []Wire        `json:"wires"`
}

type Site struct {
	SiteID string `json:"site_id"`
	Name   string `json:"name"`

	// Domain is the site's local DNS domain (§5.9). The gateway is
	// authoritative for it; every WIRE forwards to the gateway.
	Domain string `json:"domain"`

	// Country is the regulatory domain, ISO 3166-1 alpha-2.
	Country string `json:"country"`

	MgmtVLAN   int    `json:"mgmt_vlan"`
	MgmtSubnet string `json:"mgmt_subnet"`

	// Meshing is the site-level default (§5.8), off unless enabled. Per-WIRE
	// override lives on the Wire.
	Meshing bool `json:"meshing,omitempty"`

	// Adoption is "open" or "strict" (§5.11). Empty means open.
	Adoption string `json:"adoption,omitempty"`
}

type VLAN struct {
	ID   int    `json:"id"`
	Name string `json:"name"`

	// Subnet is the VLAN's IPv4 subnet in CIDR form. The gateway addresses
	// itself at the first host and serves the DHCP pool from it (§5.9).
	Subnet string `json:"subnet"`

	// DHCP enables a pool for this VLAN on whichever WIRE is the elected
	// root. The pool itself is rendered everywhere and armed only by
	// promotion (§5.9).
	DHCP bool `json:"dhcp,omitempty"`
}

// Zone groups VLANs under one forwarding policy. Traffic forwards freely
// inside a zone, never between zones, and to the internet iff Internet is set
// (applied at the gateway; §5.9).
type Zone struct {
	Name     string `json:"name"`
	VLANs    []int  `json:"vlans"`
	Internet bool   `json:"internet,omitempty"`
}

type SSID struct {
	Name       string `json:"name"`
	VLAN       int    `json:"vlan"`
	Passphrase string `json:"passphrase"`

	// Security is psk2, sae, or sae-mixed. Client SSIDs keep ordinary PSK and
	// SAE — their credentials are user data (§3).
	Security string `json:"security"`

	// Bands lists the radio bands this SSID is broadcast on: 2g, 5g, 6g.
	// Empty means every band the device has.
	Bands []string `json:"bands,omitempty"`

	// Isolate blocks client-to-client traffic within the BSS.
	Isolate bool `json:"isolate,omitempty"`
}

// PortProfile is what an access port becomes: untagged member of one VLAN
// (§5.3). Trunks are not profiles — they are the fabric's own links, detected
// and authenticated at runtime, and no operator decision applies to them.
type PortProfile struct {
	Name string `json:"name"`
	PVID int    `json:"pvid"`
}

// Wire is an adopted device. Identity fields are written by adoption, not by
// hand; the rest are operator decisions about this device.
type Wire struct {
	WireID string `json:"wire_id"`
	PubKey string `json:"pubkey"`
	Name   string `json:"name,omitempty"`

	// WANPort names the physical port facing upstream, explicitly (§5.9).
	// Never inferred; empty means this WIRE has no WAN.
	WANPort string `json:"wan_port,omitempty"`

	// Meshing overrides the site default for this WIRE when set (§5.8).
	Meshing *bool `json:"meshing,omitempty"`

	// Ports maps physical port names to port profile names. Unlisted ports
	// take the fabric's runtime role detection (§5.3) with no profile —
	// silence on a port means access with the site's default behaviour.
	Ports map[string]string `json:"ports,omitempty"`
}

var (
	nameRe   = regexp.MustCompile(`^[a-z0-9][a-z0-9_-]{0,31}$`)
	wireIDRe = regexp.MustCompile(`^[0-9a-f]{12}$`)
	portRe   = regexp.MustCompile(`^[a-z0-9][a-z0-9._-]{0,15}$`)
)

// Validate checks internal consistency. It runs before a generation is
// written, so the store never holds an intent the renderer cannot consume.
func (it *Intent) Validate() error {
	s := &it.Site
	if s.SiteID == "" {
		return fmt.Errorf("site: site_id is required")
	}
	if s.Domain != "" && !nameRe.MatchString(s.Domain) {
		return fmt.Errorf("site: domain %q is not a bare lowercase label", s.Domain)
	}
	if len(s.Country) != 2 || strings.ToUpper(s.Country) != s.Country {
		return fmt.Errorf("site: country %q is not ISO 3166-1 alpha-2", s.Country)
	}
	if s.MgmtVLAN < 1 || s.MgmtVLAN > 4094 {
		return fmt.Errorf("site: mgmt_vlan %d out of range", s.MgmtVLAN)
	}
	if err := validSubnet(s.MgmtSubnet); err != nil {
		return fmt.Errorf("site: mgmt_subnet: %w", err)
	}
	switch s.Adoption {
	case "", "open", "strict":
	default:
		return fmt.Errorf("site: adoption %q is not open or strict", s.Adoption)
	}

	vlans := make(map[int]*VLAN, len(it.VLANs))
	for i := range it.VLANs {
		v := &it.VLANs[i]
		if v.ID < 1 || v.ID > 4094 {
			return fmt.Errorf("vlan %d: id out of range", v.ID)
		}
		if v.ID == s.MgmtVLAN {
			return fmt.Errorf("vlan %d: collides with mgmt_vlan; the management VLAN is infrastructure and carries no user traffic", v.ID)
		}
		if !nameRe.MatchString(v.Name) {
			return fmt.Errorf("vlan %d: name %q is not a lowercase label", v.ID, v.Name)
		}
		if _, dup := vlans[v.ID]; dup {
			return fmt.Errorf("vlan %d: duplicate id", v.ID)
		}
		if err := validSubnet(v.Subnet); err != nil {
			return fmt.Errorf("vlan %d: subnet: %w", v.ID, err)
		}
		vlans[v.ID] = v
	}

	zoned := make(map[int]string)
	for _, z := range it.Zones {
		if !nameRe.MatchString(z.Name) {
			return fmt.Errorf("zone %q: name is not a lowercase label", z.Name)
		}
		if len(z.VLANs) == 0 {
			return fmt.Errorf("zone %q: has no vlans", z.Name)
		}
		for _, id := range z.VLANs {
			if _, ok := vlans[id]; !ok {
				return fmt.Errorf("zone %q: vlan %d does not exist", z.Name, id)
			}
			if prev, taken := zoned[id]; taken {
				return fmt.Errorf("zone %q: vlan %d already in zone %q — a vlan has exactly one forwarding policy", z.Name, id, prev)
			}
			zoned[id] = z.Name
		}
	}

	ssids := make(map[string]bool)
	for _, w := range it.SSIDs {
		if w.Name == "" || len(w.Name) > 32 {
			return fmt.Errorf("ssid %q: name must be 1-32 bytes", w.Name)
		}
		if ssids[w.Name] {
			return fmt.Errorf("ssid %q: duplicate", w.Name)
		}
		ssids[w.Name] = true
		if _, ok := vlans[w.VLAN]; !ok {
			return fmt.Errorf("ssid %q: vlan %d does not exist", w.Name, w.VLAN)
		}
		if len(w.Passphrase) < 8 || len(w.Passphrase) > 63 {
			return fmt.Errorf("ssid %q: passphrase must be 8-63 characters", w.Name)
		}
		switch w.Security {
		case "psk2", "sae", "sae-mixed":
		default:
			return fmt.Errorf("ssid %q: security %q is not psk2, sae or sae-mixed", w.Name, w.Security)
		}
		for _, b := range w.Bands {
			if b != "2g" && b != "5g" && b != "6g" {
				return fmt.Errorf("ssid %q: band %q is not 2g, 5g or 6g", w.Name, b)
			}
		}
	}

	profiles := make(map[string]bool)
	for _, p := range it.PortProfiles {
		if !nameRe.MatchString(p.Name) {
			return fmt.Errorf("port profile %q: name is not a lowercase label", p.Name)
		}
		if profiles[p.Name] {
			return fmt.Errorf("port profile %q: duplicate", p.Name)
		}
		profiles[p.Name] = true
		if _, ok := vlans[p.PVID]; !ok {
			return fmt.Errorf("port profile %q: pvid %d does not exist", p.Name, p.PVID)
		}
	}

	wires := make(map[string]bool)
	for _, w := range it.Wires {
		if !wireIDRe.MatchString(w.WireID) {
			return fmt.Errorf("wire %q: wire_id is not 12 hex characters", w.WireID)
		}
		if wires[w.WireID] {
			return fmt.Errorf("wire %s: duplicate", w.WireID)
		}
		wires[w.WireID] = true
		if w.PubKey == "" {
			return fmt.Errorf("wire %s: pubkey is required — identity is key material (§3)", w.WireID)
		}
		if w.WANPort != "" && !portRe.MatchString(w.WANPort) {
			return fmt.Errorf("wire %s: wan_port %q is not a port name", w.WireID, w.WANPort)
		}
		for port, profile := range w.Ports {
			if !portRe.MatchString(port) {
				return fmt.Errorf("wire %s: port %q is not a port name", w.WireID, port)
			}
			if !profiles[profile] {
				return fmt.Errorf("wire %s: port %s references profile %q which does not exist", w.WireID, port, profile)
			}
			if port == w.WANPort {
				return fmt.Errorf("wire %s: port %s is the wan port and cannot carry a profile", w.WireID, port)
			}
		}
	}

	return nil
}

// MeshingFor resolves §5.8's site default plus per-WIRE override.
func (it *Intent) MeshingFor(w *Wire) bool {
	if w.Meshing != nil {
		return *w.Meshing
	}
	return it.Site.Meshing
}

// WireByID finds an adopted WIRE.
func (it *Intent) WireByID(id string) (*Wire, bool) {
	for i := range it.Wires {
		if it.Wires[i].WireID == id {
			return &it.Wires[i], true
		}
	}
	return nil, false
}

func validSubnet(s string) error {
	p, err := netip.ParsePrefix(s)
	if err != nil {
		return fmt.Errorf("%q is not CIDR", s)
	}
	if !p.Addr().Is4() {
		return fmt.Errorf("%q is not IPv4", s)
	}
	if p.Bits() > 30 {
		return fmt.Errorf("%q leaves no room for hosts", s)
	}
	if p.Addr() != p.Masked().Addr() {
		return fmt.Errorf("%q has host bits set", s)
	}
	return nil
}
