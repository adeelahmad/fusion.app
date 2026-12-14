# Brand

The desktop app's name, icon and colours, and where each one lives. Fusion's brand as a whole (the mark, palette,
type, usage and the campaign pictures) is in [docs/STYLE_GUIDE.md](../docs/STYLE_GUIDE.md); the assets themselves
are made in [`brand/`](../brand/README.md). Change them there first, then here.

## Name

| What | Value | Where |
|---|---|---|
| Name shown to users | Fusion | `productName` in `src-tauri/tauri.conf.json`, the page titles in `ui-react/index.html` and `ui-react/public/*.html` |
| Crate and executable | `fusion-desktop` | `src-tauri/Cargo.toml` (`pytts-desktop` until 8 Dec 2026; the login item is written again at start, so opening at login follows the new name) |
| Bundle identifier | `local.pytts.desktop` | `identifier` in `src-tauri/tauri.conf.json`. **Never change it**: it names the settings and data folders, the Keychain items' owner and what macOS treats as the same app across updates (ADR-026) |
| Deep links | `fusion://` and `pytts://` | `plugins.deep-link` in `src-tauri/tauri.conf.json` (both kept) |
| One-line description | Your recordings transcribed and searchable on this computer | `shortDescription` in `src-tauri/tauri.conf.json`, `description` in `src-tauri/Cargo.toml` |

Legacy names keep working on purpose: the `pytts` command, `PYTTS_*` variables, `~/.config/pytts`, the API's
`X-Pytts` header and cookies (see `rust/config/src/brand.rs` and ADR-026). A visual rebrand never touches them.

## Icon

The source is `src-tauri/icons/source-1024.png`: Fusion's mark (sound bars into linked nodes) in white on its blue tile, in macOS's icon
grid (an 824 px tile with transparent margin in a 1024 px square). It is a copy of
`brand/icon/png/icon-app-1024.png`, written by `node brand/build.mjs`. Every other file in `src-tauri/icons/` is
generated from it with the repository's Tauri CLI, from the app's root folder:

```sh
cargo tauri icon src-tauri/icons/source-1024.png
# or, without the Rust CLI: npx @tauri-apps/cli@3.0.0-alpha.6 icon src-tauri/icons/source-1024.png
```

This writes `32x32.png`, `64x64.png`, `128x128.png`, `128x128@2x.png`, `icon.icns` (macOS: Dock, Finder,
launcher), `icon.ico` (Windows: taskbar, installer), `icon.png` (Linux) and Android, iOS and Windows Store sizes;
keep only the files already here. The bundle uses the files listed under `bundle.icon` in
`src-tauri/tauri.conf.json` (`icon.icns` is the Dock's); the window uses the app's default icon.

The menu bar icon on macOS is `src-tauri/icons/tray-template.png`: the bare mark in black on nothing, 48x36
px, also written by `node brand/build.mjs`. The tray marks it as a template image, so macOS draws it in the menu
bar's own colours, light or dark. Windows and Linux show the colour app icon there. After `make desktop` the Makefile
touches Fusion.app and registers it again with Launch Services, since macOS keeps showing a cached icon for an app
at the same path. Install the Tauri CLI with
`cargo install tauri-cli --version '=3.0.0-alpha.6' --locked` if `cargo tauri` is missing (`kitchen doctor` checks
it).

## Colours

| Token | Light | Dark | Use | Where |
|---|---|---|---|---|
| `--accent` | `#3b63fb` | `#5b82ff` | buttons, links, highlights (Fusion's accent) | top of `ui-react/src/style.css` |
| `--accent-fg` | `#ffffff` | `#0b1020` | text on the accent | `ui-react/src/style.css` |
| `--brand` | `#3b63fb` | `#5b82ff` | the mark on the Starting window, the quick window's highlights | `ui-react/public/starting.css`, `quick.css` |
| `--muted` | `#646464` | `#a0a0a0` | secondary text | `ui-react/src/style.css` |
| `--line` | `#8884` | | borders and dividers | `ui-react/src/style.css` |
| `--danger` | `#c62828` | `#ff6b6b` | error messages | `ui-react/src/style.css` |

The desktop's own windows (Starting Fusion, the quick window, Preferences) follow the system's light or dark mode
with `prefers-color-scheme` media queries: they have no Appearance setting of their own, and macOS 13's WebKit may
not have `light-dark()`. The main window is the web app, which follows Fusion's own Appearance setting. Keep text on
`--accent` readable (4.5:1 for body text).

## Startup screen

`ui-react/public/starting.html` shows the mark while Fusion starts: its three nodes pulse in turn until the server
answers, and stands still under Reduce Motion. The same window says how to install Fusion or why it didn't start.
