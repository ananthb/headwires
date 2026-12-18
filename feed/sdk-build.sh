#!/bin/sh
# Build the feed's packages with the OpenWrt SDK for one target.
#
#   nix run .#sdk -- feed/sdk-build.sh [target] [package...]
#
# target defaults to mediatek/filogic; packages default to every package in
# the feed. Set HW_RUST_BIN_DIR to use prebuilt Rust binaries for the target;
# otherwise cargo cross-compiles headwire-safety and headwire-agent with
# --profile release-device before invoking the OpenWrt SDK to package .apks.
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

if [ -z "${HW_RUST_BIN_DIR:-}" ]; then
	rust_target=${HW_RUST_TARGET:-aarch64-unknown-linux-musl}
	cargo build --manifest-path "$repo/Cargo.toml" \
		--profile release-device \
		--target "$rust_target" \
		-p headwire-safety --bin headwire-safety \
		-p headwire-agent --bin headwire-agent
	HW_RUST_BIN_DIR="${CARGO_TARGET_DIR:-$repo/target}/$rust_target/release-device"
fi
export HW_RUST_BIN_DIR

sdk="$repo/.sdk/$HW_OPENWRT_RELEASE-$(echo "$target" | tr / -)"
if [ ! -f "$sdk/.unpacked" ]; then
	rm -rf "$sdk"
	mkdir -p "$sdk"
	tar --zstd -xf "$tarball" -C "$sdk" --strip-components=1
	touch "$sdk/.unpacked"
fi

cd "$sdk"
if ! grep -q '^src-link headwires ' feeds.conf 2>/dev/null; then
	cp feeds.conf.default feeds.conf
	echo "src-link headwires $repo/feed" >> feeds.conf
fi
./scripts/feeds update -a >/dev/null
./scripts/feeds install -a -p headwires >/dev/null

all=""
for d in "$repo"/feed/headwire-*/; do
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
		echo "CONFIG_PACKAGE_$p=m"
	done
} > .config
make defconfig >/dev/null 2>&1

for p in "$@"; do
	make "package/$p/compile" HW_RUST_BIN_DIR="$HW_RUST_BIN_DIR" -j"$(nproc)" V=s > "logs-$p.txt" 2>&1 || {
		tail -40 "logs-$p.txt" >&2
		echo "$p failed; full log: $sdk/logs-$p.txt" >&2
		exit 1
	}
done

out="$repo/build/feed/$(echo "$target" | tr / -)"
mkdir -p "$out"
for p in "$@"; do
	cp bin/packages/*/headwires/"$p"-[0-9]*.apk "$out/"
done
ls -l "$out"
