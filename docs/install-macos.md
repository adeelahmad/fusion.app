# Installing Fusion on a Mac

Fusion for the Mac needs Apple Silicon (M1 or newer) and macOS 13.4 or later.

The quickest way is one line in Terminal, which also skips the "can't check the app" step below (a download made
with curl isn't quarantined): `curl -fsSL https://fusion.app.adeelahmad.net/install.sh | sh`. See
[Installing Fusion](install.md). The steps below are the way by hand, with the DMG.

1. Download the DMG from the [latest release](https://github.com/adeelahmad/fusion.app/releases) and open it.
2. Drag the Fusion icon onto the Applications folder.
3. The first time only, let your Mac open it. Pick one way:
   - **System Settings:** double-click Fusion in Applications; macOS says it can't check it, click Done. Open
     **System Settings › Privacy & Security**, scroll down, click **Open Anyway** next to "Fusion was blocked", then
     **Open Anyway** again.
   - **Terminal:** `xattr -dr com.apple.quarantine /Applications/Fusion.app`, then double-click Fusion.

After that it opens like any app. Add a folder of recordings, documents or pictures and it starts work; models
download the first time they're needed.

## Why macOS asks

Apple only skips that warning for apps signed with a paid Apple Developer ID and notarised by Apple. Fusion's alpha
builds are **ad-hoc signed** (`codesign -s -`) and **not notarised**: the project has no Apple Developer account
yet. The DMG is built in the open from this repository; its SHA-256 is published beside it on the release page, so
you can check what you downloaded:

```sh
shasum -a 256 ~/Downloads/Fusion-*-macOS-ARM64.dmg
```

Prefer to build it yourself? `make desktop` from a checkout gives the same app (see the README).

## Permissions Fusion asks for

macOS asks the first time a feature needs one, never at install:

- **Keychain**: when you save an AI key, token or password. Fusion keeps secrets there, not in files.
- **Screen & System Audio Recording** and **Microphone**: only if you turn on screen capture (off by default; the
  microphone and the computer's sound are separate switches, also off). See [Screen capture](user/screen-capture.md).
- **Files and folders**: for the folders you add.

## The bundle id is `local.pytts.desktop`, on purpose

Fusion was called pytts until December 2026. The desktop app keeps the bundle identifier `local.pytts.desktop`
because macOS ties to it the desktop app's own data (`~/Library/Application Support/local.pytts.desktop`: window
state and the shell's settings), its Keychain access, the permissions you granted it (Screen Recording,
Microphone, Files) and its place in Login Items. (Fusion's own settings are in the `local.fusion` preferences
domain and its home folder, which don't depend on the bundle id.) Changing it would
make every existing install look like a new app: settings and permissions lost, the Keychain asking again. It will
only change with a migration step that carries those over, and that is a decision recorded in an ADR first.

## The Dock shows the old icon

macOS keeps app icons in a cache, so after Fusion's logo changes the Dock or Finder can keep showing the old one
even though the app has the new one. From a checkout, `make dock-icon` fixes it (`make desktop` does it on its own
when the icon changed). Without a checkout, paste this in Terminal; it asks for your Mac password once, and only
the Dock and Finder restart:

```sh
L=/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister; touch /Applications/Fusion.app; $L -f /Applications/Fusion.app; sudo rm -rf /Library/Caches/com.apple.iconservices.store; rm -rf "$(getconf DARWIN_USER_CACHE_DIR)com.apple.dock.iconcache"; killall Dock Finder
```

If Fusion is pinned in the Dock and still looks old, drag it off the Dock, open Fusion, and pin it again.
