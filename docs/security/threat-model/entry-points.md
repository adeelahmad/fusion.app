# 3. Entry points

**Every way input reaches Fusion, who can send it, and the check it meets first.**

**What:** The listening ports, the remote doors, the content Fusion parses, and the code it runs.

**Where:** Section 3 of the [threat model](../../threat-model.md). The HTTP routes are in `rust/app/src/units/mod.rs`
and the routers built in `rust/app/src/main.rs`; the rest are named in each row.

**Why:** Sorting a report starts here: find the row the input enters at, then check who can reach it.

**How:** Ports first, then remote doors, then content, then code. Defaults are those of a new install.

```mermaid
flowchart LR
  subgraph PORTS["Listening"]
    P1["Web app 8765"]
    P2["API 8767 and api.sock"]
    P3["MCP 8769"]
    P4["Node link 8790"]
    P5["Mesh UDP 4242"]
  end
  subgraph PULLED["Fetched by Fusion"]
    F1["Watched folders"]
    F2["IMAP mail"]
    F3["Telegram updates"]
    F4["Web pages and search"]
  end
  subgraph CODE["Code it runs"]
    C1["Plugins and Python"]
    C2["Sandbox programs"]
  end
```

*Ports wait for others to connect; the second group is input Fusion fetches itself; the third is code from outside.*

## Listening ports

| Entry | Default | Who can reach it | First check | Code | Status |
|---|---|---|---|---|---|
| Web app (`fusion ui`) | `127.0.0.1:8765` | Programs and browsers on this computer; mesh devices through the tunnel | Host is a localhost name (or this machine's mesh address) while bound there; then forwards to the API | `rust/app/src/ui.rs` | ✅ |
| API | `127.0.0.1:8767`, and `api.sock` beside the catalogue (a named pipe on Windows) | The web app, local programs, the CLI, the Telegram bot and MCP tools (with `web.token`) | The guard: Host, `X-Fusion`, token | `rust/app/src/guard.rs` | ✅ |
| `POST /hooks/<id>` | On the API, and through the tunnel when it is on | Anyone who has the hook's address and token | The hook's own token (Bearer, `X-Fusion-Hook-Token`, or `X-Hub-Signature-256` HMAC); same 401 for an unknown hook and a wrong token | `rust/steps/src/hooks.rs` | ✅ |
| `GET /public/media/<id>`, `GET /iiif/<id>/manifest` | On the API | Anyone who can reach the API | No token; only recordings whose access is *public*, and only their open parts | `rust/reads/src/files_api.rs`, `rust/reads/src/iiif.rs` | ✅ |
| `GET /public/podcast/<key>/…` (ADR-167) | On the API, off until asked for | Anyone who can reach the API and has the address | The 256-bit key, compared in constant time; only recordings made as episodes; through the tunnel its sign-in comes first | `rust/app/src/made.rs` | ✅ |
| `POST /2015-03-31/functions/<name>/invocations` (ADR-128) | On the API, off with no invoke keys | Programs at loopback, private or mesh addresses | An invoke key (AWS Signature Version 4 or Bearer), which may name the functions it calls; anything that came through a tunnel or proxy is refused | `rust/functions/src/outside.rs` | ✅ |
| `POST /api/states` and `/api/states/task-*` (ADR-106) | On the API | Programs that can reach the API | The task token a waiting state machine gave out; it can only answer that task | `rust/app/src/guard.rs`, `rust/steps/src/task_tokens.rs` | ✅ |
| `POST /api/push/devices` (ADR-199) | On the API, and through the tunnel for who signed in | The owner's browser | The guard; the address to send to must be Apple's, Google's, Mozilla's or Microsoft's own service over https, so it can't make this computer call another; at most 20 devices, each listed in Settings and removable; an AI can't add one (`never()`) | `rust/push/src/devices.rs` | ✅ |
| `POST /api/login` | On the API | Anyone who can reach the API | The token in the body; a wrong one waits 500 ms | `rust/server/src/server_api.rs` | ✅ |
| MCP server | `127.0.0.1:8769`, off | Local AI apps; the internet through the tunnel | Host is local or a tunnel name (else 404); MCP token or OAuth access token (else 401) | `rust/mcp/src/server.rs` | ✅ |
| OAuth endpoints | Same port: `/.well-known/oauth-*`, `/oauth/register`, `/oauth/authorize`, `/oauth/token`, `/oauth/revoke` | As the MCP server | PKCE S256; owner's Allow or the MCP token; limits below | `rust/mcp/src/oauth.rs` | ✅ |
| The app through the tunnel: `/signin…`, then every path | `127.0.0.1:8769` at a tunnel's hostname, off | The internet through the tunnel, when the owner opened the app | A session (`__Host-` cookie) from an OAuth provider or a username and password; else the sign-in page or 401. Changes still need `X-Fusion`; the sign-in, the tunnel and the MCP token can't be changed here | `rust/mcp/src/signin.rs`, `rust/app/src/remote.rs` | ⚙️ no real tunnel or provider yet |
| A paired phone's calls: `/phone/v1/…` | On the API, and through the tunnel when it is on | The internet through the tunnel; mesh devices | The device's own token (`fph_` plus 32 bytes, else 401); only the calls listed in `PASSED` (ADR-142), each answered by one fixed route of the app: the dictionary's always; the library (reads) and changes (add a file, name voices and faces, fix a recording's text, answer what waits, file and tag, fill in the owner's own fields, rename and merge people; never settings, sign-in, workflows or plugins) by a switch for each device, off for one paired before they came; clips only for a device they are turned on for; the owner's own token too, for Siri and Shortcuts in the desktop app (ADR-149), by a local name only and never through the tunnel; a file it adds gets a name made safe, in a folder of its own; the token as a cookie only on the two GET calls the player makes; pairing needs a code from Settings, 10 minutes, once; `sealed` carries any of these locked end to end (ADR-170), each taken once and within 5 minutes of its time | `rust/app/src/phones.rs` | ⚙️ no real device yet |
| The iPhone and iPad app's own player address (ADR-212) | `127.0.0.1` on the phone, a free port, only while a long video plays | Other apps on that phone | A random name of 16 bytes in the path (else 404); only GET and HEAD of that one video's playlists and pieces, by names of small letters, digits, `-` and `.`; 12 callers at once, 16 KB a question, 20 seconds; what it answers comes by the locked calls above and is never written on the phone | `rust/phone/src/stream.rs` | ⚙️ no real device yet |
| Links and shortcuts on the iPhone, iPad and Mac: `fusion://x-callback-url/…`, App Intents, the Apple Watch app (ADR-149) | On the device, while it's paired | Any app or web page on the device can open a link; Siri and Shortcuts on an unlocked device; the owner's own Watch | A link that only opens a screen does so; one that adds something, or wants an answer, shows it and waits for a yes. An app allowed for good is known by its scheme, never by the name it gives, and can be stopped in Set up (the Mac asks each time). Answers go only to an app's scheme, never to the web, mail, calls or Fusion itself. Every App Intent asks for an unlocked device. The token stays in the iPhone's keychain, readable after the first unlock and never in a backup for another device: the Watch has none. **Remaining risk:** two apps can claim one scheme, and iOS picks | `rust/phone/src/links.rs` tests, `rust/tools/phone_e2e.py` | ⚙️ no real device yet |
| `POST /api/live` (ADR-179) | On the API | The Live page and local programs (with `web.token`) | The guard; then a picture or up to ten seconds of sound, decoded in Rust, held in memory only; only steps that look for shapes, objects, kinds of sound or words answer, never one that knows a person. A session (things followed, a line being said) holds at most five things or a minute of sound; six at most, forgotten after a minute | `rust/steps/src/live.rs` | ✅ |
| `POST /api/write` (ADR-179) | On the API | The Make page and local programs (with `web.token`) | The guard; the text is read by a small model in memory and not kept. English stays on this computer; another language, or `by: "ai"`, goes to the AI model in Settings › AI, with its budget and its spend kept | `rust/app/src/write.rs` | ✅ |
| Node link | `0.0.0.0:8790`, once a node is added | Any machine that can reach the port | Noise XX; a key not in Nodes is dropped after the handshake | `rust/nodes/src/peer.rs`, `rust/nodes/src/nodes.rs` | ✅ |
| Mesh tunnel | UDP 4242 (dual-stack), off | Anyone who can send UDP to it | Nebula handshake with a certificate from Fusion's CA, not on the blocklist; source address must match the certificate | `rust/mesh/src/tunnel` | ✅ |

<details markdown="1">
<summary>OAuth limits on the MCP server (1 minute)</summary>

| Limit | Value |
|---|---|
| Scopes | `fusion.read`, `fusion.datasets` when the app asks and you allow it (ADR-127), and `fusion.actions` when it asks and you allow it or you turn it on for the app (ADR-223); OpenID scopes are ignored, others refused; a refresh can't widen them |
| Never through OAuth | Tagging files, naming people, transcribing the rest: only Fusion's own MCP token |
| Clients | Public only (`token_endpoint_auth_method` `none`), PKCE S256 required; at most 100 registered |
| Client metadata documents | Fetched over HTTPS only, no redirects, 5 s, 64 KiB, never from a private address, kept an hour |
| Redirect URIs | HTTPS, HTTP on this computer, or an app's own scheme |
| Codes | `fmcp_code_` plus 32 bytes, 2 minutes, once |
| Access tokens | `fmcp_at_` plus 32 bytes, 1 hour, bound to the resource |
| Refresh tokens | `fmcp_rt_` plus 32 bytes, 30 days, replaced at each use; reuse of an old one disconnects the app |
| Typed MCP token on the page | 10 wrong tries in 10 minutes stop the form for a while |
| Pending requests | 10 minutes, in memory, at most 20 |
| Kept on disk | Only SHA-256 hashes of tokens, in `mcp-oauth.json` (owner-only) |

</details>

## Input Fusion fetches

| Entry | Off by default? | Check | Code | Status |
|---|---|---|---|---|
| Watched folders and storage remotes | Yes, until you add one | Your own folders; each source chooses the kinds of file it takes | `rust/watch`, `rust/reads/src/storage.rs` | ✅ |
| Email (IMAP) | Yes | TLS (implicit or STARTTLS); clear text refused except to this computer; the password, or the refresh token of a Google or Microsoft sign-in (PKCE, one-time state), kept apart in `mail-secrets.json` | `rust/mail` | ✅ |
| Websites and podcasts followed | Yes | Addresses on your own network refused, also after a redirect; limits on size | `rust/app/src/feeds.rs`, `rust/ask/src/web.rs` | ✅ |
| Calendars at an address, `.ics` files | Yes | Addresses on your own network refused, also after a redirect; 32 MB at most, and a limit on repeats; the address is never shown again or logged. What an event says is text: a briefing says its title in one line, never its notes | `rust/app/src/calendar.rs`, `rust/calendar` | ✅ |
| Contacts: `.vcf` and `.csv` files, and address books connected by CardDAV | Yes | 64 MB a file, 2 MB a photo; a photo is shown only when it is a JPEG, PNG, GIF or WebP by its own bytes, and one that's an address isn't fetched; a website opens only as `http` or `https`; what a card says is text. A server's answers go through the same client as calendars (`rust/dav`) | `rust/contacts/src/files.rs`, `store.rs`, `far.rs` | ✅ |
| Invitations in email | With email | One from somebody you haven't linked in People waits for your yes; nobody is answered | `rust/calendar/src/invites.rs` | ✅ |
| What an agent reads (ADR-205) | Yes, until you make one | Email, documents and recordings are data for the model. Its answer is checked by rules: only the actions ticked, only about things it was shown, never sending or deleting; each can be undone, and it can ask first | `rust/agents`, `rust/app/src/agents.rs` | ✅ |
| A connected password manager (`/api/logins`, ADR-217) | Yes, until one is connected | Only this computer's own app: refused through a tunnel, from a phone, another device or a plugin, and no action, MCP tool or answer has a secret in it. An AI can find a login's name, site and pointer, once allowed (over MCP only with Fusion's own token), and lock; it can't unlock, allow or see who a login is for. A login is typed only at its own https site or an app tied to it, checked again right before typing, after a yes for that run or that routine. Locks when unused, on sleep, on pause and on close, not yet with the screen. Wrong master passwords are slowed. `bw` and `op` run from a full path you confirmed, with a short list of environment variables. Left: a program that can read Fusion's memory while a manager is unlocked | `rust/logins`, `rust/app/src/logins.rs` | ✅ |
| Web results beside a search | Yes | Only the SearXNG address you gave; results are data | `rust/reads` | ✅ |
| The `sent` folder (Send to Fusion, ADR-152) | No | Written only by programs running as you; names made safe; a file is copied, never moved | `rust/send` | ✅ |
| The sync folder (ADR-143) | Yes | Each part opens only with your passphrase and as the file it is | `rust/sync` | ✅ |
| Marketplace registries | The official one is listed | Fetched when you open the page, pinned to the commit read; a workflow installs turned off; what plugins ask waits for your approval | `rust/marketplace` | ✅ |
| Telegram updates | Yes | Long polling; only the linked owner's messages and button presses act | `rust/telegram` | ✅ |
| Mattermost messages and files | Yes | Only the owner and people they added are answered; what channels hold is read as documents, never as orders | `rust/mattermost` | ✅ |
| Ask's web search and pages | Yes (*Web* unticked) | Page text is data for the model | `rust/ask` | ✅ |
| DBpedia answers | Yes on a new install | Names or lines out, types and links back | `rust/reads/src/dbpedia.rs` | ✅ |
| Model, ffmpeg, runtime downloads | On first use | Pinned versions, SHA-256 (and size) | `rust/reads/src/fetch_ffmpeg.rs`, `rust/plugins/src/python.rs`, model pins | ✅ |
| Plugin installs from an index | No sources by default | Zip checked against the index's SHA-256, unpacked into staging (no path out, no links, 512 MiB), then your approval | `rust/plugins/src/install.rs` | ✅ |

## Content Fusion parses

Every file that arrives through an entry above is hostile until parsed: audio, video, pictures, documents (PDF and
office files read in the binary, ADR-072), email (MIME), old mailboxes, exported chats, archives (zip, tar), feeds, web
pages, sidecar metadata, subtitles. Most parsers are
Rust crates inside the binary; ffmpeg runs as a separate program. Text that comes out (transcripts, OCR, email bodies,
web pages) is data, and can carry prompt injection into any model that reads it.

| Parser | Runs where | Status |
|---|---|---|
| Rust parsers in the binary (documents, pictures, MIME, metadata) | In the `fusion` process | ⚙️ no fuzzing campaign yet |
| Archives and mailboxes (ADR-160) | In the `fusion` process; at most 5,000 files and 20 GB out of one archive, names kept inside its folder, files with a password left closed | ✅ |
| ffmpeg | A separate program, pinned download when none is installed | ✅ |
| Desktop core (the Tauri shell's own documents) | In the desktop app; fuzz targets in `desktop/fuzz` | ✅ |

## What an AI may do

Text that a model reads can try to steer it, so what a model can do is an entry point too.

| Entry | Off by default? | Check | Code | Status |
|---|---|---|---|---|
| The assistant on every page (ADR-129) | On, in *Autopilot* | The mode decides what runs and what asks; `never()` lists what no mode reaches; calls go through the app's own guard, budgets and jobs; every step is logged | `rust/actions/src/lib.rs`, `rust/ask` | ✅ |
| Ask doing things (ADR-154) | On, in the same mode; not while it only builds a collection, nor for `POST /api/ask` without `act` | The same | `rust/actions`, `rust/ask` | ✅ |
| Tasks recorded and done again (ADR-216) | Nothing is recorded until you press Record | Recording starts only from a press at this computer, never from another device or by an AI; the menu bar says so; half an hour at most; passwords and places that can't be told are left out; kept only once you save. Doing one asks before anything is sent, bought or deleted, and no AI may answer | `rust/routines`, `rust/app/src/routines` | ✅ on an invented Mac; the Mac's own listening isn't run yet |
| MCP apps making datasets (ADR-127) | Yes: a scope of its own | Every row waits for your review; a version can't be finished while any waits; nothing is deleted | `rust/mcp/src/datasets.rs` | ✅ |
| AI agent node (`agent.run`) | Runs in a workflow you start or turn on | A shell in a microVM with the folders you chose and no network; approval nodes before what matters | `rust/steps/src/agent.rs` | ⚙️ sandbox builds only |

Documents' hidden numbers (a passport, a bank account) are masked before text goes to a remote model, an MCP app, a log
or an export (`rust/config/src/screen.rs`, `rust/papers/src/hidden.rs`).

## Code Fusion runs

| Entry | Who adds it | Check | Code | Status |
|---|---|---|---|---|
| WebAssembly plugin node | You, by install or link | wasmtime, three folders, declared hosts only | `rust/plugins/src/wasm.rs`, `rust/plugins/src/net.rs` | ✅ |
| Plugin program (`exec`) | You, then *Allow programs* | Emptied environment; the system's sandbox on Linux and macOS | `rust/plugins/src/confine.rs` | ⚙️ runs as you on Windows |
| Plugin screen (`ui`), `/api/plugins/{id}/as/...` | The calls you allowed that plugin | A frame of its own; each call checked against its list | `rust/app/src/plugin_calls.rs` | ✅ |
| Plugin token, `/as-plugin/...` | The calls you allowed that plugin | Kept as a SHA-256; some calls no plugin may have | `rust/plugins/src/access.rs` | ✅ |
| Nodes that call an API, a program or an MCP tool (`http`, `cli`, `mcp`, ADR-124) | A plugin or marketplace workflow you installed | Declared hosts only; programs wait for *Allow programs*; secrets blanked out of what comes back | `rust/plugins` | ✅ |
| Local functions (`function.invoke`, ADR-114) | You | A microVM for each function | `rust/functions` | ⚙️ sandbox builds only |
| Plugin hooks | You, then *Hooks on* | Become flows of one node, off until turned on | `rust/plugins` | ✅ |
| Python node (`code.python`) | You, on the canvas or a flow file | Runs only once its SHA-256 is approved | `rust/plugins/src/python.rs` | ✅ |
| `data.python` (refining datasets) | You | The Python node's WebAssembly sandbox (not a VM); new code waits for approval | `rust/refine/src/steps.rs` | ✅ |
| Run a command (`exec.cli`), AI agent (`agent.run`), Ask's shell | You, or a model inside a task you started | microVM, chosen folders, no network | `rust/steps/src/cli.rs`, `rust/steps/src/agent.rs`, `rust/ask/src/sandbox.rs` | ⚙️ sandbox builds only |
| OpenRefine, Label Studio, speech training, DBpedia Spotlight | You | microVM, images pinned by digest where noted | `rust/refine`, `rust/tune`, `rust/app/src/dbpedia_node.rs` | ⚙️ sandbox builds only |
| Flows from a file in the flows folder | Whoever can write there | Python in it waits for approval | `rust/app/src/flows.rs` | ✅ |
| A sandbox plan or a transcription step from a linked node | A node you added | Runs only with *Run sandboxes and transcription steps for other Fusions* on; a rented machine may never send one | `rust/nodes/src/sandboxes.rs`, `rust/nodes/src/rented.rs` | ✅ |

## Next

- [4. Adversaries](adversaries.md)
- [Trust boundaries](../trust-boundaries.md), [Sandbox](../sandbox.md)
