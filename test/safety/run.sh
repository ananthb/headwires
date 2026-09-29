#!/bin/sh
# headwire-safety on the host: the real daemon, a real ubusd, under a scratch
# root (HW_PREFIX), driven over ubus the way the HEAD drives it (§6.4).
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

mkdir -p "$P/etc/headwire" "$P/var/run/ubus" "$P/sbin" "$P/bin" "$P/src"
ln -s "$(command -v tar)" "$P/bin/tar"
ln -s "$(command -v rm)" "$P/bin/rm"

# Record which generation each apply saw; fail if the config says to.
cat > "$P/sbin/headwire-apply" <<EOF
#!/bin/sh
t=\$(readlink "$cfg/running")
echo "\$t" >> "$P/applied"
[ ! -e "$cfg/\$t/config/fail" ]
EOF
printf '#!/bin/sh\necho reboot >> "%s/rebooted"\n' "$P" > "$P/sbin/reboot"
chmod +x "$P/sbin/headwire-apply" "$P/sbin/reboot"

echo "== building headwire-safety with HW_PREFIX=$P"
cmake -S "$repo/feed/headwire-safety/src" -B "$P/build" \
	-DCMAKE_C_FLAGS="-DHW_PREFIX=\\\"$P\\\"" >/dev/null
make -C "$P/build" >/dev/null

ubusd -s "$sock" >/dev/null 2>&1 &
ubusd_pid=$!

start() {
	"$P/build/headwire-safety" &
	daemon_pid=$!
	i=0
	until ubus -s "$sock" list headwire.safety >/dev/null 2>&1; do
		i=$((i + 1))
		[ "$i" -gt 50 ] && fail "headwire-safety never registered"
		sleep 0.1
	done
}

stop() {
	kill "$daemon_pid"
	wait "$daemon_pid" 2>/dev/null || true
	daemon_pid=
}

# gen NAME [bootstrap] [fail] -> tarball path
gen() {
	d=$P/src/$1
	mkdir -p "$d/config"
	echo "$1" > "$d/config/network"
	case " $* " in *" bootstrap "*)
		mkdir -p "$d/bootstrap/config"
		echo "$1-bootstrap" > "$d/bootstrap/config/network" ;;
	esac
	case " $* " in *" fail "*) touch "$d/config/fail" ;; esac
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

echo "== boot 6: bootstrap-only, then five minutes of uptime clears the count"
stop
echo 5 > "$P/etc/headwire/bootcount"
rm -f "$P/var/run/headwire.booted"
start
[ "$(link running)" = "$c/bootstrap" ] || fail "running $(link running), want $c/bootstrap"
# The host has been up far longer than five minutes, so the clear is immediate.
[ "$(cat "$P/etc/headwire/bootcount")" = 0 ] || fail "bootcount $(cat "$P/etc/headwire/bootcount")"

echo "== no confirm: the 90 s window expires and lastgood is restored"
apply "$(gen e bootstrap)" || fail "apply e"
sleep 95
[ "$(link running)" = "$c/bootstrap" ] || fail "running $(link running) after expiry"
[ -e "$P/rebooted" ] && fail "rebooted during a rollback that reloaded fine"

echo "== SAFETY OK"
