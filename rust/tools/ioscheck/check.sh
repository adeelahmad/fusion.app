#!/bin/sh
# Type-check the iPhone and iPad app (ios/) from any computer, with no iOS SDK: nothing is linked, so this finds Rust
# that doesn't compile for the phone, not link or signing errors (those need Xcode: make iphone). Also checks that
# every id in the Xcode project points at something, and that the plists parse.
# Needs: rustup target add aarch64-apple-ios. Usage: rust/tools/ioscheck/check.sh
set -e
here=$(cd "$(dirname "$0")" && pwd)
cd "$here/../../../ios"
cargo fmt --check
cargo clippy --locked --release --target aarch64-apple-ios -- -D warnings
# (the simulator's own part, where its target is installed)
if rustup target list --installed | grep -qx aarch64-apple-ios-sim; then
  cargo clippy --locked --release --target aarch64-apple-ios-sim -- -D warnings
fi
python3 -I "$here/project.py"
