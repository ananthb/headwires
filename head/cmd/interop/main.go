// Command interop is the Go end of the C↔Go transport interop test
// (test/interop/run.sh). It stands up a real gateway with a real registry,
// generates and enrolls a client identity, and echoes data frames — the C
// dialler passing against it is the proof that the two Noise implementations
// agree (§6.1).
//
// Test harness only. It generates the client's private key, which production
// never does anywhere (§3) — the whole point of the harness is that both
// sides derive the same public key from it.
package main

import (
	"crypto/rand"
	"encoding/hex"
	"flag"
	"fmt"
	"log"
	"net"
	"os"

	"golang.org/x/crypto/curve25519"

	"github.com/headwires/head/internal/gateway"
	"github.com/headwires/head/internal/registry"
)

func main() {
	envOut := flag.String("env-out", "", "file to write the client's environment to")
	site := flag.String("site", "example-site", "site_id")
	flag.Parse()

	if *envOut == "" {
		log.Fatal("-env-out is required")
	}

	dir, err := os.MkdirTemp("", "hw-interop-*")
	if err != nil {
		log.Fatal(err)
	}
	defer os.RemoveAll(dir)

	reg, err := registry.Open(dir, *site)
	if err != nil {
		log.Fatal(err)
	}
	defer reg.Close()

	headStatic, err := gateway.GenerateKeypair()
	if err != nil {
		log.Fatal(err)
	}

	// The client identity: private generated here (harness only), public
	// derived exactly as Monocypher's crypto_x25519_public_key does, then
	// enrolled through the real adoption path.
	clientPriv := make([]byte, 32)
	if _, err := rand.Read(clientPriv); err != nil {
		log.Fatal(err)
	}
	clientPub, err := curve25519.X25519(clientPriv, curve25519.Basepoint)
	if err != nil {
		log.Fatal(err)
	}
	p, err := reg.ReportPending(clientPub, "b0b1b2b3b4b5", "interop")
	if err != nil || p == nil {
		log.Fatalf("report: %v %v", p, err)
	}
	if _, _, err := reg.Approve(p.WireID, "interop"); err != nil {
		log.Fatal(err)
	}

	srv := &gateway.Server{
		Registry: reg,
		Static:   headStatic,
		SiteID:   *site,
		OnData: func(s *gateway.Session, b []byte) {
			s.Send(append([]byte("re: "), b...))
		},
	}

	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		log.Fatal(err)
	}

	host, port, _ := net.SplitHostPort(ln.Addr().String())
	env := fmt.Sprintf(
		"HW_HOST=%s\nHW_PORT=%s\nHW_SITE=%s\nHW_PRIV=%s\nHW_HEAD_PUB=%s\n",
		host, port, *site,
		hex.EncodeToString(clientPriv),
		hex.EncodeToString(headStatic.Public),
	)
	if err := os.WriteFile(*envOut, []byte(env), 0o600); err != nil {
		log.Fatal(err)
	}

	log.Printf("interop gateway on %s, wire %s enrolled", ln.Addr(), p.WireID)
	log.Fatal(srv.Serve(ln))
}
