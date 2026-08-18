package gateway

import (
	"encoding/hex"
	"fmt"
	"log/slog"
	"net"
	"sync"
	"time"

	"github.com/flynn/noise"

	"github.com/headwires/head/internal/registry"
)

// Server terminates WIRE sessions (§6.1, §7). The device dials out; this
// side listens on the management VLAN, completes the handshake, authorises
// the static against the registry, and keeps one session per WIRE.
type Server struct {
	Registry *registry.Registry
	Static   noise.DHKey
	SiteID   string

	// OnData receives decrypted data frames from any session — the ubus
	// stream once the agent exists (§6.2).
	OnData func(*Session, []byte)

	// OnSessionUp fires after a session is authorised and registered. This
	// is where §6.4 step 5's ack and pending list pushes hang off.
	OnSessionUp func(*Session)

	Log *slog.Logger

	// keepaliveInterval is the §6.1 25 s default; settable only by tests.
	keepaliveInterval time.Duration

	mu       sync.Mutex
	sessions map[string]*Session
	ln       net.Listener
}

// Serve accepts connections until the listener closes. Callers own the
// listener's address — production binds the mgmt ULA on MgmtPort.
func (srv *Server) Serve(ln net.Listener) error {
	srv.mu.Lock()
	if srv.sessions == nil {
		srv.sessions = make(map[string]*Session)
	}
	srv.ln = ln
	srv.mu.Unlock()

	for {
		conn, err := ln.Accept()
		if err != nil {
			return err
		}
		go srv.handle(conn)
	}
}

// Close stops accepting and tears down every session.
func (srv *Server) Close() {
	srv.mu.Lock()
	ln := srv.ln
	sessions := make([]*Session, 0, len(srv.sessions))
	for _, s := range srv.sessions {
		sessions = append(sessions, s)
	}
	srv.mu.Unlock()

	if ln != nil {
		ln.Close()
	}
	for _, s := range sessions {
		s.Close(fmt.Errorf("server shutting down"))
	}
}

// Session returns the live session for a WIRE, if any.
func (srv *Server) Session(wireID string) (*Session, bool) {
	srv.mu.Lock()
	defer srv.mu.Unlock()
	s, ok := srv.sessions[wireID]
	return s, ok
}

// Sessions lists connected WIREs.
func (srv *Server) Sessions() []string {
	srv.mu.Lock()
	defer srv.mu.Unlock()
	out := make([]string, 0, len(srv.sessions))
	for id := range srv.sessions {
		out = append(out, id)
	}
	return out
}

func (srv *Server) handle(conn net.Conn) {
	log := srv.log()

	// A dialler that stalls mid-handshake must not pin a goroutine forever.
	// The deadline clears once the session is up; keepalives own liveness
	// from there.
	conn.SetDeadline(time.Now().Add(30 * time.Second))

	send, recv, peerStatic, err := respond(conn, srv.Static, srv.SiteID)
	if err != nil {
		log.Info("handshake failed", "remote", conn.RemoteAddr(), "err", err)
		conn.Close()
		return
	}

	// Authorisation, separate from authentication (§5.10's rule, applied to
	// the management plane): the handshake proved possession, the registry
	// decides enrollment. Unknown key: no session. Adoption reports travel
	// through neighbours (§5.11), never through a direct dial.
	ok, err := srv.Registry.IsApproved(peerStatic)
	if err != nil || !ok {
		id := registry.WireID(peerStatic)
		log.Info("unenrolled static refused", "wire_id", hex.EncodeToString(id[:]), "remote", conn.RemoteAddr(), "err", err)
		conn.Close()
		return
	}

	conn.SetDeadline(time.Time{})

	id := registry.WireID(peerStatic)
	wireID := hex.EncodeToString(id[:])
	s := newSession(wireID, conn, send, recv, srv.OnData)

	srv.mu.Lock()
	if old, exists := srv.sessions[wireID]; exists {
		// The device dialled again: it rebooted, re-parented, or its NAT
		// binding moved. The new session is the truth; the old one is a
		// ghost being kept alive by a timer.
		old.Close(fmt.Errorf("replaced by a new session"))
	}
	srv.sessions[wireID] = s
	srv.mu.Unlock()

	log.Info("session up", "wire_id", wireID, "remote", conn.RemoteAddr())
	if srv.OnSessionUp != nil {
		srv.OnSessionUp(s)
	}

	s.run(srv.keepaliveInterval)

	srv.mu.Lock()
	// Only unregister if we are still the registered session — a
	// replacement already overwrote the map entry.
	if srv.sessions[wireID] == s {
		delete(srv.sessions, wireID)
	}
	srv.mu.Unlock()
	log.Info("session down", "wire_id", wireID, "err", s.Err())
}

func (srv *Server) log() *slog.Logger {
	if srv.Log != nil {
		return srv.Log
	}
	return slog.Default()
}
