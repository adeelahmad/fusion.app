#!/bin/sh
# Builds the Rust library for the platform Xcode is building (the Rust target's script; it runs before both others).
set -eu
cd "$(dirname "$0")"
# Xcode's own PATH has no cargo
PATH="$HOME/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:$PATH"
case "${PLATFORM_NAME:-iphoneos}" in
  iphonesimulator) target=aarch64-apple-ios-sim ;;
  *) target=aarch64-apple-ios ;;
esac
if ! command -v cargo >/dev/null; then
  echo "error: Rust isn't installed. Run make in Fusion's folder first." >&2
  exit 1
fi
# (rustup's Rust; make iphone adds the target)
if command -v rustup >/dev/null && ! rustup target list --installed | grep -qx "$target"; then
  echo "error: Rust can't build for $target yet. Run: rustup target add $target" >&2
  exit 1
fi
export IPHONEOS_DEPLOYMENT_TARGET="${IPHONEOS_DEPLOYMENT_TARGET:-17.0}"
# build scripts run on this Mac: Xcode's SDK for the phone isn't for them
unset SDKROOT
profile=release
[ "${CONFIGURATION:-Release}" = Debug ] && profile=dev
cargo build --locked --lib --profile "$profile" --target "$target" --target-dir target
[ "$profile" = dev ] && profile=debug
out="target/xcode/${PLATFORM_NAME:-iphoneos}"
mkdir -p "$out"
cp -f "target/$target/$profile/libfusion_ios.a" "$out/"
