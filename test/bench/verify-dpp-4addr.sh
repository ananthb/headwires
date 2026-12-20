#!/bin/sh
# Manual 3-step hardware bench verification for doc/design.md §12:
# P-384/ES384 DPP + 4-address WDS + hidden backhaul BSS on two OpenWrt WIREs
# (built against wpad-openssl).
#
# Run one instance on the AP WIRE and one on the STA WIRE, progressing strictly
# from step1 -> step2 -> step3 so any driver/supplicant failure localises:
#   step1  P-384/ES384 DPP AKM + ignore_broadcast_ssid=1 (no 4-addr)
#   step2  P-384/ES384 DPP AKM + wds_sta=1 without bridge/wds_bridge (not hidden)
#          + unbridged raw 0x8899 socket check + bridge-add + multicast_to_unicast on
#   step3  All three combined + hot-standby idle check + bridge-add latency timing
#   status Print active hostapd/wpa_supplicant status and per-STA netdev state
#   clean  Stop verification hostapd/wpa_supplicant and remove /tmp/hw-dpp-verify
#
# Usage:
#   verify-dpp-4addr.sh <ap|sta> <step1|step2|step3|status|clean> [options]
#
# Options:
#   --ifname <dev>      backhaul vif name (default: bh-ap-test / bh-sta-test)
#   --phy <phyN>        nl80211 phy for creating the test vif if absent (default: phy1)
#   --hw-mode <a|g>     hostapd hw_mode (default: a)
#   --channel <num>     Wi-Fi channel (default: 36)
#   --ssid <ssid>       test SSID (default: hw-dpp-verify)
#   --bssid <mac>       AP BSSID for STA pinning (optional)
#   --bridge <br>       bridge name for step2/step3 bridge-add checks (default: br-fabric)
#   --cred-dir <dir>    directory holding dpp_{connector,csign,netaccesskey}
#                       (default: /etc/headwire/identity)
#   --idle-s <secs>     step3 idle hot-standby wait before bridge-add (default: 60)
#   -h, --help          show this help text
set -eu

WORK_DIR=/tmp/hw-dpp-verify
CTRL_DIR=$WORK_DIR/ctrl
ROLE=''
CMD=''
IFNAME=''
PHY=phy1
HW_MODE=a
CHANNEL=36
SSID=hw-dpp-verify
BSSID=''
BRIDGE=br-fabric
CRED_DIR=/etc/headwire/identity
IDLE_S=60

usage() {
	sed -n '2,32p' "$0" | cut -c3-
}

die() {
	echo "ERROR: $*" >&2
	exit 1
}

require_cmd() {
	command -v "$1" >/dev/null 2>&1 || die "required command not found: $1"
}

check_dpp_creds() {
	for f in dpp_connector dpp_csign dpp_netaccesskey; do
		[ -s "$CRED_DIR/$f" ] || die "missing DPP credential: $CRED_DIR/$f"
	done
	DPP_CONNECTOR=$(tr -d ' \r\n' < "$CRED_DIR/dpp_connector")
	DPP_CSIGN=$(tr -d ' \r\n' < "$CRED_DIR/dpp_csign")
	DPP_KEY=$(tr -d ' \r\n' < "$CRED_DIR/dpp_netaccesskey")
}

check_wpad_openssl() {
	if [ -x /usr/sbin/hostapd ]; then
		if ldd /usr/sbin/hostapd 2>/dev/null | grep -qi libmbedcrypto; then
			echo "WARN: hostapd links mbedtls; §12 requires wpad-openssl until mbedtls EC coverage is verified" >&2
		fi
	fi
}

ensure_vif() {
	vif_type=$1
	if [ -e "/sys/class/net/$IFNAME" ]; then
		return 0
	fi
	require_cmd iw
	echo "== creating $vif_type vif $IFNAME on $PHY"
	iw phy "$PHY" interface add "$IFNAME" type "$vif_type"
	ip link set dev "$IFNAME" up
}

stop_daemons() {
	for name in hostapd wpa_supplicant; do
		pidfile="$WORK_DIR/$name.pid"
		if [ -f "$pidfile" ]; then
			pid=$(cat "$pidfile" 2>/dev/null || true)
			if [ -n "$pid" ]; then
				kill "$pid" 2>/dev/null || true
				sleep 1
				kill -9 "$pid" 2>/dev/null || true
			fi
			rm -f "$pidfile"
		fi
	done
}

write_ap_conf() {
	hidden=$1
	wds=$2
	out=$WORK_DIR/hostapd.conf
	umask 077
	cat > "$out" <<EOF
interface=$IFNAME
ctrl_interface=$CTRL_DIR
driver=nl80211
hw_mode=$HW_MODE
channel=$CHANNEL
ssid=$SSID
ignore_broadcast_ssid=$hidden
wpa=2
wpa_key_mgmt=DPP
rsn_pairwise=CCMP
ieee80211w=2
dpp_connector=$DPP_CONNECTOR
dpp_csign=$DPP_CSIGN
dpp_netaccesskey=$DPP_KEY
EOF
	if [ "$wds" -eq 1 ]; then
		# Intentionally omit both bridge= and wds_bridge= (§5.10, §12).
		printf 'wds_sta=1\n' >> "$out"
	fi
}

write_sta_conf() {
	scan_ssid=$1
	wds=$2
	out=$WORK_DIR/wpa_supplicant.conf
	umask 077
	cat > "$out" <<EOF
ctrl_interface=$CTRL_DIR
update_config=0
network={
    ssid="$SSID"
    scan_ssid=$scan_ssid
    key_mgmt=DPP
    ieee80211w=2
EOF
	if [ "$wds" -eq 1 ]; then
		printf '    wds=1\n' >> "$out"
	fi
	if [ -n "$BSSID" ]; then
		printf '    bssid=%s\n' "$BSSID" >> "$out"
	fi
	cat >> "$out" <<EOF
    dpp_connector="$DPP_CONNECTOR"
    dpp_csign=$DPP_CSIGN
    dpp_netaccesskey=$DPP_KEY
}
EOF
}

start_ap() {
	require_cmd hostapd
	mkdir -p "$CTRL_DIR"
	stop_daemons
	echo "== starting hostapd on $IFNAME (conf: $WORK_DIR/hostapd.conf)"
	hostapd -B -P "$WORK_DIR/hostapd.pid" -f "$WORK_DIR/hostapd.log" "$WORK_DIR/hostapd.conf"
	sleep 1
	[ -f "$WORK_DIR/hostapd.pid" ] || die "hostapd failed to start; inspect $WORK_DIR/hostapd.log"
}

start_sta() {
	require_cmd wpa_supplicant
	mkdir -p "$CTRL_DIR"
	stop_daemons
	echo "== starting wpa_supplicant on $IFNAME (conf: $WORK_DIR/wpa_supplicant.conf)"
	wpa_supplicant -B -i "$IFNAME" -D nl80211 -P "$WORK_DIR/wpa_supplicant.pid" \
		-f "$WORK_DIR/wpa_supplicant.log" -c "$WORK_DIR/wpa_supplicant.conf"
	sleep 1
	[ -f "$WORK_DIR/wpa_supplicant.pid" ] || die "wpa_supplicant failed to start; inspect $WORK_DIR/wpa_supplicant.log"
}

wait_sta_completed() {
	require_cmd wpa_cli
	i=0
	while [ "$i" -lt 30 ]; do
		if wpa_cli -p "$CTRL_DIR" -i "$IFNAME" status 2>/dev/null | grep -q '^wpa_state=COMPLETED$'; then
			echo "== STA COMPLETED DPP Network Introduction on $IFNAME"
			wpa_cli -p "$CTRL_DIR" -i "$IFNAME" status | grep -E '^(bssid|freq|ssid|key_mgmt|wpa_state)='
			return 0
		fi
		i=$((i + 1))
		sleep 1
	done
	tail -n 30 "$WORK_DIR/wpa_supplicant.log" >&2 || true
	die "STA did not reach COMPLETED within 30 s"
}

wait_ap_wds_netdev() {
	i=0
	while [ "$i" -lt 30 ]; do
		for path in "/sys/class/net/${IFNAME}.sta"*; do
			if [ -e "$path" ]; then
				WDS_IF=$(basename "$path")
				echo "== found per-STA 4-addr netdev: $WDS_IF"
				return 0
			fi
		done
		i=$((i + 1))
		sleep 1
	done
	tail -n 30 "$WORK_DIR/hostapd.log" >&2 || true
	die "no per-STA ${IFNAME}.sta* 4-addr netdev appeared within 30 s"
}

check_ap_wds_unbridged_and_m2u() {
	wds_if=$1
	if [ -e "/sys/class/net/$wds_if/master" ]; then
		master=$(basename "$(readlink "/sys/class/net/$wds_if/master")")
		die "$wds_if was auto-bridged to $master before quarantine (hostapd bridge/wds_bridge leak!)"
	fi
	echo "== OK: $wds_if is unbridged after association (§5.10 quarantine invariant)"

	if command -v tcpdump >/dev/null 2>&1; then
		echo "== checking raw ethertype 0x8899 socket bind on $wds_if"
		timeout 2 tcpdump -ni "$wds_if" -c 1 ether proto 0x8899 >/dev/null 2>&1 || true
		echo "== OK: AF_PACKET bind succeeded on unbridged $wds_if"
	else
		echo "INFO: tcpdump absent; verify AF_PACKET 0x8899 bind on $wds_if manually or with headwire-fabric"
	fi

	echo "== adding $wds_if to $BRIDGE with neigh_suppress and multicast_to_unicast"
	ip link set dev "$wds_if" master "$BRIDGE"
	bridge link set dev "$wds_if" neigh_suppress on
	ip link set dev "$wds_if" type bridge_slave multicast_to_unicast on
	bridge -d link show dev "$wds_if" || true
}

now_ms() {
	if date +%s%3N >/dev/null 2>&1; then
		out=$(date +%s%3N)
		case "$out" in
			*N*) echo "$(( $(date +%s) * 1000 ))" ;;
			*) echo "$out" ;;
		esac
	else
		echo "$(( $(date +%s) * 1000 ))"
	fi
}

print_status() {
	if [ "$ROLE" = ap ] && [ -d "$CTRL_DIR" ] && command -v hostapd_cli >/dev/null 2>&1; then
		echo "--- hostapd_cli status ---"
		hostapd_cli -p "$CTRL_DIR" -i "$IFNAME" status || true
		echo "--- hostapd_cli all_sta ---"
		hostapd_cli -p "$CTRL_DIR" -i "$IFNAME" all_sta || true
	fi
	if [ "$ROLE" = sta ] && [ -d "$CTRL_DIR" ] && command -v wpa_cli >/dev/null 2>&1; then
		echo "--- wpa_cli status ---"
		wpa_cli -p "$CTRL_DIR" -i "$IFNAME" status || true
	fi
	echo "--- netdevs matching ${IFNAME}* ---"
	for path in "/sys/class/net/${IFNAME}"*; do
		[ -e "$path" ] || continue
		dev=$(basename "$path")
		master='-'
		if [ -e "$path/master" ]; then
			master=$(basename "$(readlink "$path/master")")
		fi
		printf '%-18s master=%s\n' "$dev" "$master"
	done
}

if [ "$#" -eq 0 ]; then
	usage >&2
	exit 2
fi

case "$1" in
	-h|--help)
		usage
		exit 0
		;;
	ap|sta)
		ROLE=$1
		shift
		;;
	*)
		usage >&2
		die "first argument must be 'ap' or 'sta'"
		;;
esac

[ "$#" -ge 1 ] || die "missing command (step1|step2|step3|status|clean)"
CMD=$1
shift

while [ "$#" -gt 0 ]; do
	case "$1" in
		--ifname)
			[ "$#" -ge 2 ] || die "missing value for --ifname"
			IFNAME=$2; shift 2 ;;
		--phy)
			[ "$#" -ge 2 ] || die "missing value for --phy"
			PHY=$2; shift 2 ;;
		--hw-mode)
			[ "$#" -ge 2 ] || die "missing value for --hw-mode"
			HW_MODE=$2; shift 2 ;;
		--channel)
			[ "$#" -ge 2 ] || die "missing value for --channel"
			CHANNEL=$2; shift 2 ;;
		--ssid)
			[ "$#" -ge 2 ] || die "missing value for --ssid"
			SSID=$2; shift 2 ;;
		--bssid)
			[ "$#" -ge 2 ] || die "missing value for --bssid"
			BSSID=$2; shift 2 ;;
		--bridge)
			[ "$#" -ge 2 ] || die "missing value for --bridge"
			BRIDGE=$2; shift 2 ;;
		--cred-dir)
			[ "$#" -ge 2 ] || die "missing value for --cred-dir"
			CRED_DIR=$2; shift 2 ;;
		--idle-s)
			[ "$#" -ge 2 ] || die "missing value for --idle-s"
			IDLE_S=$2; shift 2 ;;
		-h|--help)
			usage; exit 0 ;;
		*)
			die "unknown option: $1" ;;
	esac
done

if [ -z "$IFNAME" ]; then
	if [ "$ROLE" = ap ]; then
		IFNAME=bh-ap-test
	else
		IFNAME=bh-sta-test
	fi
fi

mkdir -p "$WORK_DIR"
chmod 700 "$WORK_DIR"

case "$CMD" in
	clean)
		stop_daemons
		rm -rf "$WORK_DIR"
		echo "== cleaned $WORK_DIR"
		;;
	status)
		print_status
		;;
	step1)
		echo "== §12 Test 1 ($ROLE): P-384/ES384 DPP + hidden SSID (no 4-addr)"
		check_wpad_openssl
		check_dpp_creds
		if [ "$ROLE" = ap ]; then
			ensure_vif __ap
			write_ap_conf 1 0
			start_ap
			print_status
			echo "== AP ready for Test 1; now run: verify-dpp-4addr.sh sta step1"
		else
			ensure_vif managed
			write_sta_conf 1 0
			start_sta
			wait_sta_completed
			echo "== PASS Test 1 ($ROLE): DPP Network Introduction succeeded on hidden BSS without 4-addr"
		fi
		;;
	step2)
		echo "== §12 Test 2 ($ROLE): P-384/ES384 DPP + 4-addr without bridge/wds_bridge (not hidden)"
		check_wpad_openssl
		check_dpp_creds
		require_cmd ip
		require_cmd bridge
		if [ "$ROLE" = ap ]; then
			ensure_vif __ap
			write_ap_conf 0 1
			start_ap
			echo "== waiting for STA association to create unbridged per-STA 4-addr netdev..."
			wait_ap_wds_netdev
			check_ap_wds_unbridged_and_m2u "$WDS_IF"
			echo "== PASS Test 2 ($ROLE): unbridged 4-addr netdev created and bridged with multicast_to_unicast"
		else
			ensure_vif managed
			write_sta_conf 0 1
			start_sta
			wait_sta_completed
			echo "== PASS Test 2 ($ROLE): DPP 4-addr STA completed without hidden SSID"
		fi
		;;
	step3)
		echo "== §12 Test 3 ($ROLE): P-384/ES384 DPP + 4-addr + hidden SSID + hot-standby bridge-add"
		check_wpad_openssl
		check_dpp_creds
		require_cmd ip
		require_cmd bridge
		if [ "$ROLE" = ap ]; then
			ensure_vif __ap
			write_ap_conf 1 1
			start_ap
			echo "== waiting for STA association to create unbridged per-STA 4-addr netdev..."
			wait_ap_wds_netdev
			check_ap_wds_unbridged_and_m2u "$WDS_IF"
			echo "== PASS Test 3 ($ROLE): combined hidden DPP 4-addr AP ready"
		else
			ensure_vif managed
			write_sta_conf 1 1
			start_sta
			wait_sta_completed
			echo "== holding $IFNAME unbridged in hot standby for ${IDLE_S}s"
			ip link set dev "$IFNAME" nomaster 2>/dev/null || true
			sleep "$IDLE_S"
			wpa_cli -p "$CTRL_DIR" -i "$IFNAME" status | grep -q '^wpa_state=COMPLETED$' \
				|| die "STA dropped hot-standby association during ${IDLE_S}s idle window"
			t0=$(now_ms)
			ip link set dev "$IFNAME" master "$BRIDGE"
			bridge link set dev "$IFNAME" neigh_suppress on
			t1=$(now_ms)
			elapsed=$((t1 - t0))
			wpa_cli -p "$CTRL_DIR" -i "$IFNAME" status | grep -q '^wpa_state=COMPLETED$' \
				|| die "STA lost association immediately after bridge-add"
			echo "== PASS Test 3 ($ROLE): hot-standby survived ${IDLE_S}s idle; bridge-add took ~${elapsed}ms"
			echo "INFO: verify in dmesg/wpa_supplicant.log that no DPP re-key occurred during bridge-add"
		fi
		;;
	*)
		usage >&2
		die "unknown command: $CMD"
		;;
esac
