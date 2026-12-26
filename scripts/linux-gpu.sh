#!/bin/sh
# The Linux build with CUDA whisper and the sandbox, packed for a pool of rented GPU machines (ADR-134): make linux-gpu.
# Run it on Linux x86_64 with NVIDIA's CUDA toolkit (nvcc). Build on the same Ubuntu and CUDA versions as the machines
# you rent, or older: the build needs that glibc and those CUDA libraries there (Lambda Stack brings both).
set -eu
cd "$(dirname "$0")/.."
out=${1:-dist}
[ "$(uname -s) $(uname -m)" = "Linux x86_64" ] || { echo "Run this on a Linux x86_64 machine (rented machines are)."; exit 1; }
PATH="$PATH:/usr/local/cuda/bin"
command -v nvcc >/dev/null || { echo "NVIDIA's CUDA toolkit isn't here (no nvcc). On Ubuntu: sudo apt install nvidia-cuda-toolkit, then run this again."; exit 1; }
if [ ! -f web/dist/index.html ]; then
  npm --prefix web ci --include=dev
  npm --prefix web run build
fi
cargo build --release --locked --features cuda,sandbox --manifest-path rust/app/Cargo.toml
bin=${CARGO_TARGET_DIR:-rust/app/target}/release
"$bin/fusion" --version
mkdir -p "$out"
out=$(cd "$out" && pwd)
# shellcheck disable=SC2046
(cd "$bin" && ln -sfn fusion pytts && tar czf "$out/fusion-Linux-X64-cuda.tar.gz" fusion pytts $(ls -d libsherpa-onnx-c-api.* libonnxruntime* 2>/dev/null))
cd "$out"
sha256sum fusion-Linux-X64-cuda.tar.gz | tee fusion-Linux-X64-cuda.tar.gz.sha256
echo "Put $out/fusion-Linux-X64-cuda.tar.gz on an https address the machines can download, then set that address and the SHA-256 above on the pool."
