#!/bin/sh
# End-to-end host integration test for Phase 6 cosign-verified depth-ordered
# upgrades and observability (§8, §9): real head serve, three real ubusd
# instances, three unified headwire daemons, and three headwire-fabric daemons
# (--sim-bus) wired in a 3-level chain (gw -> mid -> leaf).
#
# Run from the repo root inside the dev shell:
#   nix develop --command sh test/phase6/run.sh
set -eu

repo=$(cd "$(dirname "$0")/../.." && pwd)
P=$(mktemp -d)
head_state=$P/head-state
sim_dir=$P/sim
gw_dir=$P/gw
mid_dir=$P/mid
leaf_dir=$P/leaf
gw_sock=$gw_dir/var/run/ubus/ubus.sock
mid_sock=$mid_dir/var/run/ubus/ubus.sock
leaf_sock=$leaf_dir/var/run/ubus/ubus.sock
flash_order=$P/flash_order.log

ubusd_gw_pid=''
ubusd_mid_pid=''
ubusd_leaf_pid=''
head_pid=''
gw_fabric_pid=''
mid_fabric_pid=''
leaf_fabric_pid=''

kill_pidfile() {
	pf=$1
	if [ -f "$pf" ]; then
		pid=$(cat "$pf" 2>/dev/null || true)
		[ -n "$pid" ] && kill "$pid" 2>/dev/null || true
	fi
}

cleanup() {
	kill_pidfile "$gw_dir/headwire.pid"
	kill_pidfile "$mid_dir/headwire.pid"
	kill_pidfile "$leaf_dir/headwire.pid"
	for p in \
		"$gw_fabric_pid" "$mid_fabric_pid" "$leaf_fabric_pid" \
		"$head_pid" \
		"$ubusd_gw_pid" "$ubusd_mid_pid" "$ubusd_leaf_pid"
	do
		[ -n "$p" ] && kill "$p" 2>/dev/null || true
	done
	rm -rf "$P"
}
trap cleanup EXIT INT TERM

fail() {
	echo "FAIL: $*" >&2
	for f in \
		head.log \
		gw-agent.log gw-fabric.log \
		mid-agent.log mid-fabric.log \
		leaf-agent.log leaf-fabric.log
	do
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

write_links() {
	cat > "$sim_dir/links.json.tmp"
	mv "$sim_dir/links.json.tmp" "$sim_dir/links.json"
}

write_headwire_uci() {
	out=$1
	cat > "$out" <<EOF
config headwire 'main'
	option site_id 'test-site'
	option mgmt_vlan '99'
	option adoption 'open'
	list vlan '10'
EOF
}

setup_wire_root() {
	label=$1
	d=$2
	wan_up=$3
	mkdir -p "$d/etc/headwire/identity" "$d/etc/config" "$d/proc" \
		"$d/var/run/ubus" "$d/var/run/headwire" "$d/sbin" "$d/bin" \
		"$d/tmp/sysinfo"
	ln -s "$(command -v tar)" "$d/bin/tar"
	ln -s "$(command -v rm)" "$d/bin/rm"

	# 256 MiB RAM total, 128 MiB available: eligible for gateway/parent, above §9 8 MiB floor.
	printf 'MemTotal:       262144 kB\nMemAvailable:   131072 kB\n' > "$d/proc/meminfo"
	printf 'glinet,gl-mt3000\n' > "$d/tmp/sysinfo/board_name"
	printf "DISTRIB_ID='OpenWrt'\nDISTRIB_RELEASE='25.12.6'\nDISTRIB_TARGET='mediatek/filogic'\n" \
		> "$d/etc/openwrt_release"
	printf '%s\n' "$wan_up" > "$d/var/run/headwire.wan_up"

	cat > "$d/sbin/headwire-apply" <<EOF
#!/bin/sh
running="$d/etc/headwire/config/running/config"
target="$d/etc/config"
[ -d "\$running" ] || exit 1
for existing in "\$target"/*; do
	[ -f "\$existing" ] || continue
	name=\$(basename "\$existing")
	[ -f "\$running/\$name" ] || rm -f "\$existing"
done
for src in "\$running"/*; do
	[ -f "\$src" ] || continue
	cp "\$src" "\$target/\$(basename "\$src")" || exit 1
done
ubus -s "$d/var/run/ubus/ubus.sock" call headwire.fabric reload '{}' >/dev/null 2>&1 || true
echo apply >> "$d/applied"
EOF
	for hook in headwire-promote headwire-demote headwire-degrade; do
		cat > "$d/sbin/$hook" <<EOF
#!/bin/sh
echo $hook >> "$d/$hook.log"
EOF
	done

	cat > "$d/sbin/sysupgrade" <<EOF
#!/bin/sh
set -eu
[ "\${1:-}" != "-n" ] || exit 2
[ -n "\${1:-}" ] && [ -f "\$1" ] || exit 2
printf '%s\n' "$label" >> "$flash_order"
printf "DISTRIB_ID='OpenWrt'\nDISTRIB_RELEASE='25.12.7'\nDISTRIB_TARGET='mediatek/filogic'\n" \
	> "$d/etc/openwrt_release"
(
	sleep 0.2
	old_pid=\$(cat "$d/headwire.pid" 2>/dev/null || true)
	if [ -n "\$old_pid" ]; then
		kill "\$old_pid" 2>/dev/null || true
		j=0
		while kill -0 "\$old_pid" 2>/dev/null && [ "\$j" -lt 100 ]; do
			j=\$((j + 1))
			sleep 0.05
		done
	fi
	HW_PREFIX="$d" HW_MEMTOTAL_KB=262144 HW_MEMAVAILABLE_KB=131072 \
		"$P/headwire" -B >> "$P/$label-agent.log" 2>&1 &
	echo "\$!" > "$d/headwire.pid"
) </dev/null >/dev/null 2>&1 &
exit 0
EOF

	chmod +x "$d/sbin/headwire-apply" "$d/sbin/headwire-promote" \
		"$d/sbin/headwire-demote" "$d/sbin/headwire-degrade" \
		"$d/sbin/sysupgrade"

	write_headwire_uci "$d/etc/config/headwire"
}

wait_ubus_jq() {
	sock=$1
	obj=$2
	desc=$3
	shift 3
	i=0
	st=''
	while [ "$i" -lt 200 ]; do
		st=$(ubus -s "$sock" call "$obj" status 2>/dev/null || true)
		if [ -n "$st" ] && printf '%s\n' "$st" | jq -e "$@" >/dev/null 2>&1; then
			return 0
		fi
		i=$((i + 1))
		sleep 0.1
	done
	fail "timed out waiting for $desc (last $obj status: $st)"
}

wait_upgrade_state() {
	run_id=$1
	want=$2
	desc=$3
	i=0
	body=''
	while [ "$i" -lt 180 ]; do
		body=$(curl -sf "$api_base/api/upgrades/$run_id" 2>/dev/null || true)
		if [ -n "$body" ]; then
			cur=$(printf '%s\n' "$body" | jq -r '.state // empty')
			if [ "$cur" = "$want" ]; then
				return 0
			fi
			case "$cur" in
				halted|aborted|completed)
					fail "$desc reached unexpected terminal state '$cur': $body"
					;;
			esac
		fi
		i=$((i + 1))
		sleep 0.5
	done
	fail "timed out waiting for $desc (last body: $body)"
}

mkdir -p "$sim_dir" "$P/src"
setup_wire_root gw "$gw_dir" 1
setup_wire_root mid "$mid_dir" 0
setup_wire_root leaf "$leaf_dir" 0

echo "== building head, headwire, hwtest-cosign, and headwire-fabric"
cargo build --manifest-path "$repo/Cargo.toml" \
	-p head --bin head \
	-p headwire --bin headwire --bin hwtest-cosign \
	-p headwire-fabric --bin headwire-fabric >/dev/null
target_dir="${CARGO_TARGET_DIR:-$repo/target}/debug"
cp "$target_dir/head" "$P/head"
cp "$target_dir/headwire" "$P/headwire"
cp "$target_dir/hwtest-cosign" "$P/hwtest-cosign"
cp "$target_dir/headwire-fabric" "$P/headwire-fabric"

echo "== starting ubusd instances for gw, mid, and leaf"
ubusd -s "$gw_sock" >/dev/null 2>&1 &
ubusd_gw_pid=$!
ubusd -s "$mid_sock" >/dev/null 2>&1 &
ubusd_mid_pid=$!
ubusd -s "$leaf_sock" >/dev/null 2>&1 &
ubusd_leaf_pid=$!
i=0
while [ ! -S "$gw_sock" ] || [ ! -S "$mid_sock" ] || [ ! -S "$leaf_sock" ]; do
	i=$((i + 1))
	[ "$i" -gt 50 ] && fail "ubusd instances never came up"
	sleep 0.1
done

echo "== generating identities for gw, mid, and leaf"
for d in "$gw_dir" "$mid_dir" "$leaf_dir"; do
	"$P/headwire" --agent-only -d "$d/etc/headwire" -b "$P/missing.json" -B >/dev/null 2>&1 || true
	[ -s "$d/etc/headwire/identity/static.pub" ] || fail "static.pub missing in $d"
done
gw_pub=$(od -An -tx1 -v "$gw_dir/etc/headwire/identity/static.pub" | tr -d ' \n')
mid_pub=$(od -An -tx1 -v "$mid_dir/etc/headwire/identity/static.pub" | tr -d ' \n')
leaf_pub=$(od -An -tx1 -v "$leaf_dir/etc/headwire/identity/static.pub" | tr -d ' \n')

mgmt_port=$((24000 + ($$ % 16000)))
http_port=$((mgmt_port + 1))
api_base="http://127.0.0.1:$http_port"

echo "== bootstrapping HEAD and enrolling gw, mid, and leaf"
"$P/head" bootstrap --state "$head_state" --site test-site \
	--endpoint "127.0.0.1:$mgmt_port" --mgmt-vlan 99 > "$gw_dir/etc/headwire/bootstrap.json"
cp "$gw_dir/etc/headwire/bootstrap.json" "$mid_dir/etc/headwire/bootstrap.json"
cp "$gw_dir/etc/headwire/bootstrap.json" "$leaf_dir/etc/headwire/bootstrap.json"

gw_id=$("$P/head" registry add-pending --state "$head_state" --site test-site --pubkey "$gw_pub" | jq -r '.wire_id')
mid_id=$("$P/head" registry add-pending --state "$head_state" --site test-site --pubkey "$mid_pub" | jq -r '.wire_id')
leaf_id=$("$P/head" registry add-pending --state "$head_state" --site test-site --pubkey "$leaf_pub" | jq -r '.wire_id')
"$P/head" registry approve --state "$head_state" --site test-site --wire "$gw_id" >/dev/null
"$P/head" registry approve --state "$head_state" --site test-site --wire "$mid_id" >/dev/null
"$P/head" registry approve --state "$head_state" --site test-site --wire "$leaf_id" >/dev/null

cat > "$P/intent1.json" <<EOF
{
  "site": {
    "site_id": "test-site",
    "name": "Phase6Test",
    "domain": "test",
    "country": "US",
    "mgmt_vlan": 99,
    "meshing": false,
    "adoption": "open"
  },
  "vlans": [
    { "id": 10, "name": "lan" }
  ],
  "zones": [],
  "ssids": [],
  "port_profiles": [],
  "wires": [
    { "wire_id": "$gw_id", "pubkey": "$gw_pub", "name": "gw", "wan_port": "eth1" },
    { "wire_id": "$mid_id", "pubkey": "$mid_pub", "name": "mid" },
    { "wire_id": "$leaf_id", "pubkey": "$leaf_pub", "name": "leaf" }
  ]
}
EOF
"$P/head" intent propose --state "$head_state" --file "$P/intent1.json" >/dev/null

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

write_links <<EOF
{
  "links": [
    { "a": "$gw_id:lan1", "b": "$mid_id:lan1", "up": true },
    { "a": "$mid_id:lan2", "b": "$leaf_id:lan1", "up": true }
  ]
}
EOF

echo "== starting headwire-fabric on gw, mid, and leaf"
HW_PREFIX="$gw_dir" HW_FABRIC_FAST_TIMERS=1 \
	"$P/headwire-fabric" --ports lan1,lan2 --sim-bus "$sim_dir" > "$P/gw-fabric.log" 2>&1 &
gw_fabric_pid=$!
HW_PREFIX="$mid_dir" HW_FABRIC_FAST_TIMERS=1 \
	"$P/headwire-fabric" --ports lan1,lan2 --sim-bus "$sim_dir" > "$P/mid-fabric.log" 2>&1 &
mid_fabric_pid=$!
HW_PREFIX="$leaf_dir" HW_FABRIC_FAST_TIMERS=1 \
	"$P/headwire-fabric" --ports lan1,lan2 --sim-bus "$sim_dir" > "$P/leaf-fabric.log" 2>&1 &
leaf_fabric_pid=$!

i=0
until ubus -s "$gw_sock" list headwire.fabric >/dev/null 2>&1 \
	&& ubus -s "$mid_sock" list headwire.fabric >/dev/null 2>&1 \
	&& ubus -s "$leaf_sock" list headwire.fabric >/dev/null 2>&1; do
	i=$((i + 1))
	[ "$i" -gt 80 ] && fail "headwire-fabric never registered ubus objects"
	sleep 0.1
done

echo "== starting unified headwire agents on gw, mid, and leaf"
HW_PREFIX="$gw_dir" HW_MEMTOTAL_KB=262144 HW_MEMAVAILABLE_KB=131072 \
	"$P/headwire" -B > "$P/gw-agent.log" 2>&1 &
echo "$!" > "$gw_dir/headwire.pid"
HW_PREFIX="$mid_dir" HW_MEMTOTAL_KB=262144 HW_MEMAVAILABLE_KB=131072 \
	"$P/headwire" -B > "$P/mid-agent.log" 2>&1 &
echo "$!" > "$mid_dir/headwire.pid"
HW_PREFIX="$leaf_dir" HW_MEMTOTAL_KB=262144 HW_MEMAVAILABLE_KB=131072 \
	"$P/headwire" -B > "$P/leaf-agent.log" 2>&1 &
echo "$!" > "$leaf_dir/headwire.pid"

echo "== (a) verifying gen 1 and 3-level tree convergence (gw -> mid -> leaf)"
wait_ubus_jq "$gw_sock" headwire.safety "gw generation 1 converged" \
	'.generation == 1 and .confirm_pending == false'
wait_ubus_jq "$mid_sock" headwire.safety "mid generation 1 converged" \
	'.generation == 1 and .confirm_pending == false'
wait_ubus_jq "$leaf_sock" headwire.safety "leaf generation 1 converged" \
	'.generation == 1 and .confirm_pending == false'

# shellcheck disable=SC2016
wait_ubus_jq "$gw_sock" headwire.fabric "gw elected root at hop 0" \
	'.is_root == true and .hop_count == 0 and .parent_id == null'
# shellcheck disable=SC2016
wait_ubus_jq "$mid_sock" headwire.fabric "mid converged at hop 1 under gw" \
	--arg gw "$gw_id" '.is_root == false and .hop_count == 1 and .parent_id == $gw'
# shellcheck disable=SC2016
wait_ubus_jq "$leaf_sock" headwire.fabric "leaf converged at hop 2 under mid" \
	--arg mid "$mid_id" '.is_root == false and .hop_count == 2 and .parent_id == $mid'

echo "== building and signing synthetic 300 KiB sysupgrade image (glinet,gl-mt3000 25.12.7)"
fw_img="$P/src/test-sysupgrade.bin"
fw_meta='{"metadata_version":1,"supported_devices":["glinet,gl-mt3000"],"version":{"version":"25.12.7"}}'
fw_meta_len=${#fw_meta}
fw_total=$((fw_meta_len + 16))
fw_b2=$(((fw_total >> 8) & 255))
fw_b3=$((fw_total & 255))
{
	# Exceed 256 KiB so chunked Noise/ubus staging sends multiple stage_chunk calls.
	dd if=/dev/zero bs=1024 count=300 2>/dev/null
	printf '%s' "$fw_meta"
	# 16-byte fwimage_trailer: magic("FWx0"), crc32(0), type(1=INFO), pad(0,0,0), size(BE u32)
	printf 'FWx0\000\000\000\000\001\000\000\000\000\000'
	printf '%b' "\\$(printf '%03o' "$fw_b2")\\$(printf '%03o' "$fw_b3")"
} > "$fw_img"
fw_sha=$(sha256sum "$fw_img" | awk '{print $1}')

"$P/hwtest-cosign" "$fw_img" "$P/src/cosign.pub" "$fw_img.sigstore.json"
"$P/hwtest-cosign" "$fw_img" "$P/src/bad-cosign.pub" "$fw_img.bad.sigstore.json"
cp "$P/src/cosign.pub" "$gw_dir/etc/headwire/cosign.pub"
cp "$P/src/cosign.pub" "$mid_dir/etc/headwire/cosign.pub"
cp "$P/src/cosign.pub" "$leaf_dir/etc/headwire/cosign.pub"
cosign_pub_json=$(jq -Rs . < "$P/src/cosign.pub")

echo "== (b) verifying invalid cosign bundle halts before touching any WIRE"
bad_req="$P/upgrade-bad.json"
cat > "$bad_req" <<EOF
{
  "target_release": "25.12.7",
  "cosign_pub_pem": $cosign_pub_json,
  "health_gate_secs": 2,
  "reconnect_timeout_secs": 30,
  "local_images": {
    "default": {
      "path": "$fw_img",
      "sha256": "$fw_sha",
      "bundle_path": "$fw_img.bad.sigstore.json"
    }
  }
}
EOF
bad_resp=$(curl -sf -w '\n%{http_code}' -X POST -H 'Content-Type: application/json' \
	--data-binary "@$bad_req" "$api_base/api/upgrades/start")
bad_code=$(printf '%s\n' "$bad_resp" | tail -n1)
bad_body=$(printf '%s\n' "$bad_resp" | sed '$d')
[ "$bad_code" = "202" ] || fail "expected HTTP 202 for bad upgrade start, got $bad_code: $bad_body"
bad_run_id=$(printf '%s\n' "$bad_body" | jq -r '.run_id // empty')
[ -n "$bad_run_id" ] || fail "missing run_id in bad upgrade response: $bad_body"
wait_upgrade_state "$bad_run_id" halted "invalid cosign upgrade run"
[ ! -s "$flash_order" ] || fail "sysupgrade was invoked despite invalid cosign bundle"

echo "== (c) running depth-ordered rolling upgrade (leaf -> mid -> gw)"
good_req="$P/upgrade-good.json"
cat > "$good_req" <<EOF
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
good_resp=$(curl -sf -w '\n%{http_code}' -X POST -H 'Content-Type: application/json' \
	--data-binary "@$good_req" "$api_base/api/upgrades/start")
good_code=$(printf '%s\n' "$good_resp" | tail -n1)
good_body=$(printf '%s\n' "$good_resp" | sed '$d')
[ "$good_code" = "202" ] || fail "expected HTTP 202 for valid upgrade start, got $good_code: $good_body"
good_run_id=$(printf '%s\n' "$good_body" | jq -r '.run_id // empty')
[ -n "$good_run_id" ] || fail "missing run_id in valid upgrade response: $good_body"
wait_upgrade_state "$good_run_id" completed "valid rolling upgrade run"

got_order=$(tr '\n' ' ' < "$flash_order" | sed 's/ $//')
[ "$got_order" = "leaf mid gw" ] || fail "unexpected flash order: '$got_order' (want 'leaf mid gw')"

tel_after=$(curl -sf "$api_base/api/telemetry?collect=true")
# shellcheck disable=SC2016
printf '%s\n' "$tel_after" | jq -e --arg gw "$gw_id" --arg mid "$mid_id" --arg leaf "$leaf_id" '
	(.snapshots | length == 3)
	and all(.snapshots[]; (.wire_id == $gw or .wire_id == $mid or .wire_id == $leaf)
		and ((.firmware_version // "") | contains("25.12.7")))
' >/dev/null || fail "not all WIREs reported firmware_version 25.12.7: $tel_after"

echo "== (d) injecting OOM, RSTP TC, and config drift on mid; checking alerts & /metrics"
printf 'Out of memory: Killed process 4242 (dnsmasq)\n' > "$mid_dir/var/run/headwire.oom_log"
printf '3\n' > "$mid_dir/var/run/headwire.rstp_tc"
[ -f "$mid_dir/etc/config/network" ] || fail "mid missing etc/config/network"
printf '\n# manual drift\n' >> "$mid_dir/etc/config/network"

curl -sf "$api_base/api/telemetry?collect=true" >/dev/null
alerts_json=$(curl -sf "$api_base/api/alerts")
# shellcheck disable=SC2016
printf '%s\n' "$alerts_json" | jq -e --arg mid "$mid_id" '
	any(.alerts[]; .wire_id == $mid and .kind == "oom_kill" and (.message | contains("dnsmasq")))
	and any(.alerts[]; .wire_id == $mid and .kind == "rstp_topology_change")
	and any(.alerts[]; .wire_id == $mid and .kind == "config_drift" and (.message | contains("config/network")))
' >/dev/null || fail "missing expected alerts for mid: $alerts_json"

metrics_body=$(curl -sf "$api_base/metrics")
for m in \
	headwire_oom_kills_total \
	headwire_rstp_topology_changes_total \
	headwire_config_drifted \
	headwire_alerts_active
do
	printf '%s\n' "$metrics_body" | grep -qF "$m" || fail "GET /metrics missing $m"
done
printf '%s\n' "$metrics_body" | grep -qF "headwire_oom_kills_total{wire_id=\"$mid_id\"} 1" \
	|| fail "GET /metrics missing mid oom kill count 1"
printf '%s\n' "$metrics_body" | grep -qF "headwire_rstp_topology_changes_total{wire_id=\"$mid_id\"} 3" \
	|| fail "GET /metrics missing mid rstp tc count 3"
printf '%s\n' "$metrics_body" | grep -qF "headwire_config_drifted{wire_id=\"$mid_id\"} 1" \
	|| fail "GET /metrics missing mid config_drifted 1"

curl -sf -X POST -H 'Content-Type: application/json' -d '{"all":true}' \
	"$api_base/api/alerts/ack" >/dev/null
acked_check=$(curl -sf "$api_base/api/alerts")
printf '%s\n' "$acked_check" | jq -e '(.alerts | length) == 0' >/dev/null \
	|| fail "unacknowledged alerts remain after ack all: $acked_check"

echo "== PHASE 6 UPGRADES & TELEMETRY E2E OK"
