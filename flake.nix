{
  description = "Headwires — an opinionated OpenWrt distribution";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs = { self, nixpkgs }:
    let
      systems = [ "aarch64-darwin" "x86_64-darwin" "aarch64-linux" "x86_64-linux" ];
      forAllSystems = f:
        nixpkgs.lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});
    in
    {
      devShells = forAllSystems (pkgs:
        let
          # On a WIRE every ubus client that matters runs as root, and ubusd
          # skips its ACL for uid 0. A host test runs as a user, so on Linux
          # (SO_PEERCRED) ubusd would refuse its add_object and calls unless a
          # root-owned ACL file names that user. macOS has no SO_PEERCRED and
          # already sees uid 0. Make Linux match both: every client is root.
          ubus-as-root = pkgs.ubus.overrideAttrs (old: {
            postPatch = (old.postPatch or "") + ''
              substituteInPlace ubusd_acl.c \
                --replace-fail 'if (!cl || !cl->uid || !obj)' 'if (1)'
            '';
          });
        in
        rec {

        # head/ — Rust, single static binary, embedded UI (design §7).
        head = pkgs.mkShell {
          name = "headwires-head";
          packages = with pkgs; [
            rustc
            cargo
            rustfmt
            clippy
            rust-analyzer
            pkg-config
            jq
          ];
          shellHook = ''
            echo "headwires/head — $(rustc --version)"
          '';
        };

        # feed/ — pure-Rust device daemons sharing headwire-proto (design §3, §4).
        #
        # Carries the Rust toolchain plus a host ubusd (ubus-as-root) and
        # shellcheck for the host integration suites (test/safety, test/interop,
        # test/serve). Release device binaries are cross-compiled as static musl
        # binaries (`--profile release-device`) and packaged by the OpenWrt SDK.
        device = pkgs.mkShell {
          name = "headwires-device";
          packages = with pkgs; [
            rustc
            cargo
            rustfmt
            clippy
            ubus-as-root
            shellcheck
            jq
          ];
          shellHook = ''
            echo "headwires/feed — $(rustc --version)"
            echo "  pure-Rust device daemons + host ubusd for integration tests"
          '';
        };

        site = pkgs.mkShell {
          name = "headwires-site";
          packages = with pkgs; [
            elmPackages.elm
            elmPackages.elm-format
            nodejs
          ];
          shellHook = ''
            echo "headwires/site — elm $(elm --version)"
          '';
        };

        default = pkgs.mkShell {
          name = "headwires";
          inputsFrom = [ head device site ];
          shellHook = ''
            echo "headwires dev shell"
            echo "  nix develop .#head    Rust toolchain only"
            echo "  nix develop .#device  Rust toolchain, host ubusd, shellcheck"
            echo "  nix develop .#site    Elm + Node toolchain for site/"
            echo "  nix run .#sdk         OpenWrt SDK environment (x86_64 Linux)"
          '';
        };
      });

      # The SDK's toolchain is prebuilt for a conventional Linux filesystem, so
      # it runs inside an FHS environment: `nix run .#sdk -- feed/sdk-build.sh`,
      # or `nix run .#sdk` for a shell. x86_64 Linux only — the only host
      # upstream builds SDKs for.
      packages.x86_64-linux.sdk =
        let
          pkgs = nixpkgs.legacyPackages.x86_64-linux;

          # Upstream's prebuilt cross toolchain plus each target's own
          # libubox/ubus. This, not the host shell, is what says whether the
          # feed builds for a WIRE. Hashes are the release's sha256sums.
          release = "25.12.5";
          sdks = {
            "mediatek/filogic" = pkgs.fetchurl {
              url = "https://downloads.openwrt.org/releases/${release}/targets/mediatek/filogic/openwrt-sdk-${release}-mediatek-filogic_gcc-14.3.0_musl.Linux-x86_64.tar.zst";
              sha256 = "ff4a38a397caa2cfe1c39e18f84ddede14878221b3593c3f2c4cfe24e3ec4c25";
            };
          };
        in
        pkgs.buildFHSEnv {
          name = "headwires-sdk";
          targetPkgs = p: with p; [
            bash coreutils findutils gnugrep gnused gawk diffutils patch
            gnumake gcc binutils pkg-config file which
            perl python3 git wget curl rsync unzip zstd xz bzip2 gzip gnutar
            ncurses ncurses.dev zlib zlib.dev openssl openssl.dev
            gettext swig
          ];
          profile = ''
            export HW_OPENWRT_RELEASE=${release}
          '' + pkgs.lib.concatStrings (pkgs.lib.mapAttrsToList (t: src: ''
            export HW_SDK_${builtins.replaceStrings [ "/" ] [ "_" ] t}=${src}
          '') sdks);
          runScript = "bash";
        };
      formatter = forAllSystems (pkgs: pkgs.nixpkgs-fmt);
    };
}
