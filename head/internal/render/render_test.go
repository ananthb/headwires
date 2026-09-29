package render

import (
	"bytes"
	"strings"
	"testing"

	"github.com/headwires/head/internal/intent"
)

func testIntent() *intent.Intent {
	return &intent.Intent{
		Site: intent.Site{
			SiteID: "example-site", Name: "example", Domain: "lan",
			Country: "DE", MgmtVLAN: 99,
		},
		VLANs: []intent.VLAN{
			{ID: 20, Name: "guest", IPv4Subnet: "10.0.20.0/24"},
			{ID: 10, Name: "office"},
		},
		Zones: []intent.Zone{
			{Name: "office", VLANs: []int{10}, Internet: true},
			{Name: "guest", VLANs: []int{20}, Internet: true},
		},
		SSIDs: []intent.SSID{
			{Name: "Example", VLAN: 10, Passphrase: "it's a pass", Security: "sae-mixed"},
			{Name: "Example Guest", VLAN: 20, Passphrase: "guests4ever", Security: "psk2", Bands: []string{"2g"}, Isolate: true},
		},
		PortProfiles: []intent.PortProfile{{Name: "office", PVID: 10}},
		Wires: []intent.Wire{{
			WireID: "a1b2c3d4e5f6", PubKey: "k1", Name: "closet",
			WANPort: "eth1", Ports: map[string]string{"lan2": "office"},
		}},
	}
}

func testDevice() *Device {
	return &Device{Radios: []Radio{
		{Name: "radio0", Path: "platform/soc/wifi@0", Band: "2g"},
		{Name: "radio1", Path: "platform/soc/wifi@1", Band: "5g"},
	}}
}

func render(t *testing.T) map[string][]byte {
	t.Helper()
	it := testIntent()
	files, err := Render(it, &it.Wires[0], testDevice(), 7)
	if err != nil {
		t.Fatal(err)
	}
	return files
}

func TestRenderDeterministic(t *testing.T) {
	a, b := render(t), render(t)
	for path, content := range a {
		if !bytes.Equal(content, b[path]) {
			t.Errorf("%s differs between identical renders", path)
		}
	}
	if len(a) != len(b) {
		t.Error("file sets differ between identical renders")
	}
}

func TestRenderShape(t *testing.T) {
	files := render(t)

	for _, want := range []string{
		"config/system", "config/network", "config/wireless", "config/dhcp",
		"config/firewall", "config/headwire", "gateway/dhcp", "gateway/firewall",
		"manifest.json",
	} {
		if _, ok := files[want]; !ok {
			t.Errorf("missing %s", want)
		}
	}

	network := string(files["config/network"])
	// Invariant 3 / §5.3: bridge port membership is runtime state. A ports
	// list in rendered config would bridge before authentication.
	if strings.Contains(network, "list ports") {
		t.Error("network config renders bridge ports; membership belongs to headwire-fabric")
	}
	if !strings.Contains(network, "option vlan_filtering '1'") {
		t.Error("br-fabric is not VLAN-filtering")
	}
	// WAN stays down until promotion (§5.9).
	if !strings.Contains(network, "option auto '0'") {
		t.Error("wan interface is not rendered down")
	}

	wireless := string(files["config/wireless"])
	if strings.Contains(wireless, "dpp") || strings.Contains(wireless, BackhaulSSID("example-site")) {
		t.Error("backhaul leaked into rendered wireless config; it is device-local (§5.4)")
	}
	// Band-restricted SSID appears once, on the 2g radio only.
	if strings.Count(wireless, "'Example Guest'") != 1 {
		t.Error("band-limited SSID not limited to its band")
	}
	if strings.Count(wireless, "'Example'") != 2 {
		t.Error("all-bands SSID not on both radios")
	}
	// UCI quoting survives an embedded quote in user data.
	if !strings.Contains(wireless, `'it'\''s a pass'`) {
		t.Error("passphrase quoting broken")
	}

	// Baseline pools ignored, gateway pools armed — same pools (§5.9).
	if !strings.Contains(string(files["config/dhcp"]), "option ignore '1'") {
		t.Error("baseline dhcp pools not ignored")
	}
	if strings.Contains(string(files["gateway/dhcp"]), "option ignore '1'") {
		t.Error("gateway dhcp pools still ignored")
	}
	if !strings.Contains(string(files["gateway/dhcp"]), "option authoritative '1'") {
		t.Error("gateway dnsmasq not authoritative (§5.9)")
	}

	// NAT and wan zone exist only in the gateway ruleset.
	if strings.Contains(string(files["config/firewall"]), "'wan'") {
		t.Error("baseline firewall carries a wan zone")
	}
	gw := string(files["gateway/firewall"])
	if !strings.Contains(gw, "option masq '1'") || !strings.Contains(gw, "option dest 'wan'") {
		t.Error("gateway firewall lacks NAT or forwardings")
	}

	hw := string(files["config/headwire"])
	if !strings.Contains(hw, "option generation '7'") {
		t.Error("generation not in headwire config; drift detection needs it (§9)")
	}
	if !strings.Contains(hw, "option wan_port 'eth1'") {
		t.Error("wan designation not rendered (§5.9)")
	}
}

func TestIPv6Native(t *testing.T) {
	files := render(t)
	network := string(files["config/network"])

	ula := ULAPrefix("example-site")
	if !strings.Contains(network, "option ula_prefix '"+ula.String()+"'") {
		t.Error("derived site ULA not in network config (§5.12)")
	}

	// Management is static derived ULA — no DHCP, no lease, no v4 (§5.12).
	mgmt, err := MgmtAddr("example-site", 99, "a1b2c3d4e5f6")
	if err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(network, "option ip6addr '"+mgmt.String()+"/64'") {
		t.Error("mgmt interface lacks the derived ULA address")
	}
	if !strings.HasSuffix(mgmt.String(), "a1b2:c3d4:e5f6") {
		t.Errorf("wire_id not the interface identifier: %s", mgmt)
	}
	if strings.Contains(string(files["config/dhcp"]), "'mgmt'") {
		t.Error("dhcp config touches the management VLAN; mgmt addresses are derived, not leased")
	}

	// PD requested on wan6, down until promotion (§5.12, §5.9).
	if !strings.Contains(network, "option reqprefix 'auto'") {
		t.Error("wan6 does not request prefix delegation")
	}

	// RA/DHCPv6 service is role-gated exactly like the v4 pool (§5.9).
	if strings.Contains(string(files["config/dhcp"]), "option ra 'server'") {
		t.Error("baseline serves RAs; address service is the elected root's")
	}
	if !strings.Contains(string(files["gateway/dhcp"]), "option ra 'server'") {
		t.Error("gateway variant does not serve RAs")
	}
}

func TestSingleLANMode(t *testing.T) {
	it := testIntent()
	it.VLANs = nil
	it.Zones = nil
	it.PortProfiles = nil
	it.Wires[0].Ports = nil
	for i := range it.SSIDs {
		it.SSIDs[i].VLAN = 0
	}

	files, err := Render(it, &it.Wires[0], testDevice(), 1)
	if err != nil {
		t.Fatal(err)
	}

	network := string(files["config/network"])
	if !strings.Contains(network, "config interface 'lan'") {
		t.Error("no implicit lan network (§5.12)")
	}
	if !strings.Contains(string(files["config/wireless"]), "option network 'lan'") {
		t.Error("SSIDs not bound to the implicit lan")
	}
	if !strings.Contains(string(files["gateway/firewall"]), "option src 'lan'") {
		t.Error("implicit lan has no internet forwarding")
	}
	if !strings.Contains(string(files["gateway/dhcp"]), "config dhcp 'lan'") {
		t.Error("implicit lan has no address service")
	}
}

func TestDefaultZonesIsolate(t *testing.T) {
	it := testIntent()
	it.Zones = nil // two declared VLANs, no zones: each gets its own zone
	files, err := Render(it, &it.Wires[0], testDevice(), 1)
	if err != nil {
		t.Fatal(err)
	}
	gw := string(files["gateway/firewall"])
	if strings.Count(gw, "option dest 'wan'") != 2 {
		t.Error("default zoning should give each VLAN its own internet forwarding")
	}
	if strings.Count(string(files["config/firewall"]), "config zone") != 3 { // mgmt + 2
		t.Error("default zoning should isolate each VLAN in its own zone")
	}
}

func TestULADerivation(t *testing.T) {
	a, b := ULAPrefix("site-a"), ULAPrefix("site-b")
	if a == b {
		t.Error("different sites derive the same ULA prefix")
	}
	if a.Bits() != 48 || a.Addr().As16()[0] != 0xfd {
		t.Errorf("not an fd00::/8 /48: %s", a)
	}
	v := VLANULA("site-a", 99)
	if v.Bits() != 64 || !a.Contains(v.Addr()) {
		t.Errorf("VLAN /64 not inside the site /48: %s", v)
	}

	// The compatibility subnet is derived per (site, vlan) inside 10/8.
	s1, s2 := IPv4Subnet("site-a", 10), IPv4Subnet("site-a", 20)
	if s1 == s2 {
		t.Error("different vlans derive the same v4 subnet")
	}
	if !strings.HasPrefix(s1, "10.") || !strings.HasSuffix(s1, ".0/24") {
		t.Errorf("unexpected v4 shape: %s", s1)
	}
}

func TestBackhaulSSIDDerivation(t *testing.T) {
	a, b := BackhaulSSID("site-a"), BackhaulSSID("site-b")
	if a == b {
		t.Error("different sites derive the same backhaul SSID")
	}
	if BackhaulSSID("site-a") != a {
		t.Error("derivation is not stable")
	}
	if !strings.HasPrefix(a, "hw-") || len(a) != 15 {
		t.Errorf("unexpected shape: %q", a)
	}
}

func TestGatewayAddr(t *testing.T) {
	got, err := GatewayAddr("10.0.10.0/24")
	if err != nil || got != "10.0.10.1" {
		t.Errorf("GatewayAddr = %q, %v", got, err)
	}
}

// The bootstrap config is §6.4's last resort: fabric formation and the
// tunnel, nothing else. Everything an operator declared is absent from it, so
// no operator mistake can be what the fallback falls back into.
func TestBootstrapConfig(t *testing.T) {
	files := render(t)

	for _, name := range []string{"system", "network", "wireless", "dhcp", "firewall", "headwire"} {
		if _, ok := files["bootstrap/config/"+name]; !ok {
			t.Errorf("missing bootstrap/config/%s", name)
		}
	}
	for path := range files {
		if strings.HasPrefix(path, "bootstrap/") && !strings.HasPrefix(path, "bootstrap/config/") {
			t.Errorf("%s: bootstrap carries only config (no gateway rulesets)", path)
		}
	}

	network := string(files["bootstrap/config/network"])
	mgmt, err := MgmtAddr("example-site", 99, "a1b2c3d4e5f6")
	if err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(network, "option ip6addr '"+mgmt.String()+"/64'") {
		t.Error("bootstrap loses the management address; the tunnel needs it")
	}
	if !strings.Contains(network, "option name 'br-fabric'") {
		t.Error("bootstrap has no fabric bridge")
	}
	if strings.Count(network, "config bridge-vlan") != 1 {
		t.Error("bootstrap bridge carries VLANs beyond mgmt")
	}
	if strings.Contains(network, "br-fabric.10") || strings.Contains(network, "'lan'") {
		t.Error("bootstrap renders operator VLAN interfaces")
	}

	wireless := string(files["bootstrap/config/wireless"])
	if !strings.Contains(wireless, "config wifi-device 'radio0'") {
		t.Error("bootstrap drops the radios; the wireless backhaul forms on them")
	}
	if strings.Contains(wireless, "wifi-iface") {
		t.Error("bootstrap carries client SSIDs")
	}

	if strings.Contains(string(files["bootstrap/config/dhcp"]), "config dhcp") {
		t.Error("bootstrap carries address pools")
	}
	if strings.Count(string(files["bootstrap/config/firewall"]), "config zone") != 1 {
		t.Error("bootstrap firewall has zones beyond mgmt")
	}

	hw := string(files["bootstrap/config/headwire"])
	if !strings.Contains(hw, "option site_id 'example-site'") || !strings.Contains(hw, "option mgmt_vlan '99'") {
		t.Error("bootstrap headwire config lacks what the fabric daemon needs")
	}
	if strings.Contains(hw, "config port") || strings.Contains(hw, "config profile") {
		t.Error("bootstrap carries port profiles")
	}

	if !strings.Contains(string(files["manifest.json"]), `"bootstrap/config/network"`) {
		t.Error("manifest does not hash the bootstrap files (§9 drift)")
	}
}
