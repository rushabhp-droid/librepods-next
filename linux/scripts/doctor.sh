#!/usr/bin/env bash
set -euo pipefail

ok()   { printf '  [OK]   %s\n' "$1"; }
warn() { printf '  [WARN] %s\n' "$1"; }
info() { printf '  [INFO] %s\n' "$1"; }

echo "LibrePods Linux Diagnostics"
echo "==========================="

echo
echo "BlueZ:"
if command -v bluetoothd >/dev/null 2>&1; then
    bt_ver="$(bluetoothd --version 2>/dev/null || echo 'unknown')"
    ok "bluetoothd found (version: ${bt_ver})"
elif [[ -x /usr/lib/bluetooth/bluetoothd ]]; then
    bt_ver="$(/usr/lib/bluetooth/bluetoothd --version 2>/dev/null || echo 'unknown')"
    ok "bluetoothd found at /usr/lib/bluetooth/bluetoothd (version: ${bt_ver})"
elif [[ -x /usr/libexec/bluetooth/bluetoothd ]]; then
    bt_ver="$(/usr/libexec/bluetooth/bluetoothd --version 2>/dev/null || echo 'unknown')"
    ok "bluetoothd found at /usr/libexec/bluetooth/bluetoothd (version: ${bt_ver})"
else
    warn "bluetoothd not found"
fi

if command -v systemctl >/dev/null 2>&1; then
    if systemctl is-active --quiet bluetooth 2>/dev/null; then
        ok "bluetooth.service is active"
    else
        warn "bluetooth.service is not active (run: sudo systemctl enable --now bluetooth)"
    fi
fi

BT_CONF="/etc/bluetooth/main.conf"
if [[ -r "$BT_CONF" ]]; then
    if grep -Eq '^[[:space:]]*DeviceID[[:space:]]*=[[:space:]]*bluetooth:004C:0000:0000([[:space:]]|$)' "$BT_CONF"; then
        ok "VendorID spoofing set (DeviceID = bluetooth:004C:0000:0000)"
    else
        warn "VendorID spoofing not configured in ${BT_CONF} (needed for Hearing Aid / Transparency Customization / Loud Sound Reduction)"
        info "Add 'DeviceID = bluetooth:004C:0000:0000' under [General] and restart bluetooth.service"
    fi

    if grep -Eq '^[[:space:]]*Experimental[[:space:]]*=[[:space:]]*true([[:space:]]|$)' "$BT_CONF"; then
        ok "BlueZ Experimental = true is enabled (BLE monitor supported)"
    else
        warn "BlueZ Experimental = true is not set in ${BT_CONF} (BLE proximity monitor may fail with UnknownMethod)"
    fi
else
    warn "Cannot read ${BT_CONF}"
fi

echo
echo "Audio & Media Controls:"
using_pipewire=false
if command -v systemctl >/dev/null 2>&1 && systemctl --user is-active --quiet wireplumber 2>/dev/null; then
    using_pipewire=true
    ok "wireplumber user service is active"
    wp_dir="${XDG_CONFIG_HOME:-$HOME/.config}/wireplumber/wireplumber.conf.d"
    if [[ -d "$wp_dir" ]] && grep -RqsE 'bluez5\.dummy-avrcp-player[[:space:]]*=[[:space:]]*true' "$wp_dir"; then
        ok "PipeWire dummy AVRCP player is enabled"
    else
        warn "bluez5.dummy-avrcp-player = true not found in ${wp_dir}"
        info "Create ${wp_dir}/51-bluez-avrcp.conf with monitor.bluez.properties = { bluez5.dummy-avrcp-player = true }"
    fi
    if systemctl --user is-active --quiet mpris-proxy 2>/dev/null; then
        warn "mpris-proxy is running alongside wireplumber (recommended to disable mpris-proxy)"
    fi
else
    info "wireplumber user service not active (assuming PulseAudio or other audio stack)"
fi

if [[ "$using_pipewire" == false ]] && command -v systemctl >/dev/null 2>&1; then
    if systemctl --user is-active --quiet mpris-proxy 2>/dev/null; then
        ok "mpris-proxy user service is active"
    else
        warn "mpris-proxy is not active (stem play/pause/skip may not work on PulseAudio)"
    fi
fi

if command -v pactl >/dev/null 2>&1; then
    ok "pactl found ($(pactl --version 2>/dev/null | head -n1))"
else
    warn "pactl not found"
fi

echo
echo "Tools & Environment:"
for cmd in bluetoothctl dbus-send; do
    if command -v "$cmd" >/dev/null 2>&1; then
        ok "${cmd} found"
    else
        warn "${cmd} not found"
    fi
done

autostart_file="${XDG_CONFIG_HOME:-$HOME/.config}/autostart/me.rushabhp.librepods.desktop"
if [[ -f "$autostart_file" ]]; then
    info "Launch at Login enabled (${autostart_file})"
else
    info "Launch at Login not enabled"
fi
