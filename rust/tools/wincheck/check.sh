#!/bin/sh
# Type-check a crate (default: the app) for 64-bit Windows from Linux, with no Windows SDK: the C/C++ parts
# are not built (the stand-in cc, ar and cmake of ../maccheck make empty outputs) and nothing is linked, so
# this finds Rust that does not compile on Windows, not link errors.
# Needs: rustup target add x86_64-pc-windows-gnu. Usage: rust/tools/wincheck/check.sh [crate-dir]
set -e
here=$(cd "$(dirname "$0")" && pwd)
stand=$here/../maccheck
crate=${1:-$here/../../app}
export CC_x86_64_pc_windows_gnu="$stand/cc" CXX_x86_64_pc_windows_gnu="$stand/cc" AR_x86_64_pc_windows_gnu="$stand/ar"
export CMAKE_x86_64_pc_windows_gnu="$stand/cmake"
export DOCS_RS=1   # whisper-rs-sys and sherpa-onnx-sys skip their native builds
# whisper-rs-sys's bindings are made for this target, as a Windows build makes them (its bundled ones are
# Linux's, with a 64-bit `long`, and fail their layout checks here): bindgen with clang's own headers and,
# in place of MinGW's, the stand-in stdio.h in include/ (whisper.cpp's headers want only FILE, as a pointer)
unset WHISPER_DONT_GENERATE_BINDINGS
export BINDGEN_EXTRA_CLANG_ARGS_x86_64_pc_windows_gnu="-isystem $here/include"
# a crate named is checked with its tests, as CI lints it
cd "$crate" && cargo clippy --release ${1:+--all-targets} --target x86_64-pc-windows-gnu --keep-going -- -D warnings
