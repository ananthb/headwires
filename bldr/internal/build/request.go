// Package build is the BLDR's build engine (design §3).
//
// A BLDR is stateless: an image is a pure function of
// (release, target, profile, package_set), the request hash is derived from
// exactly those fields, and everything on disk is a cache that can be deleted
// at any time. There is deliberately no way to pass site or device data
// through a build — no defaults fragment, no files, no overlay. That absence
// is the design, not a missing feature.
package build

import (
	"crypto/sha256"
	"encoding/hex"
	"fmt"
	"regexp"
	"sort"
	"strings"
)

// Request is the stateless subset of the ASU build API this service accepts.
// Unknown fields in the incoming JSON are rejected rather than ignored, so a
// client sending `defaults` learns immediately that this BLDR will not carry
// it, instead of silently getting a generic image back.
type Request struct {
	Version  string   `json:"version"`
	Target   string   `json:"target"`
	Profile  string   `json:"profile"`
	Packages []string `json:"packages,omitempty"`
}

var (
	// Versions look like "24.10.2" or "23.05-SNAPSHOT". Targets are exactly
	// two path elements. Profiles and package names are single tokens. These
	// are conservative on purpose: every one of these strings ends up in a
	// filesystem path or a make(1) argument, and the grammar is the guard.
	versionRe = regexp.MustCompile(`^[0-9]+\.[0-9]+(\.[0-9]+)?(-rc[0-9]+|-SNAPSHOT)?$`)
	targetRe  = regexp.MustCompile(`^[a-z0-9]+/[a-z0-9_-]+$`)
	tokenRe   = regexp.MustCompile(`^[A-Za-z0-9._-]+$`)
)

// Validate checks the request grammar. It says nothing about whether the
// profile exists — ImageBuilder is the authority on that and reports it as a
// build failure, which is what the HCL generator expects to see (§2.5).
func (r *Request) Validate() error {
	if !versionRe.MatchString(r.Version) {
		return fmt.Errorf("version %q is not a release version", r.Version)
	}
	if !targetRe.MatchString(r.Target) {
		return fmt.Errorf("target %q is not target/subtarget", r.Target)
	}
	if !tokenRe.MatchString(r.Profile) {
		return fmt.Errorf("profile %q is not a profile name", r.Profile)
	}
	for _, p := range r.Packages {
		// A leading dash is ASU's package-removal syntax and a make
		// argument injection in one. The stateless API has no removals:
		// the package set is stated whole.
		if !tokenRe.MatchString(p) || strings.HasPrefix(p, "-") {
			return fmt.Errorf("package %q is not a package name", p)
		}
	}
	return nil
}

// Hash is the request's identity: cache key, poll handle, and store directory.
// Same construction as the HEAD client's local cache key — length-prefixed so
// no field boundary can be forged by a crafted name — though the two never
// need to agree; the client treats this value as opaque.
func (r *Request) Hash() string {
	pkgs := append([]string(nil), r.Packages...)
	sort.Strings(pkgs)

	h := sha256.New()
	for _, s := range []string{r.Version, r.Target, r.Profile} {
		fmt.Fprintf(h, "%d:%s", len(s), s)
	}
	for _, p := range pkgs {
		fmt.Fprintf(h, "%d:%s", len(p), p)
	}
	return hex.EncodeToString(h.Sum(nil))[:32]
}
