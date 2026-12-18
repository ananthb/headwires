#!/usr/bin/env bash
# Build flashable, no-SSH OpenWrt sysupgrade images for all devices in
# deploy/images/devices.json using OpenWrt ImageBuilder.
#
# Environment variables:
#   RELEASE_VERSION  Release tag/version (default: git describe or 0.1.0-dev)
#   OUT_DIR          Output directory for images and manifest.json
#                    (default: <repo>/dist/images)
#   HW_RUST_BIN_DIR  Optional directory containing prebuilt `headwire` binary.
#                    If unset, cargo cross-compiles headwire per rust_target.
#   CACHE_DIR        Optional directory to cache ImageBuilder tarballs
#                    (default: <repo>/.cache/imagebuilder)
#   DEVICES_JSON     Optional path to devices.json
#                    (default: <repo>/deploy/images/devices.json)

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"

DEVICES_JSON="${DEVICES_JSON:-${SCRIPT_DIR}/devices.json}"
OUT_DIR="${OUT_DIR:-${REPO_ROOT}/dist/images}"
CACHE_DIR="${CACHE_DIR:-${REPO_ROOT}/.cache/imagebuilder}"

if [[ -z "${RELEASE_VERSION:-}" ]]; then
  if git -C "${REPO_ROOT}" rev-parse --is-inside-work-tree >/dev/null 2>&1; then
    RELEASE_VERSION="$(git -C "${REPO_ROOT}" describe --tags --always --dirty 2>/dev/null || echo "0.1.0-dev")"
    RELEASE_VERSION="${RELEASE_VERSION#v}"
  else
    RELEASE_VERSION="0.1.0-dev"
  fi
fi

# Upstream OpenWrt packages that headwire-base depends on when building images
# directly with ImageBuilder FILES= overlay (no hosted custom apk feed needed).
# -wpad-basic-mbedtls avoids file conflict with wpad-openssl (required for DPP).
HEADWIRE_BASE_UPSTREAM_PKGS="-wpad-basic-mbedtls wpad-openssl ustp lldpd usteer dnsmasq odhcpd firewall4 umdns"

require_cmd() {
  if ! command -v "$1" >/dev/null 2>&1; then
    echo "error: required command not found: $1" >&2
    exit 1
  fi
}

require_cmd jq
require_cmd curl
require_cmd tar
require_cmd zstd
require_cmd sha256sum
require_cmd make
require_cmd install

if [[ ! -f "${DEVICES_JSON}" ]]; then
  echo "error: devices catalog not found: ${DEVICES_JSON}" >&2
  exit 1
fi

OPENWRT_RELEASE="$(jq -r '.openwrt_release' "${DEVICES_JSON}")"
if [[ -z "${OPENWRT_RELEASE}" || "${OPENWRT_RELEASE}" == "null" ]]; then
  echo "error: openwrt_release missing in ${DEVICES_JSON}" >&2
  exit 1
fi

WORK_DIR="$(mktemp -d)"
trap 'rm -rf "${WORK_DIR}"' EXIT

mkdir -p "${CACHE_DIR}" "${OUT_DIR}/${RELEASE_VERSION}"

# Build headwire binary for a given Rust target if HW_RUST_BIN_DIR is not provided.
resolve_rust_bin() {
  local rust_target="$1"
  if [[ -n "${HW_RUST_BIN_DIR:-}" ]]; then
    local bin="${HW_RUST_BIN_DIR}/headwire"
    if [[ ! -x "${bin}" ]]; then
      echo "error: prebuilt binary not found or not executable: ${bin}" >&2
      exit 1
    fi
    printf '%s\n' "${bin}"
    return
  fi

  require_cmd cargo
  local target_dir="${CARGO_TARGET_DIR:-${REPO_ROOT}/target}"
  local bin="${target_dir}/${rust_target}/release-device/headwire"

  if [[ ! -x "${bin}" ]]; then
    echo "==> Cross-compiling headwire for ${rust_target} (profile: release-device)" >&2
    local linker_var
    linker_var="CARGO_TARGET_$(printf '%s' "${rust_target}" | tr '[:lower:]-' '[:upper:]_')_LINKER"
    env "${linker_var}=rust-lld" \
      cargo build \
        --manifest-path "${REPO_ROOT}/Cargo.toml" \
        --profile release-device \
        --target "${rust_target}" \
        -p headwire \
        --bin headwire >&2
  fi

  printf '%s\n' "${bin}"
}

# Stage the ImageBuilder FILES= overlay for a given rust_target.
stage_files_overlay() {
  local rust_target="$1"
  local overlay_dir="${WORK_DIR}/files-${rust_target}"
  if [[ -d "${overlay_dir}" ]]; then
    printf '%s\n' "${overlay_dir}"
    return
  fi

  local headwire_bin
  headwire_bin="$(resolve_rust_bin "${rust_target}")"

  mkdir -p \
    "${overlay_dir}/sbin" \
    "${overlay_dir}/etc/init.d" \
    "${overlay_dir}/etc/uci-defaults" \
    "${overlay_dir}/etc/headwire/config/gen" \
    "${overlay_dir}/etc/headwire/bootstrap/config" \
    "${overlay_dir}/lib/upgrade/keep.d"

  install -m 0755 "${headwire_bin}" "${overlay_dir}/sbin/headwire"
  install -m 0755 "${REPO_ROOT}/feed/headwire/files/headwire-apply" "${overlay_dir}/sbin/headwire-apply"
  install -m 0755 "${REPO_ROOT}/feed/headwire/files/headwire.init" "${overlay_dir}/etc/init.d/headwire"
  install -m 0755 "${REPO_ROOT}/feed/headwire-base/files/99-headwire" "${overlay_dir}/etc/uci-defaults/99-headwire"
  install -m 0644 "${REPO_ROOT}/feed/headwire-base/files/keep.d-headwire" "${overlay_dir}/lib/upgrade/keep.d/headwire"

  printf '%s\n' "${overlay_dir}"
}

# Download, verify sha256sums, and extract OpenWrt ImageBuilder for target/subtarget.
prepare_imagebuilder() {
  local target="$1"
  local subtarget="$2"
  local key="${OPENWRT_RELEASE}-${target}-${subtarget}"
  local ib_dir="${WORK_DIR}/ib-${key}"

  if [[ -d "${ib_dir}" ]]; then
    printf '%s\n' "${ib_dir}"
    return
  fi

  local base_url="https://downloads.openwrt.org/releases/${OPENWRT_RELEASE}/targets/${target}/${subtarget}"
  local tarball="openwrt-imagebuilder-${OPENWRT_RELEASE}-${target}-${subtarget}.Linux-x86_64.tar.zst"
  local cached_tarball="${CACHE_DIR}/${tarball}"
  local cached_sums="${CACHE_DIR}/sha256sums-${key}"

  echo "==> Fetching OpenWrt ${OPENWRT_RELEASE} sha256sums for ${target}/${subtarget}" >&2
  curl -fsSL "${base_url}/sha256sums" -o "${cached_sums}"

  local expected_line
  expected_line="$(grep -E "[ *]${tarball}\$" "${cached_sums}" || true)"
  if [[ -z "${expected_line}" ]]; then
    echo "error: ${tarball} not found in upstream sha256sums" >&2
    exit 1
  fi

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

  echo "==> Extracting ${tarball}" >&2
  mkdir -p "${ib_dir}"
  tar --zstd -xf "${cached_tarball}" -C "${ib_dir}" --strip-components=1

  printf '%s\n' "${ib_dir}"
}

# Expand base_packages + extra_packages into an ImageBuilder PACKAGES string.
build_packages_list() {
  local device_index="$1"
  local raw_pkgs
  raw_pkgs="$(jq -r --argjson i "${device_index}" '
    (.base_packages + .devices[$i].extra_packages) | .[]
  ' "${DEVICES_JSON}")"

  local pkgs=()
  local pkg
  while IFS= read -r pkg; do
    [[ -z "${pkg}" ]] && continue
    if [[ "${pkg}" == "headwire-base" ]]; then
      # shellcheck disable=SC2206
      local expanded=(${HEADWIRE_BASE_UPSTREAM_PKGS})
      pkgs+=("${expanded[@]}")
    else
      pkgs+=("${pkg}")
    fi
  done <<< "${raw_pkgs}"

  printf '%s\n' "${pkgs[*]}"
}

DEVICE_COUNT="$(jq '.devices | length' "${DEVICES_JSON}")"
if [[ "${DEVICE_COUNT}" -eq 0 ]]; then
  echo "error: no devices defined in ${DEVICES_JSON}" >&2
  exit 1
fi

MANIFEST_DEVICES_FILE="${WORK_DIR}/manifest-devices.jsonl"
: > "${MANIFEST_DEVICES_FILE}"

echo "==> Building Headwires ${RELEASE_VERSION} images (OpenWrt ${OPENWRT_RELEASE})"

for ((i = 0; i < DEVICE_COUNT; i++)); do
  dev_id="$(jq -r --argjson i "${i}" '.devices[$i].id' "${DEVICES_JSON}")"
  dev_name="$(jq -r --argjson i "${i}" '.devices[$i].name' "${DEVICES_JSON}")"
  dev_vendor="$(jq -r --argjson i "${i}" '.devices[$i].vendor' "${DEVICES_JSON}")"
  dev_target="$(jq -r --argjson i "${i}" '.devices[$i].target' "${DEVICES_JSON}")"
  dev_subtarget="$(jq -r --argjson i "${i}" '.devices[$i].subtarget' "${DEVICES_JSON}")"
  dev_profile="$(jq -r --argjson i "${i}" '.devices[$i].profile' "${DEVICES_JSON}")"
  dev_rust_target="$(jq -r --argjson i "${i}" '.devices[$i].rust_target' "${DEVICES_JSON}")"

  echo "==> [${dev_id}] ${dev_name} (${dev_target}/${dev_subtarget}, profile=${dev_profile})"

  ib_dir="$(prepare_imagebuilder "${dev_target}" "${dev_subtarget}")"
  files_dir="$(stage_files_overlay "${dev_rust_target}")"
  packages="$(build_packages_list "${i}")"

  echo "==> [${dev_id}] Running ImageBuilder (PACKAGES=${packages})"
  make -C "${ib_dir}" image \
    PROFILE="${dev_profile}" \
    PACKAGES="${packages}" \
    FILES="${files_dir}"

  bin_dir="${ib_dir}/bin/targets/${dev_target}/${dev_subtarget}"
  sysupgrade_bin="$(find "${bin_dir}" -maxdepth 1 -type f -name "*-${dev_profile}-squashfs-sysupgrade.bin" | head -n 1 || true)"
  if [[ -z "${sysupgrade_bin}" ]]; then
    sysupgrade_bin="$(find "${bin_dir}" -maxdepth 1 -type f -name "*-${dev_profile}-*sysupgrade.bin" | head -n 1 || true)"
  fi
  if [[ -z "${sysupgrade_bin}" || ! -f "${sysupgrade_bin}" ]]; then
    echo "error: sysupgrade image not found in ${bin_dir} for profile ${dev_profile}" >&2
    ls -la "${bin_dir}" >&2 || true
    exit 1
  fi

  out_filename="headwires-${RELEASE_VERSION}-${dev_id}-sysupgrade.bin"
  out_path="${OUT_DIR}/${RELEASE_VERSION}/${out_filename}"
  cp "${sysupgrade_bin}" "${out_path}"

  sha256="$(sha256sum "${out_path}" | awk '{print $1}')"
  size="$(wc -c < "${out_path}" | tr -d '[:space:]')"
  stock_url="https://downloads.openwrt.org/releases/${OPENWRT_RELEASE}/targets/${dev_target}/${dev_subtarget}/"
  url_path="/downloads/${RELEASE_VERSION}/${out_filename}"

  echo "==> [${dev_id}] Built ${out_filename} (${size} bytes, sha256=${sha256})"

  jq -n \
    --arg id "${dev_id}" \
    --arg name "${dev_name}" \
    --arg vendor "${dev_vendor}" \
    --arg target "${dev_target}" \
    --arg subtarget "${dev_subtarget}" \
    --arg profile "${dev_profile}" \
    --arg filename "${out_filename}" \
    --arg url_path "${url_path}" \
    --arg sha256 "${sha256}" \
    --argjson size "${size}" \
    --arg stock_openwrt_url "${stock_url}" \
    '{
      id: $id,
      name: $name,
      vendor: $vendor,
      target: $target,
      subtarget: $subtarget,
      profile: $profile,
      filename: $filename,
      url_path: $url_path,
      sha256: $sha256,
      size: $size,
      stock_openwrt_url: $stock_openwrt_url
    }' >> "${MANIFEST_DEVICES_FILE}"
done

BUILT_AT="$(date -u +"%Y-%m-%dT%H:%M:%SZ")"
MANIFEST_PATH="${OUT_DIR}/manifest.json"

jq -s \
  --arg release "${RELEASE_VERSION}" \
  --arg openwrt_release "${OPENWRT_RELEASE}" \
  --arg built_at "${BUILT_AT}" \
  '{
    release: $release,
    openwrt_release: $openwrt_release,
    built_at: $built_at,
    devices: .
  }' "${MANIFEST_DEVICES_FILE}" > "${MANIFEST_PATH}"

echo "==> Wrote manifest to ${MANIFEST_PATH}"
ls -lh "${OUT_DIR}/${RELEASE_VERSION}"
