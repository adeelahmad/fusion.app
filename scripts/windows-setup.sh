#!/usr/bin/env bash
# The Windows installer: Fusion's window (Tauri, on the WebView2 that Windows has) with fusion.exe beside it, for one
# person, with no administrator rights. Run in Git Bash on Windows after `cargo build --release` in rust/app and the
# desktop UI's build (`make -C desktop ui`).
#
#   scripts/windows-setup.sh VERSION [OUT_DIR]   ->  OUT_DIR/Fusion-VERSION-Windows-X64-setup.exe (+ .sha256)
#
# It isn't signed (that needs a paid certificate), so Windows asks before it runs one downloaded with a browser;
# site/install.ps1 checks the SHA-256 and installs it without that question.
set -euo pipefail
V=${1:?usage: scripts/windows-setup.sh VERSION [OUT_DIR]}
ROOT=$(cd "$(dirname "$0")/.." && pwd)
OUT=$(mkdir -p "${2:-$ROOT/dist}" && cd "${2:-$ROOT/dist}" && pwd)
[ -f "$ROOT/rust/app/target/release/fusion.exe" ] || { echo "no rust/app/target/release/fusion.exe: build it first" >&2; exit 1; }
[ -f "$ROOT/desktop/ui-react/dist/index.html" ] || { echo "no desktop/ui-react/dist: run make -C desktop ui first" >&2; exit 1; }
cd "$ROOT/desktop"
rm -rf target/release/bundle/nsis
cargo tauri build --bundles nsis --config '{"build":{"beforeBuildCommand":""},"bundle":{"createUpdaterArtifacts":false,"resources":{"../../rust/app/target/release/fusion.exe":"fusion.exe"}}}'
made=$(ls target/release/bundle/nsis/*-setup.exe)
name="Fusion-$V-Windows-X64-setup.exe"
cp "$made" "$OUT/$name"
(cd "$OUT" && sha256sum "$name" | sed 's/ \*/  /' > "$name.sha256")
echo "$OUT/$name"
