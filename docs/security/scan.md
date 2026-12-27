# Security scan

The latest scan before a release. Re-run it with `scripts/scan.sh` (secrets, advisories, licences); CI runs the same
on the public repository every week and on every pull request.

**Scanned:** 13 December 2026, the private development repository's whole history (315 commits) and the public
repository's history (3 commits).

## Secrets: none

[gitleaks](https://github.com/gitleaks/gitleaks) 8 with its default rules over every commit. It flagged four kinds of
text, all checked by hand and none a credential; they are allow-listed in `.gitleaks.toml`:

- a throwaway P-256 private key generated for the desktop proxy's TLS test (`desktop/desktop-core/tests/wrapper_proxy.rs`);
- the RFC 6455 sample `Sec-WebSocket-Key` in the same test;
- a placeholder content key in a parity test (`0123456789abcdefXYZ`);
- a list of key *names* in the maintainers' notes (not in the public copy).

Test files also hold an AWS documentation example key and a fake Telegram token; gitleaks' rules don't flag them, and
they grant nothing.

## Advisories

`cargo audit` (RustSec database of 13 Dec 2026) on all 46 `Cargo.lock` files, and `npm audit` on both web apps.

| Advisory | Package | Status |
|---|---|---|
| RUSTSEC-2026-0649, -0650, -0659 | serde_json 1.0.154 | **Fixed**: every lockfile moved to 1.0.157 |
| RUSTSEC-2026-0691, -0692, -0693 | wasmtime 51.0.1 (runs WebAssembly plugins) | **Fixed**: every lockfile moved to 51.0.2 |
| 13 advisories (DNSSEC validation, parser panics, O(n²) encoding) | hickory-proto / hickory-resolver 0.24.4 | Only through `cloudflare-quick-tunnel` 0.3.1, used by the optional MCP tunnel (off by default). Fusion doesn't use DNSSEC. Waits for the tunnel crate to move to hickory 0.26 |
| RUSTSEC-2026-0346, -0349 | rustls 0.21.12 | Same path (the tunnel). Waits for upstream |
| RUSTSEC-2026-0098, -0099, -0104, -0382 | rustls-webpki 0.101.7 | Same path (the tunnel). Waits for upstream |
| RUSTSEC-2023-0071 | rsa 0.9.10 | Timing of private-key operations. Only through `openidconnect` (opening Fusion from anywhere, off by default), which checks a provider's signatures with its public key; Fusion holds no RSA private key there. No fixed version yet |
| RUSTSEC-2025-0143 | capnp 0.20.6 | Same path (the tunnel's RPC). Unsound API Fusion doesn't call |
| RUSTSEC-2026-0620 | curve25519-dalek 4.1.3 | Through microsandbox → age; the bug is in the AVX-512 backend only. Waits for age to move to dalek 5 |
| RUSTSEC-2026-0574 to -0582 | heapless 0.8.0 | Only through flacenc 0.5.1 (the FLAC encoder), which uses `heapless::Vec` of numbers; the advisories are in Deque, IndexMap, Spsc, SortedLinkedList, the pool and panicking `Drop`, none of which it uses. Waits for flacenc to move to heapless 0.9.4 |
| RUSTSEC-2026-0724 (medium, 27 Dec 2026) | zbus 4.4 and 5.19 (D-Bus on Linux) | A malformed message from another program of yours could cut Fusion off from the Secret Service until it restarted; nothing leaked. **Fixed** where saved keys are read and written, in `fusion` and in the desktop app: zbus 6.9. Left in the desktop app on Linux: zbus 5.19 through tauri → tray-icon → ksni 0.3, the tray icon's own connection, where the same message stops the tray icon until the app restarts. Ignored for `desktop/Cargo.lock` only, since 27 Dec 2026, to look at again by 31 March 2027. Waits for tray-icon to move to ksni 0.4 |
| GHSA (high) | zod 3 via @blocksuite (web app's notes editor) | blocksuite needs zod 3's API; the fix is in blocksuite versions with a different API. Input reaching it is the user's own notes |
| warnings | a few unmaintained crates (such as `zvariant_derive`) | No advisory against their use; tracked |

Desktop UI (`desktop/ui-react`): no advisories.

## Licences

Fusion is MIT. Every Rust dependency of the binary, the desktop app and the plugin host is under a permissive
licence (MIT, Apache-2.0, BSD, ISC, Zlib, Unicode, CC0, BSL-1.0, 0BSD) or a weak, file-level copyleft that allows
this use, with no strong copyleft (GPL, AGPL, SSPL):

- **MPL-2.0** (used unmodified): `symphonia` (audio decoding), `cssparser`, `selectors`, `dtoa-short`, `option-ext`;
  in the web app, `@blocksuite/*` (the notes editor). MPL obliges sharing changes to those files only.
- **LGPL-2.1**: `media-soxr` / `media-soxr-sys` (libsoxr, audio resampling), statically linked. LGPL allows this
  because Fusion's complete source is public, so anyone can rebuild it with a changed libsoxr.
- **Run as separate programs, never linked:** ffmpeg (a GPL static build, downloaded on first use only when no
  ffmpeg is installed), rclone (MIT), OpenRefine (BSD) and Label Studio (Apache-2.0) in the sandbox.
- **Models** are downloaded on first use, each pinned with its licence (shown in `fusion doctor`). Note: the gaze
  model's weights are for personal, non-commercial use.
- **Data**: GeoNames places (CC BY 4.0), credited in the app.
- One web dependency (`@toeverything/theme`, part of the notes editor) declares no licence in its package; tracked.
