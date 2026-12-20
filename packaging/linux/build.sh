#!/bin/bash
# Builds the Linux release zip: dist/BingDynamicDesktop-vX.Y.Z-linux.zip with the program,
# README and LICENSE. Needs the WebKitGTK 4.1 and GTK 3 dev packages.
set -euo pipefail
cd "$(dirname "$0")/../.."
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
NAME="BingDynamicDesktop-v$VERSION-linux"
cargo build --release
OUT=target/linux/$NAME
rm -rf "$OUT" && mkdir -p "$OUT"
cp target/release/bing-dynamic-desktop README.md LICENSE "$OUT/"
chmod +x "$OUT/bing-dynamic-desktop"
mkdir -p dist
rm -f "dist/$NAME.zip"
(cd target/linux && zip -qr "../../dist/$NAME.zip" "$NAME")
echo "dist/$NAME.zip"
