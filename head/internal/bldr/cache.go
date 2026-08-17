package bldr

import (
	"context"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"sort"
	"strings"
)

// CacheKey identifies a built image.
//
// The key is the whole request, because §3 makes the image a pure function of
// it. Nothing site- or device-specific is in scope, so a key computed here
// matches one computed by an unrelated operator on the other side of the world
// asking for the same profile and release — which is the entire argument for a
// shared builder.
//
// An earlier revision added a defaults_hash term to keep per-WIRE images from
// colliding. Per-WIRE images no longer exist; see the reversal in §3.
//
// The target is included because a profile name alone is ambiguous: profile
// names are only unique within a target.
func CacheKey(req BuildRequest) string {
	pkgs := append([]string(nil), req.Packages...)
	sort.Strings(pkgs)

	h := sha256.New()
	// Length-prefixed rather than delimiter-joined, so a package name
	// containing the delimiter cannot collide with a different package set.
	for _, s := range []string{req.Version, req.Target, req.Profile} {
		fmt.Fprintf(h, "%d:%s", len(s), s)
	}
	for _, p := range pkgs {
		fmt.Fprintf(h, "%d:%s", len(p), p)
	}

	return hex.EncodeToString(h.Sum(nil))
}

// PackageSetHash is §3's package_set_hash on its own, for reporting and for
// the HCL, where the question is which package set a profile was tried with.
func PackageSetHash(packages []string) string {
	pkgs := append([]string(nil), packages...)
	sort.Strings(pkgs)

	h := sha256.New()
	for _, p := range pkgs {
		fmt.Fprintf(h, "%d:%s", len(p), p)
	}

	return hex.EncodeToString(h.Sum(nil))[:16]
}

// Cache stores built images on disk, keyed by CacheKey.
type Cache struct {
	Dir string
}

type entry struct {
	Key     string       `json:"key"`
	Request BuildRequest `json:"request"`
	Result  BuildResult  `json:"result"`
	Image   Image        `json:"image"`
	File    string       `json:"file"`
}

func NewCache(dir string) *Cache { return &Cache{Dir: dir} }

func (c *Cache) path(key string, suffix string) string {
	return filepath.Join(c.Dir, key+suffix)
}

// Lookup returns the cached image path for a request, if present.
func (c *Cache) Lookup(req BuildRequest) (string, bool) {
	key := CacheKey(req)

	raw, err := os.ReadFile(c.path(key, ".json"))
	if err != nil {
		return "", false
	}

	var e entry
	if json.Unmarshal(raw, &e) != nil {
		return "", false
	}

	if _, err := os.Stat(e.File); err != nil {
		// Metadata without the image it describes. Treat as a miss and let
		// it be rebuilt rather than handing back a path that does not open.
		return "", false
	}

	return e.File, true
}

// Store writes an image and its metadata under the request's key. The image is
// written to a temporary file and renamed, so a concurrent Lookup never sees a
// partial image behind valid-looking metadata.
func (c *Cache) Store(req BuildRequest, res *BuildResult, img Image, r io.Reader) (string, error) {
	if err := os.MkdirAll(c.Dir, 0o700); err != nil {
		return "", fmt.Errorf("create cache dir: %w", err)
	}

	key := CacheKey(req)
	final := c.path(key, "-"+sanitize(img.Name))

	tmp, err := os.CreateTemp(c.Dir, ".partial-*")
	if err != nil {
		return "", err
	}
	defer os.Remove(tmp.Name())

	if _, err := io.Copy(tmp, r); err != nil {
		tmp.Close()
		return "", fmt.Errorf("write cached image: %w", err)
	}
	if err := tmp.Close(); err != nil {
		return "", err
	}
	if err := os.Rename(tmp.Name(), final); err != nil {
		return "", err
	}

	meta, err := json.MarshalIndent(entry{
		Key: key, Request: req, Result: *res, Image: img, File: final,
	}, "", "  ")
	if err != nil {
		return "", err
	}

	// Metadata last: it is what Lookup keys on, so writing it after the
	// image means a crash between the two is a miss, not a corrupt hit.
	if err := os.WriteFile(c.path(key, ".json"), meta, 0o600); err != nil {
		return "", err
	}

	return final, nil
}

// BuildCached returns a path to the sysupgrade image for req, building it only
// on a cache miss.
func (c *Client) BuildCached(ctx context.Context, cache *Cache, req BuildRequest) (string, error) {
	if path, ok := cache.Lookup(req); ok {
		return path, nil
	}

	res, err := c.Build(ctx, req)
	if err != nil {
		return "", err
	}

	img, ok := res.Sysupgrade()
	if !ok {
		return "", fmt.Errorf("%s/%s built but produced no sysupgrade image", req.Target, req.Profile)
	}

	pr, pw := io.Pipe()
	go func() {
		pw.CloseWithError(c.Download(ctx, res, img, pw))
	}()
	defer pr.Close()

	return cache.Store(req, res, img, pr)
}

func sanitize(name string) string {
	return strings.Map(func(r rune) rune {
		switch {
		case r >= 'a' && r <= 'z', r >= 'A' && r <= 'Z', r >= '0' && r <= '9':
			return r
		case r == '.', r == '-', r == '_':
			return r
		default:
			return '_'
		}
	}, name)
}
