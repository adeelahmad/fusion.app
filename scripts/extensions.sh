#!/usr/bin/env bash
# Fusion in the Share menu and in Finder (desktop/send, ADR-152): builds the two extensions, signs them as Fusion.app is
# signed with the sandbox macOS asks of every extension, and prints their paths. `make desktop` puts them inside
# Fusion.app (Contents/PlugIns), where macOS finds them once Fusion.app has been opened.
#   scripts/extensions.sh            build them
#   scripts/extensions.sh sign APP   sign the ones inside APP again, then APP itself (after `codesign --deep`, which
#                                    takes their sandbox away)
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
ID="${APPLE_SIGNING_IDENTITY:--}"
sign() { codesign --force --sign "$ID" --entitlements "$ROOT/desktop/send/$1.entitlements" "$2" >&2; }

if [ "${1:-}" = sign ]; then
  for kind in Share Finder; do
    ext="$2/Contents/PlugIns/Fusion $kind.appex"
    if [ -d "$ext" ]; then sign "$kind" "$ext"; fi
  done
  codesign --force --sign "$ID" "$2" >&2
  exit 0
fi

(cd "$ROOT/desktop" && cargo build --release --locked -p fusion-send-mac) >&2
REL="${CARGO_TARGET_DIR:-$ROOT/desktop/target}/release"
for kind in Share Finder; do
  exe="fusion-$(echo "$kind" | tr '[:upper:]' '[:lower:]')"
  EXT="$REL/Fusion $kind.appex"
  # always the same files, written over the last build's
  mkdir -p "$EXT/Contents/MacOS" "$EXT/Contents/Resources"
  cp "$REL/$exe" "$EXT/Contents/MacOS/"
  sed "s/@VERSION@/$("$ROOT/scripts/version.sh")/" "$ROOT/desktop/send/$kind.plist" > "$EXT/Contents/Info.plist"
  cp "$ROOT/desktop/src-tauri/icons/icon.icns" "$EXT/Contents/Resources/"
  sign "$kind" "$EXT"
  echo "$EXT"
done
