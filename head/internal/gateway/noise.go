// Package gateway terminates WIRE management sessions on the HEAD (design
// §6.1, §7).
//
// Transport per §6.1: Noise_XX_25519_ChaChaPoly_BLAKE2s over TCP on the
// management VLAN, device dialling out, length-prefixed transport messages
// and nothing else. The dial side implemented here is the reference the C
// agent must match byte for byte — same pattern, same prologue, same
// framing — and is what the tests drive both ends with.
package gateway

import (
	"crypto/rand"
	"encoding/binary"
	"fmt"
	"io"
	"net"

	"github.com/flynn/noise"

	"github.com/headwires/head/internal/registry"
)

// MgmtPort is the HEAD's management listener port (§6.1).
const MgmtPort = 7788

var cipherSuite = noise.NewCipherSuite(noise.DH25519, noise.CipherChaChaPoly, noise.HashBLAKE2s)

// prologue binds the handshake to the protocol and the site (§6.1): a
// handshake transcript from one site cannot be replayed against another, and
// a future protocol revision cannot be confused with this one.
func prologue(siteID string) []byte {
	site := registry.SiteID8(siteID)
	return append([]byte("headwire-mgmt-1:"), site[:]...)
}

// GenerateKeypair makes an X25519 static. Exposed for the HEAD's own
// identity; a WIRE generates its own at first boot and it never leaves (§3).
func GenerateKeypair() (noise.DHKey, error) {
	return cipherSuite.GenerateKeypair(rand.Reader)
}

// frame I/O: every Noise message — handshake and transport alike — rides as
// [u16 length, big-endian][message] (§6.1). Noise messages cannot exceed
// 65535 bytes, so the prefix is exact.

func writeFrame(w io.Writer, msg []byte) error {
	if len(msg) > 65535 {
		return fmt.Errorf("frame of %d bytes exceeds a Noise message", len(msg))
	}
	var l [2]byte
	binary.BigEndian.PutUint16(l[:], uint16(len(msg)))
	if _, err := w.Write(l[:]); err != nil {
		return err
	}
	_, err := w.Write(msg)
	return err
}

func readFrame(r io.Reader) ([]byte, error) {
	var l [2]byte
	if _, err := io.ReadFull(r, l[:]); err != nil {
		return nil, err
	}
	msg := make([]byte, binary.BigEndian.Uint16(l[:]))
	if _, err := io.ReadFull(r, msg); err != nil {
		return nil, err
	}
	return msg, nil
}

// respond runs the responder side of XX and returns the transport cipher
// states and the peer's static key. Authorisation is the caller's problem —
// the handshake proves possession of a key, never enrollment of one.
func respond(conn net.Conn, static noise.DHKey, siteID string) (send, recv *noise.CipherState, peerStatic []byte, err error) {
	hs, err := noise.NewHandshakeState(noise.Config{
		CipherSuite:   cipherSuite,
		Pattern:       noise.HandshakeXX,
		Initiator:     false,
		StaticKeypair: static,
		Prologue:      prologue(siteID),
	})
	if err != nil {
		return nil, nil, nil, err
	}

	// <- e
	msg, err := readFrame(conn)
	if err != nil {
		return nil, nil, nil, err
	}
	if _, _, _, err = hs.ReadMessage(nil, msg); err != nil {
		return nil, nil, nil, fmt.Errorf("handshake message 1: %w", err)
	}

	// -> e, ee, s, es
	out, _, _, err := hs.WriteMessage(nil, nil)
	if err != nil {
		return nil, nil, nil, err
	}
	if err := writeFrame(conn, out); err != nil {
		return nil, nil, nil, err
	}

	// <- s, se
	msg, err = readFrame(conn)
	if err != nil {
		return nil, nil, nil, err
	}
	_, csI2R, csR2I, err := hs.ReadMessage(nil, msg)
	if err != nil {
		return nil, nil, nil, fmt.Errorf("handshake message 3: %w", err)
	}

	// Responder receives on the initiator→responder state and sends on the
	// other.
	return csR2I, csI2R, hs.PeerStatic(), nil
}

// Dial runs the initiator side: the device's role. The HEAD's static is
// pinned from the seed (§6.1) — no trust on first use — so a responder
// presenting any other key is refused after message 2, before the initiator
// ever reveals its own static.
func Dial(conn net.Conn, static noise.DHKey, pinnedHead []byte, siteID string) (send, recv *noise.CipherState, err error) {
	hs, err := noise.NewHandshakeState(noise.Config{
		CipherSuite:   cipherSuite,
		Pattern:       noise.HandshakeXX,
		Initiator:     true,
		StaticKeypair: static,
		Prologue:      prologue(siteID),
	})
	if err != nil {
		return nil, nil, err
	}

	// -> e
	out, _, _, err := hs.WriteMessage(nil, nil)
	if err != nil {
		return nil, nil, err
	}
	if err := writeFrame(conn, out); err != nil {
		return nil, nil, err
	}

	// <- e, ee, s, es — the responder's static arrives here, authenticated.
	msg, err := readFrame(conn)
	if err != nil {
		return nil, nil, err
	}
	if _, _, _, err = hs.ReadMessage(nil, msg); err != nil {
		return nil, nil, fmt.Errorf("handshake message 2: %w", err)
	}

	if !bytesEqual32(hs.PeerStatic(), pinnedHead) {
		return nil, nil, fmt.Errorf("responder static is not a pinned HEAD key; refusing to reveal identity")
	}

	// -> s, se
	out, csI2R, csR2I, err := hs.WriteMessage(nil, nil)
	if err != nil {
		return nil, nil, err
	}
	if err := writeFrame(conn, out); err != nil {
		return nil, nil, err
	}

	return csI2R, csR2I, nil
}

func bytesEqual32(a, b []byte) bool {
	if len(a) != 32 || len(b) != 32 {
		return false
	}
	var v byte
	for i := 0; i < 32; i++ {
		v |= a[i] ^ b[i]
	}
	return v == 0
}
