package gateway

import (
	"fmt"
	"net"
	"sync"
	"time"

	"github.com/flynn/noise"
)

// In-session frame types (§6.1). Every encrypted payload starts with one
// type byte. Data frames carry the multiplexed ubus stream (§6.2); the rest
// is session plumbing and deliberately nothing more — no custom RPC.
const (
	frameData   = 0x00
	framePing   = 0x01
	framePong   = 0x02
	frameRekey  = 0x03 // sender has rekeyed its send state; receiver rekeys recv
	keepalive   = 25 * time.Second
	missedLimit = 3 // dead after 3 silent intervals, same shape as §5.10
	rekeyEvery  = time.Hour
)

// Session is one established, authorised WIRE session.
type Session struct {
	WireID string

	conn net.Conn

	sendMu sync.Mutex
	send   *noise.CipherState
	recv   *noise.CipherState

	// OnData receives decrypted data frames — the ubus byte stream once the
	// agent exists (§6.2).
	onData func(*Session, []byte)

	lastHeard  atomic64
	closeOnce  sync.Once
	closed     chan struct{}
	closeErr   error
	rekeyTimer *time.Timer
}

type atomic64 struct {
	mu sync.Mutex
	t  time.Time
}

func (a *atomic64) set(t time.Time) { a.mu.Lock(); a.t = t; a.mu.Unlock() }
func (a *atomic64) get() time.Time  { a.mu.Lock(); defer a.mu.Unlock(); return a.t }

func newSession(wireID string, conn net.Conn, send, recv *noise.CipherState, onData func(*Session, []byte)) *Session {
	s := &Session{
		WireID: wireID,
		conn:   conn,
		send:   send,
		recv:   recv,
		onData: onData,
		closed: make(chan struct{}),
	}
	s.lastHeard.set(time.Now())
	return s
}

// Send encrypts and writes one data frame.
func (s *Session) Send(payload []byte) error {
	return s.sendFrame(frameData, payload)
}

func (s *Session) sendFrame(typ byte, payload []byte) error {
	s.sendMu.Lock()
	defer s.sendMu.Unlock()

	select {
	case <-s.closed:
		return fmt.Errorf("session with %s is closed", s.WireID)
	default:
	}

	ct, err := s.send.Encrypt(nil, nil, append([]byte{typ}, payload...))
	if err != nil {
		return err
	}
	return writeFrame(s.conn, ct)
}

// Close tears the session down. Safe from any goroutine, idempotent.
func (s *Session) Close(err error) {
	s.closeOnce.Do(func() {
		s.closeErr = err
		if s.rekeyTimer != nil {
			s.rekeyTimer.Stop()
		}
		close(s.closed)
		s.conn.Close()
	})
}

// Done reports session termination; Err the reason.
func (s *Session) Done() <-chan struct{} { return s.closed }
func (s *Session) Err() error            { return s.closeErr }

// run owns the session lifecycle: the read loop, the keepalive clock, and
// the hourly rekey (§6.1).
func (s *Session) run(interval time.Duration) {
	if interval == 0 {
		interval = keepalive
	}

	s.rekeyTimer = time.AfterFunc(rekeyEvery, s.rekeySend)

	go s.keepaliveLoop(interval)

	for {
		ct, err := readFrame(s.conn)
		if err != nil {
			s.Close(fmt.Errorf("read: %w", err))
			return
		}

		pt, err := s.recv.Decrypt(nil, nil, ct)
		if err != nil {
			// A frame that does not decrypt is not this session anymore:
			// tampering, desync, or an attacker. Never skip and continue.
			s.Close(fmt.Errorf("decrypt: %w", err))
			return
		}
		if len(pt) == 0 {
			s.Close(fmt.Errorf("empty frame"))
			return
		}

		s.lastHeard.set(time.Now())

		switch pt[0] {
		case frameData:
			if s.onData != nil {
				s.onData(s, pt[1:])
			}
		case framePing:
			// Answer from the read loop's goroutine is fine; sendFrame
			// serialises against concurrent Sends.
			s.sendFrame(framePong, nil)
		case framePong:
			// lastHeard already updated; that is a pong's whole job.
		case frameRekey:
			// Peer rekeyed its send state; ours for receiving follows.
			s.recv.Rekey()
		default:
			s.Close(fmt.Errorf("unknown frame type 0x%02x", pt[0]))
			return
		}
	}
}

func (s *Session) keepaliveLoop(interval time.Duration) {
	t := time.NewTicker(interval)
	defer t.Stop()

	for {
		select {
		case <-s.closed:
			return
		case <-t.C:
			if time.Since(s.lastHeard.get()) > time.Duration(missedLimit)*interval {
				s.Close(fmt.Errorf("no traffic for %d keepalive intervals", missedLimit))
				return
			}
			if err := s.sendFrame(framePing, nil); err != nil {
				s.Close(fmt.Errorf("keepalive send: %w", err))
				return
			}
		}
	}
}

// rekeySend rotates this side's sending key and tells the peer (§6.1: rekey
// hourly). Each direction rotates independently; the frame is what keeps the
// two ends in step, with no negotiation to get wrong.
func (s *Session) rekeySend() {
	s.sendMu.Lock()
	// Announce first, under the same lock, so no data frame can slip
	// between the announcement and the rotation.
	ct, err := s.send.Encrypt(nil, nil, []byte{frameRekey})
	if err == nil {
		err = writeFrame(s.conn, ct)
	}
	if err == nil {
		s.send.Rekey()
	}
	s.sendMu.Unlock()

	if err != nil {
		s.Close(fmt.Errorf("rekey: %w", err))
		return
	}
	s.rekeyTimer = time.AfterFunc(rekeyEvery, s.rekeySend)
}
