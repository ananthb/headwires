#!/bin/sh
# End-to-end host integration test for the Phase 2 management loop (§6, §7):
# real head Rust binary, real headwire-agent C daemon, real ubusd, and real
# headwire-safety C daemon (under a scratch HW_PREFIX with mock headwire-apply).
#
# Run from the repo root inside the dev shell:
#   nix develop --command sh test/serve/run.sh
set -eu

repo=$(cd "$(dirname "$0")/../.." && pwd)
P=$(mktemp -d)
cfg=$P/etc/headwire/config
sock=$P/var/run/ubus/ubus.sock
head_state=$P/state
agent_state=$P/agent

ubusd_pid=''
safety_pid=''
head_pid=''
agent_pid=''

cleanup() {
	for p in "$agent_pid" "$head_pid" "$safety_pid" "$ubusd_pid"; do
		[ -n "$p" ] && kill "$p" 2>/dev/null || true
	done
	rm -rf "$P"
}
trap cleanup EXIT INT TERM

fail() {
	echo "FAIL: $*" >&2
	if [ -s "$P/head.log" ]; then
		echo "--- head.log ---" >&2
		cat "$P/head.log" >&2
	fi
	exit 1
}

call_safety() { ubus -s "$sock" call headwire.safety "$@"; }

mkdir -p "$P/etc/headwire" "$P/var/run/ubus" "$P/sbin" "$P/bin" "$agent_state/identity"
ln -s "$(command -v tar)" "$P/bin/tar"
ln -s "$(command -v rm)" "$P/bin/rm"

# Mock headwire-apply records which running target each apply saw.
cat > "$P/sbin/headwire-apply" <<EOF
#!/bin/sh
t=\$(readlink "$cfg/running")
echo "\$t" >> "$P/applied"
EOF
printf '#!/bin/sh\necho reboot >> "%s/rebooted"\n' "$P" > "$P/sbin/reboot"
chmod +x "$P/sbin/headwire-apply" "$P/sbin/reboot"

echo "== building head"
cargo build --manifest-path "$repo/head/Cargo.toml" --bin head >/dev/null
cp "${CARGO_TARGET_DIR:-$repo/head/target}/debug/head" "$P/head"

echo "== building headwire-safety with HW_PREFIX=$P"
cmake -S "$repo/feed/headwire-safety/src" -B "$P/build-safety" -Wno-dev \
	-DCMAKE_C_FLAGS="-DHW_PREFIX=\\\"$P\\\"" >/dev/null
cmake --build "$P/build-safety" >/dev/null

echo "== building headwire-agent"
cmake -S "$repo/feed/headwire-agent/src" -B "$P/build-agent" -Wno-dev >/dev/null
cmake --build "$P/build-agent" --target headwire-agent >/dev/null

echo "== starting ubusd and headwire-safety"
ubusd -s "$sock" >/dev/null 2>&1 &
ubusd_pid=$!
i=0
while [ ! -S "$sock" ]; do
	i=$((i + 1))
	[ "$i" -gt 50 ] && fail "ubusd never came up"
	sleep 0.1
done

"$P/build-safety/headwire-safety" &
safety_pid=$!
i=0
until ubus -s "$sock" list headwire.safety >/dev/null 2>&1; do
	i=$((i + 1))
	[ "$i" -gt 50 ] && fail "headwire-safety never registered"
	sleep 0.1
done

echo "== generating WIRE identity"
# identity_load_or_create runs before seed_load, so pointing at a missing seed
# generates static.key + static.pub and exits immediately.
"$P/build-agent/headwire-agent" -d "$agent_state" -b "$P/missing-seed.json" -B >/dev/null 2>&1 || true
[ -s "$agent_state/identity/static.pub" ] || fail "headwire-agent did not generate static.pub"
wire_pub=$(od -An -tx1 -v "$agent_state/identity/static.pub" | tr -d ' \n')
[ "${#wire_pub}" -eq 64 ] || fail "unexpected wire_pub length (${#wire_pub}): $wire_pub"

port=$((20000 + ($$ % 30000)))

echo "== bootstrapping HEAD state and enrolling WIRE"
"$P/head" bootstrap --state "$head_state" --site test-site \
	--endpoint "127.0.0.1:$port" --mgmt-vlan 99 > "$agent_state/bootstrap.json"

pending_json=$("$P/head" registry add-pending --state "$head_state" --site test-site --pubkey "$wire_pub")
wire_id=$(printf '%s\n' "$pending_json" | jq -r '.wire_id')
[ "${#wire_id}" -eq 12 ] || fail "unexpected wire_id: $wire_id (pending: $pending_json)"

"$P/head" registry approve --state "$head_state" --site test-site --wire "$wire_id" >/dev/null

write_intent() {
	out=$1
	site_name=$2
	ssid_name=$3
	cat > "$out" <<EOF
{
  "site": {
    "site_id": "test-site",
    "name": "$site_name",
    "domain": "test",
    "country": "US",
    "mgmt_vlan": 99
  },
  "vlans": [],
  "zones": [],
  "ssids": [
    {
      "name": "$ssid_name",
      "passphrase": "testpassphrase123",
      "security": "sae"
    }
  ],
  "port_profiles": [],
  "wires": [
    {
      "wire_id": "$wire_id",
      "pubkey": "$wire_pub",
      "name": "wire-1"
    }
  ]
}
EOF
}

start_head() {
	: > "$P/head.log"
	"$P/head" serve --state "$head_state" --site test-site \
		--listen "127.0.0.1:$port" --no-mdns > "$P/head.log" 2>&1 &
	head_pid=$!
	i=0
	until grep -q 'controller listening' "$P/head.log" 2>/dev/null; do
		i=$((i + 1))
		[ "$i" -gt 50 ] && fail "head serve never started listening"
		sleep 0.1
	done
}

wait_converged() {
	want_gen=$1
	want_run="gen/$want_gen"
	i=0
	st=""
	while [ "$i" -lt 150 ]; do
		st=$(call_safety status 2>/dev/null || true)
		if printf '%s\n' "$st" | jq -e --argjson g "$want_gen" --arg r "$want_run" \
			'.generation == $g and .confirm_pending == false and .running == $r' >/dev/null 2>&1; then
			return 0
		fi
		i=$((i + 1))
		sleep 0.1
	done
	fail "did not converge to generation $want_gen (last status: $st)"
}

echo "== proposing generation 1"
write_intent "$P/intent1.json" "Test Site Gen 1" "Headwires-Test-1"
"$P/head" intent propose --state "$head_state" --file "$P/intent1.json" >/dev/null

echo "== starting head serve and headwire-agent"
start_head
"$P/build-agent/headwire-agent" -d "$agent_state" -u "$sock" -B &
agent_pid=$!

echo "== waiting for convergence to generation 1"
wait_converged 1
grep -q '^gen/1$' "$P/applied" || fail "mock headwire-apply was not invoked for gen/1"
[ -s "$cfg/running/config/network" ] || fail "rendered config/network missing at $cfg/running/config/network"
[ ! -e "$P/rebooted" ] || fail "unexpected reboot during gen 1 apply"
echo "== generation 1 converged and applied"

echo "== proposing generation 2 and restarting head serve"
write_intent "$P/intent2.json" "Test Site Gen 2" "Headwires-Test-2"
"$P/head" intent propose --state "$head_state" --file "$P/intent2.json" >/dev/null

kill "$head_pid" 2>/dev/null || true
wait "$head_pid" 2>/dev/null || true
head_pid=''
start_head

echo "== waiting for convergence to generation 2"
wait_converged 2
grep -q '^gen/2$' "$P/applied" || fail "mock headwire-apply was not invoked for gen/2"
[ -s "$cfg/running/config/network" ] || fail "rendered config/network missing at $cfg/running/config/network"
[ ! -e "$P/rebooted" ] || fail "unexpected reboot during gen 2 apply"
echo "== generation 2 converged and applied"

echo "== SERVE E2E OK"
