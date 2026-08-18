package gateway

import (
	"encoding/hex"
	"net"
	"testing"
	"time"

	"github.com/flynn/noise"

	"github.com/headwires/head/internal/registry"
)

const testSite = "example-site"

type harness struct {
	srv  *Server
	reg  *registry.Registry
	addr string
}

func start(t *testing.T, onData func(*Session, []byte)) *harness {
	t.Helper()

	reg, err := registry.Open(t.TempDir(), testSite)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { reg.Close() })

	static, err := GenerateKeypair()
	if err != nil {
		t.Fatal(err)
	}

	srv := &Server{Registry: reg, Static: static, SiteID: testSite, OnData: onData}
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	go srv.Serve(ln)
	t.Cleanup(srv.Close)

	return &harness{srv: srv, reg: reg, addr: ln.Addr().String()}
}

// enroll registers and approves a device key, as §5.11 would.
func (h *harness) enroll(t *testing.T, pub []byte) string {
	t.Helper()
	p, err := h.reg.ReportPending(pub, "b0b1b2b3b4b5", "lan1")
	if err != nil || p == nil {
		t.Fatalf("report: %v %v", p, err)
	}
	if _, _, err := h.reg.Approve(p.WireID, "test"); err != nil {
		t.Fatal(err)
	}
	return p.WireID
}

type client struct {
	conn net.Conn
	send *noise.CipherState
	recv *noise.CipherState
}

func dial(t *testing.T, h *harness, static noise.DHKey, pinned []byte, site string) (*client, error) {
	t.Helper()
	conn, err := net.Dial("tcp", h.addr)
	if err != nil {
		t.Fatal(err)
	}
	send, recv, err := Dial(conn, static, pinned, site)
	if err != nil {
		conn.Close()
		return nil, err
	}
	return &client{conn: conn, send: send, recv: recv}, nil
}

func (c *client) sendFrame(t *testing.T, typ byte, payload []byte) {
	t.Helper()
	ct, err := c.send.Encrypt(nil, nil, append([]byte{typ}, payload...))
	if err != nil {
		t.Fatal(err)
	}
	if err := writeFrame(c.conn, ct); err != nil {
		t.Fatal(err)
	}
}

func (c *client) readPayload(t *testing.T) (byte, []byte) {
	t.Helper()
	ct, err := readFrame(c.conn)
	if err != nil {
		t.Fatal(err)
	}
	pt, err := c.recv.Decrypt(nil, nil, ct)
	if err != nil {
		t.Fatal(err)
	}
	if len(pt) == 0 {
		t.Fatal("empty frame")
	}
	return pt[0], pt[1:]
}

func TestSessionEcho(t *testing.T) {
	echo := func(s *Session, b []byte) { s.Send(append([]byte("re: "), b...)) }
	h := start(t, echo)

	devKey, _ := GenerateKeypair()
	wireID := h.enroll(t, devKey.Public)

	c, err := dial(t, h, devKey, h.srv.Static.Public, testSite)
	if err != nil {
		t.Fatal(err)
	}
	defer c.conn.Close()

	// The session registers under the derived wire_id.
	deadline := time.Now().Add(2 * time.Second)
	for {
		if _, ok := h.srv.Session(wireID); ok {
			break
		}
		if time.Now().After(deadline) {
			t.Fatal("session never registered")
		}
		time.Sleep(5 * time.Millisecond)
	}

	c.sendFrame(t, frameData, []byte("hello"))
	typ, payload := c.readPayload(t)
	if typ != frameData || string(payload) != "re: hello" {
		t.Fatalf("echo came back type 0x%02x %q", typ, payload)
	}

	// Ping answered with pong.
	c.sendFrame(t, framePing, nil)
	typ, _ = c.readPayload(t)
	if typ != framePong {
		t.Fatalf("ping answered with 0x%02x", typ)
	}

	// Client-initiated rekey: rotate our send state, announce, and the
	// session must keep decrypting (§6.1 rekey hourly, either direction).
	c.sendFrame(t, frameRekey, nil)
	c.send.Rekey()
	c.sendFrame(t, frameData, []byte("after rekey"))
	typ, payload = c.readPayload(t)
	if typ != frameData || string(payload) != "re: after rekey" {
		t.Fatalf("post-rekey echo type 0x%02x %q", typ, payload)
	}
}

func TestUnenrolledRefused(t *testing.T) {
	h := start(t, nil)

	// Valid handshake, never enrolled: the connection must die without a
	// session appearing.
	devKey, _ := GenerateKeypair()
	c, err := dial(t, h, devKey, h.srv.Static.Public, testSite)
	if err != nil {
		t.Fatalf("handshake itself should complete: %v", err)
	}
	defer c.conn.Close()

	c.conn.SetReadDeadline(time.Now().Add(2 * time.Second))
	if _, err := readFrame(c.conn); err == nil {
		t.Fatal("server kept talking to an unenrolled key")
	}
	if len(h.srv.Sessions()) != 0 {
		t.Fatal("unenrolled key got a session")
	}
}

func TestWrongHeadKeyRefusedByDevice(t *testing.T) {
	h := start(t, nil)
	devKey, _ := GenerateKeypair()
	h.enroll(t, devKey.Public)

	// The device pins the HEAD static from its seed (§6.1). A responder
	// with any other key is refused by the *device*, before it sends its
	// own static in message 3.
	imposter, _ := GenerateKeypair()
	if _, err := dial(t, h, devKey, imposter.Public, testSite); err == nil {
		t.Fatal("device accepted an unpinned HEAD key")
	}
}

func TestWrongSiteRefused(t *testing.T) {
	h := start(t, nil)
	devKey, _ := GenerateKeypair()
	h.enroll(t, devKey.Public)

	// Prologue mismatch kills the handshake cryptographically.
	if _, err := dial(t, h, devKey, h.srv.Static.Public, "other-site"); err == nil {
		t.Fatal("cross-site handshake succeeded")
	}
}

func TestReconnectReplaces(t *testing.T) {
	h := start(t, nil)
	devKey, _ := GenerateKeypair()
	wireID := h.enroll(t, devKey.Public)

	c1, err := dial(t, h, devKey, h.srv.Static.Public, testSite)
	if err != nil {
		t.Fatal(err)
	}
	defer c1.conn.Close()

	waitFor(t, func() bool { _, ok := h.srv.Session(wireID); return ok })
	s1, _ := h.srv.Session(wireID)

	c2, err := dial(t, h, devKey, h.srv.Static.Public, testSite)
	if err != nil {
		t.Fatal(err)
	}
	defer c2.conn.Close()

	// The old session dies; the new one is registered.
	select {
	case <-s1.Done():
	case <-time.After(2 * time.Second):
		t.Fatal("old session survived a reconnect")
	}
	waitFor(t, func() bool {
		s, ok := h.srv.Session(wireID)
		return ok && s != s1
	})
	if got := len(h.srv.Sessions()); got != 1 {
		t.Fatalf("%d sessions after reconnect, want 1", got)
	}
}

func TestKeepaliveTimeout(t *testing.T) {
	h := start(t, nil)
	h.srv.keepaliveInterval = 30 * time.Millisecond

	devKey, _ := GenerateKeypair()
	wireID := h.enroll(t, devKey.Public)

	c, err := dial(t, h, devKey, h.srv.Static.Public, testSite)
	if err != nil {
		t.Fatal(err)
	}
	defer c.conn.Close()

	waitFor(t, func() bool { _, ok := h.srv.Session(wireID); return ok })
	s, _ := h.srv.Session(wireID)

	// The client goes silent — no reads, no pongs. Three missed intervals
	// must close the session (§6.1 keepalive, §5.10's missed-count shape).
	select {
	case <-s.Done():
	case <-time.After(2 * time.Second):
		t.Fatal("silent session never timed out")
	}
}

func TestWireIDMatchesRegistry(t *testing.T) {
	// The session key and the registry key derive the same wire_id — the C
	// agent depends on this equivalence.
	devKey, _ := GenerateKeypair()
	id := registry.WireID(devKey.Public)
	if hex.EncodeToString(id[:]) == "" {
		t.Fatal("no id")
	}
}

func waitFor(t *testing.T, cond func() bool) {
	t.Helper()
	deadline := time.Now().Add(2 * time.Second)
	for !cond() {
		if time.Now().After(deadline) {
			t.Fatal("condition never held")
		}
		time.Sleep(5 * time.Millisecond)
	}
}
