#!/bin/sh
# Builds Fusion for iPhone and iPad and puts it on a device (make iphone) or in the simulator (make iphone-simulator).
# "cable" (make iphone-cable) is for a device Xcode can't connect to: cable.c installs it over the cable instead.
# Needs Xcode with your Apple account in it; a free one is enough. See README.md.
set -eu
cd "$(dirname "$0")"
say() { echo "$*"; }
stop() { echo "$*" >&2; exit 1; }

[ "$(uname -s)" = Darwin ] || stop "iPhone and iPad apps are built on a Mac, with Xcode."
xcodebuild -version >/dev/null 2>&1 || stop "Install Xcode from the App Store, open it once, then run this again."
where="${1:-device}"
only=
# (build: for the simulator, and put nowhere)
[ "$where" = build ] && where=simulator only=1
PATH="$HOME/.cargo/bin:$PATH"
if command -v rustup >/dev/null; then
  [ "$where" = simulator ] && target=aarch64-apple-ios-sim || target=aarch64-apple-ios
  rustup target list --installed | grep -qx "$target" || rustup target add "$target"
fi

without_watch() {
  mkdir -p FusionNoWatch.xcodeproj/xcshareddata/xcschemes
  sed '/Watch/d' Fusion.xcodeproj/project.pbxproj >FusionNoWatch.xcodeproj/project.pbxproj
  scheme=xcshareddata/xcschemes/Fusion.xcscheme
  sed 's/container:Fusion.xcodeproj/container:FusionNoWatch.xcodeproj/' "Fusion.xcodeproj/$scheme" >"FusionNoWatch.xcodeproj/$scheme"
  xcodebuild -project FusionNoWatch.xcodeproj "$@"
}

# xcodebuild. On a device the Apple Watch app is only there when asked for (WATCH=1): it takes two more app ids, and a
# free account gets few a week. In the simulator it's left out when this Xcode has no watchOS platform
build() {
  mkdir -p build
  if [ "$where" != simulator ] && [ -z "${WATCH:-}" ]; then
    say "Without the Apple Watch app. To add it: the same command with WATCH=1."
    without_watch "$@"
    return
  fi
  rm -f build/ok
  { xcodebuild -project Fusion.xcodeproj "$@" 2>&1 && : >build/ok; } | tee build/log.txt
  [ ! -f build/ok ] || return 0
  grep -Eqi 'watchOS [0-9.]+ (is not|must be) installed|unable to resolve.*watchos|SDK "watchos[^"]*" cannot be located|no available simulator runtimes for platform watch' build/log.txt || return 1
  say "This Xcode has no watchOS platform, so Fusion is built without its Apple Watch app. To add it: Xcode › Settings › Components › watchOS, then run this again."
  without_watch "$@"
}

if [ "$where" = simulator ]; then
  # the simulator takes any id, and needs no account
  build -scheme Fusion -configuration Debug -destination 'generic/platform=iOS Simulator' \
    -derivedDataPath build CODE_SIGN_IDENTITY=- FUSION_ID=local.fusion.phone.simulator build
  app=build/Build/Products/Debug-iphonesimulator/Fusion.app
  [ -z "$only" ] || exit 0
  xcrun simctl list devices booted | grep -q Booted ||
    stop "Built $app. Open a simulator (Xcode › Open Developer Tool › Simulator), then run this again to install it."
  xcrun simctl install booted "$app"
  xcrun simctl launch booted local.fusion.phone.simulator
  exit 0
fi

# the team that signs: TEAM=…, else Local.xcconfig's, else the one Xcode has
if [ -n "${TEAM:-}" ]; then
  echo "DEVELOPMENT_TEAM = $TEAM" >Local.xcconfig
elif [ ! -f Local.xcconfig ]; then
  teams=$(defaults read com.apple.dt.Xcode IDEProvisioningTeamByIdentifier 2>/dev/null |
    sed -n 's/.*teamID = "\{0,1\}\([A-Z0-9]\{10\}\)"\{0,1\};.*/\1/p' | sort -u)
  case $(printf '%s\n' "$teams" | grep -c .) in
    0) stop "Add your Apple account in Xcode › Settings › Accounts (a free one is enough), then run this again." ;;
    1) echo "DEVELOPMENT_TEAM = $teams" >Local.xcconfig ;;
    *) stop "Xcode knows several teams. Run this again with one of them, such as: make iphone TEAM=$(printf '%s\n' "$teams" | head -1)
$teams" ;;
  esac
fi

# over the cable alone, without the connection that Xcode and devicectl make ("The tunnel connection failed")
if [ "$where" = cable ]; then
  if [ -z "${DEVICE:-}" ]; then
    # (a newer device's id has a dash that its USB serial number leaves out)
    found=$(ioreg -p IOUSB -l -w0 | awk '/\+-o /{phone = /iPhone|iPad/} phone && /"USB Serial Number"/' |
      sed -n 's/.*= "\([0-9A-Fa-f]*\)".*/\1/p' | sed 's/^\(0000[0-9A-F]\{4\}\)\([0-9A-F]\{16\}\)$/\1-\2/' | sort -u)
    case $(printf '%s\n' "$found" | grep -c .) in
      0) stop "No iPhone or iPad is on a cable. Plug it in, unlock it, tap Trust, then run this again." ;;
      1) DEVICE=$found ;;
      *) stop "Several devices are on cables. Run this again with one of them, such as: make iphone-cable DEVICE=$(printf '%s\n' "$found" | head -1)
$found" ;;
    esac
  fi
  mkdir -p build/old-profiles
  allows() { security cms -D -i "$1" 2>/dev/null | grep -q "<string>$DEVICE</string>"; }
  # Xcode keeps using a Fusion profile made before this device was registered: moved aside, it makes a new one
  for p in "$HOME/Library/Developer/Xcode/UserData/Provisioning Profiles"/*.mobileprovision; do
    [ -f "$p" ] && security cms -D -i "$p" 2>/dev/null | grep -q '\.local\.fusion\.phone\.' || continue
    allows "$p" || mv "$p" build/old-profiles/
  done
  say "Building Fusion"
  build -scheme Fusion -configuration Release -destination generic/platform=iOS -derivedDataPath build -allowProvisioningUpdates build
  app=build/Build/Products/Release-iphoneos/Fusion.app
  codesign --verify --deep --strict "$app"
  for part in "$app" "$app"/PlugIns/*.appex; do
    allows "$part/embedded.mobileprovision" || stop "Apple hasn't registered this device for your account yet, so it would refuse Fusion. Open ios/Fusion.xcodeproj in Xcode with the device plugged in and unlocked, choose it at the top and press Run once (it may fail), then run this again."
  done
  clang -Wall -framework CoreFoundation -o build/cable cable.c
  build/cable "$DEVICE" "$app" "$(plutil -extract CFBundleIdentifier raw -o - "$app/Info.plist")" || stop "Fusion isn't on the device."
  say "Fusion is on your device. The first time, allow it there: Settings › General › VPN & Device Management."
  say "With a free Apple account it stops opening after 7 days: run this again to renew it. Nothing on the device is lost."
  exit 0
fi

# the device: DEVICE=…, else the only one connected
if [ -z "${DEVICE:-}" ]; then
  mkdir -p build
  list=build/devices.json
  xcrun devicectl list devices --json-output "$list" >/dev/null
  count=$(plutil -extract result.devices raw -o - "$list")
  found=
  n=0
  while [ "$n" -lt "$count" ]; do
    get() { plutil -extract "result.devices.$n.$1" raw -o - "$list" 2>/dev/null || true; }
    state=$(get connectionProperties.tunnelState)
    if [ -n "$state" ] && [ "$state" != unavailable ]; then
      found="$found$(get hardwareProperties.udid) $(get deviceProperties.name)
"
    fi
    n=$((n + 1))
  done
  case $(printf '%s' "$found" | grep -c .) in
    0) stop "No iPhone or iPad is connected. Plug it in, unlock it, tap Trust, then run this again." ;;
    1) DEVICE=${found%% *} ;;
    *) stop "Several devices are connected. Run this again with one of them, such as: make iphone DEVICE=${found%% *}
$found" ;;
  esac
fi

say "Building Fusion for $DEVICE"
build -scheme Fusion -configuration Release -destination "id=$DEVICE" \
  -derivedDataPath build -allowProvisioningUpdates build
xcrun devicectl device install app --device "$DEVICE" build/Build/Products/Release-iphoneos/Fusion.app
say "Fusion is on your device. The first time, allow it there: Settings › General › VPN & Device Management."
say "With a free Apple account it stops opening after 7 days: run this again to renew it. Nothing on the device is lost."
