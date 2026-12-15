#!/bin/sh
# Install or update Fusion, on a Mac (Apple silicon) or Linux (x86-64). No sudo needed.
#
#   curl -fsSL https://fusion.app.adeelahmad.net/install.sh | sh
#   curl -fsSL https://fusion.app.adeelahmad.net/install.sh | sh -s -- ~/Recordings    # and watch this folder
#
# It finds the newest release (pre-releases too), checks its SHA-256, puts Fusion in place and opens it.
#   Mac:   Fusion.app in /Applications (or ~/Applications), `fusion` linked into ~/.local/bin.
#   Linux: the program in ~/.local/share/fusion, `fusion` linked into ~/.local/bin, an apps-menu entry,
#          then `fusion serve --open` (the app opens in your browser, signed in).
# Running it again updates Fusion. Settings: FUSION_VERSION=v0.4.0 picks a release; FUSION_REPO=owner/name;
# FUSION_APPS=folder puts Fusion.app elsewhere on a Mac; FUSION_NO_START=1 installs without opening it.
# Source: site/install.sh in https://github.com/adeelahmad/fusion.app (docs/install.md).
set -eu

REPO=${FUSION_REPO:-adeelahmad/fusion.app}
API=${FUSION_API:-https://api.github.com/repos/$REPO/releases?per_page=20}
SITE=https://fusion.app.adeelahmad.net
MIN_GLIBC=2.35
MIN_MACOS=13.4

say() { printf '%s\n' "$*"; }
step() { printf '\033[1m==>\033[0m %s\n' "$*"; }
stop() { printf 'Fusion was not installed: %s\n' "$*" >&2; exit 1; }

# "a.b" >= "c.d", numerically
ver_ge() {
  awk -v a="$1" -v b="$2" 'BEGIN {
    n = split(a, x, "."); m = split(b, y, "."); k = n > m ? n : m
    for (i = 1; i <= k; i++) { if ((x[i] + 0) > (y[i] + 0)) exit 0; if ((x[i] + 0) < (y[i] + 0)) exit 1 }
    exit 0 }'
}

fetch() { # URL [FILE]: to FILE, or to stdout
  if command -v curl >/dev/null 2>&1; then
    if [ $# -gt 1 ]; then curl -fL --retry 3 --progress-bar -o "$2" "$1"; else curl -fsSL --retry 3 "$1"; fi
  elif command -v wget >/dev/null 2>&1; then
    if [ $# -gt 1 ]; then wget -q --show-progress -O "$2" "$1" 2>/dev/null || wget -q -O "$2" "$1"; else wget -qO- "$1"; fi
  else
    stop "this computer has neither curl nor wget. Install one of them and run this again."
  fi
}

sha256_of() {
  if command -v sha256sum >/dev/null 2>&1; then sha256sum "$1" | cut -d' ' -f1
  elif command -v shasum >/dev/null 2>&1; then shasum -a 256 "$1" | cut -d' ' -f1
  else stop "this computer has no sha256sum or shasum to check the download with."
  fi
}

# the download URL of the first asset (newest release first) whose name matches the pattern
asset_url() {
  printf '%s\n' "$RELEASES" | grep -o "\"browser_download_url\": *\"[^\"]*/$1\"" | head -n 1 | sed 's/.*"\(http[^"]*\)"$/\1/'
}

download_checked() { # PATTERN DEST: downloads the newest matching asset and its .sha256, checks it
  url=$(asset_url "$1")
  [ -n "$url" ] || stop "no release has a $(printf '%s' "$1" | tr -d '\\') yet. See https://github.com/$REPO/releases."
  TAG=$(printf '%s' "$url" | sed 's|.*/download/\([^/]*\)/.*|\1|')
  step "Downloading Fusion ${TAG#v} ($(basename "$url"))"
  fetch "$url" "$2" || stop "the download failed. Check your connection and run this again."
  want=$(fetch "$url.sha256" | cut -d' ' -f1) || stop "could not download the checksum ($url.sha256)."
  [ -n "$want" ] || stop "the release has no checksum for $(basename "$url")."
  got=$(sha256_of "$2")
  [ "$got" = "$want" ] || stop "the download does not match its SHA-256 (expected $want, got $got). Nothing was changed; run this again."
  step "Checked its SHA-256"
}

find_releases() {
  step "Looking for the newest Fusion release"
  RELEASES=$(fetch "$API") || stop "could not reach GitHub ($API). Check your connection and run this again."
  if [ -n "${FUSION_VERSION:-}" ]; then
    v="v${FUSION_VERSION#v}"
    RELEASES=$(printf '%s\n' "$RELEASES" | grep "/download/$v/" || true)
  fi
  printf '%s' "$RELEASES" | grep -q browser_download_url ||
    stop "GitHub listed no Fusion releases${FUSION_VERSION:+ named $FUSION_VERSION} (or it is limiting requests: wait a while and try again)."
}

link_cli() { # PROGRAM: ~/.local/bin/fusion -> PROGRAM, unless a fusion of your own (make install) is there
  l="$HOME/.local/bin/fusion"
  if [ -e "$l" ] || [ -L "$l" ]; then
    case $(readlink "$l" 2>/dev/null || echo own) in
      *Fusion.app/Contents/MacOS/fusion | */fusion/fusion) ;;
      *) say "Left $l as it is (a fusion you put there yourself); this install's command line is $1."; return 0 ;;
    esac
  fi
  mkdir -p "$HOME/.local/bin"
  ln -sfn "$1" "$l"
  case ":$PATH:" in
    *":$HOME/.local/bin:"*) ;;
    *) say "Note: ~/.local/bin is not on your PATH, so type ~/.local/bin/fusion (or add it to PATH) to use the command line." ;;
  esac
}

watch_folder() { # PROGRAM
  [ -n "$FOLDER" ] || return 0
  step "Watching $FOLDER"
  "$1" watch --add "$FOLDER" </dev/null >/dev/null ||
    say "Could not add $FOLDER as a watched folder. Add it in Fusion: Library › Watched folders › Add a folder."
}

tmpdir() { WORK=$(mktemp -d 2>/dev/null || mktemp -d -t fusion); trap 'cleanup' EXIT INT TERM; }
cleanup() {
  if [ -n "${MNT:-}" ]; then hdiutil detach -quiet "$MNT" >/dev/null 2>&1 || true; fi
  if [ -n "${WORK:-}" ]; then rm -rf "$WORK"; fi
  WORK=
}

# ------------------------------------------------------------------------------------------------ Mac

install_mac() {
  if [ "$(sysctl -n hw.optional.arm64 2>/dev/null || echo 0)" != 1 ]; then
    stop "Fusion for the Mac needs Apple silicon (M1 or newer); this Mac has an Intel processor. You can build it from source: https://github.com/$REPO#download-and-install"
  fi
  mv_=$(sw_vers -productVersion 2>/dev/null || echo 0)
  ver_ge "$mv_" "$MIN_MACOS" || stop "Fusion needs macOS $MIN_MACOS or later; this Mac has $mv_. Update macOS in System Settings › General › Software Update."

  find_releases
  tmpdir
  download_checked 'Fusion-[^/"]*-macOS-ARM64\.dmg' "$WORK/Fusion.dmg"

  MNT="$WORK/mnt"; mkdir -p "$MNT"
  hdiutil attach -quiet -nobrowse -readonly -noautoopen -mountpoint "$MNT" "$WORK/Fusion.dmg" ||
    { MNT=; stop "could not open the DMG."; }
  [ -d "$MNT/Fusion.app" ] || stop "the DMG has no Fusion.app."

  if [ -n "${FUSION_APPS:-}" ]; then DEST=$FUSION_APPS
  elif [ -w /Applications ]; then DEST=/Applications
  else DEST="$HOME/Applications"; fi
  mkdir -p "$DEST" || stop "could not make $DEST."
  if pgrep -f "$DEST/Fusion.app/Contents/MacOS/" >/dev/null 2>&1; then
    step "Quitting Fusion to update it"
    osascript -e "quit app \"$DEST/Fusion.app\"" >/dev/null 2>&1 || true
    i=0; while pgrep -f "$DEST/Fusion.app/Contents/MacOS/" >/dev/null 2>&1 && [ $i -lt 20 ]; do sleep 1; i=$((i + 1)); done
  fi
  step "Copying Fusion.app to $DEST"
  rm -rf "$DEST/Fusion.app.new"
  ditto "$MNT/Fusion.app" "$DEST/Fusion.app.new" || stop "could not copy Fusion.app into $DEST."
  rm -rf "$DEST/Fusion.app" && mv "$DEST/Fusion.app.new" "$DEST/Fusion.app"
  hdiutil detach -quiet "$MNT" >/dev/null 2>&1 || true; MNT=
  # a curl download carries no quarantine flag; clear it anyway, so macOS opens the app without asking
  xattr -dr com.apple.quarantine "$DEST/Fusion.app" 2>/dev/null || true

  link_cli "$DEST/Fusion.app/Contents/MacOS/fusion"
  watch_folder "$DEST/Fusion.app/Contents/MacOS/fusion"
  if [ -n "${FUSION_NO_START:-}" ]; then say "Installed Fusion ${TAG#v} in $DEST (not opened: FUSION_NO_START)."; return 0; fi
  step "Opening Fusion ${TAG#v}"
  open "$DEST/Fusion.app"
  say "Done. Fusion is in $DEST; run this line again to update it."
}

# ---------------------------------------------------------------------------------------------- Linux

install_linux() {
  case $(uname -m) in
    x86_64 | amd64) ;;
    *) stop "the Linux build is for x86-64 computers; this one is $(uname -m). You can build it from source: https://github.com/$REPO#download-and-install" ;;
  esac
  libc=$(getconf GNU_LIBC_VERSION 2>/dev/null | awk '{print $2}' || true)
  [ -n "$libc" ] || libc=$(ldd --version 2>/dev/null | head -n 1 | grep -o '[0-9][0-9.]*$' || true)
  [ -n "$libc" ] || stop "the Linux build needs glibc $MIN_GLIBC or newer, and this system has no glibc (Alpine and other musl systems can build from source)."
  ver_ge "$libc" "$MIN_GLIBC" ||
    stop "the Linux build needs glibc $MIN_GLIBC or newer (Ubuntu 22.04, Debian 12, Fedora 36 or later); this system has $libc. Update the system, or build Fusion from source: https://github.com/$REPO#download-and-install"

  DATA="${XDG_DATA_HOME:-$HOME/.local/share}"
  APPDIR="$DATA/fusion"
  find_releases
  url=$(asset_url 'fusion-Linux-X64\.tar\.gz')
  tag=$(printf '%s' "$url" | sed 's|.*/download/\([^/]*\)/.*|\1|')
  if [ -n "$url" ] && [ -x "$APPDIR/fusion" ] && [ "$(cat "$APPDIR/.release" 2>/dev/null)" = "$tag" ]; then
    step "Fusion ${tag#v} is already installed (the newest)"
    TAG=$tag
  else
    tmpdir
    download_checked 'fusion-Linux-X64\.tar\.gz' "$WORK/fusion.tar.gz"
    mkdir -p "$WORK/new"
    tar -xzf "$WORK/fusion.tar.gz" -C "$WORK/new" || stop "could not unpack the download."
    [ -f "$WORK/new/fusion" ] || stop "the download has no fusion program in it."
    # started once before it replaces anything: a release built for a newer system says so here
    if ! v=$("$WORK/new/fusion" --version 2>&1); then
      stop "Fusion ${TAG#v} doesn't start on this system ($(printf '%s' "$v" | head -n 1)). Nothing was changed. Update the system, or build Fusion from source: https://github.com/$REPO#download-and-install"
    fi
    printf '%s\n' "$TAG" >"$WORK/new/.release"
    step "Putting Fusion in $APPDIR"
    mkdir -p "$DATA"
    rm -rf "$APPDIR.new" "$APPDIR.old"
    # copy then swap, so a running Fusion keeps its files until it restarts
    cp -R "$WORK/new" "$APPDIR.new"
    if [ -e "$APPDIR" ]; then mv "$APPDIR" "$APPDIR.old"; fi
    mv "$APPDIR.new" "$APPDIR"
    rm -rf "$APPDIR.old"
  fi
  chmod +x "$APPDIR/fusion"
  link_cli "$APPDIR/fusion"

  # the apps menu
  mkdir -p "$DATA/applications" "$DATA/icons/hicolor/512x512/apps"
  fetch "$SITE/brand/icon-512.png" "$DATA/icons/hicolor/512x512/apps/fusion.png" >/dev/null 2>&1 || true
  cat >"$DATA/applications/fusion.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=Fusion
Comment=Your recordings, documents and pictures, searchable, with people at the hub
Exec="$APPDIR/fusion" serve --open
Icon=fusion
Terminal=false
Categories=AudioVideo;Office;Utility;
EOF
  command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database -q "$DATA/applications" 2>/dev/null || true

  watch_folder "$APPDIR/fusion"
  if pgrep -u "$(id -u)" -f "$APPDIR/fusion serve" >/dev/null 2>&1 || pgrep -u "$(id -u)" -x fusion >/dev/null 2>&1; then
    say "Done. Fusion is already running: stop it (Ctrl+C where it runs) and start it from the apps menu, or with: fusion serve --open"
    return 0
  fi
  say "Done. Next time, open Fusion from the apps menu or run: fusion serve --open. Run this line again to update it."
  step "Starting Fusion ${TAG#v} (it opens in your browser; press Ctrl+C here to stop it)"
  cleanup; trap - EXIT INT TERM
  if [ -n "${FUSION_NO_START:-}" ]; then return 0; fi
  if [ -r /dev/tty ] && { : </dev/tty; } 2>/dev/null; then exec "$APPDIR/fusion" serve --open </dev/tty; fi
  exec "$APPDIR/fusion" serve --open </dev/null
}

main() {
  FOLDER=
  if [ $# -gt 0 ] && [ -n "$1" ]; then
    case $1 in
      -h | --help) sed -n '2,13p' "$0" 2>/dev/null || say "Usage: install.sh [FOLDER]"; exit 0 ;;
    esac
    case $1 in
      "~") d=$HOME ;;
      "~/"*) d="$HOME/${1#??}" ;;
      *) d=$1 ;;
    esac
    [ -d "$d" ] || stop "$1 is not a folder on this computer."
    FOLDER=$(cd "$d" && pwd -P)
  fi
  case $(uname -s) in
    Darwin) install_mac ;;
    Linux) install_linux ;;
    *) stop "this script is for a Mac or Linux. On Windows, build from source for now: https://github.com/$REPO#download-and-install" ;;
  esac
}

# everything above only defines; nothing runs until the whole script has arrived
main "$@"
