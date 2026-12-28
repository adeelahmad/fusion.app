#!/usr/bin/env bash
# Siri and Shortcuts for Fusion.app (ADR-149): compiles ios/shared's Swift for the Mac into a library that Fusion.app
# links (desktop/src-tauri/build.rs, src/shortcuts.rs), and makes the list of actions macOS reads from the app
# (Metadata.appintents). Prints the folder with both. Needs Xcode: Apple's command line tools can't make the list.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
CONF="$ROOT/desktop/src-tauri/tauri.conf.json"
OUT="${CARGO_TARGET_DIR:-$ROOT/desktop/target}/shortcuts"
MIN=$(sed -n 's/.*"minimumSystemVersion": "\(.*\)".*/\1/p' "$CONF")
ID=$(sed -n 's/.*"identifier": "\(.*\)".*/\1/p' "$CONF")
NAME=$(sed -n 's/.*"productName": "\(.*\)".*/\1/p' "$CONF")
TOOL=$(xcrun --find appintentsmetadataprocessor 2>/dev/null) || {
  echo "Siri and Shortcuts need Xcode (the command line tools aren't enough). With Xcode installed, run: sudo xcode-select -s /Applications/Xcode.app" >&2
  exit 1
}
SDK=$(xcrun --sdk macosx --show-sdk-path)
TARGET="$(uname -m)-apple-macos$MIN"
SOURCES=("$ROOT/ios/shared/Words.swift" "$ROOT/ios/shared/Intents.swift" "$ROOT/ios/app/Bridge.swift")
rm -rf "$OUT/list" "$OUT/phrases"
mkdir -p "$OUT/list" "$OUT/phrases"
printf '%s\n' "${SOURCES[@]}" > "$OUT/files"
# the types whose values the list is made from
echo '["AppIntent","AppEntity","TransientAppEntity","AppEnum","EntityQuery","AppShortcutsProvider","AppShortcutProviding","AnyResolverProviding","AppIntentsPackage","DynamicOptionsProvider"]' > "$OUT/protocols.json"
xcrun swiftc -sdk "$SDK" -target "$TARGET" -module-name FusionShortcuts -swift-version 5 -O -whole-module-optimization \
  -parse-as-library -import-objc-header "$ROOT/ios/app/Fusion.h" -emit-library -static -o "$OUT/libFusionShortcuts.a" \
  -emit-const-values-path "$OUT/all.swiftconstvalues" \
  -Xfrontend -const-gather-protocols-file -Xfrontend "$OUT/protocols.json" "${SOURCES[@]}" >&2
echo "$OUT/all.swiftconstvalues" > "$OUT/values"
"$TOOL" --output "$OUT/list" --toolchain-dir "$(xcode-select -p)/Toolchains/XcodeDefault.xctoolchain" \
  --module-name FusionShortcuts --sdk-root "$SDK" --platform-family macOS --deployment-target "$MIN" \
  --target-triple "$TARGET" --xcode-version "$(xcodebuild -version | sed -n 's/Build version //p')" \
  --bundle-identifier "$ID" --source-file-list "$OUT/files" --swift-const-vals-list "$OUT/values" \
  --compile-time-extraction --force >&2
[ -d "$OUT/list/Metadata.appintents" ] || { echo "Xcode made no list of Siri's actions" >&2; exit 1; }
# what Siri learns each phrase from (nlu/ and root.ssu.yaml beside the list), as Xcode does for the iPhone. Fusion.app
# isn't built yet, so the tool gets what it reads of its Info.plist
PLIST="$OUT/phrases/Info.plist"
plutil -create xml1 "$PLIST"
plutil -insert CFBundleIdentifier -string "$ID" "$PLIST"
plutil -insert CFBundleName -string "$NAME" "$PLIST"
plutil -insert CFBundleDevelopmentRegion -string en "$PLIST"
xcrun appintentsnltrainingprocessor --infoplist-path "$PLIST" --temp-dir-path "$OUT/phrases" --bundle-id "$ID" \
  --product-path "$OUT/list" --extracted-metadata-path "$OUT/list/Metadata.appintents" --archive-ssu-assets >&2 ||
  echo "Xcode didn't teach Siri the phrases, so Siri may miss them. Shortcuts works." >&2
echo "$OUT"
