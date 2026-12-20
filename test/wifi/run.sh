#!/bin/sh
# End-to-end host integration test for the Phase 4 wireless backhaul (§3, §5.4–
# §5.8, §5.10, §5.11): real head, three unified headwire daemons, three
# headwire-fabric daemons (--sim-bus), three headwire-wifi daemons (--sim-air),
# and three real ubusd instances.
#
# Run from the repo root inside the dev shell:
#   nix develop --command sh test/wifi/run.sh
set -eu

repo=$(cd "$(dirname "$0")/../.." && pwd)
P=$(mktemp -d)
head_state=$P/head-state
sim_dir=$P/sim
air_dir=$P/air
gw_dir=$P/gw
wa_dir=$P/wire-a
wb_dir=$P/wire-b
gw_sock=$gw_dir/var/run/ubus/ubus.sock
wa_sock=$wa_dir/var/run/ubus/ubus.sock
wb_sock=$wb_dir/var/run/ubus/ubus.sock

ubusd_gw_pid=''
ubusd_wa_pid=''
ubusd_wb_pid=''
head_pid=''
gw_agent_pid=''
wa_agent_pid=''
wb_agent_pid=''
gw_fabric_pid=''
wa_fabric_pid=''
wb_fabric_pid=''
gw_wifi_pid=''
wa_wifi_pid=''
wb_wifi_pid=''

cleanup() {
	for p in \
		"$gw_wifi_pid" "$wa_wifi_pid" "$wb_wifi_pid" \
		"$gw_fabric_pid" "$wa_fabric_pid" "$wb_fabric_pid" \
		"$gw_agent_pid" "$wa_agent_pid" "$wb_agent_pid" \
		"$head_pid" \
		"$ubusd_gw_pid" "$ubusd_wa_pid" "$ubusd_wb_pid"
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
		gw-agent.log gw-fabric.log gw-wifi.log \
		wire-a-agent.log wire-a-fabric.log wire-a-wifi.log \
		wire-b-agent.log wire-b-fabric.log wire-b-wifi.log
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

write_air() {
	cat > "$air_dir/air.json.tmp"
	mv "$air_dir/air.json.tmp" "$air_dir/air.json"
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
	option meshing '0'
	list vlan '10'
	list vlan '20'
EOF
}

write_wireless_uci() {
	out=$1
	cat > "$out" <<EOF
config wifi-device 'radio0'
	option band '2g'
	option channel '6'

config wifi-device 'radio1'
	option band '5g'
	option channel '36'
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
if [ -f "$d/etc/headwire/config/running/config/headwire" ]; then
	cp "$d/etc/headwire/config/running/config/headwire" "$d/etc/config/headwire"
fi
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
	write_wireless_uci "$d/etc/config/wireless"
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

wait_file_jq() {
	path=$1
	desc=$2
	shift 2
	i=0
	body=''
	while [ "$i" -lt 200 ]; do
		if [ -s "$path" ]; then
			body=$(cat "$path" 2>/dev/null || true)
			if [ -n "$body" ] && printf '%s\n' "$body" | jq -e "$@" >/dev/null 2>&1; then
				return 0
			fi
		fi
		i=$((i + 1))
		sleep 0.1
	done
	fail "timed out waiting for $desc (last $path: $body)"
}

wait_http_jq() {
	url=$1
	desc=$2
	shift 2
	i=0
	body=''
	while [ "$i" -lt 200 ]; do
		body=$(curl -sf "$url" 2>/dev/null || true)
		if [ -n "$body" ] && printf '%s\n' "$body" | jq -e "$@" >/dev/null 2>&1; then
			return 0
		fi
		i=$((i + 1))
		sleep 0.1
	done
	fail "timed out waiting for $desc (last body: $body)"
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
	# Exactly 3 JWS segments: header.payload.signature.
	old_ifs=$IFS
	IFS=.
	# shellcheck disable=SC2086
	set -- $conn
	IFS=$old_ifs
	[ "$#" -eq 3 ] || fail "$label dpp_connector does not have 3 JWS segments"
	hdr_b64=$1
	pay_b64=$2
	sig_b64=$3
	[ "${#sig_b64}" -eq 128 ] || fail "$label ES384 signature segment length ${#sig_b64}, want 128 (96 bytes)"

	hdr_json=$(b64url_decode "$hdr_b64")
	pay_json=$(b64url_decode "$pay_b64")
	printf '%s\n' "$hdr_json" | jq -e \
		'.alg == "ES384" and .typ == "dppCon" and (.kid | type == "string" and length == 43)' >/dev/null \
		|| fail "$label invalid DPP JWS header: $hdr_json"
	printf '%s\n' "$pay_json" | jq -e \
		'.netAccessKey.kty == "EC"
		 and .netAccessKey.crv == "P-384"
		 and (has("expiry") | not)
		 and any(.groups[]; .groupId == "test-site" and .netRole == "ap")
		 and any(.groups[]; .groupId == "test-site" and .netRole == "sta")' >/dev/null \
		|| fail "$label invalid DPP JWS payload: $pay_json"
}

mkdir -p "$sim_dir" "$air_dir"
setup_wire_root "$gw_dir"
setup_wire_root "$wa_dir"
setup_wire_root "$wb_dir"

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

echo "== starting ubusd for gw, wire-a, and wire-b"
ubusd -s "$gw_sock" >/dev/null 2>&1 &
ubusd_gw_pid=$!
ubusd -s "$wa_sock" >/dev/null 2>&1 &
ubusd_wa_pid=$!
ubusd -s "$wb_sock" >/dev/null 2>&1 &
ubusd_wb_pid=$!
i=0
while [ ! -S "$gw_sock" ] || [ ! -S "$wa_sock" ] || [ ! -S "$wb_sock" ]; do
	i=$((i + 1))
	[ "$i" -gt 50 ] && fail "ubusd instances never came up"
	sleep 0.1
done

echo "== generating identities (X25519 + P-384 DPP)"
for d in "$gw_dir" "$wa_dir" "$wb_dir"; do
	"$P/headwire" --agent-only -d "$d/etc/headwire" -b "$P/missing.json" -B >/dev/null 2>&1 || true
	[ -s "$d/etc/headwire/identity/static.pub" ] || fail "static.pub missing in $d"
	[ -s "$d/etc/headwire/identity/dpp_netaccesskey.pub" ] || fail "dpp_netaccesskey.pub missing in $d"
done
gw_pub=$(od -An -tx1 -v "$gw_dir/etc/headwire/identity/static.pub" | tr -d ' \n')
wa_pub=$(od -An -tx1 -v "$wa_dir/etc/headwire/identity/static.pub" | tr -d ' \n')
wb_pub=$(od -An -tx1 -v "$wb_dir/etc/headwire/identity/static.pub" | tr -d ' \n')

mgmt_port=$((21000 + ($$ % 19000)))
http_port=$((mgmt_port + 1))
api_base="http://127.0.0.1:$http_port"

echo "== bootstrapping HEAD and enrolling gw, wire-a, and wire-b"
"$P/head" bootstrap --state "$head_state" --site test-site \
	--endpoint "127.0.0.1:$mgmt_port" --mgmt-vlan 99 > "$gw_dir/etc/headwire/bootstrap.json"
cp "$gw_dir/etc/headwire/bootstrap.json" "$wa_dir/etc/headwire/bootstrap.json"
cp "$gw_dir/etc/headwire/bootstrap.json" "$wb_dir/etc/headwire/bootstrap.json"

gw_id=$("$P/head" registry add-pending --state "$head_state" --site test-site --pubkey "$gw_pub" | jq -r '.wire_id')
wa_id=$("$P/head" registry add-pending --state "$head_state" --site test-site --pubkey "$wa_pub" | jq -r '.wire_id')
wb_id=$("$P/head" registry add-pending --state "$head_state" --site test-site --pubkey "$wb_pub" | jq -r '.wire_id')
"$P/head" registry approve --state "$head_state" --site test-site --wire "$gw_id" >/dev/null
"$P/head" registry approve --state "$head_state" --site test-site --wire "$wa_id" >/dev/null
"$P/head" registry approve --state "$head_state" --site test-site --wire "$wb_id" >/dev/null

# Sort the two leaf WIREs by wire_id so we deterministically attach gw:lan1 to
# the lower-wire_id leaf while keeping lo <-> hi wired together (§5.6).
if [ "$(printf '%s\n%s\n' "$wa_id" "$wb_id" | sort | head -n1)" = "$wa_id" ]; then
	lo_id=$wa_id; lo_dir=$wa_dir; lo_sock=$wa_sock; lo_pub=$wa_pub
	hi_id=$wb_id; hi_dir=$wb_dir; hi_sock=$wb_sock; hi_pub=$wb_pub
else
	lo_id=$wb_id; lo_dir=$wb_dir; lo_sock=$wb_sock; lo_pub=$wb_pub
	hi_id=$wa_id; hi_dir=$wa_dir; hi_sock=$wa_sock; hi_pub=$wa_pub
fi

cat > "$P/intent1.json" <<EOF
{
  "site": {
    "site_id": "test-site",
    "name": "WifiMeshTest",
    "domain": "test",
    "country": "US",
    "mgmt_vlan": 99,
    "meshing": false,
    "adoption": "open"
  },
  "vlans": [
    { "id": 10, "name": "lan" },
    { "id": 20, "name": "iot" }
  ],
  "zones": [],
  "ssids": [
    {
      "name": "Headwires-Wifi-Test",
      "vlan": 10,
      "passphrase": "testpassphrase123",
      "security": "sae"
    }
  ],
  "port_profiles": [],
  "wires": [
    { "wire_id": "$gw_id", "pubkey": "$gw_pub", "name": "gw" },
    { "wire_id": "$lo_id", "pubkey": "$lo_pub", "name": "leaf-lo" },
    { "wire_id": "$hi_id", "pubkey": "$hi_pub", "name": "leaf-hi" }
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

# Initial wired chain: gw:lan1 <-> lo:lan1 <-> lo:lan2 <-> hi:lan1.
printf '1\n' > "$gw_dir/var/run/headwire.wan_up"
write_links <<EOF
{
  "links": [
    { "a": "$gw_id:lan1", "b": "$lo_id:lan1", "up": true },
    { "a": "$lo_id:lan2", "b": "$hi_id:lan1", "up": true }
  ]
}
EOF

echo "== starting headwire-fabric and headwire-wifi on gw, wire-a, and wire-b"
HW_PREFIX="$gw_dir" HW_FABRIC_FAST_TIMERS=1 \
	"$P/headwire-fabric" --ports lan1,lan2 --sim-bus "$sim_dir" > "$P/gw-fabric.log" 2>&1 &
gw_fabric_pid=$!
HW_PREFIX="$wa_dir" HW_FABRIC_FAST_TIMERS=1 \
	"$P/headwire-fabric" --ports lan1,lan2 --sim-bus "$sim_dir" > "$P/wire-a-fabric.log" 2>&1 &
wa_fabric_pid=$!
HW_PREFIX="$wb_dir" HW_FABRIC_FAST_TIMERS=1 \
	"$P/headwire-fabric" --ports lan1,lan2 --sim-bus "$sim_dir" > "$P/wire-b-fabric.log" 2>&1 &
wb_fabric_pid=$!

HW_PREFIX="$gw_dir" HW_WIFI_FAST_TIMERS=1 \
	"$P/headwire-wifi" --sim-air "$air_dir" > "$P/gw-wifi.log" 2>&1 &
gw_wifi_pid=$!
HW_PREFIX="$wa_dir" HW_WIFI_FAST_TIMERS=1 \
	"$P/headwire-wifi" --sim-air "$air_dir" > "$P/wire-a-wifi.log" 2>&1 &
wa_wifi_pid=$!
HW_PREFIX="$wb_dir" HW_WIFI_FAST_TIMERS=1 \
	"$P/headwire-wifi" --sim-air "$air_dir" > "$P/wire-b-wifi.log" 2>&1 &
wb_wifi_pid=$!

i=0
until ubus -s "$gw_sock" list headwire.fabric >/dev/null 2>&1 \
	&& ubus -s "$wa_sock" list headwire.fabric >/dev/null 2>&1 \
	&& ubus -s "$wb_sock" list headwire.fabric >/dev/null 2>&1 \
	&& ubus -s "$gw_sock" list headwire.backhaul >/dev/null 2>&1 \
	&& ubus -s "$wa_sock" list headwire.backhaul >/dev/null 2>&1 \
	&& ubus -s "$wb_sock" list headwire.backhaul >/dev/null 2>&1; do
	i=$((i + 1))
	[ "$i" -gt 80 ] && fail "headwire-fabric/headwire-wifi never registered ubus objects"
	sleep 0.1
done

echo "== starting unified headwire agents on gw, wire-a, and wire-b"
HW_PREFIX="$gw_dir" "$P/headwire" -B > "$P/gw-agent.log" 2>&1 &
gw_agent_pid=$!
HW_PREFIX="$wa_dir" "$P/headwire" -B > "$P/wire-a-agent.log" 2>&1 &
wa_agent_pid=$!
HW_PREFIX="$wb_dir" "$P/headwire" -B > "$P/wire-b-agent.log" 2>&1 &
wb_agent_pid=$!

for s in "$gw_sock" "$wa_sock" "$wb_sock"; do
	wait_ubus_jq "$s" headwire.safety "initial generation 1 converged" \
		'.generation == 1 and .confirm_pending == false'
done

echo "== (a) verifying meshing is off by default (§5.8)"
for s in "$gw_sock" "$lo_sock" "$hi_sock"; do
	wait_ubus_jq "$s" headwire.backhaul "meshing disabled by default" \
		'.meshing == false and .["bh-ap"] == null and .["bh-sta"] == null'
done
for b in "$air_dir"/*.beacon.json; do
	[ -e "$b" ] && fail "unexpected beacon file while meshing is off: $b"
done

echo "== (b) verifying zero-SSH P-384 / ES384 DPP provisioning (§3, §5.10)"
dpp_csign=$(curl -sf "$api_base/api/backhaul" | jq -r '.dpp_csign')
[ -n "$dpp_csign" ] && [ "$dpp_csign" != "null" ] || fail "GET /api/backhaul missing dpp_csign"
check_dpp_connector "$gw_dir" "gw" "$dpp_csign"
check_dpp_connector "$lo_dir" "leaf-lo ($lo_id)" "$dpp_csign"
check_dpp_connector "$hi_dir" "leaf-hi ($hi_id)" "$dpp_csign"
for s in "$gw_sock" "$lo_sock" "$hi_sock"; do
	wait_ubus_jq "$s" headwire.backhaul "has_dpp_creds true" '.has_dpp_creds == true'
done

echo "== (c) toggling meshing on via POST /api/fabric/meshing -> hot standby (§5.4, §5.8)"
mesh_resp=$(curl -sf -X POST -H 'Content-Type: application/json' \
	-d '{"enabled":true}' "$api_base/api/fabric/meshing")
printf '%s\n' "$mesh_resp" | jq -e '.enabled == true and .generation == 2' >/dev/null \
	|| fail "unexpected POST /api/fabric/meshing response: $mesh_resp"

for s in "$gw_sock" "$lo_sock" "$hi_sock"; do
	wait_ubus_jq "$s" headwire.safety "generation 2 converged" \
		'.generation == 2 and .confirm_pending == false'
	wait_ubus_jq "$s" headwire.backhaul "meshing enabled on backhaul" \
		'.meshing == true'
done

# Wait for gw to activate bh-ap with derived hidden SSID hw-... and 68-byte vendor IE.
wait_ubus_jq "$gw_sock" headwire.backhaul "gw bh-ap active with vendor IE" \
	'.["bh-ap"].active == true
	 and (.["bh-ap"].ssid | startswith("hw-") and length == 15)
	 and (.["bh-ap"].vendor_ie_hex | length == 136)'
[ -s "$air_dir/$gw_id.beacon.json" ] || fail "gw beacon file missing at $air_dir/$gw_id.beacon.json"
backhaul_ssid=$(ubus -s "$gw_sock" call headwire.backhaul status | jq -r '.["bh-ap"].ssid')

# Expose RF links from gw to both leaves and wire up the simulated per-STA 4-addr links.
write_links <<EOF
{
  "links": [
    { "a": "$gw_id:lan1", "b": "$lo_id:lan1", "up": true },
    { "a": "$lo_id:lan2", "b": "$hi_id:lan1", "up": true },
    { "a": "$gw_id:bh-ap.sta1", "b": "$lo_id:bh-sta", "up": true },
    { "a": "$gw_id:bh-ap.sta2", "b": "$hi_id:bh-sta", "up": true }
  ]
}
EOF
write_air <<EOF
{
  "links": [
    { "ap": "$gw_id", "sta": "$lo_id", "rssi_dbm": -45, "phy_rate_mbps": 866, "up": true },
    { "ap": "$gw_id", "sta": "$hi_id", "rssi_dbm": -48, "phy_rate_mbps": 866, "up": true }
  ],
  "sta_events": [
    { "wire_id": "$gw_id", "kind": "connected", "ifname": "bh-ap.sta1", "mac": "02:00:00:00:00:01" },
    { "wire_id": "$gw_id", "kind": "connected", "ifname": "bh-ap.sta2", "mac": "02:00:00:00:00:02" }
  ],
  "dpp_frames": []
}
EOF

# Verify both leaves scan gw, validate DPP connectors, associate bh-sta in hot standby,
# establish Noise XX sessions, and keep bh-sta unbridged while wired path is healthy.
# shellcheck disable=SC2016
wait_ubus_jq "$lo_sock" headwire.backhaul "lo bh-sta associated to gw" \
	--arg gw "$gw_id" --arg ssid "$backhaul_ssid" \
	'.["bh-sta"].active == true and .["bh-sta"].associated == true and .["bh-sta"].ssid == $ssid and .incumbent_parent.wire_id == $gw'
# shellcheck disable=SC2016
wait_ubus_jq "$hi_sock" headwire.backhaul "hi bh-sta associated to gw" \
	--arg gw "$gw_id" --arg ssid "$backhaul_ssid" \
	'.["bh-sta"].active == true and .["bh-sta"].associated == true and .["bh-sta"].ssid == $ssid and .incumbent_parent.wire_id == $gw'

wait_ubus_jq "$gw_sock" headwire.fabric "gw elected root with wired + wireless links" \
	'.is_root == true and .path_cost == 0 and .ports["bh-ap.sta1"].session_up == true and .ports["bh-ap.sta2"].session_up == true'
wait_ubus_jq "$lo_sock" headwire.fabric "lo wired uplink with standby bh-sta" \
	'.uplink_state == "wired" and .path_cost == 10 and .ports["bh-sta"].session_up == true and .ports["bh-sta"].role == "standby" and .ports["bh-sta"].bridged == false'
wait_ubus_jq "$hi_sock" headwire.fabric "hi wired uplink with standby bh-sta" \
	'.uplink_state == "wired" and .path_cost == 20 and .ports["bh-sta"].session_up == true and .ports["bh-sta"].role == "standby" and .ports["bh-sta"].bridged == false'

wait_file_jq "$lo_dir/var/run/headwire-fabric.bridge.json" "lo bh-sta quarantined in bridge.json" \
	'.["bh-sta"].mode == "quarantined"'
wait_file_jq "$hi_dir/var/run/headwire-fabric.bridge.json" "hi bh-sta quarantined in bridge.json" \
	'.["bh-sta"].mode == "quarantined"'

echo "== (d) cutting wired link to gw -> lower wire_id ($lo_id) wins CLAIM, $hi_id stays wired (§5.5, §5.6)"
write_links <<EOF
{
  "links": [
    { "a": "$gw_id:lan1", "b": "$lo_id:lan1", "up": false },
    { "a": "$lo_id:lan2", "b": "$hi_id:lan1", "up": true },
    { "a": "$gw_id:bh-ap.sta1", "b": "$lo_id:bh-sta", "up": true },
    { "a": "$gw_id:bh-ap.sta2", "b": "$hi_id:bh-sta", "up": true }
  ]
}
EOF

wait_ubus_jq "$lo_sock" headwire.fabric "lo fails over to wireless uplink" \
	'.uplink_state == "wireless"
	 and .path_cost == 1000
	 and .ports["bh-sta"].role == "trunk"
	 and .ports["bh-sta"].bridged == true
	 and any(.alerts[]; contains("wired_to_wireless"))'
wait_file_jq "$lo_dir/var/run/headwire-fabric.bridge.json" "lo bh-sta wireless_trunk in bridge.json" \
	'.["bh-sta"].mode == "wireless_trunk" and .["bh-sta"].is_ap_sta == false'

wait_ubus_jq "$hi_sock" headwire.fabric "hi settles wired behind lo wireless uplink" \
	'.uplink_state == "wired"
	 and .path_cost == 1010
	 and .ports["bh-sta"].role == "standby"
	 and .ports["bh-sta"].bridged == false'
wait_file_jq "$hi_dir/var/run/headwire-fabric.bridge.json" "hi bh-sta remains quarantined" \
	'.["bh-sta"].mode == "quarantined"'

echo "== (e) verifying per-STA 4-addr netdev quarantine -> Noise XX -> bridge (§5.10)"
# Disconnect hi's standby bh-ap.sta2, wait for session drop, then emit a fresh
# StaConnected for bh-ap.sta3 linked to hi:bh-sta so we test full dynamic add_sta_port.
write_air <<EOF
{
  "links": [
    { "ap": "$gw_id", "sta": "$lo_id", "rssi_dbm": -45, "phy_rate_mbps": 866, "up": true },
    { "ap": "$gw_id", "sta": "$hi_id", "rssi_dbm": -48, "phy_rate_mbps": 866, "up": true }
  ],
  "sta_events": [
    { "wire_id": "$gw_id", "kind": "connected", "ifname": "bh-ap.sta1", "mac": "02:00:00:00:00:01" },
    { "wire_id": "$gw_id", "kind": "connected", "ifname": "bh-ap.sta2", "mac": "02:00:00:00:00:02" },
    { "wire_id": "$gw_id", "kind": "disconnected", "ifname": "bh-ap.sta2", "mac": "02:00:00:00:00:02" }
  ],
  "dpp_frames": []
}
EOF
wait_ubus_jq "$gw_sock" headwire.fabric "gw removed bh-ap.sta2" \
	'.ports["bh-ap.sta2"] == null and (.sta_ports | index("bh-ap.sta2") == null)'
wait_file_jq "$gw_dir/var/run/headwire-fabric.bridge.json" "gw bh-ap.sta2 quarantined after disconnect" \
	'.["bh-ap.sta2"].mode == "quarantined"'
wait_ubus_jq "$hi_sock" headwire.fabric "hi bh-sta session dropped after sta2 disconnect" \
	'.ports["bh-sta"].session_up == false'

write_links <<EOF
{
  "links": [
    { "a": "$gw_id:lan1", "b": "$lo_id:lan1", "up": false },
    { "a": "$lo_id:lan2", "b": "$hi_id:lan1", "up": true },
    { "a": "$gw_id:bh-ap.sta1", "b": "$lo_id:bh-sta", "up": true },
    { "a": "$gw_id:bh-ap.sta3", "b": "$hi_id:bh-sta", "up": true }
  ]
}
EOF
write_air <<EOF
{
  "links": [
    { "ap": "$gw_id", "sta": "$lo_id", "rssi_dbm": -45, "phy_rate_mbps": 866, "up": true },
    { "ap": "$gw_id", "sta": "$hi_id", "rssi_dbm": -48, "phy_rate_mbps": 866, "up": true }
  ],
  "sta_events": [
    { "wire_id": "$gw_id", "kind": "connected", "ifname": "bh-ap.sta1", "mac": "02:00:00:00:00:01" },
    { "wire_id": "$gw_id", "kind": "connected", "ifname": "bh-ap.sta2", "mac": "02:00:00:00:00:02" },
    { "wire_id": "$gw_id", "kind": "disconnected", "ifname": "bh-ap.sta2", "mac": "02:00:00:00:00:02" },
    { "wire_id": "$gw_id", "kind": "connected", "ifname": "bh-ap.sta3", "mac": "02:00:00:00:00:03" }
  ],
  "dpp_frames": []
}
EOF

wait_ubus_jq "$gw_sock" headwire.fabric "gw authenticates and bridges bh-ap.sta3" \
	'.ports["bh-ap.sta3"].role == "trunk"
	 and .ports["bh-ap.sta3"].session_up == true
	 and .ports["bh-ap.sta3"].bridged == true
	 and (.sta_ports | index("bh-ap.sta3") != null)'
wait_file_jq "$gw_dir/var/run/headwire-fabric.bridge.json" "gw bh-ap.sta3 wireless_trunk is_ap_sta=true" \
	'.["bh-ap.sta3"].mode == "wireless_trunk" and .["bh-ap.sta3"].is_ap_sta == true'
wait_ubus_jq "$hi_sock" headwire.fabric "hi bh-sta re-established Noise XX session in standby" \
	'.ports["bh-sta"].session_up == true and .ports["bh-sta"].role == "standby" and .ports["bh-sta"].bridged == false'

echo "== (f) restoring wired link to gw -> asymmetric failback keeping hot standby (§5.5)"
write_links <<EOF
{
  "links": [
    { "a": "$gw_id:lan1", "b": "$lo_id:lan1", "up": true },
    { "a": "$lo_id:lan2", "b": "$hi_id:lan1", "up": true },
    { "a": "$gw_id:bh-ap.sta1", "b": "$lo_id:bh-sta", "up": true },
    { "a": "$gw_id:bh-ap.sta3", "b": "$hi_id:bh-sta", "up": true }
  ]
}
EOF

wait_ubus_jq "$lo_sock" headwire.fabric "lo fails back to wired and un-bridges bh-sta" \
	'.uplink_state == "wired"
	 and .path_cost == 10
	 and .ports["bh-sta"].role == "standby"
	 and .ports["bh-sta"].bridged == false
	 and .ports["bh-sta"].session_up == true'
wait_file_jq "$lo_dir/var/run/headwire-fabric.bridge.json" "lo bh-sta quarantined after failback" \
	'.["bh-sta"].mode == "quarantined"'
wait_file_jq "$lo_dir/var/run/headwire-wifi.state.json" "lo bh-sta remains associated in hot standby" \
	'.["bh-sta"].active == true and .["bh-sta"].associated == true'
wait_ubus_jq "$hi_sock" headwire.fabric "hi returns to wired cost 20" \
	'.uplink_state == "wired" and .path_cost == 20'

echo "== (g) injecting OTA DPP relay frame -> GET /api/backhaul (§5.11)"
write_air <<EOF
{
  "links": [
    { "ap": "$gw_id", "sta": "$lo_id", "rssi_dbm": -45, "phy_rate_mbps": 866, "up": true },
    { "ap": "$gw_id", "sta": "$hi_id", "rssi_dbm": -48, "phy_rate_mbps": 866, "up": true }
  ],
  "sta_events": [
    { "wire_id": "$gw_id", "kind": "connected", "ifname": "bh-ap.sta1", "mac": "02:00:00:00:00:01" },
    { "wire_id": "$gw_id", "kind": "connected", "ifname": "bh-ap.sta2", "mac": "02:00:00:00:00:02" },
    { "wire_id": "$gw_id", "kind": "disconnected", "ifname": "bh-ap.sta2", "mac": "02:00:00:00:00:02" },
    { "wire_id": "$gw_id", "kind": "connected", "ifname": "bh-ap.sta3", "mac": "02:00:00:00:00:03" }
  ],
  "dpp_frames": [
    {
      "wire_id": "$gw_id",
      "enrollee_mac": "aa:bb:cc:11:22:33",
      "freq_mhz": 5180,
      "frame_type": 0,
      "bootstrap_method": "qr",
      "payload_b64": "AQID"
    }
  ]
}
EOF

# shellcheck disable=SC2016
wait_http_jq "$api_base/api/backhaul" "GET /api/backhaul reports live status and OTA DPP relay" \
	--arg gw "$gw_id" --arg lo "$lo_id" --arg hi "$hi_id" --arg csign "$dpp_csign" \
	'.meshing == true
	 and .dpp_csign == $csign
	 and (.wires | has($gw))
	 and (.wires | has($lo))
	 and (.wires | has($hi))
	 and any(.dpp_relay_events[];
	     .wire_id == $gw
	     and .frame.enrollee_mac == "aa:bb:cc:11:22:33"
	     and .frame.freq_mhz == 5180
	     and .frame.frame_type == 0
	     and .frame.bootstrap_method == "qr"
	     and .frame.payload_b64 == "AQID")'

echo "== WIFI BACKHAUL E2E OK"
