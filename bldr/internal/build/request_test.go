package build

import (
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
)

func TestValidateGrammar(t *testing.T) {
	ok := Request{Version: "24.10.2", Target: "mediatek/filogic", Profile: "glinet_gl-mt6000", Packages: []string{"headwire-base"}}
	if err := ok.Validate(); err != nil {
		t.Fatalf("valid request refused: %v", err)
	}

	bad := []Request{
		{Version: "24.10.2; rm -rf /", Target: "mediatek/filogic", Profile: "p"},
		{Version: "24.10.2", Target: "../../etc", Profile: "p"},
		{Version: "24.10.2", Target: "mediatek/filogic", Profile: "p rofile"},
		// Leading dash is ASU's removal syntax; the stateless API has none.
		{Version: "24.10.2", Target: "mediatek/filogic", Profile: "p", Packages: []string{"-luci"}},
		{Version: "24.10.2", Target: "mediatek/filogic", Profile: "p", Packages: []string{"$(reboot)"}},
	}
	for _, r := range bad {
		if r.Validate() == nil {
			t.Errorf("accepted %+v", r)
		}
	}
}

func TestHashIgnoresPackageOrder(t *testing.T) {
	a := Request{Version: "24.10.2", Target: "ath79/generic", Profile: "p", Packages: []string{"x", "y"}}
	b := Request{Version: "24.10.2", Target: "ath79/generic", Profile: "p", Packages: []string{"y", "x"}}
	if a.Hash() != b.Hash() {
		t.Error("hash depends on package order")
	}

	c := a
	c.Packages = []string{"xy"} // must not collide with {"x","y"} via concatenation
	if a.Hash() == c.Hash() {
		t.Error("length prefixing failed: {x,y} collides with {xy}")
	}
}

// The stateless contract at the HTTP boundary: a request carrying `defaults`
// is refused, not silently stripped (§3).
func TestSubmitRefusesDefaults(t *testing.T) {
	srv := &Server{Queue: &Queue{StoreDir: t.TempDir()}}

	body := `{"version":"24.10.2","target":"ath79/generic","profile":"p","defaults":"uci set ..."}`
	req := httptest.NewRequest(http.MethodPost, "/api/v1/build", strings.NewReader(body))
	rec := httptest.NewRecorder()
	srv.Handler().ServeHTTP(rec, req)

	if rec.Code != http.StatusUnprocessableEntity {
		t.Fatalf("defaults got status %d, want 422", rec.Code)
	}
	var res Result
	if err := json.Unmarshal(rec.Body.Bytes(), &res); err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(res.Detail, "defaults") {
		t.Errorf("refusal does not name the offending field: %q", res.Detail)
	}
}

func TestStorePathGrammar(t *testing.T) {
	srv := &Server{Queue: &Queue{StoreDir: t.TempDir()}}
	h := srv.Handler()

	for _, path := range []string{
		"/store/abc123/../../etc/passwd",
		"/store/abc123/.result.tmp",
		"/store/notahash!/file.bin",
		"/store/abc123",
	} {
		req := httptest.NewRequest(http.MethodGet, path, nil)
		rec := httptest.NewRecorder()
		h.ServeHTTP(rec, req)
		// Shape violations 404; traversals are path-cleaned into a redirect
		// by Go's mux before this handler runs. The invariant under test is
		// that no such request is ever *served*.
		if rec.Code == http.StatusOK {
			t.Errorf("%s: served (200)", path)
		}
	}
}
