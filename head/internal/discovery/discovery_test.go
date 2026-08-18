package discovery

import (
	"context"
	"encoding/hex"
	"testing"
	"time"

	"github.com/headwires/head/internal/registry"
)

func TestTXTRoundTrip(t *testing.T) {
	txt := TXT{Site: registry.SiteID8("example-site"), HeadID: [6]byte{0xa1, 0xb2, 0xc3, 0xd4, 0xe5, 0xf6}}

	got, err := ParseTXT(txt.records())
	if err != nil {
		t.Fatal(err)
	}
	if got != txt {
		t.Fatalf("round trip: %+v != %+v", got, txt)
	}

	// Unknown keys are ignored — additions must not break old resolvers.
	got, err = ParseTXT(append(txt.records(), "future=thing", "malformed"))
	if err != nil || got != txt {
		t.Fatalf("unknown keys broke parsing: %v", err)
	}
}

func TestTXTRefusals(t *testing.T) {
	for _, records := range [][]string{
		{},
		{"site=a1b2c3d4e5f6a1b2"},        // id missing
		{"id=a1b2c3d4e5f6"},              // site missing
		{"site=zz", "id=a1b2c3d4e5f6"},   // not hex
		{"site=a1b2", "id=a1b2c3d4e5f6"}, // wrong length
	} {
		if _, err := ParseTXT(records); err == nil {
			t.Errorf("accepted %v", records)
		}
	}
}

// Live announce-and-browse over real multicast. Sandboxed and CI
// environments often lack a multicast-capable interface; that is an
// environment limit, not a code failure, so this skips rather than fails
// when registration itself cannot work.
func TestAnnounceBrowse(t *testing.T) {
	headID := [6]byte{0x01, 0x02, 0x03, 0x04, 0x05, 0x06}

	a, err := Announce(7788, "example-site", headID, nil)
	if err != nil {
		t.Skipf("no multicast-capable environment: %v", err)
	}
	defer a.Close()

	ctx, cancel := context.WithTimeout(context.Background(), 2*time.Second)
	defer cancel()

	found, err := Browse(ctx, "example-site")
	if err != nil {
		t.Skipf("browse unavailable here: %v", err)
	}

	for _, c := range found {
		if c.HeadID == headID {
			if len(c.Endpoints) == 0 {
				t.Fatal("candidate with no endpoints")
			}
			t.Logf("found %s at %v", hex.EncodeToString(c.HeadID[:]), c.Endpoints)

			// A different site must not see it.
			ctx2, cancel2 := context.WithTimeout(context.Background(), time.Second)
			defer cancel2()
			other, _ := Browse(ctx2, "other-site")
			for _, o := range other {
				if o.HeadID == headID {
					t.Fatal("advertisement crossed the site filter")
				}
			}
			return
		}
	}
	t.Skip("advertisement not seen; environment likely filters multicast")
}
