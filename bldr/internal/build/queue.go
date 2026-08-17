package build

import (
	"context"
	"encoding/json"
	"fmt"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"sync"
	"time"
)

// State is a build's lifecycle. There is no "queued vs building" distinction
// in the API — a client sees 202 until it sees 200 or a failure, which is all
// it can act on.
type State string

const (
	StateBuilding State = "building"
	StateDone     State = "done"
	StateFailed   State = "failed"
)

// Result is what GET /api/v1/build/{hash} returns once a build has finished.
// Field names follow the ASU response so the HEAD client parses either.
type Result struct {
	RequestHash string   `json:"request_hash"`
	Detail      string   `json:"detail"`
	BinDir      string   `json:"bin_dir,omitempty"`
	Images      []Image  `json:"images,omitempty"`
	Stderr      string   `json:"stderr,omitempty"`
	BuildAt     string   `json:"build_at,omitempty"`
	Packages    []string `json:"build_cmd_packages,omitempty"`
}

type Image struct {
	Name   string `json:"name"`
	Type   string `json:"type"`
	SHA256 string `json:"sha256"`
}

// Queue runs builds, deduplicates concurrent identical requests, and persists
// results as cache entries under the store. Restarting the process forgets
// in-flight builds and keeps finished ones, which is the right amnesia for a
// stateless service: a lost in-flight build is re-requested and either rebuilt
// or served from cache.
type Queue struct {
	Builders *ImageBuilders

	// StoreDir holds one directory per request hash: the built images plus
	// result.json. It is served verbatim as /store/.
	StoreDir string

	// Workers bounds concurrent ImageBuilder runs. Each run wants a core and
	// real memory, so this defaults to a small number rather than scaling
	// with the queue.
	Workers int

	mu     sync.Mutex
	active map[string]*job
	sem    chan struct{}
	once   sync.Once
}

type job struct {
	done   chan struct{}
	result *Result
}

func (q *Queue) init() {
	q.once.Do(func() {
		workers := q.Workers
		if workers < 1 {
			workers = 2
		}
		q.active = make(map[string]*job)
		q.sem = make(chan struct{}, workers)
	})
}

// Lookup returns the persisted result for a hash, if one exists.
func (q *Queue) Lookup(hash string) (*Result, bool) {
	raw, err := os.ReadFile(filepath.Join(q.StoreDir, hash, "result.json"))
	if err != nil {
		return nil, false
	}
	var r Result
	if json.Unmarshal(raw, &r) != nil {
		return nil, false
	}
	return &r, true
}

// Submit starts a build for req unless one is cached or already running.
// It returns immediately; callers poll via Status.
func (q *Queue) Submit(req Request) string {
	q.init()
	hash := req.Hash()

	if _, ok := q.Lookup(hash); ok {
		return hash
	}

	q.mu.Lock()
	defer q.mu.Unlock()
	if _, running := q.active[hash]; running {
		return hash
	}

	j := &job{done: make(chan struct{})}
	q.active[hash] = j

	go func() {
		q.sem <- struct{}{}
		defer func() { <-q.sem }()

		// Fresh context: the build belongs to the request hash, not to
		// whichever HTTP client happened to trigger it. A poller that gives
		// up must not cancel the build a later poller is waiting for. The
		// timeout is generous — a first build downloads an ImageBuilder.
		ctx, cancel := context.WithTimeout(context.Background(), 30*time.Minute)
		defer cancel()

		result := q.run(ctx, req, hash)

		q.mu.Lock()
		j.result = result
		delete(q.active, hash)
		q.mu.Unlock()
		close(j.done)
	}()

	return hash
}

// Status reports a hash's current state and, when finished, its result.
func (q *Queue) Status(hash string) (State, *Result) {
	q.init()

	q.mu.Lock()
	_, running := q.active[hash]
	q.mu.Unlock()
	if running {
		return StateBuilding, nil
	}

	if r, ok := q.Lookup(hash); ok {
		if r.Detail == string(StateDone) {
			return StateDone, r
		}
		return StateFailed, r
	}

	return StateFailed, nil
}

func (q *Queue) run(ctx context.Context, req Request, hash string) *Result {
	result := &Result{
		RequestHash: hash,
		BuildAt:     time.Now().UTC().Format(time.RFC3339),
		Packages:    req.Packages,
	}

	ibDir, err := q.Builders.Ensure(ctx, req.Version, req.Target)
	if err != nil {
		return q.fail(result, hash, fmt.Sprintf("imagebuilder unavailable: %v", err))
	}

	outDir := filepath.Join(q.StoreDir, hash)
	if err := os.MkdirAll(outDir, 0o755); err != nil {
		return q.fail(result, hash, err.Error())
	}

	// PROFILE and PACKAGES have passed Validate's token grammar, so they are
	// single-word arguments by construction. BIN_DIR points the output
	// straight into the store slot for this hash.
	cmd := exec.CommandContext(ctx, "make", "image",
		"PROFILE="+req.Profile,
		"PACKAGES="+strings.Join(req.Packages, " "),
		"BIN_DIR="+outDir,
	)
	cmd.Dir = ibDir

	out, err := cmd.CombinedOutput()
	if err != nil {
		result.Stderr = truncate(out)
		return q.fail(result, hash, fmt.Sprintf("make image: %v", err))
	}

	images, err := collectImages(outDir)
	if err != nil || len(images) == 0 {
		return q.fail(result, hash, "build succeeded but produced no images")
	}

	result.Detail = string(StateDone)
	result.BinDir = hash
	result.Images = images
	q.persist(hash, result)
	return result
}

func (q *Queue) fail(r *Result, hash, detail string) *Result {
	r.Detail = detail
	q.persist(hash, r)
	return r
}

// persist writes result.json into the store slot. Failures are cached exactly
// like successes: "this profile does not build with this package set" is a
// deterministic fact about the inputs, and the HCL generator (§2.5) will ask
// for it once per profile per release.
func (q *Queue) persist(hash string, r *Result) {
	dir := filepath.Join(q.StoreDir, hash)
	if err := os.MkdirAll(dir, 0o755); err != nil {
		return
	}
	raw, err := json.MarshalIndent(r, "", "  ")
	if err != nil {
		return
	}
	tmp := filepath.Join(dir, ".result.tmp")
	if os.WriteFile(tmp, raw, 0o644) == nil {
		os.Rename(tmp, filepath.Join(dir, "result.json"))
	}
}

// collectImages walks ImageBuilder's output tree and flattens the artefacts
// into the store slot, hashing each.
func collectImages(outDir string) ([]Image, error) {
	var images []Image

	err := filepath.WalkDir(outDir, func(path string, d os.DirEntry, err error) error {
		if err != nil || d.IsDir() {
			return err
		}

		name := d.Name()
		typ := imageType(name)
		if typ == "" {
			return nil
		}

		// ImageBuilder nests output under targets/<target>/; the store
		// serves flat from the hash directory.
		flat := filepath.Join(outDir, name)
		if path != flat {
			if err := os.Rename(path, flat); err != nil {
				return err
			}
		}

		f, err := os.Open(flat)
		if err != nil {
			return err
		}
		h := newSHA256()
		_, err = io.Copy(h, f)
		f.Close()
		if err != nil {
			return err
		}

		images = append(images, Image{Name: name, Type: typ, SHA256: h.HexSum()})
		return nil
	})

	return images, err
}

func imageType(name string) string {
	switch {
	case strings.Contains(name, "-sysupgrade."):
		return "sysupgrade"
	case strings.Contains(name, "-factory."):
		return "factory"
	default:
		return ""
	}
}
