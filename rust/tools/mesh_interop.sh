#!/bin/sh
# The mesh against the real Nebula (ADR-080): builds nebula and nebula-cert from their source at a pinned tag (needs
# Go and git; nothing downloaded is run as is), then runs fusion-mesh's tests with FUSION_NEBULA_BIN, so
# `nebula-cert verify` checks the certificates Fusion signs, `nebula -test` the configs it writes and (as root, with
# /dev/net/tun) the real nebula reaches a server through Fusion's tunnel;
# mesh_six/main.go, Nebula with a network of its own, does it at the IPv6 address.
# Run from the repository's root: sh rust/tools/mesh_interop.sh
set -eu
TAG=v1.12.0
: "${TMPDIR:=$HOME/scratch/tmp}"
mkdir -p "$TMPDIR"
WORK="$HOME/scratch/nebula-$TAG"
if [ ! -x "$WORK/bin/nebula" ]; then
  rm -rf "$WORK"
  git clone -q --depth 1 --branch "$TAG" https://github.com/slackhq/nebula "$WORK/src"
  (cd "$WORK/src" && GOTMPDIR="$TMPDIR" go build -o "$WORK/bin/nebula-cert" ./cmd/nebula-cert \
    && GOTMPDIR="$TMPDIR" go build -o "$WORK/bin/nebula" ./cmd/nebula)
fi
if [ ! -x "$WORK/bin/nebula-six" ]; then
  mkdir -p "$WORK/src/cmd/nebula-six"
  cp rust/tools/mesh_six/main.go "$WORK/src/cmd/nebula-six/main.go"
  (cd "$WORK/src" && GOTMPDIR="$TMPDIR" go build -o "$WORK/bin/nebula-six" ./cmd/nebula-six)
fi
export FUSION_NEBULA_BIN="$WORK/bin"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/rust/app/target}"
cargo test --release --manifest-path rust/mesh/Cargo.toml
