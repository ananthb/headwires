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
			Country: "DE", MgmtVLAN: 99, MgmtSubnet: "10.99.0.0/16",
		},
		VLANs: []intent.VLAN{
			{ID: 20, Name: "guest", Subnet: "10.0.20.0/24", DHCP: true},
			{ID: 10, Name: "office", Subnet: "10.0.10.0/24", DHCP: true},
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
