package registry

import (
	"crypto/rand"
	"encoding/hex"
	"testing"
)

func open(t *testing.T) *Registry {
	t.Helper()
	r, err := Open(t.TempDir(), "example-site")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { r.Close() })
	return r
}

func pubkey(t *testing.T) []byte {
	t.Helper()
	k := make([]byte, 32)
	if _, err := rand.Read(k); err != nil {
		t.Fatal(err)
	}
	return k
}

// The full §5.11 wired adoption flow, HEAD side: report → pending → approve →
// wires.signed issued and device-verifiable → revoke → entry gone, version up.
func TestAdoptionFlow(t *testing.T) {
	r := open(t)
	site := SiteID8("example-site")

	k1 := pubkey(t)
	p, err := r.ReportPending(k1, "b0b1b2b3b4b5", "lan3")
	if err != nil {
		t.Fatal(err)
	}
	if p == nil || p.ObservedPort != "lan3" {
		t.Fatalf("report did not land: %+v", p)
	}
	if len(p.Fingerprint) != 14 {
		t.Errorf("fingerprint %q not in label form", p.Fingerprint)
	}

	// Re-report refreshes, does not duplicate.
	if _, err := r.ReportPending(k1, "b0b1b2b3b4b5", "lan4"); err != nil {
		t.Fatal(err)
	}
	pending, _ := r.PendingList()
	if len(pending) != 1 || pending[0].ObservedPort != "lan4" {
		t.Fatalf("re-report mishandled: %+v", pending)
	}

	v1, blob1, err := r.Approve(p.WireID, "operator")
	if err != nil {
		t.Fatal(err)
	}

	// Device-side verification: signature, site binding, then parse (§5.10).
	entries, ver, err := VerifyWires(blob1, r.VerifyKey(), site, 0)
	if err != nil {
		t.Fatal(err)
	}
	if ver != v1 || len(entries) != 1 {
		t.Fatalf("v%d with %d entries, want v%d with 1", ver, len(entries), v1)
	}
	if hex.EncodeToString(entries[0].PubKey[:]) != hex.EncodeToString(k1) {
		t.Error("approved key not in the list")
	}

	// Second device, then revoke the first: two more versions, final list
	// holds only the second key.
	k2 := pubkey(t)
	p2, err := r.ReportPending(k2, "b0b1b2b3b4b5", "lan5")
	if err != nil {
		t.Fatal(err)
	}
	v2, _, err := r.Approve(p2.WireID, "operator")
	if err != nil {
		t.Fatal(err)
	}
	v3, blob3, err := r.Revoke(p.WireID, "operator")
	if err != nil {
		t.Fatal(err)
	}
	if !(v1 < v2 && v2 < v3) {
		t.Fatalf("versions not monotonic: %d %d %d", v1, v2, v3)
	}

	entries, _, err = VerifyWires(blob3, r.VerifyKey(), site, v2)
	if err != nil {
		t.Fatal(err)
	}
	if len(entries) != 1 || hex.EncodeToString(entries[0].PubKey[:]) != hex.EncodeToString(k2) {
		t.Error("revoked key still in the list, or survivor missing")
	}
}

// §5.10's consumer rules: rollback refused, cross-site replay refused,
// tampering refused.
func TestVerificationRefusals(t *testing.T) {
	r := open(t)
	site := SiteID8("example-site")

	p, _ := r.ReportPending(pubkey(t), "b0b1b2b3b4b5", "lan1")
	v1, blob1, err := r.Approve(p.WireID, "op")
	if err != nil {
		t.Fatal(err)
	}
	p2, _ := r.ReportPending(pubkey(t), "b0b1b2b3b4b5", "lan2")
	if _, _, err := r.Approve(p2.WireID, "op"); err != nil {
		t.Fatal(err)
	}

	// A consumer holding v2 refuses v1 — rollback prevention.
	if _, _, err := VerifyWires(blob1, r.VerifyKey(), site, v1+1); err == nil {
		t.Error("older list accepted by a consumer holding a newer version")
	}

	// A list signed for this site is meaningless at another site.
	if _, _, err := VerifyWires(blob1, r.VerifyKey(), SiteID8("other-site"), 0); err == nil {
		t.Error("cross-site replay accepted")
	}

	// Any flipped byte dies at the signature, before parsing.
	tampered := append([]byte(nil), blob1...)
	tampered[30] ^= 0x01
	if _, _, err := VerifyWires(tampered, r.VerifyKey(), site, 0); err == nil {
		t.Error("tampered list accepted")
	}

	// A key that is not the site's verify key proves nothing.
	other, _ := Open(t.TempDir(), "example-site")
	defer other.Close()
	if _, _, err := VerifyWires(blob1, other.VerifyKey(), site, 0); err == nil {
		t.Error("list accepted under a foreign verify key")
	}
}

// §3: a wire_id enrolled under one key is refused under any other.
func TestCollisionRefused(t *testing.T) {
	r := open(t)

	k1 := pubkey(t)
	p, _ := r.ReportPending(k1, "b0b1b2b3b4b5", "lan1")
	if _, _, err := r.Approve(p.WireID, "op"); err != nil {
		t.Fatal(err)
	}

	// Forge a different key claiming the same wire_id by writing the row
	// directly — the public API derives ids, so the collision has to be
	// simulated at the storage layer.
	k2 := pubkey(t)
	if _, err := r.db.Exec(`UPDATE approved SET pubkey = ? WHERE wire_id = ?`, k2, p.WireID); err != nil {
		t.Fatal(err)
	}
	if _, err := r.ReportPending(k1, "b0b1b2b3b4b5", "lan1"); err == nil {
		t.Error("wire_id collision with a different enrolled key was accepted")
	}
}

func TestHeadsList(t *testing.T) {
	r := open(t)
	site := SiteID8("example-site")

	if _, _, err := r.HeadsSigned(); err != ErrNoList {
		t.Fatalf("empty registry HeadsSigned = %v, want ErrNoList", err)
	}

	hk := pubkey(t)
	v, blob, err := r.AddHead(hk, "[fd00::1]:7788", "op")
	if err != nil {
		t.Fatal(err)
	}

	entries, ver, err := VerifyHeads(blob, r.VerifyKey(), site, 0)
	if err != nil {
		t.Fatal(err)
	}
	if ver != v || len(entries) != 1 || entries[0].Endpoint != "[fd00::1]:7788" {
		t.Fatalf("heads list wrong: v%d %+v", ver, entries)
	}

	// Same head, moved endpoint: an update, not a duplicate.
	_, blob2, err := r.AddHead(hk, "[fd00::2]:7788", "op")
	if err != nil {
		t.Fatal(err)
	}
	entries, _, _ = VerifyHeads(blob2, r.VerifyKey(), site, v)
	if len(entries) != 1 || entries[0].Endpoint != "[fd00::2]:7788" {
		t.Fatalf("endpoint update mishandled: %+v", entries)
	}
}

// The signing key survives restarts; the verify key a seed pinned is the one
// that keeps verifying.
func TestKeyPersistence(t *testing.T) {
	dir := t.TempDir()
	r1, err := Open(dir, "example-site")
	if err != nil {
		t.Fatal(err)
	}
	verify := r1.VerifyKey()
	p, _ := r1.ReportPending(pubkey(t), "b0b1b2b3b4b5", "lan1")
	_, blob, err := r1.Approve(p.WireID, "op")
	if err != nil {
		t.Fatal(err)
	}
	r1.Close()

	r2, err := Open(dir, "example-site")
	if err != nil {
		t.Fatal(err)
	}
	defer r2.Close()
	if hex.EncodeToString(r2.VerifyKey()) != hex.EncodeToString(verify) {
		t.Fatal("signing key changed across restart; every seeded device just lost its trust anchor")
	}
	if _, _, err := VerifyWires(blob, r2.VerifyKey(), SiteID8("example-site"), 0); err != nil {
		t.Fatal(err)
	}
}
