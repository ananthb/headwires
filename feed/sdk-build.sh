#!/bin/sh
# Build the feed's packages with the OpenWrt SDK for one target.
#
#   nix run .#sdk -- feed/sdk-build.sh [target] [package...]
#
# target defaults to mediatek/filogic; packages default to every package in
# the feed. Set HW_RUST_BIN_DIR / HEAD_BIN to use prebuilt Rust binaries for
# the target; otherwise cargo cross-compiles headwire, headwire-fabric, and
# headwire-wifi (--profile release-device) and head (--release, using the SDK's
# musl GCC toolchain for bundled SQLite) before invoking the OpenWrt SDK to
# package .apks.
# The SDK is unpacked once into .sdk/ and reused; the feed is src-linked, so
# edits here show up without a commit. Built packages land in
# build/feed/<target>/.
set -eu

target=${1:-mediatek/filogic}
[ $# -gt 0 ] && shift

repo=$(cd "$(dirname "$0")/.." && pwd)
var=HW_SDK_$(echo "$target" | tr / _)
tarball=$(eval "echo \${$var:-}")
if [ -z "$tarball" ]; then
	echo "no SDK pinned for $target (run inside nix run .#sdk)" >&2
	exit 1
fi

sdk="$repo/.sdk/$HW_OPENWRT_RELEASE-$(echo "$target" | tr / -)"
if [ ! -f "$sdk/.unpacked" ]; then
	rm -rf "$sdk"
	mkdir -p "$sdk"
	tar --zstd -xf "$tarball" -C "$sdk" --strip-components=1
	touch "$sdk/.unpacked"
fi

rust_target=${HW_RUST_TARGET:-aarch64-unknown-linux-musl}

if [ -z "${HW_RUST_BIN_DIR:-}" ]; then
	cargo build --manifest-path "$repo/Cargo.toml" \
		--profile release-device \
		--target "$rust_target" \
		-p headwire --bin headwire \
		-p headwire-fabric --bin headwire-fabric \
		-p headwire-wifi --bin headwire-wifi
	HW_RUST_BIN_DIR="${CARGO_TARGET_DIR:-$repo/target}/$rust_target/release-device"
fi
for bin in headwire headwire-fabric headwire-wifi; do
	if [ ! -x "$HW_RUST_BIN_DIR/$bin" ]; then
		echo "error: expected compiled binary at $HW_RUST_BIN_DIR/$bin" >&2
		exit 1
	fi
done
export HW_RUST_BIN_DIR

find_sdk_tool() {
	suffix="$1"
	for candidate in "$sdk"/staging_dir/toolchain-*/bin/*-openwrt-linux-musl*-"$suffix"; do
		if [ -x "$candidate" ]; then
			printf '%s\n' "$candidate"
			return 0
		fi
	done
	echo "error: OpenWrt SDK tool '*-openwrt-linux-musl*-$suffix' not found under $sdk/staging_dir" >&2
	exit 1
}

if [ -z "${HEAD_BIN:-}" ]; then
	sdk_gcc=$(find_sdk_tool gcc)
	sdk_ar=$(find_sdk_tool ar)
	target_lower=$(printf '%s' "$rust_target" | tr '[:upper:]-' '[:lower:]_')
	target_upper=$(printf '%s' "$rust_target" | tr '[:lower:]-' '[:upper:]_')
	env \
		"STAGING_DIR=$sdk/staging_dir" \
		"CC_${target_lower}=$sdk_gcc" \
		"AR_${target_lower}=$sdk_ar" \
		"CARGO_TARGET_${target_upper}_LINKER=rust-lld" \
		cargo build --manifest-path "$repo/Cargo.toml" \
			--release \
			--target "$rust_target" \
			-p head --bin head
	HEAD_BIN="${CARGO_TARGET_DIR:-$repo/target}/$rust_target/release/head"
fi
export HEAD_BIN

pkg_config_name() {
	case "$1" in
		head) printf 'headwire-head\n' ;;
		*) printf '%s\n' "$1" ;;
	esac
}

cd "$sdk"
if ! grep -q '^src-link headwires ' feeds.conf 2>/dev/null; then
	cp feeds.conf.default feeds.conf
	echo "src-link headwires $repo/feed" >> feeds.conf
fi
./scripts/feeds update -a >/dev/null
./scripts/feeds install -a -p headwires >/dev/null

all=""
for d in "$repo"/feed/head "$repo"/feed/headwire "$repo"/feed/headwire-*/; do
	[ -d "$d" ] || continue
	all="$all $(basename "$d")"
done
# shellcheck disable=SC2086
[ $# -eq 0 ] && set -- $all

# The SDK defaults to building every package it knows. Start from nothing but
# the whole feed, whatever is being compiled this run: a .config that changes
# between runs invalidates the SDK's stamps and repackages every kmod.
{
	printf '# CONFIG_ALL is not set\n# CONFIG_ALL_KMODS is not set\n# CONFIG_ALL_NONSHARED is not set\n'
	for p in $all; do
		echo "CONFIG_PACKAGE_$(pkg_config_name "$p")=m"
	done
} > .config
make defconfig >/dev/null 2>&1

for p in "$@"; do
	make "package/$p/compile" \
		HW_RUST_BIN_DIR="$HW_RUST_BIN_DIR" \
		HEAD_BIN="$HEAD_BIN" \
		-j"$(nproc)" V=s > "logs-$p.txt" 2>&1 || {
		tail -40 "logs-$p.txt" >&2
		echo "$p failed; full log: $sdk/logs-$p.txt" >&2
		exit 1
	}
done

out="$repo/build/feed/$(echo "$target" | tr / -)"
mkdir -p "$out"
for p in "$@"; do
	apk_name=$(pkg_config_name "$p")
	cp bin/packages/*/headwires/"$apk_name"-[0-9]*.apk "$out/"
done
ls -l "$out"
