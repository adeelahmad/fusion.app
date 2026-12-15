#!/bin/sh
# Make the Mac's Dock and Finder show the icon a Fusion.app has now, not the one macOS cached.
#
# macOS keeps an app's icon in caches keyed by its path: after a new logo, a rebuilt or reinstalled Fusion.app can
# keep showing the old icon in the Dock and Finder. This re-registers each app given, and, when the icon changed
# since the last run (or FORCE=1), clears this user's Dock icon cache and restarts the Dock and Finder. Open windows
# stay open; only the Dock and Finder blink. No sudo. If an icon still looks old after this, see
# docs/install-macos.md ("The Dock shows the old icon").
#
#   scripts/dock-icon.sh [path/to/Fusion.app ...]   (default: /Applications/Fusion.app and the one `make desktop` builds)
set -u
[ "$(uname)" = Darwin ] || exit 0
here=$(cd "$(dirname "$0")/.." && pwd)
[ $# -gt 0 ] || set -- /Applications/Fusion.app "$here/desktop/target/release/bundle/macos/Fusion.app"
lsregister=/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister
stamp="$here/desktop/target/.dock-icon.sha256"
sums=""
for app in "$@"; do
  [ -d "$app" ] || continue
  touch "$app"
  "$lsregister" -f "$app" >/dev/null 2>&1 || true
  icns="$app/Contents/Resources/icon.icns"
  [ -f "$icns" ] && sums="$sums $(shasum -a 256 "$icns" | cut -d' ' -f1)"
done
[ -n "$sums" ] || exit 0
if [ "${FORCE:-0}" != 1 ] && [ -f "$stamp" ] && [ "$(cat "$stamp")" = "$sums" ]; then exit 0; fi
cache=$(getconf DARWIN_USER_CACHE_DIR 2>/dev/null || true)
[ -n "$cache" ] && rm -rf "${cache}com.apple.dock.iconcache"
killall Dock Finder >/dev/null 2>&1 || true
mkdir -p "$(dirname "$stamp")" && printf '%s' "$sums" >"$stamp"
echo "Fusion's icon changed: the Dock and Finder were restarted to show the new one"
