#!/usr/bin/env bash
# Uninstall Rust EQ Max for the current user. Settings and presets in
# ~/.config/rust-eq-max are kept; delete that folder to remove them too.
set -uo pipefail

BIN_DIR="${BIN_DIR:-$HOME/.local/bin}"
DATA_DIR="${XDG_DATA_HOME:-$HOME/.local/share}"
CONF_DIR="${XDG_CONFIG_HOME:-$HOME/.config}"
BIN="$BIN_DIR/rust-eq-max"

if command -v systemctl >/dev/null 2>&1; then
    systemctl --user disable --now rust-eq-max.service >/dev/null 2>&1
fi
pkill -x rust-eq-max >/dev/null 2>&1

# Remove the virtual output device (apps using it move to another device).
[ -x "$BIN" ] && "$BIN" --remove-virtual-device

rm -f "$BIN" \
      "$CONF_DIR/systemd/user/rust-eq-max.service" \
      "$CONF_DIR/autostart/rust-eq-max-engine.desktop" \
      "$DATA_DIR/applications/rust-eq-max.desktop"
rm -rf "$DATA_DIR/rust-eq-max"
command -v systemctl >/dev/null 2>&1 && systemctl --user daemon-reload >/dev/null 2>&1

echo "Rust EQ Max uninstalled. Settings kept in $CONF_DIR/rust-eq-max"
