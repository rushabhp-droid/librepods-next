{
  pkgs ? import <nixpkgs> { },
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
    pango
    wayland
  ];
in
pkgs.mkShell {
  name = "librepods-dev";

  nativeBuildInputs = with pkgs; [
    appstream
    desktop-file-utils
    cargo
    clippy
    gobject-introspection
    just
    pkg-config
    rust-analyzer
    rustc
    rustfmt
    wrapGAppsHook4
  ];

  inherit buildInputs;

  LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath buildInputs;
}
