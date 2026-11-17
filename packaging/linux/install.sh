#!/usr/bin/env bash
# Install Rust EQ Max for the current user (no root needed).
#   ./install.sh
# Installs ~/.local/bin/rust-eq-max, an app-menu entry, and starts the engine
# at login (systemd user service, or XDG autostart when systemd is missing).
set -euo pipefail
cd "$(dirname "$0")"

BIN_DIR="${BIN_DIR:-$HOME/.local/bin}"
DATA_DIR="${XDG_DATA_HOME:-$HOME/.local/share}"
CONF_DIR="${XDG_CONFIG_HOME:-$HOME/.config}"
BIN="$BIN_DIR/rust-eq-max"
UNIT="$CONF_DIR/systemd/user/rust-eq-max.service"
DESKTOP="$DATA_DIR/applications/rust-eq-max.desktop"
AUTOSTART="$CONF_DIR/autostart/rust-eq-max-engine.desktop"

have() { command -v "$1" >/dev/null 2>&1; }
# Copy a template, substituting @BIN@ with the installed binary path.
render() { mkdir -p "$(dirname "$2")"; sed "s|@BIN@|$BIN|g" "$1" > "$2.tmp"; chmod 644 "$2.tmp"; mv "$2.tmp" "$2"; }

if ! { have pw-cat && have pw-cli && have pw-dump; } && ! { have pactl && have parec && have pacat; }; then
    echo "warning: no sound server tools found. Install one of:" >&2
    echo "  Debian/Ubuntu: sudo apt install pipewire-bin      (or: pulseaudio-utils)" >&2
    echo "  Fedora:        sudo dnf install pipewire-utils    (or: pulseaudio-utils)" >&2
    echo "  Arch:          sudo pacman -S pipewire            (or: libpulse)" >&2
fi

# Stop a running copy so the binary can be replaced (upgrade).
if have systemctl; then systemctl --user stop rust-eq-max.service >/dev/null 2>&1 || true; fi
pkill -x rust-eq-max >/dev/null 2>&1 || true

mkdir -p "$BIN_DIR"
install -m 755 rust-eq-max "$BIN"
install -Dm 755 uninstall.sh "$DATA_DIR/rust-eq-max/uninstall.sh"
render rust-eq-max.desktop "$DESKTOP"

if have systemctl && systemctl --user show-environment >/dev/null 2>&1; then
    render rust-eq-max.service "$UNIT"
    rm -f "$AUTOSTART"
    systemctl --user daemon-reload
    systemctl --user enable --now rust-eq-max.service
    echo "Engine installed as a systemd user service (starts at login)."
else
    render rust-eq-max-engine.desktop "$AUTOSTART"
    nohup "$BIN" --engine >/dev/null 2>&1 &
    echo "Engine added to desktop autostart and started."
fi

echo
echo "Rust EQ Max installed."
echo "  * Open \"Rust EQ Max\" from your app menu (or run: rust-eq-max) to adjust the EQ."
echo "  * In your apps or sound settings, pick \"Rust EQ Max\" as the output device."
echo "  * Uninstall: $DATA_DIR/rust-eq-max/uninstall.sh"
# GNOME has no tray area without the AppIndicator extension.
if [[ "${XDG_CURRENT_DESKTOP:-}" == *GNOME* ]] && have busctl \
    && ! busctl --user status org.kde.StatusNotifierWatcher >/dev/null 2>&1; then
    echo "  * Tray icon: GNOME needs the AppIndicator extension to show it:"
    echo "      sudo apt install gnome-shell-extension-appindicator   (then log out and back in,"
    echo "      and turn it on in the Extensions app if needed)"
fi
case ":$PATH:" in *":$BIN_DIR:"*) ;; *) echo "  * Note: $BIN_DIR is not in your PATH." ;; esac
