# 1. Scope

**One person, one computer, one binary: the model covers what that binary listens to, runs and keeps.**

**What:** The build this model describes, its parts, the settings that change what is exposed, and what is out of
scope.

**Where:** Section 1 of the [threat model](../../threat-model.md). It describes Fusion 0.1.0 (public alpha), the
code on the default branch.

**Why:** A finding is in scope only if it lands in a part listed here, under the settings it names.

**How:** Check the part a report touches in the first table, then any setting it needs in the second.

## The modelled deployment

Fusion runs as one user on that user's own computer: a Mac with Apple silicon (the DMG and desktop app), Linux (a
tarball, or built from source). Windows is a target but not shipped: CI tries the build and a failure there doesn't
fail the run (`.github/workflows/rust-app.yml`). The `fusion` binary
holds the server, the engine, the models' runners, the plugin host and the web app's files. Its home folder is
`~/.config/fusion` on a new install (an existing `~/.config/pytts` is used where it already exists).

```mermaid
flowchart LR
  subgraph PC["One computer, one user"]
    DESK["Desktop app"] --> UI["Web app :8765"]
    UI --> API["API :8767"]
    API --- MCP["MCP :8769"]
    API --- NODES["Node link :8790"]
    API --- MESH["Mesh UDP 4242"]
    API --- HOME[("Home folder")]
  end
```

*The default ports. Only the web app and API are always on; the MCP server, node link and mesh start when you turn
them on.*

<details markdown="1">
<summary>The parts in scope (1 minute)</summary>

| Part | What it does | Code | Status |
|---|---|---|---|
| Web app service | Serves the React app and forwards `/api`, `/media`, `/iiif`, `/public` to the API; holds no data and no token | `rust/app/src/ui.rs` | ✅ |
| API and request guard | Every route the app answers; the guard checks Host, `X-Fusion` and the token | `rust/app/src/guard.rs`, `rust/app/src/units/mod.rs`, `rust/server`, `rust/reads` | ✅ |
| Flow engine and steps | Runs workflows, webhooks, approvals | `rust/flow`, `rust/steps`, `rust/app/src/flows.rs` | ✅ |
| Ask and the agent | The chat, its tools, its shell | `rust/ask` | ✅ |
| MCP server and OAuth | Read-only tools for AI apps; OAuth 2.1 sign-in; tunnels | `rust/mcp` | ✅ (off by default) |
| Telegram bot | Alerts, questions, approval buttons | `rust/telegram` | ✅ (off by default; real Telegram untested from CI) |
| Email | Watched IMAP accounts over rustls | `rust/mail` | ✅ (off by default) |
| Plugin host and Python | WebAssembly plugins, outside programs, CPython for WASI | `rust/plugins`, `rust/app/src/plugin.rs` | ✅ |
| Sandboxes | microVMs here or on a node | `rust/sandbox`, `rust/nodes/src/sandboxes.rs` | ⚙️ only in builds with the `sandbox` feature ([sandbox](../sandbox.md)) |
| Nodes | Your other Fusion machines over Noise | `rust/nodes` | ✅ (off until you add a node) |
| Mesh | Nebula CA, tunnel, relay | `rust/mesh`, `rust/nodes/src/meshlink.rs` | ✅ (off by default) |
| Secrets and settings | OS secret store, native preferences | `rust/config/src/vault.rs`, `rust/native-prefs` | ✅ |
| Spend | Prices, ledger, budgets | `rust/spend` | ✅ |
| Backups and storage | Encrypted backups, rclone remotes | `rust/stores`, `rust/reads/src/storage.rs` | ✅ |
| Desktop shell | Tauri 2 window, tray, starts `fusion serve` | `desktop/src-tauri` | ✅ (macOS) |

</details>

<details markdown="1">
<summary>Settings that change what is exposed (1 minute)</summary>

| Setting | Default | What changes when you change it |
|---|---|---|
| `web_host` | `127.0.0.1` | `0.0.0.0` opens the web app to your network. The token is still required, but the `Host` check is off, because the guard checks Host only while bound to a localhost name |
| `web_port`, `api_port` | 8765, 8767 | Only the ports |
| `api_host` | `127.0.0.1` | Where the API listens; the web app forwards to it. Keep it local |
| `api_socket` | auto | The API also listens on a file socket beside the catalogue (a named pipe of this user on Windows) |
| MCP `enabled`, `tunnel` | off, `off` | The MCP server on `127.0.0.1:8769`; a quick or named Cloudflare tunnel exposes it, and webhooks, to the internet |
| *Open Fusion to the internet, with a sign-in* | off | The same tunnel answers the whole app to whoever signs in (ADR-140); it can't be turned on without a way to sign in |
| `node_host`, `node_port` | `0.0.0.0`, 8790 | The node link listens once you have added a node; only keys you added get past the handshake |
| Mesh | off | A Nebula host on UDP 4242; devices with a certificate reach the web app, API and node ports at 10.73.0.1 |
| Plugins' programs | not allowed | An allowed plugin's programs run in the system's sandbox on Linux and macOS, and as you on Windows |
| Plugin hooks | off | Hooks run as flows |
| *Run sandboxes and transcription steps for other Fusions* (`serve_nodes`) | on | Linked nodes may run sandboxes on this machine, and `asr.whisper` with the sound and model they send |
| `FUSION_SECRET_STORE` | `os` for the usual home | `file` keeps secrets in owner-only files |
| DBpedia | off on a new install | *names* or *text* send names or lines to DBpedia ([network](../../network.md)) |
| Face recognition | off | Faces are matched to people, locally |

</details>

## Out of scope

- **Someone with your unlocked computer, or a program already running as you.** As far as the OS is concerned, they
  are you. Use disk encryption and a screen lock.
- **The OS, the hardware and the hypervisor** under microsandbox. Fusion relies on them.
- **What a cloud service does** with what a feature you turned on sent it (an AI provider, Telegram, Cloudflare, an
  rclone remote, a training provider).
- **The project website** (fusion.app.adeelahmad.net) and its Google Tag Manager; see [analytics](../../analytics.md).
  The app loads nothing from Google.
- **`pytts/`**, the original Python app: a reference for parity tests only, never shipped or called by Fusion.
- **Keys and tokens in tests**: invented for the tests; they grant nothing.
- **Lawful use** of recording and biometric features is the user's duty ([privacy](../../../PRIVACY.md)).

## Next

- [2. Trust boundaries](../trust-boundaries.md)
- [3. Entry points](entry-points.md)
- Back to the [threat model](../../threat-model.md)
