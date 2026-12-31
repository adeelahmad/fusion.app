# Architecture

**Fusion is one program, `fusion`, that takes in your files, works on them with a flow engine and local models, and keeps everything in a catalogue and a folder on your own disk.**

**What.** One binary holds the HTTP server and the React app, the flow engine, the catalogue (SQLite), the resource store, the models, the MCP server, the Telegram bot and the links to your other machines. Each part is a Rust crate under `rust/`, each its own workspace.

**Where.** On your computer. Data lives in Fusion's home folder (`~/.config/fusion` on a new install). Other machines you own can join as nodes; cloud AI is optional and switchable in Settings › AI.

**Why.** No Python, Java or database server to install, and nothing leaves the machine unless you turn it on. One catalogue and one engine mean every new kind of input is a node and a default flow, not a new subsystem.

**How.** A source (a watched folder, an email account, screen capture) puts a file into the catalogue as a resource. Flows run steps on it: transcribe, find faces, read text, embed. Their results land in the catalogue, linked to one person record per person, and become searchable, browsable as a graph, and the raw material for datasets and trained models.

```mermaid
flowchart LR
  subgraph IN["Inputs"]
    WF[Watched folders]
    IM[IMAP email]
    SC[Screen capture]
    UP[Uploads]
    WEB["Web pages (planned)"]
  end
  subgraph BIN["One fusion binary"]
    HTTP["HTTP server + React app"]
    ENG[Flow engine]
    CAT[(Catalogue SQLite)]
    RS[(Resource store)]
    MOD["Models local or remote"]
    MCP[MCP server]
    TG[Telegram bot]
    SB[Sandbox VMs]
    NODES[Nodes and mesh]
  end
  subgraph OUT["Outputs"]
    S[Search]
    PG[People graph]
    DS[Datasets]
    TM[Trained models]
  end
  IN --> ENG
  HTTP --> ENG
  ENG --> MOD
  ENG --> SB
  ENG --> CAT
  ENG --> RS
  CAT --> S
  CAT --> PG
  CAT --> DS
  DS --> TM
  MCP --> CAT
  TG --> HTTP
  NODES <--> CAT
```

*Every file enters through a source, is worked on by flows inside the one binary, and leaves as search results, people, datasets and models.*

| Part | Crate | What it does | Status |
|---|---|---|---|
| HTTP server and API | `rust/server`, `rust/reads`, `rust/app` | The API's routes, the request guard, the watcher and other background services | ✅ built |
| Web app | `web/` (served by `rust/app/src/ui.rs`) | The React pages and the flows canvas, built into the binary | ✅ built |
| Flow engine | `rust/flow` | Typed ports, memo keys, scheduler, retries, leases, exactly-once commits | ✅ built |
| Built-in steps and flows | `rust/steps` | The steps on the canvas and the built-in flows, `/api/flows` | ✅ built |
| Catalogue | `rust/catalogue` | The SQLite file, its schema, care and upkeep | ✅ built |
| Resources | `rust/resources` | Every file as a resource, facts, derivatives, the derived store, the memo | ✅ built |
| Transcription | `rust/pipeline`, `rust/audio`, `rust/ml` | whisper.cpp through whisper-rs, audio preparation, VAD and voiceprints | ✅ built |
| Pictures, video, documents, email | `rust/images`, `rust/vision`, `rust/documents`, `rust/mail` | Faces, OCR, captions, PDF and Office text, IMAP | ⚙️ built; documents and email not yet used for real |
| Models | `rust/ml`, `rust/candle-models`, `rust/ask` | Local ONNX and candle models; remote model endpoints from Settings › AI | ✅ built |
| Using the Mac's apps | `rust/pilot` | Reads a window through macOS's Accessibility, a small model picks each step, fixed rules say what's asked first (ADR-218). Icons are known from drawings of three open sets: Lucide (ISC), Material Symbols (Apache-2.0), Phosphor (MIT) | ⚙️ not yet tried on a real Mac |
| MCP server | `rust/mcp` | Read-only tools for AI apps; optional Cloudflare tunnel for it, and for the app behind a sign-in | ✅ built |
| Telegram bot | `rust/telegram` | Alerts, approvals and questions from your own bot | ✅ built |
| Mattermost | `rust/mattermost` | Chosen channels read into the library, and a bot that answers its owner | ✅ built |
| Sandbox VMs | `rust/sandbox` | microVMs for tools, here or on a node | ⚙️ only in builds with `--features sandbox` |
| Nodes | `rust/nodes` | Your other machines running Fusion, synced over Noise | ✅ built |
| Mesh | `rust/mesh` | Nebula-compatible certificate authority and tunnel in the binary | ⚙️ not yet tried on two physical machines |
| Datasets and training | `rust/datasets`, `rust/tune`, `rust/refine` | Datasets, versions, masking, export; adapters and fine-tuning | ✅ built |
| Plugins | `rust/plugins` | WebAssembly nodes in wasmtime; programs only once allowed | ✅ built |

<details markdown="1">
<summary>Every crate, by part (2 minutes)</summary>

| Part | Crate (folder) | What it holds |
|---|---|---|
| The binary | `fusion` (`rust/app`) | `main.rs`, the routes (`src/units/mod.rs`), the guard (`guard.rs`), the web app (`ui.rs`), the flows host (`flows.rs`), MCP, Telegram, sandboxes, namespaces, the demo |
| Server | `fusion-server` (`rust/server`) | Runtime services: watcher, sender, copier, snapshots, node service, screen capture, triage, pause |
| Server | `fusion-reads` (`rust/reads`) | Catalogue reads and search, the graph, storage, the storage limit, AI and RAG, sources |
| Server | `fusion-cli` (`rust/cli`) | Every command: `serve`, `api`, `ui`, `run`, `watch`, `backup`, `voice` and the rest |
| Settings | `fusion-config` (`rust/config`) | Paths, the home, the brand names (`brand.rs`), settings, namespaces, the secrets vault |
| Settings | `fusion-native-prefs` (`rust/native-prefs`) | Preferences in the plist (macOS) or the registry (Windows) |
| Settings | `pycompat` (`rust/pycompat`) | The Python-compatible formats existing installs still read and write |
| Engine | `fusion-flow` (`rust/flow`) | The engine; depends on no other Fusion crate |
| Engine | `fusion-steps` (`rust/steps`) | Built-in steps and flows, flow files, `/api/flows` |
| Engine | `fusion-plugins` (`rust/plugins`) | Plugin folders, WebAssembly nodes, the Python node, compute plugins |
| Engine | `fusion-memory` (`rust/memory`) | One memory budget for models, flows, plugins and VMs |
| Engine | `fusion-spend` (`rust/spend`) | What every model call costs, and budgets |
| Storage | `fusion-catalogue` (`rust/catalogue`) | The SQLite catalogue and its extensions |
| Storage | `fusion-resources` (`rust/resources`) | Resources, derivatives, memo, commits, `/api/resources` |
| Storage | `fusion-stores` (`rust/stores`) | The default store, snapshots, encrypted backups |
| Audio | `fusion-pipeline` (`rust/pipeline`) | The transcription batch around whisper.cpp |
| Audio | `fusion-audio` (`rust/audio`) | Decode, measure, restore, denoise, silence, level |
| Audio | `fusion-ml` (`rust/ml`) | Silero VAD, CAM++ voiceprints, GTCRN, SenseVoice, text embeddings, the model list |
| Audio | `fusion-candle` (`rust/candle-models`) | The Roman Urdu translator and the music or speech check |
| Audio | `fusion-prints` (`rust/prints`) | Audio prints: finding part of one recording in another |
| Audio | `fusion-watch` (`rust/watch`) | Watched folders, here and on remotes |
| Audio | `fusion-vitals` (`rust/vitals`) | CPU, memory, disk and GPU while work runs |
| Media | `fusion-images` (`rust/images`) | Pictures: decode, EXIF, place, faces, CLIP, objects, captions |
| Media | `fusion-vision` (`rust/vision`) | Text on images and keyframes (PP-OCRv6 on rten) |
| Media | `fusion-documents` (`rust/documents`) | PDF, Office, OpenDocument, Markdown, HTML, EPUB |
| Media | `fusion-mail` (`rust/mail`) | Watched IMAP accounts and the email nodes |
| Learning | `fusion-datasets` (`rust/datasets`) | Datasets, versions, masking, export |
| Learning | `fusion-tune` (`rust/tune`) | Adapters, fine-tuning, the learning loop |
| Learning | `fusion-refine` (`rust/refine`) | OpenRefine and Python over a dataset version |
| Reach | `fusion-ask` (`rust/ask`) | Ask: questions over recordings, the web and folders; the LLM client |
| Reach | `fusion-mcp` (`rust/mcp`) | The MCP server, the tunnel, and the sign-in to the app through it |
| Reach | `fusion-telegram` (`rust/telegram`) | The Telegram bot |
| Reach | `fusion-mattermost` (`rust/mattermost`) | Mattermost: channels read in, and a bot |
| Reach | `fusion-chatapp` (`rust/chatapp`) | What chat apps share: pairing, asking, formatting |
| Machines | `fusion-nodes` (`rust/nodes`) | Nodes over Noise_XX, sync, sends, sandboxes on nodes |
| Machines | `fusion-mesh` (`rust/mesh`) | The Nebula-compatible mesh |
| Machines | `fusion-sandbox` (`rust/sandbox`) | microVM plans and where they run |
| Parity only | `rust/ports`, `rust/settings`, `rust/store`, `rust/reads-probe-rs` | Probes the parity tests use; not in the binary |

</details>

## How the binary runs

`fusion serve` keeps two child processes of the same binary running: `fusion api` (the API, the flow engine, the MCP server, the Telegram bot, the watcher) and `fusion ui` (the web app, which forwards `/api` to the API and holds no data). A transcription batch runs as a third child, `fusion --json --files-from LIST`. Each is the same `fusion` file (`rust/cli/src/services.rs`, `rust/watch/src/lib.rs`). The desktop app (`desktop/`) is a Tauri window that starts `fusion serve` when it isn't running and signs in with the home's token.

## Built, limited, planned

| | Status | In one line |
|---|---|---|
| ✅ | Built | One binary, catalogue, flow engine, transcription with speakers, faces, search, graph, datasets, MCP, Telegram, backups, nodes, WebAssembly plugins. |
| ⚙️ | Built but limited | Mesh and sandboxes on nodes (not tried on two physical machines); microVMs only in builds with `--features sandbox` (the Linux tarball has none); the desktop window starts `fusion` as a separate program; screen capture on Linux uses x11grab only; documents and email built, not yet used for real. |
| 💡 | Planned | Web pages, RSS and media from URLs; a second mesh hub. |

## Go deeper

- [Components](architecture/components.md): every crate, its key files and what it talks to.
- [Data and storage](architecture/data-and-storage.md): the home folder, the catalogue tables, backups.
- [One recording, start to finish](architecture/one-recording.md): a file from a watched folder to people in search.
- [The flow engine](architecture/flow-engine.md): ports, memo keys, retries, leases, approvals, loops.
- [Several machines](architecture/multi-machine.md): nodes, the mesh, sandboxes on a node.
- [Repo map](architecture/repo-map.md): where to start reading.
- [Concepts](concepts/index.md): resources, people and flows without the code.
