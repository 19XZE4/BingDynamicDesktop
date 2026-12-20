#!/bin/bash
# Cross-builds the Windows release zip on Linux (needs mingw-w64 and the rustup target
# x86_64-pc-windows-gnu): dist/BingDynamicDesktop-vX.Y.Z-windows.zip with the exe,
# WebView2Loader.dll, README and LICENSE.
set -euo pipefail
cd "$(dirname "$0")/../.."
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
NAME="BingDynamicDesktop-v$VERSION-windows"
cargo build --release --target x86_64-pc-windows-gnu
REL=target/x86_64-pc-windows-gnu/release
OUT=target/windows/$NAME
rm -rf "$OUT" && mkdir -p "$OUT"
# webview2-com-sys ships x86, x64 and arm64 copies of the loader; only the x64 one works with
# this 64-bit exe (the x86 one makes Windows refuse to start it with 0xc000007b).
DLL=$(find "$REL" -path '*/x64/WebView2Loader.dll' | head -1)
if [ -z "$DLL" ] || ! file "$DLL" | grep -q 'PE32+ executable.*x86-64'; then
  echo "error: no x64 WebView2Loader.dll found (got: ${DLL:-nothing})" >&2
  exit 1
fi
cp "$REL/bing-dynamic-desktop.exe" "$DLL" README.md LICENSE "$OUT/"
mkdir -p dist
rm -f "dist/$NAME.zip"
(cd target/windows && zip -qr "../../dist/$NAME.zip" "$NAME")
echo "dist/$NAME.zip"
