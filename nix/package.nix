{
  lib,
  rustPlatform,
  gobject-introspection,
  pkg-config,
  wrapGAppsHook4,
  bluez,
  cairo,
  dbus,
  fdk_aac,
  gdk-pixbuf,
  glib,
  graphene,
  gtk4,
  libadwaita,
  pango,
  pipewire,
  wayland,
  wireplumber,
}:
let
  cargoToml = lib.importTOML ../linux/Cargo.toml;
  runtimeBins = [
    bluez
    pipewire
    wireplumber
  ];
in
rustPlatform.buildRustPackage {
  pname = cargoToml.package.name;
  version = cargoToml.package.version;

  src = lib.fileset.toSource {
    root = ../linux;
    fileset = lib.fileset.unions [
      ../linux/Cargo.toml
      ../linux/Cargo.lock
      ../linux/src
      ../linux/crates
      ../linux/assets
      ../linux/flatpak
    ];
  };

  cargoLock.lockFile = ../linux/Cargo.lock;

  strictDeps = true;

  nativeBuildInputs = [
    gobject-introspection
    pkg-config
    wrapGAppsHook4
  ];

  buildInputs = [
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

  cargoBuildFlags = [ "--workspace" ];
  cargoCheckFlags = [ "--workspace" ];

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
    license = lib.licenses.agpl3Only;
    maintainers = [
      {
        name = "rushabhp";
        github = "rushabhp-droid";
      }
    ];
    platforms = lib.platforms.linux;
    mainProgram = "librepods";
  };
}
