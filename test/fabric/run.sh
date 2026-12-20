#!/bin/sh
# End-to-end host integration test for the Phase 3 wired fabric (§2.2, §5.1–§5.3,
# §5.9–§5.11): real head, unified headwire, two headwire-fabric daemons on a
# simulated L2 bus (--sim-bus), and two real ubusd instances.
#
# Run from the repo root inside the dev shell:
#   nix develop --command sh test/fabric/run.sh
set -eu

repo=$(cd "$(dirname "$0")/../.." && pwd)
P=$(mktemp -d)
head_state=$P/head-state
sim_dir=$P/sim
w1_dir=$P/wire1
w2_dir=$P/wire2
sock1=$w1_dir/var/run/ubus/ubus.sock
sock2=$w2_dir/var/run/ubus/ubus.sock

ubusd1_pid=''
ubusd2_pid=''
head_pid=''
w1_fabric_pid=''
w1_agent_pid=''
w2_fabric_pid=''

cleanup() {
	for p in "$w1_agent_pid" "$w1_fabric_pid" "$w2_fabric_pid" "$head_pid" "$ubusd1_pid" "$ubusd2_pid"; do
		[ -n "$p" ] && kill "$p" 2>/dev/null || true
	done
	rm -rf "$P"
}
trap cleanup EXIT INT TERM

fail() {
	echo "FAIL: $*" >&2
	for f in head.log wire1-agent.log wire1-fabric.log wire2-fabric.log; do
		if [ -s "$P/$f" ]; then
			echo "--- $f ---" >&2
			cat "$P/$f" >&2
		fi
	done
	exit 1
}

line_count() {
	if [ -f "$1" ]; then
		wc -l < "$1" | tr -d ' '
	else
		echo 0
	fi
}

write_links() {
	cat > "$sim_dir/links.json.tmp"
	mv "$sim_dir/links.json.tmp" "$sim_dir/links.json"
}

write_headwire_uci() {
	out=$1
	adoption=$2
	cat > "$out" <<EOF
config headwire 'main'
	option site_id 'test-site'
	option mgmt_vlan '99'
	option adoption '$adoption'
	list vlan '10'
	list vlan '20'

config port
	option name 'lan2'
	option profile 'iot'

config profile 'iot'
	option pvid '20'
EOF
}

setup_wire_root() {
	d=$1
	mkdir -p "$d/etc/headwire/identity" "$d/etc/config" "$d/proc" \
		"$d/var/run/ubus" "$d/var/run/headwire" "$d/sbin" "$d/bin"
	ln -s "$(command -v tar)" "$d/bin/tar"
	ln -s "$(command -v rm)" "$d/bin/rm"

	# 256 MiB RAM -> gateway_eligible=true, parent_eligible=true, degraded=false (§2.2).
	printf 'MemTotal:       262144 kB\n' > "$d/proc/meminfo"

	cat > "$d/sbin/headwire-apply" <<EOF
#!/bin/sh
echo apply >> "$d/applied"
EOF
	cat > "$d/sbin/headwire-promote" <<EOF
#!/bin/sh
echo promote >> "$d/promoted"
EOF
	cat > "$d/sbin/headwire-demote" <<EOF
#!/bin/sh
echo demote >> "$d/demoted"
EOF
	cat > "$d/sbin/headwire-degrade" <<EOF
#!/bin/sh
echo degrade >> "$d/degraded"
EOF
	chmod +x "$d/sbin/headwire-apply" "$d/sbin/headwire-promote" \
		"$d/sbin/headwire-demote" "$d/sbin/headwire-degrade"

	write_headwire_uci "$d/etc/config/headwire" open
}

wait_fabric_jq() {
	sock=$1
	desc=$2
	shift 2
	i=0
	st=''
	while [ "$i" -lt 150 ]; do
		st=$(ubus -s "$sock" call headwire.fabric status 2>/dev/null || true)
		if [ -n "$st" ] && printf '%s\n' "$st" | jq -e "$@" >/dev/null 2>&1; then
			return 0
		fi
		i=$((i + 1))
		sleep 0.1
	done
	fail "timed out waiting for $desc (last status: $st)"
}

wait_http_fabric_jq() {
	url=$1
	desc=$2
	shift 2
	i=0
	body=''
	while [ "$i" -lt 150 ]; do
		body=$(curl -sf "$url" 2>/dev/null || true)
		if [ -n "$body" ] && printf '%s\n' "$body" | jq -e "$@" >/dev/null 2>&1; then
			return 0
		fi
		i=$((i + 1))
		sleep 0.1
	done
	fail "timed out waiting for $desc (last body: $body)"
}

mkdir -p "$sim_dir"
setup_wire_root "$w1_dir"
setup_wire_root "$w2_dir"

echo "== building head, headwire, and headwire-fabric"
cargo build --manifest-path "$repo/Cargo.toml" \
	-p head --bin head \
	-p headwire --bin headwire \
	-p headwire-fabric --bin headwire-fabric >/dev/null
target_dir="${CARGO_TARGET_DIR:-$repo/target}/debug"
cp "$target_dir/head" "$P/head"
cp "$target_dir/headwire" "$P/headwire"
cp "$target_dir/headwire-fabric" "$P/headwire-fabric"

echo "== starting ubusd for wire1 and wire2"
ubusd -s "$sock1" >/dev/null 2>&1 &
ubusd1_pid=$!
ubusd -s "$sock2" >/dev/null 2>&1 &
ubusd2_pid=$!
i=0
while [ ! -S "$sock1" ] || [ ! -S "$sock2" ]; do
	i=$((i + 1))
	[ "$i" -gt 50 ] && fail "ubusd instances never came up"
	sleep 0.1
done

echo "== generating WIRE1 and WIRE2 identities"
"$P/headwire" --agent-only -d "$w1_dir/etc/headwire" -b "$P/missing.json" -B >/dev/null 2>&1 || true
"$P/headwire" --agent-only -d "$w2_dir/etc/headwire" -b "$P/missing.json" -B >/dev/null 2>&1 || true
[ -s "$w1_dir/etc/headwire/identity/static.pub" ] || fail "wire1 static.pub missing"
[ -s "$w2_dir/etc/headwire/identity/static.pub" ] || fail "wire2 static.pub missing"
w1_pub=$(od -An -tx1 -v "$w1_dir/etc/headwire/identity/static.pub" | tr -d ' \n')
w2_pub=$(od -An -tx1 -v "$w2_dir/etc/headwire/identity/static.pub" | tr -d ' \n')
[ "${#w1_pub}" -eq 64 ] || fail "unexpected wire1 pubkey length (${#w1_pub})"
[ "${#w2_pub}" -eq 64 ] || fail "unexpected wire2 pubkey length (${#w2_pub})"

mgmt_port=$((20000 + ($$ % 20000)))
http_port=$((mgmt_port + 1))
api_base="http://127.0.0.1:$http_port"

echo "== bootstrapping HEAD and enrolling only wire1"
"$P/head" bootstrap --state "$head_state" --site test-site \
	--endpoint "127.0.0.1:$mgmt_port" --mgmt-vlan 99 > "$w1_dir/etc/headwire/bootstrap.json"
cp "$w1_dir/etc/headwire/bootstrap.json" "$w2_dir/etc/headwire/bootstrap.json"

pending1=$("$P/head" registry add-pending --state "$head_state" --site test-site --pubkey "$w1_pub")
w1_id=$(printf '%s\n' "$pending1" | jq -r '.wire_id')
[ "${#w1_id}" -eq 12 ] || fail "unexpected wire1 wire_id: $w1_id"
"$P/head" registry approve --state "$head_state" --site test-site --wire "$w1_id" >/dev/null

echo "== starting head serve (mgmt :$mgmt_port, http :$http_port)"
"$P/head" serve --state "$head_state" --site test-site \
	--listen "127.0.0.1:$mgmt_port" \
	--http "127.0.0.1:$http_port" \
	--no-mdns > "$P/head.log" 2>&1 &
head_pid=$!
i=0
until grep -q 'controller listening' "$P/head.log" 2>/dev/null \
	&& grep -q 'local HTTP UI/API listening' "$P/head.log" 2>/dev/null; do
	i=$((i + 1))
	[ "$i" -gt 50 ] && fail "head serve never started listening"
	sleep 0.1
done

# Give wire1:lan2 carrier-up to a silent non-fabric endpoint so it enters
# quarantine and ages into an access port with PVID 20.
write_links <<EOF
{
  "links": [
    { "a": "$w1_id:lan2", "b": "client000000:eth0", "up": true }
  ]
}
EOF

echo "== starting headwire-fabric on wire1 and wire2, plus headwire agent on wire1"
HW_PREFIX="$w1_dir" HW_FABRIC_FAST_TIMERS=1 \
	"$P/headwire-fabric" --ports lan1,lan2 --sim-bus "$sim_dir" > "$P/wire1-fabric.log" 2>&1 &
w1_fabric_pid=$!

HW_PREFIX="$w2_dir" HW_FABRIC_FAST_TIMERS=1 \
	"$P/headwire-fabric" --ports lan1 --sim-bus "$sim_dir" > "$P/wire2-fabric.log" 2>&1 &
w2_fabric_pid=$!

i=0
until ubus -s "$sock1" list headwire.fabric >/dev/null 2>&1 \
	&& ubus -s "$sock2" list headwire.fabric >/dev/null 2>&1; do
	i=$((i + 1))
	[ "$i" -gt 50 ] && fail "headwire-fabric never registered ubus objects"
	sleep 0.1
done

w2_id=$(ubus -s "$sock2" call headwire.fabric status | jq -r '.wire_id')
[ "${#w2_id}" -eq 12 ] || fail "unexpected wire2 wire_id: $w2_id"
[ "$w1_id" != "$w2_id" ] || fail "wire1 and wire2 collided on wire_id $w1_id"

# Start headwire ONLY on wire1 (wire2 never connects to HEAD directly).
HW_PREFIX="$w1_dir" "$P/headwire" -B > "$P/wire1-agent.log" 2>&1 &
w1_agent_pid=$!

i=0
until ubus -s "$sock1" list headwire.safety >/dev/null 2>&1; do
	i=$((i + 1))
	[ "$i" -gt 50 ] && fail "wire1 headwire agent never registered headwire.safety"
	sleep 0.1
done

wait_fabric_jq "$sock1" "wire1 initial wires.signed v1 push" '.wires_version == 1'
# shellcheck disable=SC2016
wait_http_fabric_jq "$api_base/api/fabric" "head /api/fabric sees wire1" \
	--arg w1 "$w1_id" '.wires_version == 1 and (.wires[$w1].wires_version == 1)'

echo "== (a) verifying wire1:lan2 transitions quarantine -> access (PVID 20)"
wait_fabric_jq "$sock1" "wire1:lan2 access role" \
	'.ports.lan2.role == "access" and .ports.lan2.bridged == true and .ports.lan2.carrier == true'
jq -e '.lan2.mode == "access" and .lan2.pvid == 20' "$w1_dir/var/run/headwire-fabric.bridge.json" >/dev/null \
	|| fail "wire1 bridge.json lan2 mismatch: $(cat "$w1_dir/var/run/headwire-fabric.bridge.json")"

echo "== (b) plugging unadopted wire2:lan1 into wire1:lan1"
write_links <<EOF
{
  "links": [
    { "a": "$w1_id:lan2", "b": "client000000:eth0", "up": true },
    { "a": "$w1_id:lan1", "b": "$w2_id:lan1", "up": true }
  ]
}
EOF

# shellcheck disable=SC2016
wait_fabric_jq "$sock1" "wire1:lan1 pending after Noise_XX handshake" \
	--arg w2 "$w2_id" \
	'.ports.lan1.role == "pending" and .ports.lan1.session_up == true and .ports.lan1.pending_wire_id == $w2'
jq -e '.lan1.mode == "pending" and .lan1.mgmt_vlan == 99 and .lan1.isolated == true' \
	"$w1_dir/var/run/headwire-fabric.bridge.json" >/dev/null \
	|| fail "wire1 bridge.json lan1 pending mismatch: $(cat "$w1_dir/var/run/headwire-fabric.bridge.json")"

# shellcheck disable=SC2016
wait_http_fabric_jq "$api_base/api/fabric" "GET /api/fabric lists wire2 as pending" \
	--arg w1 "$w1_id" --arg w2 "$w2_id" \
	'any(.pending[]; .wire_id == $w2 and .reported_by == $w1 and .observed_port == "lan1")'

echo "== (c) approving wire2 via POST /api/wires/approve -> trunk + wires.signed v2 gossip"
appr_resp=$(curl -sf -X POST -H 'Content-Type: application/json' \
	-d "{\"wire_id\":\"$w2_id\",\"by\":\"e2e-test\"}" \
	"$api_base/api/wires/approve")
printf '%s\n' "$appr_resp" | jq -e --arg w2 "$w2_id" \
	'.wire_id == $w2 and .wires_version == 2' >/dev/null \
	|| fail "unexpected approve response: $appr_resp"

wait_fabric_jq "$sock1" "wire1:lan1 promoted to trunk with wires v2" \
	'.wires_version == 2 and .ports.lan1.role == "trunk" and .ports.lan1.bridged == true'
jq -e '.lan1.mode == "trunk" and .lan1.mgmt_vlan == 99 and (.lan1.vlans == [10, 20, 99])' \
	"$w1_dir/var/run/headwire-fabric.bridge.json" >/dev/null \
	|| fail "wire1 bridge.json lan1 trunk mismatch: $(cat "$w1_dir/var/run/headwire-fabric.bridge.json")"

# wire2 never contacted HEAD; it must learn wires.signed v2 via Noise link gossip.
wait_fabric_jq "$sock2" "wire2 receives wires.signed v2 via gossip and promotes lan1 to trunk" \
	'.wires_version == 2 and .ports.lan1.role == "trunk" and .ports.lan1.bridged == true'
jq -e '.lan1.mode == "trunk" and .lan1.mgmt_vlan == 99 and (.lan1.vlans == [10, 20, 99])' \
	"$w2_dir/var/run/headwire-fabric.bridge.json" >/dev/null \
	|| fail "wire2 bridge.json lan1 trunk mismatch: $(cat "$w2_dir/var/run/headwire-fabric.bridge.json")"

echo "== (d) multi-WIRE root election & failover (§5.9)"
if [ "$(printf '%s\n%s\n' "$w1_id" "$w2_id" | sort | head -n1)" = "$w1_id" ]; then
	lo_id=$w1_id; lo_dir=$w1_dir; lo_sock=$sock1
	hi_id=$w2_id; hi_dir=$w2_dir; hi_sock=$sock2
else
	lo_id=$w2_id; lo_dir=$w2_dir; lo_sock=$sock2
	hi_id=$w1_id; hi_dir=$w1_dir; hi_sock=$sock1
fi

printf '1\n' > "$w1_dir/var/run/headwire.wan_up"
printf '1\n' > "$w2_dir/var/run/headwire.wan_up"

# shellcheck disable=SC2016
wait_fabric_jq "$lo_sock" "lower wire_id ($lo_id) elected root" \
	--arg lo "$lo_id" \
	'.is_root == true and .root_id == $lo and .serving_dhcp == true and .path_cost == 0'
# shellcheck disable=SC2016
wait_fabric_jq "$hi_sock" "higher wire_id ($hi_id) follows root $lo_id" \
	--arg lo "$lo_id" \
	'.is_root == false and .root_id == $lo and .serving_dhcp == false and .path_cost == 10'

[ -s "$lo_dir/promoted" ] || fail "lower wire_id ($lo_id) did not invoke headwire-promote"
[ -s "$hi_dir/var/run/headwire/dns.servers" ] || fail "higher wire_id ($hi_id) did not write dns.servers"
[ ! -e "$lo_dir/var/run/headwire/dns.servers" ] || fail "root ($lo_id) should not have dns.servers"
dns_lo=$(tr -d ' \r\n' < "$hi_dir/var/run/headwire/dns.servers")
printf '%s\n' "$dns_lo" | grep -qE '^fd[0-9a-f]+:[0-9a-f]+:[0-9a-f]+:63:' \
	|| fail "unexpected root management ULA in dns.servers: $dns_lo"

hi_prom_before=$(line_count "$hi_dir/promoted")
lo_dem_before=$(line_count "$lo_dir/demoted")

echo "== (d2) failing over WAN on root ($lo_id) -> $hi_id promotes"
printf '0\n' > "$lo_dir/var/run/headwire.wan_up"

# shellcheck disable=SC2016
wait_fabric_jq "$hi_sock" "higher wire_id ($hi_id) promotes to root after failover" \
	--arg hi "$hi_id" \
	'.is_root == true and .root_id == $hi and .serving_dhcp == true and .path_cost == 0'
# shellcheck disable=SC2016
wait_fabric_jq "$lo_sock" "old root ($lo_id) demotes and follows $hi_id" \
	--arg hi "$hi_id" \
	'.is_root == false and .root_id == $hi and .serving_dhcp == false and .path_cost == 10'

hi_prom_after=$(line_count "$hi_dir/promoted")
lo_dem_after=$(line_count "$lo_dir/demoted")
[ "$hi_prom_after" -gt "$hi_prom_before" ] || fail "failover root ($hi_id) did not invoke headwire-promote"
[ "$lo_dem_after" -gt "$lo_dem_before" ] || fail "old root ($lo_id) did not invoke headwire-demote"

[ -s "$lo_dir/var/run/headwire/dns.servers" ] || fail "demoted root ($lo_id) did not write dns.servers"
[ ! -e "$hi_dir/var/run/headwire/dns.servers" ] || fail "new root ($hi_id) did not clear dns.servers"
dns_hi=$(tr -d ' \r\n' < "$lo_dir/var/run/headwire/dns.servers")
printf '%s\n' "$dns_hi" | grep -qE '^fd[0-9a-f]+:[0-9a-f]+:[0-9a-f]+:63:' \
	|| fail "unexpected new root management ULA in dns.servers: $dns_hi"
[ "$dns_hi" != "$dns_lo" ] || fail "dns.servers did not change on failover ($dns_hi)"

echo "== (e) revoking wire2 via POST /api/wires/revoke -> immediate un-bridging"
rev_resp=$(curl -sf -X POST -H 'Content-Type: application/json' \
	-d "{\"wire_id\":\"$w2_id\",\"by\":\"e2e-test\"}" \
	"$api_base/api/wires/revoke")
printf '%s\n' "$rev_resp" | jq -e --arg w2 "$w2_id" \
	'.wire_id == $w2 and .wires_version == 3' >/dev/null \
	|| fail "unexpected revoke response: $rev_resp"

# Immediately on wires.signed v3, wire1 strips site VLANs from lan1 (demoting it
# out of trunk into isolated pending in open mode, §5.10).
wait_fabric_jq "$sock1" "wire1:lan1 revoked out of trunk on wires v3" \
	'.wires_version == 3 and .ports.lan1.role == "pending" and .ports.lan1.last_error == "peer revoked"'
jq -e '.lan1.mode == "pending" and .lan1.mgmt_vlan == 99 and .lan1.isolated == true' \
	"$w1_dir/var/run/headwire-fabric.bridge.json" >/dev/null \
	|| fail "wire1 bridge.json lan1 after revoke mismatch: $(cat "$w1_dir/var/run/headwire-fabric.bridge.json")"

# wire2 also learns wires.signed v3 via gossip (wire1 remains authorized in v3).
wait_fabric_jq "$sock2" "wire2 learns wires.signed v3 via gossip" \
	'.wires_version == 3'

# In strict adoption mode, the revoked/unadopted peer is completely quarantined (un-bridged).
write_headwire_uci "$w1_dir/etc/config/headwire" strict
ubus -s "$sock1" call headwire.fabric reload '{}' >/dev/null
wait_fabric_jq "$sock1" "wire1:lan1 quarantined in strict mode" \
	'.adoption == "strict" and .ports.lan1.bridged == false'
jq -e '.lan1.mode == "quarantined"' "$w1_dir/var/run/headwire-fabric.bridge.json" >/dev/null \
	|| fail "wire1 bridge.json lan1 strict quarantine mismatch: $(cat "$w1_dir/var/run/headwire-fabric.bridge.json")"

# Make sure neither 256 MiB WIRE ran headwire-degrade.
[ ! -e "$w1_dir/degraded" ] || fail "unexpected headwire-degrade on wire1"
[ ! -e "$w2_dir/degraded" ] || fail "unexpected headwire-degrade on wire2"

echo "== FABRIC E2E OK"
