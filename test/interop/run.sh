#!/bin/sh
#
# Transport interop (§6.1, §6.2): build headwire (--agent-only) and test
# helpers, stand up the Rust gateway, and prove handshake, pinning, relay,
# and ubus-over-fabric end to end.
#
# Run from the repo root inside the dev shell:
#   nix develop --command sh test/interop/run.sh

set -eu

root=$(cd "$(dirname "$0")/../.." && pwd)
work=$(mktemp -d)
pid=""

ubusd_pid=""
provider_pid=""
agent_pid=""

cleanup() {
	for p in "$pid" "$ubusd_pid" "$provider_pid" "$agent_pid"; do
		[ -n "$p" ] && kill "$p" 2>/dev/null || true
	done
	rm -rf "$work"
}
trap cleanup EXIT INT TERM

target_dir=${CARGO_TARGET_DIR:-$root/target}

echo "== building headwire and test helpers"
cargo build --manifest-path "$root/Cargo.toml" -p headwire >/dev/null
mkdir -p "$work/build"
cp "$target_dir/debug/hwnoise-test-dial" \
	"$target_dir/debug/headwire" \
	"$target_dir/debug/hwtest-provider" \
	"$work/build/"

echo "== building Rust gateway"
cargo build --manifest-path "$root/Cargo.toml" -p head --bin interop >/dev/null
cp "$target_dir/debug/interop" "$work/interop"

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

# Phase 2: the full agent loop against a second gateway — identity load,
# seed parse, dial-all, pin check, and the ubus byte relay end to end. The
# gateway probes through the relay and writes RELAY_OK when the probe comes
# back through the mock ubusd.
echo "== headwire agent relay"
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

"$work/build/headwire" --agent-only -d "$state" -u "$work/ubus.sock" -B &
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

# Phase 3: the §6.2 proof in full. A real ubusd, a real ubus object, and
# the Rust ubus client calling it through the Noise session and the agent's
# relay — the exact path a config apply and the §6.4 confirm take.
echo "== ubus over the fabric"
kill "$pid" 2>/dev/null || true
wait "$pid" 2>/dev/null || true

ubusd -s "$work/ubusd.sock" >/dev/null 2>&1 &
ubusd_pid=$!
i=0
while [ ! -S "$work/ubusd.sock" ]; do
	i=$((i + 1))
	[ "$i" -gt 50 ] && { echo "ubusd never came up" >&2; exit 1; }
	sleep 0.1
done

"$work/build/hwtest-provider" "$work/ubusd.sock" > "$work/provider.log" 2>&1 &
provider_pid=$!
sleep 0.3

echo "== ubus client direct (unix socket)"
"$work/interop" -ubus-direct "$work/ubusd.sock"

state2="$work/state2"
mkdir -p "$state2/identity"

"$work/interop" -env-out "$work/env3" \
	-write-key "$state2/identity/static.key" \
	-ubus-call hwtest \
	-status-out "$work/status3" &
pid=$!

i=0
while [ ! -s "$work/env3" ]; do
	i=$((i + 1))
	[ "$i" -gt 50 ] && { echo "gateway never wrote env3" >&2; exit 1; }
	sleep 0.1
done

# shellcheck disable=SC1091
. "$work/env3"

cat > "$state2/bootstrap.json" <<EOF
{
  "site_id": "$HW_SITE",
  "head_endpoints": ["$HW_HOST:$HW_PORT"],
  "head_statics": ["$HW_HEAD_PUB"],
  "head_verify": "$HW_HEAD_VERIFY",
  "mgmt_vlan": 99
}
EOF

"$work/build/headwire" --agent-only -d "$state2" -u "$work/ubusd.sock" -B &
agent_pid=$!

i=0
while [ ! -s "$work/status3" ]; do
	i=$((i + 1))
	[ "$i" -gt 100 ] && { echo "ubus call over the fabric never completed" >&2; kill "$agent_pid" "$ubusd_pid" "$provider_pid" 2>/dev/null; exit 1; }
	sleep 0.1
done
kill "$agent_pid" "$ubusd_pid" "$provider_pid" 2>/dev/null || true
grep -q UBUS_OK "$work/status3"
echo "== ubus: $(cat "$work/status3")"

echo "== INTEROP OK"
