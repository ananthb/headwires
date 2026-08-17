// Command head is the Headwires controller (design §7).
//
// Phase 0 wires up the build path only: the ASU client and the hardware
// compatibility list generator. The intent store, renderer, RF planner and UI
// land in later phases.
package main

import (
	"context"
	"encoding/json"
	"flag"
	"fmt"
	"os"
	"os/signal"
	"strings"
	"syscall"

	"github.com/headwires/head/internal/asu"
	"github.com/headwires/head/internal/hcl"
)

func main() {
	if len(os.Args) < 2 {
		usage()
		os.Exit(2)
	}

	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer stop()

	var err error
	switch os.Args[1] {
	case "hcl":
		err = runHCL(ctx, os.Args[2:])
	case "build":
		err = runBuild(ctx, os.Args[2:])
	default:
		usage()
		os.Exit(2)
	}

	if err != nil {
		fmt.Fprintf(os.Stderr, "head: %v\n", err)
		os.Exit(1)
	}
}

func usage() {
	fmt.Fprint(os.Stderr, `head — Headwires controller

  head hcl    generate the hardware compatibility list (§2.5)
  head build  build one image via the self-hosted ASU (§3)
`)
}

func runHCL(ctx context.Context, args []string) error {
	fs := flag.NewFlagSet("hcl", flag.ExitOnError)
	server := fs.String("server", "", "ASU server base URL")
	version := fs.String("version", "", "OpenWrt release to build against")
	profiles := fs.String("profiles", "", "JSON file listing profiles to attempt")
	measured := fs.String("measured", "", "JSON file of free-RAM measurements (optional)")
	packages := fs.String("packages", "headwire-base", "comma-separated package set")
	format := fs.String("format", "markdown", "markdown or json")
	parallel := fs.Int("parallel", 4, "concurrent build attempts")
	if err := fs.Parse(args); err != nil {
		return err
	}

	if *server == "" || *version == "" || *profiles == "" {
		return fmt.Errorf("-server, -version and -profiles are required")
	}

	var list []hcl.Profile
	if err := readJSON(*profiles, &list); err != nil {
		return err
	}

	var measurements []hcl.Measurement
	if *measured != "" {
		if err := readJSON(*measured, &measurements); err != nil {
			return err
		}
	}

	g := &hcl.Generator{
		Client:      asu.New(*server),
		Version:     *version,
		Packages:    splitPackages(*packages),
		Concurrency: *parallel,
	}

	entries, err := g.Generate(ctx, list, measurements)
	if err != nil {
		// Entries are still worth emitting: a cancelled run has real
		// results for the profiles that finished, and §2.5 publishes
		// what is known rather than withholding a partial list.
		fmt.Fprintf(os.Stderr, "head: run incomplete: %v\n", err)
	}

	if *format == "json" {
		return hcl.WriteJSON(os.Stdout, entries)
	}
	return hcl.WriteMarkdown(os.Stdout, entries)
}

func runBuild(ctx context.Context, args []string) error {
	fs := flag.NewFlagSet("build", flag.ExitOnError)
	server := fs.String("server", "", "ASU server base URL")
	version := fs.String("version", "", "OpenWrt release to build against")
	target := fs.String("target", "", "target, e.g. ath79/generic")
	profile := fs.String("profile", "", "device profile")
	packages := fs.String("packages", "headwire-base", "comma-separated package set")
	defaults := fs.String("defaults", "", "uci-defaults fragment to embed (file)")
	cacheDir := fs.String("cache", "", "image cache directory")
	if err := fs.Parse(args); err != nil {
		return err
	}

	if *server == "" || *version == "" || *target == "" || *profile == "" {
		return fmt.Errorf("-server, -version, -target and -profile are required")
	}
	if *cacheDir == "" {
		return fmt.Errorf("-cache is required")
	}

	req := asu.BuildRequest{
		Version:  *version,
		Target:   *target,
		Profile:  *profile,
		Packages: splitPackages(*packages),
	}

	if *defaults != "" {
		raw, err := os.ReadFile(*defaults)
		if err != nil {
			return fmt.Errorf("read defaults fragment: %w", err)
		}
		req.Defaults = string(raw)
	}

	path, err := asu.New(*server).BuildCached(ctx, asu.NewCache(*cacheDir), req)
	if err != nil {
		return err
	}

	fmt.Println(path)
	return nil
}

func readJSON(path string, v any) error {
	raw, err := os.ReadFile(path)
	if err != nil {
		return err
	}
	if err := json.Unmarshal(raw, v); err != nil {
		return fmt.Errorf("parse %s: %w", path, err)
	}
	return nil
}

func splitPackages(s string) []string {
	var out []string
	for _, p := range strings.Split(s, ",") {
		if p = strings.TrimSpace(p); p != "" {
			out = append(out, p)
		}
	}
	return out
}
