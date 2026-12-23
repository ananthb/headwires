#!/bin/sh
# Hardware-rig driver for the Phase 8 §10 failure-injection harness.
#
# Minimum viable rig (doc/design.md §10): four WIREs, a smart PDU for power
# cycling, and a managed switch whose ports can be administratively downed via
# API to simulate cable failure.
#
# Required environment variables:
#   HW_RIG_PDU_CMD     Command template invoked with HW_RIG_ACTION (off|on|cycle)
#                      and HW_RIG_TARGET (<wire-name>) in the environment.
#   HW_RIG_SWITCH_CMD  Command template invoked with HW_RIG_ACTION (down|up)
#                      and HW_RIG_PORT (<switch-port>) in the environment.
#   HW_RIG_HEAD_URL    Base URL of the live HEAD HTTP API (e.g. http://127.0.0.1:8080).
#
# Optional topology environment variables:
#   HW_RIG_WIRED_WIRE    WIRE under test for cable-pull (default: wire-b)
#   HW_RIG_PARENT_WIRE   Parent WIRE for power-cut tests (default: wire-a)
#   HW_RIG_GW_WIRE       Primary gateway WIRE (default: wire-gw)
#   HW_RIG_WIRED_PORT    Switch port attached to HW_RIG_WIRED_WIRE (default: port2)
#   HW_RIG_PEER_PORT_A   First peer switch port for simultaneous pull (default: port3)
#   HW_RIG_PEER_PORT_B   Second peer switch port for simultaneous pull (default: port4)
#   HW_RIG_UNENROLLED_PORT Switch port attached to an unenrolled device (default: port5)
set -eu

repo=$(cd "$(dirname "$0")/../.." && pwd)
scenario_filter=''
metrics_path="${TMPDIR:-/tmp}/metrics.json"

usage() {
	cat <<'EOF'
Usage: test/harness/rig.sh [--scenario <name>] [--metrics <path>]

Hardware-rig driver invoked directly or via:
  test/harness/run.sh --driver rig [--scenario <name>] [--metrics <path>]

Required environment variables:
  HW_RIG_PDU_CMD      Smart PDU hook (receives HW_RIG_ACTION=off|on|cycle, HW_RIG_TARGET)
  HW_RIG_SWITCH_CMD   Managed switch hook (receives HW_RIG_ACTION=down|up, HW_RIG_PORT)
  HW_RIG_HEAD_URL     Live HEAD HTTP API URL (e.g. http://10.0.0.1:8080)
EOF
}

while [ "$#" -gt 0 ]; do
	case "$1" in
	--scenario)
		[ "$#" -ge 2 ] || { echo "ERROR: --scenario requires a value" >&2; exit 2; }
		scenario_filter=$2
		shift 2
		;;
	--metrics)
		[ "$#" -ge 2 ] || { echo "ERROR: --metrics requires a value" >&2; exit 2; }
		metrics_path=$2
		shift 2
		;;
	-h|--help)
		usage
		exit 0
		;;
	*)
		echo "ERROR: unknown argument: $1" >&2
		usage >&2
		exit 2
		;;
	esac
done

missing=''
for var in HW_RIG_PDU_CMD HW_RIG_SWITCH_CMD HW_RIG_HEAD_URL; do
	eval "val=\${$var:-}"
	if [ -z "$val" ]; then
		missing="$missing $var"
	fi
done

if [ -n "$missing" ]; then
	echo "ERROR: --driver rig requires hardware-rig environment variables:$missing" >&2
	echo >&2
	usage >&2
	exit 2
fi

if ! command -v curl >/dev/null 2>&1 || ! command -v jq >/dev/null 2>&1; then
	echo "ERROR: rig driver requires curl and jq in PATH" >&2
	exit 2
fi

# Preflight: confirm the live HEAD HTTP API responds before touching hardware.
head_url=${HW_RIG_HEAD_URL%/}
if ! curl -sf --max-time 5 "$head_url/api/status" >/dev/null 2>&1; then
	echo "ERROR: HEAD API preflight failed at $head_url/api/status" >&2
	exit 1
fi

wired_wire=${HW_RIG_WIRED_WIRE:-wire-b}
parent_wire=${HW_RIG_PARENT_WIRE:-wire-a}
gw_wire=${HW_RIG_GW_WIRE:-wire-gw}
wired_port=${HW_RIG_WIRED_PORT:-port2}
peer_port_a=${HW_RIG_PEER_PORT_A:-port3}
peer_port_b=${HW_RIG_PEER_PORT_B:-port4}
unenrolled_port=${HW_RIG_UNENROLLED_PORT:-port5}

now_ms() {
	ms=$(date +%s%3N 2>/dev/null || true)
	case "$ms" in
	''|*[!0-9]*)
		echo "$(( $(date +%s) * 1000 ))"
		;;
	*)
		echo "$ms"
		;;
	esac
}

pdu_cmd() {
	HW_RIG_ACTION=$1 HW_RIG_TARGET=$2 sh -c "$HW_RIG_PDU_CMD"
}

switch_cmd() {
	HW_RIG_ACTION=$1 HW_RIG_PORT=$2 sh -c "$HW_RIG_SWITCH_CMD"
}

fetch_rstp_tc() {
	val=$(curl -sf --max-time 5 "$head_url/metrics" 2>/dev/null \
		| awk '/^headwire_rstp_topology_changes_total(\{[^}]*\})?[[:space:]]+/ { sum += $2 } END { printf "%d", sum + 0 }' || true)
	case "$val" in
	''|*[!0-9]*) echo 0 ;;
	*) echo "$val" ;;
	esac
}

wait_api_jq() {
	url=$1
	timeout_s=$2
	shift 2
	i=0
	max=$((timeout_s * 5))
	while [ "$i" -lt "$max" ]; do
		body=$(curl -sf --max-time 5 "$url" 2>/dev/null || true)
		if [ -n "$body" ] && printf '%s\n' "$body" | jq -e "$@" >/dev/null 2>&1; then
			return 0
		fi
		i=$((i + 1))
		sleep 0.2
	done
	return 1
}

work_dir=$(mktemp -d)
trap 'rm -rf "$work_dir"' EXIT INT TERM
results_ndjson=$work_dir/results.ndjson
: > "$results_ndjson"

commit=$(git -C "$repo" rev-parse --short HEAD 2>/dev/null || echo unknown)
tc_start=$(fetch_rstp_tc)
failover_ms=0
parent_loss_ms=0
upgrade_wave_ms=0
passed=0
failed=0

run_rig_scenario() {
	name=$1
	start_ms=$(now_ms)
	status=pass
	case "$name" in
	cable-pull-failover)
		# shellcheck disable=SC2016
		jq_filter='any(.wires[]; .name == $w and .uplink_state == "wireless")'
		switch_cmd down "$wired_port" \
			&& wait_api_jq "$head_url/api/fabric" 30 --arg w "$wired_wire" "$jq_filter" \
			|| status=fail
		switch_cmd up "$wired_port" || true
		;;
	parent-power-cut)
		# shellcheck disable=SC2016
		jq_filter='all(.wires[]; .parent_name != $p)'
		pdu_cmd off "$parent_wire" \
			&& sleep 2 \
			&& wait_api_jq "$head_url/api/fabric" 60 --arg p "$parent_wire" "$jq_filter" \
			|| status=fail
		pdu_cmd on "$parent_wire" || true
		;;
	simultaneous-cable-pull-claim)
		switch_cmd down "$peer_port_a" && switch_cmd down "$peer_port_b" \
			&& wait_api_jq "$head_url/api/fabric" 30 \
				'[.wires[] | select(.uplink_state == "wireless")] | length == 1' \
			|| status=fail
		switch_cmd up "$peer_port_a" || true
		switch_cmd up "$peer_port_b" || true
		;;
	unenrolled-trunk-quarantine)
		switch_cmd down "$unenrolled_port" \
			&& sleep 1 \
			&& switch_cmd up "$unenrolled_port" \
			&& wait_api_jq "$head_url/api/fabric" 30 \
				'(.pending | length) >= 1' \
			|| status=fail
		;;
	gateway-power-cut-failover)
		# shellcheck disable=SC2016
		jq_filter='[.wires[] | select(.serving_dhcp == true and .name != $g)] | length == 1'
		pdu_cmd off "$gw_wire" \
			&& wait_api_jq "$head_url/api/fabric" 60 --arg g "$gw_wire" "$jq_filter" \
			|| status=fail
		pdu_cmd on "$gw_wire" || true
		;;
	*)
		echo "ERROR: rig scenario '$name' is not yet automated for live hardware (use --driver sim)" >&2
		status=fail
		;;
	esac
	end_ms=$(now_ms)
	dur=$((end_ms - start_ms))
	[ "$dur" -lt 0 ] && dur=0

	case "$name" in
	cable-pull-failover) failover_ms=$dur ;;
	parent-power-cut) parent_loss_ms=$dur ;;
	rolling-upgrade-wave-order) upgrade_wave_ms=$dur ;;
	esac

	if [ "$status" = pass ]; then
		passed=$((passed + 1))
	else
		failed=$((failed + 1))
	fi
	printf '%-36s %-4s %6d ms\n' "$name" "$status" "$dur"
	jq -cn --arg name "$name" --arg status "$status" --argjson duration_ms "$dur" \
		'{name: $name, status: $status, duration_ms: $duration_ms}' >> "$results_ndjson"
}

all_rig_scenarios="cable-pull-failover parent-power-cut simultaneous-cable-pull-claim unenrolled-trunk-quarantine gateway-power-cut-failover"
if [ -n "$scenario_filter" ]; then
	run_rig_scenario "$scenario_filter"
else
	for s in $all_rig_scenarios; do
		run_rig_scenario "$s"
	done
fi

tc_end=$(fetch_rstp_tc)
rstp_tc=$((tc_end - tc_start))
[ "$rstp_tc" -lt 0 ] && rstp_tc=0

mkdir -p "$(dirname "$metrics_path")"
jq -s \
	--arg driver "rig" \
	--arg commit "$commit" \
	--argjson passed "$passed" \
	--argjson failed "$failed" \
	--argjson failover_ms "$failover_ms" \
	--argjson parent_loss_ms "$parent_loss_ms" \
	--argjson rstp_tc "$rstp_tc" \
	--argjson upgrade_wave_ms "$upgrade_wave_ms" \
	'{
		driver: $driver,
		commit: $commit,
		passed: $passed,
		failed: $failed,
		tracked_metrics: {
			wired_to_wireless_failover_ms: $failover_ms,
			parent_loss_recovery_ms: $parent_loss_ms,
			rstp_tc_count: $rstp_tc,
			upgrade_wave_duration_ms: $upgrade_wave_ms
		},
		scenarios: .
	}' "$results_ndjson" > "$metrics_path"

total=$((passed + failed))
if [ "$failed" -eq 0 ]; then
	echo "== PHASE 8 RIG HARNESS OK ($passed/$total passed)"
	exit 0
fi
echo "== PHASE 8 RIG HARNESS FAILED ($passed/$total passed, $failed failed)" >&2
exit 1
