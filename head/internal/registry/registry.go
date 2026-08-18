package registry

import (
	"bytes"
	"crypto/ed25519"
	"crypto/rand"
	"database/sql"
	"encoding/hex"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"time"

	_ "modernc.org/sqlite"
)

// Registry holds device identities and issues the signed lists. SQLite like
// the intent store, same append-and-point discipline: approvals and
// revocations append events and re-issue a list at a higher version;
// published lists are never mutated.
type Registry struct {
	db     *sql.DB
	key    ed25519.PrivateKey
	siteID string
	site8  [8]byte
}

// Pending is a device a neighbour reported: seen, handshaken, unknown
// (§5.11). It holds until an operator approves or it is aged out.
type Pending struct {
	WireID       string `json:"wire_id"`
	Fingerprint  string `json:"fingerprint"`
	PubKey       string `json:"pubkey"`
	FirstSeen    string `json:"first_seen"`
	LastSeen     string `json:"last_seen"`
	ReportedBy   string `json:"reported_by"`
	ObservedPort string `json:"observed_port"`
}

// Approved is an enrolled device.
type Approved struct {
	WireID     string `json:"wire_id"`
	PubKey     string `json:"pubkey"`
	ApprovedAt string `json:"approved_at"`
	ApprovedBy string `json:"approved_by"`
}

var ErrNoList = errors.New("no list issued yet")

// Open loads or creates the registry: SQLite at dir/registry.db, Ed25519
// signing key at dir/signing.key. The signing key is cluster-scoped (§7.4);
// with one HEAD it is generated here at first start.
func Open(dir, siteID string) (*Registry, error) {
	if err := os.MkdirAll(dir, 0o700); err != nil {
		return nil, err
	}

	key, err := loadOrCreateKey(filepath.Join(dir, "signing.key"))
	if err != nil {
		return nil, err
	}

	db, err := sql.Open("sqlite", filepath.Join(dir, "registry.db")+"?_pragma=journal_mode(WAL)&_pragma=busy_timeout(5000)&_pragma=synchronous(FULL)")
	if err != nil {
		return nil, err
	}

	const schema = `
CREATE TABLE IF NOT EXISTS pending (
	wire_id       TEXT PRIMARY KEY,
	pubkey        BLOB NOT NULL,
	first_seen    TEXT NOT NULL,
	last_seen     TEXT NOT NULL,
	reported_by   TEXT NOT NULL,
	observed_port TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS approved (
	wire_id     TEXT PRIMARY KEY,
	pubkey      BLOB NOT NULL,
	approved_at TEXT NOT NULL,
	approved_by TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS heads (
	head_id  TEXT PRIMARY KEY,
	pubkey   BLOB NOT NULL,
	endpoint TEXT NOT NULL,
	added_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS lists (
	kind       TEXT NOT NULL,
	version    INTEGER NOT NULL,
	blob       BLOB NOT NULL,
	created_at TEXT NOT NULL,
	PRIMARY KEY (kind, version)
);
CREATE TABLE IF NOT EXISTS events (
	id      INTEGER PRIMARY KEY AUTOINCREMENT,
	at      TEXT NOT NULL,
	kind    TEXT NOT NULL,
	subject TEXT NOT NULL,
	actor   TEXT NOT NULL,
	detail  TEXT NOT NULL
);`
	if _, err := db.Exec(schema); err != nil {
		db.Close()
		return nil, fmt.Errorf("registry schema: %w", err)
	}

	return &Registry{db: db, key: key, siteID: siteID, site8: SiteID8(siteID)}, nil
}

func (r *Registry) Close() error { return r.db.Close() }

// VerifyKey is the public half of the signing key — `head_verify` in the seed
// (§3). Devices verify both signed lists against it.
func (r *Registry) VerifyKey() ed25519.PublicKey {
	return r.key.Public().(ed25519.PublicKey)
}

// ReportPending records a device a neighbour observed and handshook (§5.11
// step 2). Idempotent per key: re-reports refresh last_seen. A wire_id
// already enrolled under a *different* key is rejected outright (§3) — that
// is either a hash collision or an impersonation attempt, and both are loud.
func (r *Registry) ReportPending(pubkey []byte, reportedBy, observedPort string) (*Pending, error) {
	if len(pubkey) != 32 {
		return nil, fmt.Errorf("pubkey is %d bytes, want 32", len(pubkey))
	}

	id := WireID(pubkey)
	idHex := hex.EncodeToString(id[:])
	now := now()

	var existing []byte
	err := r.db.QueryRow(`SELECT pubkey FROM approved WHERE wire_id = ?`, idHex).Scan(&existing)
	if err == nil {
		if !bytes.Equal(existing, pubkey) {
			r.event("collision", idHex, reportedBy, "wire_id collides with an enrolled key")
			return nil, fmt.Errorf("wire_id %s is enrolled under a different key; refusing (§3)", idHex)
		}
		// Already approved; a report is stale news, not an error.
		return nil, nil
	} else if !errors.Is(err, sql.ErrNoRows) {
		return nil, err
	}

	err = r.db.QueryRow(`SELECT pubkey FROM pending WHERE wire_id = ?`, idHex).Scan(&existing)
	switch {
	case err == nil:
		if !bytes.Equal(existing, pubkey) {
			r.event("collision", idHex, reportedBy, "wire_id collides with a pending key")
			return nil, fmt.Errorf("wire_id %s is pending under a different key; refusing (§3)", idHex)
		}
		if _, err := r.db.Exec(
			`UPDATE pending SET last_seen = ?, reported_by = ?, observed_port = ? WHERE wire_id = ?`,
			now, reportedBy, observedPort, idHex,
		); err != nil {
			return nil, err
		}
	case errors.Is(err, sql.ErrNoRows):
		if _, err := r.db.Exec(
			`INSERT INTO pending (wire_id, pubkey, first_seen, last_seen, reported_by, observed_port) VALUES (?, ?, ?, ?, ?, ?)`,
			idHex, pubkey, now, now, reportedBy, observedPort,
		); err != nil {
			return nil, err
		}
		r.event("reported", idHex, reportedBy, "port "+observedPort)
	default:
		return nil, err
	}

	return r.pendingByID(idHex)
}

// Approve enrolls a pending device (§5.11 steps 3-4): the operator has
// matched the fingerprint against the device label. Issues wires.signed at
// the next version and returns it for pushing.
func (r *Registry) Approve(wireID, approvedBy string) (uint64, []byte, error) {
	p, err := r.pendingByID(wireID)
	if err != nil {
		return 0, nil, err
	}
	if p == nil {
		return 0, nil, fmt.Errorf("wire %s is not pending", wireID)
	}
	pubkey, err := hex.DecodeString(p.PubKey)
	if err != nil {
		return 0, nil, err
	}

	tx, err := r.db.Begin()
	if err != nil {
		return 0, nil, err
	}
	defer tx.Rollback()

	if _, err := tx.Exec(`DELETE FROM pending WHERE wire_id = ?`, wireID); err != nil {
		return 0, nil, err
	}
	if _, err := tx.Exec(
		`INSERT INTO approved (wire_id, pubkey, approved_at, approved_by) VALUES (?, ?, ?, ?)`,
		wireID, pubkey, now(), approvedBy,
	); err != nil {
		return 0, nil, err
	}

	version, blob, err := r.issueWires(tx)
	if err != nil {
		return 0, nil, err
	}
	if err := tx.Commit(); err != nil {
		return 0, nil, err
	}

	r.event("approved", wireID, approvedBy, fmt.Sprintf("wires.signed v%d", version))
	return version, blob, nil
}

// Revoke removes an enrolled device and issues the next version (§5.10:
// revocation is deleting a line and bumping the version).
func (r *Registry) Revoke(wireID, revokedBy string) (uint64, []byte, error) {
	tx, err := r.db.Begin()
	if err != nil {
		return 0, nil, err
	}
	defer tx.Rollback()

	res, err := tx.Exec(`DELETE FROM approved WHERE wire_id = ?`, wireID)
	if err != nil {
		return 0, nil, err
	}
	if n, _ := res.RowsAffected(); n == 0 {
		return 0, nil, fmt.Errorf("wire %s is not enrolled", wireID)
	}

	version, blob, err := r.issueWires(tx)
	if err != nil {
		return 0, nil, err
	}
	if err := tx.Commit(); err != nil {
		return 0, nil, err
	}

	r.event("revoked", wireID, revokedBy, fmt.Sprintf("wires.signed v%d", version))
	return version, blob, nil
}

// issueWires serialises the full approved set at the next version and signs
// it, inside the caller's transaction so membership change and issuance are
// one atomic step.
func (r *Registry) issueWires(tx *sql.Tx) (uint64, []byte, error) {
	rows, err := tx.Query(`SELECT wire_id, pubkey FROM approved`)
	if err != nil {
		return 0, nil, err
	}
	defer rows.Close()

	var entries []WireEntry
	for rows.Next() {
		var idHex string
		var pubkey []byte
		if err := rows.Scan(&idHex, &pubkey); err != nil {
			return 0, nil, err
		}
		var e WireEntry
		id, err := hex.DecodeString(idHex)
		if err != nil || len(id) != 6 || len(pubkey) != 32 {
			return 0, nil, fmt.Errorf("corrupt registry row for %q", idHex)
		}
		copy(e.WireID[:], id)
		copy(e.PubKey[:], pubkey)
		entries = append(entries, e)
	}
	if err := rows.Err(); err != nil {
		return 0, nil, err
	}

	var version uint64
	if err := tx.QueryRow(`SELECT COALESCE(MAX(version), 0) + 1 FROM lists WHERE kind = 'wires'`).Scan(&version); err != nil {
		return 0, nil, err
	}

	blob := sign(r.key, serializeWires(r.site8, version, entries))
	if _, err := tx.Exec(
		`INSERT INTO lists (kind, version, blob, created_at) VALUES ('wires', ?, ?, ?)`,
		version, blob, now(),
	); err != nil {
		return 0, nil, err
	}
	return version, blob, nil
}

// WiresSigned returns the current list for pushing and for gossip catch-up.
func (r *Registry) WiresSigned() (uint64, []byte, error) {
	return r.latest("wires")
}

// HeadsSigned returns the current cluster membership list (§7.4).
func (r *Registry) HeadsSigned() (uint64, []byte, error) {
	return r.latest("heads")
}

func (r *Registry) latest(kind string) (uint64, []byte, error) {
	var version uint64
	var blob []byte
	err := r.db.QueryRow(
		`SELECT version, blob FROM lists WHERE kind = ? ORDER BY version DESC LIMIT 1`, kind,
	).Scan(&version, &blob)
	if errors.Is(err, sql.ErrNoRows) {
		return 0, nil, ErrNoList
	}
	return version, blob, err
}

// AddHead enrolls a cluster member and issues heads.signed (§7.4). With one
// HEAD this runs once, for itself, at first start.
func (r *Registry) AddHead(pubkey []byte, endpoint, addedBy string) (uint64, []byte, error) {
	if len(pubkey) != 32 {
		return 0, nil, fmt.Errorf("pubkey is %d bytes, want 32", len(pubkey))
	}
	id := WireID(pubkey) // same derivation, head_id namespace (§7.4)
	idHex := hex.EncodeToString(id[:])

	tx, err := r.db.Begin()
	if err != nil {
		return 0, nil, err
	}
	defer tx.Rollback()

	if _, err := tx.Exec(
		`INSERT INTO heads (head_id, pubkey, endpoint, added_at) VALUES (?, ?, ?, ?)
		 ON CONFLICT (head_id) DO UPDATE SET endpoint = excluded.endpoint`,
		idHex, pubkey, endpoint, now(),
	); err != nil {
		return 0, nil, err
	}

	version, blob, err := r.issueHeads(tx)
	if err != nil {
		return 0, nil, err
	}
	if err := tx.Commit(); err != nil {
		return 0, nil, err
	}

	r.event("head-added", idHex, addedBy, endpoint)
	return version, blob, nil
}

func (r *Registry) issueHeads(tx *sql.Tx) (uint64, []byte, error) {
	rows, err := tx.Query(`SELECT head_id, pubkey, endpoint FROM heads`)
	if err != nil {
		return 0, nil, err
	}
	defer rows.Close()

	var entries []HeadEntry
	for rows.Next() {
		var idHex, endpoint string
		var pubkey []byte
		if err := rows.Scan(&idHex, &pubkey, &endpoint); err != nil {
			return 0, nil, err
		}
		var e HeadEntry
		id, err := hex.DecodeString(idHex)
		if err != nil || len(id) != 6 || len(pubkey) != 32 {
			return 0, nil, fmt.Errorf("corrupt heads row for %q", idHex)
		}
		copy(e.HeadID[:], id)
		copy(e.PubKey[:], pubkey)
		e.Endpoint = endpoint
		entries = append(entries, e)
	}
	if err := rows.Err(); err != nil {
		return 0, nil, err
	}

	var version uint64
	if err := tx.QueryRow(`SELECT COALESCE(MAX(version), 0) + 1 FROM lists WHERE kind = 'heads'`).Scan(&version); err != nil {
		return 0, nil, err
	}

	blob := sign(r.key, serializeHeads(r.site8, version, entries))
	if _, err := tx.Exec(
		`INSERT INTO lists (kind, version, blob, created_at) VALUES ('heads', ?, ?, ?)`,
		version, blob, now(),
	); err != nil {
		return 0, nil, err
	}
	return version, blob, nil
}

// IsApproved reports whether a static public key belongs to an enrolled
// WIRE. This is the gateway's authorisation check (§6.1): the handshake
// proves possession, this proves enrollment, and neither substitutes for the
// other.
func (r *Registry) IsApproved(pubkey []byte) (bool, error) {
	if len(pubkey) != 32 {
		return false, nil
	}
	id := WireID(pubkey)
	var stored []byte
	err := r.db.QueryRow(`SELECT pubkey FROM approved WHERE wire_id = ?`, hex.EncodeToString(id[:])).Scan(&stored)
	if errors.Is(err, sql.ErrNoRows) {
		return false, nil
	}
	if err != nil {
		return false, err
	}
	// The id matched but the key must too — a colliding id with a different
	// key is exactly the §3 case, and it does not get a session.
	return bytes.Equal(stored, pubkey), nil
}

// PendingList is what the approval UI shows (§5.11): fingerprint, when, and
// through which neighbour and port.
func (r *Registry) PendingList() ([]Pending, error) {
	rows, err := r.db.Query(
		`SELECT wire_id, pubkey, first_seen, last_seen, reported_by, observed_port FROM pending ORDER BY first_seen`,
	)
	if err != nil {
		return nil, err
	}
	defer rows.Close()

	var out []Pending
	for rows.Next() {
		p, err := scanPending(rows)
		if err != nil {
			return nil, err
		}
		out = append(out, *p)
	}
	return out, rows.Err()
}

// ApprovedList is the enrolled set.
func (r *Registry) ApprovedList() ([]Approved, error) {
	rows, err := r.db.Query(`SELECT wire_id, pubkey, approved_at, approved_by FROM approved ORDER BY approved_at`)
	if err != nil {
		return nil, err
	}
	defer rows.Close()

	var out []Approved
	for rows.Next() {
		var a Approved
		var pubkey []byte
		if err := rows.Scan(&a.WireID, &pubkey, &a.ApprovedAt, &a.ApprovedBy); err != nil {
			return nil, err
		}
		a.PubKey = hex.EncodeToString(pubkey)
		out = append(out, a)
	}
	return out, rows.Err()
}

type rowScanner interface{ Scan(...any) error }

func scanPending(row rowScanner) (*Pending, error) {
	var p Pending
	var pubkey []byte
	if err := row.Scan(&p.WireID, &pubkey, &p.FirstSeen, &p.LastSeen, &p.ReportedBy, &p.ObservedPort); err != nil {
		return nil, err
	}
	p.PubKey = hex.EncodeToString(pubkey)
	var id [6]byte
	raw, _ := hex.DecodeString(p.WireID)
	copy(id[:], raw)
	p.Fingerprint = Fingerprint(id)
	return &p, nil
}

func (r *Registry) pendingByID(wireID string) (*Pending, error) {
	row := r.db.QueryRow(
		`SELECT wire_id, pubkey, first_seen, last_seen, reported_by, observed_port FROM pending WHERE wire_id = ?`, wireID,
	)
	p, err := scanPending(row)
	if errors.Is(err, sql.ErrNoRows) {
		return nil, nil
	}
	return p, err
}

// event appends to the audit trail. Best-effort by design: an audit write
// failing must not turn an approval into an error after the list is issued.
func (r *Registry) event(kind, subject, actor, detail string) {
	r.db.Exec(
		`INSERT INTO events (at, kind, subject, actor, detail) VALUES (?, ?, ?, ?, ?)`,
		now(), kind, subject, actor, detail,
	)
}

func loadOrCreateKey(path string) (ed25519.PrivateKey, error) {
	seed, err := os.ReadFile(path)
	if err == nil {
		if len(seed) != ed25519.SeedSize {
			return nil, fmt.Errorf("%s is %d bytes, want an ed25519 seed", path, len(seed))
		}
		return ed25519.NewKeyFromSeed(seed), nil
	}
	if !os.IsNotExist(err) {
		return nil, err
	}

	seed = make([]byte, ed25519.SeedSize)
	if _, err := rand.Read(seed); err != nil {
		return nil, err
	}
	// 0600 and written before first use; the private half never leaves this
	// directory. With a cluster this key is established at formation and
	// replicated through Raft (§7.4) — this file is the single-HEAD case.
	if err := os.WriteFile(path, seed, 0o600); err != nil {
		return nil, err
	}
	return ed25519.NewKeyFromSeed(seed), nil
}

func now() string {
	return time.Now().UTC().Format(time.RFC3339)
}
