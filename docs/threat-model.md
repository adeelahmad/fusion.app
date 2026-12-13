# Threat model

Fusion holds some of the most sensitive data a person has: recordings of conversations, email, documents, faces,
voiceprints, and the keys to their AI and cloud accounts. This is what we protect, from whom, how, and what is not
yet verified. It covers 0.1.0 (public alpha) and is updated when new attack surface lands.

## What we protect

1. **The archive**: recordings, transcripts, documents, email, pictures and video, and everything derived from them
   (catalogue, graph, embeddings, faces, voiceprints, datasets, trained adapters).
2. **Secrets**: AI provider keys, Telegram and Hugging Face tokens, IMAP passwords, cloud training keys, backup
   passphrases, the mesh CA key, the API token.
3. **The computer itself**: Fusion runs models, workflows, plugins and programs; none of them should get more of
   the machine than they need.

## Who we defend against

| Adversary | Example |
|---|---|
| A web page in your browser | A site that tries to call `http://127.0.0.1:8765` (CSRF, DNS rebinding) |
| Someone on your network | A laptop on the same Wi-Fi reaching Fusion's port |
| Hostile content | A PDF, email, picture or web page Fusion reads, crafted to exploit a parser or to inject instructions into an AI model (prompt injection) |
| A plugin or workflow you install | A plugin that wants to read your files or send data out |
| A cloud service you chose | An AI provider or tunnel provider seeing what you send it |
| Supply chain | A compromised dependency, model file or downloaded tool |
| Someone with your unlocked computer | Out of scope: they are you, as far as the OS is concerned. Use disk encryption and a screen lock. |

## Defences, and how each is checked

| Threat | Defence | Checked by |
|---|---|---|
| Browser pages calling the API | Listens on 127.0.0.1; every request needs the token (Bearer or the sign-in cookie); `Host` must name this machine (no DNS rebinding); changes need the `X-Fusion` header, which a cross-site form can't send | Request-guard unit tests (`rust/app/src/guard.rs`); parity with the original app's guard |
| Network neighbours | Local-only by default; opening it (`web_host`) still needs the token; remote access goes through the Nebula mesh (certificates Fusion signs, revocable) or the tunnel, which exposes only the read-only MCP tools behind OAuth 2.1 | Mesh tested against real Nebula 1.10; MCP OAuth tested with the official MCP SDK client |
| Hostile files | Parsers in memory-safe Rust where possible; ffmpeg runs as a separate program; sandbox tools run in a microVM | Fuzz targets for the desktop core; e2e tests with generated files. **Not verified:** no fuzzing campaign over the document and image parsers yet |
| Prompt injection from content | Ask and MCP tools over the archive are read-only; consequential actions in workflows wait for an approval node; the AI agent's shell runs inside the sandbox VM | Agent and approval tests. **Gap:** a model can still be steered to give a wrong answer from hostile text; answers cite sources so you can check them |
| Plugins | WebAssembly plugins run in wasmtime with WASI: they see their work folder and their own folder only, and may call only the hosts declared in `permissions.network`, shown to you before first use; outside programs run only once you allow them; heavier tools run in a microVM with its own disk | Plugin host tests. **Not verified on real hardware:** VM isolation of Label Studio and the agent's shell on the Mac |
| Secrets in files or logs | Secrets live in the OS keychain; logs and tests never carry real tokens; `.gitignore` excludes common credential files | gitleaks over the whole git history (see the [scan report](security/scan.md)) |
| Cloud services | Off until you add them; every model call goes through the spend log and budgets; the AI sees only the passages a task needs | Spend-guard tests |
| Downloads (models, ffmpeg, tools) | Pinned versions, checked by SHA-256 (and size) before use; container images pinned by digest | Pin tests; first-use download e2e |
| Dependencies | `cargo audit` on every `Cargo.lock`, `npm audit`, licence check, Dependabot | [scan report](security/scan.md) |
| A node answering DBpedia questions for another | Only nodes you trusted can ask (Noise, pinned keys); the node answers from addresses on its own network only (loopback, private ranges, `.local`) and refuses a public one, so a misconfigured node can't leak your names to DBpedia; its Spotlight runs in a microVM published on 127.0.0.1, with no network after the model download | `fusion_reads::dbpedia` unit tests (`is_local`, refusal); `rust/tools/dbpedia_node_e2e.py` (two linked Fusions, a stand-in Spotlight). **Not verified:** the real Spotlight VM on an x86-64 node |
| Backups | AES-256-GCM, content-addressed chunks, key locked by passphrase (scrypt) and recovery key | Byte-for-byte parity with the original app's format. **Not verified:** a full restore of a real archive on a new machine |

## Known gaps (alpha)

- The catalogue is not encrypted at rest by Fusion; it relies on disk encryption.
- The macOS app is ad-hoc signed and not notarised (no Apple Developer account yet), so Gatekeeper can't vouch
  for it; check the published SHA-256.
- Some dependencies carry advisories that can't be fixed until upstream moves (listed in the scan report, with why
  they don't reach Fusion's own use).
- No external security audit yet.

## Where new surface goes

A change that opens a port, adds a network call, parses a new format, runs outside code or stores a new kind of
secret adds a row here and to [network.md](network.md) in the same pull request.
