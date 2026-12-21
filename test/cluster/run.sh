#!/bin/sh
# End-to-end host integration test for Phase 7 HEAD clustering (§7.4):
# real 3-node openraft HEAD cluster (SQLite WAL raft.db, HTTP Raft RPCs),
# real ubusd, and real unified headwire daemon.
#
# Run from the repo root inside the dev shell:
#   nix develop --command sh test/cluster/run.sh
set -eu

repo=$(cd "$(dirname "$0")/../.." && pwd)
P=$(mktemp -d)
h1_state=$P/head1-state
h2_state=$P/head2-state
h3_state=$P/head3-state
wire_dir=$P/wire1
cfg=$wire_dir/etc/headwire/config
wire_state=$wire_dir/etc/headwire
sock=$wire_dir/var/run/ubus/ubus.sock

ubusd_pid=''
h1_pid=''
h2_pid=''
h3_pid=''
wire_pid=''

cleanup() {
	for p in "$wire_pid" "$h1_pid" "$h2_pid" "$h3_pid" "$ubusd_pid"; do
		[ -n "$p" ] && kill "$p" 2>/dev/null || true
	done
	rm -rf "$P"
}
trap cleanup EXIT INT TERM

fail() {
	echo "FAIL: $*" >&2
	for f in head1.log head2.log head3.log wire1-agent.log; do
		if [ -s "$P/$f" ]; then
			echo "--- $f ---" >&2
			cat "$P/$f" >&2
		fi
	done
	exit 1
}

node_http() {
	case "$1" in
		1) printf '%s\n' "$h1_http" ;;
		2) printf '%s\n' "$h2_http" ;;
		3) printf '%s\n' "$h3_http" ;;
		*) fail "unknown node id: $1" ;;
	esac
}

node_pid_var() {
	case "$1" in
		1) printf '%s\n' "$h1_pid" ;;
		2) printf '%s\n' "$h2_pid" ;;
		3) printf '%s\n' "$h3_pid" ;;
		*) fail "unknown node id: $1" ;;
	esac
}

kill_node() {
	nid=$1
	pid=$(node_pid_var "$nid")
	if [ -n "$pid" ]; then
		kill -9 "$pid" 2>/dev/null || true
		wait "$pid" 2>/dev/null || true
	fi
	case "$nid" in
		1) h1_pid='' ;;
		2) h2_pid='' ;;
		3) h3_pid='' ;;
	esac
}

http_post_status() {
	url=$1
	body=$2
	curl -s -o "$P/resp.body" -w '%{http_code}' \
		--max-time 15 \
		-X POST -H 'Content-Type: application/json' \
		-d "$body" "$url"
}

http_get_status() {
	url=$1
	curl -s -o "$P/resp.body" -w '%{http_code}' --max-time 10 "$url"
}

wait_http_ready() {
	nid=$1
	base=$(node_http "$nid")
	i=0
	while [ "$i" -lt 100 ]; do
		c1=$(http_get_status "$base/api/cluster" || true)
		c2=$(http_get_status "$base/api/status" || true)
		if [ "$c1" = "200" ] && [ "$c2" = "200" ]; then
			return 0
		fi
		i=$((i + 1))
		sleep 0.1
	done
	fail "head$nid HTTP endpoints never became ready ($base)"
}

wait_node_leader() {
	nid=$1
	base=$(node_http "$nid")
	i=0
	last=''
	while [ "$i" -lt 100 ]; do
		last=$(curl -sf "$base/api/cluster" 2>/dev/null || true)
		if [ -n "$last" ] && printf '%s\n' "$last" | jq -e '.is_leader == true' >/dev/null 2>&1; then
			return 0
		fi
		i=$((i + 1))
		sleep 0.1
	done
	fail "timed out waiting for head$nid to become leader (last: $last)"
}

wait_cluster_converged() {
	desc=$1
	forbid_leader=$2
	nodes=$3
	i=0
	while [ "$i" -lt 150 ]; do
		ok=1
		agreed=''
		for nid in $nodes; do
			base=$(node_http "$nid")
			body=$(curl -sf "$base/api/cluster" 2>/dev/null || true)
			if [ -z "$body" ]; then
				ok=0
				break
			fi
			lid=$(printf '%s\n' "$body" | jq -r '.leader_id // empty')
			if [ -z "$lid" ]; then
				ok=0
				break
			fi
			if [ -n "$forbid_leader" ] && [ "$lid" = "$forbid_leader" ]; then
				ok=0
				break
			fi
			# Ensure the agreed leader is among the queried live nodes.
			in_live=0
			for live_id in $nodes; do
				[ "$live_id" = "$lid" ] && in_live=1
			done
			if [ "$in_live" -ne 1 ]; then
				ok=0
				break
			fi
			if [ -z "$agreed" ]; then
				agreed=$lid
			elif [ "$agreed" != "$lid" ]; then
				ok=0
				break
			fi
		done
		if [ "$ok" -eq 1 ] && [ -n "$agreed" ]; then
			printf '%s\n' "$agreed"
			return 0
		fi
		i=$((i + 1))
		sleep 0.1
	done
	fail "timed out waiting for $desc"
}

wait_voters() {
	nodes=$1
	i=0
	while [ "$i" -lt 100 ]; do
		ok=1
		for nid in $nodes; do
			base=$(node_http "$nid")
			body=$(curl -sf "$base/api/cluster" 2>/dev/null || true)
			if [ -z "$body" ] || ! printf '%s\n' "$body" | jq -e '(.voters | sort) == [1, 2, 3]' >/dev/null 2>&1; then
				ok=0
				break
			fi
		done
		if [ "$ok" -eq 1 ]; then
			return 0
		fi
		i=$((i + 1))
		sleep 0.1
	done
	fail "timed out waiting for voters [1,2,3] on nodes: $nodes"
}

wait_wire_connected() {
	nid=$1
	base=$(node_http "$nid")
	i=0
	last=''
	while [ "$i" -lt 150 ]; do
		last=$(curl -sf "$base/api/status" 2>/dev/null || true)
		# shellcheck disable=SC2016
		if [ -n "$last" ] && printf '%s\n' "$last" | jq -e --arg wid "$wire_id" '(.connected_wires | index($wid)) != null' >/dev/null 2>&1; then
			return 0
		fi
		i=$((i + 1))
		sleep 0.1
	done
	fail "timed out waiting for wire $wire_id on head$nid (last status: $last)"
}

wait_generation_on_nodes() {
	want_gen=$1
	nodes=$2
	for nid in $nodes; do
		base=$(node_http "$nid")
		i=0
		last=''
		while [ "$i" -lt 100 ]; do
			last=$(curl -sf "$base/api/status" 2>/dev/null || true)
			# shellcheck disable=SC2016
			if [ -n "$last" ] && printf '%s\n' "$last" | jq -e --argjson g "$want_gen" '.generation == $g' >/dev/null 2>&1; then
				break
			fi
			i=$((i + 1))
			sleep 0.1
		done
		# shellcheck disable=SC2016
		printf '%s\n' "$last" | jq -e --argjson g "$want_gen" '.generation == $g' >/dev/null 2>&1 \
			|| fail "head$nid did not replicate generation $want_gen (last: $last)"
	done
}

wait_wire_converged() {
	want_gen=$1
	want_run="gen/$want_gen"
	i=0
	st=''
	while [ "$i" -lt 150 ]; do
		st=$(ubus -s "$sock" call headwire.safety status 2>/dev/null || true)
		# shellcheck disable=SC2016
		if [ -n "$st" ] && printf '%s\n' "$st" | jq -e --argjson g "$want_gen" --arg r "$want_run" \
			'.generation == $g and .confirm_pending == false and .running == $r' >/dev/null 2>&1; then
			grep -q "^$want_run$" "$wire_dir/applied" || fail "mock headwire-apply missing $want_run"
			return 0
		fi
		i=$((i + 1))
		sleep 0.1
	done
	fail "wire1 did not converge to generation $want_gen (last status: $st)"
}

mkdir -p "$wire_state/identity" "$wire_dir/etc/config" "$wire_dir/var/run/ubus" \
	"$wire_dir/sbin" "$wire_dir/bin"
ln -s "$(command -v tar)" "$wire_dir/bin/tar"
ln -s "$(command -v rm)" "$wire_dir/bin/rm"

cat > "$wire_dir/etc/config/wireless" <<EOF
config wifi-device 'radio0'
	option type 'mac80211'
	option band '2g'
	option path 'platform/soc/w0'

config wifi-device 'radio1'
	option type 'mac80211'
	option band '5g'
	option path 'platform/soc/w1'
EOF

cat > "$wire_dir/sbin/headwire-apply" <<EOF
#!/bin/sh
t=\$(readlink "$cfg/running")
echo "\$t" >> "$wire_dir/applied"
EOF
printf '#!/bin/sh\necho reboot >> "%s/rebooted"\n' "$wire_dir" > "$wire_dir/sbin/reboot"
chmod +x "$wire_dir/sbin/headwire-apply" "$wire_dir/sbin/reboot"

need_build=0
if [ -n "${HEAD_BIN:-}" ] && [ -x "$HEAD_BIN" ]; then
	cp "$HEAD_BIN" "$P/head"
else
	need_build=1
fi
if [ -n "${HEADWIRE_BIN:-}" ] && [ -x "$HEADWIRE_BIN" ]; then
	cp "$HEADWIRE_BIN" "$P/headwire"
else
	need_build=1
fi
if [ "$need_build" -eq 1 ]; then
	echo "== building head and unified headwire"
	cargo build --manifest-path "$repo/Cargo.toml" \
		-p head --bin head \
		-p headwire --bin headwire >/dev/null
	target_dir="${CARGO_TARGET_DIR:-$repo/target}/debug"
	[ -x "$P/head" ] || cp "$target_dir/head" "$P/head"
	[ -x "$P/headwire" ] || cp "$target_dir/headwire" "$P/headwire"
fi

echo "== starting ubusd for wire1"
ubusd -s "$sock" >/dev/null 2>&1 &
ubusd_pid=$!
i=0
while [ ! -S "$sock" ]; do
	i=$((i + 1))
	[ "$i" -gt 50 ] && fail "ubusd never came up"
	sleep 0.1
done

echo "== generating WIRE identity"
"$P/headwire" --agent-only -d "$wire_state" -b "$P/missing-seed.json" -B >/dev/null 2>&1 || true
[ -s "$wire_state/identity/static.pub" ] || fail "headwire did not generate static.pub"
wire_pub=$(od -An -tx1 -v "$wire_state/identity/static.pub" | tr -d ' \n')
[ "${#wire_pub}" -eq 64 ] || fail "unexpected wire_pub length (${#wire_pub}): $wire_pub"

base_port=$((20000 + ($$ % 16000)))
h1_mgmt=$((base_port + 0))
h1_http_port=$((base_port + 1))
h1_raft=$((base_port + 2))
h2_mgmt=$((base_port + 3))
h2_http_port=$((base_port + 4))
h2_raft=$((base_port + 5))
h3_mgmt=$((base_port + 6))
h3_http_port=$((base_port + 7))
h3_raft=$((base_port + 8))

h1_http="http://127.0.0.1:$h1_http_port"
h2_http="http://127.0.0.1:$h2_http_port"
h3_http="http://127.0.0.1:$h3_http_port"

echo "== bootstrapping head1, head2, head3 state and enrolling wire1 on head1"
# bootstrap.json for wire1 intentionally contains ONLY head1.
"$P/head" bootstrap --state "$h1_state" --site test-site \
	--endpoint "127.0.0.1:$h1_mgmt" --mgmt-vlan 99 > "$wire_state/bootstrap.json"
h2_pub=$("$P/head" bootstrap --state "$h2_state" --site test-site \
	--endpoint "127.0.0.1:$h2_mgmt" --mgmt-vlan 99 | jq -r '.head_statics[0]')
h3_pub=$("$P/head" bootstrap --state "$h3_state" --site test-site \
	--endpoint "127.0.0.1:$h3_mgmt" --mgmt-vlan 99 | jq -r '.head_statics[0]')
[ "${#h2_pub}" -eq 64 ] || fail "unexpected head2 pubkey: $h2_pub"
[ "${#h3_pub}" -eq 64 ] || fail "unexpected head3 pubkey: $h3_pub"

wire_id=$("$P/head" registry add-pending --state "$h1_state" --site test-site --pubkey "$wire_pub" | jq -r '.wire_id')
[ "${#wire_id}" -eq 12 ] || fail "unexpected wire_id: $wire_id"
"$P/head" registry approve --state "$h1_state" --site test-site --wire "$wire_id" >/dev/null

echo "== starting 3 HEAD processes"
"$P/head" serve --state "$h1_state" --site test-site \
	--listen "127.0.0.1:$h1_mgmt" \
	--http "127.0.0.1:$h1_http_port" \
	--node-id 1 --raft-bootstrap \
	--raft-listen "127.0.0.1:$h1_raft" \
	--raft-advertise "127.0.0.1:$h1_raft" \
	--http-advertise "127.0.0.1:$h1_http_port" \
	--mgmt-advertise "127.0.0.1:$h1_mgmt" \
	--no-mdns > "$P/head1.log" 2>&1 &
h1_pid=$!

"$P/head" serve --state "$h2_state" --site test-site \
	--listen "127.0.0.1:$h2_mgmt" \
	--http "127.0.0.1:$h2_http_port" \
	--node-id 2 \
	--raft-listen "127.0.0.1:$h2_raft" \
	--raft-advertise "127.0.0.1:$h2_raft" \
	--http-advertise "127.0.0.1:$h2_http_port" \
	--mgmt-advertise "127.0.0.1:$h2_mgmt" \
	--no-mdns > "$P/head2.log" 2>&1 &
h2_pid=$!

"$P/head" serve --state "$h3_state" --site test-site \
	--listen "127.0.0.1:$h3_mgmt" \
	--http "127.0.0.1:$h3_http_port" \
	--node-id 3 \
	--raft-listen "127.0.0.1:$h3_raft" \
	--raft-advertise "127.0.0.1:$h3_raft" \
	--http-advertise "127.0.0.1:$h3_http_port" \
	--mgmt-advertise "127.0.0.1:$h3_mgmt" \
	--no-mdns > "$P/head3.log" 2>&1 &
h3_pid=$!

wait_http_ready 1
wait_http_ready 2
wait_http_ready 3
wait_node_leader 1

echo "== adding head2 and head3 as learners"
code=$(http_post_status "$h1_http/api/cluster/add-member" \
	"{\"node_id\":2,\"pubkey\":\"$h2_pub\",\"mgmt_endpoint\":\"127.0.0.1:$h2_mgmt\",\"raft_addr\":\"127.0.0.1:$h2_raft\",\"http_addr\":\"127.0.0.1:$h2_http_port\"}")
[ "$code" = "200" ] || fail "add-member node 2 returned HTTP $code: $(cat "$P/resp.body")"

code=$(http_post_status "$h1_http/api/cluster/add-member" \
	"{\"node_id\":3,\"pubkey\":\"$h3_pub\",\"mgmt_endpoint\":\"127.0.0.1:$h3_mgmt\",\"raft_addr\":\"127.0.0.1:$h3_raft\",\"http_addr\":\"127.0.0.1:$h3_http_port\"}")
[ "$code" = "200" ] || fail "add-member node 3 returned HTTP $code: $(cat "$P/resp.body")"

echo "== verifying even cluster voter size [1, 2] is refused with HTTP 400"
code=$(http_post_status "$h1_http/api/cluster/promote-voters" '{"voter_ids":[1,2]}')
[ "$code" = "400" ] || fail "expected HTTP 400 for even voter set [1,2], got $code: $(cat "$P/resp.body")"

echo "== promoting voters [1, 2, 3]"
code=$(http_post_status "$h1_http/api/cluster/promote-voters" '{"voter_ids":[1,2,3]}')
[ "$code" = "200" ] || fail "promote-voters [1,2,3] returned HTTP $code: $(cat "$P/resp.body")"

wait_voters "1 2 3"
leader_id=$(wait_cluster_converged "initial 3-node leader agreement" "" "1 2 3")
echo "== cluster formed with voters [1,2,3], leader=head$leader_id"

echo "== starting unified headwire (bootstrap.json has ONLY head1)"
HW_PREFIX="$wire_dir" "$P/headwire" -B > "$P/wire1-agent.log" 2>&1 &
wire_pid=$!
orig_wire_pid=$wire_pid

i=0
until ubus -s "$sock" list headwire.device >/dev/null 2>&1 \
	&& ubus -s "$sock" list headwire.safety >/dev/null 2>&1; do
	i=$((i + 1))
	[ "$i" -gt 80 ] && fail "unified headwire never registered ubus objects"
	sleep 0.1
done

echo "== verifying dynamic heads.signed push and multi-HEAD connection without restart"
i=0
hs=''
while [ "$i" -lt 150 ]; do
	hs=$(ubus -s "$sock" call headwire.device heads_status 2>/dev/null || true)
	if [ -n "$hs" ] && printf '%s\n' "$hs" | jq -e '.version >= 1 and .count == 3 and (.endpoints | length == 3)' >/dev/null 2>&1; then
		break
	fi
	i=$((i + 1))
	sleep 0.1
done
printf '%s\n' "$hs" | jq -e '.version >= 1 and .count == 3 and (.endpoints | length == 3)' >/dev/null 2>&1 \
	|| fail "heads_status did not report 3 endpoints / version >= 1 (last: $hs)"

wait_wire_connected 1
wait_wire_connected 2
wait_wire_connected 3
kill -0 "$orig_wire_pid" 2>/dev/null || fail "headwire restarted unexpectedly"
echo "== wire1 connected to head1, head2, head3 simultaneously without restart"

echo "== verifying follower write forwarding & leader-only reconciliation"
follower_id=''
for nid in 1 2 3; do
	if [ "$nid" != "$leader_id" ]; then
		follower_id=$nid
		break
	fi
done
follower_http=$(node_http "$follower_id")
code=$(http_post_status "$follower_http/api/setup" \
	'{"router_name":"cluster-gw","site_name":"ClusterTest","country":"US","wan_port":"eth1","ap_ssid":"ClusterNet","ap_passphrase":"clusterpassword123"}')
[ "$code" = "200" ] || fail "follower head$follower_id POST /api/setup returned HTTP $code: $(cat "$P/resp.body")"
setup_gen=$(jq -r '.generation // empty' < "$P/resp.body")
[ "$setup_gen" = "1" ] || fail "expected generation 1 from setup, got: $(cat "$P/resp.body")"

wait_generation_on_nodes 1 "1 2 3"
wait_wire_converged 1
echo "== follower write replicated to all 3 HEADs and wire1 converged to gen 1"

echo "== verifying graceful leader step-down without dropping wire1 session"
old_leader=$leader_id
old_leader_http=$(node_http "$old_leader")
code=$(http_post_status "$old_leader_http/api/cluster/step-down" '{}')
[ "$code" = "200" ] || fail "step-down on head$old_leader returned HTTP $code: $(cat "$P/resp.body")"

new_leader=$(wait_cluster_converged "new leader after step-down" "$old_leader" "1 2 3")
[ "$new_leader" != "$old_leader" ] || fail "leader did not change after step-down"
wait_wire_connected "$new_leader"
kill -0 "$orig_wire_pid" 2>/dev/null || fail "headwire exited across step-down"

new_leader_http=$(node_http "$new_leader")
code=$(http_post_status "$new_leader_http/api/fabric/meshing" '{"enabled":true}')
[ "$code" = "200" ] || fail "POST /api/fabric/meshing on new leader head$new_leader returned HTTP $code: $(cat "$P/resp.body")"
wait_generation_on_nodes 2 "1 2 3"
wait_wire_converged 2
echo "== stepped down head$old_leader -> head$new_leader and converged wire1 to gen 2"

echo "== verifying hard leader failure & quorum survival (2 of 3)"
kill_node "$new_leader"
surv_nodes=''
for nid in 1 2 3; do
	[ "$nid" = "$new_leader" ] || surv_nodes="$surv_nodes $nid"
done
surv_nodes=${surv_nodes# }

surv_leader=$(wait_cluster_converged "leader among surviving 2 nodes" "$new_leader" "$surv_nodes")
surv_follower=''
for nid in $surv_nodes; do
	[ "$nid" = "$surv_leader" ] || surv_follower=$nid
done
surv_follower_http=$(node_http "$surv_follower")
code=$(http_post_status "$surv_follower_http/api/fabric/meshing" '{"enabled":false}')
[ "$code" = "200" ] || fail "POST /api/fabric/meshing on surviving follower head$surv_follower returned HTTP $code: $(cat "$P/resp.body")"
wait_generation_on_nodes 3 "$surv_nodes"
wait_wire_converged 3
echo "== killed head$new_leader; surviving quorum (leader=head$surv_leader) converged wire1 to gen 3"

echo "== verifying quorum loss (1 of 3) -> 503 on writes, 200 on local reads"
kill_node "$surv_leader"
lone_node=$surv_follower
lone_http=$(node_http "$lone_node")

code=$(http_post_status "$lone_http/api/fabric/meshing" '{"enabled":true}')
[ "$code" = "503" ] || fail "expected HTTP 503 on write with 1/3 quorum, got $code: $(cat "$P/resp.body")"

for path in /api/status /api/cluster /api/telemetry; do
	code=$(http_get_status "$lone_http$path")
	[ "$code" = "200" ] || fail "expected HTTP 200 for local read $path with 1/3 quorum, got $code: $(cat "$P/resp.body")"
done
echo "== lone survivor head$lone_node returned 503 on write and 200 on /api/status, /api/cluster, /api/telemetry"

echo "== PHASE 7 HEAD CLUSTERING E2E OK"
