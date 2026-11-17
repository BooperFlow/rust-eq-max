#!/usr/bin/env bash
# Build Rust EQ Max for Linux and package it as
#   dist/rust-eq-max-<version>-linux-<arch>.tar.gz
# The tarball contains the binary plus install.sh / uninstall.sh.
set -euo pipefail
cd "$(dirname "$0")"

VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n1)
NAME="rust-eq-max-$VERSION-linux-$(uname -m)"

cargo build --release

rm -rf "dist/$NAME"
mkdir -p "dist/$NAME"
cp target/release/rust-eq-max packaging/linux/* README.md "dist/$NAME/"
chmod +x "dist/$NAME/install.sh" "dist/$NAME/uninstall.sh"
tar -C dist -czf "dist/$NAME.tar.gz" "$NAME"
rm -rf "dist/$NAME"

echo "Package: dist/$NAME.tar.gz"
