#!/bin/bash
# Builds the GNOME Shell extension zip the way `gnome-extensions pack` does (metadata.json at the
# zip's root): dist/bing-dynamic-desktop@19xze4.github.io.shell-extension.zip. Upload that file
# at https://extensions.gnome.org/upload/ or install it with `gnome-extensions install --force`.
# The name deliberately has no "-linux"/"-windows"/"-macos" in it, so the app's updater never
# mistakes it for an app release.
set -euo pipefail
cd "$(dirname "$0")/../.."
SRC=gnome-extension
UUID=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["uuid"])' "$SRC/metadata.json")
ZIP="dist/$UUID.shell-extension.zip"
OUT=target/gnome-extension
rm -rf "$OUT" && mkdir -p "$OUT/icons" dist
cp "$SRC"/metadata.json "$SRC"/extension.js "$SRC"/common.js "$SRC"/prefs.js "$SRC"/stylesheet.css "$SRC"/LICENSE "$OUT/"
cp "$SRC"/icons/*.svg "$OUT/icons/"
rm -f "$ZIP"
(cd "$OUT" && zip -qrX "../../$ZIP" .)
echo "$ZIP"
