// Command bldr is the Headwires image builder service (design §3).
//
// It is stateless: images are a pure function of
// (release, target, profile, package_set), everything on disk is a disposable
// cache, and there is no way to pass site or device data through a build. The
// hosted instance and a self-hosted one are the same binary with a different
// -mirror; pointing -mirror at a local release tree is the whole air-gap
// configuration.
//
// Building images requires a Linux host with ImageBuilder's usual toolchain
// expectations. The service starts anywhere, but `make image` will not succeed
// elsewhere, and it does not pretend otherwise.
package main

import (
	"flag"
	"fmt"
	"log"
	"net/http"
	"os"
	"path/filepath"
	"time"

	"github.com/headwires/bldr/internal/build"
)

func main() {
	listen := flag.String("listen", ":8790", "listen address")
	data := flag.String("data", "", "data directory (imagebuilders and store); required")
	mirror := flag.String("mirror", "", "OpenWrt release tree root (default downloads.openwrt.org)")
	workers := flag.Int("workers", 2, "concurrent ImageBuilder runs")
	flag.Parse()

	if *data == "" {
		fmt.Fprintln(os.Stderr, "bldr: -data is required")
		os.Exit(2)
	}

	for _, sub := range []string{"imagebuilders", "store"} {
		if err := os.MkdirAll(filepath.Join(*data, sub), 0o755); err != nil {
			log.Fatalf("create %s: %v", sub, err)
		}
	}

	queue := &build.Queue{
		Builders: &build.ImageBuilders{
			Dir:    filepath.Join(*data, "imagebuilders"),
			Mirror: *mirror,
			HTTP:   &http.Client{Timeout: 15 * time.Minute},
		},
		StoreDir: filepath.Join(*data, "store"),
		Workers:  *workers,
	}

	srv := &http.Server{
		Addr:              *listen,
		Handler:           (&build.Server{Queue: queue}).Handler(),
		ReadHeaderTimeout: 10 * time.Second,
	}

	log.Printf("bldr listening on %s, data in %s", *listen, *data)
	log.Fatal(srv.ListenAndServe())
}
