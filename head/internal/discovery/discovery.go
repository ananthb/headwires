// Package discovery advertises and browses the management-plane DNS-SD
// service (design §6.5).
//
// Discovery is a hint, never trust: it produces candidate endpoints, and the
// pinned Noise statics (§6.1) decide which of them are real. A forged
// advertisement points a dialler at a socket that fails its handshake, and
// nothing more. WIREs advertise nothing — the HEAD side announces, the
// device side only resolves.
package discovery

import (
	"context"
	"encoding/hex"
	"fmt"
	"net"
	"strings"

	"github.com/grandcat/zeroconf"

	"github.com/headwires/head/internal/registry"
)

// Service is the DNS-SD service type every HEAD advertises on the management
// VLAN (§6.5).
const Service = "_headwire._tcp"

// TXT carries the §6.5 record fields. Both are discriminators in the §5.2
// sense — routing hints for co-located sites, not authentication.
type TXT struct {
	Site   [8]byte // site_id8
	HeadID [6]byte
}

func (t TXT) records() []string {
	return []string{
		"site=" + hex.EncodeToString(t.Site[:]),
		"id=" + hex.EncodeToString(t.HeadID[:]),
	}
}

// ParseTXT reads the §6.5 fields from a discovered record set. Unknown keys
// are ignored — additions must not break old resolvers.
func ParseTXT(records []string) (TXT, error) {
	var out TXT
	var haveSite, haveID bool

	for _, r := range records {
		k, v, ok := strings.Cut(r, "=")
		if !ok {
			continue
		}
		switch k {
		case "site":
			raw, err := hex.DecodeString(v)
			if err != nil || len(raw) != 8 {
				return out, fmt.Errorf("site record %q is not 8 hex bytes", v)
			}
			copy(out.Site[:], raw)
			haveSite = true
		case "id":
			raw, err := hex.DecodeString(v)
			if err != nil || len(raw) != 6 {
				return out, fmt.Errorf("id record %q is not 6 hex bytes", v)
			}
			copy(out.HeadID[:], raw)
			haveID = true
		}
	}

	if !haveSite || !haveID {
		return out, fmt.Errorf("advertisement lacks site or id")
	}
	return out, nil
}

// Announcer is the HEAD's advertisement (§6.5): one service instance named
// by head_id, on the management port.
type Announcer struct {
	server *zeroconf.Server
}

// Announce registers the service. siteID is the seed's string form; headID
// is this HEAD's identity (BLAKE2s of its static, same derivation as
// wire_id). ifaces limits announcement to given interfaces — production
// passes the management interface; empty means all multicast-capable
// interfaces, which is for development only.
func Announce(instancePort int, siteID string, headID [6]byte, ifaces []net.Interface) (*Announcer, error) {
	txt := TXT{Site: registry.SiteID8(siteID), HeadID: headID}

	server, err := zeroconf.Register(
		hex.EncodeToString(headID[:]), // instance
		Service,
		"local.",
		instancePort,
		txt.records(),
		ifaces,
	)
	if err != nil {
		return nil, fmt.Errorf("mdns register: %w", err)
	}
	return &Announcer{server: server}, nil
}

func (a *Announcer) Close() {
	a.server.Shutdown()
}

// Candidate is one discovered HEAD: an endpoint to dial and the
// discriminators to pre-filter on. Nothing here is authenticated; the Noise
// handshake against pinned statics is what decides (§6.5).
type Candidate struct {
	HeadID    [6]byte
	Endpoints []string // host:port, IPv6 preferred first (§5.12)
}

// Browse looks for HEADs of the given site until ctx expires. The site
// filter discards co-located foreign sites the same way §5.2's site_id
// does — advertisements that do not parse are skipped, not fatal, because
// the mDNS namespace is shared with whatever else lives on the network.
func Browse(ctx context.Context, siteID string) ([]Candidate, error) {
	resolver, err := zeroconf.NewResolver(nil)
	if err != nil {
		return nil, fmt.Errorf("mdns resolver: %w", err)
	}

	site := registry.SiteID8(siteID)
	entries := make(chan *zeroconf.ServiceEntry, 16)
	var out []Candidate

	done := make(chan struct{})
	go func() {
		defer close(done)
		for e := range entries {
			txt, err := ParseTXT(e.Text)
			if err != nil || txt.Site != site {
				continue
			}

			c := Candidate{HeadID: txt.HeadID}
			for _, ip := range e.AddrIPv6 {
				c.Endpoints = append(c.Endpoints, net.JoinHostPort(ip.String(), fmt.Sprintf("%d", e.Port)))
			}
			for _, ip := range e.AddrIPv4 {
				c.Endpoints = append(c.Endpoints, net.JoinHostPort(ip.String(), fmt.Sprintf("%d", e.Port)))
			}
			if len(c.Endpoints) > 0 {
				out = append(out, c)
			}
		}
	}()

	if err := resolver.Browse(ctx, Service, "local.", entries); err != nil {
		return nil, fmt.Errorf("mdns browse: %w", err)
	}
	<-ctx.Done()
	<-done

	return out, nil
}
