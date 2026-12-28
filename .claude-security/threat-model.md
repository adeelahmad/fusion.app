Claude wrote this file from the sources it names: the code at master 34a7877, gone over again on 28 December 2026 at a109e42c (line numbers
given below are the first reading's), `docs/threat-model.md`,
`docs/network.md`, `PRIVACY.md` and `SECURITY.md`. Where it says that a thing is absent, closed or not set, it
speaks of those sources alone. The full threat model for people is [docs/threat-model.md](../docs/threat-model.md);
this file is its summary for security scans, with the code facts a scan needs. Change both together.

The four scoping answers below were picked by Claude from those documents, at the owner's standing request to
decide rather than ask. They were not typed by the owner.

## system

Fusion is a local-first desktop app for one person and their own data, shipped as one Rust binary (`fusion`, also
linked as `pytts`) with an embedded React web app (`web/`, built into `web/dist`) and a Tauri 2 desktop
shell (`desktop/`). It takes in audio, video, pictures, documents, email and web pages; keeps a SQLite catalogue (locked with a key once the owner turns that on, ADR-150),
a knowledge graph, embeddings, faces and voiceprints; runs workflows the user builds; and builds datasets and
trains small models [README.md, docs/threat-model.md].

Parts that take input from outside the process:

- the HTTP server: web app and API on `127.0.0.1:8765` by default [docs/network.md, Listening];
- the MCP server and its OAuth 2.1 sign-in (`rust/mcp`), reachable from outside through the optional Cloudflare
  quick tunnel [docs/network.md; rust/mcp/src/oauth.rs:1-17];
- a paired iPhone's or iPad's calls at `/phone/v1/` (`rust/app/src/phones.rs`, `PASSED`), locked end to end
  (`rust/envelope`, ADR-170);
- the functions' invoke address (`rust/functions/src/outside.rs`, ADR-128), state machines' task tokens
  (`POST /api/states...`) and the podcast address (`rust/app/src/made.rs`, ADR-167);
- a model acting for the owner in Ask or the assistant (`rust/actions`, ADR-129, ADR-154), steered by text it reads;
- the sync folder (`rust/sync`), the `sent` folder (`rust/send`), websites followed (`rust/app/src/feeds.rs`), marketplace
  registries (`rust/marketplace`), rented machines (`rust/nodes/src/rented.rs`);
- webhooks at `POST /hooks/<id>` [rust/app/src/guard.rs:22-26];
- the node link (Noise) and the Nebula mesh to the user's other machines (`rust/nodes`, `rust/mesh`)
  [docs/threat-model.md, ADR-100, ADR-102];
- the Telegram bot (`rust/telegram`), IMAP mail, web search for Ask, DBpedia lookups [docs/network.md];
- parsers for every media type Fusion reads, ffmpeg as a separate program, WebAssembly plugins in wasmtime, and
  microVM sandboxes (microsandbox) for heavier tools [docs/threat-model.md].

Whom it trusts (Claude's answer to "Trust", from the docs): the holder of the API token in `web.token` in Fusion's
home folder [rust/app/src/guard.rs:107-111, 147-157]; machines the owner linked in Nodes, by pinned Noise keys, and
mesh devices with a certificate Fusion signed and has not revoked [docs/threat-model.md]; MCP clients the owner
pressed Allow for in Settings [rust/mcp/src/oauth.rs:12]; the cloud providers the owner added (AI, Telegram,
rclone remotes, remote training) with what each feature sends them [docs/network.md]; plugins only within the
permissions shown before first use [docs/threat-model.md].

Built with Cargo, each `rust/*` crate its own workspace; CI builds with `--locked` [CLAUDE.md].

## adversaries

Who can reach it (Claude's answer to "Reach", from the docs; the widest reading is taken):

- any web page open in the user's browser, which can send requests to `127.0.0.1:8765` (CSRF, DNS rebinding)
  [docs/threat-model.md];
- anyone on the user's network, when `web_host` is set to `0.0.0.0` [docs/network.md, Listening;
  rust/config/src/settings.rs:979];
- anyone on the user's network while a phone join link from Settings › Mesh › Add a phone is live: a separate
  listener on all interfaces and a random port answers only `/join/<token>` (128-bit token, once, 10 minutes) and
  serves the phone's `fusion.yml`, private key included, over plain HTTP [docs/threat-model.md; docs/network.md;
  ADR-080 amendment 2026-12-14];
- anyone on the internet, through the Cloudflare tunnel when the owner starts it: the MCP and OAuth endpoints, and
  webhooks if the owner gives out their address [docs/network.md; rust/app/src/guard.rs:121-125]; and a paired
  iPhone's or iPad's calls under `/phone/v1/` (a fixed list with a switch for each device), each device with its own token [ADR-139; rust/app/src/phones.rs];
- devices on the user's Nebula mesh and linked nodes, and a node that was compromised [docs/threat-model.md];
- authors of content Fusion reads (files, email, web pages, transcripts): hostile parser input and prompt injection
  into models and agents [docs/threat-model.md];
- a model the user lets act, steered by hostile text, within the mode they picked; `never()` in `rust/actions/src/lib.rs`
  lists what no mode reaches [ADR-129; ADR-154];
- whoever holds a stolen disk, a copied home folder or the default store, for what the user locked [ADR-150];
- a rented machine, within the sandbox or step it was given [ADR-109];
- authors of plugins and workflows the user installs, and the supply chain of crates, npm packages, model files,
  ffmpeg, rclone and container images [docs/threat-model.md];
- cloud services the user chose, which see what is sent to them [docs/network.md].

Entry points by path: the HTTP routes in `rust/app/src/units/mod.rs` and the routers built in
`rust/app/src/main.rs` (for example Ask at `rust/app/src/main.rs:920-937`), `rust/app/src/mcp.rs`,
`rust/app/src/namespaces.rs`, `rust/app/src/triage.rs`, `rust/app/src/units/fusion_reads.rs`; MCP and OAuth in
`rust/mcp/src/lib.rs` and `rust/mcp/src/oauth.rs`; Telegram in `rust/telegram`; the node link in `rust/nodes`;
the mesh in `rust/mesh`; the plugin host and sandbox in `rust/app/src/plugin.rs`, `rust/app/src/sandbox.rs` and
`rust/sandbox`.

## assets

Where code enforces the trust boundary of the HTTP server: `Guard::check_at` in `rust/app/src/guard.rs:120-160`,
called from `rust/app/src/units/fusion_reads.rs:416`, `rust/app/src/namespaces.rs:568`,
`rust/app/src/triage.rs:86`, and built for Ask and MCP at `rust/app/src/main.rs:931` and `rust/app/src/mcp.rs:396`.
The MCP tunnel's boundary is the OAuth server in `rust/mcp/src/oauth.rs`. The node link's boundary is Noise with
pinned keys in `rust/nodes`.

What is worth protecting (Claude's answer to "Assets"):

- the archive: recordings, transcripts, documents, email, pictures, video, and what is derived from them (catalogue,
  graph, embeddings, faces, voiceprints, datasets, trained adapters) [docs/threat-model.md; PRIVACY.md];
- secrets: AI provider keys, Telegram and Hugging Face tokens, IMAP passwords, cloud training keys, backup
  passphrases, the mesh CA key, the API token (`web.token`), OAuth access and refresh tokens, webhook secrets
  [docs/threat-model.md; rust/app/src/guard.rs:110; rust/mcp/src/oauth.rs:15];
- the user's computer: models, workflows, plugins and programs Fusion runs should get no more of it than they need
  [docs/threat-model.md];
- the duty not to send data out unless a feature the user turned on sends it [PRIVACY.md; docs/network.md].

## out-of-scope

What follows reports the repository's own statements and exempts nothing from the audit.

- Someone with the user's unlocked computer: "they are you, as far as the OS is concerned" [docs/threat-model.md].
- What Fusion stores is not encrypted until the owner turns it on, and some files never are; those rely on disk encryption
  [docs/user/encryption.md; ADR-150].
- The macOS app is ad-hoc signed and not notarised [docs/threat-model.md].
- Dependency advisories that wait for upstream, listed with reasons in `docs/security/scan.md`.
- A model can still be steered by hostile text to give a wrong answer; answers cite sources
  [docs/threat-model.md].
- Lawful use of recording and biometric features is the user's duty [PRIVACY.md].
- `pytts/` is the original Python app, kept as a reference for parity tests only and never shipped or called by
  Fusion [CLAUDE.md].
- Keys and tokens in tests are invented and grant nothing [SECURITY.md].

## production

- `rust/`: the Rust crates that make up the `fusion` binary, plus `rust/tools` (parity and e2e scripts) and
  `rust/research` (plans).
- `web/`: the React web app, embedded in the binary.
- `desktop/`: the Tauri 2 desktop shell and its own React UI.
- `pytts/`: the original Python app, reference for parity only.
- `bin/`: the `pytts` launcher link.
- `scripts/`: release, DMG, scan, formatting and export scripts.
- `tests/`: Python test helpers for the reference app (fake LLM, demo catalogue, media).
- `site/`: the project's public website (static HTML, with Google Tag Manager), not part of the app.
- `brand/`: logo and brand build files.
- `docs/`: user and developer documentation.
- `changes.d/`: changelog fragments.

## facts

- Languages: Rust (server, CLI, engine), TypeScript and React (web app, desktop UI), Python (reference app and
  tests only) [CLAUDE.md].
- Listening default: `127.0.0.1:8765`; `web_host` changes the address [docs/network.md;
  rust/config/src/settings.rs:979].
- `Guard::new` marks the server local when the listen host is one of `127.0.0.1`, `localhost`, `::1`, `[::1]`;
  only then is the `Host` header checked against those names [rust/app/src/guard.rs:13, 107-111, 126-136].
  When `web_host` is not one of them, no Host check is made.
- Any method other than GET and HEAD needs `X-Fusion: 1` (or the legacy `X-Pytts: 1`)
  [rust/app/src/guard.rs:16-20, 137-142]. OPTIONS therefore needs it too, except where the path rules below
  return first.
- Requests that skip the token check: `POST /hooks/<id>` with one path segment, which skips the Host, header and
  token checks and relies on the hook's own secret [rust/app/src/guard.rs:22-26, 121-125]; GET, HEAD and OPTIONS
  under `/iiif/` and `/public/` (the podcast address there has a key of its own), after the Host and header checks [rust/app/src/guard.rs:143-148; routes at
  rust/app/src/units/mod.rs:2075, 2080]; and `/api/login` [rust/app/src/guard.rs:146].
- The token is read from `web.token` in Fusion's home folder on each request and compared in constant time with
  the Bearer header or the sign-in cookie [rust/app/src/guard.rs:72-104, 150-157]. An empty or missing token file
  refuses every request that needs one.
- MCP OAuth: protected-resource metadata (RFC 9728), authorization-server metadata (RFC 8414), client metadata
  documents or dynamic registration (RFC 7591), an authorize page that waits for the owner to press Allow in
  Fusion, access tokens of 1 hour and refresh tokens of 30 days, and revocation (RFC 7009)
  [rust/mcp/src/oauth.rs:1-17]. Scopes: `fusion.read`, and `fusion.datasets` for the six tools that make datasets, whose
  rows wait for the owner's review; four more tools (`OWNER_TOOLS` in rust/mcp/src/tools.rs) answer only to the MCP token.
- These paths also skip the web token: `/phone/v1/` (the device's token), `POST /api/states` and its task calls (the task's
  token), the functions' invoke address (invoke keys, private addresses only) [rust/app/src/guard.rs, `check_at`].
- Secrets other than the API token are kept in the OS keychain [PRIVACY.md].
- Downloads (models, ffmpeg, tools) are pinned and checked by SHA-256 before use; container images are pinned by
  digest [docs/threat-model.md; docs/network.md].
- Plugins: WebAssembly in wasmtime with WASI, limited to their work folder and own folder, and to hosts declared in
  `permissions.network` [docs/threat-model.md]. Their programs run in the system's sandbox on Linux and macOS
  (`rust/plugins/src/confine.rs`), without one on Windows [ADR-162].
- Backups: restic's format (AES-256-CTR with Poly1305-AES), key opened by a recovery key or a passphrase [ADR-164].
- Encryption, when turned on: databases in SQLCipher's format (`rust/db`), files in rclone's crypt format (`rust/crypt`), one
  key in the OS secret store and `databases-locked.json` [ADR-150].
- No crash reporting or update check in the app; anonymous usage statistics are opt-in, off by default, a fixed
  set of fields to GA4 [PRIVACY.md; docs/network.md; docs/usage-stats.md; rust/app/src/usage.rs].
- Not read: some files whose names mark secrets; the routes in `rust/app/src/units/mod.rs` one by one; the
  Telegram, mesh, node-link, plugin-host and sandbox code beyond the documents' descriptions of them.
