package ubus

import (
	"context"
	"encoding/binary"
	"errors"
	"fmt"
	"io"
	"sync"
)

// Message types and attributes, from ubusmsg.h. Header fields have been
// big-endian on the wire since ubus unified on it; the version byte is 0.
const (
	msgHello       = 0
	msgStatus      = 1
	msgData        = 2
	msgPing        = 3
	msgLookup      = 4
	msgInvoke      = 5
	msgAddObject   = 6
	msgRemoveObj   = 7
	msgSubscribe   = 8
	msgUnsubscribe = 9
	msgNotify      = 10
	msgMonitor     = 11
)

const (
	attrStatus    = 1
	attrObjPath   = 2
	attrObjID     = 3
	attrMethod    = 4
	attrObjType   = 5
	attrSignature = 6
	attrData      = 7
	attrActive    = 9
	attrNoReply   = 10
	attrUser      = 12
	attrGroup     = 13
)

// Status codes (ubus.h). Zero is success; the rest matter mostly for telling
// "no such object" from "the object said no".
const (
	StatusOK               = 0
	StatusInvalidCommand   = 1
	StatusInvalidArgument  = 2
	StatusMethodNotFound   = 3
	StatusNotFound         = 4
	StatusNoData           = 5
	StatusPermissionDenied = 6
	StatusTimeout          = 7
	StatusNotSupported     = 8
	StatusUnknownError     = 9
	StatusConnectionFailed = 10
)

// StatusError is a non-zero ubus status: the bus worked, the call did not.
// Callers distinguish it from transport errors the same way the HCL
// generator distinguishes build failures from unreachable builders.
type StatusError struct{ Code int }

func (e *StatusError) Error() string {
	names := map[int]string{
		StatusInvalidCommand: "invalid command", StatusInvalidArgument: "invalid argument",
		StatusMethodNotFound: "method not found", StatusNotFound: "not found",
		StatusNoData: "no data", StatusPermissionDenied: "permission denied",
		StatusTimeout: "timeout", StatusNotSupported: "not supported",
	}
	if n, ok := names[e.Code]; ok {
		return "ubus: " + n
	}
	return fmt.Sprintf("ubus: status %d", e.Code)
}

type message struct {
	typ   uint8
	seq   uint16
	peer  uint32
	attrs []attr
}

// Client is one ubus client connection: over a session's data channel in
// production (the agent splices it onto ubusd, §6.2), over a unix socket in
// tests. One Client per session — ubusd sees exactly one client per WIRE
// session, which is the §6.2 model.
type Client struct {
	conn io.ReadWriteCloser

	mu      sync.Mutex
	seq     uint16
	pending map[uint16]chan *message
	closed  chan struct{}
	err     error
}

// New completes the connection handshake: ubusd greets each client with a
// HELLO carrying its peer id.
func New(conn io.ReadWriteCloser) (*Client, error) {
	c := &Client{
		conn:    conn,
		pending: make(map[uint16]chan *message),
		closed:  make(chan struct{}),
	}

	hello, err := c.readMsg()
	if err != nil {
		return nil, fmt.Errorf("ubus hello: %w", err)
	}
	if hello.typ != msgHello {
		return nil, fmt.Errorf("ubus: first message type %d, want hello", hello.typ)
	}

	go c.readLoop()
	return c, nil
}

func (c *Client) Close() error {
	c.fail(errors.New("client closed"))
	return nil
}

// Object is one lookup result.
type Object struct {
	Path string
	ID   uint32
}

// Lookup resolves object paths. Empty path lists everything.
func (c *Client) Lookup(ctx context.Context, path string) ([]Object, error) {
	var attrs []byte
	if path != "" {
		attrs = putAttrString(nil, attrObjPath, path)
	}

	var out []Object
	err := c.request(ctx, msgLookup, 0, attrs, func(m *message) {
		var obj Object
		for _, a := range m.attrs {
			switch a.id {
			case attrObjPath:
				if len(a.payload) > 0 {
					obj.Path = string(a.payload[:len(a.payload)-1])
				}
			case attrObjID:
				if len(a.payload) >= 4 {
					obj.ID = binary.BigEndian.Uint32(a.payload)
				}
			}
		}
		if obj.ID != 0 {
			out = append(out, obj)
		}
	})
	return out, err
}

// Call invokes path.method(args) and returns the merged reply. This is the
// §6.2 primitive everything management-shaped rides on: config apply is a
// call to headwire.safety apply, the §6.4 confirm is a call to
// headwire.safety confirm.
func (c *Client) Call(ctx context.Context, path, method string, args map[string]any) (map[string]any, error) {
	objs, err := c.Lookup(ctx, path)
	if err != nil {
		return nil, fmt.Errorf("lookup %s: %w", path, err)
	}
	if len(objs) == 0 {
		return nil, &StatusError{Code: StatusNotFound}
	}
	obj := objs[0].ID

	data, err := EncodeMsg(args)
	if err != nil {
		return nil, err
	}

	attrs := putAttrU32(nil, attrObjID, obj)
	attrs = putAttrString(attrs, attrMethod, method)
	attrs = putAttr(attrs, attrData, data)

	reply := make(map[string]any)
	err = c.request(ctx, msgInvoke, obj, attrs, func(m *message) {
		for _, a := range m.attrs {
			if a.id != attrData {
				continue
			}
			part, err := DecodeMsg(a.payload)
			if err != nil {
				continue
			}
			for k, v := range part {
				reply[k] = v
			}
		}
	})
	if err != nil {
		return nil, fmt.Errorf("call %s.%s: %w", path, method, err)
	}
	return reply, nil
}

// request sends one message and consumes DATA replies until STATUS.
func (c *Client) request(ctx context.Context, typ uint8, peer uint32, attrs []byte, onData func(*message)) error {
	c.mu.Lock()
	select {
	case <-c.closed:
		c.mu.Unlock()
		return c.err
	default:
	}
	c.seq++
	seq := c.seq
	ch := make(chan *message, 8)
	c.pending[seq] = ch
	c.mu.Unlock()

	defer func() {
		c.mu.Lock()
		delete(c.pending, seq)
		c.mu.Unlock()
	}()

	if err := c.writeMsg(typ, seq, peer, attrs); err != nil {
		return err
	}

	for {
		select {
		case <-ctx.Done():
			return ctx.Err()
		case <-c.closed:
			return c.err
		case m := <-ch:
			switch m.typ {
			case msgData:
				if onData != nil {
					onData(m)
				}
			case msgStatus:
				for _, a := range m.attrs {
					if a.id == attrStatus && len(a.payload) >= 4 {
						code := int(binary.BigEndian.Uint32(a.payload))
						if code != StatusOK {
							return &StatusError{Code: code}
						}
						return nil
					}
				}
				return nil
			}
		}
	}
}

func (c *Client) readLoop() {
	for {
		m, err := c.readMsg()
		if err != nil {
			c.fail(err)
			return
		}

		c.mu.Lock()
		ch, ok := c.pending[m.seq]
		c.mu.Unlock()
		if ok {
			select {
			case ch <- m:
			default:
				// A caller not draining its own replies is a programming
				// error surfaced loudly rather than a deadlock.
				c.fail(fmt.Errorf("reply channel overflow on seq %d", m.seq))
				return
			}
		}
		// Unsolicited traffic (notifications, pings) is dropped: this
		// client registers no objects and subscribes to nothing yet.
		// Subscriptions land with telemetry.
	}
}

func (c *Client) fail(err error) {
	c.mu.Lock()
	select {
	case <-c.closed:
	default:
		c.err = err
		close(c.closed)
		c.conn.Close()
	}
	c.mu.Unlock()
}

// Wire framing: 8-byte header (version, type, seq BE, peer BE) followed by
// one container blob attr whose children are the message attributes.
func (c *Client) writeMsg(typ uint8, seq uint16, peer uint32, attrs []byte) error {
	buf := make([]byte, 12, 12+len(attrs))
	buf[0] = 0 // version
	buf[1] = typ
	binary.BigEndian.PutUint16(buf[2:4], seq)
	binary.BigEndian.PutUint32(buf[4:8], peer)
	binary.BigEndian.PutUint32(buf[8:12], uint32(4+len(attrs))) // container, id 0
	buf = append(buf, attrs...)

	c.mu.Lock()
	defer c.mu.Unlock()
	_, err := c.conn.Write(buf)
	return err
}

func (c *Client) readMsg() (*message, error) {
	var hdr [12]byte
	if _, err := io.ReadFull(c.conn, hdr[:]); err != nil {
		return nil, err
	}

	if hdr[0] != 0 {
		return nil, fmt.Errorf("ubus message version %d", hdr[0])
	}

	contLen := int(binary.BigEndian.Uint32(hdr[8:12]) & blobLenMask)
	if contLen < 4 || contLen > 1<<20 {
		return nil, fmt.Errorf("ubus container length %d out of range", contLen)
	}

	body := make([]byte, contLen-4)
	if _, err := io.ReadFull(c.conn, body); err != nil {
		return nil, err
	}

	attrs, err := parseAttrs(body)
	if err != nil {
		return nil, err
	}

	return &message{
		typ:   hdr[1],
		seq:   binary.BigEndian.Uint16(hdr[2:4]),
		peer:  binary.BigEndian.Uint32(hdr[4:8]),
		attrs: attrs,
	}, nil
}
