#!/bin/bash
# Builds BingDynamicDesktop.app (Apple Silicon + Intel in one binary) and zips it as
# dist/BingDynamicDesktop-vX.Y.Z-macos.zip. Run on a Mac with Xcode command line tools and
# rustup targets aarch64-apple-darwin and x86_64-apple-darwin.
set -euo pipefail
cd "$(dirname "$0")/../.."
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
NAME="BingDynamicDesktop-v$VERSION-macos"
export MACOSX_DEPLOYMENT_TARGET=10.15

cargo build --release --target aarch64-apple-darwin
cargo build --release --target x86_64-apple-darwin

OUT=target/macos/$NAME
APP="$OUT/Bing Dynamic Desktop.app"
rm -rf "$OUT" && mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
lipo -create -output "$APP/Contents/MacOS/bing-dynamic-desktop" \
  target/aarch64-apple-darwin/release/bing-dynamic-desktop \
  target/x86_64-apple-darwin/release/bing-dynamic-desktop
sed "s/@VERSION@/$VERSION/g" packaging/macos/Info.plist > "$APP/Contents/Info.plist"

# App icon: the tray's sun, drawn by the app itself at each size iconutil wants.
ICONSET=target/macos/AppIcon.iconset
rm -rf "$ICONSET" && mkdir -p "$ICONSET"
for s in 16 32 128 256 512; do
  "$APP/Contents/MacOS/bing-dynamic-desktop" --write-icon "$ICONSET/icon_${s}x${s}.png" "$s"
  "$APP/Contents/MacOS/bing-dynamic-desktop" --write-icon "$ICONSET/icon_${s}x${s}@2x.png" "$((s * 2))"
done
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/AppIcon.icns"

cp README.md LICENSE "$OUT/"
# Ad-hoc signature: required for Apple Silicon. Not notarized, so the first launch needs
# right-click > Open (see README).
codesign --force --deep --sign - "$APP"
mkdir -p dist
rm -f "dist/$NAME.zip"
(cd target/macos && ditto -c -k --keepParent "$NAME" "../../dist/$NAME.zip")
echo "dist/$NAME.zip"
