// Package ubus is the HEAD's ubus client (design §6.2).
//
// The agent relays each session to ubusd as a byte stream with no protocol
// knowledge, so this package is where the ubus wire protocol lives on the
// HEAD side: blob/blobmsg encoding, the message framing, and a client that
// runs over any io.ReadWriteCloser — a session's data channel in production,
// a unix socket to a real ubusd in tests.
//
// The wire format is libubox's, implemented from its headers: 4-byte
// big-endian blob headers (bit 31 extended, bits 30-24 id, bits 23-0 length
// including the header, payload padded to 4), and blobmsg's name-tagged
// variant with a 16-bit name length. Nothing here is invented; the interop
// test against a real ubusd is the check.
package ubus

import (
	"encoding/binary"
	"fmt"
	"math"
)

// blobmsg value types (blobmsg.h).
const (
	bmUnspec = 0
	bmArray  = 1
	bmTable  = 2
	bmString = 3
	bmInt64  = 4
	bmInt32  = 5
	bmInt16  = 6
	bmInt8   = 7
	bmDouble = 8
)

const (
	blobExtended = 0x80000000
	blobIDMask   = 0x7f000000
	blobLenMask  = 0x00ffffff
)

func pad4(n int) int { return (n + 3) &^ 3 }

// putAttr appends one plain blob attr (ubus top-level attributes).
func putAttr(buf []byte, id int, payload []byte) []byte {
	hdr := uint32(id)<<24 | uint32(4+len(payload))
	var h [4]byte
	binary.BigEndian.PutUint32(h[:], hdr)
	buf = append(buf, h[:]...)
	buf = append(buf, payload...)
	for i := len(payload); i%4 != 0; i++ {
		buf = append(buf, 0)
	}
	return buf
}

func putAttrString(buf []byte, id int, s string) []byte {
	return putAttr(buf, id, append([]byte(s), 0))
}

func putAttrU32(buf []byte, id int, v uint32) []byte {
	var p [4]byte
	binary.BigEndian.PutUint32(p[:], v)
	return putAttr(buf, id, p[:])
}

// attr is one parsed blob attribute.
type attr struct {
	id       int
	extended bool
	payload  []byte
}

// parseAttrs walks a sequence of blob attrs (the payload of a container).
func parseAttrs(b []byte) ([]attr, error) {
	var out []attr

	for len(b) > 0 {
		if len(b) < 4 {
			return nil, fmt.Errorf("blob truncated at header")
		}
		hdr := binary.BigEndian.Uint32(b[:4])
		alen := int(hdr & blobLenMask)
		if alen < 4 || alen > len(b) {
			return nil, fmt.Errorf("blob attr length %d out of range", alen)
		}
		out = append(out, attr{
			id:       int(hdr&blobIDMask) >> 24,
			extended: hdr&blobExtended != 0,
			payload:  b[4:alen],
		})
		adv := pad4(alen)
		if adv > len(b) {
			adv = len(b)
		}
		b = b[adv:]
	}
	return out, nil
}

// EncodeMsg encodes a map into a blobmsg attribute sequence — the payload of
// UBUS_ATTR_DATA. Go types map onto blobmsg the way libubus callers use it:
// bool as int8, integers as int32/int64 by size, float64 as double, nested
// maps and slices as tables and arrays.
func EncodeMsg(m map[string]any) ([]byte, error) {
	var buf []byte
	var err error

	// Deterministic order keeps tests byte-stable.
	for _, k := range sortedKeys(m) {
		buf, err = putBlobmsg(buf, k, m[k])
		if err != nil {
			return nil, err
		}
	}
	return buf, nil
}

func putBlobmsg(buf []byte, name string, v any) ([]byte, error) {
	var typ int
	var val []byte

	switch x := v.(type) {
	case bool:
		typ = bmInt8
		if x {
			val = []byte{1}
		} else {
			val = []byte{0}
		}
	case int:
		if x >= math.MinInt32 && x <= math.MaxInt32 {
			typ = bmInt32
			val = make([]byte, 4)
			binary.BigEndian.PutUint32(val, uint32(int32(x)))
		} else {
			typ = bmInt64
			val = make([]byte, 8)
			binary.BigEndian.PutUint64(val, uint64(int64(x)))
		}
	case int64:
		typ = bmInt64
		val = make([]byte, 8)
		binary.BigEndian.PutUint64(val, uint64(x))
	case uint32:
		typ = bmInt32
		val = make([]byte, 4)
		binary.BigEndian.PutUint32(val, x)
	case float64:
		typ = bmDouble
		val = make([]byte, 8)
		binary.BigEndian.PutUint64(val, math.Float64bits(x))
	case string:
		typ = bmString
		val = append([]byte(x), 0)
	case []byte:
		// Raw pre-encoded blobmsg children (already a table payload).
		typ = bmTable
		val = x
	case map[string]any:
		typ = bmTable
		nested, err := EncodeMsg(x)
		if err != nil {
			return nil, err
		}
		val = nested
	case []any:
		typ = bmArray
		var nested []byte
		var err error
		for _, e := range x {
			nested, err = putBlobmsg(nested, "", e)
			if err != nil {
				return nil, err
			}
		}
		val = nested
	case nil:
		typ = bmUnspec
	default:
		return nil, fmt.Errorf("cannot encode %T into blobmsg", v)
	}

	// blobmsg header: u16 namelen (BE), name, nul, padded to 4.
	nameHdr := make([]byte, 2+len(name)+1)
	binary.BigEndian.PutUint16(nameHdr, uint16(len(name)))
	copy(nameHdr[2:], name)
	nameLen := pad4(len(nameHdr))
	for len(nameHdr) < nameLen {
		nameHdr = append(nameHdr, 0)
	}

	payload := append(nameHdr, val...)
	hdr := blobExtended | uint32(typ)<<24 | uint32(4+len(payload))
	var h [4]byte
	binary.BigEndian.PutUint32(h[:], hdr)

	buf = append(buf, h[:]...)
	buf = append(buf, payload...)
	for i := len(payload); i%4 != 0; i++ {
		buf = append(buf, 0)
	}
	return buf, nil
}

// DecodeMsg parses a blobmsg attribute sequence into a map.
func DecodeMsg(b []byte) (map[string]any, error) {
	attrs, err := parseAttrs(b)
	if err != nil {
		return nil, err
	}

	out := make(map[string]any, len(attrs))
	for _, a := range attrs {
		name, v, err := decodeBlobmsg(a)
		if err != nil {
			return nil, err
		}
		out[name] = v
	}
	return out, nil
}

func decodeBlobmsg(a attr) (string, any, error) {
	if !a.extended {
		return "", nil, fmt.Errorf("plain blob attr where blobmsg expected")
	}
	if len(a.payload) < 2 {
		return "", nil, fmt.Errorf("blobmsg header truncated")
	}

	nameLen := int(binary.BigEndian.Uint16(a.payload[:2]))
	hdrLen := pad4(2 + nameLen + 1)
	if hdrLen > len(a.payload) {
		return "", nil, fmt.Errorf("blobmsg name truncated")
	}
	name := string(a.payload[2 : 2+nameLen])
	val := a.payload[hdrLen:]

	switch a.id {
	case bmString:
		if len(val) < 1 {
			return name, "", nil
		}
		return name, string(val[:len(val)-1]), nil
	case bmInt8:
		return name, len(val) > 0 && val[0] != 0, nil
	case bmInt16:
		if len(val) < 2 {
			return name, nil, fmt.Errorf("int16 truncated")
		}
		return name, int(int16(binary.BigEndian.Uint16(val))), nil
	case bmInt32:
		if len(val) < 4 {
			return name, nil, fmt.Errorf("int32 truncated")
		}
		return name, int(int32(binary.BigEndian.Uint32(val))), nil
	case bmInt64:
		if len(val) < 8 {
			return name, nil, fmt.Errorf("int64 truncated")
		}
		return name, int64(binary.BigEndian.Uint64(val)), nil
	case bmDouble:
		if len(val) < 8 {
			return name, nil, fmt.Errorf("double truncated")
		}
		return name, math.Float64frombits(binary.BigEndian.Uint64(val)), nil
	case bmTable:
		m, err := DecodeMsg(val)
		return name, m, err
	case bmArray:
		attrs, err := parseAttrs(val)
		if err != nil {
			return name, nil, err
		}
		var arr []any
		for _, e := range attrs {
			_, v, err := decodeBlobmsg(e)
			if err != nil {
				return name, nil, err
			}
			arr = append(arr, v)
		}
		return name, arr, nil
	case bmUnspec:
		return name, nil, nil
	default:
		return name, nil, fmt.Errorf("blobmsg type %d unknown", a.id)
	}
}

func sortedKeys(m map[string]any) []string {
	keys := make([]string, 0, len(m))
	for k := range m {
		keys = append(keys, k)
	}
	for i := 1; i < len(keys); i++ {
		for j := i; j > 0 && keys[j-1] > keys[j]; j-- {
			keys[j-1], keys[j] = keys[j], keys[j-1]
		}
	}
	return keys
}
