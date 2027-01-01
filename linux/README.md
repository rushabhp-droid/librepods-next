# LibrePods for Linux (Rust + GTK4 / libadwaita)

Native Linux desktop application for controlling Apple AirPods (and experimental Nothing earbuds support) over Bluetooth using BlueZ, L2CAP/AACP, PipeWire/WirePlumber/MPRIS, and a system tray indicator.

## Screenshots

### AirPods Controls (Audio)

| Dark (`libadwaita`) | Light (`libadwaita`) |
| :---: | :---: |
| ![AirPods Audio Dark](imgs/airpods-audio-dark.png) | ![AirPods Audio Light](imgs/airpods-audio-light.png) |

### More Device Tabs

| Controls | Calls |
| :---: | :---: |
| ![Controls](imgs/airpods-controls-dark.png) | ![Calls](imgs/airpods-calls-dark.png) |

| Accessibility | Device Info |
| :---: | :---: |
| ![Accessibility](imgs/airpods-accessibility-dark.png) | ![Device Info](imgs/airpods-info-dark.png) |

### Settings

> [!NOTE]
> These screenshots were captured before removing the in-app Theme switcher; LibrePods now follows your system GTK4/`libadwaita` color scheme automatically under **Tray & Startup**.

| Dark (`libadwaita`) | Light (`libadwaita`) |
| :---: | :---: |
| ![Settings Dark](imgs/settings-dark.png) | ![Settings Light](imgs/settings-light.png) |

### Other Views

| Add Device | Disconnected |
| :---: | :---: |
| ![Add Device](imgs/add-device-dark.png) | ![Disconnected](imgs/disconnected-dark.png) |

| Empty State (Dark) | Empty State (Light) |
| :---: | :---: |
| ![LibrePods Dark](imgs/main-dark.png) | ![LibrePods Light](imgs/main-light.png) |

## Features

- **Battery Monitoring:** Live left, right, and charging case battery levels in both the main window and the system tray icon (ring gauge or percentage text mode).
- **Model-Aware Feature Gating:** Displays only the controls supported by the connected AirPods model (for example, AirPods 3 shows stem controls and chime volume without unsupported ANC/Adaptive controls).
- **Noise Control Modes:** Switch between Off, Transparency, Adaptive, and Noise Cancellation on supported models, plus Adaptive Audio strength and Listening Mode cycle configuration.
- **Audio & Calls:** Conversational Awareness, Personalized Volume, Volume Swipe, Mic Mode, Call Management, Ear Detection, Automatic Connection, Sleep Detection, In-Case Tone, and Hearing Aid toggles (hardware/model dependent).
- **Media Integration:** Automatic pause/resume on ear detection, A2DP profile switching, Conversational Awareness volume ducking, and stem double/triple-press track controls via MPRIS and native PipeWire/WirePlumber.
- **High-Quality Mic (AAC-ELD, experimental):** Tray toggle for AirPods `0x58` microphone streaming decoded via `libfdk-aac` (48 kHz mono) into a native PipeWire virtual source (`librepods_mic` via `pw-loopback` + `pw-cat`). Gated on firmware major version `>= 8` (AirPods 3 on `6.x` does not support `0x58`).
- **Desktop Integration:** Native GTK4 + `libadwaita` navigation-rail UI following the system color scheme, device renaming, `ksni` StatusNotifierItem tray, and **Launch at Login** via XDG autostart (`$XDG_CONFIG_HOME/autostart/me.rushabhp.librepods.desktop`).

## Workspace Architecture

`linux/` is structured as a modular Cargo workspace (`edition = "2024"`, `resolver = "3"`):

| Crate / Path | Responsibility |
| --- | --- |
| `crates/librepods-core` | Pure domain types & persistence (no GTK/BlueZ deps): `models`, `protocol_types`, `settings`, `autostart`, `crypto` |
| `crates/librepods-bluetooth` | BlueZ L2CAP/AACP (`PSM 0x1001`), ATT, device discovery, BLE proximity monitor |
| `crates/librepods-media` | MPRIS & native PipeWire/WirePlumber media controller (ear detection, A2DP switching, CA ducking, stem track controls, virtual mic) |
| `crates/librepods-ui` | Native GTK4/`libadwaita` UI, layout CSS (`style.rs`), reusable widgets, `ksni` tray icon |
| `.` (`src/`) | Root `librepods` binary wiring CLI flags, BlueZ D-Bus watcher, device lifecycles, tray, and UI |

Dependency flow:

```
librepods-core
  ├── librepods-bluetooth
  │     └── librepods-media
  └── librepods-ui (also depends on librepods-bluetooth)
        └── librepods (binary)
```

## Prerequisites

Runtime & build dependencies:
- **Rust toolchain:** current stable (`edition = "2024"`)
- **GTK4** (`>= 4.14`) and **libadwaita** (`>= 1.5`)
- **BlueZ** (running `bluetoothd`)
- **D-Bus** development library (`dbus-1`)
- **PipeWire & WirePlumber** (native `pw-dump`, `pw-loopback`, `pw-cat`, and `wpctl` — PipeWire only; no PulseAudio dependency)
- **Fraunhofer FDK AAC** (`libfdk-aac`, for AirPods `0x58` AAC-ELD high-quality mic decoding on firmware `8+`)
- **pkg-config**

### Arch Linux / EndeavourOS / CachyOS

```bash
sudo pacman -S rust gtk4 libadwaita dbus pipewire wireplumber libfdk-aac bluez pkgconf
```

### Debian / Ubuntu (24.04+)

```bash
sudo apt-get install pkg-config libdbus-1-dev pipewire wireplumber libfdk-aac-dev libgtk-4-dev libadwaita-1-dev bluez
```

### Fedora

```bash
sudo dnf install pkg-config dbus-devel pipewire wireplumber fdk-aac-devel gtk4-devel libadwaita-devel bluez
```

## Building, Running & Testing

Run from the repository root:

```bash
# Build
cargo build --workspace --manifest-path linux/Cargo.toml

# Run with debug logging
cargo run --manifest-path linux/Cargo.toml -- --debug

# Verification checks
cargo fmt --all --manifest-path linux/Cargo.toml -- --check
cargo clippy --workspace --all-targets --manifest-path linux/Cargo.toml -- -D warnings
cargo test --workspace --manifest-path linux/Cargo.toml
```

### CLI Flags

| Flag | Description |
| --- | --- |
| `-d`, `--debug` | Enable debug logging |
| `--no-tray` | Disable the system tray icon |
| `--start-minimized` | Start minimized to the tray (used by Launch at Login) |
| `--le-debug` | Enable verbose Bluetooth LE monitor debug logging |
| `-v`, `--version` | Print application version and exit |

### Configuration & Data Paths

- Settings: `$XDG_CONFIG_HOME/librepods/app_settings.toml` (stores `tray_text_mode` and `stem_control`; any legacy `theme` field is ignored; automatically migrates legacy `app_settings.json` from `$XDG_CONFIG_HOME/librepods/` or `$XDG_DATA_HOME/`)
- Per-device preferences: `$XDG_CONFIG_HOME/librepods/preferences.toml` (falls back to legacy `preferences.json` if present)
- Cached devices: `$XDG_DATA_HOME/librepods/devices.json`
- Launch at Login entry: `$XDG_CONFIG_HOME/autostart/me.rushabhp.librepods.desktop` (uses `$APPIMAGE` when running from an AppImage)

## Packaging & Releases

GitHub Releases are published automatically by [`.github/workflows/ci-linux.yml`](../.github/workflows/ci-linux.yml) (binary, AppImage, and vendored source tarball) on `linux-v*` tags and on pushes to `main` that bump the version in `linux/Cargo.toml` or use a release / breaking-change commit message when that tag does not exist yet.

Current `0.3.0` highlights: native PipeWire-only audio backend (no PulseAudio dependency), TOML settings & preferences with automatic legacy JSON migration, trimmed dependencies and smaller release binary (`~5.45 MiB` stripped), and improved dark-theme pill/toggle contrast.

### Arch Linux (`PKGBUILD`)

Separate `PKGBUILD`s are provided under [`arch/`](arch/):

- **Prebuilt release binary (`librepods-bin`, `x86_64`):** [`arch/librepods-bin/PKGBUILD`](arch/librepods-bin/PKGBUILD) downloads the GitHub Release binary and matching desktop metadata.
  ```bash
  cd linux/arch/librepods-bin
  makepkg -si
  ```
- **Build from source (`librepods-git`):** [`arch/librepods-git/PKGBUILD`](arch/librepods-git/PKGBUILD) tracks the `main` branch on upstream GitHub.
  ```bash
  cd linux/arch/librepods-git
  makepkg -si
  ```

> [!NOTE]
> For `librepods-bin`, run `updpkgsums` after the `linux-v<ver>` GitHub Release is published to replace the `SKIP` checksums. For `librepods-git`, edit `source=` if building from a fork or specific release tag.

### Flatpak

Manifest and AppStream metadata live in [`flatpak/`](flatpak/). It uses `org.gnome.Platform` / `org.gnome.Sdk` `48` with `org.freedesktop.Sdk.Extension.rust-stable`.

To build from a local vendored source tarball:

```bash
cd linux
just tarball local
```

Then uncomment the local `path:` source in `flatpak/me.rushabhp.librepods.yaml` (commenting out the remote `url:`/`sha256:`) and run:

```bash
flatpak-builder --user --install --force-clean build-dir flatpak/me.rushabhp.librepods.yaml
```

> [!NOTE]
> Inside a Flatpak sandbox, **Launch at Login** cannot directly write a host `.desktop` path pointing to `/app/bin/librepods`. Configure autostart via your desktop environment or Flatpak portal settings if running as a Flatpak.

### AppImage

Requires `just`, `linuxdeploy`, `appimagetool`, and optionally `linuxdeploy-plugin-gtk.sh` for bundling GTK4/`libadwaita` schemas and modules:

```bash
cd linux
just build-appimage
```

Output is written to `linux/dist/LibrePods-<arch>.AppImage`.

To install directly to a prefix instead of building an AppImage:

```bash
cd linux
just install PREFIX=/usr/local DESTDIR=""
```

### Nix (Flake & Classic)

The package wraps `librepods` with `bluez` (`bluetoothctl`), `pipewire` (`pw-dump`, `pw-loopback`, `pw-cat`), and `wireplumber` (`wpctl`) on `PATH` and installs the desktop entry, icon, and AppStream metadata.

#### Install or Run Without Cloning

```bash
# Run directly
nix run github:rushabhp-droid/librepods-next

# Install into your user profile
nix profile install github:rushabhp-droid/librepods-next
```

#### Build & Develop From a Local Clone

From the repository root:

```bash
# Run directly
nix run

# Build package (outputs to ./result/bin/librepods)
nix build

# Enter dev shell (includes GTK4, libadwaita, BlueZ, PipeWire, WirePlumber, D-Bus, rust-analyzer, just)
nix develop

# Run checks (build + tests + clippy + treefmt)
nix flake check
```

Classic `nix-build` and `nix-shell` are also supported via `default.nix` and `shell.nix` (`flake-compat`).

#### Flake Input

For NixOS, Home Manager, or overlay usage, add `librepods` to your `flake.nix`:

```nix
{
  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-unstable";
    librepods.url = "github:rushabhp-droid/librepods-next";
  };
}
```

#### NixOS Module

Enable Bluetooth, install the package, and optionally configure BlueZ flags for Apple-only features and BLE monitoring:

```nix
# In your NixOS configuration
imports = [ inputs.librepods.nixosModules.default ];

services.librepods = {
  enable = true;
  # installPackage = true;            # default; adds package to environment.systemPackages
  spoofAppleVendorId = true;          # sets DeviceID = bluetooth:004C:0000:0000
  enableBluetoothExperimental = true; # sets Experimental = true for BLE advertisement monitor
};
```

> [!NOTE]
> `services.librepods.enable` sets `hardware.bluetooth.enable = lib.mkDefault true`. After enabling `spoofAppleVendorId`, you may need to re-pair your AirPods for Apple-only features (Hearing Aid, Transparency Customization, Loud Sound Reduction) to unlock.

#### Home Manager Module

Install the package for your user and optionally manage settings, per-device preferences, autostart, or a systemd user service:

```nix
# In your Home Manager configuration
imports = [ inputs.librepods.homeManagerModules.default ];

programs.librepods = {
  enable = true;
  autostart = true;        # creates ~/.config/autostart/me.rushabhp.librepods.desktop (--start-minimized)
  # systemd.enable = true; # alternative to autostart (mutually exclusive, also passes --start-minimized)
  # extraArgs = [ "--debug" ];

  # Optional: omit (leave null) to keep ~/.config/librepods/app_settings.toml writable from the GUI
  settings = {
    tray_text_mode = true;
    stem_control = true;
  };

  # Optional: per-device BLE auto-connect preferences (~/.config/librepods/preferences.toml)
  preferences = {
    "AA:BB:CC:DD:EE:FF".autoConnect = true;
  };
};
```

#### Overlay

To install `pkgs.librepods` directly without using the modules:

```nix
nixpkgs.overlays = [ inputs.librepods.overlays.default ];
environment.systemPackages = [ pkgs.librepods ];
```

## Hardware Setup & Troubleshooting

### Unlocking Apple-Only Features (VendorID Spoofing)

Several AirPods features (Hearing Aid, Transparency Customization, Loud Sound Reduction) only unlock when the host Bluetooth adapter reports Apple's vendor ID. Add this line under `[General]` in `/etc/bluetooth/main.conf`:

```ini
DeviceID = bluetooth:004C:0000:0000
```

Then restart BlueZ and re-pair your AirPods if the info was cached:

```bash
sudo systemctl restart bluetooth
```

### Media Controls (Play / Pause / Skip) Not Working

LibrePods is PipeWire-only. Create `~/.config/wireplumber/wireplumber.conf.d/51-bluez-avrcp.conf`:

```conf
monitor.bluez.properties = {
  bluez5.dummy-avrcp-player = true
}
```

Then run `systemctl --user restart wireplumber`. Do not run `mpris-proxy` alongside WirePlumber.

### BLE Monitor `UnknownMethod` Error

If logs show `org.freedesktop.DBus.Error.UnknownMethod` on `org.bluez.AdvertisementMonitorManager1.RegisterMonitor`, BlueZ experimental features are disabled. Classic Bluetooth / AACP features (battery, ear detection, noise control, renaming, settings) still work normally.
