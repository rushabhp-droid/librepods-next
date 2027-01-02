{
  description = "AirPods liberated from Apple's ecosystem (development shell)";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-unstable";
    fenix = {
      url = "github:nix-community/fenix";
      inputs.nixpkgs.follows = "nixpkgs";
    };
    systems.url = "github:nix-systems/default";
  };

  outputs =
    {
      nixpkgs,
      fenix,
      systems,
      ...
    }:
    let
      forAllSystems =
        f:
        nixpkgs.lib.genAttrs (import systems) (
          system:
          let
            pkgs = nixpkgs.legacyPackages.${system};
            rustToolchain = fenix.packages.${system}.stable.withComponents [
              "cargo"
              "clippy"
              "rust-src"
              "rustc"
              "rustfmt"
            ];
          in
          f { inherit pkgs rustToolchain; }
        );
    in
    {
      devShells = forAllSystems (
        { pkgs, rustToolchain }:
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
            pango
            wayland
          ];
        in
        {
          default = pkgs.mkShell {
            name = "librepods-dev";

            nativeBuildInputs = with pkgs; [
              appstream
              desktop-file-utils
              gobject-introspection
              just
              pkg-config
              rust-analyzer
              rustToolchain
              wrapGAppsHook4
            ];

            inherit buildInputs;

            RUST_SRC_PATH = "${rustToolchain}/lib/rustlib/src/rust/library";
            LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath buildInputs;
          };
        }
      );

      nixosModules = rec {
        librepods = import ./nix/nixos-module.nix;
        default = librepods;
      };

      homeManagerModules = rec {
        librepods = import ./nix/hm-module.nix;
        default = librepods;
      };
    };
}
