#!/usr/bin/env bash
# The Mac DMG (docs/install-macos.md): Fusion.app with the `fusion` program and its libraries inside
# (Contents/MacOS, found by desktop-core's `bundled`), signed ad-hoc (no Apple Developer ID, so not notarised),
# an Applications link and "READ ME FIRST.txt" (Open Anyway / xattr). Run after `make desktop`.
#
#   scripts/dmg.sh VERSION [OUT_DIR]     ->  OUT_DIR/Fusion-VERSION-macOS-ARM64.dmg (+ .sha256)
set -euo pipefail
V=${1:?usage: scripts/dmg.sh VERSION [OUT_DIR]}
ROOT=$(cd "$(dirname "$0")/.." && pwd)
OUT=$(mkdir -p "${2:-$ROOT/dist}" && cd "${2:-$ROOT/dist}" && pwd)
REL="$ROOT/rust/app/target/release"
APP="$ROOT/desktop/target/release/bundle/macos/Fusion.app"
[ -x "$REL/fusion" ] || { echo "no $REL/fusion: run make app (or make desktop) first" >&2; exit 1; }
[ -d "$APP" ] || { echo "no $APP: run make desktop first" >&2; exit 1; }

ST=$(mktemp -d "${TMPDIR:-$HOME}/fusion-dmg.XXXXXX")
trap 'rm -rf "$ST"' EXIT
cp -R "$APP" "$ST/"
# the program and the libraries it loads from its own folder (@loader_path)
cp "$REL/fusion" "$ST/Fusion.app/Contents/MacOS/fusion"
for lib in "$REL"/libsherpa-onnx-c-api.* "$REL"/libonnxruntime*; do
  [ -e "$lib" ] && cp -P "$lib" "$ST/Fusion.app/Contents/MacOS/"
done
codesign --force --deep --sign - "$ST/Fusion.app"
# (--deep took the extensions' sandbox away, and macOS runs none without one)
APPLE_SIGNING_IDENTITY=- "$(dirname "$0")/extensions.sh" sign "$ST/Fusion.app"
codesign --verify --deep "$ST/Fusion.app"
"$ST/Fusion.app/Contents/MacOS/fusion" --version
ln -s /Applications "$ST/Applications"
cp "$ROOT/desktop/dmg/READ ME FIRST.txt" "$ST/"
DMG="$OUT/Fusion-$V-macOS-ARM64.dmg"
rm -f "$DMG"
hdiutil create -quiet -volname "Fusion $V" -srcfolder "$ST" -ov -format UDZO "$DMG"
(cd "$OUT" && shasum -a 256 "$(basename "$DMG")" > "$(basename "$DMG").sha256")
echo "$DMG"
