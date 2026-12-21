#!/bin/sh
# headwire safety + upgrade on the host: the real daemon (--safety-only),
# a real ubusd, under a scratch root (HW_PREFIX), driven over ubus the way
# the HEAD drives it (§6.4, §8).
#
#   nix develop .#device --command sh test/safety/run.sh
#
# headwire-apply and reboot are stand-ins that record what they were asked to
# do; the store, the links and the decisions are the real code. Takes about
# two minutes, most of it one real 90 s confirm window.
set -eu

repo=$(cd "$(dirname "$0")/../.." && pwd)
P=$(mktemp -d)
cfg=$P/etc/headwire/config
sock=$P/var/run/ubus/ubus.sock
daemon_pid='' ubusd_pid=''

cleanup() {
	[ -n "$daemon_pid" ] && kill "$daemon_pid" 2>/dev/null || true
	[ -n "$ubusd_pid" ] && kill "$ubusd_pid" 2>/dev/null || true
	rm -rf "$P"
}
trap cleanup EXIT

fail() { echo "FAIL: $*" >&2; exit 1; }
link() { readlink "$cfg/$1" 2>/dev/null || echo -; }
last_applied() { tail -n 1 "$P/applied" 2>/dev/null || echo -; }
call() { ubus -s "$sock" call headwire.safety "$@"; }
call_upgrade() { ubus -s "$sock" call headwire.upgrade "$@"; }

mkdir -p "$P/etc/headwire" "$P/var/run/ubus" "$P/sbin" "$P/bin" "$P/src" "$P/tmp/sysinfo"
ln -s "$(command -v tar)" "$P/bin/tar"
ln -s "$(command -v rm)" "$P/bin/rm"
echo "glinet,gl-mt3000" > "$P/tmp/sysinfo/board_name"

# Record which generation each apply saw; fail if the config says to.
cat > "$P/sbin/headwire-apply" <<EOF
#!/bin/sh
t=\$(readlink "$cfg/running")
echo "\$t" >> "$P/applied"
[ ! -e "$cfg/\$t/config/fail" ]
EOF
printf '#!/bin/sh\necho reboot >> "%s/rebooted"\n' "$P" > "$P/sbin/reboot"
chmod +x "$P/sbin/headwire-apply" "$P/sbin/reboot"

echo "== building headwire"
cargo build --manifest-path "$repo/Cargo.toml" -p headwire --bin headwire --bin hwtest-cosign >/dev/null
bin="${CARGO_TARGET_DIR:-$repo/target}/debug/headwire"
cosign_helper="${CARGO_TARGET_DIR:-$repo/target}/debug/hwtest-cosign"

ubusd -s "$sock" >/dev/null 2>&1 &
ubusd_pid=$!

start() {
	env "$@" HW_PREFIX="$P" "$bin" --safety-only &
	daemon_pid=$!
	i=0
	until ubus -s "$sock" list headwire.safety >/dev/null 2>&1 \
		&& ubus -s "$sock" list headwire.upgrade >/dev/null 2>&1; do
		i=$((i + 1))
		[ "$i" -gt 50 ] && fail "headwire never registered ubus objects"
		sleep 0.1
	done
}

stop() {
	kill "$daemon_pid"
	wait "$daemon_pid" 2>/dev/null || true
	daemon_pid=
}

# gen NAME [bootstrap] [fail] [gen=N] -> tarball path
gen() {
	d=$P/src/$1
	mkdir -p "$d/config"
	echo "$1" > "$d/config/network"
	for arg in "$@"; do
		case "$arg" in
		bootstrap)
			mkdir -p "$d/bootstrap/config"
			echo "$1-bootstrap" > "$d/bootstrap/config/network" ;;
		fail)
			touch "$d/config/fail" ;;
		gen=*)
			printf '{"generation": %s, "wire_id": "test", "files": {}}\n' "${arg#gen=}" > "$d/manifest.json" ;;
		esac
	done
	tar -czf "$P/src/$1.tar.gz" -C "$d" .
	echo "$P/src/$1.tar.gz"
}

apply() { call apply "{\"tarball\":\"$1\"}" >/dev/null 2>&1; }

start

echo "== fresh WIRE, generation with no bootstrap subtree: refused"
if apply "$(gen nobootstrap)"; then fail "applied with nothing to roll back to"; fi
[ "$(link running)" = - ] || fail "refused apply still moved running"

echo "== first apply: lastgood is its own bootstrap subtree"
apply "$(gen a bootstrap)" || fail "first apply"
a=$(link running)
[ "$(link lastgood)" = "$a/bootstrap" ] || fail "lastgood $(link lastgood), want $a/bootstrap"
[ "$(link bootstrap)" = "$a/bootstrap" ] || fail "bootstrap $(link bootstrap), want $a/bootstrap"

echo "== restart inside the window: rolls back to it"
stop; start
[ "$(link running)" = "$a/bootstrap" ] || fail "running $(link running) after restart"
[ "$(last_applied)" = "$a/bootstrap" ] || fail "applied $(last_applied)"

echo "== confirmed apply: its bootstrap becomes the one held"
apply "$(gen b bootstrap)" || fail "apply b"
b=$(link running)
call confirm >/dev/null
[ "$(link bootstrap)" = "$b/bootstrap" ] || fail "bootstrap $(link bootstrap), want $b/bootstrap"
[ "$(link lastgood)" = "$a/bootstrap" ] || fail "lastgood $(link lastgood)"

echo "== next confirm: unreferenced generations pruned"
apply "$(gen c bootstrap)" || fail "apply c"
c=$(link running)
call confirm >/dev/null
[ -d "$cfg/$a" ] && fail "$a still present with nothing pointing at it"
[ -d "$cfg/$b" ] || fail "$b pruned while lastgood"

echo "== apply whose reload fails: immediate revert to lastgood"
if apply "$(gen d bootstrap fail)"; then fail "failed reload reported success"; fi
[ "$(link running)" = "$c" ] || fail "running $(link running), want $c"

echo "== inline tarball_b64: rejects invalid args, applies manifest generation 42"
tb_m=$(gen m bootstrap gen=42)
b64_m=$(base64 < "$tb_m" | tr -d '\n')
if call apply '{}' >/dev/null 2>&1; then fail "accepted apply with neither tarball nor tarball_b64"; fi
if call apply "{\"tarball\":\"$tb_m\",\"tarball_b64\":\"$b64_m\"}" >/dev/null 2>&1; then
	fail "accepted apply with both tarball and tarball_b64"
fi
if call apply '{"tarball_b64":"not!valid!b64!"}' >/dev/null 2>&1; then
	fail "accepted invalid base64"
fi
[ "$(link running)" = "$c" ] || fail "rejected apply moved running to $(link running)"

call apply "{\"tarball_b64\":\"$b64_m\"}" >/dev/null || fail "apply tarball_b64"
[ ! -e "$P/var/run/headwire-apply.tar.gz" ] || fail "temp tarball left behind"
m=$(link running)
st=$(call status)
printf '%s\n' "$st" | grep -q '"generation": 42' || fail "status missing generation 42: $st"
printf '%s\n' "$st" | grep -q '"confirm_pending": true' || fail "status missing confirm_pending true: $st"

call confirm >/dev/null
st=$(call status)
printf '%s\n' "$st" | grep -q '"confirm_pending": false' || fail "confirm did not clear confirm_pending: $st"
printf '%s\n' "$st" | grep -q '"generation": 42' || fail "confirm lost generation 42: $st"

echo "== headwire.upgrade check: verifies SHA-256 + cosign + fwtool trailer + board compat"
fw_img="$P/src/test-sysupgrade.bin"
fw_meta='{"metadata_version":1,"supported_devices":["glinet,gl-mt3000"],"version":{"version":"25.12.5"}}'
fw_meta_len=${#fw_meta}
fw_total=$((fw_meta_len + 16))
fw_b2=$(((fw_total >> 8) & 255))
fw_b3=$((fw_total & 255))
{
	printf 'FAKE-OPENWRT-IMAGE'
	printf '%s' "$fw_meta"
	# 16-byte fwimage_trailer: magic("FWx0"), crc32(0), type(1=INFO), pad(0,0,0), size(BE u32)
	printf 'FWx0\000\000\000\000\001\000\000\000\000\000'
	printf '%b' "\\$(printf '%03o' "$fw_b2")\\$(printf '%03o' "$fw_b3")"
} > "$fw_img"
fw_sha=$(sha256sum "$fw_img" | awk '{print $1}')

# Unsigned image must be refused.
if call_upgrade check "{\"path\":\"$fw_img\",\"sha256\":\"$fw_sha\"}" >/dev/null 2>&1; then
	fail "upgrade check accepted unsigned image"
fi

# Sign fixture with a freshly generated P-384 test keypair.
"$cosign_helper" "$fw_img" "$P/etc/headwire/cosign.pub" "$fw_img.sigstore.json"

chk=$(call_upgrade check "{\"path\":\"$fw_img\",\"sha256\":\"$fw_sha\"}")
printf '%s\n' "$chk" | grep -q '"compatible": true' || fail "upgrade check not compatible: $chk"
printf '%s\n' "$chk" | grep -q '"board": "glinet,gl-mt3000"' || fail "upgrade check wrong board: $chk"
printf '%s\n' "$chk" | grep -q '"version": "25.12.5"' || fail "upgrade check wrong version: $chk"

# Verify explicit bundle_b64 without sidecar also passes.
fw_bundle_b64=$(base64 < "$fw_img.sigstore.json" | tr -d '\n')
mv "$fw_img.sigstore.json" "$fw_img.sigstore.json.bak"
if call_upgrade check "{\"path\":\"$fw_img\",\"sha256\":\"$fw_sha\"}" >/dev/null 2>&1; then
	fail "upgrade check accepted image after sidecar removal"
fi
chk_b64=$(call_upgrade check "{\"path\":\"$fw_img\",\"sha256\":\"$fw_sha\",\"bundle_b64\":\"$fw_bundle_b64\"}")
printf '%s\n' "$chk_b64" | grep -q '"compatible": true' || fail "upgrade check bundle_b64 not compatible: $chk_b64"
mv "$fw_img.sigstore.json.bak" "$fw_img.sigstore.json"

if call_upgrade check "{\"path\":\"$fw_img\",\"sha256\":\"0000000000000000000000000000000000000000000000000000000000000000\"}" >/dev/null 2>&1; then
	fail "upgrade check accepted wrong sha256"
fi

# Wrong public key must be rejected.
cp "$P/etc/headwire/cosign.pub" "$P/etc/headwire/cosign.pub.orig"
"$cosign_helper" "$fw_img" "$P/etc/headwire/cosign.pub" "$P/src/other.sigstore.json"
if call_upgrade check "{\"path\":\"$fw_img\",\"sha256\":\"$fw_sha\"}" >/dev/null 2>&1; then
	fail "upgrade check accepted image signed by wrong key"
fi
mv "$P/etc/headwire/cosign.pub.orig" "$P/etc/headwire/cosign.pub"

echo "== boot 6: bootstrap-only, then five minutes of uptime clears the count"
stop
echo 5 > "$P/etc/headwire/bootcount"
rm -f "$P/var/run/headwire.booted"
start HW_STABLE_UPTIME_MS=1
[ "$(link running)" = "$m/bootstrap" ] || fail "running $(link running), want $m/bootstrap"
# Override the 5-minute threshold in test mode so freshly booted CI VMs clear immediately.
[ "$(cat "$P/etc/headwire/bootcount")" = 0 ] || fail "bootcount $(cat "$P/etc/headwire/bootcount")"

echo "== no confirm: the 90 s window expires and lastgood is restored"
apply "$(gen e bootstrap)" || fail "apply e"
sleep 95
[ "$(link running)" = "$m/bootstrap" ] || fail "running $(link running) after expiry"
[ -e "$P/rebooted" ] && fail "rebooted during a rollback that reloaded fine"

echo "== SAFETY OK"
