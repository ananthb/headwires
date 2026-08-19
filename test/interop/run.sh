#!/bin/sh
#
# C↔Go transport interop (§6.1): build the C dialler, stand up the Go
# gateway, and prove the two Noise implementations agree byte for byte.
#
# Run from the repo root inside the dev shell:
#   nix develop --command sh test/interop/run.sh

set -eu

root=$(cd "$(dirname "$0")/../.." && pwd)
work=$(mktemp -d)
pid=""

cleanup() {
	[ -n "$pid" ] && kill "$pid" 2>/dev/null || true
	rm -rf "$work"
}
trap cleanup EXIT INT TERM

echo "== building C dialler"
cmake -S "$root/feed/headwire-agent/src" -B "$work/build" -Wno-dev >/dev/null
cmake --build "$work/build" >/dev/null

echo "== building Go gateway"
(cd "$root/head" && go build -o "$work/interop" ./cmd/interop)

echo "== starting gateway"
"$work/interop" -env-out "$work/env" &
pid=$!

i=0
while [ ! -s "$work/env" ]; do
	i=$((i + 1))
	[ "$i" -gt 50 ] && { echo "gateway never wrote env" >&2; exit 1; }
	sleep 0.1
done

echo "== dialling"
(
	set -a
	# The env file is generated at runtime by the interop server.
	# shellcheck disable=SC1091
	. "$work/env"
	set +a
	exec "$work/build/hwnoise-test-dial"
)

echo "== INTEROP OK"
