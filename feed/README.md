# headwires-feed

An OpenWrt package feed. No fork — this builds against upstream release
branches, per design §3.

## Building and testing on the host

```bash
nix develop --command cargo test --workspace
nix develop --command cargo build --profile release-device -p headwire --bin headwire -p headwire-fabric --bin headwire-fabric
```

The on-device daemons (`headwire` and `headwire-fabric`) are pure Rust binaries
sharing `headwire-proto` with `head/`, speaking the OpenWrt `ubus` wire protocol
directly over `/var/run/ubus/ubus.sock` with zero C FFI. `headwire` combines the
commit-confirm watchdog (`headwire.safety`), the `sysupgrade` verification and
trigger control plane (`headwire.upgrade`), hardware discovery (`headwire.device`),
Tailscale status (`headwire.tailscale`), Wi-Fi scanning (`headwire.wifi`), and
the Noise XX management transport + `ubusd` relay. `headwire-fabric` owns
`br-fabric` quarantine-before-bridging, raw `0x8899` announcements and Noise XX
link authentication, `wires.signed` gossip, and multi-WIRE root election
(`headwire.fabric`). The dev shell also carries a host `ubusd` (`ubus-as-root`)
for the end-to-end integration suites (`test/safety/run.sh`,
`test/interop/run.sh`, `test/serve/run.sh`, `test/fabric/run.sh`).

## Building for a target

```sh
nix run .#sdk -- feed/sdk-build.sh mediatek/filogic   # all packages
nix run .#sdk -- feed/sdk-build.sh mediatek/filogic headwire
```

If `HW_RUST_BIN_DIR` is set, `feed/sdk-build.sh` packages the prebuilt Rust
binary from that directory; otherwise it cross-compiles it with
`cargo build --profile release-device --target aarch64-unknown-linux-musl`
(override the triple with `HW_RUST_TARGET`). The upstream OpenWrt SDK for the
target, pinned in `flake.nix`, then wraps the binary and init script into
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
| `headwire` | Unified daemon: commit-confirm watchdog, boot counter, `sysupgrade` verifier/trigger, Noise transport, ubus relay (§3, §6.1, §6.2, §6.4, §8) | 1–2 — implemented |
| `headwire-base` | Meta-package, uci-defaults, upgrade-preserved paths | 0 — implemented |
| `headwire-fabric` | Quarantine-before-bridging, `0x8899` announcements & Noise XX link auth, `wires.signed` gossip, multi-WIRE root election (§2.2, §5.1–§5.3, §5.9–§5.11) | 3 — implemented |
| `headwire-wifi` | hostapd/wpa_supplicant glue, backhaul vifs (§5.4, §5.10) | 4 — skeleton |

The skeletons declare their metadata and dependencies and build to nothing.
They exist so the feed indexes and the image profile resolves before the code
lands, not to stand in for it.

## Ordering

`headwire-base` pulls everything in, so an image profile depends on
`headwire-base` alone. `headwire` starts at `START=09` under `procd` respawn
and runs the safety boot sequence before starting the management transport.
