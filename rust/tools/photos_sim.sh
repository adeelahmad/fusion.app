#!/bin/sh
# Photos from Apple's Mac side (ADR-151) tried for real, on a Mac with Xcode, without touching the person's Photos: a
# simulator of its own is made, given drawn pictures, asked through PhotoKit, and deleted. Usage, from anywhere:
#   sh rust/tools/photos_sim.sh PICTURES   (a folder of invented .jpg and .mov files)
set -eu
here=$(cd "$(dirname "$0")" && pwd)
pictures=$(cd "$1" && pwd)
work=${TMPDIR:?set TMPDIR to a folder of your own}/photos-sim
id=net.adeelahmad.fusion.photos-try
rm -rf "$work" && mkdir -p "$work/Try.app"
cd "$here/../photos"
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$work/target}
rustup target add aarch64-apple-ios-sim >/dev/null
cargo build --release --example try_photos --target aarch64-apple-ios-sim
cargo build --release --example try_photos
cp "$CARGO_TARGET_DIR/aarch64-apple-ios-sim/release/examples/try_photos" "$work/Try.app/try"
cat > "$work/Try.app/Info.plist" <<P
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>$id</string><key>CFBundleExecutable</key><string>try</string>
<key>CFBundleName</key><string>Try</string><key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleVersion</key><string>1</string><key>CFBundleShortVersionString</key><string>1</string>
<key>MinimumOSVersion</key><string>16.0</string><key>LSRequiresIPhoneOS</key><true/>
<key>NSPhotoLibraryUsageDescription</key><string>A test.</string>
</dict></plist>
P
codesign --force --sign - "$work/Try.app"
# (the first iPhone the installed iOS still runs on: Xcode lists older ones too)
sim=
for type in $(xcrun simctl list devicetypes | sed -n 's/.*(\(com\.apple\.CoreSimulator\.SimDeviceType\.iPhone[^)]*\)).*/\1/p'); do
  sim=$(xcrun simctl create "Fusion photos try" "$type" 2>/dev/null) && break
done
[ -n "$sim" ] || { echo "No iPhone simulator could be made. Install an iOS runtime in Xcode > Settings > Components." >&2; exit 1; }
trap 'xcrun simctl shutdown "$sim" 2>/dev/null; xcrun simctl delete "$sim"' EXIT
xcrun simctl boot "$sim" && xcrun simctl bootstatus "$sim"
find "$pictures" -type f \( -name '*.jpg' -o -name '*.JPG' -o -name '*.mov' -o -name '*.MOV' \) -print0 | xargs -0 xcrun simctl addmedia "$sim"
xcrun simctl install "$sim" "$work/Try.app"
xcrun simctl privacy "$sim" grant photos "$id"
# (simctl writes the permission as version 1, from before "limited" access, and iOS asks again; nobody is there to answer)
data=$HOME/Library/Developer/CoreSimulator/Devices/$sim/data
sqlite3 "$data/Library/TCC/TCC.db" "update access set auth_version = 2 where service = 'kTCCServicePhotos' and client = '$id'"
# (started directly from where it's installed: opening it as an app waits on the home screen, which a new simulator is slow with)
app=$(find "$data/Containers/Bundle/Application" -maxdepth 2 -name Try.app)
"$CARGO_TARGET_DIR/release/examples/try_photos" "$work/out" xcrun simctl spawn "$sim" "$app/try"
find "$work/out" -type f | sort | head -40
