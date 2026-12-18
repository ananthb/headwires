# headwires-feed

An OpenWrt package feed. No fork — this builds against upstream release
branches, per design §3.

## Building and testing on the host

```bash
nix develop --command cargo test --workspace
nix develop --command cargo build --profile release-device -p headwire-safety -p headwire-agent --bin headwire-agent
```

The on-device daemons (`headwire-safety`, `headwire-agent`) are pure Rust
binaries sharing `headwire-proto` with `head/`, speaking the OpenWrt `ubus`
wire protocol directly over `/var/run/ubus/ubus.sock` with zero C FFI. The
dev shell also carries a host `ubusd` (`ubus-as-root`) for the end-to-end
integration suites (`test/safety/run.sh`, `test/interop/run.sh`,
`test/serve/run.sh`).

## Building for a target

```sh
nix run .#sdk -- feed/sdk-build.sh mediatek/filogic   # all packages
nix run .#sdk -- feed/sdk-build.sh mediatek/filogic headwire-agent
```

If `HW_RUST_BIN_DIR` is set, `feed/sdk-build.sh` packages the prebuilt Rust
binaries from that directory; otherwise it cross-compiles them with
`cargo build --profile release-device --target aarch64-unknown-linux-musl`
(override the triple with `HW_RUST_TARGET`). The upstream OpenWrt SDK for the
target, pinned in `flake.nix`, then wraps the binaries and init scripts into
`.apk` packages in `build/feed/<target>/` (x86_64 Linux hosts only). Add a
target by pinning its SDK in `flake.nix`.

## Wiring it into a full buildroot

```sh
echo "src-link headwires $(pwd)/feed" >> openwrt/feeds.conf
cd openwrt && ./scripts/feeds update headwires && ./scripts/feeds install -a -p headwires
```

`src-link` rather than `src-git` during development: the feed is symlinked, so
edits here appear in the buildroot without a commit-and-push cycle. Release
builds use `src-git` pinned to a tag.

## Packages

| Package | Contents | Phase |
|---|---|---|
| `headwire-safety` | Commit-confirm watchdog, boot counter (§6.4) | 1 — implemented |
| `headwire-base` | Meta-package, uci-defaults, upgrade-preserved paths | 0 — implemented |
| `headwire-agent` | Noise transport, ubus proxy (§6.1, §6.2) | 2 — implemented |
| `headwire-fabric` | Announcements, port roles, uplink election (§5) | 3 — skeleton |
| `headwire-wifi` | hostapd/wpa_supplicant glue, backhaul vifs (§5.4, §5.10) | 3 — skeleton |

The skeletons declare their metadata and dependencies and build to nothing.
They exist so the feed indexes and the image profile resolves before the code
lands, not to stand in for it.

`headwire-safety` is deliberately not a dependency of `headwire-agent` and
never becomes one. See invariant 2, and the note in §3 about an earlier
revision that folded the two together.

## Ordering

`headwire-base` pulls everything in, so an image profile depends on
`headwire-base` alone. Build order otherwise follows the phases: safety before
transport, transport before fabric, because every later phase pushes configs
that can sever access and the watchdog is what makes that iterable.
