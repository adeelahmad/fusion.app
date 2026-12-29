# Fusion for iPhone and iPad

An app and a keyboard, in Rust (ADR-139). What they do for a person: [docs/user/iphone.md](../docs/user/iphone.md).

| Part | What |
|---|---|
| `../rust/phone` | Everything they know: pairing, the calls to Fusion, the dictionary kept offline, sync, what each key does. Tested on any computer |
| `../rust/dictionary` | The dictionary itself, the same code as in Fusion and the Mac keyboard |
| `src/` | UIKit called from Rust through [objc2](https://github.com/madsmtm/objc2): `app.rs` (tabs, pairing link), `page.rs` (a screen: asks `rust/phone` what's on it), `draw.rs` (each block of a screen as views), `theme.rs` (colors and letters), `media.rs` (pictures, the player, opening a file), `capture.rs` (recording, photos, files, a link), `screens.rs` (Dictionary, Set up, Find text to copy), `form.rs` (the editor), `list.rs` (a list any of those can be), `keys.rs` (the keyboard), `platform.rs` (network, keychain, shared folder) |
| `app/main.c`, `keyboard/start.c`, `share/start.c`, `look/start.c` | One call each into Rust. `share` is Share to Fusion (`src/share.rs`), `look` is Search in Fusion (`src/look.rs`), which shows the app's own screens and links its frameworks too |
| `shared/Intents.swift`, `app/Bridge.swift` | What Siri, Shortcuts and Spotlight can do (ADR-149). Apple's tools read App Intents out of Swift source, so they can't be Rust: each carries a question to `src/quick.rs`, which asks `rust/phone/src/quick.rs` |
| `watch/` | The Apple Watch app, in SwiftUI: Apple gives a Watch app no other way to draw, and Rust has no ready-made build for older Watches. It asks the iPhone (`src/watch.rs`), which answers with the same code |
| `Fusion.xcodeproj` | Six targets: Rust (runs `build-rust.sh`), Fusion (the app), FusionKeyboard, FusionShare and FusionLook (extensions) and FusionWatch. Every line about the Watch has "Watch" in it: a Mac without Xcode's watchOS builds from a copy without them |
| `Config.xcconfig` | The version, the ids and the settings all targets share |

A screen is data: `rust/phone/src/screens.rs` makes a `Page` of `Block`s (`page.rs` there) from what Fusion answers, and
`draw.rs` draws any of them. A new screen is a new `Go` and a function there; nothing here changes unless it needs a
new kind of block.

The app and the keyboard are one library. The keyboard has little memory, so only the app links the frameworks that
play, record and pick photos (`FUSION_FRAMEWORKS` in `Config.xcconfig`). Code here may use their classes, which are
looked up as the app runs, but never a constant or function of theirs: the keyboard wouldn't link.

## Put it on a device

On a Mac with Xcode, an Apple account added in Xcode › Settings › Accounts (a free one is enough), and the device
connected, unlocked and trusted:

```sh
make iphone                              # from Fusion's folder
make iphone TEAM=ABCDE12345 DEVICE=<id>  # when Xcode knows several teams, or several devices are connected
make iphone-simulator                    # into the simulator that's open; needs no account
```

The first time, turn on **Developer Mode** on the device (Settings › Privacy & Security) and allow the app (Settings ›
General › VPN & Device Management).

With a free account Apple ends the app's signature after 7 days: run `make iphone` again to renew it. What's on the
device stays. A free account can't use iCloud or VPN extensions, so the app has neither; the mesh goes through the
Mobile Nebula app.

When Xcode says "The tunnel connection failed while the system tried to connect to the device", plug the device in, unlock
it and run `make iphone-cable` instead. It builds and signs the same app, puts it on over the cable without that connection
(`cable.c`), and says it's there only once the device's own list has it. Apple must know the device first: if it doesn't,
the command says how.

## Check a change

```sh
rust/tools/ioscheck/check.sh                          # types and lints for iOS, on any computer
cargo test --release --manifest-path rust/phone/Cargo.toml
```

To see a screen's data from a running Fusion, `rust/tools/phone_e2e.py` drives the same code. Neither draws a screen. After changing `src/`, build with `make iphone-simulator` (a debug build: objc2 also checks
there that every method has the signature UIKit expects).

Every screen photographed in the simulator, with invented data: `rust/tools/ios_screens.py` (it says how at its top).

To try it by hand: `make iphone-try` opens an iPhone and an iPad in the simulator, paired with a Fusion of invented files
that keeps running; `make iphone-try TRY=stop` ends it. It uses the last build, so run `ios/install.sh build` after a
change.

iOS 26.5's simulator gives every custom keyboard at least 444 points of height, however little it asks for: `keys.rs`
keeps the keys at the bottom of that, and asks for more for its search only when it has less than it needs (asked for
more, iOS then takes most of the screen).
