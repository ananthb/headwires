package build

import (
	"bufio"
	"context"
	"fmt"
	"io"
	"net/http"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
)

// ImageBuilders fetches, verifies and unpacks upstream OpenWrt ImageBuilder
// tarballs, one per (version, target). They are the only thing the BLDR
// downloads, and they are verified against the release's published SHA256
// manifest before a byte of them is executed.
type ImageBuilders struct {
	// Dir is where unpacked ImageBuilders live: <dir>/<version>/<target>/.
	Dir string

	// Mirror is the release tree root, default downloads.openwrt.org. A
	// self-hosted BLDR on an isolated network points this at its own mirror;
	// that is the entire air-gap story, there is no second mechanism.
	Mirror string

	HTTP *http.Client
}

func (ib *ImageBuilders) mirror() string {
	if ib.Mirror != "" {
		return strings.TrimSuffix(ib.Mirror, "/")
	}
	return "https://downloads.openwrt.org"
}

// Ensure returns the directory of an unpacked, verified ImageBuilder for the
// given version and target, downloading it if this is the first request for
// the pair. Concurrent callers are expected to be serialised by the queue.
func (ib *ImageBuilders) Ensure(ctx context.Context, version, target string) (string, error) {
	dest := filepath.Join(ib.Dir, version, filepath.FromSlash(target))

	if _, err := os.Stat(filepath.Join(dest, "Makefile")); err == nil {
		return dest, nil
	}

	baseURL := fmt.Sprintf("%s/releases/%s/targets/%s", ib.mirror(), version, target)

	sums, err := ib.fetchSums(ctx, baseURL)
	if err != nil {
		return "", fmt.Errorf("fetch sha256sums for %s/%s: %w", version, target, err)
	}

	// The tarball name embeds version and target; the compressor changed
	// across releases (xz, then zst), so take whichever the manifest lists.
	name, sum := findImageBuilder(sums)
	if name == "" {
		return "", fmt.Errorf("no imagebuilder in sha256sums for %s/%s", version, target)
	}

	tmp, err := os.MkdirTemp(ib.Dir, ".fetch-*")
	if err != nil {
		return "", err
	}
	defer os.RemoveAll(tmp)

	archive := filepath.Join(tmp, name)
	if err := ib.download(ctx, baseURL+"/"+name, archive, sum); err != nil {
		return "", err
	}

	// --strip-components: the tarball has a single versioned top directory,
	// and the layout on disk is keyed by (version, target) already.
	unpack := filepath.Join(tmp, "unpacked")
	if err := os.MkdirAll(unpack, 0o755); err != nil {
		return "", err
	}
	cmd := exec.CommandContext(ctx, "tar", "-xf", archive, "-C", unpack, "--strip-components=1")
	if out, err := cmd.CombinedOutput(); err != nil {
		return "", fmt.Errorf("unpack %s: %v: %s", name, err, truncate(out))
	}

	if err := os.MkdirAll(filepath.Dir(dest), 0o755); err != nil {
		return "", err
	}
	if err := os.Rename(unpack, dest); err != nil {
		return "", err
	}

	return dest, nil
}

func (ib *ImageBuilders) fetchSums(ctx context.Context, baseURL string) (map[string]string, error) {
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, baseURL+"/sha256sums", nil)
	if err != nil {
		return nil, err
	}

	res, err := ib.HTTP.Do(req)
	if err != nil {
		return nil, err
	}
	defer res.Body.Close()

	if res.StatusCode != http.StatusOK {
		return nil, fmt.Errorf("status %d", res.StatusCode)
	}

	sums := make(map[string]string)
	sc := bufio.NewScanner(res.Body)
	for sc.Scan() {
		// Lines are `<hex> *<name>`.
		hex, name, ok := strings.Cut(sc.Text(), " *")
		if ok {
			sums[name] = hex
		}
	}
	return sums, sc.Err()
}

func findImageBuilder(sums map[string]string) (name, sum string) {
	for n, s := range sums {
		if strings.Contains(n, "-imagebuilder-") {
			return n, s
		}
	}
	return "", ""
}

func (ib *ImageBuilders) download(ctx context.Context, url, dest, wantSum string) error {
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, url, nil)
	if err != nil {
		return err
	}

	res, err := ib.HTTP.Do(req)
	if err != nil {
		return err
	}
	defer res.Body.Close()

	if res.StatusCode != http.StatusOK {
		return fmt.Errorf("download %s: status %d", url, res.StatusCode)
	}

	f, err := os.Create(dest)
	if err != nil {
		return err
	}

	sum, err := copyHashing(f, res.Body)
	if cerr := f.Close(); err == nil {
		err = cerr
	}
	if err != nil {
		return err
	}

	// Verify before anything executes out of it. The manifest travelled over
	// the same TLS session, so this is integrity against a corrupted or
	// truncated transfer and a pinned record of what was built from — not a
	// second trust root. A mirror an operator does not trust is not made
	// trustworthy by hashes the same mirror serves.
	if sum != wantSum {
		os.Remove(dest)
		return fmt.Errorf("%s: sha256 %s, manifest says %s", filepath.Base(dest), sum, wantSum)
	}

	return nil
}

func copyHashing(dst io.Writer, src io.Reader) (string, error) {
	h := newSHA256()
	if _, err := io.Copy(io.MultiWriter(dst, h), src); err != nil {
		return "", err
	}
	return h.HexSum(), nil
}

func truncate(b []byte) string {
	const max = 1024
	if len(b) > max {
		return string(b[len(b)-max:])
	}
	return string(b)
}
