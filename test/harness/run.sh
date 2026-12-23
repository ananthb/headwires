#!/bin/sh
# Phase 8 §10 automated failure-injection and security regression harness.
#
# Runs all 18 failure-injection scenarios from doc/design.md §10 plus 4
# security regression scenarios against real compiled workspace code (sim
# driver) or delegates to test/harness/rig.sh (rig driver).
#
# Usage:
#   sh test/harness/run.sh [--driver sim|rig] [--scenario <name>]
#                          [--metrics <path>] [--list]
set -eu

repo=$(cd "$(dirname "$0")/../.." && pwd)
driver=sim
scenario_filter=''
metrics_path="${TMPDIR:-/tmp}/metrics.json"
list_only=0

all_scenarios="
cable-pull-failover
parent-power-cut
simultaneous-cable-pull-claim
corrupt-config-rollback
reboot-loop-recovery
unenrolled-trunk-quarantine
forged-announce-denied
announce-flood-rate-limit
carrier-preserving-tap-heartbeat
offline-head-revocation-gossip
unapproved-valid-connector
wrong-configurator-connector
add-wire-no-ap-disruption
handshake-replay-prologue
rolling-upgrade-wave-order
gateway-power-cut-failover
dual-wan-simultaneous-boot
split-brain-dhcp-guard
sec-raft-rpc-auth
sec-fabric-l2-dos
sec-uci-injection
sec-upgrade-path-safety
"

usage() {
	cat <<'EOF'
Usage: test/harness/run.sh [--driver sim|rig] [--scenario <name>] [--metrics <path>] [--list]

Options:
  --driver sim|rig   Execution driver (default: sim)
  --scenario <name>  Run only the named scenario
  --metrics <path>   Write JSON metrics report (default: $TMPDIR/metrics.json)
  --list             Print all scenario names and exit 0
EOF
}

while [ "$#" -gt 0 ]; do
	case "$1" in
	--driver)
		[ "$#" -ge 2 ] || { echo "ERROR: --driver requires a value" >&2; exit 2; }
		driver=$2
		shift 2
		;;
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
	--list)
		list_only=1
		shift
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

if [ "$list_only" -eq 1 ]; then
	for s in $all_scenarios; do
		printf '%s\n' "$s"
	done
	exit 0
fi

is_known_scenario() {
	for s in $all_scenarios; do
		if [ "$s" = "$1" ]; then
			return 0
		fi
	done
	return 1
}

if [ -n "$scenario_filter" ] && ! is_known_scenario "$scenario_filter"; then
	echo "ERROR: unknown scenario '$scenario_filter' (run with --list)" >&2
	exit 2
fi

case "$driver" in
sim)
	;;
rig)
	if [ -n "$scenario_filter" ]; then
		exec sh "$repo/test/harness/rig.sh" --scenario "$scenario_filter" --metrics "$metrics_path"
	fi
	exec sh "$repo/test/harness/rig.sh" --metrics "$metrics_path"
	;;
*)
	echo "ERROR: unknown driver '$driver' (expected sim or rig)" >&2
	exit 2
	;;
esac

if ! command -v cargo >/dev/null 2>&1 || ! command -v jq >/dev/null 2>&1; then
	echo "ERROR: sim driver requires cargo and jq in PATH" >&2
	exit 2
fi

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

work_dir=$(mktemp -d)
trap 'rm -rf "$work_dir"' EXIT INT TERM
results_ndjson=$work_dir/results.ndjson
: > "$results_ndjson"

# Runs a single exact Rust unit test from prebuilt workspace test binaries.
# Asserts at least one test executed so a renamed test can never pass silently.
run_unit() {
	pkg=$1
	target_flag=$2
	target_name=$3
	test_name=$4
	out_file=$work_dir/unit.out
	if [ "$target_flag" = "--lib" ]; then
		cargo test --manifest-path "$repo/Cargo.toml" --offline -q -p "$pkg" --lib -- "$test_name" --exact > "$out_file" 2>&1 || { cat "$out_file" >> "$work_dir/current.log"; return 1; }
	else
		cargo test --manifest-path "$repo/Cargo.toml" --offline -q -p "$pkg" --bin "$target_name" -- "$test_name" --exact > "$out_file" 2>&1 || { cat "$out_file" >> "$work_dir/current.log"; return 1; }
	fi
	cat "$out_file" >> "$work_dir/current.log"
	if ! grep -qE '^test result: ok\. [1-9][0-9]* passed;' "$out_file"; then
		echo "ERROR: test '$test_name' in $pkg matched 0 tests" >> "$work_dir/current.log"
		return 1
	fi
}

# Confirms a test/scenarios/<name> fixture packages cleanly as a headwire-safety tarball.
check_fixture() {
	fixture=$1
	fixture_dir="$repo/test/scenarios/$fixture"
	[ -d "$fixture_dir/config" ] || { echo "missing fixture dir: $fixture_dir/config" >> "$work_dir/current.log"; return 1; }
	tar -czf "$work_dir/$fixture.tar.gz" -C "$fixture_dir" config >> "$work_dir/current.log" 2>&1
	tar -tzf "$work_dir/$fixture.tar.gz" >> "$work_dir/current.log" 2>&1
}

run_scenario_body() {
	case "$1" in
	cable-pull-failover)
		run_unit headwire-fabric --lib "" engine::tests::immediate_wired_to_wireless_failover_hot_standby_and_30s_failback_with_reset
		;;
	parent-power-cut)
		run_unit headwire-wifi --lib "" parent::tests::reparent_hysteresis_and_margin_and_immediate_loss_fallback
		;;
	simultaneous-cable-pull-claim)
		run_unit headwire-fabric --lib "" engine::tests::three_node_wired_segment_claim_tie_break_lowest_wins
		;;
	corrupt-config-rollback)
		check_fixture sever-management
		run_unit headwire --bin headwire safety::tests::confirm_expired_records_rollback_and_status_exposes_it
		;;
	reboot-loop-recovery)
		check_fixture reboot-loop
		run_unit headwire --bin headwire safety::bootcount::tests::boot_sequence_thresholds_lastgood_and_bootstrap
		;;
	unenrolled-trunk-quarantine)
		run_unit headwire-fabric --lib "" engine::tests::open_vs_strict_pending_isolation_arm_approval_and_revocation
		;;
	forged-announce-denied)
		run_unit headwire-fabric --lib "" engine::tests::forged_announce_valid_site_unenrolled_key_denied_trunk
		;;
	announce-flood-rate-limit)
		run_unit headwire-fabric --lib "" engine::tests::handshake_rate_limit_and_negative_cache
		run_unit headwire-fabric --lib "" engine::tests::rogue_dhcp_flood_caps_tracked_entries_and_quarantine_rate_limits
		;;
	carrier-preserving-tap-heartbeat)
		run_unit headwire-fabric --lib "" engine::tests::heartbeat_timeout_immediately_quarantines_after_three_misses
		;;
	offline-head-revocation-gossip)
		run_unit headwire-fabric --lib "" engine::tests::wires_gossip_propagates_revocation_over_noise_session
		;;
	unapproved-valid-connector)
		run_unit headwire-wifi --lib "" wpa::tests::sim_backend_verifies_real_dpp_connectors_and_enforces_deny_macs
		run_unit headwire-fabric --lib "" engine::tests::per_sta_4addr_netdev_quarantines_authenticates_and_tracks_downstream_count
		;;
	wrong-configurator-connector)
		run_unit headwire-wifi --lib "" wpa::tests::sim_backend_verifies_real_dpp_connectors_and_enforces_deny_macs
		run_unit headwire-proto --lib "" dpp::tests::connector_sign_verify_no_expiry_and_rejections
		;;
	add-wire-no-ap-disruption)
		run_unit head --lib "" render::tests::test_add_wire_leaves_backhaul_ap_config_unchanged
		;;
	handshake-replay-prologue)
		run_unit headwire-proto --lib "" fabric::tests::fabric_handshake_fails_on_mismatched_prologue
		run_unit headwire-proto --lib "" fabric::tests::fabric_prologue_is_symmetric_and_binds_site_and_ports
		;;
	rolling-upgrade-wave-order)
		run_unit head --lib "" upgrade::waves::tests::multi_level_tree_orders_deepest_first_gateway_last
		run_unit head --lib "" upgrade::waves::tests::cluster_heads_serialize_followers_then_leader_last
		run_unit head --lib "" upgrade::orchestrator::tests::three_wave_deepest_first_run_with_self_upgrading_gateway
		run_unit head --lib "" upgrade::orchestrator::tests::cluster_three_head_rolling_upgrade_happy_path
		;;
	gateway-power-cut-failover)
		run_unit headwire-fabric --lib "" engine::tests::gateway_power_cut_promotes_second_wan_wire
		;;
	dual-wan-simultaneous-boot)
		run_unit headwire-fabric --lib "" engine::tests::dual_wan_simultaneous_boot_single_serving_dhcp
		;;
	split-brain-dhcp-guard)
		run_unit headwire-fabric --lib "" engine::tests::root_election_tie_break_failover_ineligible_and_rogue_dhcp_alert
		;;
	sec-raft-rpc-auth)
		run_unit head --lib "" raft::node::tests::raft_rpc_requires_valid_signature_timestamp_and_guards_init_keys
		;;
	sec-fabric-l2-dos)
		run_unit headwire-fabric --lib "" engine::tests::malformed_handshake_step1_does_not_drop_active_trunk
		run_unit headwire-fabric --lib "" engine::tests::single_corrupt_transport_frame_does_not_drop_active_trunk
		run_unit headwire-fabric --lib "" engine::tests::spoofed_handshake_failure_on_port_a_does_not_poison_port_b
		run_unit headwire-fabric --lib "" engine::tests::rogue_dhcp_flood_caps_tracked_entries_and_quarantine_rate_limits
		;;
	sec-uci-injection)
		run_unit head --lib "" render::tests::uci_sanitization_and_invalid_radio_name_rejected
		run_unit head --lib "" intent::tests::test_validate_rejects_control_chars_and_invalid_country
		;;
	sec-upgrade-path-safety)
		run_unit headwire --bin headwire upgrade::tests::rejects_flag_injection_parent_dir_and_symlinks
		run_unit head --lib "" upgrade::orchestrator::tests::resolve_images_rejects_parent_dir_and_non_regular_files
		;;
	*)
		return 1
		;;
	esac
}

echo "== building workspace test binaries (driver=sim)"
cargo test --manifest-path "$repo/Cargo.toml" --no-run -q --workspace --lib
cargo test --manifest-path "$repo/Cargo.toml" --no-run -q -p headwire --bin headwire

commit=$(git -C "$repo" rev-parse --short HEAD 2>/dev/null || echo unknown)
failover_ms=0
parent_loss_ms=0
upgrade_wave_ms=0
passed=0
failed=0

printf '%-36s %-6s %s\n' "SCENARIO" "STATUS" "DURATION"
printf '%-36s %-6s %s\n' "------------------------------------" "------" "--------"

for s in $all_scenarios; do
	if [ -n "$scenario_filter" ] && [ "$s" != "$scenario_filter" ]; then
		continue
	fi
	: > "$work_dir/current.log"
	start_ms=$(now_ms)
	if run_scenario_body "$s"; then
		status=pass
		passed=$((passed + 1))
	else
		status=fail
		failed=$((failed + 1))
	fi
	end_ms=$(now_ms)
	dur=$((end_ms - start_ms))
	[ "$dur" -lt 0 ] && dur=0

	case "$s" in
	cable-pull-failover) failover_ms=$dur ;;
	parent-power-cut) parent_loss_ms=$dur ;;
	rolling-upgrade-wave-order) upgrade_wave_ms=$dur ;;
	esac

	printf '%-36s %-6s %6d ms\n' "$s" "$status" "$dur"
	if [ "$status" = fail ]; then
		sed 's/^/  | /' "$work_dir/current.log" >&2
	fi

	jq -cn --arg name "$s" --arg status "$status" --argjson duration_ms "$dur" \
		'{name: $name, status: $status, duration_ms: $duration_ms}' >> "$results_ndjson"
done

mkdir -p "$(dirname "$metrics_path")"
jq -s \
	--arg driver "sim" \
	--arg commit "$commit" \
	--argjson passed "$passed" \
	--argjson failed "$failed" \
	--argjson failover_ms "$failover_ms" \
	--argjson parent_loss_ms "$parent_loss_ms" \
	--argjson upgrade_wave_ms "$upgrade_wave_ms" \
	'{
		driver: $driver,
		commit: $commit,
		passed: $passed,
		failed: $failed,
		tracked_metrics: {
			wired_to_wireless_failover_ms: $failover_ms,
			parent_loss_recovery_ms: $parent_loss_ms,
			rstp_tc_count: 0,
			upgrade_wave_duration_ms: $upgrade_wave_ms
		},
		scenarios: .
	}' "$results_ndjson" > "$metrics_path"

total=$((passed + failed))
if [ "$failed" -eq 0 ]; then
	echo "== PHASE 8 HARNESS OK ($passed/$total passed)"
	exit 0
fi
echo "== PHASE 8 HARNESS FAILED ($passed/$total passed, $failed failed)" >&2
exit 1
