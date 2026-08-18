// Package registry is the HEAD's key registry (design §5.10, §7): WIRE static
// keys, adoption approval, and issuance of the signed membership lists.
//
// This is not a certificate authority and must not grow into one. It signs
// two lists — wires.signed and heads.signed — with a raw Ed25519 key. No
// chains, no expiry, no revocation objects: revocation is deleting a line and
// bumping the version, and rollback protection is the consumer refusing a
// version below the one it holds.
package registry

import (
	"bytes"
	"crypto/ed25519"
	"encoding/binary"
	"encoding/hex"
	"fmt"
	"sort"

	"golang.org/x/crypto/blake2s"
)

const (
	wiresMagic = "HWWS"
	headsMagic = "HWHS"
	formatV1   = 1
)

// WireEntry is one line of wires.signed: an authorised device.
type WireEntry struct {
	WireID [6]byte
	Flags  uint16 // reserved, zero (§5.10)
	PubKey [32]byte
}

// HeadEntry is one line of heads.signed: a cluster member (§7.4).
type HeadEntry struct {
	HeadID   [6]byte
	PubKey   [32]byte
	Endpoint string
}

// WireID derives a device identity from its X25519 static public key:
// BLAKE2s(static.pub)[0:6] (§3). Identity is bound to key material, not to
// anything spoofable.
func WireID(pub []byte) [6]byte {
	sum := blake2s.Sum256(pub)
	var id [6]byte
	copy(id[:], sum[:6])
	return id
}

// SiteID8 is the 8-byte wire form of the seed's site_id string, used in
// announcements (§5.2) and as the replay binding in signed lists (§5.10).
func SiteID8(siteID string) [8]byte {
	sum := blake2s.Sum256([]byte("hw-site:" + siteID))
	var out [8]byte
	copy(out[:], sum[:8])
	return out
}

// Fingerprint renders a wire_id the way it appears on a device label and in
// the approval UI (§5.11): grouped lowercase hex.
func Fingerprint(id [6]byte) string {
	h := hex.EncodeToString(id[:])
	return h[0:4] + "-" + h[4:8] + "-" + h[8:12]
}

// serializeWires produces the signed-over payload of wires.signed. Entries
// are sorted by wire_id so issuance is deterministic (§5.10).
func serializeWires(site [8]byte, version uint64, entries []WireEntry) []byte {
	es := append([]WireEntry(nil), entries...)
	sort.Slice(es, func(a, b int) bool {
		return bytes.Compare(es[a].WireID[:], es[b].WireID[:]) < 0
	})

	var b bytes.Buffer
	b.WriteString(wiresMagic)
	b.WriteByte(formatV1)
	b.Write([]byte{0, 0, 0})
	b.Write(site[:])
	binary.Write(&b, binary.BigEndian, version)
	binary.Write(&b, binary.BigEndian, uint32(len(es)))
	for _, e := range es {
		b.Write(e.WireID[:])
		binary.Write(&b, binary.BigEndian, e.Flags)
		b.Write(e.PubKey[:])
	}
	return b.Bytes()
}

func serializeHeads(site [8]byte, version uint64, entries []HeadEntry) []byte {
	es := append([]HeadEntry(nil), entries...)
	sort.Slice(es, func(a, b int) bool {
		return bytes.Compare(es[a].HeadID[:], es[b].HeadID[:]) < 0
	})

	var b bytes.Buffer
	b.WriteString(headsMagic)
	b.WriteByte(formatV1)
	b.Write([]byte{0, 0, 0})
	b.Write(site[:])
	binary.Write(&b, binary.BigEndian, version)
	binary.Write(&b, binary.BigEndian, uint32(len(es)))
	for _, e := range es {
		b.Write(e.HeadID[:])
		b.Write(e.PubKey[:])
		binary.Write(&b, binary.BigEndian, uint16(len(e.Endpoint)))
		b.WriteString(e.Endpoint)
	}
	return b.Bytes()
}

func sign(key ed25519.PrivateKey, payload []byte) []byte {
	return append(payload, ed25519.Sign(key, payload)...)
}

// VerifyWires checks and parses a wires.signed blob the way a device does:
// signature over the literal bytes first, site binding second, version
// monotonicity third, and only then parse (§5.10). minVersion is the version
// the consumer already holds; pass 0 on first contact.
func VerifyWires(blob []byte, verify ed25519.PublicKey, site [8]byte, minVersion uint64) ([]WireEntry, uint64, error) {
	payload, err := checkEnvelope(blob, verify, wiresMagic, site)
	if err != nil {
		return nil, 0, err
	}

	version := binary.BigEndian.Uint64(payload[16:24])
	if version <= minVersion && minVersion != 0 {
		return nil, 0, fmt.Errorf("wires.signed version %d is not newer than held version %d", version, minVersion)
	}

	count := binary.BigEndian.Uint32(payload[24:28])
	body := payload[28:]
	const entryLen = 6 + 2 + 32
	if uint64(len(body)) != uint64(count)*entryLen {
		return nil, 0, fmt.Errorf("wires.signed body is %d bytes, want %d entries", len(body), count)
	}

	entries := make([]WireEntry, count)
	for i := range entries {
		off := i * entryLen
		copy(entries[i].WireID[:], body[off:off+6])
		entries[i].Flags = binary.BigEndian.Uint16(body[off+6 : off+8])
		copy(entries[i].PubKey[:], body[off+8:off+40])
	}
	return entries, version, nil
}

// VerifyHeads is VerifyWires for the cluster membership list (§7.4).
func VerifyHeads(blob []byte, verify ed25519.PublicKey, site [8]byte, minVersion uint64) ([]HeadEntry, uint64, error) {
	payload, err := checkEnvelope(blob, verify, headsMagic, site)
	if err != nil {
		return nil, 0, err
	}

	version := binary.BigEndian.Uint64(payload[16:24])
	if version <= minVersion && minVersion != 0 {
		return nil, 0, fmt.Errorf("heads.signed version %d is not newer than held version %d", version, minVersion)
	}

	count := binary.BigEndian.Uint32(payload[24:28])
	body := payload[28:]

	entries := make([]HeadEntry, 0, count)
	for i := uint32(0); i < count; i++ {
		if len(body) < 6+32+2 {
			return nil, 0, fmt.Errorf("heads.signed truncated at entry %d", i)
		}
		var e HeadEntry
		copy(e.HeadID[:], body[0:6])
		copy(e.PubKey[:], body[6:38])
		elen := int(binary.BigEndian.Uint16(body[38:40]))
		body = body[40:]
		if len(body) < elen {
			return nil, 0, fmt.Errorf("heads.signed endpoint truncated at entry %d", i)
		}
		e.Endpoint = string(body[:elen])
		body = body[elen:]
		entries = append(entries, e)
	}
	if len(body) != 0 {
		return nil, 0, fmt.Errorf("heads.signed has %d trailing bytes", len(body))
	}
	return entries, version, nil
}

func checkEnvelope(blob []byte, verify ed25519.PublicKey, magic string, site [8]byte) ([]byte, error) {
	const headerLen = 4 + 1 + 3 + 8 + 8 + 4
	if len(blob) < headerLen+ed25519.SignatureSize {
		return nil, fmt.Errorf("list is %d bytes, shorter than any valid list", len(blob))
	}

	payload := blob[:len(blob)-ed25519.SignatureSize]
	sig := blob[len(blob)-ed25519.SignatureSize:]

	// Signature before anything else: nothing below this line runs on
	// unauthenticated input.
	if !ed25519.Verify(verify, payload, sig) {
		return nil, fmt.Errorf("signature verification failed")
	}

	if string(payload[0:4]) != magic {
		return nil, fmt.Errorf("magic %q, want %q", payload[0:4], magic)
	}
	if payload[4] != formatV1 {
		return nil, fmt.Errorf("format %d unknown", payload[4])
	}
	if !bytes.Equal(payload[8:16], site[:]) {
		return nil, fmt.Errorf("list is signed for a different site")
	}
	return payload, nil
}
