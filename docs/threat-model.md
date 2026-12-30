# Threat model

**We assumed the web, your network, the files Fusion reads and the plugins you add are hostile. Here is what they
still cannot do.**

## In one screen

**What it protects.** Fusion holds some of the most sensitive data a person has: recordings of conversations, email,
documents, faces, voiceprints, and the keys to their AI and cloud accounts. It protects three things:

1. **The archive**: recordings, transcripts, documents, email, pictures and video, and everything derived from them
   (catalogue, graph, embeddings, faces, voiceprints, datasets, trained adapters).
2. **Secrets**: AI provider keys, Telegram and Hugging Face tokens, email passwords and sign-ins, cloud training keys, the
   backup key that also opens locked databases, the sync passphrase, the mesh CA key, the API token.
3. **The computer itself**: Fusion runs models, workflows, plugins and programs; none of them should get more of
   the machine than they need.

**Against what.**

- **The browser and the network.** A web page tries to call Fusion's port, or a laptop on the same Wi-Fi reaches it.
- **Hostile content.** A PDF, email, picture or web page is crafted to exploit a parser or to inject instructions
  into an AI model (prompt injection).
- **An AI that acts.** Chats and the assistant can do things in Fusion for you; a wrong or steered model tries something
  you didn't want.
- **Code you add.** A plugin, workflow, function or Python node wants to read your files or send data out.
- **Remote doors you open.** The MCP tunnel, webhooks, the Telegram bot, a paired phone, a podcast address, functions'
  invoke address, your other machines, rented machines and devices.
- **A lost or stolen computer, phone or cloud folder.** Someone reads what is stored on it.
- **Services and supply chain.** A cloud service sees what you send it; a dependency, model file or download is
  compromised.

**How.**

- **Browser and network:** Fusion listens on `127.0.0.1`, every request needs the token, the `Host` must name this
  machine, and changes need the `X-Fusion` header.
- **Content:** parsers in Rust inside the binary, ffmpeg as a separate program, programs and shells in microVMs.
- **An AI that acts:** three modes you pick (*Ask for everything*, *Autopilot*, *Allow everything*); a question before what
  the mode doesn't allow; and a fixed list no mode opens: keys, sign-in, budgets, approvals, letting code run, the
  clipboard history (an AI can only pause and resume it), cameras and screens, encryption, sync, phones and the mode itself.
- **Code you add:** WebAssembly in wasmtime with only its own folders and declared hosts; Python only once you
  approve its hash; outside programs only once you allow them, in the system's sandbox on Linux and macOS.
- **Remote doors:** the MCP server sits behind the tunnel (OAuth 2.1 or its token). An app that signs in reads the archive;
  it makes datasets only if you allow that too, and what it writes waits for your review. The whole app opens only when
  you say so, behind a sign-in. Webhooks carry their own token; a phone's calls are locked end to end; the bot answers
  one linked owner; nodes and mesh devices need keys or certificates you made.
- **Stored data:** the databases, the files Fusion makes from yours, the default store and a vault can be locked with one
  key, the vault with a passphrase of its own too; backups and snapshots are locked from the start.
- **Services and supply chain:** everything off until you add it, spend budgets on paid models, downloads pinned by
  SHA-256, and a weekly scan of secrets, advisories and licences.

**Who is trusted.** You, as the user the operating system runs Fusion for, and whoever holds the API token
(`web.token` in Fusion's home folder). Beyond that, only what you added: nodes by their Noise keys, mesh devices by
certificates Fusion signed and has not revoked, phones you paired, MCP clients you pressed Allow for, plugins within the
permissions you approved, and the cloud services you set up. A web page, a file's content and a model's output are never trusted.

**Where the detail is.** The [security summary](security/index.md) lists the top 15 threats with the control, the
file and the test for each. The sections below are the full model. This page covers 0.6.0 (public alpha) and is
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
    RENT["Rented machines"]
  end
  PAGE -- "no token" --> GUARD
  BROWSER -- "token, X-Fusion" --> GUARD
  GUARD --> API
  EDGE -- "OAuth or MCP token" --> MCPS
  EDGE -- "phone's locked calls" --> API
  MCPS -- "reads, dataset drafts" --> API
  AUTHOR -- "files, email, pages" --> API
  API -- "prompts you allowed" --> CLOUD
  API --> WASM
  API -- "chosen folders" --> VM
  API -- "one step or sandbox" --> RENT
  API --> PROG
  API --> HOME
  API --> KEYS
  NODE -- "Noise, pinned keys" --> API
  DEV -- "Nebula certificate" --> GUARD
```

*Every arrow into the `fusion` process meets a check: the guard, the MCP gate, Noise keys or mesh certificates; code
Fusion didn't write runs in WebAssembly, a microVM or the system's own sandbox. On Windows, plugin programs you allowed
run without one.*

Full detail: [trust boundaries](security/trust-boundaries.md). Start with [what Fusion provides](security/threat-model/provided-properties.md)
and [what it does not](security/threat-model/not-provided.md).

## Defences at a glance

| Threat | Defence | Checked by |
|---|---|---|
| Browser pages calling the API | Listens on 127.0.0.1; every request needs the token (Bearer or the sign-in cookie); `Host` must name this machine (no DNS rebinding); changes need the `X-Fusion` header, which a cross-site form can't send | Request-guard unit tests (`rust/app/src/guard.rs`); parity with the original app's guard |
| Network neighbours | Local-only by default; opening it (`web_host`) still needs the token; remote access goes through the Nebula mesh or the tunnel, which exposes the MCP tools behind OAuth 2.1, webhooks and a paired phone's calls, each with its own token, and the app only behind the owner's sign-in (ADR-140) | Mesh tested against real Nebula 1.10; MCP OAuth tested with the official MCP SDK client |
| Hostile files | Rust parsers, ffmpeg as a separate program, limits on what an archive unpacks to, microVMs for programs | Unit and e2e tests; **not verified:** no fuzzing campaign over document and image parsers yet |
| Orders to the AI hidden in what it reads (prompt injection, ADR-214) | What a tool reads stands between markers with a code the text can't know, chat models' control words in it broken up, and the instructions say to follow none of it; text that reads like orders to an AI is told to you, and from then on every change asks first, even what *Autopilot* or an earlier yes allowed; a web address that neither you nor anything found gave isn't opened, and an action carrying one asks | `rust/ask/src/outside.rs`, `what_is_read_gives_no_orders` in `rust/ask/tests/ask_e2e.rs`. **Remaining risk:** a model can still be misled into a wrong answer; orders in unusual words or other languages aren't recognised (markers still apply); in *Allow everything* nothing asks |
| An AI that acts in Chats or the assistant (ADR-129, ADR-154) | Both start in *Autopilot*; reads, changes, deletes and paid steps told apart; what the mode doesn't allow waits for your yes; keys, sign-in, budgets, approvals, code, clipboard, cameras and encryption out of reach in every mode; steps logged, many with Undo | `rust/actions/src/tests.rs` (`what_no_agent_may_call`, `what_each_mode_lets_run`), `rust/tools/actions_e2e.py`. **Remaining risk:** in *Allow everything* a steered model can delete or spend, up to your budgets |
| Apps over MCP that write (ADR-127) | A second scope, `fusion.datasets`, asked for and allowed apart; every row waits for your review; tagging, naming people and starting transcription only with Fusion's own token | `rust/tools/mcp_e2e.py`, `rust/mcp/tests` |
| Using the Mac's apps (ADR-218) | Off until the owner turns it on at the Mac; fixed rules, not the model, decide what's asked first (sending, paying, deleting, permissions) and what never happens (password and code fields, macOS's permission windows, Fusion itself); what's on the screen is given as text that can't give orders; one Stop, and Esc; no answer is a no; apps over MCP need a second switch, Fusion's own token, and a yes to each task before it begins | `rust/pilot/src/tests.rs`, `rust/tools/pilot_e2e.py`. **Remaining risk:** the rules go by a button's name, so one that says something harmless and does something else gets through; **not verified:** a real Mac |
| Apps over MCP that do things (ADR-223) | A third scope, `fusion.actions`, given by you per app and taken back at once; named actions only, never a raw route; deleting, sending, sharing, paying, settings and workflows wait for your yes in every mode; at most 10 steps at once; steps logged under the app's name; hidden numbers taken out | `rust/actions/src/apps.rs`, `rust/app/src/assistant/apps.rs`, `rust/mcp/tests/oauth_http.rs`, `rust/tools/mcp_e2e.py`. an app that read orders to an AI asks before every change for an hour (ADR-214). **Remaining risk:** an app steered by something it read elsewhere can make changes that can be undone, unless the mode is *Ask for everything* |
| Plugins and code | WebAssembly sandbox, approved Python, allowed programs only, in the system's sandbox on Linux and macOS; a plugin's screen in a frame that loads nothing | Plugin host tests; `rust/tools/plugin_screens_e2e.py`; **not verified on real hardware:** VM isolation of Label Studio and the agent's shell on the Mac |
| Secrets, cloud, downloads, dependencies | OS secret store, budgets, SHA-256 pins, scans | Vault, spend-guard and pin tests; the [scan report](security/scan.md) |
| Your other machines (ADR-100, ADR-101, ADR-102) | Noise with pinned keys; private routes only; Fusion as the mesh's CA with revocation | Route, wire and mesh unit tests; **not verified:** two physical machines |
| Adding a phone by one QR (ADR-080, amended) | One-time 128-bit link, 10 minutes, key made at download and not kept, listener closes after use; on an untrusted network keep the key on the phone | `rust/mesh/src/phone.rs` tests; **not verified:** a real phone |
| A paired iPhone or iPad (ADR-139) | Its own token, kept as a hash and ended by Unpair; calls and answers locked end to end, so the tunnel can't read them (ADR-170), and locked a second time with ML-KEM against a future quantum computer (ADR-227); a fixed list of calls, with a switch for each device for reading the library and for changing it; never settings, sign-in, workflows or plugins; clipboard history off for each device until turned on; the keyboard's pencil sends the text near the cursor only when it's tapped, to a model without tools that sees nothing of the library (ADR-174); the app listens for its keyboard only within a minute of a tap on the keyboard's microphone, never because of a link (ADR-175); no AI may see or change pairings | `rust/app/src/phones.rs` and `rust/phone` tests; **not verified:** a real device |
| The browser extension (ADR-208) | A key made in the browser, kept in Fusion as a hash, let in only after you compare a code and press Allow; it may add things and read the names of people, tags and collections, nothing else; calls only from this computer, and no web page can make them (`Host` and `X-Fusion` are checked); pages come in as text without scripts or forms | `rust/tools/browser_e2e.py`; **not verified:** Firefox |
| Apps that ask the library (ADR-211) | A key for each app, shown once and kept as a hash; it opens asking and the list of models, nothing else, and Ask runs without changes, actions or folders; only at this computer's own name or in the mesh, never through the tunnel. Whoever holds a key can ask about the whole library, and the app sees the answers | `rust/tools/elsewhere_e2e.py`; **not verified:** each outside app |
| The sync folder (ADR-143) | Sealed before it's written (Argon2id, XChaCha20-Poly1305), each part bound to its device and place, so a changed or swapped file is refused; every part off until turned on; no AI may see or change sync; a passphrase of at least 12 characters, kept with the other secrets | `rust/sync` tests and `rust/tools/sync_e2e.py`; **not verified:** iCloud Drive itself. Whoever has the passphrase and the folder can write clips and words as one of your devices; an old copy of the whole folder put back isn't noticed |
| A stolen disk, computer or cloud folder (ADR-150) | Databases, the files Fusion makes and the vault locked with a key in the OS secret store and a recovery key you keep; the default store locked name and contents; the key kept in memory of its own, out of swap and crash files, and wiped after use; a passphrase of at least 12 characters, made slow to guess (scrypt, 128 MB a try) | `rust/tools/encryption_e2e.py` (over 50 checks, also on a Mac with invented data); **not verified:** the key in the Mac's real Keychain, a large archive. Off until you turn it on |
| Someone at your unlocked computer, or an AI that may read the archive (ADR-226) | The vault's own passphrase, off until you set one: a random key the computer doesn't keep, under Argon2id (256 MB a try) and the recovery key; what Fusion found in the files leaves the databases while it's locked; it locks itself after 10 minutes, after sleep and on closing | `rust/tools/encryption_e2e.py`, `rust/stores/src/vault_lock.rs`; **stays outside:** what you made from a file before, older backups, sizes and dates, traces in the search index under the home's key |
| Work on other machines while this one is away (ADR-156, ADR-169) | Only whole tasks handed over; locked on the node with a key only it has; a replaced computer is refused for good | `rust/nodes/src/turn.rs` tests, `rust/tools/offline_e2e.py`; **not verified:** real machines apart |
| Rented machines (ADR-109) | Each needs your grant and a budget; its key is made for it alone and revoked when it stops; it may say hello, join the mesh and run sandboxes, and never gets the archive | `rust/nodes/src/rented.rs` tests; **not verified:** a real account |
| Backups | restic's format (AES-256-CTR with Poly1305-AES, a checksum on every piece), key opened by the recovery key or a passphrase | restic itself checks and restores them, and an empty computer gets everything back (`rust/tools/backup_e2e.py`, invented data); **not verified:** a real archive on a new machine |

Every row in full, with its limits and the code that enforces it: [what Fusion provides](security/threat-model/provided-properties.md).

## Known gaps (alpha)

- Nothing is locked until you [turn it on](user/encryption.md). Even then, your own recordings, photos and documents, the transcript
  files beside them, exports, articles of sites you follow, settings and the logs being written aren't: they rely on disk encryption.
- What Fusion puts in the default store (copies of your files and offloaded files) is encrypted only when you lock
  that store (Settings › Storage › **Lock what goes there**). On a plain remote, the service that keeps it can read it. Snapshots of
  the catalogue are locked once backups are set up (Settings › **Backups**); ones sent before that stay readable until you
  delete them (`fusion store forget-readable`).
- The macOS app is ad-hoc signed and not notarised (no Apple Developer account yet), so Gatekeeper can't vouch
  for it; check the published SHA-256.
- Some dependencies carry advisories that can't be fixed until upstream moves (listed in the scan report, with why
  they don't reach Fusion's own use).
- The Windows installer isn't signed either, so Windows asks before it runs one you downloaded in a browser. Windows has no
  sandbox for plugin programs, and no microVM tools.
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
