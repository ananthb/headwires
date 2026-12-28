#!/usr/bin/env bash
# Build the multi-arch Headwires OpenWrt 25.12.6 .apk package feed for one arch.
#
# Usage:
#   deploy/feed/build-feed.sh <aarch64|armv7|x86_64>
#
# Environment variables:
#   OPENWRT_RELEASE  OpenWrt release version (default: 25.12.6)
#   OUT_DIR          Output directory root (default: <repo>/dist/feed)
#                    Outputs land in <OUT_DIR>/<arch>/{packages.adb,*.apk,key.pub}
#   CACHE_DIR        Directory to cache downloaded SDK tarballs
#                    (default: <repo>/.cache/sdk)
#   HW_RUST_BIN_DIR  Optional directory containing prebuilt `headwire`,
#                    `headwire-fabric`, and `headwire-wifi` binaries. If unset,
#                    cargo cross-compiles all three with rust-lld.
#   HEAD_BIN         Optional path to prebuilt `head` binary.
#                    If unset, cargo cross-compiles head using the OpenWrt
#                    SDK's musl GCC toolchain for bundled C deps (rusqlite).

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"

OPENWRT_RELEASE="${OPENWRT_RELEASE:-25.12.6}"
OUT_DIR="${OUT_DIR:-${REPO_ROOT}/dist/feed}"
CACHE_DIR="${CACHE_DIR:-${REPO_ROOT}/.cache/sdk}"

usage() {
  echo "Usage: $0 <aarch64|armv7|x86_64>" >&2
  exit 1
}

if [[ $# -ne 1 ]]; then
  usage
fi

ARCH="$1"
case "${ARCH}" in
  aarch64)
    RUST_TARGET="aarch64-unknown-linux-musl"
    SDK_TARGET="mediatek"
    SDK_SUBTARGET="filogic"
    ;;
  armv7)
    RUST_TARGET="armv7-unknown-linux-musleabihf"
    SDK_TARGET="ipq40xx"
    SDK_SUBTARGET="generic"
    ;;
  x86_64)
    RUST_TARGET="x86_64-unknown-linux-musl"
    SDK_TARGET="x86"
    SDK_SUBTARGET="64"
    ;;
  *)
    echo "error: unsupported arch '${ARCH}' (expected aarch64, armv7, or x86_64)" >&2
    usage
    ;;
esac

require_cmd() {
  if ! command -v "$1" >/dev/null 2>&1; then
    echo "error: required command not found: $1" >&2
    exit 1
  fi
}

require_cmd curl
require_cmd tar
require_cmd zstd
require_cmd sha256sum
require_cmd make
require_cmd awk

WORK_DIR="$(mktemp -d)"
trap 'rm -rf "${WORK_DIR}"' EXIT

mkdir -p "${CACHE_DIR}" "${OUT_DIR}/${ARCH}"

resolve_rust_bin_dir() {
  local bin
  if [[ -n "${HW_RUST_BIN_DIR:-}" ]]; then
    for bin in headwire headwire-fabric headwire-wifi; do
      if [[ ! -x "${HW_RUST_BIN_DIR}/${bin}" ]]; then
        echo "error: prebuilt binary not found or not executable: ${HW_RUST_BIN_DIR}/${bin}" >&2
        exit 1
      fi
    done
    printf '%s\n' "${HW_RUST_BIN_DIR}"
    return
  fi

  require_cmd cargo
  local target_dir="${CARGO_TARGET_DIR:-${REPO_ROOT}/target}"
  local bin_dir="${target_dir}/${RUST_TARGET}/release-device"

  echo "==> Cross-compiling headwire, headwire-fabric, and headwire-wifi for ${RUST_TARGET} (profile: release-device)" >&2
  local linker_var
  linker_var="CARGO_TARGET_$(printf '%s' "${RUST_TARGET}" | tr '[:lower:]-' '[:upper:]_')_LINKER"
  env "${linker_var}=rust-lld" \
    cargo build \
      --manifest-path "${REPO_ROOT}/Cargo.toml" \
      --profile release-device \
      --target "${RUST_TARGET}" \
      -p headwire \
      --bin headwire \
      -p headwire-fabric \
      --bin headwire-fabric \
      -p headwire-wifi \
      --bin headwire-wifi >&2

  for bin in headwire headwire-fabric headwire-wifi; do
    if [[ ! -x "${bin_dir}/${bin}" ]]; then
      echo "error: expected compiled binary at ${bin_dir}/${bin}" >&2
      exit 1
    fi
  done

  printf '%s\n' "${bin_dir}"
}

find_sdk_tool() {
  local sdk_dir="$1"
  local suffix="$2"
  local candidate
  for candidate in "${sdk_dir}"/staging_dir/toolchain-*/bin/*-openwrt-linux-musl*-"${suffix}"; do
    if [[ -x "${candidate}" ]]; then
      printf '%s\n' "${candidate}"
      return
    fi
  done
  echo "error: OpenWrt SDK tool '*-openwrt-linux-musl*-${suffix}' not found under ${sdk_dir}/staging_dir" >&2
  exit 1
}

resolve_head_bin() {
  local sdk_dir="$1"

  if [[ -n "${HEAD_BIN:-}" ]]; then
    if [[ ! -x "${HEAD_BIN}" ]]; then
      echo "error: prebuilt head binary not found or not executable: ${HEAD_BIN}" >&2
      exit 1
    fi
    printf '%s\n' "${HEAD_BIN}"
    return
  fi

  require_cmd cargo
  local target_dir="${CARGO_TARGET_DIR:-${REPO_ROOT}/target}"
  local head_bin="${target_dir}/${RUST_TARGET}/release/head"

  local sdk_gcc sdk_ar
  sdk_gcc="$(find_sdk_tool "${sdk_dir}" gcc)"
  sdk_ar="$(find_sdk_tool "${sdk_dir}" ar)"

  local target_lower target_upper
  target_lower="$(printf '%s' "${RUST_TARGET}" | tr '[:upper:]-' '[:lower:]_')"
  target_upper="$(printf '%s' "${RUST_TARGET}" | tr '[:lower:]-' '[:upper:]_')"

  echo "==> Cross-compiling head for ${RUST_TARGET} (profile: release, cc: $(basename "${sdk_gcc}"))" >&2
  env \
    "STAGING_DIR=${sdk_dir}/staging_dir" \
    "CC_${target_lower}=${sdk_gcc}" \
    "AR_${target_lower}=${sdk_ar}" \
    "CARGO_TARGET_${target_upper}_LINKER=rust-lld" \
    cargo build \
      --manifest-path "${REPO_ROOT}/Cargo.toml" \
      --release \
      --target "${RUST_TARGET}" \
      -p head \
      --bin head >&2

  if [[ ! -x "${head_bin}" ]]; then
    echo "error: expected compiled binary at ${head_bin}" >&2
    exit 1
  fi

  printf '%s\n' "${head_bin}"
}

pkg_config_name() {
  case "$1" in
    head) printf 'headwire-head\n' ;;
    *) printf '%s\n' "$1" ;;
  esac
}

prepare_sdk() {
  local base_url="https://downloads.openwrt.org/releases/${OPENWRT_RELEASE}/targets/${SDK_TARGET}/${SDK_SUBTARGET}"
  local sums_file="${CACHE_DIR}/sha256sums-${OPENWRT_RELEASE}-${SDK_TARGET}-${SDK_SUBTARGET}"

  echo "==> Fetching OpenWrt ${OPENWRT_RELEASE} sha256sums for ${SDK_TARGET}/${SDK_SUBTARGET}" >&2
  curl -fsSL "${base_url}/sha256sums" -o "${sums_file}"

  local expected_line
  expected_line="$(grep -E "[ *]openwrt-sdk-${OPENWRT_RELEASE}-${SDK_TARGET}-${SDK_SUBTARGET}_.*\.Linux-x86_64\.tar\.zst\$" "${sums_file}" | head -n 1 || true)"
  if [[ -z "${expected_line}" ]]; then
    echo "error: SDK tarball for ${SDK_TARGET}/${SDK_SUBTARGET} not found in upstream sha256sums" >&2
    exit 1
  fi

  local tarball
  tarball="$(printf '%s\n' "${expected_line}" | awk '{print $2}' | sed 's/^\*//')"
  local cached_tarball="${CACHE_DIR}/${tarball}"

  if [[ ! -f "${cached_tarball}" ]]; then
    echo "==> Downloading ${tarball}" >&2
    curl -fsSL "${base_url}/${tarball}" -o "${cached_tarball}.tmp"
    mv "${cached_tarball}.tmp" "${cached_tarball}"
  fi

  echo "==> Verifying SHA-256 of ${tarball}" >&2
  (
    cd "${CACHE_DIR}"
    printf '%s\n' "${expected_line}" | sha256sum -c - >&2
  )

  local sdk_dir="${WORK_DIR}/sdk"
  echo "==> Extracting ${tarball}" >&2
  mkdir -p "${sdk_dir}"
  tar --zstd -xf "${cached_tarball}" -C "${sdk_dir}" --strip-components=1

  printf '%s\n' "${sdk_dir}"
}

SDK_DIR="$(prepare_sdk)"
RUST_BIN_DIR="$(resolve_rust_bin_dir)"
HEAD_BIN_PATH="$(resolve_head_bin "${SDK_DIR}")"

echo "==> Configuring OpenWrt SDK feeds for ${ARCH} (${SDK_TARGET}/${SDK_SUBTARGET})"
cd "${SDK_DIR}"

# Only link the local headwires feed: upstream dependencies (wpad-openssl,
# dnsmasq, firewall4, etc.) are already provided by OpenWrt's own repositories
# during ASU builds, so cloning/compiling upstream feeds here is unnecessary.
echo "src-link headwires ${REPO_ROOT}/feed" > feeds.conf

./scripts/feeds update headwires >/dev/null
./scripts/feeds install -a -p headwires >/dev/null

PACKAGES=()
for d in "${REPO_ROOT}"/feed/head "${REPO_ROOT}"/feed/headwire "${REPO_ROOT}"/feed/headwire-*/; do
  [[ -d "${d}" ]] || continue
  PACKAGES+=("$(basename "${d}")")
done

if [[ ${#PACKAGES[@]} -eq 0 ]]; then
  echo "error: no packages found under ${REPO_ROOT}/feed" >&2
  exit 1
fi

{
  printf '# CONFIG_ALL is not set\n'
  printf '# CONFIG_ALL_KMODS is not set\n'
  printf '# CONFIG_ALL_NONSHARED is not set\n'
  printf 'CONFIG_SIGNED_PACKAGES=y\n'
  for pkg in "${PACKAGES[@]}"; do
    printf 'CONFIG_PACKAGE_%s=m\n' "$(pkg_config_name "${pkg}")"
  done
} > .config

make defconfig >/dev/null 2>&1

for pkg in "${PACKAGES[@]}"; do
  echo "==> [${ARCH}] Compiling package/${pkg}"
  make "package/${pkg}/compile" \
    HW_RUST_BIN_DIR="${RUST_BIN_DIR}" \
    HEAD_BIN="${HEAD_BIN_PATH}" \
    -j"$(nproc)" \
    V=s > "logs-${pkg}.txt" 2>&1 || {
      tail -40 "logs-${pkg}.txt" >&2
      echo "error: package ${pkg} failed for ${ARCH}" >&2
      exit 1
    }
done

echo "==> [${ARCH}] Generating signed apk index (packages.adb)"
make package/index V=s > logs-index.txt 2>&1 || {
  tail -40 logs-index.txt >&2
  echo "error: package/index failed for ${ARCH}" >&2
  exit 1
}

FEED_BIN_DIR="$(find bin/packages -type d -name headwires | head -n 1 || true)"
if [[ -z "${FEED_BIN_DIR}" || ! -f "${FEED_BIN_DIR}/packages.adb" ]]; then
  echo "error: packages.adb not found under bin/packages/*/headwires" >&2
  find bin/packages -maxdepth 3 >&2 || true
  exit 1
fi

KEY_PUB=""
if [[ -f "${SDK_DIR}/public-key.pem" ]]; then
  KEY_PUB="${SDK_DIR}/public-key.pem"
elif [[ -f "${SDK_DIR}/key-build.pub" ]]; then
  KEY_PUB="${SDK_DIR}/key-build.pub"
else
  echo "error: SDK signing public key (public-key.pem or key-build.pub) not found" >&2
  exit 1
fi

ARCH_OUT="${OUT_DIR}/${ARCH}"
rm -rf "${ARCH_OUT}"
mkdir -p "${ARCH_OUT}"

cp "${FEED_BIN_DIR}/packages.adb" "${ARCH_OUT}/packages.adb"
cp "${FEED_BIN_DIR}"/*.apk "${ARCH_OUT}/"
cp "${KEY_PUB}" "${ARCH_OUT}/key.pub"

# Sanity-check that every binary package actually carries a compiled binary
# (an empty skeleton .apk is ~1 KB; real static Rust packages are >> 50 KB).
for bin_pkg in headwire headwire-fabric headwire-wifi headwire-head; do
  apk_file="$(find "${ARCH_OUT}" -maxdepth 1 -type f -name "${bin_pkg}-[0-9]*.apk" | head -n 1 || true)"
  if [[ -z "${apk_file}" ]]; then
    echo "error: expected built package for ${bin_pkg} in ${ARCH_OUT}" >&2
    exit 1
  fi
  apk_size="$(wc -c < "${apk_file}")"
  if [[ "${apk_size}" -lt 51200 ]]; then
    echo "error: ${apk_file} is suspiciously small (${apk_size} bytes); binary missing?" >&2
    exit 1
  fi
done

echo "==> [${ARCH}] Published feed artifacts to ${ARCH_OUT}:"
ls -lh "${ARCH_OUT}"
