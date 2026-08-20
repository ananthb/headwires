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

echo "== dialling (hwnoise core)"
(
	set -a
	# The env file is generated at runtime by the interop server.
	# shellcheck disable=SC1091
	. "$work/env"
	set +a
	exec "$work/build/hwnoise-test-dial"
)

# Phase 2: the full agent daemon against a second gateway — identity load,
# seed parse, dial-all, pin check, and the ubus byte relay end to end. The
# gateway probes through the relay and writes RELAY_OK when the probe comes
# back through the mock ubusd.
echo "== agent daemon relay"
kill "$pid" 2>/dev/null || true
wait "$pid" 2>/dev/null || true

state="$work/state"
mkdir -p "$state/identity"

"$work/interop" -env-out "$work/env2" \
	-write-key "$state/identity/static.key" \
	-ubus-sock "$work/ubus.sock" \
	-status-out "$work/status" &
pid=$!

i=0
while [ ! -s "$work/env2" ]; do
	i=$((i + 1))
	[ "$i" -gt 50 ] && { echo "gateway never wrote env2" >&2; exit 1; }
	sleep 0.1
done

# shellcheck disable=SC1091
. "$work/env2"

cat > "$state/bootstrap.json" <<EOF
{
  "site_id": "$HW_SITE",
  "head_endpoints": ["$HW_HOST:$HW_PORT"],
  "head_statics": ["$HW_HEAD_PUB"],
  "head_verify": "$HW_HEAD_VERIFY",
  "mgmt_vlan": 99
}
EOF

"$work/build/headwire-agent" -d "$state" -u "$work/ubus.sock" -B &
agent_pid=$!

i=0
while [ ! -s "$work/status" ]; do
	i=$((i + 1))
	[ "$i" -gt 100 ] && { echo "relay probe never returned" >&2; kill "$agent_pid"; exit 1; }
	sleep 0.1
done
kill "$agent_pid" 2>/dev/null || true
grep -q RELAY_OK "$work/status"
echo "== relay: $(cat "$work/status")"

echo "== INTEROP OK"
