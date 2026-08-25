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
	"context"
	"crypto/rand"
	"encoding/hex"
	"flag"
	"fmt"
	"log"
	"net"
	"os"
	"sync/atomic"
	"time"

	"golang.org/x/crypto/curve25519"

	"github.com/headwires/head/internal/gateway"
	"github.com/headwires/head/internal/registry"
	"github.com/headwires/head/internal/ubus"
)

func main() {
	envOut := flag.String("env-out", "", "file to write the client's environment to")
	site := flag.String("site", "example-site", "site_id")
	writeKey := flag.String("write-key", "", "also write the client private key (binary) here, for the agent daemon's identity dir")
	ubusSock := flag.String("ubus-sock", "", "serve a unix echo socket here, standing in for ubusd")
	statusOut := flag.String("status-out", "", "write RELAY_OK here once a probe round-trips through the agent's relay")
	ubusCall := flag.String("ubus-call", "", "run the ubus client over the session: call <obj>.echo through the relay, write UBUS_OK on success")
	ubusDirect := flag.String("ubus-direct", "", "debug mode: call hwtest.echo on a ubusd unix socket directly and exit")
	flag.Parse()

	if *ubusDirect != "" {
		uc, err := net.Dial("unix", *ubusDirect)
		if err != nil {
			log.Fatal(err)
		}
		cl, err := ubus.New(uc)
		if err != nil {
			log.Fatal(err)
		}
		ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
		defer cancel()
		reply, err := cl.Call(ctx, "hwtest", "echo", map[string]any{"msg": "direct"})
		if err != nil {
			log.Fatal(err)
		}
		fmt.Printf("direct reply: %v\n", reply)
		if reply["msg"] != "direct" || reply["from"] != "c-provider" {
			log.Fatal("unexpected reply")
		}
		fmt.Println("UBUS_DIRECT_OK")
		return
	}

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

	if *writeKey != "" {
		if err := os.WriteFile(*writeKey, clientPriv, 0o600); err != nil {
			log.Fatal(err)
		}
	}

	// The mock ubusd: a unix stream echo. The relay is a byte pipe with no
	// protocol knowledge (§6.2), so an echo through
	// gateway → agent → unix → agent → gateway proves the whole path.
	// Skipped when -ubus-call is set — that mode talks to a real ubusd the
	// agent connects to on its own.
	if *ubusSock != "" && *ubusCall == "" {
		uln, err := net.Listen("unix", *ubusSock)
		if err != nil {
			log.Fatal(err)
		}
		go func() {
			for {
				c, err := uln.Accept()
				if err != nil {
					return
				}
				go func() {
					buf := make([]byte, 4096)
					for {
						n, err := c.Read(buf)
						if err != nil {
							return
						}
						c.Write(buf[:n])
					}
				}()
			}
		}()
	}

	const probe = "hw-relay-probe"
	var conn atomic.Pointer[gateway.StreamConn]

	srv := &gateway.Server{
		Registry: reg,
		Static:   headStatic,
		SiteID:   *site,
		OnData: func(s *gateway.Session, b []byte) {
			if c := conn.Load(); c != nil {
				c.Feed(b)
				return
			}
			if *statusOut != "" && string(b) == probe {
				os.WriteFile(*statusOut, []byte("RELAY_OK\n"), 0o600)
				return
			}
			s.Send(append([]byte("re: "), b...))
		},
	}

	switch {
	case *ubusCall != "":
		// The §6.2 proof: the HEAD as a real ubus client, through the Noise
		// session, through the agent's relay, into a real ubusd, calling a
		// real object. This is the path a config apply and the §6.4 confirm
		// take.
		srv.OnSessionUp = func(s *gateway.Session) {
			c := gateway.NewStreamConn(s)
			conn.Store(c)
			go func() {
				ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
				defer cancel()

				cl, err := ubus.New(c)
				if err != nil {
					log.Printf("ubus hello failed: %v", err)
					return
				}
				reply, err := cl.Call(ctx, *ubusCall, "echo", map[string]any{"msg": "over the fabric"})
				if err != nil {
					log.Printf("ubus call failed: %v", err)
					return
				}
				if reply["msg"] == "over the fabric" && reply["from"] == "c-provider" {
					os.WriteFile(*statusOut, []byte("UBUS_OK\n"), 0o600)
				} else {
					log.Printf("unexpected reply: %v", reply)
				}
			}()
		}
	case *statusOut != "":
		srv.OnSessionUp = func(s *gateway.Session) {
			s.Send([]byte(probe))
		}
	}

	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		log.Fatal(err)
	}

	host, port, _ := net.SplitHostPort(ln.Addr().String())
	env := fmt.Sprintf(
		"HW_HOST=%s\nHW_PORT=%s\nHW_SITE=%s\nHW_PRIV=%s\nHW_HEAD_PUB=%s\nHW_HEAD_VERIFY=%s\n",
		host, port, *site,
		hex.EncodeToString(clientPriv),
		hex.EncodeToString(headStatic.Public),
		hex.EncodeToString(reg.VerifyKey()),
	)
	if err := os.WriteFile(*envOut, []byte(env), 0o600); err != nil {
		log.Fatal(err)
	}

	log.Printf("interop gateway on %s, wire %s enrolled", ln.Addr(), p.WireID)
	log.Fatal(srv.Serve(ln))
}
