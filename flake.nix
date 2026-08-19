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
          # Monocypher's makefile hardcodes GNU ld's -soname, so the nixpkgs
          # package is linux-only for real. The static library is all the
          # compile-check needs and it is portable C — build just that from
          # the same pinned source.
          monocypher-static = pkgs.stdenv.mkDerivation {
            pname = "monocypher-static";
            inherit (pkgs.monocypher) version src;
            dontConfigure = true;
            buildPhase = ''
              $CC -O2 -I src -c src/monocypher.c -o monocypher.o
              $AR cr libmonocypher.a monocypher.o
            '';
            installPhase = ''
              mkdir -p $out/lib $out/include
              cp libmonocypher.a $out/lib/
              cp src/monocypher.h $out/include/
            '';
          };
        in
        rec {

        # head/ — Go, single static binary, embedded UI (design §7).
        head = pkgs.mkShell {
          name = "headwires-head";
          packages = with pkgs; [
            go
            gopls
            gotools
            go-tools # staticcheck
            jq
          ];
          shellHook = ''
            echo "headwires/head — $(go version)"
          '';
        };

        # feed/ — C against libubox/libubus (design §4, CLAUDE.md).
        #
        # These are host builds of libubox and ubus, for compiling the daemons
        # natively so the API usage and the uloop/ubus call shapes get checked
        # without a full cross-compile round trip.
        #
        # They are NOT a substitute for the buildroot. Real packages are
        # cross-compiled by OpenWrt's ImageBuilder against the target's own
        # libubox, and binary size is a live constraint (§2) that a host build
        # says nothing about. A clean compile here means the code is correct
        # C against the right API, and nothing more.
        device = pkgs.mkShell {
          name = "headwires-device";
          packages = with pkgs; [
            cmake
            pkg-config
            libubox
            ubus
            monocypher-static
            shellcheck
          ];
          shellHook = ''
            echo "headwires/feed — $(cmake --version | head -1)"
            echo "  host libubox/ubus for compile-checking only; not the buildroot"
          '';
        };

        default = pkgs.mkShell {
          name = "headwires";
          inputsFrom = [ head device ];
          shellHook = ''
            echo "headwires dev shell"
            echo "  nix develop .#head    Go toolchain only"
            echo "  nix develop .#device  C toolchain, libubox/ubus, shellcheck"
          '';
        };
      });

      formatter = forAllSystems (pkgs: pkgs.nixpkgs-fmt);
    };
}
