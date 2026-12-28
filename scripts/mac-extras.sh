#!/usr/bin/env bash
# What goes inside Fusion.app beside Fusion itself: its keyboard (scripts/keyboard.sh) and its Share menu and Finder
# extensions (scripts/extensions.sh), and Siri's list of actions when scripts/shortcuts.sh made one (its folder in
# FUSION_SHORTCUTS). Prints them as Tauri's `bundle.macOS.files`. One that can't be built is left out,
# with a line saying so, and the exit code is 1 then.
set -uo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
files= ok=0
add() { files="$files${files:+,}\"$1\":\"$2\""; }
if keyboard=$("$HERE/keyboard.sh"); then add "Library/Fusion Keyboard.app" "$keyboard"
else ok=1; echo "Fusion's keyboard wasn't built (see above), so this Fusion.app comes without it" >&2; fi
if extensions=$("$HERE/extensions.sh"); then
  while IFS= read -r e; do add "PlugIns/$(basename "$e")" "$e"; done <<< "$extensions"
else ok=1; echo "Fusion's Share menu and Finder extensions weren't built (see above), so this Fusion.app comes without them" >&2; fi
if [ -n "${FUSION_SHORTCUTS:-}" ]; then add "Resources/Metadata.appintents" "$FUSION_SHORTCUTS/list/Metadata.appintents"; fi
echo "{$files}"
exit $ok
