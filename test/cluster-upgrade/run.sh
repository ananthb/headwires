#!/bin/sh
# End-to-end host integration test for cluster rolling upgrades (§8):
# 3 simulated co-hosted OpenWrt routers (r1, r2, r3) forming a real 3-voter
# Raft cluster automatically, followed by a cosign-verified rolling upgrade
# that upgrades follower HEADs serially first and steps down the leader HEAD
# before upgrading it in the final wave.
#
# Run from the repo root inside the dev shell:
#   nix develop --command sh test/cluster-upgrade/run.sh
set -eu

repo=$(cd "$(dirname "$0")/../.." && pwd)
P=$(mktemp -d)
flash_order=$P/flash_order.log

u1_pid=''
u2_pid=''
u3_pid=''
h1_pid=''
h2_pid=''
h3_pid=''

kill_pidfile() {
	pf=$1
	if [ -f "$pf" ]; then
		pid=$(cat "$pf" 2>/dev/null || true)
		[ -n "$pid" ] && kill "$pid" 2>/dev/null || true
	fi
}

cleanup() {
	for idx in 1 2 3; do
		kill_pidfile "$P/r$idx/headwire.pid"
	done
	for p in "$h1_pid" "$h2_pid" "$h3_pid" \
		"$u1_pid" "$u2_pid" "$u3_pid"; do
		[ -n "$p" ] && kill "$p" 2>/dev/null || true
	done
	rm -rf "$P"
}
trap cleanup EXIT INT TERM

fail() {
	echo "FAIL: $*" >&2
	for f in head1.log head2.log head3.log wire1-agent.log wire2-agent.log wire3-agent.log; do
		if [ -s "$P/$f" ]; then
			echo "--- $f ---" >&2
			cat "$P/$f" >&2
		fi
	done
	if [ -f "$flash_order" ]; then
		echo "--- flash_order.log ---" >&2
		cat "$flash_order" >&2
	fi
	exit 1
}

router_dir() { printf '%s/r%s\n' "$P" "$1"; }
router_cfg() { printf '%s/r%s/etc/headwire/config\n' "$P" "$1"; }
router_wire_state() { printf '%s/r%s/etc/headwire\n' "$P" "$1"; }
router_sock() { printf '%s/r%s/var/run/ubus/ubus.sock\n' "$P" "$1"; }
router_head_state() { printf '%s/head%s-state\n' "$P" "$1"; }

node_http() {
	case "$1" in
		1) printf '%s\n' "$h1_http" ;;
		2) printf '%s\n' "$h2_http" ;;
		3) printf '%s\n' "$h3_http" ;;
		*) fail "unknown router index: $1" ;;
	esac
}

node_mgmt_port() {
	case "$1" in
		1) printf '%s\n' "$h1_mgmt" ;;
		2) printf '%s\n' "$h2_mgmt" ;;
		3) printf '%s\n' "$h3_mgmt" ;;
		*) fail "unknown router index: $1" ;;
	esac
}

node_http_port() {
	case "$1" in
		1) printf '%s\n' "$h1_http_port" ;;
		2) printf '%s\n' "$h2_http_port" ;;
		3) printf '%s\n' "$h3_http_port" ;;
		*) fail "unknown router index: $1" ;;
	esac
}

node_raft_port() {
	case "$1" in
		1) printf '%s\n' "$h1_raft" ;;
		2) printf '%s\n' "$h2_raft" ;;
		3) printf '%s\n' "$h3_raft" ;;
		*) fail "unknown router index: $1" ;;
	esac
}

node_id_of() {
	case "$1" in
		1) printf '%s\n' "$node1" ;;
		2) printf '%s\n' "$node2" ;;
		3) printf '%s\n' "$node3" ;;
		*) fail "unknown router index: $1" ;;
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

http_post_file_status() {
	url=$1
	file=$2
	curl -s -o "$P/resp.body" -w '%{http_code}' \
		--max-time 15 \
		-X POST -H 'Content-Type: application/json' \
		--data-binary "@$file" "$url"
}

http_get_status() {
	url=$1
	curl -s -o "$P/resp.body" -w '%{http_code}' --max-time 10 "$url"
}

setup_router_dir() {
	idx=$1
	rdir=$(router_dir "$idx")
	cfg=$(router_cfg "$idx")
	wstate=$(router_wire_state "$idx")
	hstate=$(router_head_state "$idx")
	mkdir -p "$wstate/identity" "$rdir/etc/config" "$rdir/proc" \
		"$rdir/var/run/ubus" "$rdir/sbin" "$rdir/bin" "$rdir/tmp/sysinfo" "$hstate"
	ln -s "$(command -v tar)" "$rdir/bin/tar"
	ln -s "$(command -v rm)" "$rdir/bin/rm"

	printf 'MemTotal:       262144 kB\nMemAvailable:   131072 kB\n' > "$rdir/proc/meminfo"
	printf 'glinet,gl-mt3000\n' > "$rdir/tmp/sysinfo/board_name"
	printf "DISTRIB_ID='OpenWrt'\nDISTRIB_RELEASE='25.12.6'\nDISTRIB_TARGET='mediatek/filogic'\n" \
		> "$rdir/etc/openwrt_release"

	cat > "$rdir/etc/config/wireless" <<EOF
config wifi-device 'radio0'
	option type 'mac80211'
	option band '2g'
	option path 'platform/soc/w0'

config wifi-device 'radio1'
	option type 'mac80211'
	option band '5g'
	option path 'platform/soc/w1'
EOF

	cat > "$rdir/sbin/headwire-apply" <<EOF
#!/bin/sh
t=\$(readlink "$cfg/running")
echo "\$t" >> "$rdir/applied"
EOF
	printf '#!/bin/sh\necho reboot >> "%s/rebooted"\n' "$rdir" > "$rdir/sbin/reboot"
	chmod +x "$rdir/sbin/headwire-apply" "$rdir/sbin/reboot"
}

install_mock_sysupgrade() {
	idx=$1
	wid=$2
	rdir=$(router_dir "$idx")
	hstate=$(router_head_state "$idx")
	nid=$(node_id_of "$idx")
	mgmt=$(node_mgmt_port "$idx")
	http_p=$(node_http_port "$idx")
	raft_p=$(node_raft_port "$idx")
	cat > "$rdir/sbin/sysupgrade" <<EOF
#!/bin/sh
set -eu
[ "\${1:-}" != "-n" ] || exit 2
[ -n "\${1:-}" ] && [ -f "\$1" ] || exit 2
printf '%s\n' "$wid" >> "$flash_order"
printf "DISTRIB_ID='OpenWrt'\nDISTRIB_RELEASE='25.12.7'\nDISTRIB_TARGET='mediatek/filogic'\n" \
	> "$rdir/etc/openwrt_release"
(
	sleep 0.2
	old_pid=\$(cat "$rdir/headwire.pid" 2>/dev/null || true)
	if [ -n "\$old_pid" ]; then
		kill "\$old_pid" 2>/dev/null || true
		j=0
		while kill -0 "\$old_pid" 2>/dev/null && [ "\$j" -lt 100 ]; do
			j=\$((j + 1))
			sleep 0.05
		done
	fi
	HW_PREFIX="$rdir" \
		HW_MEMTOTAL_KB=262144 \
		HW_MEMAVAILABLE_KB=131072 \
		HW_HEAD_STATE_DIR="$hstate" \
		HW_HEAD_NODE_ID="$nid" \
		HW_HEAD_RAFT_ADDR="127.0.0.1:$raft_p" \
		HW_HEAD_MGMT_ENDPOINT="127.0.0.1:$mgmt" \
		HW_HEAD_HTTP_ADDR="127.0.0.1:$http_p" \
		"$P/headwire" -B >> "$P/wire$idx-agent.log" 2>&1 &
	echo "\$!" > "$rdir/headwire.pid"
) </dev/null >/dev/null 2>&1 &
exit 0
EOF
	chmod +x "$rdir/sbin/sysupgrade"
}

start_ubusd() {
	idx=$1
	sock=$(router_sock "$idx")
	ubusd -s "$sock" >/dev/null 2>&1 &
	pid=$!
	case "$idx" in
		1) u1_pid=$pid ;;
		2) u2_pid=$pid ;;
		3) u3_pid=$pid ;;
	esac
	i=0
	while [ ! -S "$sock" ]; do
		i=$((i + 1))
		[ "$i" -gt 50 ] && fail "ubusd_$idx never came up"
		sleep 0.1
	done
}

gen_wire_identity() {
	idx=$1
	wstate=$(router_wire_state "$idx")
	"$P/headwire" --agent-only -d "$wstate" -b "$P/missing-seed.json" -B >/dev/null 2>&1 || true
	[ -s "$wstate/identity/static.pub" ] || fail "headwire did not generate static.pub for r$idx"
	pub_hex=$(od -An -tx1 -v "$wstate/identity/static.pub" | tr -d ' \n')
	[ "${#pub_hex}" -eq 64 ] || fail "unexpected static.pub length for r$idx (${#pub_hex}): $pub_hex"
	nid=$("$P/head" node-id --pub-file "$wstate/identity/static.pub")
	[ -n "$nid" ] && [ "$nid" -ge 1 ] 2>/dev/null || fail "unexpected node_id for r$idx: $nid"
	case "$idx" in
		1) w1_pub=$pub_hex; node1=$nid ;;
		2) w2_pub=$pub_hex; node2=$nid ;;
		3) w3_pub=$pub_hex; node3=$nid ;;
	esac
}

start_head() {
	idx=$1
	bootstrap_flag=$2
	hstate=$(router_head_state "$idx")
	nid=$(node_id_of "$idx")
	mgmt=$(node_mgmt_port "$idx")
	http_p=$(node_http_port "$idx")
	raft_p=$(node_raft_port "$idx")
	if [ "$bootstrap_flag" = "bootstrap" ]; then
		"$P/head" serve --state "$hstate" --site test-site \
			--listen "127.0.0.1:$mgmt" \
			--http "127.0.0.1:$http_p" \
			--node-id "$nid" --raft-bootstrap \
			--raft-listen "127.0.0.1:$raft_p" \
			--raft-advertise "127.0.0.1:$raft_p" \
			--http-advertise "127.0.0.1:$http_p" \
			--mgmt-advertise "127.0.0.1:$mgmt" \
			--no-mdns > "$P/head$idx.log" 2>&1 &
	else
		"$P/head" serve --state "$hstate" --site test-site \
			--listen "127.0.0.1:$mgmt" \
			--http "127.0.0.1:$http_p" \
			--node-id "$nid" \
			--raft-listen "127.0.0.1:$raft_p" \
			--raft-advertise "127.0.0.1:$raft_p" \
			--http-advertise "127.0.0.1:$http_p" \
			--mgmt-advertise "127.0.0.1:$mgmt" \
			--no-mdns > "$P/head$idx.log" 2>&1 &
	fi
	pid=$!
	case "$idx" in
		1) h1_pid=$pid ;;
		2) h2_pid=$pid ;;
		3) h3_pid=$pid ;;
	esac
}

wait_head_pub() {
	idx=$1
	hstate=$(router_head_state "$idx")
	pub_file=$hstate/head.pub
	i=0
	while [ "$i" -lt 100 ]; do
		if [ -s "$pub_file" ]; then
			pk=$(tr -d ' \t\r\n' < "$pub_file")
			if [ "${#pk}" -eq 64 ]; then
				return 0
			fi
		fi
		i=$((i + 1))
		sleep 0.1
	done
	fail "head$idx did not write $pub_file"
}

wait_http_ready() {
	idx=$1
	base=$(node_http "$idx")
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
	fail "head$idx HTTP endpoints never became ready ($base)"
}

start_wire() {
	idx=$1
	rdir=$(router_dir "$idx")
	sock=$(router_sock "$idx")
	hstate=$(router_head_state "$idx")
	nid=$(node_id_of "$idx")
	mgmt=$(node_mgmt_port "$idx")
	http_p=$(node_http_port "$idx")
	raft_p=$(node_raft_port "$idx")
	HW_PREFIX="$rdir" \
		HW_MEMTOTAL_KB=262144 \
		HW_MEMAVAILABLE_KB=131072 \
		HW_HEAD_STATE_DIR="$hstate" \
		HW_HEAD_NODE_ID="$nid" \
		HW_HEAD_RAFT_ADDR="127.0.0.1:$raft_p" \
		HW_HEAD_MGMT_ENDPOINT="127.0.0.1:$mgmt" \
		HW_HEAD_HTTP_ADDR="127.0.0.1:$http_p" \
		"$P/headwire" -B > "$P/wire$idx-agent.log" 2>&1 &
	echo "$!" > "$rdir/headwire.pid"

	i=0
	until ubus -s "$sock" list headwire.device >/dev/null 2>&1 \
		&& ubus -s "$sock" list headwire.safety >/dev/null 2>&1 \
		&& ubus -s "$sock" list headwire.upgrade >/dev/null 2>&1; do
		i=$((i + 1))
		[ "$i" -gt 80 ] && fail "unified headwire for r$idx never registered ubus objects"
		sleep 0.1
	done

	info=$(ubus -s "$sock" call headwire.device info 2>/dev/null || true)
	# shellcheck disable=SC2016
	printf '%s\n' "$info" | jq -e --argjson nid "$nid" \
		'.head_capable == true and .head_node_id == $nid' >/dev/null 2>&1 \
		|| fail "r$idx headwire.device info missing head_capable or head_node_id=$nid (got: $info)"
}

report_and_approve_wire() {
	leader_idx=$1
	joiner_idx=$2
	pub_hex=$3
	reported_by=$4
	wstate=$(router_wire_state "$joiner_idx")
	raft_p=$(node_raft_port "$leader_idx")
	base=$(node_http "$leader_idx")

	pub_arr=$(od -An -tu1 -v "$wstate/identity/static.pub" | awk '{for (i = 1; i <= NF; i++) printf "%s%s", (n++ ? "," : ""), $i} END {print ""}')
	code=$(http_post_status "http://127.0.0.1:$raft_p/raft/forward" \
		"{\"ReportPendingWire\":{\"pubkey\":[$pub_arr],\"reported_by\":\"$reported_by\",\"observed_port\":\"lan1\"}}")
	[ "$code" = "200" ] || fail "ReportPendingWire for r$joiner_idx returned HTTP $code: $(cat "$P/resp.body")"
	jq -e '.Ok == "Ok"' < "$P/resp.body" >/dev/null 2>&1 \
		|| fail "ReportPendingWire for r$joiner_idx failed: $(cat "$P/resp.body")"

	fab=$(curl -sf "$base/api/fabric" 2>/dev/null || true)
	# shellcheck disable=SC2016
	wid=$(printf '%s\n' "$fab" | jq -r --arg pk "$pub_hex" '.pending[] | select(.pubkey == $pk) | .wire_id' | head -n 1)
	[ "${#wid}" -eq 12 ] || fail "could not find pending wire_id for r$joiner_idx in /api/fabric (got: $fab)"

	code=$(http_post_status "$base/api/wires/approve" "{\"wire_id\":\"$wid\"}")
	[ "$code" = "200" ] || fail "POST /api/wires/approve for $wid returned HTTP $code: $(cat "$P/resp.body")"

	case "$joiner_idx" in
		2) w2_id=$wid ;;
		3) w3_id=$wid ;;
	esac
}

wait_cluster_membership() {
	idxs=$1
	want_voters=$2
	want_learners=$3
	i=0
	last=''
	while [ "$i" -lt 200 ]; do
		ok=1
		for idx in $idxs; do
			base=$(node_http "$idx")
			last=$(curl -sf "$base/api/cluster" 2>/dev/null || true)
			# shellcheck disable=SC2016
			if [ -z "$last" ] || ! printf '%s\n' "$last" | jq -e \
				--argjson v "$want_voters" --argjson l "$want_learners" \
				'(.voters | sort) == $v and (.learners | sort) == $l' >/dev/null 2>&1; then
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
	fail "timed out waiting for voters=$want_voters learners=$want_learners on head(s) [$idxs] (last: $last)"
}

wait_wire_connected() {
	head_idx=$1
	wid=$2
	base=$(node_http "$head_idx")
	i=0
	last=''
	while [ "$i" -lt 200 ]; do
		last=$(curl -sf "$base/api/status" 2>/dev/null || true)
		# shellcheck disable=SC2016
		if [ -n "$last" ] && printf '%s\n' "$last" | jq -e --arg wid "$wid" '(.connected_wires | index($wid)) != null' >/dev/null 2>&1; then
			return 0
		fi
		i=$((i + 1))
		sleep 0.1
	done
	fail "timed out waiting for wire $wid on head$head_idx (last status: $last)"
}

wait_upgrade_completed() {
	base=$1
	run_id=$2
	i=0
	body=''
	while [ "$i" -lt 120 ]; do
		body=$(curl -sf "$base/api/upgrades/$run_id" 2>/dev/null || true)
		if [ -n "$body" ]; then
			cur=$(printf '%s\n' "$body" | jq -r '.state // empty')
			if [ "$cur" = "completed" ]; then
				return 0
			fi
			case "$cur" in
				halted|aborted)
					fail "upgrade run $run_id reached unexpected terminal state '$cur': $body"
					;;
			esac
		fi
		i=$((i + 1))
		sleep 0.5
	done
	fail "timed out waiting for upgrade run $run_id to complete (last body: $body)"
}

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
if [ -n "${HWTEST_COSIGN_BIN:-}" ] && [ -x "$HWTEST_COSIGN_BIN" ]; then
	cp "$HWTEST_COSIGN_BIN" "$P/hwtest-cosign"
else
	need_build=1
fi
if [ "$need_build" -eq 1 ]; then
	echo "== building head, unified headwire, and hwtest-cosign"
	cargo build --manifest-path "$repo/Cargo.toml" \
		-p head --bin head \
		-p headwire --bin headwire --bin hwtest-cosign >/dev/null
	target_dir="${CARGO_TARGET_DIR:-$repo/target}/debug"
	[ -x "$P/head" ] || cp "$target_dir/head" "$P/head"
	[ -x "$P/headwire" ] || cp "$target_dir/headwire" "$P/headwire"
	[ -x "$P/hwtest-cosign" ] || cp "$target_dir/hwtest-cosign" "$P/hwtest-cosign"
fi

base_port=$((28000 + ($$ % 16000)))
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

w1_pub=''; w2_pub=''; w3_pub=''
w1_id=''; w2_id=''; w3_id=''
node1=''; node2=''; node3=''

mkdir -p "$P/src"
setup_router_dir 1
setup_router_dir 2
setup_router_dir 3

echo "== Router 1: founding co-hosted HEAD + WIRE"
start_ubusd 1
gen_wire_identity 1

r1_head_state=$(router_head_state 1)
r1_wire_state=$(router_wire_state 1)
"$P/head" bootstrap --state "$r1_head_state" --site test-site \
	--endpoint "127.0.0.1:$h1_mgmt" --mgmt-vlan 99 > "$r1_wire_state/bootstrap.json"
w1_id=$("$P/head" registry add-pending --state "$r1_head_state" --site test-site --pubkey "$w1_pub" | jq -r '.wire_id')
[ "${#w1_id}" -eq 12 ] || fail "unexpected wire1 id: $w1_id"
"$P/head" registry approve --state "$r1_head_state" --site test-site --wire "$w1_id" >/dev/null

start_head 1 bootstrap
wait_head_pub 1
wait_http_ready 1
start_wire 1
wait_wire_connected 1 "$w1_id"

echo "== Router 2 & Router 3: auto-assimilate into 3-voter HA quorum"
gen_wire_identity 2
start_head 2 join
wait_head_pub 2
wait_http_ready 2
cp "$r1_wire_state/bootstrap.json" "$(router_wire_state 2)/bootstrap.json"
start_ubusd 2
start_wire 2
report_and_approve_wire 1 2 "$w2_pub" "$w1_id"
wait_cluster_membership "1" "[$node1]" "[$node2]"

gen_wire_identity 3
start_head 3 join
wait_head_pub 3
wait_http_ready 3
cp "$r1_wire_state/bootstrap.json" "$(router_wire_state 3)/bootstrap.json"
start_ubusd 3
start_wire 3
report_and_approve_wire 1 3 "$w3_pub" "$w1_id"

want_v3=$(printf '%s\n%s\n%s\n' "$node1" "$node2" "$node3" | jq -sc 'sort')
wait_cluster_membership "1 2 3" "$want_v3" "[]"
for h in 1 2 3; do
	wait_wire_connected "$h" "$w1_id"
	wait_wire_connected "$h" "$w2_id"
	wait_wire_connected "$h" "$w3_id"
done
echo "== 3-voter quorum formed: head1=$node1 (leader), head2=$node2, head3=$node3"

echo "== building and signing synthetic 300 KiB sysupgrade image (glinet,gl-mt3000 25.12.7)"
fw_img="$P/src/test-sysupgrade.bin"
fw_meta='{"metadata_version":1,"supported_devices":["glinet,gl-mt3000"],"version":{"version":"25.12.7"}}'
fw_meta_len=${#fw_meta}
fw_total=$((fw_meta_len + 16))
fw_b2=$(((fw_total >> 8) & 255))
fw_b3=$((fw_total & 255))
{
	dd if=/dev/zero bs=1024 count=300 2>/dev/null
	printf '%s' "$fw_meta"
	# 16-byte fwimage_trailer: magic("FWx0"), crc32(0), type(1=INFO), pad(0,0,0), size(BE u32)
	printf 'FWx0\000\000\000\000\001\000\000\000\000\000'
	printf '%b' "\\$(printf '%03o' "$fw_b2")\\$(printf '%03o' "$fw_b3")"
} > "$fw_img"
fw_sha=$(sha256sum "$fw_img" | awk '{print $1}')

"$P/hwtest-cosign" "$fw_img" "$P/src/cosign.pub" "$fw_img.sigstore.json"
for idx in 1 2 3; do
	cp "$P/src/cosign.pub" "$(router_wire_state "$idx")/cosign.pub"
done
install_mock_sysupgrade 1 "$w1_id"
install_mock_sysupgrade 2 "$w2_id"
install_mock_sysupgrade 3 "$w3_id"
cosign_pub_json=$(jq -Rs . < "$P/src/cosign.pub")

upgrade_req="$P/upgrade-req.json"
cat > "$upgrade_req" <<EOF
{
  "target_release": "25.12.7",
  "cosign_pub_pem": $cosign_pub_json,
  "health_gate_secs": 2,
  "reconnect_timeout_secs": 30,
  "local_images": {
    "default": {
      "path": "$fw_img",
      "sha256": "$fw_sha",
      "bundle_path": "$fw_img.sigstore.json"
    }
  }
}
EOF

echo "== verifying follower head2 refuses POST /api/upgrades/start with HTTP 503"
follower_code=$(http_post_file_status "$h2_http/api/upgrades/start" "$upgrade_req")
[ "$follower_code" = "503" ] \
	|| fail "expected HTTP 503 starting upgrade on follower head2, got $follower_code: $(cat "$P/resp.body")"
[ ! -s "$flash_order" ] || fail "sysupgrade ran after follower start refusal"

echo "== starting cluster rolling upgrade on leader head1"
start_code=$(http_post_file_status "$h1_http/api/upgrades/start" "$upgrade_req")
[ "$start_code" = "202" ] \
	|| fail "expected HTTP 202 starting upgrade on leader head1, got $start_code: $(cat "$P/resp.body")"
run_id=$(jq -r '.run_id // empty' < "$P/resp.body")
[ -n "$run_id" ] || fail "missing run_id in upgrade start response: $(cat "$P/resp.body")"

echo "== verifying serial HEAD wave plan (follower, follower, leader)"
plan_body=$(curl -sf "$h1_http/api/upgrades/$run_id")
# shellcheck disable=SC2016
printf '%s\n' "$plan_body" | jq -e --arg w1 "$w1_id" --arg w2 "$w2_id" --arg w3 "$w3_id" '
	(.plan_json | fromjson) as $p |
	($p | length) == 3
	and ($p[0].wire_ids | length) == 1
	and $p[0].head_role == "follower"
	and ($p[1].wire_ids | length) == 1
	and $p[1].head_role == "follower"
	and ([$p[0].wire_ids[0], $p[1].wire_ids[0]] | sort) == ([$w2, $w3] | sort)
	and $p[2].wire_ids == [$w1]
	and $p[2].head_role == "leader"
' >/dev/null || fail "unexpected wave plan for $run_id: $plan_body"

echo "== waiting for upgrade run $run_id to complete on head1"
wait_upgrade_completed "$h1_http" "$run_id"

echo "== verifying exact flash order (followers first, leader last)"
[ -f "$flash_order" ] || fail "flash_order.log was not created"
line_count=$(wc -l < "$flash_order" | tr -d ' ')
[ "$line_count" -eq 3 ] || fail "expected 3 lines in flash_order.log, got $line_count: $(cat "$flash_order")"
f1=$(sed -n '1p' "$flash_order")
f2=$(sed -n '2p' "$flash_order")
f3=$(sed -n '3p' "$flash_order")
case "$f1:$f2" in
	"$w2_id:$w3_id"|"$w3_id:$w2_id") ;;
	*) fail "expected first two flashed wires to be {$w2_id, $w3_id}, got '$f1' then '$f2'" ;;
esac
[ "$f3" = "$w1_id" ] || fail "expected final flashed wire to be leader $w1_id, got '$f3'"

echo "== verifying graceful leader step-down transferred leadership away from head1"
c1=$(curl -sf "$h1_http/api/cluster")
c2=$(curl -sf "$h2_http/api/cluster")
c3=$(curl -sf "$h3_http/api/cluster")
# shellcheck disable=SC2016
printf '%s\n' "$c1" | jq -e --argjson n1 "$node1" \
	'.is_leader == false and .leader_id != null and .leader_id != $n1' >/dev/null \
	|| fail "head1 did not step down cleanly: $c1"
new_leader=$(printf '%s\n' "$c1" | jq -r '.leader_id')
case "$new_leader" in
	"$node2"|"$node3") ;;
	*) fail "unexpected new leader_id $new_leader (want $node2 or $node3): $c1" ;;
esac
# shellcheck disable=SC2016
printf '%s\n' "$c2" | jq -e --argjson l "$new_leader" --argjson n2 "$node2" \
	'.leader_id == $l and .is_leader == ($l == $n2)' >/dev/null \
	|| fail "head2 disagrees on new leader $new_leader: $c2"
# shellcheck disable=SC2016
printf '%s\n' "$c3" | jq -e --argjson l "$new_leader" --argjson n3 "$node3" \
	'.leader_id == $l and .is_leader == ($l == $n3)' >/dev/null \
	|| fail "head3 disagrees on new leader $new_leader: $c3"
echo "== flash order: $f1 -> $f2 -> $f3; leadership transferred from $node1 to $new_leader"

echo "== CLUSTER ROLLING UPGRADE E2E OK"
