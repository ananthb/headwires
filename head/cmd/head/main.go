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

	"path/filepath"
	"sort"

	"github.com/headwires/head/internal/asu"
	"github.com/headwires/head/internal/hcl"
	"github.com/headwires/head/internal/intent"
	"github.com/headwires/head/internal/render"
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
	case "render":
		err = runRender(os.Args[2:])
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

  head hcl     generate the hardware compatibility list (§2.5)
  head build   build one image via ASU (§3)
  head render  render one WIRE's config set from an intent file (§7)
`)
}

func runHCL(ctx context.Context, args []string) error {
	fs := flag.NewFlagSet("hcl", flag.ExitOnError)
	server := fs.String("server", "", "ASU base URL")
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
	server := fs.String("server", "", "ASU base URL")
	version := fs.String("version", "", "OpenWrt release to build against")
	target := fs.String("target", "", "target, e.g. ath79/generic")
	profile := fs.String("profile", "", "device profile")
	packages := fs.String("packages", "headwire-base", "comma-separated package set")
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

	// No per-site or per-device input: the image is stateless (§3), and
	// seeding happens locally after the build.
	req := asu.BuildRequest{
		Version:  *version,
		Target:   *target,
		Profile:  *profile,
		Packages: splitPackages(*packages),
	}

	path, err := asu.New(*server).BuildCached(ctx, asu.NewCache(*cacheDir), req)
	if err != nil {
		return err
	}

	fmt.Println(path)
	return nil
}

// runRender renders from a JSON intent file rather than the store — the
// development and inspection path. The gateway's push path renders from the
// store directly.
func runRender(args []string) error {
	fs := flag.NewFlagSet("render", flag.ExitOnError)
	intentPath := fs.String("intent", "", "intent JSON file")
	wireID := fs.String("wire", "", "wire_id to render for")
	devicePath := fs.String("device", "", "device JSON file (radios)")
	gen := fs.Int64("generation", 0, "generation number to stamp")
	out := fs.String("out", "", "output directory")
	if err := fs.Parse(args); err != nil {
		return err
	}
	if *intentPath == "" || *wireID == "" || *devicePath == "" || *out == "" {
		return fmt.Errorf("-intent, -wire, -device and -out are required")
	}

	var it intent.Intent
	if err := readJSON(*intentPath, &it); err != nil {
		return err
	}
	var dev render.Device
	if err := readJSON(*devicePath, &dev); err != nil {
		return err
	}

	w, ok := it.WireByID(*wireID)
	if !ok {
		return fmt.Errorf("wire %s is not in the intent", *wireID)
	}

	files, err := render.Render(&it, w, &dev, *gen)
	if err != nil {
		return err
	}

	paths := make([]string, 0, len(files))
	for p := range files {
		paths = append(paths, p)
	}
	sort.Strings(paths)

	for _, p := range paths {
		dst := filepath.Join(*out, filepath.FromSlash(p))
		if err := os.MkdirAll(filepath.Dir(dst), 0o755); err != nil {
			return err
		}
		if err := os.WriteFile(dst, files[p], 0o644); err != nil {
			return err
		}
		fmt.Println(dst)
	}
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
