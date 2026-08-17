package render

import (
	"fmt"
	"strings"
)

// uciFile builds an /etc/config file. Output is deterministic: sections and
// options appear exactly in the order they were added, and callers iterate
// intent in sorted order. Same intent, same WIRE, same device → identical
// bytes, which is what makes drift detection (§9) a hash comparison.
type uciFile struct {
	b strings.Builder
}

// comment writes a # line. The renderer comments sparingly and only with
// design references — the file is machine-written and machine-replaced, and a
// comment's audience is the person reading it during an incident.
func (f *uciFile) comment(text string) {
	fmt.Fprintf(&f.b, "# %s\n", text)
}

func (f *uciFile) section(typ, name string) {
	if f.b.Len() > 0 {
		f.b.WriteByte('\n')
	}
	if name == "" {
		fmt.Fprintf(&f.b, "config %s\n", typ)
	} else {
		fmt.Fprintf(&f.b, "config %s '%s'\n", typ, name)
	}
}

func (f *uciFile) option(key, value string) {
	fmt.Fprintf(&f.b, "\toption %s %s\n", key, quote(value))
}

func (f *uciFile) optionInt(key string, value int) {
	f.option(key, fmt.Sprintf("%d", value))
}

func (f *uciFile) optionBool(key string, value bool) {
	if value {
		f.option(key, "1")
	} else {
		f.option(key, "0")
	}
}

func (f *uciFile) list(key, value string) {
	fmt.Fprintf(&f.b, "\tlist %s %s\n", key, quote(value))
}

func (f *uciFile) bytes() []byte {
	return []byte(f.b.String())
}

// quote single-quotes a value for UCI. Passphrases are user data and may
// contain anything; a single quote inside becomes '\” exactly as in shell.
func quote(v string) string {
	return "'" + strings.ReplaceAll(v, "'", `'\''`) + "'"
}
