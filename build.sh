#!/usr/bin/env bash
# Cross-compile rust-eq-max for Windows from Linux.
# Requires: rustup target add x86_64-pc-windows-gnu  and  mingw-w64 (x86_64-w64-mingw32-gcc).
# Optional: Wine with Inno Setup 6 installed builds the installer too.
set -euo pipefail
cd "$(dirname "$0")"

TARGET=x86_64-pc-windows-gnu
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n1)

cargo build --release --target "$TARGET"
cargo build --release --target "$TARGET" -p rust-eq-max-apo
RUST_EQ_MAX_APO_DLL="$PWD/target/$TARGET/release/rust_eq_max_apo.dll" \
    cargo build --release --target "$TARGET" --features direct --target-dir target/direct

mkdir -p dist
cp "target/$TARGET/release/rust-eq-max.exe" "dist/rust-eq-max-$VERSION-portable.exe"
cp "target/direct/$TARGET/release/rust-eq-max.exe" "dist/rust-eq-max-$VERSION-direct.exe"
echo "Portable exe: dist/rust-eq-max-$VERSION-portable.exe"
echo "Direct exe (no VB-Cable): dist/rust-eq-max-$VERSION-direct.exe"

ISCC="${WINEPREFIX:-$HOME/.wine}/drive_c/Program Files (x86)/Inno Setup 6/ISCC.exe"
if command -v wine >/dev/null && [ -f "$ISCC" ]; then
    # The .iss expects the exe in target\release.
    mkdir -p target/release
    cp "target/$TARGET/release/rust-eq-max.exe" target/release/
    wine "$ISCC" "/DAppVersion=$VERSION" 'installer\rust-eq-max.iss'
    echo "Installer: dist/rust-eq-max-Setup-$VERSION.exe"
else
    echo "Wine + Inno Setup not found: skipped the installer (GitHub Actions builds it on release tags)."
fi
