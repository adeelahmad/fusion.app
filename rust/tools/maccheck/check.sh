#!/bin/sh
# Type-check a crate (default: the app) for Apple Silicon from Linux, with no macOS SDK: the C/C++
# parts are not built (stand-in cc, ar and cmake make empty outputs) and nothing is linked, so this
# finds Rust that does not compile on macOS (cfg gates, APIs Linux has and macOS lacks), not link errors.
# Needs: rustup target add aarch64-apple-darwin. Usage: rust/tools/maccheck/check.sh [crate-dir]
set -e
here=$(cd "$(dirname "$0")" && pwd)
crate=${1:-$here/../../app}
python3 -I "$here/names.py"   # names that differ only by case are one file on a Mac
export CC_aarch64_apple_darwin="$here/cc" CXX_aarch64_apple_darwin="$here/cc" AR_aarch64_apple_darwin="$here/ar"
export CMAKE_aarch64_apple_darwin="$here/cmake"
export DOCS_RS=1 WHISPER_DONT_GENERATE_BINDINGS=1   # whisper-rs-sys and sherpa-onnx-sys skip their native builds
# a crate named is checked with its tests, as CI lints it
cd "$crate" && cargo clippy --release ${1:+--all-targets} --target aarch64-apple-darwin --keep-going -- -D warnings
# Fusion.app (desktop/) uses crates of rust/ with other features than the app: a change there can break only it
[ -n "$1" ] || { cd "$here/../../../desktop" && cargo clippy --locked --release -p fusion-desktop --target aarch64-apple-darwin -- -D warnings; }
