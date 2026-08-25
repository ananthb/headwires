package gateway

import (
	"io"
)

// agentChunk is the largest data-frame payload the agent accepts: its
// reassembly buffer is sized for 4 KB chunks (HW_CHUNK in agent.h). The
// stream carried over the frames has no message boundaries, so chunking is
// invisible to both ends of it.
const agentChunk = 4096

// StreamConn adapts a Session's data channel to io.ReadWriteCloser — the
// shape the ubus client consumes (§6.2). The Server's OnData handler routes
// inbound payloads here via Feed; Write chunks outbound data into frames.
type StreamConn struct {
	s  *Session
	pr *io.PipeReader
	pw *io.PipeWriter
}

func NewStreamConn(s *Session) *StreamConn {
	pr, pw := io.Pipe()
	c := &StreamConn{s: s, pr: pr, pw: pw}

	go func() {
		<-s.Done()
		pw.CloseWithError(s.Err())
	}()
	return c
}

// Feed hands one inbound data-frame payload to the reader. Called from the
// session's read loop; blocking here is backpressure, not a bug.
func (c *StreamConn) Feed(b []byte) {
	c.pw.Write(b)
}

func (c *StreamConn) Read(p []byte) (int, error) {
	return c.pr.Read(p)
}

func (c *StreamConn) Write(p []byte) (int, error) {
	total := 0
	for len(p) > 0 {
		n := len(p)
		if n > agentChunk {
			n = agentChunk
		}
		if err := c.s.Send(p[:n]); err != nil {
			return total, err
		}
		p = p[n:]
		total += n
	}
	return total, nil
}

func (c *StreamConn) Close() error {
	c.pr.Close()
	c.pw.Close()
	return nil
}
