// Package asu is the HEAD's client for an Attended Sysupgrade server
// (design §3).
//
// The builder is upstream ASU, not something of ours: the hosted instance by
// default, a self-hosted one for air-gapped sites or if our load would tax
// upstream. This client sends only the stateless subset of the build API —
// release, target, profile, package set — so images are a pure function of
// the request and cache identically everywhere. Device state never enters a
// build (§3).
package asu

import (
	"bytes"
	"context"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"strings"
	"time"
)

// BuildRequest is the subset of ASU's POST /api/v1/build body this uses. The
// field names are from the server's published OpenAPI schema.
//
// Note what is absent: ASU accepts a `defaults` fragment, and this deliberately
// does not carry one. §3 makes images stateless — a pure function of release,
// target, profile and package set — so that every operator asking for the same
// profile gets the same bytes and the cache key is the request. Site and device
// state reaches a WIRE as a seed, and both of its private keys are generated on
// the device and never travel.
//
// The field is left out rather than left empty on purpose. An unused struct
// field is an invitation; a missing one makes "just pass the connector through
// to the builder" a compile error instead of a code review.
type BuildRequest struct {
	Version  string   `json:"version"`
	Target   string   `json:"target"`
	Profile  string   `json:"profile"`
	Packages []string `json:"packages,omitempty"`
}

// Image is one artefact of a completed build.
type Image struct {
	Name   string `json:"name"`
	Type   string `json:"type"`
	SHA256 string `json:"sha256"`
}

// BuildResult is a completed build.
//
// ASU's OpenAPI schema types this response as an untyped object, so these field
// names come from the server implementation rather than from the spec. Parsing
// is deliberately tolerant: a missing field yields a zero value and a clear
// error at the point of use, rather than failing the whole decode.
type BuildResult struct {
	RequestHash string  `json:"request_hash"`
	BinDir      string  `json:"bin_dir"`
	Detail      string  `json:"detail"`
	Images      []Image `json:"images"`
	Stderr      string  `json:"stderr"`
}

// Sysupgrade returns the flashable sysupgrade artefact, which is the only one
// the HEAD ever serves. Factory images are for the initial flash a human does.
func (r *BuildResult) Sysupgrade() (Image, bool) {
	for _, img := range r.Images {
		if img.Type == "sysupgrade" {
			return img, true
		}
	}
	return Image{}, false
}

type Client struct {
	BaseURL string
	HTTP    *http.Client

	// PollInterval is how often a queued build is checked. ASU returns 202
	// while building and 200 when done; there is no push notification.
	PollInterval time.Duration
}

func New(baseURL string) *Client {
	return &Client{
		BaseURL:      baseURL,
		HTTP:         &http.Client{Timeout: 60 * time.Second},
		PollInterval: 5 * time.Second,
	}
}

// Build submits a request and blocks until the server reports a result.
//
// A build failure is returned as a *BuildError rather than a transport error:
// §2.5 needs the distinction, because "this profile does not build" is a fact
// to publish about a device, while "the ASU server is unreachable" is not.
func (c *Client) Build(ctx context.Context, req BuildRequest) (*BuildResult, error) {
	body, err := json.Marshal(req)
	if err != nil {
		return nil, fmt.Errorf("marshal build request: %w", err)
	}

	post, err := http.NewRequestWithContext(ctx, http.MethodPost,
		c.BaseURL+"/api/v1/build", bytes.NewReader(body))
	if err != nil {
		return nil, err
	}
	post.Header.Set("Content-Type", "application/json")

	res, err := c.do(post)
	if err != nil {
		return nil, err
	}

	// 200 means it was already built and cached server-side; the result is
	// in this response and there is nothing to poll for.
	if res.status == http.StatusOK {
		return decodeResult(res)
	}

	if res.result.RequestHash == "" {
		return nil, fmt.Errorf("asu accepted the build but returned no request_hash (status %d)", res.status)
	}

	return c.poll(ctx, res.result.RequestHash)
}

func (c *Client) poll(ctx context.Context, hash string) (*BuildResult, error) {
	tick := time.NewTicker(c.PollInterval)
	defer tick.Stop()

	for {
		select {
		case <-ctx.Done():
			return nil, ctx.Err()
		case <-tick.C:
		}

		get, err := http.NewRequestWithContext(ctx, http.MethodGet,
			c.BaseURL+"/api/v1/build/"+url.PathEscape(hash), nil)
		if err != nil {
			return nil, err
		}

		res, err := c.do(get)
		if err != nil {
			return nil, err
		}

		if res.status == http.StatusOK {
			return decodeResult(res)
		}
	}
}

type response struct {
	status int
	body   []byte
	result BuildResult
}

func (c *Client) do(req *http.Request) (*response, error) {
	hres, err := c.HTTP.Do(req)
	if err != nil {
		return nil, fmt.Errorf("%s %s: %w", req.Method, req.URL.Path, err)
	}
	defer hres.Body.Close()

	body, err := io.ReadAll(io.LimitReader(hres.Body, 8<<20))
	if err != nil {
		return nil, fmt.Errorf("read %s: %w", req.URL.Path, err)
	}

	res := &response{status: hres.StatusCode, body: body}

	// A decode failure is not fatal here. 202 and 5xx bodies vary, and the
	// caller decides what an unparseable body means at each status.
	_ = json.Unmarshal(body, &res.result)

	switch {
	case hres.StatusCode == http.StatusOK, hres.StatusCode == http.StatusAccepted:
		return res, nil
	case hres.StatusCode >= 500:
		return nil, fmt.Errorf("asu server error %d on %s: %s", hres.StatusCode, req.URL.Path, truncate(body))
	default:
		return nil, &BuildError{Status: hres.StatusCode, Detail: res.result.Detail, Body: truncate(body)}
	}
}

func decodeResult(res *response) (*BuildResult, error) {
	out := res.result
	if len(out.Images) == 0 {
		return nil, &BuildError{
			Status: res.status,
			Detail: "build reported complete with no images",
			Body:   truncate(res.body),
		}
	}
	return &out, nil
}

// Download writes an image from a completed build. Images are served from
// /store/<bin_dir>/<name>.
func (c *Client) Download(ctx context.Context, res *BuildResult, img Image, w io.Writer) error {
	if res.BinDir == "" {
		return fmt.Errorf("build result has no bin_dir, cannot locate %s", img.Name)
	}

	u := c.BaseURL + "/store/" + url.PathEscape(res.BinDir) + "/" + url.PathEscape(img.Name)

	req, err := http.NewRequestWithContext(ctx, http.MethodGet, u, nil)
	if err != nil {
		return err
	}

	hres, err := c.HTTP.Do(req)
	if err != nil {
		return fmt.Errorf("download %s: %w", img.Name, err)
	}
	defer hres.Body.Close()

	if hres.StatusCode != http.StatusOK {
		return fmt.Errorf("download %s: status %d", img.Name, hres.StatusCode)
	}

	// The HEAD serves this file to WIREs as a sysupgrade, so bytes that do
	// not match the build result are an error, not a warning. Returned
	// before EOF reaches w, so a cache writer never commits them.
	h := sha256.New()
	if _, err := io.Copy(io.MultiWriter(w, h), hres.Body); err != nil {
		return err
	}
	if got := hex.EncodeToString(h.Sum(nil)); !strings.EqualFold(got, img.SHA256) {
		return fmt.Errorf("download %s: sha256 %s, build result says %q", img.Name, got, img.SHA256)
	}
	return nil
}

// BuildError is a build the server refused or failed, as opposed to a server
// that could not be reached. §2.5 publishes the former and retries the latter.
type BuildError struct {
	Status int
	Detail string
	Body   string
}

func (e *BuildError) Error() string {
	if e.Detail != "" {
		return fmt.Sprintf("build failed (status %d): %s", e.Status, e.Detail)
	}
	return fmt.Sprintf("build failed (status %d): %s", e.Status, e.Body)
}

func truncate(b []byte) string {
	const max = 512
	if len(b) > max {
		return string(b[:max]) + "..."
	}
	return string(b)
}
