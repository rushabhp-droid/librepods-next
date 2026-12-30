{
  description = "AirPods liberated from Apple's ecosystem";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-unstable";
    crane.url = "github:ipetkov/crane";
    flake-parts.url = "github:hercules-ci/flake-parts";
    flake-compat.url = "https://flakehub.com/f/edolstra/flake-compat/1.tar.gz";
    systems.url = "github:nix-systems/default";
    treefmt-nix.url = "github:numtide/treefmt-nix";
  };

  outputs =
    inputs@{
      self,
      crane,
      flake-parts,
      systems,
      ...
    }:
    flake-parts.lib.mkFlake { inherit inputs; } {
      systems = import systems;
      imports = [
        inputs.treefmt-nix.flakeModule
      ];

      perSystem =
        {
          self',
          pkgs,
          lib,
          ...
        }:
        let
          buildInputs = with pkgs; [
            bluez
            cairo
            dbus
            fdk_aac
            gdk-pixbuf
            glib
            graphene
            gtk4
            libadwaita
            libpulseaudio
            pango
            wayland
          ];

          runtimeBins = with pkgs; [
            bluez
            pulseaudio
          ];

          nativeBuildInputs = with pkgs; [
            gobject-introspection
            pkg-config
            wrapGAppsHook4
          ];

          craneLib = crane.mkLib pkgs;
          unfilteredRoot = ./linux/.;
          src = lib.fileset.toSource {
            root = unfilteredRoot;
            fileset = lib.fileset.unions [
              # Default files from crane (Rust and Cargo workspace files, including crates/)
              (craneLib.fileset.commonCargoSources unfilteredRoot)
              (lib.fileset.maybeMissing ./linux/assets)
              (lib.fileset.maybeMissing ./linux/flatpak)
            ];
          };

          commonArgs = {
            inherit buildInputs nativeBuildInputs src;
            strictDeps = true;
            cargoExtraArgs = "--workspace";
          };

          cargoArtifacts = craneLib.buildDepsOnly commonArgs;

          librepods = craneLib.buildPackage (
            commonArgs
            // {
              inherit cargoArtifacts;
              doCheck = true;

              preFixup = ''
                gappsWrapperArgs+=(
                  --prefix PATH : "${lib.makeBinPath runtimeBins}"
                )
              '';

              postInstall = ''
                install -Dm644 assets/icon.png \
                  "$out/share/icons/hicolor/256x256/apps/me.rushabhp.librepods.png"
                install -Dm644 assets/me.rushabhp.librepods.desktop \
                  "$out/share/applications/me.rushabhp.librepods.desktop"
                install -Dm644 flatpak/me.rushabhp.librepods.metainfo.xml \
                  "$out/share/metainfo/me.rushabhp.librepods.metainfo.xml"
              '';

              meta = {
                description = "AirPods liberated from Apple's ecosystem";
                homepage = "https://github.com/rushabhp-droid/librepods-next";
                license = pkgs.lib.licenses.agpl3Only;
                maintainers = [
                  {
                    name = "rushabhp";
                    github = "rushabhp-droid";
                  }
                ];
                platforms = pkgs.lib.platforms.linux;
                mainProgram = "librepods";
              };
            }
          );
        in
        {
          checks = {
            inherit librepods;
            librepods-clippy = craneLib.cargoClippy (
              commonArgs
              // {
                inherit cargoArtifacts;
                cargoClippyExtraArgs = "--workspace --all-targets -- -D warnings";
              }
            );
          };

          packages = {
            default = librepods;
            inherit librepods;
          };
          apps.default = {
            type = "app";
            program = lib.getExe librepods;
          };

          devShells.default = craneLib.devShell {
            name = "librepods-dev";
            checks = self'.checks;

            # NOTE: cargo and rustc are provided by default.
            packages = with pkgs; [
              appstream
              desktop-file-utils
              just
              rust-analyzer
            ];

            LD_LIBRARY_PATH = lib.makeLibraryPath buildInputs;
          };

          treefmt = {
            programs.nixfmt.enable = pkgs.lib.meta.availableOn pkgs.stdenv.buildPlatform pkgs.nixfmt-rfc-style.compiler;
            programs.nixfmt.package = pkgs.nixfmt-rfc-style;
          };
        };

      flake = {
        overlays.default = final: _prev: {
          librepods = self.packages.${final.stdenv.hostPlatform.system}.default;
        };

        nixosModules = rec {
          librepods = import ./nix/nixos-module.nix { inherit self; };
          default = librepods;
        };

        homeManagerModules = rec {
          librepods = import ./nix/hm-module.nix { inherit self; };
          default = librepods;
        };
      };
    };
}
