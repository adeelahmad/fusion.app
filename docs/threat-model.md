# Threat model

**We assumed the web, your network, the files Fusion reads and the plugins you add are hostile. Here is what they
still cannot do.**

## In one screen

**What it protects.** Fusion holds some of the most sensitive data a person has: recordings of conversations, email,
documents, faces, voiceprints, and the keys to their AI and cloud accounts. It protects three things:

1. **The archive**: recordings, transcripts, documents, email, pictures and video, and everything derived from them
   (catalogue, graph, embeddings, faces, voiceprints, datasets, trained adapters).
2. **Secrets**: AI provider keys, Telegram and Hugging Face tokens, IMAP passwords, cloud training keys, backup
   passphrases, the mesh CA key, the API token.
3. **The computer itself**: Fusion runs models, workflows, plugins and programs; none of them should get more of
   the machine than they need.

**Against what.**

- **The browser and the network.** A web page tries to call Fusion's port, or a laptop on the same Wi-Fi reaches it.
- **Hostile content.** A PDF, email, picture or web page is crafted to exploit a parser or to inject instructions
  into an AI model (prompt injection).
- **Code you add.** A plugin, workflow or Python node wants to read your files or send data out.
- **Remote doors you open.** The MCP tunnel, webhooks, the Telegram bot, your other machines and devices.
- **Services and supply chain.** A cloud service sees what you send it; a dependency, model file or download is
  compromised.

**How.**

- **Browser and network:** Fusion listens on `127.0.0.1`, every request needs the token, the `Host` must name this
  machine, and changes need the `X-Fusion` header.
- **Content:** parsers in Rust inside the binary, ffmpeg as a separate program, programs and shells in microVMs, and
  AI tools over the archive that only read.
- **Code you add:** WebAssembly in wasmtime with only its own folders and declared hosts; Python only once you
  approve its hash; outside programs only once you allow them.
- **Remote doors:** the read-only MCP server sits behind the tunnel (with OAuth 2.1 or its token), and the app only when you open it,
  behind a sign-in; webhooks carry
  their own token; the bot answers one linked owner; nodes and mesh devices need keys or certificates you made.
- **Services and supply chain:** everything off until you add it, spend budgets on paid models, downloads pinned by
  SHA-256, and a weekly scan of secrets, advisories and licences.

**Who is trusted.** You, as the user the operating system runs Fusion for, and whoever holds the API token
(`web.token` in Fusion's home folder). Beyond that, only what you added: nodes by their Noise keys, mesh devices by
certificates Fusion signed and has not revoked, MCP clients you pressed Allow for, plugins within the permissions
you approved, and the cloud services you set up. A web page, a file's content and a model's output are never trusted.

**Where the detail is.** The [security summary](security/index.md) lists the top 15 threats with the control, the
file and the test for each. The sections below are the full model. This page covers 0.1.0 (public alpha) and is
updated when new attack surface lands.

## The model

**What:** What Fusion promises about security, what it does not, and how to sort a security report against it.

**Where:** This page and its sections under `docs/security/threat-model/`, the [trust boundaries](security/trust-boundaries.md),
the [sandbox](security/sandbox.md) and [secrets](security/secrets-and-keys.md) pages, and [network.md](network.md) for every
outgoing connection.

**Why:** A report is a bug if it breaks a property listed in [what Fusion provides](security/threat-model/provided-properties.md).
Listing them, and what is [not provided](security/threat-model/not-provided.md), lets a report be sorted quickly.

**How:** Look at the picture below, find the entry point a report lands in, then check the property it breaks.

## Trust boundaries

```mermaid
flowchart TB
  subgraph NET["Internet: untrusted"]
    PAGE["Web pages"]
    AUTHOR["Content authors"]
    CLOUD["AI, Telegram, rclone remotes"]
    EDGE["Cloudflare tunnel"]
  end
  subgraph PC["Your computer: one user"]
    BROWSER["Browser or desktop window"]
    subgraph CORE["fusion process"]
      GUARD["Request guard"]
      API["API, engine, Ask"]
      MCPS["MCP server and OAuth"]
      WASM["WebAssembly plugins and Python"]
    end
    HOME[("Home folder and catalogue")]
    KEYS[("OS secret store")]
    VM["microVM sandboxes"]
    PROG["Allowed plugin programs"]
  end
  subgraph YOURS["Your other machines"]
    NODE["Linked Fusion nodes"]
    DEV["Phones and laptops"]
  end
  PAGE -- "no token" --> GUARD
  BROWSER -- "token, X-Fusion" --> GUARD
  GUARD --> API
  EDGE -- "OAuth or MCP token" --> MCPS
  MCPS -- "read-only tools" --> API
  AUTHOR -- "files, email, pages" --> API
  API -- "prompts you allowed" --> CLOUD
  API --> WASM
  API -- "chosen folders" --> VM
  API --> PROG
  API --> HOME
  API --> KEYS
  NODE -- "Noise, pinned keys" --> API
  DEV -- "Nebula certificate" --> GUARD
```

*Every arrow into the `fusion` process meets a check: the guard, the MCP gate, Noise keys or mesh certificates; code
Fusion didn't write runs in WebAssembly or a microVM, except plugin programs you allowed.*

Full detail: [trust boundaries](security/trust-boundaries.md). Start with [what Fusion provides](security/threat-model/provided-properties.md)
and [what it does not](security/threat-model/not-provided.md).

## Defences at a glance

| Threat | Defence | Checked by |
|---|---|---|
| Browser pages calling the API | Listens on 127.0.0.1; every request needs the token (Bearer or the sign-in cookie); `Host` must name this machine (no DNS rebinding); changes need the `X-Fusion` header, which a cross-site form can't send | Request-guard unit tests (`rust/app/src/guard.rs`); parity with the original app's guard |
| Network neighbours | Local-only by default; opening it (`web_host`) still needs the token; remote access goes through the Nebula mesh or the tunnel, which exposes the read-only MCP tools behind OAuth 2.1, webhooks and a paired phone's calls, each with its own token, and the app only behind the owner's sign-in (ADR-140) | Mesh tested against real Nebula 1.10; MCP OAuth tested with the official MCP SDK client |
| Hostile files and prompt injection | Rust parsers, ffmpeg as a separate program, microVMs for programs, read-only AI tools, approval nodes | Unit and e2e tests; **not verified:** no fuzzing campaign over document and image parsers yet |
| Plugins and code | WebAssembly sandbox, approved Python, allowed programs only | Plugin host tests; **not verified on real hardware:** VM isolation of Label Studio and the agent's shell on the Mac |
| Secrets, cloud, downloads, dependencies | OS secret store, budgets, SHA-256 pins, scans | Vault, spend-guard and pin tests; the [scan report](security/scan.md) |
| Your other machines (ADR-100, ADR-101, ADR-102) | Noise with pinned keys; private routes only; Fusion as the mesh's CA with revocation | Route, wire and mesh unit tests; **not verified:** two physical machines |
| Adding a phone by one QR (ADR-080, amended) | One-time 128-bit link, 10 minutes, key made at download and not kept, listener closes after use; on an untrusted network keep the key on the phone | `rust/mesh/src/phone.rs` tests; **not verified:** a real phone |
| A paired iPhone or iPad (ADR-139) | Its own token, kept as a hash and ended by Unpair; calls and answers locked end to end, so the tunnel can't read them (ADR-170); 8 fixed calls, none that change recordings; clipboard history off for each device until turned on; no AI may see or change pairings | `rust/app/src/phones.rs` and `rust/phone` tests; **not verified:** a real device |
| The sync folder (ADR-143) | Sealed before it's written (Argon2id, XChaCha20-Poly1305), each part bound to its device and place, so a changed or swapped file is refused; every part off until turned on; no AI may see or change sync; a passphrase of at least 12 characters, kept with the other secrets | `rust/sync` tests and `rust/tools/sync_e2e.py`; **not verified:** iCloud Drive itself. Whoever has the passphrase and the folder can write clips and words as one of your devices; an old copy of the whole folder put back isn't noticed |
| Backups | restic's format (AES-256-CTR with Poly1305-AES, a checksum on every piece), key opened by the recovery key or a passphrase | restic itself checks and restores them, and an empty computer gets everything back (`rust/tools/backup_e2e.py`, invented data); **not verified:** a real archive on a new machine |

Every row in full, with its limits and the code that enforces it: [what Fusion provides](security/threat-model/provided-properties.md).

## Known gaps (alpha)

- The databases are encrypted at rest only once you lock them (System › **Backups**, [how](user/encryption.md)). Files Fusion
  makes, such as transcripts and thumbnails, are not: they rely on disk encryption.
- What Fusion puts in the default store (copies of your files and offloaded files) is encrypted only when that store is a
  secure store (Storage › **New secure store**). On a plain remote, the service that keeps it can read it. Snapshots of
  the catalogue are locked once you set a passphrase (System › **Backups**); ones sent before that stay readable until you
  delete them (`fusion store forget-readable`).
- The macOS app is ad-hoc signed and not notarised (no Apple Developer account yet), so Gatekeeper can't vouch
  for it; check the published SHA-256.
- Some dependencies carry advisories that can't be fixed until upstream moves (listed in the scan report, with why
  they don't reach Fusion's own use).
- No external security audit yet.

More, with what would close each: [not provided](security/threat-model/not-provided.md).

<details markdown="1">
<summary>All sections, one line each (1 minute)</summary>

| Section | In one line |
|---|---|
| [1. Scope](security/threat-model/scope.md) | The build modelled, its parts, its settings, and what is out of scope |
| [2. Trust boundaries](security/trust-boundaries.md) | Where trust changes, with diagrams for each boundary |
| [3. Entry points](security/threat-model/entry-points.md) | Every way input reaches Fusion, and the check at each |
| [4. Adversaries](security/threat-model/adversaries.md) | Who is in scope, what they hold, what they want |
| [5. What Fusion provides](security/threat-model/provided-properties.md) | The security properties Fusion claims, and how each is checked |
| [6. What Fusion does not provide](security/threat-model/not-provided.md) | Limits, known gaps and what is not verified |
| [7. Misuse](security/threat-model/misuse.md) | Ways to use Fusion that quietly remove a protection |
| [8. Change conditions](security/threat-model/change-conditions.md) | What would make this model out of date |
| [9. Open questions](security/threat-model/open-questions.md) | Questions for the owner |
| [Sandbox](security/sandbox.md) | How programs, plugins and Python run, and what they can reach |
| [Secrets](security/secrets-and-keys.md) | Every secret, where it is kept, who can read it, how to rotate it |

</details>

<details markdown="1">
<summary>Sorting a security report (1 minute)</summary>

1. Find where the input enters in [entry points](security/threat-model/entry-points.md).
2. Check the attacker's position against [adversaries](security/threat-model/adversaries.md). An attacker who already
   runs code as you, or has your unlocked computer, is out of scope.
3. Check the setting it needs against [scope](security/threat-model/scope.md): `web_host` other than a localhost
   name, a plugin's programs allowed, the mesh or tunnel turned on.
4. Find the property it breaks in [what Fusion provides](security/threat-model/provided-properties.md). If it breaks
   one, it is a bug: report it privately as [SECURITY.md](../SECURITY.md) says.
5. If it matches [not provided](security/threat-model/not-provided.md) or [misuse](security/threat-model/misuse.md),
   it is a known limit; a hardening idea is still welcome.
6. If it fits nowhere, the model has a gap: follow [change conditions](security/threat-model/change-conditions.md).

</details>

## Where new surface goes

A change that opens a port, adds a network call, parses a new format, runs outside code or stores a new kind of
secret adds a row to [entry points](security/threat-model/entry-points.md) and [what Fusion provides](security/threat-model/provided-properties.md),
and to [network.md](network.md), in the same pull request.
Keep [.claude-security/threat-model.md](../.claude-security/threat-model.md), the summary that security
scans read, in step with it.

## See also

- [Security summary](security/index.md)
- [Network activity](network.md), [Privacy](../PRIVACY.md), [Security scan](security/scan.md)
- [Reporting a problem](../SECURITY.md)
