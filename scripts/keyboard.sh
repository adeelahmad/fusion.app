#!/usr/bin/env bash
# Fusion's keyboard for the Mac (desktop/keyboard, ADR-138): builds "Fusion Keyboard.app", signs it as Fusion.app is
# signed, and prints its path. `make desktop` puts it inside Fusion.app (Contents/Library), which copies it to
# ~/Library/Input Methods when you choose Set Up Keyboard… in Fusion's menu bar menu.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
(cd "$ROOT/desktop" && cargo build --release --locked -p fusion-keyboard) >&2
REL="${CARGO_TARGET_DIR:-$ROOT/desktop/target}/release"
APP="$REL/Fusion Keyboard.app"
# always the same files, written over the last build's
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$REL/fusion-keyboard" "$APP/Contents/MacOS/"
sed "s/@VERSION@/$("$ROOT/scripts/version.sh")/" "$ROOT/desktop/keyboard/Info.plist" > "$APP/Contents/Info.plist"
cp "$ROOT/desktop/src-tauri/icons/icon.icns" "$APP/Contents/Resources/"
sips -s format tiff -Z 32 "$ROOT/desktop/src-tauri/icons/tray-template.png" --out "$APP/Contents/Resources/keyboard.tiff" >/dev/null
codesign --force --sign "${APPLE_SIGNING_IDENTITY:--}" "$APP" >&2
echo "$APP"
