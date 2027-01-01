# AGENTS.md — LibrePods (`linux/`)

Guidance for AI coding agents working in this repository.

## Development Branch & Scope

- **Active branch:** `main` (the Rust + GTK4/`libadwaita` port replaced the legacy Qt6/QML `linux/` directory).
- **Current Linux version:** `0.3.0` (bump with `just bump-version <ver>` in `linux/`, then refresh `linux/Cargo.lock`).
- **Primary target:** `linux/` (Rust + GTK4 + `libadwaita` + Tokio + BlueZ/`bluer` + native PipeWire/WirePlumber + `ksni` system tray; **PipeWire-only**, no PulseAudio).
- **Do not modify** `android/` unless explicitly asked. Treat `android/`, `docs/`, and `AAP Definitions.md` as read-only protocol and feature references.
- **Do not ever update** the sponsorship links of the original creator (e.g., `FUNDING.yml`, `https://github.com/sponsors/kavishdevar` in `android/app/src/main/java/me/kavishdevar/librepods/billing/FOSSBillingProvider.kt`).

## Repository Map

| Path | Purpose |
| --- | --- |
| `linux/Cargo.toml` | Cargo workspace root (`resolver = "3"`, `edition = "2024"`, `0.3.0`), `[workspace.dependencies]`, `[workspace.lints.clippy]`, and `librepods` binary package |
| `linux/src/main.rs` | CLI flags (`--debug`, `--no-tray`, `--start-minimized`, `--le-debug`, `--version`), `env_logger::Builder` setup, BlueZ D-Bus watcher (reloads `devices.json` on reconnect), `active_airpods` lifecycle map, tray spawn, runtime startup |
| `linux/src/devices/airpods.rs` | `AirPodsDevice` lifecycle (`new() -> bluer::Result<Self>`, `JoinSet` aborted on `Drop`), handshake & retry logging, tray/media/UI event routing |
| `linux/src/devices/nothing.rs` | `NothingDevice` lifecycle (bounds-checked firmware/serial parsing, merges into live `load_devices_map()`) |
| `linux/crates/librepods-core/` | Pure domain types & persistence: `autostart.rs` (XDG `.desktop` autostart), `crypto.rs` (BLE `ah()` helper), `models.rs` (device metadata, typed enums, capabilities, state), `protocol_types.rs` (AACP opcodes, battery, control types, `LeBatteryUpdate`, `parse_mac_reversed`), `settings.rs` (XDG paths, `AppSettings`) |
| `linux/crates/librepods-bluetooth/` | BlueZ/L2CAP/ATT/LE backend: `lib.rs` (shared `connect_seq_packet` helper), `aacp.rs` (L2CAP PSM `0x1001`, `AACPManager`, `connect() -> Result<()>`, bounded mic sender, async device save), `att.rs` (`ATTManager`, `TryFrom<ATTHandles>` for `ATTCCCDHandles`), `discovery.rs` (`AIRPODS_SERVICE_UUID`, `AIRPODS_SERVICE_UUID_STR`), `le.rs` (BLE proximity monitor), `managers.rs` (`DeviceManagers` with `aacp()`/`att()` getters) |
| `linux/crates/librepods-media/` | MPRIS / native PipeWire integration: `controller.rs` (`MediaController`: ear detection pause/resume, `pause_playing_services_sync`, CA ducking, stem track controls, `pw-dump`/`wpctl` helpers with timeouts), `mic.rs` (`EldDecoder` via `libfdk-aac`, `VirtualMic` via `pw-loopback` + `pw-cat` with reusable `pcm_bytes` buffer, bounded `MicStreamController` for `0x58` AAC-ELD 48 kHz mono mic stream) |
| `linux/crates/librepods-ui/` | Native GTK4 + `libadwaita` UI & tray: `window.rs` (`adw::Application`, rail, `teardown_device_views`, Settings w/ Tray & Startup & Launch at Login, Add Device), `style.rs` (`apply_styles()` using `adw::ColorScheme::Default` + layout CSS), `components.rs`, `airpods.rs`, `nothing.rs`, `tray.rs` (`ksni`, `measure_text_width`), `messages.rs` (`BluetoothUIMessage`) |
| `linux/imgs/` | Screenshots used in `linux/README.md` |
| `linux/Justfile` | AppImage packaging, version bumping, and vendored source tarball creation |
| `linux/flatpak/` | Flatpak manifest and metainfo |
| `linux/arch/librepods-git/PKGBUILD`, `linux/arch/librepods-bin/PKGBUILD` | Arch Linux package build scripts (`librepods-git` from `main`, `librepods-bin` from GitHub Release) |
| `linux/README.md` | Linux (Rust + GTK4/`libadwaita`) setup, Nix/Flatpak/Arch/AppImage packaging, and troubleshooting guide |
| `flake.nix`, `default.nix`, `shell.nix`, `nix/` | Nix flake (wraps `bluez`, `pipewire`, & `wireplumber` in `PATH`), overlay, NixOS module (`services.librepods`), Home Manager module (`programs.librepods`), and dev shell |
| `.github/workflows/ci-linux.yml` | CI & automated GitHub Release workflow (watches `linux/**`, `nix/**`, `flake.nix`; publishes releases on `linux-v*` tags and on `main` pushes with a `linux/Cargo.toml` version bump or release/breaking-change commit when the tag does not exist yet) |
| `docs/control_commands.md`, `AAP Definitions.md` | Protocol documentation |

## Build, Test & Lint Commands

Run from repository root (Rust `edition = "2024"` requires a current stable toolchain):

```bash
cargo check --workspace --manifest-path linux/Cargo.toml
cargo build --workspace --manifest-path linux/Cargo.toml
cargo test --workspace --manifest-path linux/Cargo.toml
cargo clippy --workspace --all-targets --manifest-path linux/Cargo.toml
cargo fmt --all --manifest-path linux/Cargo.toml -- --check
```

If working offline (e.g. sandboxed environment), add `--offline` after dependencies are fetched.

System development libraries required: `gtk4`, `libadwaita-1`, `dbus-1` (`libdbus-1-dev`), `fdk-aac` (`libfdk-aac-dev`). Runtime audio tools (PipeWire-only): `pw-dump`, `pw-loopback`, `pw-cat`, `wpctl`. For AppImage packaging, `just`, `linuxdeploy`, and `appimagetool` are used (see `linux/Justfile`).

## Architecture & Coding Conventions

- **Workspace dependency DAG:** `librepods-core` (no internal deps) → `librepods-bluetooth` → `librepods-media`; `librepods-ui` → `librepods-core`, `librepods-bluetooth`; root `librepods` binary wires all four together. Keep pure protocol types, models, settings, crypto, and autostart in `librepods-core` so they stay unit-testable without GTK or BlueZ.
- **Workspace dependencies & lints:** Shared dependencies live in `[workspace.dependencies]` in `linux/Cargo.toml` with minimal features (`bluer` `bluetoothd`+`l2cap`, trimmed `tokio`, `image`/`imageproc` `default-features = false` with `text`). All 5 workspace crates inherit `[workspace.lints.clippy]` (`correctness = "deny"`, `suspicious`/`style`/`complexity`/`perf = "warn"`) via `[lints] workspace = true`.
- **Shared helpers:** Reuse existing helpers instead of duplicating boilerplate — `connect_seq_packet` (`librepods-bluetooth/src/lib.rs`), `parse_mac_reversed` (`librepods-core/src/protocol_types.rs`), `AIRPODS_SERVICE_UUID_STR` (`librepods-bluetooth/src/discovery.rs`), `pause_playing_services_sync` (`librepods-media/src/controller.rs`), `measure_text_width` (`librepods-ui/src/tray.rs`), and `teardown_device_views` (`librepods-ui/src/window.rs`).
- **Formatting (`.editorconfig`):** UTF-8, LF line endings, trailing newline, 4-space indentation for `.rs` (and `.md`, `.cpp`, `.qml`, `.kt`, `.py`), 2-space default.
- **UI styling:** Follow the system GTK4/`libadwaita` color scheme via `adw::ColorScheme::Default` in `style::apply_styles()`; do not add a Dark/Light switcher or force `ForceDark`/`ForceLight` (user `gtk.css` themes such as Noctalia override `libadwaita` at `STYLE_PROVIDER_PRIORITY_USER`). Use solid `@accent_bg_color` / `@accent_fg_color` on the active rail pill, status pill, and checked chip toggles (with `@accent_fg_color` on the active connected dot) for reliable contrast across dark and light themes. Keep only layout CSS for custom classes in `crates/librepods-ui/src/style.rs` (using `@` libadwaita semantic colors) and reusable widgets in `crates/librepods-ui/src/components.rs`. Escape literal `&` as `&amp;` in Adwaita row titles using Pango markup.
- **Fonts & icons:** Use the bundled open-source `DejaVuSans.ttf` (`DejaVu Sans`) in the tray renderer and GTK/Adwaita symbolic icons rather than proprietary `sf_pro.otf` or Apple private-use SF Symbols glyphs.
- **Async & lock hygiene:** Do not spawn a new OS thread + `tokio::runtime::Runtime::new()` per UI action; dispatch async Bluetooth writes onto the shared Tokio runtime handle. Never hold `state.lock().await` across bounded channel `.send().await` or `tokio::fs` I/O — clone/serialize under the lock and drop it first. Store per-device background tasks in a `JoinSet` aborted on `Drop` (`active_airpods` in `main.rs`). Use native PipeWire/WirePlumber CLI helpers (`pw-dump`, `wpctl`, `pw-loopback`, `pw-cat`) — do not reintroduce `libpulse`, `pactl`, or `pacat`. Use bounded channels (`mpsc::channel(64)` + `try_send`) for real-time audio frames.
- **No panics or undocumented `unsafe`:** Avoid `.unwrap()` / `.expect()` in production paths (outside startup runtime invariants in `main.rs`). Guard all packet indexing/slicing with length checks, `data.get(...)`, `as_chunks::<N>()`, or `checked_mul`/`checked_add`. Use `TryFrom` rather than panicking `From`. Keep `main.rs` free of `unsafe` (use `env_logger::Builder::parse_filters` instead of `env::set_var`), and put `// SAFETY:` comments on every `unsafe` block (FFI in `mic.rs`).
- **Sensitive data in logs:** Never log raw BLE proximity keys (`IRK`, `ENC_KEY`) in hex; log only key type and byte length.
- **Settings & disk I/O:** Use the typed `AppSettings` struct in `crates/librepods-core/src/settings.rs` (TOML at `~/.config/librepods/app_settings.toml` with `tray_text_mode` and `stem_control`; ignores legacy `theme` fields; auto-migrates legacy `app_settings.json` from `$XDG_CONFIG_HOME/librepods/` or `$XDG_DATA_HOME/`), `load_preferences_map()` for `~/.config/librepods/preferences.toml` (falls back to legacy `preferences.json`), `load_devices_map()` / `save_devices_map()` for `devices.json` (pretty JSON), and `crates/librepods-core/src/autostart.rs` (`$XDG_CONFIG_HOME/autostart/me.rushabhp.librepods.desktop` with `--start-minimized` and `$APPIMAGE` support). Cache `devices.json` in UI state rather than reading from disk inside render paths or `MyTray::icon_pixmap()`.
- **Tray shutdown:** Emit `BluetoothUIMessage::Quit` from the tray menu so the GTK application shuts down cleanly, rather than calling `std::process::exit(0)` directly.
- **Tests:** Keep state parsing, control-command encoding/decoding, truncated-packet/OOB regressions, `TryFrom<ATTHandles>`, PipeWire `pw-dump`/`wpctl` parsing, autostart desktop generation, and TOML settings/migration round-trip logic pure and unit-tested (`#[cfg(test)] mod tests`). Current baseline: **42 unit tests** passing (`librepods-core`: 20, `librepods-bluetooth`: 14, `librepods-media`: 5, `librepods-ui`: 3).

## Verified AirPods Control Command Byte Values

Reference `android/app/src/main/java/me/kavishdevar/librepods/` alongside `docs/control_commands.md` before changing packet formats:

- `ListeningMode` (`0x0D`): `0x01` Off, `0x02` Noise Cancellation, `0x03` Transparency, `0x04` Adaptive.
- `AllowOffOption` (`0x34`): `0x01` enabled, `0x02` disabled.
- `ConversationDetectConfig` (`0x28`): `0x01` enabled, `0x02` disabled.
- `AdaptiveVolumeConfig` (`0x26`): `0x01` enabled, `0x02` disabled.
- `AutoAncStrength` (`0x2E`): single byte `0..=100` (note: Android slider displays `100 - value` so higher = more noise cancellation; raw byte `0` passes max noise, `100` filters more).
- `OneBudAncMode` (`0x1B`): `0x01` enabled, `0x02` disabled.
- `VolumeSwipeMode` (`0x25`): `0x01` enabled, `0x02` disabled.
- `VolumeSwipeInterval` (`0x23`): `0x01` Default, `0x02` Longer, `0x03` Longest *(verified from Android `AccessibilitySettingsScreen.kt`; differs from `0/1/2` in `docs/control_commands.md`)*.
- `DoubleClickInterval` (`0x17`): `0x00` Default, `0x01` Slower, `0x02` Slowest.
- `ClickHoldInterval` (`0x18`): `0x00` Default, `0x01` Slower, `0x02` Slowest.
- `ClickHoldMode` (`0x16`): `[right_bud, left_bud]`, `0x01` Noise Control, `0x05` Digital Assistant/Siri.
- `ListeningModeConfigs` (`0x1A`): bitmask — `0x01` Off, `0x02` ANC, `0x04` Transparency, `0x08` Adaptive. Keep at least 2 modes enabled.
- `ChimeVolume` (`0x1F`): `[level (0..=100), 0x50]`.
- `MicMode` (`0x01`): `0x00` Automatic, `0x01` Always Right, `0x02` Always Left.
- `CallManagementConfig` (`0x24`): `[0x00, 0x03]` (Mute: single press, Hang Up: double press) or `[0x00, 0x02]` (flipped).
- `EarDetectionConfig` (`0x0A`): `0x01` enabled, `0x02` disabled.
- `AutomaticConnectionConfig` (`0x20`): `0x01` enabled, `0x02` disabled.
- `SleepDetectionConfig` (`0x35`): `0x01` enabled, `0x02` disabled.
- `InCaseToneConfig` (`0x31`): `0x01` enabled, `0x02` disabled.
- `HearingAid` (`0x2C`): `[enrolled, enabled]` (`0x01` yes/enabled, `0x02` no/disabled). Preserve the `enrolled` byte when toggling `enabled`.
- `HearingAssistConfig` (`0x33`): `0x01` enabled, `0x02` disabled.
- `MICROPHONE_STREAM` (`0x58`, AACP opcode): gated on `version3` major `>= 8` (parsed via `split('.').next().parse::<u32>()`; AirPods 3 on `6.x` silently ignore it). Audio frames carry `packet[6] == 0x01 && packet[7] == 0x00` with repeating `[timestamp: u32 LE][len: u8][access_unit]` TLVs from offset `22`; `ASC = [0xF8, 0xE6, 0x30, 0x00]` decodes to ER AAC-ELD, `48,000 Hz` mono, `480` samples (`10 ms`).

Note: Several features (Hearing Aid, Transparency Customization, Loud Sound Reduction) require BlueZ `DeviceID = bluetooth:004C:0000:0000` in `/etc/bluetooth/main.conf` to unlock on hardware (or `services.librepods.spoofAppleVendorId = true;` on NixOS).

## Verification Checklist

Before finishing any change to `linux/`:
1. Run `cargo check --workspace --manifest-path linux/Cargo.toml`
2. Run `cargo test --workspace --manifest-path linux/Cargo.toml`
3. Run `cargo clippy --workspace --all-targets --manifest-path linux/Cargo.toml` (fix any new warnings you introduce)
4. Run `cargo fmt --all --manifest-path linux/Cargo.toml -- --check`
5. Report any checks you could not run (e.g., live Bluetooth hardware testing).
