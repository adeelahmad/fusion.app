# Fusion for the desktop

Fusion was called pytts until 2 December 2026; the old name's command, folders and `pytts://`
links still work (ADR-026). Brand and icon: [BRAND.md](BRAND.md).

Fusion in its own window: a native app (macOS first; Windows and Linux build too) whose window is
Fusion's web app on this computer. Made with [Kitchen](https://github.com/adeelahmad/tauri-desktop-template)
(Rust, Tauri 3 alpha) as a web app.

- **It opens Fusion.** When Fusion's web app answers on `127.0.0.1:8765` (fusion running as a login service -
  `fusion service install` - or `fusion serve` in a terminal), the window opens on it. When it doesn't, the
  app starts `fusion serve` itself, with your login shell's environment (so ffmpeg, whisper.cpp and the rest
  are found), shows a small window while it starts, and stops it when you quit. Its output goes to
  `fusion-serve.log` in the app's log folder.
- **Signed in.** Fusion's access token (`~/.config/pytts/web.token`, or `$PYTTS_HOME/web.token`; made here
  the way Fusion makes it when there's none yet) is sent with every request by the app's loopback proxy, so
  there's no sign-in page. Nothing leaves the computer: the proxy only talks to `127.0.0.1`.
- **Not installed?** The small window says how to install Fusion (`make install` in the Fusion checkout).
  Fusion is found through `$PYTTS_BIN`, `~/.local/bin`, `/opt/homebrew/bin`, `/usr/local/bin`, `~/bin` and
  your login shell's `PATH`.
- `pytts://` links open in it; one copy runs at a time (opening it again brings the window forward); the
  window's size and place are remembered; Cmd+, opens Fusion's Settings page; Window Preferences (Cmd+Option+,) has the Dock and menu bar icons, zoom and
  opening at login.
- **The menu bar icon** (on by default): a click shows the window; a right click has Pause Workers, Resume
  Workers, Limit Workers to 1, Limit to Configured (each enabled as Fusion's state allows: it's asked every five
  seconds, and the tooltip says when it's paused or limited), Add File… (the system's file dialog; they go first
  in Fusion's queue), Search… and Quit (`src-tauri/src/fusion.rs`, `tray_action`). Minimizing or closing the
  window keeps the app in the menu bar, the Dock icon gone until it's shown again (Preferences:
  `minimizeToMenuBar`).
- **Quick Search**: Option+Space over any app opens a small window that finds what Cmd+K in Fusion does
  (`ui-react/public/quick.html`, the `fusion_quick_*` commands); the same keys close it. The keys (`quickShortcut`) are
  chosen with **Change** at its bottom or **Search Shortcut…** in the menu: `src-tauri/src/hotkeys.rs` binds them, and
  `desktop-core/src/hotkeys.rs` knows which ones macOS keeps for itself (Cmd+Space, until Spotlight's shortcut is turned
  off). `fusion-desktop --search` opens it in the running app. `rust/tools/search_keys_e2e.py` tries it all under Xvfb.

## Build it on a Mac

Once (Xcode's command line tools, Rust, Node, the Tauri 3 CLI):

```sh
xcode-select --install 2>/dev/null; command -v cargo >/dev/null || curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y
. "$HOME/.cargo/env"; command -v npm >/dev/null || brew install node
cargo install tauri-cli --version '=3.0.0-alpha.6' --locked
```

Then, in this folder (`desktop/` in Fusion):

```sh
make build                                   # the UI's own pages, then cargo tauri build
open target/release/bundle/macos/Fusion.app   # or copy it to /Applications
```

`target/release/bundle/dmg/` has a `.dmg` too. The build is signed ad hoc (`signingIdentity: "-"`):
fine on the Mac that built it; to give it to others, sign and notarize it with a Developer ID
(docs/GUIDE.md, "Signing").

## Change it

| What | Where |
|---|---|
| Fusion's port (8765, its API 8767) | `wrapper.url` in `config/settings.json`, `PORT` / `API_PORT` in `desktop-core/src/fusion.rs` |
| Finding, starting and stopping Fusion; the token | `desktop-core/src/fusion.rs` (tests: `cargo test -p desktop-core fusion`) |
| The window's side: the small window, when the web app opens | `src-tauri/src/fusion.rs`, `ui-react/public/starting.*` |
| The token header | `wrapper.headers` in `config/settings.json` |
| Name, icon, colours | `BRAND.md` |
| Features (tray, shortcuts, updater, installers...) | `kitchen features`, `kitchen enable <feature>` |

## Built with Kitchen

A Rust + [Tauri 3](https://tauri.app) (alpha) desktop app for macOS, Windows (and Linux for development).
Everything runs on the user's machine.

## What's inside

| Part | Where | Cargo feature |
|---|---|---|
| Chunking (size, overlap), file store, BM25 + vector + hybrid (RRF) search, parallel ingest | `desktop-core/src/{chunk,store,engine,fuse,config}.rs` | always |
| Tray / macOS menu-bar icon with its own menu, global shortcuts (rebind by pressing keys) and an app-defined menu next to the platform's App/Edit/Window menus; all three run actions through one registry. Settings → Tray & shortcuts | `desktop-core/src/actions.rs`, `src-tauri/src/tray.rs` | `tray-menu` |
| Official Tauri plugins (see the table below) | `src-tauri/src/lib.rs`, `src-tauri/capabilities/` | |
| Single instance: a second launch focuses the running window (file lock + loopback knock, std only) | `src-tauri/src/single.rs` | `single-instance` |
| Security defaults: navigation limited to the app's own pages, strict CSP, frozen JS prototypes, no global Tauri object with React, dev tools in debug builds only (`APP_DEVTOOLS=1` opens them) | `src-tauri/src/guard.rs`, `tauri.conf.json` | always |
| `.env` and `.env.local` in development builds only (see Develop) | `desktop-core/src/dotenv.rs`, `src-tauri/src/main.rs` | always |
| Git hooks without Python: `kitchen hooks install` runs fmt and clippy (and prettier and eslint on `ui-react/`) before each commit | `.githooks/pre-commit` | always |
| JSON-lines logs per process in the app data `logs/` folder, rotated by size, home folder written as `~`; level in Settings → Logs or `APP_LOG=warn,desktop_core=debug` | `desktop-core/src/logging.rs` | always |
| React 19 + Vite frontend | `ui-react/` | |
| `--self-test` (CI runs it on every installed build) | `self_test` in `src-tauri/src/lib.rs` | always |
| Hardened parsers: a size cap per input type, no panics (a panic becomes an error), fuzz targets for every parser of outside input (`make fuzz`) | `desktop-core/src/untrusted.rs`, `fuzz/` | always |
| Dependency policy (licences, advisories, bans, sources) and `make audit`: cargo-deny, cargo-audit, `npm audit`, each skipped with an install hint when missing | `deny.toml`, `Makefile` | always |

The default features are the parts you picked when generating. Turn one off for a build
with `--no-default-features --features ...`.

### Tauri plugins

Chosen when the app was generated. Each is a crate in `src-tauri/Cargo.toml`, a
`.plugin(...)` call in `src-tauri/src/lib.rs`, permissions in `src-tauri/capabilities/`
(`desktop.json` for desktop-only ones) and a package in `ui-react/package.json`. Widen a permission set only as far as you need.

| Plugin | Rust crate | JS package | Permissions |
| --- | --- | --- | --- |
| Start at login (desktop) | `tauri-plugin-autostart` | `@tauri-apps/plugin-autostart` | `autostart:default` |
| Deep links (`fusion-desktop://`, set in `tauri.conf.json`) | `tauri-plugin-deep-link` | `@tauri-apps/plugin-deep-link` | `deep-link:default` |
| Remember window size and position (desktop) | `tauri-plugin-window-state` | `@tauri-apps/plugin-window-state` | `window-state:default` |

## Develop

```sh
make setup       # once: Tauri CLI + pre-commit hooks
make dev         # run the app with hot reload
make test        # tests (no downloads)
make lint        # fmt, clippy, linters, pre-commit hooks
make check-windows  # clippy the Windows build from Linux or macOS (cargo-xwin)
make self-test   # what CI checks on every installer
make help        # everything else (db-up, docker-test, build, …)
```

`compose.yaml` has an optional Postgres + pgvector (`make db-up`, then
`APP_PG_URL=postgres://app:app@localhost:5433/app`) and a Linux build container.
See [CONTRIBUTING.md](CONTRIBUTING.md) for commits, PRs and releases.
[docs/GUIDE.md](docs/GUIDE.md) explains the architecture, how to add a feature, how settings
work, and where each module is documented (`cargo doc --workspace --no-deps --open`).

Linux needs `libwebkit2gtk-4.1-dev librsvg2-dev`.

**Environment files.** Development builds (`cargo tauri dev`, `cargo run`) read `.env` and
then `.env.local` from the project folder before anything else starts; see `.env.example`.
Variables already set in your shell win, and `.env.local` wins over `.env`. The parser is
tiny and has no dependency (`desktop_core::dotenv`): `KEY=value`, `export KEY=value`, `#`
comments, `'single'` and `"double"` quotes with `\n` escapes, one line per variable.
Release builds never read these files, and nothing bundles them; both are in `.gitignore`.
(Vite reads only `ui-react/.env*`, so these never reach the frontend bundle.)

**Git hooks.** `kitchen hooks install` (or `git config core.hooksPath .githooks`) turns on
`.githooks/pre-commit`: when Rust files are staged it runs `cargo fmt --check` and
`cargo clippy -D warnings`, and on staged `ui-react/` files it runs prettier and eslint.
`kitchen doctor` warns while they are off; `git commit --no-verify` skips them once. It is
the Rust-only alternative to `make hooks` (the pre-commit framework): git uses one or the other.
The UI is React in `ui-react/`; `cargo tauri dev` starts Vite with hot reload, and
`cargo tauri build` builds it first. Build it once (`npm --prefix ui-react ci --include=dev && npm --prefix ui-react run build`)
before a plain `cargo build`, which embeds `ui-react/dist`.
App data (store, database, model cache) lives in the OS app-data folder for
`local.pytts.desktop`; settings in its config folder.

### Profiles

Settings → Profiles adds separate profiles (for example Work and Personal). Each has its own
settings, documents, index, keys, backups and logs. The default profile uses the app
folders as before; the others live in `profiles/<id>/` inside them. Switching restarts the
app into the other profile. `APP_PROFILE=<id>` opens one for a single run, and the MCP
server registers with the profile it was set up from.

### Settings

Search, ingest and watch settings live under `config` in `settings.json` (the Settings
screen edits them; `desktop-core/src/config.rs` documents every key). Everything optional
is off by default; values are clamped to safe ranges.

| Key | Default | |
|---|---|---|
| `search.mode` | `auto` | `vector`, `keyword`, or `hybrid` (weighted reciprocal rank fusion) |
| `search.topK`, `search.candidates` | 10, 50 | results, and candidates per list before fusing |
| `search.vectorWeight`, `search.keywordWeight`, `search.rrfK` | 1, 1, 60 | fusion |
| `search.minVectorScore`, `search.minKeywordScore`, `search.minScore` | none | thresholds per list and on the final score |
| `search.keywordEngine` | `auto` | Postgres: `bm25` (when built in), `fulltext` |
| `search.bm25Tokenizer` | `bert_base_uncased` | pg_tokenizer model |
| `postgres.upgrade`, `postgres.upgradeCopy` | `ask`, off | a data folder from an older major Postgres: `ask` first, upgrade `auto`matically, or `off` (keep the old server); `--copy` instead of `--link` (docs/GUIDE.md, "Postgres upgrades") |
| `ingest.workers` | 1 | parallel read/chunk/embed; 0 = one per core |
| `ingest.chunkChars`, `ingest.chunkOverlap` | 800, 0 | chunking |
| `ingest.extensions`, `ingest.maxFileMb` | common text types + pdf, 64 | what ingest takes; larger files are refused before they are read |
| `watch.enabled` | false | auto-ingest from the drop folder (`Documents/<app> Inbox`) and `watch.paths` |
| `backup.intervalHours`, `backup.keep`, `backup.folder`, `backup.encrypt` | 0, 5, app data, off | scheduled backups; a synced folder keeps a copy off the computer |
| `resources.memoryBudgetMb` | 0 (none) | caps ingest workers and embedding batches by free memory inside the budget; files that would not fit are skipped with a reason |
| `resources.gpuBudget`, `resources.gpuLayers` | off, 0 | cap the local model's GPU layers (0 = CPU only) |
| `resources.onnxProvider` | `cpu` | preferred ONNX Runtime provider (`auto`, `coreml`, `directml`, `cuda`); falls back to the CPU when not built in |
| `tray.enabled`, `tray.items` | off, show/hide · search · clipboard · pause · settings · quit | each item `{id, label, action, shortcutHint?, enabled}`; `action` `separator` draws a line |
| `tray.leftClickOpens`, `tray.closeToTray`, `tray.showInMenuBarOnly` | on, off, off | left click shows the window; closing hides it; macOS: no Dock icon |
| `shortcuts` | none | `[{accelerator, action}]`, e.g. `CmdOrCtrl+Shift+K`; an empty accelerator turns off a code default |
| `menu.title`, `menu.extra` | `Actions`, none | items added after the ones the code defines |
| `net.offline` | false | block every request that leaves the computer (a local model server still works) |
| `net.allow`, `net.deny` | empty | host lists; `*.example.com` covers subdomains; every redirect hop is checked |
| `net.proxy`, `net.noProxy` | system | empty = `HTTPS_PROXY`/`ALL_PROXY`, `direct`, or an `http://`/`socks5://` URL |
| `net.caFiles` | empty | PEM files trusted instead of the bundled Mozilla roots (company TLS inspection) |
| `net.pins`, `net.pinsOff` | none | `{"updates.example.com": ["<PEM or file>"]}`: only those CAs may vouch for the host |

Backups are one JSON-lines file each (a manifest with a SHA-256, then the chunks with their
provenance). Restoring checks the file first, backs up the index it replaces, and embeds the
chunks again with the current model, so a backup moves between models, stores and computers.
Before a Postgres schema migration the old rows are kept in `chunks_before_migration`.
With `backup.encrypt` on, backups are sealed with ChaCha20-Poly1305 under a random key kept
owner-only in the data folder (ring, already in every build). Settings shows it as a
recovery key; restoring on another computer asks for it.

### Tray, shortcuts and menus

The tray (a template image in the macOS menu bar), global shortcuts and the app menu all
name actions by id and run them through one registry (`desktop_core::actions`):
`show_hide`, `show`, `hide`, `search` (focus the search box), `ingest_clipboard`,
`ingest_drop_folder`, `pause_resume` (ingest and folder watching, for this session),
`settings` and `quit`. The app's own actions emit `app-action` to the window and call the
backend's `action` method (`src-tauri/src/service.rs`). Add one with
`kitchen generate menu export_csv --label "Export CSV" --shortcut CmdOrCtrl+Shift+E`, or
give an action a default global shortcut with `kitchen generate shortcut search CmdOrCtrl+Alt+F`.
Changes in Settings apply at once. An unknown action, a bad accelerator, two actions on the
same keys, or keys another app already holds are listed in Settings, not fatal. On macOS
the standard App, Edit and Window menus stay (copy and paste keep working); Windows and
Linux get a menu bar only when the app menu has items. Clipboard text is read with
`pbpaste`, PowerShell's `Get-Clipboard`, or `wl-paste`/`xclip`/`xsel` on Linux.

### Web app settings (chosen before you build)

The web app's settings are **yours as the developer**: the `wrapper` section of
`config/settings.json`, compiled into the app and read-only at run time. Preferences
(Cmd/Ctrl+,) shows the user only the fields you list in `wrapper.userEditable`, and the
app refuses a change to any other field, whatever the page sends. The user's changes and a
certificate pinned on first use are kept apart (`config.wrapper` in the user's
`settings.json`) and merged over your settings.

| Key in `config/settings.json` → `wrapper` | Generated from | |
|---|---|---|
| `url` | `--web <url>` / `kitchen set web_url=<url>` | the site (https; plain http only to this computer) |
| `insecureTls`, `pinnedSha256` | `--insecure-tls` / `kitchen set web_insecure_tls=true`, `web_cert_sha256=<hex>` | accept the site's own certificate, pinned by SHA-256 (empty: pinned on first use, and Preferences can forget it) |
| `captureKeys`, `releaseShortcut` | `--capture-keys`, `--release-shortcut` / `kitchen set capture_keys=true`, `release_shortcut=Ctrl+Alt+Shift+K` | send system keys to the page, and the shortcut that gives them back |
| `microphone`, `camera`, `screen`, `muted` | `--mic`, `--camera`, `--screen`, `--muted` / `kitchen set web_microphone=true` (and `web_camera`, `web_screen`, `web_muted`) | media for the site; start muted |
| `startCaptured`, `zoom`, `userAgent`, `features`, `headers`, `autofill`, `fillOnLoad`, `proxy` | edit the file | see docs/GUIDE.md, "Wrap a web app" |
| `openInBrowserApp` | edit the file | the browser for "Open in Browser…" (Page menu, Cmd/Ctrl+Shift+O), the fallback for sites that break in the web view: empty (default) for the default browser, or an app name such as `Google Chrome` (macOS, `open -a`) or `firefox` (a program on `PATH`); only the current page of the site, http(s) only |
| `dockIcon`, `menuBarIcon`, `runAtStartup`, `rememberWindow` | edit the file | the defaults for the user's window and startup preferences: Dock icon on (macOS), menu bar / system tray icon off, open at login off, remember the window's size and place on; the Dock icon and the menu bar icon are never both off. They use the `tray_menu`, `tauri_autostart` and `tauri_window_state` parts, which `kitchen new --web` turns on; a part that is not built in is not offered |
| `userEditable` | edit the file | what the user may change: default `["releaseShortcut", "zoom", "muted", "startCaptured", "dockIcon", "menuBarIcon", "runAtStartup", "rememberWindow"]`; also allowed: `captureKeys`, `microphone`, `camera`, `screen`; `[]` for none |

`kitchen set` rewrites `config/settings.json` from the new answer (keeping your other edits
with a 3-way merge). After any change, rebuild: the settings are part of the binary.

Every request (model, voice and Postgres downloads, AI providers, telemetry) goes through
`desktop-core/src/net.rs` and obeys `net`. Child processes (the Python worker, uv) get the
proxy, the CA file and offline switches (`HF_HUB_OFFLINE`, `UV_OFFLINE`) in their environment.

## Versions and changelog

The desktop app has Fusion's version and ships with it: the repository's `scripts/version.sh` keeps
`tauri.conf.json`, `Cargo.toml` and the UI's `package.json` at Fusion's version, and its releases and
changelog (`CHANGES.md` at the top of the repository) cover the desktop app too. See
[docs/releases.md](../docs/releases.md).
