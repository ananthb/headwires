package intent

import (
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"time"

	_ "modernc.org/sqlite"
)

// Store is the generation-numbered intent store: SQLite in WAL mode (§7),
// append-only. Generations are never updated or deleted; "current" is a
// pointer, and rollback writes a new generation whose content is an old one's.
//
// This shape is deliberate ahead of §7.4: a Raft log entry maps onto "append
// one generation and move the pointer", so clustering slots in under this API
// without changing a caller.
type Store struct {
	db *sql.DB
}

// Generation is one audit-trail entry.
type Generation struct {
	Gen       int64  `json:"gen"`
	CreatedAt string `json:"created_at"`
	Author    string `json:"author"`
	Comment   string `json:"comment"`
}

var ErrNoGenerations = errors.New("intent store is empty")

func Open(path string) (*Store, error) {
	// _pragma via DSN so every connection in the pool gets them. busy_timeout
	// covers the UI and the gateway sharing the store; foreign_keys guards
	// the current-pointer.
	db, err := sql.Open("sqlite", path+"?_pragma=journal_mode(WAL)&_pragma=busy_timeout(5000)&_pragma=foreign_keys(1)&_pragma=synchronous(FULL)")
	if err != nil {
		return nil, err
	}

	const schema = `
CREATE TABLE IF NOT EXISTS generations (
	gen        INTEGER PRIMARY KEY AUTOINCREMENT,
	created_at TEXT NOT NULL,
	author     TEXT NOT NULL,
	comment    TEXT NOT NULL,
	intent     TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS current (
	id  INTEGER PRIMARY KEY CHECK (id = 1),
	gen INTEGER NOT NULL REFERENCES generations(gen)
);`
	if _, err := db.Exec(schema); err != nil {
		db.Close()
		return nil, fmt.Errorf("intent schema: %w", err)
	}

	return &Store{db: db}, nil
}

func (s *Store) Close() error { return s.db.Close() }

// Propose validates an intent and, if it holds together, writes it as the new
// current generation. There is no partial write: a generation either exists
// whole or not at all.
func (s *Store) Propose(it *Intent, author, comment string) (int64, error) {
	if err := it.Validate(); err != nil {
		return 0, err
	}
	if author == "" {
		return 0, fmt.Errorf("author is required — the audit trail is the point of the store")
	}

	raw, err := json.Marshal(it)
	if err != nil {
		return 0, err
	}

	tx, err := s.db.Begin()
	if err != nil {
		return 0, err
	}
	defer tx.Rollback()

	res, err := tx.Exec(
		`INSERT INTO generations (created_at, author, comment, intent) VALUES (?, ?, ?, ?)`,
		time.Now().UTC().Format(time.RFC3339), author, comment, string(raw),
	)
	if err != nil {
		return 0, err
	}
	gen, err := res.LastInsertId()
	if err != nil {
		return 0, err
	}

	if _, err := tx.Exec(
		`INSERT INTO current (id, gen) VALUES (1, ?) ON CONFLICT (id) DO UPDATE SET gen = excluded.gen`, gen,
	); err != nil {
		return 0, err
	}

	return gen, tx.Commit()
}

// Current returns the intent the site is being rendered from.
func (s *Store) Current() (*Intent, int64, error) {
	var gen int64
	err := s.db.QueryRow(`SELECT gen FROM current WHERE id = 1`).Scan(&gen)
	if errors.Is(err, sql.ErrNoRows) {
		return nil, 0, ErrNoGenerations
	}
	if err != nil {
		return nil, 0, err
	}

	it, err := s.Get(gen)
	return it, gen, err
}

// Get returns one generation's intent.
func (s *Store) Get(gen int64) (*Intent, error) {
	var raw string
	err := s.db.QueryRow(`SELECT intent FROM generations WHERE gen = ?`, gen).Scan(&raw)
	if errors.Is(err, sql.ErrNoRows) {
		return nil, fmt.Errorf("generation %d does not exist", gen)
	}
	if err != nil {
		return nil, err
	}

	var it Intent
	if err := json.Unmarshal([]byte(raw), &it); err != nil {
		return nil, fmt.Errorf("generation %d does not parse: %w", gen, err)
	}
	return &it, nil
}

// Rollback makes generation gen's content current — as a new generation, so
// the rollback itself is on the audit trail and can in turn be rolled back
// (§7: "whole-network rollback a single operation").
func (s *Store) Rollback(gen int64, author string) (int64, error) {
	it, err := s.Get(gen)
	if err != nil {
		return 0, err
	}
	return s.Propose(it, author, fmt.Sprintf("rollback to generation %d", gen))
}

// History lists generations newest-first.
func (s *Store) History(limit int) ([]Generation, error) {
	if limit <= 0 {
		limit = 50
	}
	rows, err := s.db.Query(
		`SELECT gen, created_at, author, comment FROM generations ORDER BY gen DESC LIMIT ?`, limit,
	)
	if err != nil {
		return nil, err
	}
	defer rows.Close()

	var out []Generation
	for rows.Next() {
		var g Generation
		if err := rows.Scan(&g.Gen, &g.CreatedAt, &g.Author, &g.Comment); err != nil {
			return nil, err
		}
		out = append(out, g)
	}
	return out, rows.Err()
}
