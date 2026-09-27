# headwires-feed

An OpenWrt package feed. No fork — this builds against upstream release
branches, per design §3.

## Compile-checking without a buildroot

```bash
nix develop .#device --command cmake -S feed/headwire-safety/src -B build && cmake --build build
```

The dev shell carries host builds of libubox and ubus, so the daemons compile
natively and the API usage gets checked without a cross-compile round trip.
This is not the buildroot: it says nothing about binary size (§2) or about the
target's own libubox, and it links with Apple's `ld` rather than GNU's. A clean
compile here means correct C against the right API, and nothing more.

## Building for a target

```sh
nix run .#sdk -- feed/sdk-build.sh mediatek/filogic   # all packages
nix run .#sdk -- feed/sdk-build.sh mediatek/filogic headwire-agent
```

The upstream OpenWrt SDK for the target, pinned in `flake.nix`, run in an FHS
environment (x86_64 Linux hosts only). Packages land in
`build/feed/<target>/`. The first run compiles the feed's upstream
dependencies and repackages the SDK's kmods, which takes a while; later runs
rebuild only what changed. Add a target by pinning its SDK in `flake.nix`.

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
| `headwire-agent` | Noise transport, ubus proxy (§6.1, §6.2) | 2 — skeleton |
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
