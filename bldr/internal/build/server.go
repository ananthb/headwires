package build

import (
	"encoding/json"
	"net/http"
	"strings"
)

// Server is the BLDR's HTTP surface: the ASU build API's stateless subset.
//
//	POST /api/v1/build          submit; 200 cached, 202 building, 4xx refused
//	GET  /api/v1/build/{hash}   poll; 202 building, 200 done, 500 failed
//	GET  /store/{hash}/{file}   fetch built artefacts
type Server struct {
	Queue *Queue
}

func (s *Server) Handler() http.Handler {
	mux := http.NewServeMux()
	mux.HandleFunc("POST /api/v1/build", s.submit)
	mux.HandleFunc("GET /api/v1/build/{hash}", s.poll)
	mux.Handle("GET /store/", http.StripPrefix("/store/", s.store()))
	return mux
}

func (s *Server) submit(w http.ResponseWriter, r *http.Request) {
	var req Request

	dec := json.NewDecoder(http.MaxBytesReader(w, r.Body, 1<<16))
	// A request carrying `defaults` or any other field outside the stateless
	// subset is refused loudly (§3). Ignoring it would return a generic image
	// to a client that believes it asked for a customised one.
	dec.DisallowUnknownFields()
	if err := dec.Decode(&req); err != nil {
		s.refuse(w, "request is not the stateless build API: "+err.Error())
		return
	}

	if err := req.Validate(); err != nil {
		s.refuse(w, err.Error())
		return
	}

	hash := s.Queue.Submit(req)
	state, result := s.Queue.Status(hash)

	switch state {
	case StateDone:
		writeJSON(w, http.StatusOK, result)
	case StateFailed:
		writeJSON(w, http.StatusInternalServerError, result)
	default:
		writeJSON(w, http.StatusAccepted, &Result{RequestHash: hash, Detail: string(StateBuilding)})
	}
}

func (s *Server) poll(w http.ResponseWriter, r *http.Request) {
	hash := r.PathValue("hash")

	state, result := s.Queue.Status(hash)
	switch state {
	case StateDone:
		writeJSON(w, http.StatusOK, result)
	case StateBuilding:
		writeJSON(w, http.StatusAccepted, &Result{RequestHash: hash, Detail: string(StateBuilding)})
	default:
		if result == nil {
			writeJSON(w, http.StatusNotFound, &Result{RequestHash: hash, Detail: "unknown request hash"})
			return
		}
		writeJSON(w, http.StatusInternalServerError, result)
	}
}

// store serves built artefacts. FileServer handles range requests and
// conditional gets; the path grammar keeps it inside the store root.
func (s *Server) store() http.Handler {
	fs := http.FileServer(http.Dir(s.Queue.StoreDir))
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		// Only <hash>/<file> shapes, no dotfiles, no traversal. result.json
		// is reachable, which is fine — it is the API response verbatim.
		parts := strings.Split(r.URL.Path, "/")
		if len(parts) != 2 || strings.HasPrefix(parts[1], ".") ||
			!isHex(parts[0]) {
			http.NotFound(w, r)
			return
		}
		fs.ServeHTTP(w, r)
	})
}

func (s *Server) refuse(w http.ResponseWriter, detail string) {
	writeJSON(w, http.StatusUnprocessableEntity, &Result{Detail: detail})
}

func writeJSON(w http.ResponseWriter, status int, v any) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(status)
	json.NewEncoder(w).Encode(v)
}

func isHex(s string) bool {
	if s == "" {
		return false
	}
	for _, c := range s {
		if (c < '0' || c > '9') && (c < 'a' || c > 'f') {
			return false
		}
	}
	return true
}
