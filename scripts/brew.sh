#!/usr/bin/env bash
# Point the Homebrew cask and formula (Casks/fusion.rb, Formula/fusion.rb) at a release, from its .sha256 files.
#   scripts/brew.sh VERSION DIST_DIR      DIST_DIR holds Fusion-VERSION-macOS-ARM64.dmg.sha256,
#                                         fusion-macOS-ARM64.tar.gz.sha256 and fusion-Linux-X64.tar.gz.sha256
set -euo pipefail
V=${1:?usage: scripts/brew.sh VERSION DIST_DIR}; D=${2:?usage: scripts/brew.sh VERSION DIST_DIR}
ROOT=$(cd "$(dirname "$0")/.." && pwd)
h() { cut -d' ' -f1 "$D/$1.sha256"; }
dmg=$(h "Fusion-$V-macOS-ARM64.dmg"); mac=$(h fusion-macOS-ARM64.tar.gz); lin=$(h fusion-Linux-X64.tar.gz)
for x in "$dmg" "$mac" "$lin"; do [[ $x =~ ^[0-9a-f]{64}$ ]] || { echo "bad sha256: $x" >&2; exit 1; }; done
c="$ROOT/Casks/fusion.rb"; f="$ROOT/Formula/fusion.rb"
sed -i.bak -E "s/^(  version )\"[^\"]*\"/\1\"$V\"/; s/^(  sha256 )\"[0-9a-f]{64}\"/\1\"$dmg\"/" "$c"
sed -i.bak -E "s/^(  version )\"[^\"]*\"/\1\"$V\"/" "$f"
awk -v mac="$mac" -v lin="$lin" '
  /fusion-macOS-ARM64\.tar\.gz/ { want = mac } /fusion-Linux-X64\.tar\.gz/ { want = lin }
  /^ *sha256 "/ && want != "" { sub(/"[0-9a-f]{64}"/, "\"" want "\""); want = "" } { print }' "$f" > "$f.new"
mv "$f.new" "$f"; rm -f "$c.bak" "$f.bak"
echo "Homebrew cask and formula now point at $V"
