package ubus

import (
	"reflect"
	"testing"
)

func TestBlobmsgRoundTrip(t *testing.T) {
	in := map[string]any{
		"str":    "value",
		"empty":  "",
		"yes":    true,
		"no":     false,
		"num":    42,
		"neg":    -7,
		"big":    int64(1) << 40,
		"pi":     3.5,
		"nested": map[string]any{"inner": "x", "n": 1},
		"list":   []any{"a", "b"},
	}

	enc, err := EncodeMsg(in)
	if err != nil {
		t.Fatal(err)
	}
	out, err := DecodeMsg(enc)
	if err != nil {
		t.Fatal(err)
	}

	if !reflect.DeepEqual(out, in) {
		t.Fatalf("round trip mismatch:\n in: %#v\nout: %#v", in, out)
	}
}

func TestBlobmsgAlignment(t *testing.T) {
	// Names of every length mod 4 exercise the header padding.
	for _, name := range []string{"a", "ab", "abc", "abcd", "abcde"} {
		enc, err := EncodeMsg(map[string]any{name: "v"})
		if err != nil {
			t.Fatal(err)
		}
		if len(enc)%4 != 0 {
			t.Errorf("name %q: encoded length %d not 4-aligned", name, len(enc))
		}
		out, err := DecodeMsg(enc)
		if err != nil || out[name] != "v" {
			t.Errorf("name %q: round trip failed: %v %v", name, out, err)
		}
	}
}

func TestDecodeRefusesGarbage(t *testing.T) {
	for _, b := range [][]byte{
		{0x01},                         // truncated header
		{0xff, 0xff, 0xff, 0xff},       // absurd length
		{0x80, 0x00, 0x00, 0x05, 0x00}, // extended attr with truncated name header
	} {
		if _, err := DecodeMsg(b); err == nil {
			t.Errorf("accepted %x", b)
		}
	}
}
