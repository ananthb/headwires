package intent

import (
	"path/filepath"
	"strings"
	"testing"
)

func testIntent() *Intent {
	return &Intent{
		Site: Site{
			SiteID: "example-site", Name: "example", Domain: "lan",
			Country: "DE", MgmtVLAN: 99, MgmtSubnet: "10.99.0.0/16",
		},
		VLANs: []VLAN{
			{ID: 10, Name: "office", Subnet: "10.0.10.0/24", DHCP: true},
			{ID: 20, Name: "guest", Subnet: "10.0.20.0/24", DHCP: true},
		},
		Zones: []Zone{
			{Name: "office", VLANs: []int{10}, Internet: true},
			{Name: "guest", VLANs: []int{20}, Internet: true},
		},
		SSIDs: []SSID{
			{Name: "Example", VLAN: 10, Passphrase: "hunter22222", Security: "sae-mixed"},
			{Name: "Example Guest", VLAN: 20, Passphrase: "guests4ever", Security: "psk2", Isolate: true},
		},
		PortProfiles: []PortProfile{{Name: "office", PVID: 10}},
		Wires: []Wire{{
			WireID: "a1b2c3d4e5f6", PubKey: "k1", Name: "closet",
			WANPort: "eth1", Ports: map[string]string{"lan2": "office"},
		}},
	}
}

func TestStoreRoundTrip(t *testing.T) {
	s, err := Open(filepath.Join(t.TempDir(), "intent.db"))
	if err != nil {
		t.Fatal(err)
	}
	defer s.Close()

	if _, _, err := s.Current(); err != ErrNoGenerations {
		t.Fatalf("empty store Current() = %v, want ErrNoGenerations", err)
	}

	gen1, err := s.Propose(testIntent(), "op", "initial")
	if err != nil {
		t.Fatal(err)
	}

	it2 := testIntent()
	it2.SSIDs[0].Passphrase = "changed-pass"
	gen2, err := s.Propose(it2, "op", "rotate office passphrase")
	if err != nil {
		t.Fatal(err)
	}
	if gen2 <= gen1 {
		t.Fatalf("generations not monotonic: %d then %d", gen1, gen2)
	}

	cur, gen, err := s.Current()
	if err != nil || gen != gen2 {
		t.Fatalf("Current() = gen %d, %v; want %d", gen, err, gen2)
	}
	if cur.SSIDs[0].Passphrase != "changed-pass" {
		t.Error("current generation does not carry the change")
	}

	// Rollback is a new generation, not a pointer rewind: the audit trail
	// records it and the old generations stay immutable.
	gen3, err := s.Rollback(gen1, "op")
	if err != nil {
		t.Fatal(err)
	}
	if gen3 <= gen2 {
		t.Fatalf("rollback reused a generation number: %d", gen3)
	}
	cur, _, _ = s.Current()
	if cur.SSIDs[0].Passphrase != "hunter22222" {
		t.Error("rollback did not restore generation 1 content")
	}

	hist, err := s.History(10)
	if err != nil {
		t.Fatal(err)
	}
	if len(hist) != 3 {
		t.Fatalf("history has %d entries, want 3", len(hist))
	}
	if !strings.Contains(hist[0].Comment, "rollback to generation") {
		t.Errorf("rollback not on the audit trail: %q", hist[0].Comment)
	}
}

func TestProposeRefusesInvalid(t *testing.T) {
	s, err := Open(filepath.Join(t.TempDir(), "intent.db"))
	if err != nil {
		t.Fatal(err)
	}
	defer s.Close()

	bad := testIntent()
	bad.SSIDs[0].VLAN = 999 // dangling reference
	if _, err := s.Propose(bad, "op", "broken"); err == nil {
		t.Fatal("store accepted an intent with a dangling vlan reference")
	}

	// The failed propose must not have become a generation.
	if _, _, err := s.Current(); err != ErrNoGenerations {
		t.Fatalf("failed propose left state behind: %v", err)
	}
}

func TestValidateCatches(t *testing.T) {
	cases := []struct {
		name   string
		break_ func(*Intent)
	}{
		{"mgmt vlan collision", func(it *Intent) { it.VLANs[0].ID = it.Site.MgmtVLAN }},
		{"vlan in two zones", func(it *Intent) { it.Zones[1].VLANs = []int{10} }},
		{"short passphrase", func(it *Intent) { it.SSIDs[0].Passphrase = "short" }},
		{"bad security", func(it *Intent) { it.SSIDs[0].Security = "wep" }},
		{"profile pvid missing", func(it *Intent) { it.PortProfiles[0].PVID = 30 }},
		{"port profile dangling", func(it *Intent) { it.Wires[0].Ports["lan2"] = "nope" }},
		{"profile on wan port", func(it *Intent) { it.Wires[0].Ports["eth1"] = "office" }},
		{"host bits in subnet", func(it *Intent) { it.VLANs[0].Subnet = "10.0.10.1/24" }},
		{"lowercase country", func(it *Intent) { it.Site.Country = "de" }},
	}
	for _, c := range cases {
		it := testIntent()
		c.break_(it)
		if it.Validate() == nil {
			t.Errorf("%s: accepted", c.name)
		}
	}
}
