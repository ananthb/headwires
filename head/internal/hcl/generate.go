// Package hcl generates the hardware compatibility list (design §2.5).
//
// The list is published, not enforced. For every profile it attempts a
// BLDR build and records the outcome; for devices in the CI rig it carries measured
// free RAM after boot under the Headwire base, and it accepts community figures
// for the rest. Nothing here filters, excludes, or gates — §2 supports any
// device that builds and boots, and the forums own the rest. A generator that
// dropped profiles it disapproved of would quietly reintroduce the resource
// floor this design removed.
package hcl

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"sort"
	"time"

	"github.com/headwires/head/internal/bldr"
)

// Profile is one device the list covers.
type Profile struct {
	Target  string `json:"target"`
	Profile string `json:"profile"`
	Vendor  string `json:"vendor,omitempty"`
	Model   string `json:"model,omitempty"`
}

// BuildStatus is the outcome of the BLDR build attempt.
type BuildStatus string

const (
	BuildOK      BuildStatus = "ok"
	BuildFailed  BuildStatus = "failed"
	BuildUnknown BuildStatus = "unknown" // server unreachable; not a fact about the device
)

// RAMSource records where a free-RAM figure came from, because §2.5 treats
// measured and community-submitted figures as different kinds of evidence and
// publishing them indistinguishably would misrepresent both.
type RAMSource string

const (
	RAMFromCI        RAMSource = "ci"
	RAMFromCommunity RAMSource = "community"
	RAMUnknown       RAMSource = ""
)

// Entry is one row of the published list.
type Entry struct {
	Profile Profile `json:"profile"`

	Build      BuildStatus `json:"build"`
	BuildError string      `json:"build_error,omitempty"`

	FreeRAMKB int       `json:"free_ram_kb,omitempty"`
	RAMSource RAMSource `json:"ram_source,omitempty"`

	Version        string `json:"version"`
	PackageSetHash string `json:"package_set_hash"`
	AttemptedAt    string `json:"attempted_at"`
}

// Measurement is a free-RAM figure fed in from the CI rig or from a
// community submission. The generator never invents one.
type Measurement struct {
	Target    string    `json:"target"`
	Profile   string    `json:"profile"`
	FreeRAMKB int       `json:"free_ram_kb"`
	Source    RAMSource `json:"source"`
}

type Generator struct {
	Client   *bldr.Client
	Version  string
	Packages []string

	// Concurrency bounds parallel build attempts. the BLDR queues server-side, so
	// this is politeness toward a shared builder rather than a throughput
	// knob.
	Concurrency int

	// Now is injectable so generated lists are reproducible in tests.
	Now func() time.Time
}

func (g *Generator) now() time.Time {
	if g.Now != nil {
		return g.Now()
	}
	return time.Now().UTC()
}

// Generate attempts a build for every profile and returns one entry each.
//
// It returns entries even when builds fail, and it does not return an error
// for a failed build — a device that does not build is a row in the list, not
// an error in the run. Only a caller-cancelled context aborts.
func (g *Generator) Generate(ctx context.Context, profiles []Profile, measured []Measurement) ([]Entry, error) {
	ram := make(map[string]Measurement, len(measured))
	for _, m := range measured {
		ram[m.Target+"/"+m.Profile] = m
	}

	concurrency := g.Concurrency
	if concurrency < 1 {
		concurrency = 1
	}

	pkgHash := bldr.PackageSetHash(g.Packages)
	entries := make([]Entry, len(profiles))
	sem := make(chan struct{}, concurrency)
	done := make(chan struct{})

	for i, p := range profiles {
		sem <- struct{}{}
		go func(i int, p Profile) {
			defer func() { <-sem; done <- struct{}{} }()
			entries[i] = g.attempt(ctx, p, pkgHash, ram[p.Target+"/"+p.Profile])
		}(i, p)
	}

	for range profiles {
		<-done
	}

	if err := ctx.Err(); err != nil {
		return entries, err
	}

	sort.Slice(entries, func(a, b int) bool {
		if entries[a].Profile.Target != entries[b].Profile.Target {
			return entries[a].Profile.Target < entries[b].Profile.Target
		}
		return entries[a].Profile.Profile < entries[b].Profile.Profile
	})

	return entries, nil
}

func (g *Generator) attempt(ctx context.Context, p Profile, pkgHash string, m Measurement) Entry {
	e := Entry{
		Profile:        p,
		Version:        g.Version,
		PackageSetHash: pkgHash,
		AttemptedAt:    g.now().Format(time.RFC3339),
		FreeRAMKB:      m.FreeRAMKB,
		RAMSource:      m.Source,
	}

	// No Defaults here on purpose. The HCL asks whether a profile builds at
	// all; a per-WIRE bootstrap fragment would make every row a cache miss
	// and would not change the answer.
	_, err := g.Client.Build(ctx, bldr.BuildRequest{
		Version:  g.Version,
		Target:   p.Target,
		Profile:  p.Profile,
		Packages: g.Packages,
	})

	switch {
	case err == nil:
		e.Build = BuildOK
	case ctx.Err() != nil:
		e.Build = BuildUnknown
		e.BuildError = "run cancelled before this profile was attempted"
	default:
		var be *bldr.BuildError
		if errors.As(err, &be) {
			// The server built and refused. That is a fact about the
			// device and belongs in the published list.
			e.Build = BuildFailed
			e.BuildError = be.Error()
		} else {
			// Transport trouble says nothing about the device. Recording
			// it as a failure would publish a claim we have not earned.
			e.Build = BuildUnknown
			e.BuildError = err.Error()
		}
	}

	return e
}

// WriteJSON emits the machine-readable list.
func WriteJSON(w io.Writer, entries []Entry) error {
	enc := json.NewEncoder(w)
	enc.SetIndent("", "  ")
	return enc.Encode(entries)
}

// WriteMarkdown emits the human-readable list.
func WriteMarkdown(w io.Writer, entries []Entry) error {
	var ok, failed, unknown int
	for _, e := range entries {
		switch e.Build {
		case BuildOK:
			ok++
		case BuildFailed:
			failed++
		default:
			unknown++
		}
	}

	fmt.Fprintf(w, "# Hardware compatibility\n\n")
	fmt.Fprintf(w, "%d profiles attempted: %d build, %d do not, %d inconclusive.\n\n",
		len(entries), ok, failed, unknown)
	fmt.Fprintf(w, "This is a published measurement, not a supported-hardware list. "+
		"A profile that builds and boots ships; the free-RAM column is there so "+
		"you can make your own call about whether it will be happy.\n\n")
	fmt.Fprintf(w, "| Target | Profile | Builds | Free RAM after boot | Source |\n")
	fmt.Fprintf(w, "|---|---|---|---|---|\n")

	for _, e := range entries {
		ram := "—"
		if e.FreeRAMKB > 0 {
			ram = fmt.Sprintf("%d kB", e.FreeRAMKB)
		}

		src := string(e.RAMSource)
		if src == "" {
			src = "—"
		}

		fmt.Fprintf(w, "| %s | %s | %s | %s | %s |\n",
			e.Profile.Target, e.Profile.Profile, e.Build, ram, src)
	}

	return nil
}
