#!/bin/sh
# End-to-end host integration test for Phase 5 RF planning, 802.11r/k/v roaming,
# and usteer (§2.3, §7.1, §7.2): real head serve, three real ubusd instances,
# three unified headwire daemons (w1 & w2 normal 256 MiB, w3 degraded 32 MiB),
# mock HW_IW_BIN / HW_IWINFO_BIN survey/scan tools, plus headwire-fabric
# (--sim-bus) and headwire-wifi (--sim-air) on w1 & w2.
#
# Run from the repo root inside the dev shell:
#   nix develop --command sh test/rf/run.sh
set -eu

repo=$(cd "$(dirname "$0")/../.." && pwd)
P=$(mktemp -d)
head_state=$P/head-state
sim_dir=$P/sim
air_dir=$P/air
w1_dir=$P/w1
w2_dir=$P/w2
w3_dir=$P/w3
w1_sock=$w1_dir/var/run/ubus/ubus.sock
w2_sock=$w2_dir/var/run/ubus/ubus.sock
w3_sock=$w3_dir/var/run/ubus/ubus.sock

ubusd_w1_pid=''
ubusd_w2_pid=''
ubusd_w3_pid=''
head_pid=''
w1_agent_pid=''
w2_agent_pid=''
w3_agent_pid=''
w1_fabric_pid=''
w2_fabric_pid=''
w1_wifi_pid=''
w2_wifi_pid=''

cleanup() {
	for p in \
		"$w1_wifi_pid" "$w2_wifi_pid" \
		"$w1_fabric_pid" "$w2_fabric_pid" \
		"$w1_agent_pid" "$w2_agent_pid" "$w3_agent_pid" \
		"$head_pid" \
		"$ubusd_w1_pid" "$ubusd_w2_pid" "$ubusd_w3_pid"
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
		w1-agent.log w1-fabric.log w1-wifi.log \
		w2-agent.log w2-fabric.log w2-wifi.log \
		w3-agent.log
	do
		if [ -s "$P/$f" ]; then
			echo "--- $f ---" >&2
			cat "$P/$f" >&2
		fi
	done
	exit 1
}

write_links() {
	cat > "$sim_dir/links.json.tmp"
	mv "$sim_dir/links.json.tmp" "$sim_dir/links.json"
}

b64url_decode() {
	s=$(printf '%s' "$1" | tr '_-' '/+')
	pad=$(( (4 - (${#s} % 4)) % 4 ))
	while [ "$pad" -gt 0 ]; do
		s="${s}="
		pad=$((pad - 1))
	done
	printf '%s' "$s" | base64 -d
}

write_headwire_uci() {
	out=$1
	cat > "$out" <<EOF
config headwire 'main'
	option site_id 'test-site'
	option mgmt_vlan '99'
	option adoption 'open'
	option meshing '1'
	list vlan '10'
EOF
}

write_wireless_uci_3radio() {
	out=$1
	cat > "$out" <<EOF
config wifi-device 'radio0'
	option band '2g'
	option path 'platform/soc/w0'
	option channel '6'

config wifi-device 'radio1'
	option band '5g'
	option path 'platform/soc/w1'
	option channel '36'

config wifi-device 'radio2'
	option band '5g'
	option path 'platform/soc/w2'
	option channel '36'
EOF
}

write_wireless_uci_2radio() {
	out=$1
	cat > "$out" <<EOF
config wifi-device 'radio0'
	option band '2g'
	option path 'platform/soc/w0'
	option channel '6'

config wifi-device 'radio1'
	option band '5g'
	option path 'platform/soc/w1'
	option channel '36'
EOF
}

write_mock_rf_tools() {
	d=$1
	: > "$d/peer_neighbors_2g"
	: > "$d/peer_neighbors_5g"

	cat > "$d/sbin/mock-iw" <<'EOF'
#!/bin/sh
if [ "$#" -ge 4 ] && [ "$1" = "dev" ] && [ "$3" = "survey" ] && [ "$4" = "dump" ]; then
	case "$2" in
		phy0-ap0)
			cat <<'SURVEY2G'
Survey data from phy0-ap0
	frequency:			2412 MHz [in use]
	noise:				-90 dBm
	channel active time:		1000 ms
	channel busy time:		600 ms
Survey data from phy0-ap0
	frequency:			2437 MHz
	noise:				-95 dBm
	channel active time:		1000 ms
	channel busy time:		100 ms
Survey data from phy0-ap0
	frequency:			2462 MHz
	noise:				-94 dBm
	channel active time:		1000 ms
	channel busy time:		150 ms
SURVEY2G
			exit 0
			;;
		phy1-ap0)
			cat <<'SURVEY5G'
Survey data from phy1-ap0
	frequency:			5180 MHz [in use]
	noise:				-78 dBm
	channel active time:		1000 ms
	channel busy time:		850 ms
Survey data from phy1-ap0
	frequency:			5260 MHz
	noise:				-96 dBm
	channel active time:		1000 ms
	channel busy time:		40 ms
Survey data from phy1-ap0
	frequency:			5500 MHz
	noise:				-95 dBm
	channel active time:		1000 ms
	channel busy time:		60 ms
Survey data from phy1-ap0
	frequency:			5745 MHz
	noise:				-96 dBm
	channel active time:		1000 ms
	channel busy time:		50 ms
SURVEY5G
			exit 0
			;;
	esac
fi
exit 1
EOF

	cat > "$d/sbin/mock-iwinfo" <<EOF
#!/bin/sh
if [ "\$#" -eq 0 ]; then
	printf 'phy0-ap0  ESSID: "Headwires-RF-Test"\nphy1-ap0  ESSID: "Headwires-RF-Test"\n'
	exit 0
fi
if [ "\$#" -ge 2 ] && [ "\$2" = "scan" ]; then
	case "\$1" in
		phy0-ap0)
			cat <<'SCAN2G'
Cell 01 - Address: DE:AD:BE:EF:20:01
          ESSID: "CafeWiFi"
          Mode: Master  Channel: 1  Frequency: 2412 MHz
          Signal: -62 dBm  Quality: 48/70
          Encryption: WPA2 PSK (CCMP)
Cell 02 - Address: DE:AD:BE:EF:20:02
          ESSID: "CafeWiFi"
          Mode: Master  Channel: 1  Frequency: 2412 MHz
          Signal: -67 dBm  Quality: 43/70
          Encryption: WPA2 PSK (CCMP)
Cell 03 - Address: DE:AD:BE:EF:20:03
          ESSID: unknown
          Mode: Master  Channel: 11  Frequency: 2462 MHz
          Signal: -72 dBm  Quality: 38/70
          Encryption: WPA2 PSK (CCMP)
SCAN2G
			if [ -s "$d/peer_neighbors_2g" ]; then
				cat "$d/peer_neighbors_2g"
			fi
			exit 0
			;;
		phy1-ap0)
			cat <<'SCAN5G'
Cell 01 - Address: DE:AD:BE:EF:50:01
          ESSID: "Neighbor5G"
          Mode: Master  Channel: 36  Frequency: 5180 MHz
          Signal: -55 dBm  Quality: 55/70
          Encryption: WPA2 PSK (CCMP)
Cell 02 - Address: DE:AD:BE:EF:50:02
          ESSID: "Neighbor5G"
          Mode: Master  Channel: 36  Frequency: 5180 MHz
          Signal: -61 dBm  Quality: 49/70
          Encryption: WPA2 PSK (CCMP)
Cell 03 - Address: DE:AD:BE:EF:50:03
          ESSID: unknown
          Mode: Master  Channel: 36  Frequency: 5180 MHz
          Signal: -68 dBm  Quality: 42/70
          Encryption: WPA2 PSK (CCMP)
SCAN5G
			if [ -s "$d/peer_neighbors_5g" ]; then
				cat "$d/peer_neighbors_5g"
			fi
			exit 0
			;;
	esac
fi
exit 1
EOF

	chmod +x "$d/sbin/mock-iw" "$d/sbin/mock-iwinfo"
}

setup_wire_root() {
	d=$1
	mem_kb=$2
	radios=$3
	mkdir -p "$d/etc/headwire/identity" "$d/etc/config" "$d/proc" \
		"$d/var/run/ubus" "$d/var/run/headwire" "$d/sbin" "$d/bin"
	ln -s "$(command -v tar)" "$d/bin/tar"
	ln -s "$(command -v rm)" "$d/bin/rm"

	printf 'MemTotal:       %s kB\n' "$mem_kb" > "$d/proc/meminfo"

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
ubus -s "$d/var/run/ubus/ubus.sock" call headwire.backhaul reload '{}' >/dev/null 2>&1 || true
echo apply >> "$d/applied"
EOF
	for hook in headwire-promote headwire-demote headwire-degrade; do
		cat > "$d/sbin/$hook" <<EOF
#!/bin/sh
echo $hook >> "$d/$hook.log"
EOF
	done
	chmod +x "$d/sbin/headwire-apply" "$d/sbin/headwire-promote" \
		"$d/sbin/headwire-demote" "$d/sbin/headwire-degrade"

	write_headwire_uci "$d/etc/config/headwire"
	if [ "$radios" -eq 3 ]; then
		write_wireless_uci_3radio "$d/etc/config/wireless"
	else
		write_wireless_uci_2radio "$d/etc/config/wireless"
	fi
	write_mock_rf_tools "$d"
}

write_peer_cell() {
	out=$1
	bssid=$2
	ssid=$3
	ch=$4
	freq=$5
	cat >> "$out" <<EOF
Cell 99 - Address: $bssid
          ESSID: "$ssid"
          Mode: Master  Channel: $ch  Frequency: $freq MHz
          Signal: -58 dBm  Quality: 52/70
          Encryption: WPA3 SAE (CCMP)
EOF
}

uci_device_opt() {
	file=$1
	dev=$2
	opt=$3
	awk -v dev="$dev" -v opt="$opt" '
		$1 == "config" && $2 == "wifi-device" {
			sec = $3
			gsub(/\047/, "", sec)
			in_sec = (sec == dev)
			next
		}
		$1 == "config" {
			in_sec = 0
			next
		}
		in_sec && $1 == "option" && $2 == opt {
			val = $0
			sub(/^[[:space:]]*option[[:space:]]+[^[:space:]]+[[:space:]]+/, "", val)
			gsub(/^\047|\047$/, "", val)
			print val
			exit
		}
	' "$file"
}

uci_headwire_opt() {
	file=$1
	opt=$2
	awk -v opt="$opt" '
		$1 == "config" && $2 == "headwire" {
			sec = $3
			gsub(/\047/, "", sec)
			in_sec = (sec == "main")
			next
		}
		$1 == "config" {
			in_sec = 0
			next
		}
		in_sec && $1 == "option" && $2 == opt {
			val = $0
			sub(/^[[:space:]]*option[[:space:]]+[^[:space:]]+[[:space:]]+/, "", val)
			gsub(/^\047|\047$/, "", val)
			print val
			exit
		}
	' "$file"
}

uci_iface_opt() {
	file=$1
	want_dev=$2
	want_ssid=$3
	opt=$4
	awk -v want_dev="$want_dev" -v want_ssid="$want_ssid" -v opt="$opt" '
		function flush() {
			if (in_iface && cur_dev == want_dev && cur_ssid == want_ssid && found != "") {
				print found
				printed = 1
				exit
			}
		}
		$1 == "config" {
			flush()
			in_iface = ($2 == "wifi-iface")
			cur_dev = ""
			cur_ssid = ""
			found = ""
			next
		}
		in_iface && $1 == "option" {
			val = $0
			sub(/^[[:space:]]*option[[:space:]]+[^[:space:]]+[[:space:]]+/, "", val)
			gsub(/^\047|\047$/, "", val)
			if ($2 == "device") cur_dev = val
			if ($2 == "ssid") cur_ssid = val
			if ($2 == opt) found = val
		}
		END {
			if (!printed) flush()
		}
	' "$file"
}

uci_iface_lists() {
	file=$1
	want_dev=$2
	want_ssid=$3
	list_name=$4
	awk -v want_dev="$want_dev" -v want_ssid="$want_ssid" -v lname="$list_name" '
		function flush() {
			if (in_iface && cur_dev == want_dev && cur_ssid == want_ssid) {
				for (i = 1; i <= n; i++) print items[i]
				printed = 1
				exit
			}
		}
		$1 == "config" {
			flush()
			in_iface = ($2 == "wifi-iface")
			cur_dev = ""
			cur_ssid = ""
			n = 0
			next
		}
		in_iface && $1 == "option" {
			val = $0
			sub(/^[[:space:]]*option[[:space:]]+[^[:space:]]+[[:space:]]+/, "", val)
			gsub(/^\047|\047$/, "", val)
			if ($2 == "device") cur_dev = val
			if ($2 == "ssid") cur_ssid = val
		}
		in_iface && $1 == "list" && $2 == lname {
			val = $0
			sub(/^[[:space:]]*list[[:space:]]+[^[:space:]]+[[:space:]]+/, "", val)
			gsub(/^\047|\047$/, "", val)
			items[++n] = val
		}
		END {
			if (!printed) flush()
		}
	' "$file"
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

wait_file_contains() {
	path=$1
	needle=$2
	desc=$3
	i=0
	while [ "$i" -lt 200 ]; do
		if [ -s "$path" ] && grep -qF "$needle" "$path" 2>/dev/null; then
			return 0
		fi
		i=$((i + 1))
		sleep 0.1
	done
	fail "timed out waiting for $desc ($needle missing in $path)"
}

check_dpp_connector() {
	dir=$1
	label=$2
	want_csign=$3
	i=0
	while [ ! -s "$dir/etc/headwire/identity/dpp_connector" ] || [ ! -s "$dir/etc/headwire/identity/dpp_csign" ]; do
		i=$((i + 1))
		[ "$i" -gt 150 ] && fail "$label never received dpp_connector/dpp_csign"
		sleep 0.1
	done
	got_csign=$(tr -d ' \r\n' < "$dir/etc/headwire/identity/dpp_csign")
	[ "$got_csign" = "$want_csign" ] || fail "$label dpp_csign mismatch: got $got_csign, want $want_csign"

	conn=$(tr -d ' \r\n' < "$dir/etc/headwire/identity/dpp_connector")
	old_ifs=$IFS
	IFS=.
	# shellcheck disable=SC2086
	set -- $conn
	IFS=$old_ifs
	[ "$#" -eq 3 ] || fail "$label dpp_connector does not have 3 JWS segments"
	hdr_json=$(b64url_decode "$1")
	pay_json=$(b64url_decode "$2")
	[ "${#3}" -eq 128 ] || fail "$label ES384 signature length ${#3}, want 128"
	printf '%s\n' "$hdr_json" | jq -e '.alg == "ES384" and .typ == "dppCon"' >/dev/null \
		|| fail "$label invalid DPP JWS header: $hdr_json"
	printf '%s\n' "$pay_json" | jq -e '.netAccessKey.crv == "P-384" and (has("expiry") | not)' >/dev/null \
		|| fail "$label invalid DPP JWS payload: $pay_json"
}

assert_no_ft_keys_leaked() {
	rf_json=$1
	shift
	for wf in "$@"; do
		keys=$(awk '$1 == "list" && ($2 == "r0kh" || $2 == "r1kh") {
			v = $0
			sub(/^[[:space:]]*list[[:space:]]+[^[:space:]]+[[:space:]]+/, "", v)
			gsub(/^\047|\047$/, "", v)
			n = split(v, parts, ",")
			if (n == 3 && parts[3] != "") print parts[3]
		}' "$wf" | sort -u)
		[ -n "$keys" ] || fail "no FT keys found in $wf"
		for k in $keys; do
			if printf '%s' "$rf_json" | grep -qF "$k"; then
				fail "GET /api/rf leaked FT key $k from $wf"
			fi
		done
	done
}

mkdir -p "$sim_dir" "$air_dir"
# w1 and w2 have 3 radios (radio0=2g client, radio1=5g client, radio2=5g backhaul)
# and 256 MiB RAM (normal). w3 has 32 MiB RAM (degraded, §2.3).
setup_wire_root "$w1_dir" 262144 3
setup_wire_root "$w2_dir" 262144 3
setup_wire_root "$w3_dir" 32768 2

echo "== building head, headwire, headwire-fabric, and headwire-wifi"
cargo build --manifest-path "$repo/Cargo.toml" \
	-p head --bin head \
	-p headwire --bin headwire \
	-p headwire-fabric --bin headwire-fabric \
	-p headwire-wifi --bin headwire-wifi >/dev/null
target_dir="${CARGO_TARGET_DIR:-$repo/target}/debug"
cp "$target_dir/head" "$P/head"
cp "$target_dir/headwire" "$P/headwire"
cp "$target_dir/headwire-fabric" "$P/headwire-fabric"
cp "$target_dir/headwire-wifi" "$P/headwire-wifi"

echo "== starting ubusd instances for w1, w2, and w3"
ubusd -s "$w1_sock" >/dev/null 2>&1 &
ubusd_w1_pid=$!
ubusd -s "$w2_sock" >/dev/null 2>&1 &
ubusd_w2_pid=$!
ubusd -s "$w3_sock" >/dev/null 2>&1 &
ubusd_w3_pid=$!
i=0
while [ ! -S "$w1_sock" ] || [ ! -S "$w2_sock" ] || [ ! -S "$w3_sock" ]; do
	i=$((i + 1))
	[ "$i" -gt 50 ] && fail "ubusd instances never came up"
	sleep 0.1
done

echo "== generating identities for w1, w2, and w3"
for d in "$w1_dir" "$w2_dir" "$w3_dir"; do
	"$P/headwire" --agent-only -d "$d/etc/headwire" -b "$P/missing.json" -B >/dev/null 2>&1 || true
	[ -s "$d/etc/headwire/identity/static.pub" ] || fail "static.pub missing in $d"
	[ -s "$d/etc/headwire/identity/dpp_netaccesskey.pub" ] || fail "dpp_netaccesskey.pub missing in $d"
done
w1_pub=$(od -An -tx1 -v "$w1_dir/etc/headwire/identity/static.pub" | tr -d ' \n')
w2_pub=$(od -An -tx1 -v "$w2_dir/etc/headwire/identity/static.pub" | tr -d ' \n')
w3_pub=$(od -An -tx1 -v "$w3_dir/etc/headwire/identity/static.pub" | tr -d ' \n')

mgmt_port=$((22000 + ($$ % 18000)))
http_port=$((mgmt_port + 1))
api_base="http://127.0.0.1:$http_port"

echo "== bootstrapping HEAD and enrolling w1 & w2"
"$P/head" bootstrap --state "$head_state" --site test-site \
	--endpoint "127.0.0.1:$mgmt_port" --mgmt-vlan 99 > "$w1_dir/etc/headwire/bootstrap.json"
cp "$w1_dir/etc/headwire/bootstrap.json" "$w2_dir/etc/headwire/bootstrap.json"
cp "$w1_dir/etc/headwire/bootstrap.json" "$w3_dir/etc/headwire/bootstrap.json"

w1_id=$("$P/head" registry add-pending --state "$head_state" --site test-site --pubkey "$w1_pub" | jq -r '.wire_id')
w2_id=$("$P/head" registry add-pending --state "$head_state" --site test-site --pubkey "$w2_pub" | jq -r '.wire_id')
"$P/head" registry approve --state "$head_state" --site test-site --wire "$w1_id" >/dev/null
"$P/head" registry approve --state "$head_state" --site test-site --wire "$w2_id" >/dev/null

cat > "$P/intent1.json" <<EOF
{
  "site": {
    "site_id": "test-site",
    "name": "RfRoamingTest",
    "domain": "test",
    "country": "US",
    "mgmt_vlan": 99,
    "meshing": true,
    "adoption": "open"
  },
  "vlans": [
    { "id": 10, "name": "lan" }
  ],
  "zones": [],
  "ssids": [
    {
      "name": "Headwires-RF-Test",
      "vlan": 10,
      "passphrase": "testpassphrase123",
      "security": "sae-mixed"
    }
  ],
  "port_profiles": [],
  "wires": [
    { "wire_id": "$w1_id", "pubkey": "$w1_pub", "name": "w1" },
    { "wire_id": "$w2_id", "pubkey": "$w2_pub", "name": "w2" }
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
    { "a": "$w1_id:lan1", "b": "$w2_id:lan1", "up": true }
  ]
}
EOF

echo "== starting headwire-fabric and headwire-wifi on w1 & w2"
HW_PREFIX="$w1_dir" HW_FABRIC_FAST_TIMERS=1 \
	"$P/headwire-fabric" --ports lan1,lan2 --sim-bus "$sim_dir" > "$P/w1-fabric.log" 2>&1 &
w1_fabric_pid=$!
HW_PREFIX="$w2_dir" HW_FABRIC_FAST_TIMERS=1 \
	"$P/headwire-fabric" --ports lan1,lan2 --sim-bus "$sim_dir" > "$P/w2-fabric.log" 2>&1 &
w2_fabric_pid=$!

HW_PREFIX="$w1_dir" HW_WIFI_FAST_TIMERS=1 \
	"$P/headwire-wifi" --sim-air "$air_dir" > "$P/w1-wifi.log" 2>&1 &
w1_wifi_pid=$!
HW_PREFIX="$w2_dir" HW_WIFI_FAST_TIMERS=1 \
	"$P/headwire-wifi" --sim-air "$air_dir" > "$P/w2-wifi.log" 2>&1 &
w2_wifi_pid=$!

i=0
until ubus -s "$w1_sock" list headwire.fabric >/dev/null 2>&1 \
	&& ubus -s "$w2_sock" list headwire.fabric >/dev/null 2>&1 \
	&& ubus -s "$w1_sock" list headwire.backhaul >/dev/null 2>&1 \
	&& ubus -s "$w2_sock" list headwire.backhaul >/dev/null 2>&1; do
	i=$((i + 1))
	[ "$i" -gt 80 ] && fail "headwire-fabric/headwire-wifi never registered ubus objects"
	sleep 0.1
done

echo "== starting unified headwire agents on w1 & w2"
HW_PREFIX="$w1_dir" HW_MEMTOTAL_KB=262144 \
	HW_IW_BIN="$w1_dir/sbin/mock-iw" HW_IWINFO_BIN="$w1_dir/sbin/mock-iwinfo" \
	"$P/headwire" -B > "$P/w1-agent.log" 2>&1 &
w1_agent_pid=$!
HW_PREFIX="$w2_dir" HW_MEMTOTAL_KB=262144 \
	HW_IW_BIN="$w2_dir/sbin/mock-iw" HW_IWINFO_BIN="$w2_dir/sbin/mock-iwinfo" \
	"$P/headwire" -B > "$P/w2-agent.log" 2>&1 &
w2_agent_pid=$!

echo "== (a) verifying gen 1 convergence, DPP connectors, and default bh-ap channel 36"
wait_ubus_jq "$w1_sock" headwire.safety "w1 generation 1 converged" \
	'.generation == 1 and .confirm_pending == false'
wait_ubus_jq "$w2_sock" headwire.safety "w2 generation 1 converged" \
	'.generation == 1 and .confirm_pending == false'

dpp_csign=$(curl -sf "$api_base/api/backhaul" | jq -r '.dpp_csign')
[ -n "$dpp_csign" ] && [ "$dpp_csign" != "null" ] || fail "GET /api/backhaul missing dpp_csign"
check_dpp_connector "$w1_dir" "w1" "$dpp_csign"
check_dpp_connector "$w2_dir" "w2" "$dpp_csign"

wait_ubus_jq "$w1_sock" headwire.backhaul "w1 bh-ap active on default ch 36" \
	'.["bh-ap"].active == true and .["bh-ap"].channel == 36 and .["bh-ap"].freq_mhz == 5180'
wait_ubus_jq "$w2_sock" headwire.backhaul "w2 bh-ap active on default ch 36" \
	'.["bh-ap"].active == true and .["bh-ap"].channel == 36 and .["bh-ap"].freq_mhz == 5180'

# Inject rendered peer client BSSIDs at -58 dBm so survey reports adjacency on 2g and 5g.
w1_bssid_2g=$(uci_iface_opt "$w1_dir/etc/config/wireless" radio0 "Headwires-RF-Test" macaddr)
w1_bssid_5g=$(uci_iface_opt "$w1_dir/etc/config/wireless" radio1 "Headwires-RF-Test" macaddr)
w2_bssid_2g=$(uci_iface_opt "$w2_dir/etc/config/wireless" radio0 "Headwires-RF-Test" macaddr)
w2_bssid_5g=$(uci_iface_opt "$w2_dir/etc/config/wireless" radio1 "Headwires-RF-Test" macaddr)
[ -n "$w1_bssid_2g" ] && [ -n "$w1_bssid_5g" ] && [ -n "$w2_bssid_2g" ] && [ -n "$w2_bssid_5g" ] \
	|| fail "missing client macaddr in gen 1 wireless configs"

write_peer_cell "$w1_dir/peer_neighbors_2g" "$w2_bssid_2g" "Headwires-RF-Test" 6 2437
write_peer_cell "$w1_dir/peer_neighbors_5g" "$w2_bssid_5g" "Headwires-RF-Test" 36 5180
write_peer_cell "$w2_dir/peer_neighbors_2g" "$w1_bssid_2g" "Headwires-RF-Test" 6 2437
write_peer_cell "$w2_dir/peer_neighbors_5g" "$w1_bssid_5g" "Headwires-RF-Test" 36 5180

echo "== (b) verifying headwire.wifi survey returns busy_pct and un-deduplicated neighbors"
survey_json=$(ubus -s "$w1_sock" call headwire.wifi survey)
printf '%s\n' "$survey_json" | jq -e '
	(.radios | length == 2)
	and (any(.radios[]; .device == "phy1-ap0" and .band == "5g"
		and any(.surveys[]; .channel == 36 and .busy_pct == 85)
		and any(.surveys[]; .channel == 149 and .busy_pct == 5)
		and ([.neighbors[] | select(.ssid == "Neighbor5G")] | length == 2)
		and any(.neighbors[]; .ssid == "" and .bssid == "DE:AD:BE:EF:50:03")))
	and (any(.radios[]; .device == "phy0-ap0" and .band == "2g"
		and any(.surveys[]; .channel == 1 and .busy_pct == 60)
		and ([.neighbors[] | select(.ssid == "CafeWiFi")] | length == 2)
		and any(.neighbors[]; .ssid == "" and .bssid == "DE:AD:BE:EF:20:03")))
' >/dev/null || fail "unexpected headwire.wifi survey response: $survey_json"

echo "== (c) running POST /api/rf/replan and verifying RF plan, bh-ap move, txpower, and 802.11r/k/v"
replan_resp=$(curl -sf -X POST -H 'Content-Type: application/json' -d '{}' "$api_base/api/rf/replan")
printf '%s\n' "$replan_resp" | jq -e \
	'.changed == true and .plan.version == 1 and .telemetry_count == 2 and .plan.backhaul_channel == 149' >/dev/null \
	|| fail "unexpected POST /api/rf/replan response: $replan_resp"

rf_raw=$(curl -sf "$api_base/api/rf")
printf '%s\n' "$rf_raw" | jq -e '
	.plan.backhaul_channel == 149
	and .plan.backhaul_band == "5g"
	and (.roaming_summary | length == 2)
	and ([.roaming_summary[].bss[][]] | all(has("r0kh") | not))
	and ([.roaming_summary[].bss[][]] | all(has("r1kh") | not))
' >/dev/null || fail "unexpected GET /api/rf response: $rf_raw"

wait_file_contains "$w1_dir/etc/config/headwire" "option backhaul_channel '149'" "w1 backhaul_channel 149"
wait_file_contains "$w2_dir/etc/config/headwire" "option backhaul_channel '149'" "w2 backhaul_channel 149"
wait_ubus_jq "$w1_sock" headwire.safety "w1 confirm cleared after replan" '.generation == 1 and .confirm_pending == false'
wait_ubus_jq "$w2_sock" headwire.safety "w2 confirm cleared after replan" '.generation == 1 and .confirm_pending == false'

assert_no_ft_keys_leaked "$rf_raw" "$w1_dir/etc/config/wireless" "$w2_dir/etc/config/wireless"

wait_ubus_jq "$w1_sock" headwire.backhaul "w1 bh-ap moved to ch 149 (5745 MHz)" \
	'.backhaul_channel == 149 and .["bh-ap"].active == true and .["bh-ap"].channel == 149 and .["bh-ap"].freq_mhz == 5745'
wait_ubus_jq "$w2_sock" headwire.backhaul "w2 bh-ap moved to ch 149 (5745 MHz)" \
	'.backhaul_channel == 149 and .["bh-ap"].active == true and .["bh-ap"].channel == 149 and .["bh-ap"].freq_mhz == 5745'

w1_bh_cfg=$(uci_headwire_opt "$w1_dir/etc/config/headwire" backhaul_channel)
w2_bh_cfg=$(uci_headwire_opt "$w2_dir/etc/config/headwire" backhaul_channel)
[ "$w1_bh_cfg" = "149" ] && [ "$w2_bh_cfg" = "149" ] || fail "headwire backhaul_channel mismatch: w1=$w1_bh_cfg w2=$w2_bh_cfg"

# Non-overlapping 2.4 GHz client channels (1/6/11) and stepped-down TX power (11 dBm 2g, 15 dBm 5g).
w1_ch2g=$(uci_device_opt "$w1_dir/etc/config/wireless" radio0 channel)
w2_ch2g=$(uci_device_opt "$w2_dir/etc/config/wireless" radio0 channel)
case "$w1_ch2g" in 1|6|11) ;; *) fail "w1 radio0 invalid 2g channel: $w1_ch2g" ;; esac
case "$w2_ch2g" in 1|6|11) ;; *) fail "w2 radio0 invalid 2g channel: $w2_ch2g" ;; esac
[ "$w1_ch2g" != "$w2_ch2g" ] || fail "w1 and w2 overlapped on 2g channel $w1_ch2g"

w1_tx2g=$(uci_device_opt "$w1_dir/etc/config/wireless" radio0 txpower)
w2_tx2g=$(uci_device_opt "$w2_dir/etc/config/wireless" radio0 txpower)
w1_tx5g=$(uci_device_opt "$w1_dir/etc/config/wireless" radio1 txpower)
w2_tx5g=$(uci_device_opt "$w2_dir/etc/config/wireless" radio1 txpower)
[ "$w1_tx2g" = "11" ] && [ "$w2_tx2g" = "11" ] || fail "expected 2g txpower 11, got w1=$w1_tx2g w2=$w2_tx2g"
[ "$w1_tx5g" = "15" ] && [ "$w2_tx5g" = "15" ] || fail "expected 5g client txpower 15, got w1=$w1_tx5g w2=$w2_tx5g"

# 802.11r/k/v + config/usteer assertions on w1 & w2.
w1_md=$(uci_iface_opt "$w1_dir/etc/config/wireless" radio1 "Headwires-RF-Test" mobility_domain)
w2_md=$(uci_iface_opt "$w2_dir/etc/config/wireless" radio1 "Headwires-RF-Test" mobility_domain)
[ -n "$w1_md" ] && [ "$w1_md" = "$w2_md" ] || fail "mobility_domain mismatch: w1=$w1_md w2=$w2_md"
[ "$(uci_iface_opt "$w1_dir/etc/config/wireless" radio1 "Headwires-RF-Test" ft_psk_generate_local)" = "0" ] || fail "w1 missing ft_psk_generate_local 0"
[ "$(uci_iface_opt "$w2_dir/etc/config/wireless" radio1 "Headwires-RF-Test" ft_psk_generate_local)" = "0" ] || fail "w2 missing ft_psk_generate_local 0"
[ "$(uci_iface_opt "$w1_dir/etc/config/wireless" radio1 "Headwires-RF-Test" nasid)" = "$w1_id" ] || fail "w1 nasid mismatch"
[ "$(uci_iface_opt "$w2_dir/etc/config/wireless" radio1 "Headwires-RF-Test" nasid)" = "$w2_id" ] || fail "w2 nasid mismatch"
[ "$(uci_iface_opt "$w1_dir/etc/config/wireless" radio1 "Headwires-RF-Test" rrm_neighbor_report)" = "1" ] || fail "w1 missing rrm_neighbor_report 1"
[ "$(uci_iface_opt "$w1_dir/etc/config/wireless" radio1 "Headwires-RF-Test" rrm_beacon_report)" = "1" ] || fail "w1 missing rrm_beacon_report 1"
[ "$(uci_iface_opt "$w1_dir/etc/config/wireless" radio1 "Headwires-RF-Test" bss_transition)" = "1" ] || fail "w1 missing bss_transition 1"
[ "$(uci_iface_opt "$w2_dir/etc/config/wireless" radio1 "Headwires-RF-Test" rrm_neighbor_report)" = "1" ] || fail "w2 missing rrm_neighbor_report 1"
[ "$(uci_iface_opt "$w2_dir/etc/config/wireless" radio1 "Headwires-RF-Test" rrm_beacon_report)" = "1" ] || fail "w2 missing rrm_beacon_report 1"
[ "$(uci_iface_opt "$w2_dir/etc/config/wireless" radio1 "Headwires-RF-Test" bss_transition)" = "1" ] || fail "w2 missing bss_transition 1"
[ -n "$(uci_iface_lists "$w1_dir/etc/config/wireless" radio1 "Headwires-RF-Test" rrm_neighbor)" ] || fail "w1 missing rrm_neighbor"
[ -n "$(uci_iface_lists "$w2_dir/etc/config/wireless" radio1 "Headwires-RF-Test" rrm_neighbor)" ] || fail "w2 missing rrm_neighbor"

# Pairwise FT key symmetry: w1's r1kh for w2 == w2's r0kh for w1, and K(w1,w2) != K(w2,w1).
k_w1_w2=$(uci_iface_lists "$w1_dir/etc/config/wireless" radio1 "Headwires-RF-Test" r1kh \
	| awk -F, -v b="$w2_bssid_5g" '$1 == b { print $3; exit }')
k_w2_r0_w1=$(uci_iface_lists "$w2_dir/etc/config/wireless" radio1 "Headwires-RF-Test" r0kh \
	| awk -F, -v b="$w1_bssid_5g" -v id="$w1_id" '$1 == b && $2 == id { print $3; exit }')
k_w2_w1=$(uci_iface_lists "$w2_dir/etc/config/wireless" radio1 "Headwires-RF-Test" r1kh \
	| awk -F, -v b="$w1_bssid_5g" '$1 == b { print $3; exit }')
[ -n "$k_w1_w2" ] && [ "$k_w1_w2" = "$k_w2_r0_w1" ] \
	|| fail "FT key symmetry mismatch: w1 r1kh=$k_w1_w2, w2 r0kh=$k_w2_r0_w1"
[ -n "$k_w2_w1" ] && [ "$k_w1_w2" != "$k_w2_w1" ] \
	|| fail "pairwise FT keys must be directional: K(w1,w2) == K(w2,w1) == $k_w1_w2"

[ -s "$w1_dir/etc/config/usteer" ] || fail "w1 missing config/usteer"
[ -s "$w2_dir/etc/config/usteer" ] || fail "w2 missing config/usteer"

echo "== (d) adding degraded WIRE w3 (<64 MiB RAM) in gen 2 and checking roaming update & DPP stability"
w1_dpp_sha_before=$(sha256sum "$w1_dir/etc/headwire/identity/dpp_connector" | awk '{print $1}')
w2_dpp_sha_before=$(sha256sum "$w2_dir/etc/headwire/identity/dpp_connector" | awk '{print $1}')

w3_id=$("$P/head" registry add-pending --state "$head_state" --site test-site --pubkey "$w3_pub" | jq -r '.wire_id')
curl -sf -X POST -H 'Content-Type: application/json' \
	-d "{\"wire_id\":\"$w3_id\"}" "$api_base/api/wires/approve" >/dev/null

cat > "$P/intent2.json" <<EOF
{
  "site": {
    "site_id": "test-site",
    "name": "RfRoamingTest",
    "domain": "test",
    "country": "US",
    "mgmt_vlan": 99,
    "meshing": true,
    "adoption": "open"
  },
  "vlans": [
    { "id": 10, "name": "lan" }
  ],
  "zones": [],
  "ssids": [
    {
      "name": "Headwires-RF-Test",
      "vlan": 10,
      "passphrase": "testpassphrase123",
      "security": "sae-mixed"
    }
  ],
  "port_profiles": [],
  "wires": [
    { "wire_id": "$w1_id", "pubkey": "$w1_pub", "name": "w1" },
    { "wire_id": "$w2_id", "pubkey": "$w2_pub", "name": "w2" },
    { "wire_id": "$w3_id", "pubkey": "$w3_pub", "name": "w3" }
  ]
}
EOF
"$P/head" intent propose --state "$head_state" --file "$P/intent2.json" >/dev/null

HW_PREFIX="$w3_dir" HW_MEMTOTAL_KB=32768 \
	HW_IW_BIN="$w3_dir/sbin/mock-iw" HW_IWINFO_BIN="$w3_dir/sbin/mock-iwinfo" \
	"$P/headwire" -B > "$P/w3-agent.log" 2>&1 &
w3_agent_pid=$!

wait_ubus_jq "$w3_sock" headwire.safety "w3 generation 2 converged" \
	'.generation == 2 and .confirm_pending == false'
wait_ubus_jq "$w1_sock" headwire.safety "w1 generation 2 converged" \
	'.generation == 2 and .confirm_pending == false'
wait_ubus_jq "$w2_sock" headwire.safety "w2 generation 2 converged" \
	'.generation == 2 and .confirm_pending == false'

dev3_json=$(ubus -s "$w3_sock" call headwire.device info)
printf '%s\n' "$dev3_json" | jq -e '.degraded == true and .memtotal_kb == 32768' >/dev/null \
	|| fail "w3 did not report degraded == true: $dev3_json"

# w3 keeps 802.11r/k/v in config/wireless and omits config/usteer (§2.3).
[ "$(uci_iface_opt "$w3_dir/etc/config/wireless" radio1 "Headwires-RF-Test" ieee80211r)" = "1" ] || fail "w3 missing ieee80211r 1"
[ "$(uci_iface_opt "$w3_dir/etc/config/wireless" radio1 "Headwires-RF-Test" ieee80211k)" = "1" ] || fail "w3 missing ieee80211k 1"
[ "$(uci_iface_opt "$w3_dir/etc/config/wireless" radio1 "Headwires-RF-Test" ieee80211v)" = "1" ] || fail "w3 missing ieee80211v 1"
[ ! -e "$w3_dir/etc/config/usteer" ] || fail "degraded w3 unexpectedly received /etc/config/usteer"
[ ! -e "$w3_dir/etc/headwire/config/running/config/usteer" ] || fail "degraded w3 running gen contains config/usteer"

# w1 & w2 now hold r0kh/r1kh and rrm_neighbor entries for w3.
w3_bssid_5g=$(uci_iface_opt "$w3_dir/etc/config/wireless" radio1 "Headwires-RF-Test" macaddr)
[ -n "$w3_bssid_5g" ] || fail "w3 missing client macaddr on radio1"
for pair in "w1:$w1_dir" "w2:$w2_dir"; do
	label=${pair%%:*}
	dir=${pair#*:}
	uci_iface_lists "$dir/etc/config/wireless" radio1 "Headwires-RF-Test" r0kh \
		| grep -qF "${w3_bssid_5g},${w3_id}," || fail "$label missing r0kh for w3"
	uci_iface_lists "$dir/etc/config/wireless" radio1 "Headwires-RF-Test" r1kh \
		| grep -qF "${w3_bssid_5g},${w3_bssid_5g}," || fail "$label missing r1kh for w3"
	uci_iface_lists "$dir/etc/config/wireless" radio1 "Headwires-RF-Test" rrm_neighbor \
		| grep -qF "${w3_bssid_5g}," || fail "$label missing rrm_neighbor for w3"
done

# GET /api/rf still redacts all FT keys (including w3 pairs).
rf_after=$(curl -sf "$api_base/api/rf")
# shellcheck disable=SC2016
printf '%s\n' "$rf_after" | jq -e --arg w3 "$w3_id" \
	'.roaming_summary[$w3].usteer_enabled == false and (.roaming_summary[$w3].usteer_peer_addrs | length == 0)' >/dev/null \
	|| fail "unexpected w3 roaming summary in GET /api/rf: $rf_after"
assert_no_ft_keys_leaked "$rf_after" \
	"$w1_dir/etc/config/wireless" \
	"$w2_dir/etc/config/wireless" \
	"$w3_dir/etc/config/wireless"

# w1 & w2 DPP connectors remain byte-identical (§10).
w1_dpp_sha_after=$(sha256sum "$w1_dir/etc/headwire/identity/dpp_connector" | awk '{print $1}')
w2_dpp_sha_after=$(sha256sum "$w2_dir/etc/headwire/identity/dpp_connector" | awk '{print $1}')
[ "$w1_dpp_sha_before" = "$w1_dpp_sha_after" ] || fail "w1 dpp_connector changed after adding w3"
[ "$w2_dpp_sha_before" = "$w2_dpp_sha_after" ] || fail "w2 dpp_connector changed after adding w3"

echo "== RF & ROAMING E2E OK"
