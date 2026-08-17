package build

import (
	"crypto/sha256"
	"encoding/hex"
	"hash"
)

type sha256Hasher struct{ hash.Hash }

func newSHA256() sha256Hasher { return sha256Hasher{sha256.New()} }

func (h sha256Hasher) HexSum() string { return hex.EncodeToString(h.Sum(nil)) }
