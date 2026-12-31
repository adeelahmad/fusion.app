# pytts → Rust: decisions

Numbered in order and never renumbered. A changed decision gets a new ADR that supersedes the old one.
The plan these answer: [plan.md](plan.md) (`rust-anything analyze --whole-app`).

## ADR-001: Port the whole backend to one Rust app
Status: accepted (2026-11-29)
Context: 85 Python files (34,305 lines) behind an aiohttp API, a SQLite catalogue, the watcher and
pipeline, nodes over Noise, the graph, search and storage. The user chose the whole backend at once.
Decision: Every part of the Python backend becomes Rust. The Python stays only as the reference every
piece is recorded against, until `app lift`.
Consequences: Nothing ships as Rust until the lift; the front door (ADR-002) keeps the app runnable.

## ADR-002: A Rust front door owns the API first
Status: accepted (2026-11-29)
Context: The app is a server (entry points: `pytts api`, `pytts serve`, `pytts ui`, nodes).
Decision: `rust/app` (axum) serves the API and proxies every route not ported yet to the Python
original, which it starts on a loopback port of its own. It binds 127.0.0.1 unless `--host` says
otherwise, streams both ways (event streams, media ranges), passes the client's Host on so the
original's localhost check still works, and stops the original with SIGTERM before killing it.
`pytts api` is served by it when the port comes from `--port` or `PYTTS_API_PORT`; every other command,
and `pytts api` with the port only in config.yml, runs the Python CLI unchanged until the settings unit.
Consequences: The fallback rate only goes down; each unit is wired with a kill switch.

## ADR-003: One workspace, module by module
Status: accepted (2026-11-29)
Context: `pytts/`, `pytts/web/` and `pytts/webapp/` import each other (one tangled piece, D31).
Decision: Crates `pytts-core` (one module per Python file), `fusion-server` (the routes) and the
`pytts` binary. Each module is recorded, ported, diffed and gated before the next, in this order:
settings → store → catalog, collect, search → limit, pipeline → watch → nodes → graph → AI and RAG →
audio and voices.
Consequences: Glue only at the front door; no glue between parts of the tangle.

## ADR-004: The "blocked" units are not blocked
Status: accepted (2026-11-29)
Context: The plan marks `pytts/` and `pytts/web/` blocked for dynamic code.
Decision: It is feature probes and shortcuts (`importlib.util.find_spec`, `__import__("os")`,
`__import__(mod)` for versions, torch's `.eval()`). Rust: an explicit capability registry (cargo
features plus a runtime check for model files and binaries).
Consequences: None of it needs Python at run time.

## ADR-005: Crates for the dependencies
Status: accepted (2026-11-29)
Context: D4–D30 of the plan.
Decision: axum, tower-http, tokio (server, file socket, SSE); reqwest with rustls (outbound HTTP);
rusqlite, bundled with FTS5, on a blocking pool (the same SQL and database file); sysinfo (psutil);
macmon (actop); webpki-roots and rustls-platform-verifier (certifi, truststore); snow and x25519-dalek
(Noise_XX_25519_ChaChaPoly_BLAKE2s, `node.key` unchanged); symphonia and hound (soundfile); soxr
(libsoxr bindings); `resample_poly` ported by hand (the only scipy use); ndarray (numpy where it is
matrix math); ffmpeg-sidecar (imageio-ffmpeg); serde_yaml_ng (pyyaml); owo-colors, anstream,
indicatif, comfy-table, ratatui (rich, textual); printpdf with the same system fonts (fpdf);
vader-parity (vaderSentiment); fastembed-rs, lancedb and arrow (fastembed, lancedb, pyarrow); ort 2
(onnxruntime); the official sherpa-onnx crate (SenseVoice, diarization with pyannote segmentation);
stem-splitter-core (demucs). torch goes: devices are ort execution providers.
Consequences: Each one gets `rust/research/<name>.md` against primary sources before the unit using it.
The user's GitHub stars could not be read yet (ADR-008).

## ADR-006: External programs stay programs
Status: accepted (2026-11-29)
Context: whisper.cpp, rclone, Sonic and ffmpeg are already not Python.
Decision: Keep running them as separate programs, with the same behaviour as now. Pulling them in
(whisper-rs, tantivy instead of Sonic) can come after the lift.
Consequences: Their clients are ported; the programs are not.

## ADR-007: Python-only features become ONNX
Status: accepted (2026-11-29)
Context: LavaSR, AudioSep, the Roman Urdu translator (`serve` in `translator_dir`) and Inworld voice
isolation have no Rust path today.
Decision: Export their models to ONNX and run them through ort before the lift.
Consequences: Each needs an export and a parity check against its Python output (float tolerance).
Until its unit, the Python original keeps serving it through the front door.

## ADR-008: The user's GitHub stars later
Status: superseded by ADR-011 (2026-11-29)
Context: The stars could not be read (the Chrome extension is not reachable from the phone; this
session's GitHub access is limited to its own repositories).
Decision: Go ahead with the awesome-rust picks; fold the stars in when they can be read.
Consequences: A crate choice may change then: a new ADR supersedes ADR-005 for it.

## ADR-009: What the recording compares
Status: accepted (2026-11-29)
Context: `app record --http` runs the original twice on a fresh copy of the fixture.
Decision: Status, the headers that matter and the body, byte for byte after these normalizers
(rust/app-cases/rust-anything.json): the per-run sandbox path; the time a graph snapshot or a SQL
query took and the snapshot's size; timestamps of now (ISO from 2025 on, epoch seconds from
1750000000), which never touch the recordings' own 2023-2024 dates or transcript times; and the API's
memory. Parts that differed between the two runs are `[..]` wildcards.
Consequences: Everything else must match exactly: JSON spacing, float formatting, key order, error
text (rust/RULES.md).

## ADR-010: The fixture
Status: accepted (2026-11-29)
Context: The API needs a catalogue to answer.
Decision: rust/tools/make_fixture.py builds the tests' demo catalogue (5 recordings, voices, a graph
built offline) with a fixed token and node key, and settings that keep the background quiet.
rust/tools/http_inputs.py writes the requests (349, every route recorded or skipped with a reason);
they run in name order against one server, so every name starts with its number, and requests added
later go last so the recorded names never move. Background jobs (graph build, groups, AI, copies,
exports, installs) are not started by the recording: their units record them.
Consequences: The recordings live at /tmp/pytts-rust-fixture/media, copied there before every start.

## ADR-011: The user's GitHub stars, folded in
Status: accepted (2026-11-29); supersedes ADR-008 and, for the PDF export only, ADR-005
Context: The user's starred Rust repositories (464), read against every unit: research/github-stars.md.
Decision: The stars agree with ADR-005 and ADR-006 for the server, runtime, metrics, embeddings,
vector store, TUI and Sonic. One choice changes: the PDF export (export.py) uses ironpress (pure Rust
HTML/CSS/Markdown to PDF with custom fonts) in place of printpdf, checked on Urdu-script lines in
research/pdf.md. Not taken, each for a reason in the research file: sqlx (the catalogue's `pytts_re` SQL
function), turso (no FTS5), sensevoice-rs (sherpa-onnx matches the original), rig (it would change the
requests to AI providers), graphrag-rs (pytts's own Leiden and ask modes are ported as they are).
Consequences: rclone-sdk (unit 6) and a local model through llama-cpp-rs, mistral.rs or kalosm (unit 9,
after the lift) are candidates their units decide.

## ADR-012: A library crate per unit, the bridges over probes
Status: accepted (2026-11-30). Supersedes ADR-003's crate names and ADR-002's config.yml clause.
Context: The app links the ported code as plain Rust, while each unit's recording runs it through PyO3
bridges. A bridge crate (`extension-module`) can't be linked into the binary, and its port.rs is held to
the size of the module it was bridged from. Several originals can't be recorded as they are: settings
raises SystemExit (which ends a recording), takes dataclass objects and Paths, and writes files; ports
works on this machine's processes and sockets.
Decision: Each unit's port is a pure Rust library crate the app depends on: unit 1 is `rust/config`
(fusion-config: settings.py, ports.py, select.py's filter parsers), on the shared `rust/pycompat`
(Python's values, repr/str, int()/float(), PyYAML's safe_load/safe_dump). A probe module in
`rust/tools/<unit>_probe.py` calls the original and changes only what a recording can't carry
(SystemExit as `<Probe>Exit`, objects as dicts, paths as strings, files read back, the probe's own
ports and child processes); `rust-anything bridge` makes the PyO3 crate from it (`rust/settings`,
`rust/ports`) and that crate's port.rs only adapts the probe's API to the library. `diff` and `gate`
run on the bridge crates; fmt and clippy `-D warnings` on the libraries too. The front door serves
`pytts api` with its address from the Rust settings (`--host`/`--port`, else `api_host`/`api_port` from
every layer) and claims the port as the original does. Without PYTTS_ROOT, the root is the checkout
above the binary (pyproject.toml and pytts/ in it) or the nearest folder up to three above it with
runs/ or whisper.cpp/, else pytts's home (the original uses its package's folder).
Consequences: The library crates are what the lift keeps; the bridge crates and probes are deleted
then (end state `scaffold`). A unit can need several bridges.

## ADR-013: The fixture's times move to now
Status: accepted (2026-11-30). Extends ADR-009 and ADR-010.
Context: The recording counted days back from the day it was made: on the next day the analytics and
performance answers moved (5 cases), and log sizes changed with the length of pids.
Decision: original.sh runs rust/tools/shift_fixture_dates.py on rust-anything's fresh copy (never on
rust/fixture): every catalogue time from the week before the fixture's newest media.first_seen moves
by whole seconds so the newest is a minute before now, still today; the recordings' own dates stay.
New normalizers: dates from 2025 on (`today`), log files' sizes, the graph snapshot list's sizes, and
an AI note's `_YYYY-MM-DD HH:MM` stamp. The HTTP baseline was recorded again with them (649 cases):
apart from what the normalizers hide it is the same as the first recording.
Consequences: Replays pass on any day, in any time zone. A response that shows how long ago the
fixture's work was would show a minute; none does today.

## ADR-014: Ask is rebuilt in Rust, not ported
Status: accepted (2026-11-30, the user's choice). Changes unit 9's plan and ADR-001's "web app unchanged".
Context: The user asked for the Ask page to be redone: more reliable, more controls, retrying that
fails safe with backoff, a model chosen per question, multi-step deep research, and sources beyond the
recordings: the web, and folders on the computer pytts runs on (ripgrep as the tool).
Decision: A new unit right after unit 2, "Ask, rebuilt": a fresh Rust design in its own crate, not a
1:1 port of ai.py's Agent (so it has tests of its own, not recorded cases). The front door serves
the Ask endpoints itself; until unit 3 is ported, the recordings tools reach the catalogue through the
original's own API. Web search backends, each a setting, tried in order with fallback: SearXNG
(self-hosted), the Brave Search API, the chosen model's own web search (OpenAI, Anthropic, Gemini), and
DuckDuckGo's HTML page. Local folders: an allowlist in Settings, read only, searched with rg (and read
with caps on size and count); each question picks among them, and nothing outside them is reachable.
The React Ask page gets the new controls (model, sources, depth, budgets, stop and retry); the rest of
the web app stays unchanged.
Consequences: unit 9 (AI and RAG) keeps the other AI features (workflows, reports, line fixes, RAG);
the old /api/ai/ask stays answerable for clients that use it until the new one replaces it.


## ADR-015: SQLite: the system library for the recording, bundled in the app
Status: accepted (2026-11-30). Extends ADR-005 and ADR-012.
Context: The original runs on the SQLite its Python was built with: 3.45.1 here (Ubuntu 24.04), other
versions on macOS and Windows. The catalogue's recording (11658 cases) was made on it. rusqlite's
`bundled` feature compiles SQLite 3.54.1 into the binary, with FTS5 on every platform. Built that way the
port differs in 11 cases, from one cause: since 3.46 FTS5's integrity-check names a damaged index "fts5:
checksum mismatch for table …" where 3.45 said "database disk image is malformed", so dbcare's damage
pattern passes the index, nothing rebuilds it, and search finds nothing (the original does the same on
a newer SQLite).
Decision: The bridge crates link the system SQLite (no `bundled`): `diff` and `gate` compare the port
with the original on the same library. fusion-catalogue's `bundled` feature is on wherever the app links
it (rust/app from unit 2b, and the lift): one SQLite version everywhere. dbcare's damage pattern also
takes "checksum mismatch": with it the bundled build differs in 2 cases, both SQLite's own message text
in check and heal results.
Consequences: The app's damage messages are 3.54.1's. When libsqlite3-sys moves, build the bridge with
`features = ["bundled"]` on fusion-catalogue and run `diff`: the expected result is 11656/11658, the two
message texts.

## ADR-016: The new Ask, as built
Status: accepted (2026-11-30). Details ADR-014 and replaces its "through the original's API" clause.
Context: ADR-014 rebuilds Ask in Rust with more control, safe retries, a model per question, deep
research and more sources. Unit 2 put the catalogue in Rust first, so Ask can read it directly.
Decision:
- `rust/ask` (fusion-ask) is linked into the front door, which serves `/api/ask/...` itself behind the
  original's guard (local Host, X-Pytts on changes, the token in web.token, Bearer or cookie). Every other
  route still goes to the original; its `/api/ai/ask` stays for the recording and collection pages.
- Models: the AI settings' provider is the main endpoint; Ask's settings may add more (Ollama here, a
  second provider) and a fallback model. Each question picks one. OpenAI-compatible APIs (OpenAI, Azure,
  OpenRouter, Ollama, LM Studio, custom) and Anthropic's Messages API, streamed, with tool calls, and the
  original's JSON fallback for models without them.
- Reliability: every model call goes through a gate (ai_concurrent, ai_per_minute) and is tried again when
  trying again can mend it (429, 5xx, timeouts, a dropped stream): exponential backoff with jitter from
  2 s to ai_backoff_max, Retry-After honoured, ai_retries times or without end (ai_retry_forever);
  ai_call_timeout ends a call that never finishes, ai_timeout one that goes quiet. A run saves a checkpoint
  after every step: Stop keeps what was found, Continue or Retry (with another model if chosen) goes on
  from the last finished step, also after a restart. After its retries a failing model hands over to the
  fallback model when one is set; when no model can answer, the run ends with its sources and notes kept,
  marked unfinished.
- Budgets per question: steps (tool calls), minutes, web pages. When one runs out the model answers from
  what it has.
- Depth: quick (a tool loop) or deep research (a plan, research against it, a check of the draft against
  the plan, then the answer); either can also write a report (saved with the AI notes, as before).
- Sources, chosen per question: recordings (fusion-catalogue, read beside the original: WAL readers);
  the web (SearXNG, Brave, the model's own search, DuckDuckGo, tried in the order set, a backend that keeps
  failing skipped for a while); web pages (public addresses only, checked after DNS and on each redirect;
  size and time caps); allowlisted folders (ripgrep's own crates: its matching and its .gitignore and
  hidden-file rules; read only; size and count caps; paths resolved before the allowlist check, so a link
  can't lead out; secret-looking files and pytts's own home skipped).
- Citations: [#12 @ 00:03:21] for recordings, [W3] for web results and pages, [F2] for files.
- Storage: ask.db in pytts's home (runs, their events, checkpoints); each question and answer also goes
  into the catalogue's chats, so the history lists them as before. Ask's settings are ask.json, its keys
  ask-secrets.json (owner-only).
Consequences: unit 3's catalog search (filters, facets, the graph) replaces the recordings tools' FTS
search when it is ported. The model's own web search, Brave and DuckDuckGo follow their documentation
(research/ask.md); the sandbox has no route to them, so their tests run against local stand-ins.

## ADR-017: Nodes in Rust speak the original's protocol
Status: accepted (2026-11-30). Unit 7.
Context: A pytts node keeps in step with others over Noise; while the port is under way, and on machines
updated at different times, a Rust node and a Python node must sync with each other. Replication hashes
canonical JSON, so a document's revision depends on every byte of its body.
Decision: rust/nodes keeps the wire and the documents byte for byte: snow's Noise_XX_25519_ChaChaPoly_BLAKE2s
with the same prologue and framing, pycompat's json.dumps for messages and canonical bodies, round() and
float repr as Python's, the same SQL in the same order. The uid of a replicated row is the SHA-1 of its
`name|created|id` text, which SQLite writes: SQLite 3.46 and later write a REAL with up to 17 digits, 3.45
(the reference platform's, ADR-015) with 15, so the port builds that text itself as 3.45 does
(`fusion_catalogue::sql::real_text`); a Python on a newer SQLite already makes other uids, which the
same-name merge in apply settles. Noise is built in: `noise_ready()` is "" and `/api/nodes/install` has
nothing to add. node.env's overrides go to the programs a node runs (Rust can't change its own environment
once threads run). A set-up command that runs past its time is stopped (the original left it running).
Consequences: rust/tools/nodes_parity.py is the unit's proof; run it after any change to replicate.py or the
catalogue's schema. The 9 node routes go live with the lift, with the service in the server.


## ADR-018: Snapshots and copies interchange with the original's
Status: accepted (2026-11-30). Unit 6.
Context: A machine's snapshots (offsite.py) are restored on another machine, maybe by the other implementation,
and a place can hold both implementations' snapshots while machines are updated at different times. Chunks are
named by the SHA-256 of their bytes, so the same files give the same chunks only if they're the same bytes. The
catalogue and the prints' index are copied with SQLite's backup API, which writes the copying library's
version number into the copy's header (bytes 96-99): the Rust app bundles a newer SQLite (ADR-015).
Decision: rust/stores keeps offsite.py's layout byte for byte: 1 MiB chunks, SHA-256 names, zlib level 6 in one
deflate through the system's libz (the same bytes as Python's zlib), the manifest as json.dumps writes it, the
same state database (offsite.db) and lock (offsite.lock), prints' write and merge locks taken as prints.py takes
them (flock). The databases' first chunks differ only in those four bytes, and so each implementation's
snapshot sends its own first chunk once; everything else is shared. copies.py's layouts go through pyfmt's
str.format (KeyError, IndexError and ValueError as Python words them).
Consequences: rust/tools/stores_parity.py is the unit's proof (each side's snapshots restored by the other);
the copier, the snapshotter and the 8 storage routes that need them go live with the lift.

## ADR-019: One binary for every platform (the lift)
Status: accepted (2026-12-01, the user: "a single binary that we can deliver, cross-platform desktop
application"; "let's go with ONNX ... CoreML for Mac or ONNX on other platforms")
Context: The front door still hands 42 recorded routes, 282 trap requests (its own 404/405/401) and every
background service (runs, jobs, watcher, nodes, schedulers) to the Python original; ADR-006 kept whisper.cpp,
Sonic and ffmpeg as programs; ADR-007 left the PyTorch-only models for later.
Decision: One Rust executable per platform, `pytts`: the command line by default, the desktop window (Tauri)
when opened as an app or with `pytts desktop`, and the API, the web app (its files embedded) and every worker
in the same process. No Python and no required sidecars. Supersedes ADR-006 for whisper.cpp and Sonic:
- Models run on ONNX through ort 2 (ONNX Runtime 1.28), linked statically from the prebuilt binaries: Core ML
  on macOS (every macOS build carries the Core ML provider), DirectML on Windows, CPU (CUDA optional) on Linux;
  `load-dynamic` stays for development. Models are fetched on first use, as now.
- Transcription: whisper.cpp linked through whisper-rs (Metal and the Core ML encoder on macOS; Vulkan or CUDA
  optional); the whisper.cpp program stays as a choice (`whisper_engine: program`) for runs that must match
  earlier ones.
- Speakers: speakrs (pyannote's community-1 pipeline in Rust: segmentation, powerset decode, aggregation, PLDA,
  VBx; ONNX or Core ML) replaces pyannote.audio; CAM++ stays the voiceprint.
- Sound in: symphonia in-process (WAV, MP3, FLAC, Ogg/Vorbis, AAC/M4A, ALAC); ffmpeg stays optional for video
  and other formats, found or fetched on first use.
- Words spelled otherwise: an in-process fst index with Levenshtein automata (what Sonic itself is built on)
  replaces the Sonic program behind the same routes.
- Collection indexes: fastembed-rs on ort; the vector store is chosen at slice L6 by binary size (lancedb, or
  vectors in SQLite searched exactly: the index is derived data and is rebuilt).
- rclone stays an optional program (the remotes are the user's rclone configuration).
- The PyTorch-only models (LavaSR, AudioSep, Demucs, Inworld isolation, the translator, inaVAMOS) get ONNX
  exports, each with a parity check; until its export lands, that step is switched off in the binary with
  preflight's one-line reason.
- Later, not part of the lift: docling.rs (a Rust port of docling) for documents, llama.cpp bindings for a
  model built in.
Consequences: The lift goes in slices L1-L8 (MAP.md), each with the replay at N/N and zipped. Metal, Core ML
and DirectML builds can't run in the Linux workspace: they're built and checked on a Mac and a Windows runner
(a CI workflow), with CPU builds and parity checked here.

## ADR-020: Local embeddings without the fastembed crate (amends ADR-019's collection indexes)
Status: accepted (2026-12-02)
Context: ADR-019 named fastembed-rs for the collection indexes. The user's indexes were made by Python
fastembed (0.9: the model's tokenizer_config limits truncation to 128 tokens, special tokens from
special_tokens_map, mean pooling summed in float64), and the vectors must stay comparable with them.
fastembed-rs 7.8 truncates at its own 512 by default and pins ort's `api-24`, which would make every ONNX model
here need ONNX Runtime 1.24 or newer while `load-dynamic` (development, and machines that use the Python
environment's onnxruntime) asks for 1.22.
Decision: `fusion_ml::textembed` reproduces Python fastembed's TextEmbedding for the models it runs (for now its
default, Qdrant's quantized paraphrase-multilingual-MiniLM-L12-v2) on the existing `ort` and Hugging Face's
`tokenizers`, reading and filling the same Hugging Face cache (`<home>/models/fastembed`). Any other model still
goes to Python fastembed until it is added (one table entry plus its parity check).
Consequences: vectors within 4.4e-8 of Python fastembed's on the checked texts; no new ONNX Runtime floor; one
small module to keep in step with fastembed's tokenizer and pooling rules.


## ADR-021: The chat's upgrade (#140): the model's choice of search, conversations' own settings, scopes
Status: accepted (2026-12-02, the user's list: "the agent's own choice of search: words, meaning, the graph and its
layers to the source lines, past chats with leave; settings per chat over the global defaults; sources picked per
chat, a collection's chat scoped to it"). Rust only; extends ADR-016.
Context: Ask searched the recordings one way (FTS lines). The catalogue already has the Search page's full-text
search (reads catalog.rs), a collection index of passages (rag.rs, vectors in `lancedb/vectors.db`), and a knowledge
graph (kg_*). Ask's choices were one set in the browser (localStorage), not the conversation's. The collection chat
(reads ai.rs Agent with a scope, as the original) limited its searches, but its graph tools, read_transcript,
file_info and list_speakers saw every recording.
Decision:
- Ask's tools for the recordings, offered by the ways a conversation allows (`search: {words, meaning, graph}`,
  all on by default), the model picks: `search_words` (catalog.rs search: transcripts, titles, notes, fields, AI
  notes, rules like speaker:/year:, spelling variants; `search_recordings` stays as its alias), `search_meaning`
  (offered when something in reach is indexed), `graph_find` (name, other name, type; the graph's groups by title)
  and `graph_walk` (from a node through its relations, 1-3 hops, each relation with the lines that say so, ending at
  the source recordings and moments [#id @ hh:mm:ss]; a group down to its members and lines; `to`: the chain that
  joins two). The graph code is reads `graph_walk.rs`, shared with the collection chat.
- The index of meanings over the whole archive is a collection's index made for every recording: rag.rs
  `build_ids` / `search_ids` (`build` and `search` are those over a collection's members), the same rows per
  recording and model, so what's indexed for a collection is indexed for Ask and back. Built only when asked
  (Settings › Ask › Search by meaning, `POST /api/ask/meaning/build`; an AI provider's embeddings cost money),
  one recording at a time, stoppable; the tool says how much of what's in reach is indexed.
- Earlier conversations (the catalogue's chats: Ask's, the recordings', the collections') are a source only when a
  conversation allows it (`conversations`, off by default): `search_conversations` / `read_conversation`, cited [C<n>];
  the conversation being had is left out.
- Each Ask conversation keeps its own settings (model, sources, ways of searching, depth, budgets) in ask.db
  (`chat_settings`): a question is asked with the defaults, then its conversation's settings, then what it gives;
  what it's asked with is kept for the conversation. `GET/PUT /api/ask/chats/{id}/settings`; the defaults stay in
  Settings › Ask (ask.json `defaults`, now with `conversations` and `search`).
- Scope: an Ask conversation may belong to a collection (`collection_id`) or a recording (`file_id`), taken from the
  chat when it has one; then every tool (searches, reading, listing, people, the graph, collections built, earlier
  conversations) sees only those recordings, and only those are listed as sources. The collection chat (reads
  Agent with a scope) now keeps its graph tools, read_transcript, file_info and list_speakers to its recordings too
  (the original doesn't; ai_parity's scenarios don't call those tools with a scope).
Consequences: the collection and recording pages kept their own chats (ChatPanel, /api/ai/ask and /api/ai/chat) at
first, which hid all of this from the chats the user uses most; since 2026-12-02 both are Ask's panel kept to them
(AskPanel `scope`: the collection's Ask tab, the recording's Chat tab; their conversations listed with them, each with
its own settings). The collection's "Answer from the index" switch keeps the one-call answer from its passages. The meaning index's coverage is counted from vectors.db (what has
passages), its staleness only when it's built again (each recording's digest, as a collection's index).

## ADR-022: The MCP server and its Cloudflare tunnels (#139)
Status: accepted, amended by ADR-140 (the app too, behind a sign-in, when the owner opens it) (2026-12-02, the user's list: "an MCP server exposed alone through a Cloudflare tunnel (quick tunnel
by hand; a named one with the user's API token and domain, always on)"). Rust only.
Context: AI clients should reach the archive from elsewhere, and nothing else of pytts should be reachable that way.
Ask (ADR-016, ADR-021) already has tools over the recordings; ADR-019 wants no required sidecars.
Decision:
- rust/mcp: rmcp's streamable HTTP server, stateless with JSON answers, on 127.0.0.1 and its own port, answering only
  `/mcp` (any other path 404, a Host that isn't this machine or a tunnel's 404, no MCP token 401). Its tools are Ask's
  for the recordings, run in the app (never the web, folders or earlier conversations), plus a few the app's API
  answers (collections, a person, the graph's own answer, a job). Read-only.
- The tunnels' only origin is that port: a quick tunnel (started by hand, never by itself) or the user's named tunnel
  (set up through the Cloudflare API: tunnel `pytts-mcp`, ingress the hostname to the MCP port and 404 for the rest, a
  proxied CNAME; kept connected while pytts runs). The API's guard refuses a tunnel's Host anyway (403).
- Connected by pytts itself by default (cloudflare-quick-tunnel, in this process, so it can't outlive it), or by
  cloudflared when chosen, under a shell watchdog in its own process group that ends it when pytts ends, however.
- Settings in `<home>/mcp.json`, as ask.json and notify.json; the MCP token, the Cloudflare API token and the named
  tunnel's token in secrets.yml beside the AI key. `write_secret` keeps the keys that aren't settings (Python's
  rewrote the file with ai_api_key alone; no recorded case has other keys).
Consequences: the built-in edge connection follows a third-party re-implementation of cloudflared's protocol
(cloudflare-quick-tunnel 0.3.1): if Cloudflare changes it, cloudflared is the fallback. Neither tunnel can be tried
against Cloudflare here: the tests use a stand-in cloudflared (rust/mcp/examples) and a stand-in v4 API.

## ADR-023: No Python at run time (ADR-019's last step for the command line)
Status: accepted (2026-12-02; the user's "100% Rust").
Context: after units 1 to 13 and L1 to L7, the binary still handed three things to `python -m pytts`: `graph
dbpedia-import`, `logs --zip`, and any command line it didn't understand; `pytts api` on its own relied on the
original's server for its access token and its file socket.
Decision:
- Every command runs in the binary (the last two ported with their parity tool, rust/tools/dbpedia_parity.py).
  `Outcome::Python`, `Fail::PassThrough` and `original::pass_through` are gone: a command line nothing reads is a
  usage error (status 2), `pytts --debug` alone is the run with nothing given, as in the original.
- `pytts api` and `pytts ui` are served from what argparse read, written out again (`fusion_cli::spelled`), so
  abbreviations and `--debug` anywhere work without the original.
- The API makes its token (web.token, a new one with `--new-token`) and opens its file socket (api_socket: a socket
  file on Unix, a named pipe of the user on Windows) as the original's server did.
- `pytts update` (and a node's update) builds the new version (`make app` in the checkout) where the original
  installed its Python packages, or says how when make or cargo isn't there.
- What still names a Python is optional and says so: AudiomAIster's install (pip: it is a Python tool), Python
  fastembed for an embedding model the binary doesn't run (it runs the default, the multilingual MiniLM), the System
  page's Python version, and the original itself when asked for (`PYTTS_STANDALONE=0`, to check the port against it).
Consequences: a machine needs no Python to run pytts. The original stays in the tree as the reference the parity tools
run against.

## ADR-024: The Telegram bot: long polling, one owner by a deep-link code, alerts from the notifier's hook, questions through the app's own API
Status: accepted (2026-12-02; the user asked for alerts and failed-file warnings sent to their own Telegram bot, and for
asking pytts questions from Telegram). Rust only.
Context: pytts usually runs on a computer at home with no public address, and nothing of it should be exposed for this.
A Telegram bot can be found and messaged by anyone who learns its username. The alerts already exist as notifications
(reads `notify.rs`), and Ask, the search and the jobs already have routes.
Decision:
- The user's own bot, made with @BotFather. Its token is kept in secrets.yml (`telegram_bot_token`) through the
  `SecretStore` the MCP server uses, checked with Telegram (getMe) before it's saved; the web app only learns whether
  one is set and the bot's @username. Settings in `<home>/telegram.json` (owner-only): enabled, send, the owner, a
  pairing code while there is one, the Ask conversation follow-ups continue.
- Long polling (getUpdates, a 50-second timeout and an offset), not a webhook: no port, no public address, no tunnel.
  One poller per token in the process; a 409 is said on the page (another program, or a webhook, takes the messages)
  and tried again every minute; 401/404 stop the polling until a new token is saved; 429 waits `retry_after`; other
  errors back off from 1 s to 60 s. The Bot API's address is PYTTS_TELEGRAM_API's when set (the tests' stand-ins).
- One owner, linked by a deep link: a code of 8 random URL-safe characters, valid 10 minutes, made on the settings page
  (`https://t.me/<bot>?start=<code>`). The first private chat to send `/start <code>` while it's valid owns the bot, and
  the code is used up. Anyone else gets one short reply an hour at most, and nothing they send is acted on. Unlinking
  forgets the owner; so does another bot's token.
- Alerts come from the notifier itself: a process-wide hook in fusion_reads::notify (`set_forward`, set once, as
  `rag::set_local_embed`), called from `Notifier::add` with the note, whether it's new, whether it pops up and whether
  it's listed. The hook only queues (bounded, never blocking); the bot sends by its `send` setting (pop-ups by
  default, everything in the bell, or nothing), edits the message of a note that grew, and keeps a second between
  messages to a chat.
- Questions, /search and /status go through the app's own API (POST /api/ai/ask and the job, GET /api/search,
  /api/watch, /api/jobs) with web.token, as the MCP server's tools do: no second way into the catalogue or the AI.
Consequences: alerts and answers pass through Telegram's servers (a bot's chats aren't end-to-end encrypted), and the
settings page says so. The bot works while pytts runs; messages sent meanwhile wait at Telegram (up to 24 hours) and
are read when it starts. Real Telegram is untested from here (no route to it): the tests' stand-ins follow the Bot
API's documented answers.

## ADR-025: Resources and flows: catalogue extensions made on first use, one engine in the API's process
Status: accepted (2026-12-02; the user: continue with the plan as proposed). Plan: research/fusion-plan-2026-12-02.md
§0, §3, §5, §7 and §8; units P1-P4 and P10-P11 (§13). P1 to P4 are built (the memo key and the flow format below as
P3 and P4 left them).
Context: Fusion takes in more than recordings (pictures, video frames, documents, mail, web pages: about 82 TB of the
user's own), makes things with models and curates datasets, on one engine. The catalogue's table list is recorded:
the SQL console lists every table and view, and the HTTP replay and the store's 11658 cases hold it, so a table made
at start-up changes recorded answers. `schema.rs` is generated from store.py ("do not edit"). The batch, replication
and the Python original must see no new triggers on their tables.
Decision:
- User data goes into the catalogue file as **extensions** (`fusion_catalogue::extend`): numbered, forward-only steps
  (`Step {version, sql, tolerate}`), the version in `meta(<key>)`, bumped after each step. A step only creates tables,
  indexes and triggers IF NOT EXISTS (triggers on its own tables), adds columns through its `columns` list, and drops
  and creates its own views; no data backfills (those are resumable jobs), no triggers on existing tables, no app SQL
  functions (`pytts_re`) in triggers or views. Writers call `ensure()` (once per connection); readers ask `present()`
  and `version()`, which never create anything, so opening the catalogue and every GET leave its table list as it
  was. A version above the binary's own is left alone (a newer build wrote it). Salvage (`dbcare::copy_rows`) makes a
  registered extension's tables in the copy when the damaged file carries its marker (the binary registers its
  extensions as it starts, every command included).
- `fusion_resources` (`meta('fusion_resources_schema')`, v1-v5, §3's SQL column for column): `resources`,
  `resource_facts`, `derivatives`, `flow_memo` and the view `resources_all` (v1); `resource_text` (v2); `resource_fts`
  and its triggers (v3: without FTS5, `meta('fusion_resources_fts')='off'` and text search falls back to LIKE);
  `collection_resources` and `generations` (v4); `kg_resource_evidence` (v5).
- A recording is a resource through a **1:1 link made when something needs it** (`resources.media_id UNIQUE REFERENCES
  media(id) ON DELETE CASCADE`, `for_media`); `resources_all` lists the recordings without one. No existing table
  changes; forgetting a recording cascades through everything that hangs from it.
- Facts are one row per (resource, source, producer); the canonical columns are recomputed from them, best source
  first: user, embedded, sidecar, fs, derived, model (a model's guess only where no source has the key).
- Files live in the **derived store**, `<home>/derived` (flows.json's `derived_dir` when set), laid out by memo key as
  `<memo[0:2]>/<memo>/<name>`, each written under a temporary name and renamed into place; the catalogue holds their
  rows. A janitor removes memo folders no derivative names. The store is rebuilt, not backed up (as ask.db).
- The **memo key** (a one-way door: changing it re-runs every cached step), one recipe, the engine's
  (`fusion_flow::memo::key`; fusion-resources calls it and keeps no copy; one golden test, in fusion-flow's memo.rs,
  its value worked out apart with Python's hashlib): the lower-case hex SHA-256 of the UTF-8 text
  `<step>|<version>|<params>|<inputs>|<shard>`, where
  - step is the step's kind and version its version in decimal;
  - params are the node's own parameters **without those equal to their schema default** (a default written out or left
    out is the same work, and a parameter added later with a default leaves old keys alone), as canonical JSON;
  - inputs is a canonical JSON object that **always** has `"@resource"`: `sha256:<hex>` of the resource's bytes, else
    `ck:<content_key>` for media too large to hash (a resource with neither isn't memoized), and for each input port
    edges fed, `json:<hex>`, the SHA-256 of that value's canonical JSON (ports bound to the resource are what
    `@resource` stands for; upstream values name content by digest, not by row ids, so keys match across copies),
    and, only for a step whose `Step::memo_extra` says something (P7, 2026-12-02; no step before says anything, so
    their keys are unchanged), `"@extra"`: `json:<hex>` of what its outputs depend on beside its params and edges,
    worked out as the item starts (the LLM steps: the provider, model and settings in force when the node leaves them
    to the app, and the digest of the text they read off the resource);
  - shard is the shard's key, last (`""` for the whole resource; `frames=000000-000255`, `i=000000-000255`).

  Canonical JSON: object keys sorted by their UTF-8 bytes, no spaces, strings escaped as serde_json escapes them,
  numbers as serde_json writes them (with `float_roundtrip`, as the app builds it). A sharded node keeps its whole key
  too, its merged values under it with the shards' keys as `parts`. A step's outputs and its `flow_memo` row are written
  in one catalogue transaction (`flow_memo.outputs`: the values, the resource they were made on and what was made there
  under the key, so a hit on another copy clones it; engine.rs's header has the shape).
- **Flow format 1** (P3's, as built; one-way doors like the memo key, since saved flows and plugins depend on them):
  triggers are strings, `resource.added`, `media.added`, `media.transcribed`, `step.done:<kind>`, `manual`,
  `schedule:every <n><s|m|h|d>` (schedules take that form only: no cron); an edge end is written `"node.port"` (an
  object `{"node", "port"}` is read too); unknown fields are ignored, so a flow a newer build wrote within format 1
  still reads; predicates are `{"op": ...}`. flows.db adds to §7's tables `items.inputs` and `items.outputs` (what an
  item was given and gave, so a retry or a restart runs on the same values without reading the memo back), the state
  `sharded`, `items_parent`, and `items_ready` with `run_id` as its third column; every query over ready, retry and
  blocked items starts with the partial index's own condition (SQLite uses a partial index only then).
- In the API a resource is `x<id>` (or the bare id) and a recording `m<media id>`, whether or not it has its link yet
  (`r` is taken by links: §13's ninth door).
- The **engine** is our own, in the API's process (fusion-flow): per-item state in `<home>/flows.db` (not backed up),
  flows as JSON files in `<home>/flows/` (backed up with the settings), concurrency classes (gpu, cpu, io, remote)
  under the worker limits, the schedule and the pause; jittered backoff (60, 300, 1800 s) by failure class, Blocked
  items re-checked, crashes counted. The watcher and the batch run exactly as now and appear as the built-in flow
  `transcription` (read-only, cloneable; its only trigger is `manual`, so the engine never runs it by itself, and a
  run by hand hands each recording to the watcher's queue: the batch isn't split up); each stage is also to be a node
  kind reusing the same Rust functions (P4 has `meta.probe`, `meta.fs`, `files.inspect`; the batch's own stages need
  sound between nodes as derived files, and wait). fusion-flow depends on no `pytts-*` or `fusion-*` crate: what it
  needs is traits (`OutputStore`, `Resources`, `Host`), which fusion-resources (engine.rs) and the app (flows.rs)
  implement; built-in steps reach the app through `Host::as_any` (a `fusion_steps::App`). flows.json can turn the
  runner off (`"enabled": false`).
Consequences: binaries without these crates (the Python original, the bridges, an older build) never touch the new
tables, and an older Fusion build sees a version above its own and skips; backups and snapshots carry the tables with
the catalogue file. New crates are `fusion-*` (rust/resources is `fusion-resources`); `pytts_*` stay the ported core's
names. The scanner, and `POST /api/resources/scan` with it, come with P10.

## ADR-026: The name is Fusion, and pytts's names keep working (R1)
Status: accepted (2026-12-02; the user: "Fusion is what we are building; pytts no longer exists"). Plan:
research/fusion-plan-2026-12-02.md §1 and §13. This is its R1, which changes nothing recorded; R2 waits for the
user's OK, since it re-records baselines.
Context: the name pytts is in the program and its home (`~/.config/pytts`, where recordings' real paths are catalogue
keys), in about 160 environment variables (every setting can be set as PYTTS_<KEY>), in the API's change header and
sign-in cookie, in what the web app keeps in the browser, in the desktop app (macOS ties Full Disk Access to its
bundle identifier), in the MCP server and its Cloudflare tunnel, and in most recorded parity cases (the command
line's help and errors, the HTTP replay's texts). Renaming everything at once would break the recordings, and the
home on the user's machine.
Decision:
- rust/config/src/brand.rs holds every name with its old one: the product, the program (`fusion`; `pytts`), the
  variables' prefix (`FUSION_`; `PYTTS_`), the home's folder, the header (`X-Fusion`; `X-Pytts`), the cookie
  (`fusion_token`; `pytts_token`), the ignore file (`.fusionignore`; `.pyttsignore`) and the backups' description
  (`fusion-backup.json`; `pytts-backup.json`). A later rename is a change there plus a legacy entry. The crates that
  don't depend on fusion-config spell out the few names they use: mcp (its name `fusion`, the tunnel `fusion-mcp`,
  else `pytts-mcp`), telegram and ml (variables), and the desktop app (`desktop-core` `pytts.rs`, a test holding it to
  brand.rs).
- One home, never moved: `brand::home` is FUSION_HOME, else PYTTS_HOME; else `~/.config/fusion` when it's there; else
  `~/.config/pytts` when it's there, used where it is; else `~/.config/fusion`, made then so the next look finds
  the same. The settings' paths, the CLI's socket path, workers.json, the desktop app and (in shell, `home_sh`) a
  node's SSH set-up all use it. Moving a home would change every real path under it, and they'd be catalogued and
  transcribed again.
- The environment: `Env::process()` holds each FUSION_X as PYTTS_X too, last, so everything that reads PYTTS_X sees
  it and the settings' "the later variable wins" makes FUSION_X win. Setting or removing PYTTS_X in an `Env` takes
  FUSION_X with it, so a value the program sets (a test's home, `--debug` for a child) can't be undone by a FUSION_X
  it was started with. The few reads straight from the process go through `brand::var`. Child processes inherit both;
  the Python original, which reads only the old names, is given each FUSION_X as PYTTS_X (`brand::legacy_twins`).
- The program is `fusion`; `pytts` is a link to it (`make app` beside it, `make install` in `~/.local/bin`, the CI's
  artifact; a one-line pytts.cmd on Windows). The command line's program name is argv\[0\]'s stem
  (`brand::invoked_as`), kept by serve's services and a restart, so run as `pytts` its help and errors read byte for
  byte as before, which is how the parity tools run it. `ports::role` knows both names.
- The guard takes X-Fusion and fusion_token beside X-Pytts and pytts_token, and still answers with the recorded
  words and sets pytts_token; the clients (the web app, Telegram, MCP, the CLI, the desktop app) send both headers.
- The web app says Fusion; what it keeps in the browser is read as `fusion.*`, else `pytts.*`, and written as
  `fusion.*` (web/src/kept.ts); its own DOM events are `fusion:*`.
- The desktop app is Fusion (productName: Fusion.app, its windows and menu bar) with the deep-link schemes `fusion`
  and `pytts`. Its bundle identifier stays `local.pytts.desktop` and its icons stay as they are.
- MCP: the server's name is `fusion`. The named tunnel is looked up as `fusion-mcp`, else `pytts-mcp`, and made as
  `fusion-mcp` only for a new set-up: renaming one would orphan its DNS route.
- Kept, as recorded, for R2: the command line's help and error texts that name pytts (when run as `fusion`, only
  the program's name in usage and `--version` changes), the server's messages, the cookie and header it emits, the
  service and launchd names, the Windows pipe, temp prefixes, the bundle identifier, and an optional `fusion home
  move`. Kept for good: the Noise prologue `pytts-node/1` (ADR-017), the default catalogue name `pytts.db`, the crates'
  `pytts_*` names (new crates are `fusion-*`), the recorded cases, tests/ and the Python original.
Consequences: a FUSION_ variable in a shell now overrides a PYTTS_ one, so the parity tools and settings_env.sh clear
both. A new install's home is `~/.config/fusion`; an existing `~/.config/pytts` stays the home. Until R2 the
program's own messages, and the server's texts the web app shows (errors, notifications), still say pytts beside the
web app's Fusion. An old checkout's `make update` knows only pytts.zip, with a pytts/ folder or none: the update that
brings this one has to come that way.

## ADR-027: Plugins: one folder, a YAML manifest, programs that read JSON and write JSON
Status: accepted (2026-12-02; the user asked for a very simple Stash-style plugin system: one folder and one YAML
manifest, nodes in any language with JSON on stdin and stdout, UI, settings and hooks; then: continue with the plan as
proposed). Plan: research/fusion-plan-2026-12-02.md §9; unit P6 (P5 for its UI).
Context: Stash's model (a folder with a YAML file; tasks and hooks run as programs; settings; UI JavaScript and CSS;
source indexes to install from) is the shape asked for. Fusion's API reaches the user's whole archive, and a plugin's
UI would otherwise run in the app's own origin.
Decision:
- A plugin is `<home>/plugins/<id>/plugin.yml` and its files: id, name, version, url, requires and a `fusion` version
  range; `nodes` (each a step kind `plugin.<id>.<node>` with typed inputs and outputs, a class and a timeout), `hooks`
  (`on:` resource.added, media.transcribed, step.done:<kind>, run.done, made.created, dataset.frozen; a `when`
  predicate), `tasks` (buttons that run a node or flow over a selection), `settings` (boolean, number, string, choice,
  secret: kept in secrets.yml), `sources` (on a schedule or as `serve` processes, emitting resources), `outputs`,
  read-only `flows` ("Duplicate to edit"), and `ui`.
- The node contract: `exec` (argv; `{dir}` is the plugin's folder) gets the job as JSON on stdin (node, resource,
  inputs, params, settings, dir, work, server) and answers on stdout `{"outputs", "facts", "files", "resources"}` or
  `{"error", "retry"}`; stderr lines are its log and `progress <0..1>` moves the bar. A non-zero exit is permanent
  unless it says retry, a timeout is transient, a missing program blocks the node. `interface: raw` (a process per
  call, the default) or `serve` (long-lived: one JSON request per stdin line, one reply per line, `{"stop": true}`).
  Files go in `work` and the engine moves them into the derived or made store: plugins never write the catalogue.
- UI: pages and panels render in `<iframe sandbox="allow-scripts allow-forms">` (never allow-same-origin) from
  `/api/plugins/{id}/ui/…` with a strict Content-Security-Policy; a host bridge answers the frame's `postMessage` calls
  only for the routes its `permissions.api` names; themes are `ui.css`, cleaned (no `@import`, no `url()` but data:);
  `ui.js` runs in the main window only once the owner turns on "Trust this plugin (full access)".
- API access goes through a token per plugin (`<home>/plugin-tokens.json`, owner-only) that the guard tries only after
  the main token fails, and only for that plugin's routes: no answer of today's changes.
- Installing: sources listed in `<home>/plugins.json` (none by default), an index in Stash's format (YAML or JSON);
  download, the sha256 checked against the index, unpacked into `plugins/.staging/<id>-<ver>/`, the manifest checked
  (types, ids, exec there, no path leaving the folder), its commands and permissions shown to the owner, renamed into
  place, its flows disabled. An update keeps the old one in `plugins/.prev/<id>/` and asks again when its permissions
  grew; uninstalling moves it to `.trash` and its outputs stay, tagged `plugin:<id>/<node>@<ver>`. For development:
  `fusion plugin new|check|run|link`.
Consequences: a plugin's programs run as the owner (it is code the owner chose to run); there is no JavaScript engine
in the binary (Stash's `interface: js` becomes node or deno through exec). The manifest and the node contract become
one-way doors once others write plugins.

## ADR-028: Make and datasets on the same engine; datasets start from the ontology
Status: accepted (2026-12-02; the user: Fusion's three jobs are taking in, making and curating datasets, and datasets
matter most; then: continue with the plan as proposed). Plan: research/fusion-plan-2026-12-02.md §2, §4 and §12;
units P7-P9 and P12.
Context: the user's method for a dataset is to build and validate an ontology and topics first (he decides, an LLM
proposes), pick topics, gather the conversations and pages, mask PII, then have an LLM write prompt and response pairs;
one dataset per area (PARA) for per-area LoRAs; exports to Hugging Face. Make generates speech, text, pictures, video
and sound from briefs, passages and answers.
Decision:
- Make is `make.*` steps on the engine (speech built in through the linked sherpa-onnx crate; ComfyUI, LLM endpoints
  and plugins as executors). Each thing made is a resource with `origin='made'` and a `generations` row
  (`fusion_resources` v4): step, executor, model, prompt, parameters, inputs as references, seed, cost, and the consent
  it relied on for a real person's voice or face. Its facts are `derived`, never a model's guesses.
- Datasets are a second catalogue extension, `fusion_datasets` (`meta('fusion_datasets_schema')`, ADR-025's
  mechanism): v1 the ontology (`onto_classes`, `onto_relations`, `onto_topics` with a PARA `area`, `onto_assign`; each
  term proposed, accepted or rejected); v2 `datasets`, `dataset_versions` (draft, building, review, frozen, failed;
  the recipe as JSON), `dataset_rows` (content-addressed by the SHA-256 of the canonical row after masking, shared
  between versions; provenance down to recordings' lines and moments, resources and claims; masked spans, never the
  originals), `dataset_members`, `dataset_exports` and `pii_rules`.
- A recipe's selection names ontology terms and walks the graph from them (1-3 hops, down to the source lines;
  resources through `kg_resource_evidence`), never files; it can be kept to an area or a collection.
- Masking: names the graph knows (people, places, organisations, their other names, voices), patterns (e-mail,
  phone, cards by Luhn, IBAN by mod-97, IPs, URLs carrying tokens, configured IDs), an optional NER model through
  fusion-ml, speaker labels as roles; `redact`, `pseudonym` (the same per dataset: an HMAC with a salt kept in
  secrets.yml) or `generalize`; `data.pii_audit` scans what a model wrote again.
- Versions: a draft can be edited (an edited row is a new row); `freeze` computes the version's digest (SHA-256 over
  the ordered row digests and splits) and makes it immutable; splits go by recording or person, so no source lands in
  two.
- Exports take frozen versions only: JSONL (a file per split), Parquet (Hugging Face's Audio and Image structs) and the
  Hub (a README card and Parquet shards through its preupload, LFS batch and ndjson commit APIs), private by default
  and refused while rows await PII review; `hf_token` in secrets.yml. Voices go into ASR or TTS clips only with their
  consent flag set.
Consequences: the row digest and freeze semantics are one-way (Hub commits reference them). Exports, made files and
flows.db can be rebuilt and stay out of backups. Paid calls run under budgets, after a dry run's preview of counts and
cost.

## ADR-029: A server that isn't answering is `<server>:down`, waited for and re-checked one item at a time
Status: accepted (2026-12-02; the user, for P7.1: "can't connect at all" becomes Blocked and recovers by itself).
Plugins and ComfyUI (P12) reuse it. Plan: research/fusion-plan-2026-12-02.md §7, §11, §12.
Context: a refused connection (Ollama not started, a GPU box asleep) was Transient: items tried again after 60, 300
and 1800 s and then failed, so a run started before its model server failed for nothing. The engine already had the
blocked state (no try counted, re-checked every 600 s each, released at once by `HookEvent::Capability`), but a
re-check per item has thousands of items each hitting a server that isn't there.
Decision:
- A step that can't make a connection at all (refused, no route, the name not found, the connect unanswered) fails
  as `StepError::blocked("<server>:down", ...)` with kind `down` and a message in plain words ("<server> isn't
  answering. These items wait and go on by themselves once it answers."), the low-level error in `detail`.
  `<server>` is the name its lane uses (`remote:<server>`): `llm:main`, `llm:<endpoint>`, `llm:<provider>@<host>`,
  then `comfyui:<name>` (P12), and a plugin's own lane. A connection made and then dropped, cut off or stalled, a
  timeout after connecting and 5xx stay Transient. fusion-reads' client tells which by ureq's error kinds (`LlmError.unreachable`,
  `llm::never_connected`), not by its words; a name that doesn't resolve is the only case read off the system's
  resolver by looking the host up again.
- The engine refines the blocked re-check for such needs (`runner::is_down`): their items get no re-check of their
  own (`RetryPolicy::next` gives none); the re-check is the server's: after 15 s, then 30, 60, 120, 240 and 300 s
  while it stays down (`RunnerConfig::down_first_s`, `down_max_s`, `retry::down_wait`), the oldest item blocked on
  it in a running run goes back to ready, the only one tried (other items of the server's lane are held blocked
  without trying it). When that item gets past the step without the same need (done, or failed or blocked for
  another reason), every item blocked on it in a running run goes back to ready at once, in one statement; when it's
  blocked on it again, the wait doubles. Waiting and re-checking count no try. Paused and cancelled runs are left
  alone: their items are neither re-checked nor let go (a run going on again re-checks at once when nothing else
  waits on that server). The wait is kept in flows.db's meta as `down:<need>` and rebuilt from the blocked items when
  missing. `HookEvent::Capability` naming the need still lets them all go at once. Every other need keeps the 600 s
  re-check per item.
- The run page shows such items as waiting for that server (not as a failure), with what to do: start it or check its
  address; no retry is needed.
Consequences: the `:down` suffix and `remote:<server>` lane naming are a convention steps and plugins must keep for
the hold and the release to find each other (a step outside a `remote:` lane still waits and is re-checked, only
its lane-mates aren't held). A proxy that answers for a server that's down (HTTPS_PROXY without the host in
NO_PROXY) looks like an HTTP error, so those items stay Transient. A memo hit or a skip of the re-checked item counts
as getting through (the server may still be down; the released items then each find out once and wait again).

## ADR-030: Datasets' one-way doors: the row and its digest, a version's digest, the pseudonyms
Status: accepted (2026-12-02; the user, through the coordinator: the first dataset is work and tech questions and
answers from his own voice, PII masked, JSON Lines first, Parquet next). Plan: research/fusion-plan-2026-12-02.md §4,
§12 and P8 in §13; ADR-028.
Context: frozen versions, their exports and (P9) Hub commits name rows and versions by digest, and a dataset's
pseudonyms must stay the same from one version to the next; all of them change if their recipes do.
Decision:
- **A row** is `{kind, input, output, data, pii}`: its kind (`pair`, ...), its input and output text (masked), `data` an
  object (the schema's other fields: `context`, the masked passage it was made from; `topics`; `judge`, `{grounded,
  useful, on_topic, score}`, integers, the score a percentage) and `pii`, every mask in it as `{field, start, end,
  type, rule, how, mask}` (positions in characters, Unicode scalar values, in the masked field; never the original).
  All five keys are always there (`data` `{}`, `pii` `[]`). **Its digest** is the lower-case hex SHA-256 of its
  canonical JSON (fusion-flow's `memo::canonical`, as the memo key's: keys sorted by their UTF-8 bytes, no spaces,
  serde_json's escapes; the same text as Python's `json.dumps(row, sort_keys=True, separators=(",", ":"),
  ensure_ascii=False)`, no floats in it). Where a row came from is kept beside it (`dataset_provenance`: resource,
  recording, lines and times, steps, models, run, flow), not in it: the same content is one row, stored once,
  shared by versions and datasets, in one split per version.
- **A version's digest** (when frozen): the SHA-256 of `fusion-dataset-version/1\n`, then one line `<row
  digest>\t<split>\n` per kept row, the lines sorted (no rows: the first line alone). The order rows came in doesn't
  count: a version frozen again, or another version with the same rows in the same splits, has the same digest.
  Freezing is refused while rows wait for review, unless the owner drops them (`drop_waiting`, recorded as decisions
  by `freeze`); a frozen version never changes (decisions on it are refused) and its digest is checked against its
  rows when it is frozen again and when it is shown.
- **Pseudonyms**: an install key, 32 random bytes kept as 64 hex characters in `<home>/datasets.key` (owner-only;
  made the first time a dataset is masked, written under another name and hard-linked into place; never in a flow, a
  row, an export, an event or a log). A dataset's key is HMAC-SHA256(install key, `fusion-datasets/v1/dataset|<slug>`);
  a slug never changes (PATCH refuses it). A pseudonym is `[<TYPE>_<6 hex>]`, the hex the first six of
  HMAC-SHA256(dataset key, `<type>|<normalized>`), the type in lower case (`person`, `place`, `org`, `email`, `phone`,
  or a rule's own word); normalized: a graph entity's `kg:<key>` (its other names and its linked voice share it), else
  `voice:<words>` or `owner:<words>`; an e-mail address in lower case (a spoken one as the written address); a phone
  number's digits with its country code (Australian `04...` as `614...`). Redacted: `[CARD]`, `[IBAN]`, `[TFN]`,
  `[ABN]`, `[SECRET]`, `[ADDRESS]`.
- **Splits** go by group: the first 8 bytes of SHA-256(`<seed>\n<group>`), big-endian, mod 10000, against the train
  and validation percentages (the rest is test); the group is the resource's content (`sha256:...`, else `ck:...`, so
  copies of a recording land together), the seed `fusion-1` unless the node says otherwise.
- **Exports** are `<home>/datasets/<slug>/v<N>/<split>.<ext>` and `manifest.json`; a JSON Lines row is `{id, split, kind,
  input, output, data, pii, source}` (`id` the row's digest; `source` the recording by id and times, the steps and
  models: never a name or a path), in digest order, so a version always gives the same bytes. Each file is written
  under another name and renamed, then read back and checked (each id from its content, the rows' version digest)
  before the export is recorded. Formats are a registry (`export::exporters`): Parquet (P8b) is an entry there.
Consequences: changing any of these makes other rows, digests or pseudonyms; a new recipe needs a new first line
(`/2`) or key label (`v2`). The install key isn't in the backups yet (the user's call: losing it changes the
pseudonyms of new versions; frozen ones keep theirs). Six hex characters can give two names of one dataset the same
pseudonym (about n²/33.5 million for n names: 3% at a thousand names).

## ADR-032: ffmpeg downloaded on first use, pinned by checksum (SB part 3)
Status: accepted (2026-12-04; the plan's SB row: "ffmpeg ... downloaded on first use pinned by checksum unless linked
in"; the owner asked threads to pick sensible defaults through 2026-12-06)
Context: Fusion still calls the outside ffmpeg program to read and convert audio and video, and a computer without it
got "install ffmpeg" advice, which breaks "nothing for the user to install". Linking FFmpeg in would make the binary
LGPL- or GPL-bound and much bigger; decoding audio in Rust (symphonia) is the next part and leaves video and the rarer
audio formats to ffmpeg anyway.
Decision: When no ffmpeg is set, on PATH, in the usual folders or on the login shell's PATH, `need_ffmpeg` downloads
one static ffmpeg for this computer into `<home>/tools/ffmpeg-6.1.1/` (fusion-reads `fetch_ffmpeg`) and uses it from
then on; `locate` reports it as "downloaded". The pins are the ffmpeg-static project's GitHub release `b6.1.1`
(FFmpeg 6.1.1) for macOS arm64 and x86_64, Linux arm64 and x86_64 and Windows x86_64, each with its size and SHA-256
(taken from the release files on 2026-12-04). The download is checked before it is unpacked, written under another
name and renamed into place; one download at a time; on macOS it is signed ad hoc. `FUSION_FFMPEG_DOWNLOAD=0` (or
`PYTTS_`) turns downloading off and brings back the old advice. ffprobe isn't downloaded: without it Fusion already
reads what `ffmpeg -i` prints. The builds are GPL FFmpeg, run as a separate program and never linked or shipped with
Fusion, so Fusion's licence is unchanged.
Consequences: A new FFmpeg is a new pin and a new folder (the old one can be deleted). The download runs the first
time something needs ffmpeg (a transcription run's preflight, Repair, export, the player's conversion) and blocks
that call for the download's length. Later: run it under the P6 OS sandbox, show progress on the System page, and an
ffprobe pin if a step needs it.
## ADR-031: The chat's shell runs in a microsandbox microVM; Fusion's tools are commands in it
Status: accepted (2026-12-04; the owner: "Use microsandboxes they have rust sdk", and the tools as CLIs whose
arguments become the call's parameters). Built behind the `sandbox` feature, off by default until it has run on the
owner's Mac.
Context: the Ask chat wanted a real shell bound to a conversation's folders. `run_command` (read-only built-ins, no
process) stays; a real shell needs isolation from the computer. NVIDIA OpenShell was looked at and left as a design
reference (it needs Docker, Podman or a VM).
Decision:
- **Runtime:** the `microsandbox` crate (0.8.4, Apache-2.0; `default-features = false`, `local`, `net`,
  `download-binaries`), linked in. On first use it installs its runtime (`msb` and libkrunfw) with
  `setup::ensure_runtime` (release download, verified) and pulls the image `alpine:3.22`: runtime assets fetched on
  first use, as non-negotiable 1 allows, kept in microsandbox's own folder (`~/.microsandbox`). It needs KVM
  (Linux), Apple Silicon (macOS) or WHP (Windows, preview); without them `bash` says why and the other tools work.
- **Shape:** one VM per conversation and mount set, named `fusion-chat-<chat id>-<8 hex of the mounts>`; 1 CPU,
  512 MiB, no network; mounts as HANDOFF 2026-12-04 says (the conversation's own folders, read-only by default; the
  attachments read-only; `/fusion` the bridge). Fusion's home is never mounted beyond the conversation's own
  `ask-chats/<id>/sandbox`.
- **Commands:** `fusion <tool> [words] [--option value]` and a wrapper per tool; the bridge is files on `/fusion`
  (`rpc/<id>.req` NUL-separated argv, `<id>.res` exit code then text). These names and that layout are what scripts
  in a conversation's sandbox would rely on: changing them is a new ADR.
Consequences: the build with the feature pulls a large tree (sea-orm and sqlx with SQLite for microsandbox's own
state, the libkrun VMM crates); the binary grows, so it stays a feature until it's measured. The VM's state is
microsandbox's, outside Fusion's catalogue (it holds nothing of the owner's beyond what the person put in the VM's
disk). Secret-looking files inside a mounted folder are visible in the VM (unlike `read_file`): the person chooses
the folders, and nothing leaves the VM except through the model's own reply.

## ADR-033: Node roles: nine names, and what the core keeps from each
Status: accepted (2026-12-04, unit RL; the names and the rule "the core handles each role's output" are the owner's
decision of 2026-12-03, MEMORY.md and the plan's §0). Numbered 033 because open pull requests already use 031 and 032.
Context: `Role` was source, step, sink and control: only a colour on the canvas. Plugins (P6) and resource pages
(P16) need the core to know what a node's results are, so a plugin's results show up in search and the analysis view
without UI code, and a new node needs no core change.
Decision:
- `Role` is source, meta, derive, extract, make, dataset, output, control or query (`fusion_flow::Role`), spelled so
  in the API, in plugin manifests (`nodes[].role`, required) and in `fusion plugin new --role`. `step` and `sink`
  are still read, as derive and output. Saved flows name a step's kind, never its role, so none changes.
- What the core keeps besides values (`Role::writes`): source: facts, derived files, text, found resources; meta:
  facts; derive: facts, derived files, found resources; extract: facts, derived files, text; make: facts, derived
  files, made things; dataset: facts; output, control, query: nothing. A step that writes more fails its item for
  good (kind `role`) with a message naming what it wrote. Checked in the engine, after the ports check.
- A make node's made things without an executor are marked `step:<kind>@<version>`; a make plugin's reply files
  become made things (`plugin:<id>/<node>`, with the node's params), not derived files.
- An output node can't be memoized (a spec problem), and gets an idempotency key that is the same on every attempt
  of its item (`StepCtx::idempotency_key`: SHA-256 over run, node, item and shard; 32 hex), handed to plugins as the
  job's `idempotency_key`. Using it for `http.request` is P7.2's.
- A plugin node's memo default follows its role: off for source, output, control and query.
- (28 Dec 2026) A dataset node keeps derived files too: the picture beside a row of questions about it
  (`data.image_qa`), which the check above had refused since the node was made. Nothing that was allowed is refused.
Consequences: the nine names and the `writes` table become one-way doors once others write plugins (§0's list).
Built-in steps' roles are pinned by `steps::tests::roles`; a new step adds its line there.


## ADR-034: Fine-tuning the embedding model: a linear adapter on its own vectors, trained in the binary
Status: accepted (2026-12-04; the owner: "letting a user fine-tune the embedding model for similarity ... hot or not
... adapter, like existing model, and then even publish to Hugging Face"; the first end-to-end use case, MEMORY.md
Ideas 1). Numbered 034 because SB's and RL's open pull requests hold 032 and 033.
Context: search by meaning embeds passages with one model (local fastembed MiniLM by default, an AI provider's when
set) and keeps the vectors in `<home>/lancedb/vectors.db`. Fine-tuning the transformer itself needs PyTorch-style
training of a quantized ONNX model (not possible in the binary) or an outside runtime. The owner's answers ("are
these two similar?") are few: hundreds, not millions.
Decision:
- **What's trained:** an adapter on the model's unit vectors, `y = W x` then unit length again, `W = I + D`, `D`
  starting at zero (an untrained adapter is the model as it was). Trained in the binary with candle (already in it for
  the PyTorch models), CPU, full batch, AdamW; the loss CoSENT over the answers, in-batch negatives (InfoNCE) for the
  similar ones with the owner's "not similar" answers as hard negatives, and `μ ‖D‖²` pulling to the model as it
  was. Works for any embedding model (local or an AI provider's), never re-embeds the archive, and trains in seconds.
- **Answers:** the `fusion_tune` catalogue extension (`tune_pairs`, `tune_labels`, `tune_adapters`,
  `tune_topic_vectors`), made by writers only. A pair keeps both sides' text and the base model's vectors as they
  were when picked. Answers: similar (1), not similar (0), skipped (-1); by the owner or the graph (a free label: the
  graph found the thing in the passage's lines, counted at 0.3 and never held out). Pairs are picked by active
  learning: uncertain (near the threshold the answers give), near (closest passages of other recordings: hard
  negatives), topic (the graph's things with DBpedia's descriptions, the ontology's topics, the graph's groups),
  random.
- **Judged on answers it never saw:** the owner's answers split by anchor, SHA-256 of `fusion-tune/1\n<anchor>` mod
  100: under 20 test (held out), under 30 val (picks the training step), else train. The report: pairs' AUC and best
  accuracy, and retrieval (each held-out similar pair's match among the held-out matches and 500 index passages no
  answer names): recall at 1, 5, 10 and MRR, before and after. Training needs 8 similar and 8 not similar answers
  in train and 2 similar held out, and says how many more otherwise.
- **The user decides:** training switches nothing. `POST /api/tune/adapters/{name}/use` copies the index's vectors of
  the base model through the adapter under the model id `<base>+<name>` (with `rag_index`'s rows), then writes
  `<home>/tune/active.json` (`{base, adapter}`); search by meaning, the Ask chat and collections' indexes use that id
  and put queries through the adapter (`rag::set_adapter`, registered by fusion-tune). `none` switches back and
  removes the copies; the base model's vectors are never touched.
- **Files:** `<home>/tune/adapters/<name>/adapter.safetensors` (one float32 tensor `weight`, `[dim, dim]`, the layout
  of a bias-free linear layer, so a sentence-transformers `Dense` module reads it as it is) and `adapter.json`
  (`format: "fusion-embed-adapter/1"`, name, base, dim, answers, report, training). Names: 1-40 of a-z, 0-9 and
  dashes; `none` is reserved.
Consequences: one-way doors are the adapted model id shape (`<base>+<name>`), the adapter file format and the split
recipe (a new recipe needs `/2`). A linear adapter can't learn what the model never encoded (words it doesn't know);
fine-tuning the transformer itself (LoRA) is the next step, run in the sandbox or on remote compute (plugins). While
an adapter is in use, recordings indexed are kept only under the adapted id; switching back indexes them again
under the base model when the index is next built.

Amended 2026-12-04 (pieces two and three). **Labelling:** Label Studio 1.23.2, the official image pinned by digest
(`heartexlabs/label-studio@sha256:afcc516a…`), either one the owner runs (address and legacy token) or, with the
`sandbox` feature, one Fusion starts in a microsandbox VM: 2 CPUs, 2 GiB, no egress, the guest's 8080 on a free local
port, `<home>/tune/label-studio` as its data, a generated admin login and token kept in
`<home>/tune/label-studio.json` (0600). Fusion makes one project, "Fusion: similar?", with two Text tags and Choices
"Similar" (1) and "Not similar" (2); a task is a pair (`pair_id` in its data), the newest annotation wins, a
cancelled one is a skip, and an answer given through Fusion's API is never overwritten by Label Studio. **Hub:**
`POST /api/tune/adapters/{name}/publish` uses the Hub's own HTTP API (whoami, repos/create, preupload, the LFS batch
API, one NDJSON commit), private unless `private: false`, to `<user>/fusion-<name>` unless `repo` is given; it sends
`adapter.safetensors`, `adapter.json` and a model card (`base_model` and the before-and-after table) and never the
answers. The token comes from `<home>/tune/hub.json` (0600) or `HF_TOKEN`, and is never returned or logged. One-way
doors added: the Label Studio project title and labelling config (projects already made keep them), and the
published repository layout.

## ADR-035: Exactly-once commits: a commit ledger in the catalogue, and the idempotency key on HTTP requests
Status: accepted (2026-12-04, unit P7.2). Numbered 035 because open pull requests use 032 and 034.
Context: an item's outputs go to the catalogue in one transaction, then flows.db marks the item done in another
(two SQLite files can't commit together). An app that stopped between the two ran the item again at the next start
and wrote its derivatives, facts, text and found resources a second time (a re-run of a model could also disagree
with what was kept). And an output node's side effects outside Fusion (`http.request`) were at-least-once.
Decision:
- **Ledger:** fusion_resources schema v6 adds `flow_commits(run, item, node, resource_id, vals, memo, children, at)`,
  primary key (run, item), written by `CatalogueOutputs::commit` in the same transaction as each commit's outputs
  (`vals`: the values when the step ran, NULL for a memo hit; `children`: the child resource ids). A commit for a
  (run, item) the ledger has writes nothing (its files aren't moved; the engine clears its work folder) and returns
  the recorded children. Rows go after 30 days.
- **Engine:** `OutputStore::landed(&[(RunId, item)])` (default: none) is asked at start for the items left running;
  one whose commit landed with values is marked done with them (no crash counted, not run again), its children enter
  the run and the nodes after it are made, through the same path as a commit the engine heard back from. A memo hit,
  or a store that can't say, runs again and the ledger keeps the catalogue from writing twice.
- **HTTP:** `http.request` sends the item's `StepCtx::idempotency_key` (ADR-033: the same on every try of an item,
  another for another run) on POST, PUT, PATCH and DELETE, in the header the new param `idempotency_header` names
  (default `Idempotency-Key`, as the IETF httpapi draft and payment APIs spell it; empty: none). A header of that name
  in the node's own headers wins.
Consequences: the table is internal (nothing outside the engine reads it, and every row is disposable after the
next start), so it isn't a one-way door: a later build may drop or reshape it in a new step. The key's recipe is
ADR-033's. Values-only items (no memo, nothing for the catalogue) have no ledger row and run again after a crash,
which writes nothing; their side effects outside Fusion rely on the key.

## ADR-036: Plugins run: WebAssembly nodes in the binary's sandbox; outside programs only once allowed
Status: accepted (2026-12-04, unit P6 part 1; the owner's rules: one binary, plugins WebAssembly by default, outside
programs an opt-in, cloud services only as plugins). Builds on ADR-027 (the plugin shape) and ADR-033 (roles).
Context: the engine had the node contract (`fusion_flow::contract`) and the manifest's node shape, but nothing ran a
plugin. A plugin must run the same on macOS, Linux and Windows with nothing installed, and must not reach the user's
archive, keys or network unless it says so and the owner agrees.
Decision:
- **A node runs a WebAssembly module or a program.** `nodes[].wasm: <file in the plugin's folder>` (the default, and
  what `fusion plugin new` writes) or `nodes[].exec: [argv]`, exactly one. A module is a WASI preview 1 command:
  the job on stdin, the reply on stdout, stderr its log; any language that builds one works.
- **The WebAssembly sandbox is wasmtime inside the binary** (crate fusion-plugins). A module sees `/work` (its work
  folder, read-write), `/plugin` (its folder, read-only) and `/input` (the item's file, hard-linked or copied in for
  the call, read-only); the job's `work`, `dir` and `resource.path` name those. No network, no environment, one
  argument. A time cap (`timeout_s`, 60 s) and a memory cap (`memory_mb`, 1024) per call; cancelling an item stops it
  at once (epoch interruption). Replies up to 16 MiB.
- **Outside programs are opt-in per plugin**: `fusion plugin allow <id>` or `POST /api/plugins/{id}/allow`; until
  then their items wait, blocked on `plugin:<id>:programs`. They run as the owner with an emptied environment
  (PATH, HOME, LANG, TMPDIR); no OS sandbox yet.
- **Long remote jobs**: a reply `{"pending": true, "checkpoint": {...}, "retry_after_s": N}` makes the item wait N s
  (at least 1) and call again with the checkpoint, without counting a failed try (`FailureClass::Pending`); past
  the node's `max_wait_s` (a day) it fails. The engine keeps `{since, polls, state}` as the item's checkpoint and
  hands the program only `state`.
- **Where plugins live**: `<home>/plugins/<id>/` (dot folders skipped) and folders linked in `<home>/plugins.json`
  (`links`, `allow_programs`, `settings`). A second plugin with a taken id is refused. Plugins are read when the flow
  runner starts; their nodes are `plugin.<id>.<node>` steps beside the built-in ones.
- **Secrets** (settings of type `secret`) live in `<home>/plugin-secrets.json`, owner-only (0600), not secrets.yml as
  §9 first said: secrets.yml is the app's own settings file, read with the original's rules, and plugin keys would
  sit among them. They go to the plugin only in its job's `settings`; any secret value a plugin says back (its error,
  its log) is blanked out (`•••`).
- **manifest keys added** (one-way once others write plugins): `wasm`, `memory_mb`, `max_wait_s`; ports may be
  written as a map (`{image: Image}`) as §9's examples do.
Consequences: wasmtime (Apache-2.0 WITH LLVM-exception) adds Cranelift to the binary (several MB). Not yet: host
functions for network calls to `permissions.network` hosts (so a WebAssembly cloud plugin can't call out yet; an
allowed program can), hooks, tasks, UI frames and themes, installing from an index (sha256, staging, `.prev`), scoped
API tokens, the OS sandbox for programs, live progress from a module (read when it ends). Settings changes and new
plugins take effect at the runner's next start; an allow takes effect at once.

## ADR-037: Plugins part 2: calls out through the host, hooks as flows, installing with the owner's approval
Status: accepted (2026-12-04, unit P6 part 2). Builds on ADR-027 and ADR-036.
Decision:
- **Calls out.** A WebAssembly module imports `fusion.http(req_ptr, req_len) -> len` and `fusion.http_read(dst,
  cap) -> n`: the request and the reply are JSON (`{method, url, headers, body | body_base64}`; `{status, headers,
  body | body_base64}` or `{status: 0, error, refused}`). The host calls only the hosts the plugin's
  `permissions.network` lists (exact, or `*.domain` for its subdomains), HTTPS only (plain HTTP only to a declared
  `localhost` or `127.0.0.1`), no redirects followed (each next call is checked again), 30 s and 16 MiB a call, 1000
  calls a job. The import names and JSON shapes are a one-way door once others write plugins.
- **Hooks are flows.** Each `hooks[]` entry (`on`: flow triggers; `when`: a predicate; `run`: a node; `params`)
  becomes the flow `plugin-<id>-<n>` of one node, put in the runner at its start, **off** until the owner turns the
  plugin's hooks on (`plugins.json` `hooks_on`; `fusion plugin hooks <id>`, `POST /api/plugins/{id}/hooks`, or the
  page). No new event system: the flow triggers that exist are the events (§9's `run.done`, `made.created`,
  `dataset.frozen` wait for triggers of their own). A bare `on:` key reads as YAML 1.1's `true` with PyYAML's rules;
  both spellings are taken.
- **Installing.** `plugins.json` `sources` (none by default): https URLs or folders on this computer, each an index in
  Stash's format. A zip is checked against the index's sha256, unpacked into `plugins/.staging/` (no path leaving
  it, no links, 512 MiB at most), checked, and goes into `plugins/<id>/` only once the owner approves what it asks
  for (hosts, programs, hooks): always for a new plugin, again for an update only when it asks for more. The old
  version is kept in `plugins/.prev/<id>/`. `POST /api/plugins/install` answers 409 with what it asks for until
  `approve: true`. Uninstalling moves it to `.trash` and turns its hooks and programs off.
- **Settings › Plugins** lists them, their nodes and asks, the programs and hooks switches, settings (secrets as
  password fields, never shown back), remove, and install from the sources.
Consequences: a new or updated plugin, a setting and a removal take effect at the runner's next start (its catalogue
is fixed at start); the switches take effect at once. Still to come: plugin UI frames and themes with the bridge,
scoped API tokens, the OS sandbox for programs, triggers for run.done/made.created/dataset.frozen.

## ADR-038: Fine-tuning the speech model: LoRA on the owner's whisper.cpp model, trained in a VM, merged in the binary
Status: accepted (2026-12-04, unit FT-S; the owner: "then comes the fine-tuning of the whisper model as well ... by
integrating APIs from AWS ... RunPod", and "whatever of these tools have containers or open source, we will
integrate them instead of building everything ourselves").
Context: Fusion transcribes with whisper.cpp linked in (whisper-rs) from a ggml model file the owner picks (his are
his own fine-tunes, quantized: q5_0, q8_0), not a Hugging Face checkpoint. Training whisper needs PyTorch-style
autograd over a 40 M to 1.5 B parameter transformer: not something to write again in Rust, and Python can't ship in
the binary. The labels already exist: every line the owner (or the chat's fixing tools, ADR-031) corrected is in
`edits`, its first `old` being what whisper wrote.
Decision:
- **Data:** a line is corrected when its words now differ from the first `old` of its text edits (so an undone
  correction doesn't count). Clips are cut with ffmpeg (Fusion's own on first use, ADR-032) from `t0 - 0.15 s` to
  `t1 + 0.15 s`, 16 kHz mono WAV; lines over 30 s or under 0.3 s are left out. Half as many lines left as heard, from
  the same recordings, go in too (replay, so the model keeps what it got right). Split by recording, never by line:
  SHA-256 of `fusion-speech-split:<content key>` mod 100, under 15 test, under 25 validation, else train; when the
  test split has under 10 corrected lines, recordings nearest it move in (said in the manifest). Training needs 30
  corrected lines to learn from and 10 to judge by. Layout: Hugging Face `audiofolder` (`<split>/metadata.jsonl`).
- **The base handed over:** the owner's ggml file read in the binary (`speech::ggml`), its weights dequantized with
  candle and written as `safetensors` with Hugging Face's names (whisper.cpp's `convert-h5-to-ggml.py` map, reversed),
  2-d and up as f16, with `fusion-base.json` (the sizes, and the `openai/whisper-*` repository whose tokenizer
  matches: by mels, layers and vocabulary). Made once per model file under `<home>/tune/speech/base/<key>`.
- **Training:** `train.py` (shipped in the binary as text) with transformers 5.26.0 and PEFT 0.22.0, every package
  pinned (`requirements.txt`), torch 2.15.0 CPU wheels. LoRA (rank 16, alpha 32) on the decoder's attention,
  cross-attention and MLP by default, the encoder frozen and run once per clip (so a CPU in a VM can do it); `all`
  adds the encoder (for a GPU). AdamW, warm-up then linear decay, the epoch with the lowest validation loss kept.
  Where: (a) a microsandbox VM (`sandbox` feature): `python:3.12-slim-bookworm` pinned by index digest, the run's
  folder at `/job`, the base read-only at `/base`, `/venv` and `/cache` kept between runs, egress only to PyPI,
  PyTorch's wheels and Hugging Face on 443 (packages and the tokenizer: no clip or word leaves); (b) a bundle: the
  same folder, `python train.py --job .` on any computer with a GPU, `out/` copied back and imported. Remote compute
  plugins (RunPod, AWS) will run (b) for the owner later.
- **Back into whisper.cpp, in the binary:** PEFT's `adapter_model.safetensors` read, each pair's `scale · B · A`
  added to its weight, re-quantized to the type that weight had (candle's ggml quantizers); every other tensor, the
  header, the mel filters and the vocabulary copied byte for byte. So the model stays the owner's (his roman-Urdu
  tuning, his quantization) and loads wherever his did.
- **Judged:** the test clips transcribed by the binary's own whisper.cpp with the owner's settings (language,
  threads, beam, whisper_args), the base and the new model: word error rate and character error rate on corrected
  lines, and the rate of change on lines left as heard (drift). `report.json` keeps up to 8 changed lines as
  examples (local only).
- **The user decides:** nothing switches after training. `POST /api/tune/speech/models/{name}/use` sets the `model`
  setting to `<home>/tune/speech/models/<name>/model.bin` and keeps the setting it replaced in
  `<home>/tune/speech/active.json`; `none` puts it back. A new run always trains on the owner's model, never on a
  fine-tuned one. Takes effect for recordings transcribed next.
- **Hub:** `POST …/publish` sends the PEFT adapter (`adapter_model.safetensors`, `adapter_config.json`) and a card
  with the numbers, private by default; the merged ggml only with `with_model: true`. Never the clips or the words.
Consequences: one-way doors are the split recipe (`fusion-speech-split:`; a new one needs a new prefix), the job
folder's `job.json` format (`fusion-speech-job/1`) and the folders under `<home>/tune/speech`. A VM has no GPU: the
owner's large-v3 on a CPU trains the decoder in tens of minutes to hours for a few hundred lines; the bundle or a
remote plugin is the fast path. The VM downloads about 1 GB of Python packages the first time.

Amended 2026-12-07 (passages picked from Search): the owner asked to tick transcript lines in Search results and
add them to the speech dataset, checking (and changing) their words first, and optionally the transcript too.
- **Kept** in `<home>/tune/speech/picked.json` (`fusion-speech-picked/1`), one entry a line, id `<media_id>-<idx>`:
  the clip's times, the words to learn and what whisper heard, as they were when picked (so a recording transcribed
  again still gives the same clip). A file, not a catalogue table: it is the dataset's own list, like `active.json`.
- **In the dataset** as kind `picked` beside `corrected` and `as_heard`; both `corrected` and `picked` count toward
  the minimums and are judged in the WER (the lines the owner vouched for). A line both corrected and picked is in
  once, as picked. `counts` gain `picked`. The split recipe is unchanged.
- **Clip edges** are the line's own times (whisper.cpp keeps no word timings in the catalogue); the API takes `t0`
  and `t1` to trim one. A passage is one line; joining neighbours is left for later.
- **The transcript** changes only with `fix_transcript: true` (an ordinary `hand` edit in its history, logged as
  the recording page's edits are). Removing a passage never touches the transcript.
- Routes: `GET|POST /api/tune/speech/picked`, `PATCH|DELETE /api/tune/speech/picked/{id}`. One-way doors: the file
  name and format, and the kind name `picked` in exported `metadata.jsonl` (chosen by the thread; owner to confirm).
## ADR-039: The local storage limit: what counts, how room is made, and offloading to the default store (unit ST)
Status: accepted (2026-12-04, unit ST, asked for by the owner).
Context: the owner wants a maximum for local storage, the databases aside: at the limit Fusion stops transcribing
with an error, or better, with remote storage through rclone the local copy acts as a cache that never grows past
the limit. Fusion already had an rclone mirror for remote recordings (remote_cache_gb, least recently used out), a
streaming cache (vfs_cache_gb) and a default store (archive_store) every transcribed recording is copied to.
Decision:
- **Setting:** `<home>/storage.json` (`local_gb`, 0 or missing: no limit; `offload`, default true; `pinned`, memo keys
  never offloaded), set from Storage › Local storage or `PUT /api/storage/local`. Its own file, like flows.json, so
  the settings table (recorded from the original app) and its parity don't move. No file: nothing changes.
- **What counts:** the mirror, the derived and made stores (flows.json's `derived_dir`, `made_dir`), the streaming
  cache, datasets, tune and the node inbox. Not counted: the catalogue and every other database, the search indexes
  (lancedb), the models and downloaded programs, settings and logs. The user's own recording folders aren't Fusion's
  storage: they're never counted or touched.
- **Making room** (`fusion_reads::budget::make_room`), in this order, least recently used first (access or change
  time, whichever is later): the mirror's files are dropped (their remote has them); then, with a default store set
  and offloading on, derived and made files are copied to `<store>/.fusion/offload/<part>/<path below the part>` with
  `rclone copyto` (rclone checks the copy) and dropped here, leaving `.<name>.remote` beside them (JSON: remote,
  size, mtime). Never: files used in the last ten minutes, files the caller keeps, pinned memo folders, the parts
  that are only counted. The streaming cache is held by rclone itself, to a tenth of the limit when one is set.
- **Fetching back:** a derivative's file that's gone but has `.<name>.remote` is fetched back when it's read
  (`GET /api/resources/{id}/derivatives/{did}/file`), room made for it first; a file brought back and unchanged is
  dropped again later without a second upload.
- **Where work stops** when room can't be made (error kind StorageFull, HTTP 507, a message that says what's full
  and what to do): a transcription run's preflight and each file a run takes (the run halts, the files left stay for
  the next run); the watcher's fetch of a remote recording (left for later, said once per pass); a flow's commit of
  files (the step fails with the message).
Consequences: `storage.json`'s keys, the `.fusion/offload/...` layout and the `.remote` sidecars are formats later
builds must keep reading; they're new and only written once a limit is set, so they can still change with an upgrade
step before they're relied on. A memo folder the janitor removes takes its sidecar with it and leaves the store's
copy behind (refine later: sweep the store's offload folder). rclone remote secrets stay in rclone.conf until the
OS keychain work lands; this unit reads no secrets.
Amended (2026-12-04, ST part 2): the streaming cache is dropped too, but only while no `rclone serve` runs (rclone
holds it within its own size meanwhile). Datasets' exports and fine-tuning's models, adapters and runs are offloaded
like derived files, files of 1 MB and up only (their lists and settings stay), never the whisper model the settings
name or the adapter and speech model in use (`tune/active.json`, `tune/speech/active.json`); they come back when a
dataset's export is exported or downloaded, a model, adapter or run is used, published or imported, or a run's
preflight opens the model (`budget::ensure`). `pinned` also takes folders below the home in datasets/ or tune/;
Storage › Local storage lists the biggest items (`GET /api/storage/local/items`) with a Pin button
(`PUT /api/storage/local/pin`), and pinning brings an item back at once. Only the node inbox is never moved.
Amended again (2026-12-04, ST part 3, the owner's ask: stream everything, always through a bounded cache): opening
or playing anything streams it with byte ranges; nothing is copied back whole first. `GET /api/resources/{id}/file`
serves a resource's own file (a recording: 307 to `/api/files/{mid}/audio`; a file here as it is; `remote:path`
through `rclone serve http --vfs-cache-mode full`), and a derivative moved to the default store streams from there
the same way. rclone's VFS cache is the cache: what's read is kept, in 16 MB chunks, and with a local limit set it
gets what the limit leaves after everything else (at least a tenth of the limit) and no age limit (a year), so a thing
played once stays until the limit is reached and then the least recently used goes. rclone, not Fusion, does the
caching and its eviction; Fusion sets its size when it starts it. A union remote over local folders isn't needed:
files here are already served directly with ranges.
Amended 2026-12-27 (leftovers and the inbox): every upload is written down first in `<home>/offloaded.txt` (one address a
line; the notes beside moved files are added when it's first read). Storage › Local storage › Find leftover copies lists
the copies in `.fusion/offload/` that this record names and nothing here points to: no file, no `.remote` note, no row
naming the file or its step's result, and for datasets and models no folder. They're deleted only when the owner presses
Delete, and looked for again first. Copies not in the record are counted and never deleted, because several computers may
share a store and a copy doesn't say whose it is. If the store or the catalogue can't be read, nothing is listed. The
node inbox now moves too, last, and only recordings the catalogue has transcribed; when the default store already has the
same copy of a recording (`copies`), the note points there and nothing is uploaded twice.

Amended 2026-12-04 (rclone's secrets, with ADR-042): rclone keeps its remotes' passwords and tokens in rclone.conf,
only obscured (reversible). When the home keeps its secrets in the OS store, Fusion's own rclone.conf is encrypted
with rclone's config encryption (`rclone config encryption set`, the new password on stdin), and that password is
kept as `rclone-pass` in the store (one of `vault::FILES`). Every rclone Fusion starts gets it in
`RCLONE_CONFIG_PASS` (with `RCLONE_ASK_PASSWORD=false`), never on a command line. rclone writes refreshed tokens
back into the encrypted file itself. A config the user pointed `rclone_config` at is theirs and is never encrypted.
Reversible: `fusion secrets file` writes `rclone-pass` back to the disk, where it still opens the config, and
`rclone config encryption remove` makes the file plain again. A config left encrypted without its password (the
store wiped) can't be read: Storage says so, and the remotes are added again.


## ADR-040: The Python node: CPython for WASI, downloaded once and pinned, run in the plugins' sandbox once approved
Status: accepted (2026-12-04, unit P6b; plan §13 and §0 2026-12-03: "CPython built for WASI runs in the binary's
WebAssembly runtime, downloaded once like a model. Pure Python only. The sandbox is the same on every OS."). Numbered
040 after ADR-038 (speech fine-tuning) and ADR-039 (storage limit). Builds on ADR-036.
Decision:
- **The runtime:** CPython 3.12.0 for WASI (wasm32-wasi preview 1) as built by VMware Labs' WebAssembly Language
  Runtimes (CPython under the PSF licence; the build Apache-2.0), with the standard library inside the module
  (wasi-vfs). It is fetched once, on the first run of a Python node (or `fusion python fetch`, or the Download button),
  from the npm registry's immutable archive `@antonz/python-wasi@3.12.0` (GitHub release files don't reach every
  network), and kept only if the archive's size and SHA-256 and the module's size and SHA-256 both match the pins in
  `rust/plugins/src/python.rs`. It lives in `<home>/runtimes/python-3.12.0/python.wasm`; a new pin is a new folder.
  `python.json` `"download": false` turns the download off (the node then waits, blocked on `python-3.12.0`).
- **Compiled once:** the module is compiled with Cranelift on first use (seconds) and its compiled form written beside
  it (`python-<engine hash>.cwasm`), loaded with `Module::deserialize_file` on later starts when the engine's
  compatibility hash matches. That file is trusted as Fusion's own (it is in the owner's home; anyone who can write
  there can replace the binary too).
- **The sandbox** is ADR-036's: wasmtime, WASI preview 1, its own engine with fuel on. The code sees `/code` (its
  `main.py` and the runner, read-only), `/work` (its work folder), `/input` (the item's file, read-only) and
  `/packages` (`<home>/python/packages`, read-only, when there): no other folder, no sockets (preview 1 has none), no
  environment, no settings or secrets in its job. Caps per node: `timeout_s` (60), `memory_mb` (512) and `cpu`
  (billions of WebAssembly instructions, 200; fuel). The escape tests run the real runtime.
- **The contract** is the plugins' (JSON in, JSON out, a work folder): the code defines `run(job)` or sets `result`;
  a dict made only of reply keys is the reply, anything else is the `out` value; `print` goes to the log. The step is
  `code.python` (role extract; inputs `input` Any and `resource`; output `out` Any), with `code` or `file`.
- **Approval:** code runs only once the owner approved its SHA-256 (`<home>/python.json` `approved`). Code saved
  from the canvas (`PUT /api/flows/{id}`) and code the owner runs directly (`fusion python run`, `POST
  /api/python/run`) are approved as they go; any other arrival (a flow file put in the flows folder, a plugin's hook,
  a `file` param whose file changed) waits, blocked on `python:<first 12 of the hash>`, listed with its first lines
  under Settings › Plugins › Python and `fusion python` until approved (its items go on at once) or refused.
- **Memo key:** the node's params (so inline code) plus `memo_extra`: the runtime's version and checksum, the code's
  hash (so a `file`'s text) and a digest of the packages folder (paths, sizes, times).
Consequences: pure Python only: no numpy or other compiled extensions, no pip; packages are copied into
`<home>/python/packages` by hand for now. No network from Python: a flow sends with `http.request` after it (calls
through the host's `fusion.http` need a CPython built with that import: later). Typed ports per node (the code
declaring its outputs) and a code editor on the canvas come later. The same results on macOS and Windows follow from
the sandbox being the same; only Linux has run the tests so far.
## ADR-041: Training on a rented GPU through compute plugins (RunPod, AWS SageMaker)
Status: accepted (2026-12-04, unit FT-R; the owner's ask: "using APIs from AWS, RunPod and new labs"). Builds on
ADR-036, ADR-037 and ADR-038.
Decision:
- **Cloud compute is a plugin, never core.** A compute plugin is an ordinary P6 plugin whose node is in the group
  `compute/train` (no new manifest key). Fusion finds them with `Plugins::in_group` and calls the node itself, outside
  a flow (`Plugins::call_node`: its settings and secrets as a flow's job gets them, secrets blanked out of replies).
  Two ship in the repo, as WebAssembly in Fusion's sandbox: `rust/plugins/compute/runpod` and
  `rust/plugins/compute/aws`, sharing `rust/plugins/compute/kit` (the job and reply, calls out, AWS Signature V4).
  `make plugins` builds and links them; nothing is linked or turned on by default.
- **The contract** (a one-way door once others write compute plugins): `params.action` is `start`, `poll` (with the
  last checkpoint) or `stop`; `params.bundle` is a tar in the node's work folder holding `job/` (the run's folder),
  `base/` (the owner's model as safetensors) and `remote.sh`; `params.command` (`sh remote.sh`) runs in the unpacked
  bundle on a Linux computer with an NVIDIA GPU and Python 3.12, with `FUSION_RESULT` (where to write the result
  tar) and `FUSION_MAX_SECONDS` set. The node answers P6's `pending` (`checkpoint.message` is shown) until it has
  saved the result in its work folder: `outputs.result`, a tar of `out/` or a tar(.gz) holding `out.tar`;
  `facts.warning` says what it couldn't clean up. A plugin removes what it made (pod, volume, uploaded files).
- **Large files don't pass through a module.** `fusion.http` takes `body_file` (a work-folder file streamed as the
  body, with its length) and `save_to` (a 2xx answer streamed into a work-folder file through `.part`); such a call
  may take 6 hours and 64 GiB; paths outside the work folder are refused. Additive to ADR-037's shapes.
- **RunPod (REST API v2; v1 retired in November 2026):** a network volume made for the run in a data center with the
  S3 API, the job uploaded there (`s3api-<dc>.runpod.io`, SigV4, unsigned body), a GPU pod mounting it at
  `/runpod-volume` that runs the command, writes `out.tar` to the volume and then deletes itself with its pod key
  (when RunPod lets it); Fusion polls for `out.tar`, downloads it, deletes the pod, the files and the volume. A pod
  that ends without a result, or runs past `max_hours` + 30 min, is removed and the run fails. Keys: an API key and
  an S3 API key (two secrets RunPod issues separately).
- **AWS:** the job uploaded to the owner's bucket, then a SageMaker training job (`ContainerEntrypoint` bash, the
  input channel `job`, `/opt/ml/model/out.tar` as its model, `MaxRuntimeInSeconds` from `max_hours`, spot optional)
  in the owner's role; SageMaker stops the instance itself. Fusion downloads `model.tar.gz`, then deletes the input
  and the output from the bucket. The default image is AWS's PyTorch training image (py312, CUDA), a setting.
- **One limit:** a single upload, so a job over 5 GB is refused with what to do (no multipart yet).
- **In Fusion:** `where: plugin:<id>` on `POST /api/tune/speech/train` (the installed ones are `places` in `GET
  /api/tune/speech`; the page shows a "Train on <name>" button each). The run is packed into `remote/job.tar`, the
  checkpoint kept in `remote/checkpoint.json` (so Stop reaches the remote job after a restart, and `GET
  /api/tune/speech` resumes following it), the result unpacked into the run's folder and imported as after the VM.
Consequences: the clips and corrected words leave the computer for the provider the owner picked, only when he
presses that button; the README of each plugin and the button's toast say so. Secrets stay in `plugin-secrets.json`
until the OS keychain thread moves them. Not tried against the real services here (no accounts in the cloud
container); tested against stand-ins, and the RunPod plugin end to end as WebAssembly through the host.
Amended 2026-12-05 (the owner: "get the remote training done"), all additive to the contract:
- **Costs:** a new action `quote` answers `outputs: {usd_per_hour, max_hours, estimated, what}` without making
  anything; `pending` checkpoints carry `started` and `usd_per_hour`; a reply (done or failed) may give `facts.usd`,
  what the provider billed. Fusion starts a run only when `usd_per_hour × max_hours` fits the AI budgets (ADR-065,
  source `training`; with no price and a budget set, it doesn't start), and writes what the run cost (`facts.usd`, else
  the rate for the time since `started`) to the ledger once, however the run ends. A plugin that doesn't answer
  `quote` still trains, uncounted, while no budget is set. RunPod: the GPU's price from `GET /v2/catalog/gpus/{id}`
  (`price.secure|community`), then the pod's own `cost`, plus the network volume's storage ($0.07/GB/month).
  AWS: the owner's "Price per hour", else a table of us-east-1 list prices (estimated); `BillableTimeInSeconds` at
  that rate as `facts.usd` (spot savings included).
- **Multipart uploads replace "one limit":** `fusion.http` takes `body_range: [offset, length]` with `body_file`
  (sent with its length, not chunked); the kit's `upload::put` does one PUT up to 5 GiB, else S3's multipart upload
  in 512 MiB parts (aborted on failure), for AWS and RunPod's S3 API alike. RunPod's limit is its 4,096 GB volume.
- **AWS's default image** is now `pytorch-training:2.10.0-gpu-py313-cu130-ubuntu22.04-sagemaker` (AWS's list on
  2026-12-05 has no py312 training image); the trainer's pins have Python 3.13 wheels.
Amended 2026-12-07 (the owner: "what about aws, lambda, azure"), two more plugins on the same contract, nothing in
Fusion changed:
- **Lambda (`rust/plugins/compute/lambda`):** a filesystem made for the run in a region with the Filesystem S3 Adapter
  (us-east-2, us-east-3, us-midwest-2), the job uploaded through the adapter (`files.<region>.lambda.com`, SigV4, the
  filesystem's id as the bucket), then an instance launched with it mounted and a cloud-init `user_data` shell script
  that unpacks, trains under `timeout` and writes `out.tar` (through `.part`). Fusion polls for `out.tar`, then ends
  the instance and deletes the filesystem, which Lambda refuses while an instance holds it: the reply stays `pending`
  with `phase: clean` for up to 20 minutes, then says what's left. Lambda gives an instance no key of its own, so it
  can end itself only when the owner turns on "Let the instance end itself" (the API key goes into its user_data; off
  by default); otherwise it bills until Fusion polls again. Quote: `price_cents_per_hour` from `GET /instance-types`,
  with whether the region has one free. Lambda needs an SSH key name on every launch.
- **Azure Machine Learning (`rust/plugins/compute/azure`):** client-credentials tokens (a service principal) for
  management and storage; the workspace's datastore looked up for its account and container; the job put as a block
  blob (one Put Blob up to 5000 MiB, else 512 MiB blocks and a block list); an environment made once per Docker image
  (`fusion-train`, version = the image's hash; RunPod's PyTorch image by default); a `Command` job with the tar as a
  `uri_file` input, `${{outputs.result}}/out.tar` as `FUSION_RESULT`, serverless (`resources.instanceType`) or a
  compute cluster (`computeId`), and `limits.timeout` from `max_hours`, so Azure ML stops it. Poll on
  `properties.status`; Completed downloads `out/out.tar` and deletes both blobs. Quote: the owner's price, else the
  Retail Prices API's cheapest Linux pay-as-you-go price for the VM size in the region (estimated). API version
  2025-09-01 (Microsoft's REST how-to; the reference also lists 2026-09-01), a setting.
- Neither has been run against a real account; both are tested against stand-ins (8 tests each) and load and check as
  WebAssembly beside RunPod and AWS (`every_compute_plugin_builds_checks_and_loads`).
Amended 2026-12-07 again (the owner: "openai (finetuning api) (including custom base url)"), a second plugin group:
- **`compute/finetune`:** a node `finetune` with the same `quote`/`start`/`poll`/`stop` actions and `pending`
  checkpoints as `compute/train`, but the work folder holds `train.jsonl` (and `validation.jsonl`) chat examples, and
  the result is `model.json` (`{model, base, job, trained_tokens, result_files}`). A quote may give `usd` (the whole
  price: tokens are what's billed) instead of only `usd_per_hour`; the budget check takes it. `fusion_tune::chat`
  runs it (`/api/tune/chat…`, runs in `<home>/tune/chat/<name>/run.json`), from frozen versions only, test rows never
  sent; cost written once to the spend ledger.
- **`rust/plugins/compute/openai`:** OpenAI's Files and Fine-tuning API (supervised, `n_epochs`, `suffix`, `seed`,
  `extra` JSON merged into the job), Bearer or `api-key` auth, the base URL a setting (Azure OpenAI's v1 URL works).
  Uploaded files are deleted when the job ends. Prices: a built-in table for OpenAI's models, else the owner's.
- **`setting:<key>` in `permissions.network`:** the plugin may reach the host of the URL in its string setting `<key>`
  (lower-cased; checked at load that the setting exists and is a string). Without it a custom base URL needs a
  manifest edit; with it, the owner's own choice in Settings › Plugins is the grant.

Amended 2026-12-07 (the owner: "what is status for runpod.io?": never run against a real account), additive:
- **`check` action:** answers `outputs: {ok, checks: [{what, ok, detail}], ...}`, spending (almost) nothing. RunPod:
  the catalog with stock (`GET /v2/catalog/gpus?include=AVAILABILITY&product=POD&cloud=…&minCudaVersion=13.0`), the
  GPU's stock in the data center, a 10 GB volume made, a file written, read and deleted through the S3 keys, the
  volume removed. AWS: STS `GetCallerIdentity`, a file written, read and deleted in the bucket, SageMaker
  `ListTrainingJobs`, IAM `GetRole` (its trust policy names sagemaker.amazonaws.com; not readable: not failed), and
  the price. API: `POST /api/tune/speech/train {"where": "plugin:<id>", "check": true}`.
- **A call may ask for less:** `params.max_hours` lowers "Stop after" (never raises it; at least 5 minutes);
  `params.gpu`/`params.cloud` (RunPod) and `params.instance_type` (AWS) replace the settings for that call.
  RunPod's `gpu: cheapest` is the lowest-priced catalog GPU with stock in the data center and at least 8 GB.
- **CUDA 13:** the trainer's torch 2.15 (PyPI) is built for CUDA 13.2, so RunPod pods ask for
  `gpu.minCudaVersion: "13.0"`, and `remote.sh` stops (exit 3) when torch can't see the GPU, instead of training
  on the CPU for hours; it trains with `--device cuda`. With no `python3-venv` in an image, pip may write to the
  system Python (`PIP_BREAK_SYSTEM_PACKAGES=1`, Ubuntu 24.04's PEP 668).
- **AWS quota:** `ResourceLimitExceeded` at `CreateTrainingJob` says how to ask for the instance's training quota.
- **Trial:** `fusion train-remote trial <plugin>` (`fusion_tune::speech::trial`) packs a job of invented clips (tones
  with invented words, 8/2/2) and whisper tiny (`ggml-tiny.bin`, SHA-256 `be07e048…1b21`, fetched once), trains 4
  steps, brings `out/` back and reads it (exit code, adapter written, nothing left there); nothing is imported. 20
  minutes at most; the budget is checked and the cost written to the ledger (source `training`).

Amended 2026-12-14 (fewest fine-tune steps): **RunPod needs only its API key.** With both S3 keys empty (now
optional; the setting names are unchanged, so saved settings keep working), the job goes to the pod and the result
comes back through the pod's own HTTPS proxy (`https://<pod>-8000.proxy.runpod.net`): the pod exposes `8000/http`
and runs a small standard-library Python server (`serve.py`, on the rented pod only, never on the owner's computer)
that takes `PUT /job?offset=`, `POST /start?size=`, `GET /status` and `GET /out` with `Range`, each call carrying a
per-run token (`X-Fusion-Token`, made by the plugin, kept in the run's checkpoint). Transfers are 32 MiB parts (the
proxy cuts requests at about 100 s), resumed across polls; no network volume is made, so none is billed. A watchdog
on the pod deletes it `FUSION_MAX_SECONDS` + 1 h after it starts, in case Fusion never fetches the result. Jobs over
20 GB are refused in this mode and still need the S3 keys (the volume path, unchanged; old checkpoints without
`mode` stay on it). Plugin 0.3.0 adds `*.proxy.runpod.net` to its network permissions. The Fine-tune page asks for a
plugin's missing required settings in place (a secret or text with no value whose label doesn't say "optional",
"left empty" or "only for"; no new manifest key) and saves them when Train or Fine-tune is pressed, then shows the
price in a confirm box before the run starts.

## ADR-042: Secrets in the system's own store (Keychain, Credential Manager, Secret Service)
Status: accepted (2026-12-04, asked for by the owner: "integrate with the operating system's built-in secret
store"). 
Context: Fusion's secrets were files in its home, readable by the owner only: secrets.yml (the AI key, the MCP
server's and Telegram bot's tokens, hf_token, the tunnel's token), ask-secrets.json, tune/hub.json, tune/label-studio.json,
datasets.key, backup-key.json, storage-keys.json and node.key. Any program running as the owner, a backup tool or a
synced folder could read them.
Decision:
- **Where:** `fusion_config::vault` keeps each of those files whole as one item in the system's store, service
  `Fusion`, account `<home>/<file>` (pieces `#1`, `#2`... past 2,048 bytes, under Credential Manager's 2,560-byte
  limit). Crates: `keyring-core` with `apple-native-keyring-store` (the login Keychain), `windows-native-keyring-store`
  and `zbus-secret-service-keyring-store` (pure Rust D-Bus, no libdbus), all MIT or Apache-2.0, nothing to install.
- **Which homes:** `<home>/secret-store.json` (no secrets in it) marks a home whose secrets are in the store and
  lists the files and a generation each. A home without it never touches the store: tests, fixtures and parity
  recordings stay on files. `serve` moves the usual home (no FUSION_HOME or PYTTS_HOME) in as it starts when the store
  answers a write-read-delete probe; `FUSION_SECRET_STORE=os|file`, `fusion secrets os|file`, Settings › Secrets and
  `PUT /api/settings/secret-store` choose either way for any home.
- **Safety:** a file leaves the disk only after the store gave the same bytes back. A secrets file on disk is read
  in place of the store's copy (a restore, a hand edit, an older Fusion still running wrote it after) and moved in at
  the next start. Keys made once (datasets.key, node.key) are made under a lock so two processes agree. Backups take
  the store's copies of secrets.yml and ask-secrets.json as they took the files (encrypted, as before).
- **Back out:** `fusion secrets file` writes every file back (0600) and deletes the items and the marker.
Consequences: not a one-way door: the files' formats are unchanged and moving back restores them byte for byte. On
macOS a binary built again with another signature is asked about once ("Always Allow"); reads are cached in the
process by generation, so it's once per start at most. web.token stays a file (a local session token other local
programs read; rotate it with `--new-token`). Native preferences (plist, registry) are a separate step.
Amended 2026-12-05: `plugin-secrets.json` (the plugins' secret settings: RunPod's and AWS's keys, ADR-041) is one
of the vault's files too. fusion-plugins reads and writes it through `vault::read` / `vault::write`, so a home that
keeps its secrets in the store moves it there at the next `serve` start (`seal`), and `fusion secrets file` brings it
back. The file's format is unchanged.

## ADR-043: The settings in the system's own preferences (a plist on macOS, the registry on Windows)
Status: accepted (2026-12-04; the owner asked for preferences "in plist or registry or wherever", and picked one
native value a setting).
Context: config.yml in the home held the settings page's values. macOS and Windows have their own place for an
app's preferences, which their tools (`defaults`, regedit, MDM profiles) read and write; Linux's is
`$XDG_CONFIG_HOME`, where config.yml already is.
Decision:
- **Where:** macOS: CFPreferences, application id `local.fusion` (`~/Library/Preferences/local.fusion.plist`), plist
  types (string, integer, real, boolean, array, dictionary). Windows: `HKEY_CURRENT_USER\Software\Fusion\Settings`,
  REG_SZ for text, REG_QWORD for whole numbers, REG_DWORD 1/0 for true/false, REG_SZ JSON for the rest; read back by
  each setting's type. One value a setting, named as in config.yml. New crate `rust/native-prefs` (its own
  workspace; the only `unsafe` is the four CFPreferences calls, each with a SAFETY note).
- **Which homes:** `<home>/settings-store.json` marks a home whose settings are native; `serve` moves the usual home in
  as it starts (FUSION_SETTINGS_STORE=native|file, `fusion prefs native|file`, Settings › Where settings are kept and
  `PUT /api/settings/store` choose either way). Homes given by FUSION_HOME or PYTTS_HOME, and Linux, keep config.yml.
- **Safety:** values are written, read back and compared before config.yml is renamed to `config.yml.moved` (kept,
  comments and all, never read). A config.yml on disk wins and is moved in at the next start (a restore, a hand edit,
  `config --init`). A backup holds the native values as a config.yml, so restores work everywhere.
- Unchanged: `--config FILE`, secrets.yml (ADR-042), PYTTS_ variables and flags stay the later layers.
Consequences: reversible (`fusion prefs file` writes config.yml back, without its comments; config.yml.moved has
them). A running server notices its own writes; a `defaults write` from outside is read at the next start. ask.json,
mcp.json, telegram.json and the other JSON settings files stay files for now (refine later, same pattern).

## ADR-044: What a node found: results the core reads from any node, and search and the analysis view over them
Status: accepted (2026-12-04, unit P16). Builds on ADR-025 (resources), ADR-033 (roles: "the core handles each role's
output, so plugin results show up in search and the analysis view without UI code").
Context: P16 asks for search over every node's results with `node:`, `label:` and `confidence:` filters, results below
the display threshold included, and a per-file analysis view (a lane per node, a confidence slider, boxes over frames).
Nodes already keep derivatives (with times, pages and boxes), text and facts (with a confidence); what a derivative's
`data` holds was free-form, so nothing could read a label or a confidence out of it.
Decision:
- **A result** is an item of a derivative's `data`: the object itself, each object of a list, or each of
  `{"items": [...]}`. The core reads `label` (else `name`, `text`), `confidence` (else `score`, `conf`; 0..1), and
  `t0`, `t1`, `page`, `box` (`[x, y, w, h]` in 0..1) over the derivative's own; plain text data is `{text}`. A line of
  `resource_text` and a set of facts are results too. A box drawn on a frame names the frame by `parent_id`. Nothing is
  copied: it's read with SQLite's JSON functions, so existing derivatives are results as they are (no upgrade step).
- **Search** (`GET /api/resources/results?q=&of=&threshold=&limit=`): words and `node:` (the producer's step kind, or
  its start), `label:`, `confidence:` (`>`, `>=`, `<`, `<=`, `=`; `80%` is 0.8), `kind:` (`facts` for facts), `role:`
  (the running runner's roles) and `is:` (the resource's kind). Every hit says whether it is `below` the threshold
  (default 0.5); none is dropped. The MCP server's `search_results`, `search_faces` (`kind:faces label:<name>`) and
  `resource_info` call it.
- **The analysis view** (`GET /api/resources/{id}/analysis`): lanes by producer, each with its role, the frames boxes
  sit on, facts by producer; a recording's sound events (its line tags) as a lane of their own.
- **Runs:** `POST /api/flows/{id}/runs` takes `off: [node ids]`: those nodes are switched off for that run only (their
  `when` is never, in the run's stored definition); `fusion flow run <flow> <file>...` finds or adds the files
  (`POST /api/resources/find`) and runs the flow through the running app.
Consequences: the result fields (`label`, `confidence`, `box`, `items`) become a one-way door once plugins write them
(same as ADR-033's names). Reading JSON per row scans a resource's derivatives; at tens of terabytes a results index
(a `resource_results` table filled on commit) is the refine-later step, with this API unchanged.
## ADR-045: Screen and meeting capture, and video keyframes linked to who was speaking (unit SC)
Status: accepted (2026-12-04; the owner's next roadmap item: "recording your meeting or recording yourself doing work
on the computer", with "integrate open source rather than reinvent"; threads pick sensible defaults through
2026-12-06).
Context: Fusion takes in meeting recordings as video but kept only their sound. Screen recordings of work are the
other visual input the owner wants, toward datasets for vision and computer-use models. Open-source recorders exist:
Screenpipe records screen and audio with OCR into its own SQLite, but moved from MIT to a source-available licence
(commercial use paid), so it can't be shipped inside Fusion; OpenAdapt (MIT, Python) records input events for
computer-use training, but needs a Python runtime and host-level input hooks (not a microsandbox VM). Both stay
outside: Screenpipe's own folder can be imported later as a source (its data is the owner's), OpenAdapt's recordings
likewise when the dataset side comes.
Decision:
- **Capture with ffmpeg's grabbers,** the ffmpeg Fusion already runs (ADR-032): avfoundation on macOS (screen and the
  default microphone in one input), gdigrab on Windows (screen only for now), x11grab (and pulse) on Linux; arguments
  ported from anytopdf's capture (MIT). Files are Matroska (readable when cut short), H.264 when this ffmpeg has
  libx264 else MJPEG, 1 frame a second and 5-minute files by default, under `<home>/capture/screen/<UTC day>/
  screen-<UTC time>.mkv`. Each finished file goes to the watcher's queue (`Watcher::retry`), as a dropped file
  would: its sound transcribed, its media row and `media.added` event as any recording's.
- **The owner decides:** `<home>/capture.json`, off by default (`on`), with `audio` (off), `fps`, `segment_min`,
  `display`, `exclude_apps` (password managers by default), `exclude_titles` (private-browsing words by default),
  `keep_days` (30; 0 keeps), `folder`, `source` (an ffmpeg input of one's own, used by the tests). A thread polls
  every half second: off, paused (for N minutes or until resumed) or an excluded app or title in front stops the
  file at once (`q` to ffmpeg, killed after 10 s) and records nothing until it clears. The front app comes from the
  OS's own tools (`lsappinfo` on macOS, no permission needed, app only; `xprop` on X11, app and title); Windows and
  Wayland can't tell yet and the page says so. The sweep deletes only `screen-*.mkv` files it made, older than
  `keep_days`, at most hourly. Routes: `GET|PUT /api/capture`, `POST /api/capture/start|stop|pause|resume`;
  Settings › Screen capture.
- **Keyframes:** the step `video.keyframes` (role derive, cpu lane; interval 10 s, scene change over 0.3, difference
  hash within 6 bits and mean brightness within 24 of one of the last 12 kept is a repeat, at most 2000 frames,
  1280 px) keeps `keyframe` derivatives (JPEG, `key` `t=000123.456`, `t0`). One ffmpeg pass writes the JPEGs and each
  frame's 9x8 grey picture to stdout for the hash, so no image decoder joins the binary. The built-in flow
  `video-frames` (read-only, triggers `media.added` and manual, takes only `video`) runs it on each new video.
- **Linked to people at read time:** `GET /api/resources/{id}/frames` gives keyframes with the transcript line spoken
  at each one's time, its speaker label and the voice (person) it's linked to; `GET /api/resources/frames?person=`
  gives a person's frames across videos. Nothing about people is stored on a frame, so naming or merging a voice
  shows everywhere at once. The MCP tool `video_frames` answers the same.
Consequences: not a one-way door (capture.json is new; keyframes are derivatives, rebuildable). The macOS Screen
Recording permission belongs to the app that runs Fusion (Fusion.app, or the Terminal for `fusion serve`); without it
ffmpeg fails at once and the page says what to allow. System audio (the other side of a call) needs a loopback device
(BlackHole and the like) chosen as the microphone; not done. Next: OCR on keyframes (ocrs or PaddleOCR through the
ONNX runtime; Apple Vision on macOS), faces linked to the same person records (opt-in, P10), a Screenpipe import
source, and screen datasets for vision and computer-use models.

## ADR-046: Reading text on keyframes and pictures with ocrs (P10, P11)
Status: accepted (2026-12-04; the owner's "carry on with OCR on keyframes", after ADR-045).
Context: screen recordings and meeting videos now have keyframes (ADR-045), but what was on screen (slides, documents,
apps) wasn't searchable. Options: Apple Vision (macOS only), PaddleOCR or Tesseract (C++ libraries, or Python), and
ocrs (MIT/Apache-2.0, pure Rust on the rten runtime, two small ONNX models; English/Latin script).
Decision:
- **ocrs in a new crate, `rust/vision` (fusion-vision),** so nothing is installed and every platform reads text the
  same way. Its two models (`text-detection.onnx` 2.5 MB, `text-recognition.onnx` 9.7 MB, the ones the ocrs project
  publishes at `ocrs-models.s3-accelerate.amazonaws.com`, last changed 13 Sep 2026) are downloaded on first use into
  `<home>/models/ocrs/`, each pinned by size and SHA-256 (a mismatch is refused, nothing kept). `FUSION_MODEL_DOWNLOAD=0`
  stops the download; the step then waits as blocked ("ocr models") until the files are put there. The older `.rten`
  files on Hugging Face (`robertknight/ocrs`, Jan 2024) were tried and read garbage with ocrs 0.14, so they're not used.
- **The node `image.ocr`** (role extract, cpu lane: it keeps text to index): its optional `frames` input takes `video.keyframes`' frames (each
  keyframe's file is read from the derived store); without it, an image resource's own file. Lines with fewer than
  `min_chars` (2) letters or digits are dropped. Each picture with text becomes an `ocr` derivative in ADR-044's results
  shape (`{"items": [{"text", "label", "box": [x, y, w, h] in 0..1}]}`, no confidence: ocrs gives none) whose parent is
  its keyframe, and `ocr` text at the frame's time in `resource_text`, so `GET /api/resources/search` finds it and
  `node:image.ocr` results show its boxes. The built-in flow `video-frames` is version 2: keyframes, then OCR.
- **A parent from another step:** a derivative's `parent` `<kind>:<key>` that the same outputs don't hold is looked up
  among the resource's earlier derivatives (newest of that kind and key); a memo hit on another copy points the clone at
  the copy's own row of that kind and key.
- **Read with the frames:** `GET /api/resources/{id}/frames` and `?person=` give each keyframe's `text` (null when
  none); the MCP tool `video_frames` gives it as `on_screen`.
Consequences: not a one-way door beyond ADR-044's: the `ocr` kind and items shape are ADR-044's; `image.ocr` and its
`frames` port are new names saved flows will carry. Reading costs about 0.3 s a 1280 px frame on one CPU core; a video
with the default 2000-frame cap may take minutes, shown as progress and cancellable. The S3 URL isn't promised stable by
the ocrs project: if it moves, the pins refuse anything else and a new host plus the same pins is a one-line change.
Next: Apple Vision on macOS for other scripts, the image.decode frames of P10 as input, faces on keyframes (opt-in).

## ADR-047: Pictures, first pass (P10): the picture nodes, how a node names a picture, and their facts
Status: accepted (2026-12-04, unit P10 first pass); the owner can veto any name below until a saved flow carries it.
Builds on ADR-025 (resources, derivatives), ADR-033 (roles), ADR-044 (results).
Context: P10 brings pictures in (plan §12 rows image.decode, image.flatten, image.colors, image.codes, meta.place,
image.phash, image.meta). The first pass is the part with no model: anytopdf's code ported (colours, page flattening,
the GeoNames gazetteer, RAW previews, TIFF/GIF frames, the dHash), EXIF with kamadak-exif (BSD-2-Clause) in place of
ExifTool (Perl), barcodes with rxing (Apache-2.0). Faces, embeddings, captions, find and moderation are the second
pass (models through ort).
Decision:
- **A new crate, `rust/images` (fusion-images)**, plain functions over pictures and facts; fusion-steps' `image.rs`
  wraps each in a node, registered with one line. The GeoNames table (cities1000, 2.5 MB gzipped) is embedded, with
  its CC BY 4.0 credit in every `meta.place` fact (`place_source`).
- **Naming a picture between nodes:** an `image` input bound to the resource reads the resource's file; a node that
  makes frames gives `{"derivative": {"kind", "key"}}` and the next node reads that derivative's file (the newest of
  that kind and key for the resource). `image.decode` makes `image` derivatives keyed `frame=NNNN` (JPEG, or PNG when
  transparent), `page` set when there are several; a picture a browser shows as it is (single-frame JPEG, PNG, WebP,
  GIF, BMP) gets no copy and its own file goes on. `image.flatten` makes `flattened` / `page`.
- **Every picture node opens any picture itself:** RAW from its embedded preview (in-process; developing sensor data
  without a preview: later), HEIC/HEIF/AVIF through FFmpeg (the pinned one, fetched on first use; HEIC needs FFmpeg
  7.1+, the pin is 6.1.1 today, so HEIC waits on a pin bump or an in-process macOS ImageIO reader).
- **Facts:** `image.meta` (source embedded): `camera_make`, `camera_model`, `lens`, `software`, `taken` (ISO 8601 with
  the camera's offset), `orientation`, `width`, `height`, `iso`, `exposure`, `exposure_s`, `f_number`,
  `focal_length_mm`, `focal_length_35mm`, `flash`, `artist`, `copyright`, `description`, `latitude`, `longitude`,
  `altitude`. `image.decode` (derived): `width`, `height`, `format`, `frames`. `image.phash` (derived): `phash` (16
  hex). `meta.place` (derived): `place`, `city`, `region`, `country`, `country_code`, `place_km`, the fix, and
  `place_source`; it reads `latitude`/`longitude` (or a `gps` object, or a QuickTime ISO 6709 `location` tag) from its
  input facts over the resource's own.
- **Results (ADR-044):** `image.colors` keeps `colors` with `{"items": [...]}`, each `label` the colour's family
  ("blue" for navy), `name`, `hex`, `share` as its confidence, and the names as a `label` text line, so "red" finds red
  pictures; `image.codes` keeps `codes` items (`label` the format such as `qr_code`, `text`, `box`) and the codes'
  text as `code` lines.
- **A built-in flow, `picture-facts`** (run by hand over pictures; nothing runs by itself, no default changes): EXIF →
  place, frames → colours, codes and hash.
Consequences: the step ids, fact names, derivative kinds and the `{"derivative": ...}` value become one-way doors
once saved flows or plugins use them. HEIC on the owner's Mac needs one of the two follow-ups above. OCR is not here: the SC thread's `image.ocr` (fusion-vision, ADR-046) reads pictures; it can later take image.decode's frames.

**2026-12-04, amended:** on macOS, `image.decode` reads HEIC, HEIF and AVIF in-process through ImageIO (objc2-image-io and objc2-core-graphics, macOS-only dependencies; `fusion_images::imageio`, the only `unsafe` in the crate, each call with a `// SAFETY:` note), upright and up to 16384 px a side; `how` is `imageio`. FFmpeg stays the path elsewhere and the fallback on a Mac when ImageIO fails and FFmpeg is given.

## ADR-048: Faces, first part (P10 pass 2): a model runner for the picture nodes, and `image.faces`

**Status:** accepted, 2026-12-04 (owner's standing autonomy, 2026-12-04). Builds on ADR-047 (pictures), ADR-044
(results), ADR-033 (roles).

- **The model runner.** fusion-images holds no model and links no ONNX Runtime. It has a hook,
  `fusion_images::infer::{set_runner, run}`: a node asks for a model by id with tensors in and gets tensors out. The
  app registers one runner at start-up (`picture_model` in `app/src/main.rs`) over `fusion_ml::vision::run`: one ort
  session per model, kept. Tests register a stand-in. With no runner the node is blocked ("models"), not failed. A
  new picture model is a `vision.rs` match arm and a `models.rs` entry, no new plumbing.
- **YuNet** (OpenCV model zoo, MIT, 230 KB, the export with a free height and width, SHA-256 ebafce4e…22f0f0) is
  built into fusion-ml (`models/face_detection_yunet_2026may.onnx`, licence beside it; `models.rs` id `yunet`).
  Its decoding, NMS and the five-point alignment are ported from anytopdf-rs.
- **`image.faces`** (extract): one `faces` derivative with `{"items": [...]}` (ADR-044), one item a face: label `face`,
  confidence, box and landmarks in 0..1, `pose` (yaw, pitch, roll in degrees, estimated from the landmarks) and
  `quality` (`sharpness` = variance of the aligned crop's Laplacian, `sharp` at 40 or more, `frontal` within 25°,
  `size` in pixels). And one `face` derivative per face, key `face=NNN`, its aligned 112 × 112 JPEG crop (what a
  recognition model takes and what the Faces page shows), with the same item as data. Fact `faces`: how many.
- **No traits.** Nothing else is read off a face: no age, gender, emotion, glasses or beard. Eyes open isn't measured
  yet (YuNet doesn't give it; a landmark model would). Recognition (SFace) is the next part and stays off until the
  owner turns it on.
- **Not in the built-in flow.** `image.faces` is in the palette; picture-facts is unchanged, so nothing new runs over
  the owner's pictures until a flow uses it. The SC thread's keyframes reuse it.

One-way doors this fixes: the step kind `image.faces`, the derivative kinds `faces` and `face` with the key
`face=NNN`, the item's fields above, and the model id `yunet`.

## ADR-049: Face recognition (P10 pass 2): people the user names, off until turned on

**Status:** accepted, 2026-12-04 (owner's standing autonomy). Builds on ADR-048 (faces found), ADR-025
(extensions), plan §0 ("people are the hub"; face recognition opt-in and local; "celebrities" only as enrolled).

- **Off by default.** `<home>/faces.json` (`recognize: false`, `name_at` 0.40, `learn_at` 0.60, `group_at` 0.45),
  read and written by `GET/PUT /api/faces/settings`. Off, `faces.match` prints nothing and stores nothing; SFace is
  not even downloaded.
- **SFace** (OpenCV model zoo, Apache-2.0, 128 numbers per aligned 112 px crop) downloads on first use into
  `<home>/models`, pinned: Hugging Face `opencv/face_recognition_sface` at 3d70824…, 38 696 353 bytes, SHA-256
  0ba9fbfa…4e79 (`fusion_ml::models`, id `sface`). Fed RGB 0..255 as OpenCV does.
- **People are `voices` rows.** A face is named with the voice side's person (by name, any case; made when there's
  none, exactly as naming a speaker makes one), so the graph's person entity (`kg_entities.voice_id`) gets the face
  with no second identity system.
- **The extension `fusion_faces`** (v1): `face_prints` (resource, the `face=NNN` derivative and its id, box, quality,
  model, the print as little-endian f32, `voice_id`, `how` named|matched, `score`, `example`, `grp`) and `face_rejects`
  (print, person: "this isn't them").
- **Matching** (`faces.match`, extract, not memoised): each print is compared with the people's examples (prints the
  user named, and matches at `learn_at` or above); the best at `name_at` or above names it, never a person already
  taken in that picture, never one the user rejected for it; a face the user named keeps its name. Else it joins the
  closest group of unnamed lookalikes at `group_at`, or starts one. Facts `people`; output `entities`.
- **Grouping is not a node.** Groups span pictures, and a node runs per picture: faces.match groups as it goes, and
  `POST /api/faces/regroup` groups every unnamed print again (after a threshold changes). The plan's `faces.cluster`
  is that.
- **`search.face`** (query): the pictures a person is in. **API:** `GET /api/faces` (settings, people, groups with a
  cover face), `GET /api/faces/prints?person=|group=|resource=`, `GET /api/faces/prints/{id}/similar`,
  `POST /api/faces/name {prints|group, name}`, `unname`, `merge {from, into}` (faces only: a voice merge stays the voice
  side's), `forget {prints|group|person|all}` (prints go; pictures and crops stay), `regroup`. A face's picture is its
  crop's derivative file URL.

One-way doors: the table and column names above, `faces.json`'s keys, step kinds `faces.match` and `search.face`, the
model name `sface-2021dec` on prints, the routes.

## ADR-050: Rivet's run visualizer in the run page, and replay from a step
Status: accepted (2026-12-04). The owner asked to adopt Rivet's canvas and workflow engine "without reinventing the
wheel", as long as it doesn't derail the plan.
Context: Rivet (github.com/rivet-dev/rivet, Apache-2.0) has two parts that looked like Fusion's flows. (1) Its
"canvas" is the workflow visualizer of its dashboard: a read-only graph of one workflow's history (steps, joins, races,
loops, try groups, retries, failures) with "replay from this step", drawn with @xyflow/react, the library Fusion's
canvas already uses. The dashboard left the open repository on 26 Oct 2026; the last open copy is at commit
fc23024b3ff7ee303ae757fe1c9b9760f87a0069. (2) Its workflow engine is TypeScript (`@rivetkit/workflow-engine`, runs in
Node) over Rivet actors, and the Rust engine (gasoline) is tied to Rivet's own cluster services. Neither fits the one
binary rule, and Fusion's engine (rust/flow) already has durable items, leases, retries, crash recovery and
exactly-once commits.
Decision:
- **Vendor the visualizer, not the engine.** `web/src/vendor/rivet-workflow/`: Rivet's types and layout
  (`workflow-to-xyflow.ts`) as they were, its node components restyled from Tailwind to plain CSS, with NOTICE.md.
  `web/src/flows/trace.ts` maps one resource's items in a run to Rivet's `WorkflowHistory` (the flow's nodes by depth;
  nodes at one depth as a join with a branch each). The run page gets "One resource's path" (`RunTrace.tsx`): the
  failed resource by default, any other from its item's Trace button.
- **Port replay from a step into rust/flow.** `Runner::replay(run, item)`: the item and the items after it (the nodes
  it reaches) for the same resource are deleted, and the item is made again (new id, same inputs, `replay = 1`), so
  the commit ledger, keyed by (run, item), writes its new result. A replayed item skips the memo lookup (its result
  is memoized again); items propagate makes after a replayed item are replayed too. Only when every item of that
  resource is finished and none waits to be committed; a finished run comes back to life (as retry does).
- **flows.db schema 2:** `items.replay INTEGER NOT NULL DEFAULT 0` (added only when missing, so safe to run twice).
  Additive; older builds ignore the column.
- **Routes:** `GET /api/flows/runs/{run}/items?resource=x<id>`, `GET /api/flows/runs/{run}/items/{item}` (inputs,
  outputs, replay), `POST /api/flows/runs/{run}/items/{item}/replay` (409 while the resource is still going through).
Not adopted: Rivet's sleep, message wait, race and try/rollback primitives as node kinds; the `control` role covers
gates, and a race or sleep node can come later as an ordinary node if a flow needs one.

## ADR-051: What a picture shows (P10 pass 2): CLIP vectors, zero-shot tags and search by words

**Date:** 2026-12-04. **Status:** accepted (owner's standing go-ahead for P10; owner can still veto before release).

**Decision.**
- `image.embed` reads a picture with OpenAI's CLIP ViT-B/32 (MIT; Xenova's quantized ONNX export, vision 89 MB and
  text 65 MB plus its word list, pinned by Hugging Face commit, size and SHA-256 in `rust/ml/src/models.rs`), run on
  this computer through the picture model runner (ADR-048). The text side runs through a second hook,
  `fusion_images::infer::set_text_runner`, so fusion-images still never sees ort or the tokenizer.
- The vector (normalised, 512 floats as little-endian f32) goes in the catalogue extension `fusion_pictures` (v1),
  table `picture_vectors(resource_id, key, model, emb)`, unique per resource, picture key and model name
  (`clip-vit-b32-q`). Vectors of another model are never compared with these; a new model is a new name.
- Zero-shot tags from a fixed list of 68 everyday subjects (`fusion_images::clip::TAGS`: scenes, things, documents,
  screenshots...), softmax over the list at CLIP's scale (×100), kept at 0.10 and at most five. They go out as a
  `tags` derivative with items and as words of kind `tag`. No tag says anything about a person (no age, gender,
  emotion or other trait).
- `search.images` (a Query node) and `GET /api/pictures/search?q=` rank the kept vectors against the words;
  `GET /api/pictures/similar?resource=` ranks them against a picture's own. Brute force over the table: fine for
  tens of thousands of pictures; an index comes when someone has more.
- Not in any built-in flow (154 MB download): a user adds "What it shows" to a flow.

**One-way doors.** The extension's table and the stored model name; the node ids `image.embed`, `search.images`;
the derivative kind `tags` and text kind `tag`.

**Alternatives.** SigLIP (better, but larger and its text side needs a different tokenizer); an ANN index (not
needed at this size); captions (`image.caption`, still to come, a different job).

## ADR-052: Screen datasets for vision models: keyframes and their text as examples, pictures in the export (SC part 3)
Status: accepted (2026-12-04; the coordinator's "screen datasets for training", the owner's "human-to-bot knowledge
transfer" with screen recordings of work).
Context: screen recordings and meetings now have keyframes (ADR-045) and the text read on them (ADR-046). The dataset
pipeline (ADR-028, ADR-030) holds text rows only. Vision-language models train on a picture, a prompt and an answer.
Decision:
- **`data.frames`** (role dataset, cpu, memo off): a video's keyframes with a stored picture, each with its OCR text
  as an example: kind `screen.read`, `input` the prompt (default "Read the text on this screen."), `output` the text
  masked as `data.mask` masks (the dataset's pseudonyms), `data` `{"image": "images/<sha256>.<ext>", "t0"}`, `pii` the
  masks. Frames with fewer than `min_chars` (20) letters or digits are left out, and so is a frame whose text had
  anything masked unless `with_masked` is on: a picture can't be masked the way text is, so it would still show the
  name, address or number. At most `max` (500) a video.
- **Pictures in the export:** a row's `data.image` must be `images/<64 hex>.<jpg|png|webp>` (nothing else is read).
  The export copies each one from the derived store (found among the derivatives by its SHA-256), checks it again, and
  lists it under the manifest's `images` (name, bytes, SHA-256). The row's digest covers the picture's name, so its
  bytes are part of the version. A picture that is gone fails the export with a plain message.
- **Built-in flow `dataset-screen-text`** (manual, videos; dataset `screen-text`): frames, split by recording, your
  review, freeze, JSON Lines with the pictures. A reserved flow id.
Consequences: one-way doors (named here for the owner): the row kind `screen.read`, `data.image`'s form, the manifest's
`images` key and the flow id `dataset-screen-text`. Not done: actions between frames (clicks, keys) for computer-use
models need input events (OpenAdapt-style, host hooks) and wait for the owner's go; blurring faces or masked text on the
picture itself; Hugging Face's `imagefolder` layout (`metadata.jsonl` with `file_name`) as its own export format.
## ADR-053: Fusion's memory limit: one budget for its models, flows, plugins, VMs and the programs it starts
Status: accepted (2026-12-04). Asked for by the owner ("allow limiting the memory usage by Fusion itself"), with the
main target Fusion's own inference (transcription, embeddings, local models) and local fine-tuning, the sandboxes too,
and work that can't fit sent elsewhere rather than over the limit.
Context: Fusion loads whisper.cpp, SenseVoice and the text embedder in its own process and keeps them for good, runs
flow steps, WebAssembly plugins and the Python node in it, starts microsandbox VMs (the chat's shell 512 MiB, Label
Studio 2 GiB, speech training 8 GiB by default), plugin programs and transcription runs as child processes. Nothing
counted any of it; a big model or a training VM could take the computer's memory.
Decision:
- **One budget per process** (`rust/memory`, crate `fusion-memory`, std + sysinfo): a limit (none by default) and what's
  held against it. Work asks first: `admit(what, bytes, wait)` gives a `Lease` returned on drop; a model keeps its
  lease as a `Resident` with an unload callback. What's in use is the larger of what's registered and the process
  tree's resident memory (children included), so unregistered memory counts too.
- **Models stay while there's room.** whisper.cpp contexts, the text embedder and SenseVoice are unloaded, least
  recently used first, when something else needs the room (never while in use), and after `idle_minutes` unused (10 by
  default, only while there is a limit). A model waits up to 15 minutes for room, then says why.
- **Flows are size-aware.** `StepSpec::memory_mb` (and `Step::memory_mb(params)`) says what an item holds while it
  runs: a WebAssembly node its `memory_mb` cap (1024 by default), a program node what it declares, the Python node its
  cap plus 64. The scheduler starts such an item only when the budget has room (the item stays ready and claiming waits
  a second); one bigger than the whole limit fails with kind `memory` and what to do. The engine stays free of fusion-*
  crates: the app plugs the budget in through `RunnerConfig::memory` (`MemoryGate`).
- **VMs and training** take their memory from the same budget: the chat's shell (waits up to a minute), Label Studio,
  the speech-training VM (refused at once with the way out: a smaller VM, a higher limit, or Train on RunPod/AWS,
  ADR-041), the embedding adapter's training (its full-batch size).
- **Refusals say what to do:** free memory (Settings › Memory, Unload unused models), raise the limit, or run it
  elsewhere: a remote model provider (Settings › AI) or a compute plugin (RunPod, AWS) for training.
- **OS limits where they work:** a program node gets RLIMIT_DATA on Linux (prlimit after spawn; RLIMIT_AS would break
  runtimes that reserve address space) and a Job Object with a per-process memory limit on Windows, at what it
  declares or what's free. macOS enforces neither RLIMIT_AS nor RLIMIT_DATA, so there programs are counted, not
  capped. A transcription run the watcher starts gets what's free as its own limit (`FUSION_MEMORY_LIMIT_MB`) and keeps
  its models to it; Fusion's own process is never given an OS limit (that would crash it, not make it wait).
- **The setting** (`limit_mb`, `idle_minutes`; at least 512 MB or 0) is kept where the settings are (ADR-043): the
  plist `local.fusion.memory` or `HKCU\Software\Fusion\Memory` once the home keeps its settings natively, else
  `<home>/memory.json`. Settings › Memory, `GET|PUT /api/memory`, `POST /api/memory/unload`, `fusion memory`.
Consequences: reversible (no limit restores the old behaviour exactly; nothing stored changes shape). Estimates are
estimates: a model's file size plus a fifth and its buffers; RSS undercounts GPU memory on Macs (unified memory shows
in it only partly). Refine later: per-step estimates for the built-in model steps, campplus/VAD pools (small) in the
budget, the Python trainer inside the speech VM told its own limit, a watchdog that pauses runs when the tree goes over.
## ADR-054: Actions on screen inferred by a vision model between keyframes (SC part 5)
Status: accepted (2026-12-04; the owner's "use a vision language model to actually create the data ... tell us what
changed, if there are any keyboard keys, mouse actions", with no input recorder yet).
Context: screen recordings, captured or already on disk, have keyframes (ADR-045) and their text (ADR-046). Computer-use
models train on (screen, task, action) steps. Without recorded input, the actions can be inferred from what changed
between frames (inverse dynamics, as VPT labels video with a model trained on a little recorded input).
Decision:
- **`video.actions`** (role extract, remote lane `remote:<server>` as every LLM node, memo on with the model and the
  task in its key): for each pair of consecutive keyframes (at most `max_pairs`, 200), one call to Settings › AI's
  model (or one the node names, `llm::choose`) with both pictures as OpenAI-style `image_url` data URLs, the text OCR
  read on each, the session's task when known (param `task`, else the resource's `task` fact), and a JSON Schema for
  the answer: `{changed, app, confidence, actions: [{type, target, text, keys, direction, box}]}`. A reply that isn't
  that JSON gets one turn to mend it; twice wrong, the pair is skipped and logged. Types fold to click, double_click,
  right_click, type, key, scroll, drag, select, open, switch, wait, other.
- **Stored** as an `actions` derivative per pair under the later keyframe (key its key, `t0`/`t1` the two frames'
  times, data `{"items": [{text, label, box, target, typed, keys, direction}], changed, app, confidence, from, to,
  model}`: ADR-044's results shape, `label` the action's type) and as `actions` text at the later frame's time, so a
  search finds "cmd+s" or "typed 4721" beside what was said and what was on screen. The step's `actions` value holds
  every pair.
- **Pictures to Anthropic:** fusion-reads' client turns `image_url` parts into Anthropic image blocks (base64 data URLs,
  or a URL), so a remote Claude works too when the owner picks it.
- **Built-in flow `video-actions`** (manual, videos): keyframes, OCR, then actions (OCR's text wired in so frames are
  read first). By hand only: each pair is a model call.
Consequences: one-way doors (named for the owner): the derivative and text kind `actions`, its data's fields, the step
kind `video.actions` and the flow id `video-actions`. Inferred actions are guesses: the session's task labelled by the
person, review and correction, and an action dataset for computer-use models come next (SC.6). Not done: pictures are
sent at their stored size (no downscaling), and the model must take pictures (a text-only model answers without them).
## ADR-055: The person's task label and review of steps on screen, and an action dataset (SC part 6)
Status: accepted (2026-12-04; the owner's "we need the ability for a human to come in and label that session to start
with ... what is it that the human is doing there", after ADR-054).
Context: `video.actions` (ADR-054) guesses each step between keyframes. Rows for computer-use models need the task and
steps a person has checked.
Decision:
- **The task** is the person's own fact `task` on the resource (source and producer `user`, kept beside their other
  facts): `PUT /api/resources/{id}/task {"task"}` (empty takes it off). `video.actions` reads it when its param is empty.
- **A review** is an `actions` derivative with producer `user` under the same keyframe and key as the model's guess
  (the derivatives' `UNIQUE (resource, kind, key, producer)` keeps both; a re-run of the model never touches it), data as
  the guess's plus `reviewed: true`, and its own `actions` text. `PUT /api/resources/{id}/actions/{key}` takes the
  model's answer shape (`{changed, app, actions: [{type, target, text, keys, direction, box}]}`); there must be a guess
  at that key (404 otherwise). `GET /api/resources/{id}/actions` lists each pair with both frames' URLs, `inferred`,
  `reviewed` and `final` (the review, else the guess), the task and how many are checked.
- **The page:** "Steps on screen" (a recording's panel, a video resource's section): the task field (focused while
  empty, Enter saves), each pair's two frames, what changed, the actions one per line (`click "Save"`, `type "4721" in
  "Invoice"`, `key cmd+s`), "Looks right" to accept the guess as it is, Cmd+Enter to save an edit.
- **`data.actions`** (role dataset, cpu, memo off): one row per checked step (`with_guesses` adds unchecked ones),
  kind `computer.action`, `input` the prompt with `{task}` ("Task: {task}" then "This is the screen now. What does the
  person do next?"), `output` the actions as JSON in the answer shape, masked (a step with anything masked is left out
  unless `with_masked`), `data` `{"image": the frame before, "t0", "changed", "reviewed"}` so the export copies the
  picture (ADR-052). No task labelled: it fails saying to label it. Built-in flow `dataset-screen-actions` (manual,
  dataset `screen-actions`): steps, split, your review, freeze, JSON Lines with pictures.
Consequences: one-way doors (named for the owner): the fact key `task`, the producer `user` on `actions`, the three
routes, the row kind `computer.action` and its fields, the flow id `dataset-screen-actions`. Not done: the picture
after a step is not in the row (only the one before); boxes are kept but not drawn on the review page; a review can't
be taken back (save the guess again instead).

## ADR-056: Refining datasets in OpenRefine and with Python, brought back as versions with their history
Status: accepted (2026-12-04). Asked for by the owner ("take the data set and then refine it, or maybe run some Python
against it to fix it... OpenRefine would be a good integration").
Context: a dataset version could only be reviewed row by row (keep or drop). Bulk fixes (a misspelt name everywhere,
trimming, a topic renamed, near-duplicates merged) had no place. The build principle is to integrate an open-source
tool rather than build one: OpenRefine (BSD-3-Clause) does exactly this (facets, clustering, GREL and Jython
transforms, undo with a replayable history), but it is Java, and the binary carries no runtime.
Decision:
- **OpenRefine runs in a microsandbox VM** (crate `fusion-refine`, `host.rs`), as Label Studio does (ADR-034): the
  official Linux release 3.10.1, downloaded on first start into `<home>/refine/openrefine-3.10.1` (149 MB, pinned by
  SHA-256) and mounted read-only; Java is the VM's image, Eclipse Temurin 21 JRE pinned by its index digest (never on
  the computer itself). 2 CPUs, 2 GiB by default (`memory_mb`), taken from the memory limit (ADR-053); port 3333
  published on 127.0.0.1 only, OpenRefine's own host check set to 127.0.0.1; no network out; its workspace in
  `<home>/refine/workspace`. Builds without the `sandbox` feature (and owners who prefer their own) give an address.
- **A version goes out as a table and comes back as rows** (`table.rs`): columns `row` (the row's digest), `kind`,
  `split`, `state`, `input`, `output`, `data.<key>` for each scalar key of `data`, and `data` (the rest, JSON). Back,
  a line naming a row starts from it; a line without one is a new row; columns the owner added go into `data`; numbers
  and booleans keep their type. **Every changed field is masked again** with the dataset's masker (masks already there
  are kept and listed), so an edit can't put a name or number back into a dataset; unchanged fields keep their spans.
- **Where it lands** (`fusion_datasets::store::refined_version`): the draft itself when the draft was opened (rows a
  flow added meanwhile are kept), else a new draft from the frozen version opened (refused while another draft exists).
  Changed rows keep their source row's provenance (recordings, lines, times); rows left out are drop decisions by the
  owner ("left out in OpenRefine"). Frozen versions never change.
- **History for replay:** the version's recipe gets `refine: [{tool, from, how, at, counts, ...}]`: OpenRefine's
  operations (from `get-operations`; entries that can't be replayed are left out) or the Python script and its hash.
  `POST /api/refine/replay` applies operations (pasted, or those that made a version) to another version.
- **Python fixes** run the script over a version's rows in the Python node's sandbox (P6b, ADR-040; an owner's run
  counts as approved): `run(job)` gets `job['inputs']['input']['rows']` and returns the rows.
- **Nodes, optional:** `data.python` (approval by code hash, as `code.python`) and `data.openrefine` (replays the
  node's operations or the dataset's own; items wait with need `openrefine` until it runs) over the Examples port.
  Default flow `dataset-refine` (manual): `dataset-work-tech` with `data.openrefine` after the filter. No existing flow
  or default changes.
- **API:** `GET|PUT /api/refine`, `POST …/start|stop|open|replay|python`, `GET …/projects`, `POST
  …/projects/{project}/back`, `DELETE …/projects/{project}`, `GET …/history`; web Datasets › Refine.
Consequences: one-way doors picked here (owner to confirm): the node names `data.openrefine` and `data.python`, the
flow id `dataset-refine`, and the recipe's `refine` entry shape (frozen versions keep it). Reversible otherwise: nothing
runs until the owner starts OpenRefine or a script; no schema change (the recipe is JSON already). OpenRefine has no
login: anything on this computer can reach its port while it runs (as with Label Studio's), which is why it is bound
to 127.0.0.1, checks the host, and holds only masked rows. OpenRefine through 3.10.1 has a reported CSRF issue in
`get-rows` (a read): the host check and 127.0.0.1 binding narrow it; update the pin when a fix ships. Temurin is
GPLv2 with the Classpath Exception: it stays inside the VM image, never linked or shipped. Refine later: a Refine
button on each version on the dataset page; OpenRefine's reconciliation against the graph's people (a local
reconciliation service); record mode for conversations; the Python node's typed ports.


## ADR-057: What is in a picture (P10 pass 2): objects, finding what a person names, and captions

**Date:** 2026-12-04. **Status:** accepted (owner's standing go-ahead for P10; owner can still veto before release).

**Decision.** Three atomic nodes, each one job, none in a built-in flow (a user adds them):
- `image.detect`: COCO's 80 everyday kinds with YOLOX-S (Megvii, Apache-2.0; OpenCV model zoo's ONNX export, 36 MB,
  pinned by Hugging Face commit, size and SHA-256), letterboxed to 640, kept at 0.35, boxes of one label merged at
  IoU 0.5. Out: an `objects` derivative of items (ADR-044 shape), the fact `objects` ({label: count}), `objects`
  words.
- `image.find`: open vocabulary with OWLv2 base/16 ensemble (Google, Apache-2.0; Xenova's quantized ONNX, 155 MB,
  pinned), the picture padded square and scaled to 960, each box its best query, kept at 0.15, merged at IoU 0.3.
  What to find comes from the optional `q` input or the `find` param (lines or commas, at most 16). Out: a `found`
  derivative, `found` words. Words reach the model through a third runner hook,
  `fusion_images::infer::set_prompted_runner` (fusion-ml `vision::run_prompted` tokenizes with the model's own word
  list), so fusion-images still never sees ort or a tokenizer.
- `image.caption`: a remote-class node on the vision model Settings › AI names (local by default, or the node's own
  endpoint, as every LLM node, `llm::choose`): the picture as a JPEG data URL (at most 1024 px), a JSON answer
  `{caption, activities}` checked with one turn to mend it. Out: a `caption` derivative, `caption` words. A built-in
  captioning model (Moondream 2 on candle) is left for later: a 1.9 GB download and a new model family for one node,
  when the user's local vision model already does it.
- No node says anything about a person but that one is there; the caption's system prompt forbids age, gender,
  race, emotion, health and names.

**One-way doors.** Node ids `image.detect`, `image.find`, `image.caption`; derivative and text kinds `objects`,
`found`, `caption`; the fact `objects`; the model names stored with results (`yolox-s-2022nov`,
`owlv2-base16-ensemble-q`).

**Alternatives.** YOLOv8/11 (AGPL: not in the binary); OWL-ViT B/32 (weaker); Florence-2 for all three (one model,
but generative decoding on ort is much more code); captions from CLIP tags (no sentences).

## ADR-061: Atomic nodes for transcription, and control flow on the canvas (if/else, switch, for each, merge, sub-flows)
Status: accepted (2026-12-04; the owner's "we just bundled everything into one ... We want atomic steps ... Sense voice
could be a node of itself ... [Rivet] had a great way to put if else or conditioning or loops", and "compose pipelines
... if this is into this, run this sub-pipeline").
Context: the canvas showed transcription as one node, `pipeline.transcribe` (the watcher's whole batch), so composing
a flow from its stages wasn't possible, and flows had only edge and node `when` tests for branching, which the canvas
doesn't show. Rivet (ADR-050) draws branches, splits (run a node per element) and joins as nodes.
Decision:
- **Audio stages as nodes** (fusion-steps `audio.rs`, group `take-in/audio`), each running the batch's own code once:
  `audio.decode` (16 kHz mono, the rescue for files ffmpeg won't open), `audio.measure` (quality, noise floor, speech
  level; fact `audio_quality`), `audio.restore` (`enhance` steps, auto from the measures), `audio.denoise` (the light
  filter), `audio.silence` (pauses, threshold from the noise floor), `audio.vad` (Silero), `audio.level` (lift),
  `audio.cut` (spans kept back to back), `audio.speech_check` (inaVAMOS; fact `speech_check`; without its models it
  says so and lets the audio through), `audio.print`, `asr.whisper` (lines on the recording's clock, kept as `speech`
  text), `asr.sensevoice` (language, sound events and words per line; **its emotion is not put out**: no new node
  infers emotion, the existing line tags stay), `voice.prints` (CAM++ speakers), `asr.compare` (whisper's lines against
  SenseVoice's, word agreement, doubtful lines).
- **Audio between nodes** is port type `Pcm`, a value `{"pcm": key, "seconds", "sr", "map"}`: the WAV is a `pcm`
  derivative of the resource under `key` (`<stage>-<16 hex of what it was made from>`), and `map` lists the
  recording's spans it holds back to back (absent: all of it from 0), so every later time is on the recording's clock.
  Spans are `{"spans": [[start, end], ...]}` in seconds on the audio's clock.
- **The engine:** a node's `each: "<input>"` runs it once per element of that list input (Rivet's split), one shard per
  element, its outputs then lists (one value per element, in order; an empty list skips it); and every node has an
  input `go` (port type Signal, never given to the step): with edges into it, the node runs only when one carried a
  value. A branch not taken puts out nothing (null), so what hangs off it is skipped; a node after several branches
  waits for all of them and gets what came.
- **Control nodes** (fusion-steps `control.rs`, role control): `control.if` (`test`, a predicate as `when` is
  written; outputs `then`, `else`, `result`), `control.switch` (up to 4 `cases`; `case1`..`case4`, `other`,
  `matched`), `control.by_kind` (a resource out on `audio`, `video`, `image`, `document`, `email`, `webpage` or
  `other`), `control.merge` (inputs `a`..`d`; `value` the first that came, `all`), `control.pick` (a JSON pointer),
  `flow.call` (another flow run on the resource as a sub-flow and waited for; `values` per node; a flow calling itself,
  directly or through others, fails saying so).
- **The built-in flow `transcription-steps`** ("Transcription, step by step", manual): decode, measure, print, speech
  or music with an if/else that stops at music, denoise, pauses found and cut, lift, VAD, whisper over the speech,
  SenseVoice on its lines, the check, the speakers. **The default `transcription` flow is unchanged**: the watcher's
  batch stays the daily pipeline (its lanes, deferral, checkpoints and the exact outputs `flow_default_parity` and
  `cli_parity` record), so the parity gates hold. Running it as engine nodes would change those outputs; that's a
  later, measured step.
- **Canvas:** every node shows a `go` input; the side panel has "For each" (an input, or once); a node run for each
  shows its outputs as lists.
- **Programs as nodes (`exec.cli`, "Run a program"):** a command-line program, its command a template filled from the
  node's inputs (`{a}`..`{d}`, a part as `{a/field}`), the resource's file (`{file}`, read-only), a writable folder
  (`{out}`) and `{resource}`, every value shell-quoted. It runs in ADR-031's microVM (no network; only those two
  folders mounted), so a build without `--features sandbox` shows it blocked; never on the host. Outputs `stdout`,
  `stderr`, `code`, `ok`, `json` (asked for), `files` (what it wrote in `{out}`), and `succeeded` or `failed`, so a flow
  branches on how it ended; a non-zero exit fails the node only when `fail_on_error` is on. The image is a param
  (default Alpine, the chat shell's); the sandbox's `Plan` gained an optional `image`. The AI-model node is the existing
  `llm.prompt` ("Prompt a model", Settings › AI's endpoint), whose prompt now also fills `{data_<field>}` from a JSON
  `data` input.
Consequences: one-way doors (named for the owner): `exec.cli`, its params and ports, the step kinds above, their port names, the node field `each`, the
input name `go`, the derivative kind `pcm` and its value shape, the fact keys `audio_quality` and `speech_check`, the
text kind `speech`, the flow id `transcription-steps` and its node ids. Not done: loops that go round until something
holds (the engine runs no cycles), matching speakers to named voices (the batch's `voices`), writing the catalogue's
segments and turns from the nodes, upscaling and meeting splitting for video, pcm derivatives pruned when a run ends
(they stay in the derived store under its storage cap), `flow.call` waits in an IO lane (eight at once).

## ADR-058: Watched email accounts over IMAP, and the email nodes (P14 part 1)
Status: accepted (2026-12-04). Asked for by the owner ("just like watched folders, now we can have watched IMAP
accounts as well... any email that comes into that box using IMAP, we will be parsing it and putting it into the
workflow").
Context: email was planned for P14 (`source.imap`, `email.parse`), with anytopdf's `anytopdf-imap` crate named as the
code to depend on or port. Fusion had no MIME parsing, and a resource of kind `email` had no node.
Decision:
- **New crate `fusion-mail`** (`rust/mail`), pure Rust in the binary: IMAP from `anytopdf-imap` **ported, not
  depended on** (its `imap =3.0.0-alpha.15` pin, rustls with ring; both already in the lockfile's world), so its
  state, logs and errors speak Fusion's words; MIME with `mail-parser` 0.11 (Apache-2.0 OR MIT), whose HTML-to-text
  replaces anytopdf's html.rs.
- **An account is a source like a watched folder** (`<home>/mail.json`, Settings › Email accounts, `/api/mail…`): host,
  TLS (implicit by default; STARTTLS; none only to this computer), user, password or XOAUTH2 token, folder, backfill
  (off: only mail that arrives from now on), mark read (off: Fusion fetches with `BODY.PEEK[]`), move to, a sender
  allow-list and DMARC check, message size limit, poll minutes. IDLE when the server has it, else polling; a dropped
  connection is retried with backoff up to 5 minutes. Progress per UIDVALIDITY in `<home>/mail/<id>/state.json`
  (schema `fusion.imap-state/1`), so a restart, a crash or a reconnect never takes a message twice or skips one.
- **Passwords never in `mail.json`:** `mail-secrets.json` joins the secrets files (`fusion_config::vault::FILES`), so it
  lives in the Keychain, Credential Manager or Secret Service when the home keeps its secrets there (ADR-042), else
  on disk owner-only. The API never returns it (`has_secret`).
- **Each message is a resource:** kind `email`, origin `imported`, its file the spooled `.eml`
  (`<home>/mail/<id>/spool/<folder>-<uidvalidity>-<uid>.eml`, kept: it is the resource's file), `url`
  `imap://user@host/<folder>;UIDVALIDITY=v/;UID=u` (RFC 5092), `watch_path` **`imap:<id>`**; `resource.added` on the
  bus.
- **Per-source rules as watched folders get them:** each account carries `kinds` (resource kinds its attachments may
  become; empty: all) and `flows` (`{"<flow id>": bool}`), the shape the per-source filters thread settled. `kinds`
  is applied here, in `email.parse`; `flows` is read by that thread's `rules_for` through `watch_path` (the email's,
  or its parent's for an attachment).
- **Nodes:** `email.parse` (derive: the headers as the message's own facts, canonical `title`, `author`, `dated`, the
  rest under `email`; attachments as child resources `att:<n>` with safe file names, of the kinds the account takes,
  the others listed under `email.left_out`), `email.text` (extract: `subject` and `body` texts, an HTML body as text),
  `email.people` (meta: senders and recipients linked to people). Built-in flow **`email`** (on `resource.added` and
  by hand; takes kind `email`, so `.eml` files from watched folders and attached emails go through it too).
  Attachments enter the catalogue as parts, so every `resource.added` flow that takes their kind sees them.
- **People are the hub:** catalogue extension `fusion_mail` (`mail_addresses`, `mail_people`). An address points to a
  `voices` row (the person record faces and the graph use): `named` by the owner (`PUT /api/mail/people`, the person
  made when new, as faces do), `matched` when its display name is exactly one person's name, `unlinked` when the
  owner said no (never matched again).
Consequences: one-way doors picked by the thread (owner to confirm): the node kinds `email.parse`, `email.text`,
`email.people`, the flow id `email`, `watch_path` `imap:<id>`, the extension `fusion_mail` and its two tables, the
`mail.json` fields. Nothing runs until the owner adds an account; no existing flow or default changes; the fixture's
parity is untouched. New surface: Fusion logs in to the owner's mail servers with credentials it keeps (in the OS
store when on); clear text is refused except to this computer; message content is untrusted input that only becomes
facts, text and files (nothing in it is run or followed). Refine later: OAuth2 sign-in in the app (tokens are pasted
today), Gmail labels, several folders per account, `email.thread` (threads from `References`), mbox import
(`email.split`), forget-on-delete of spooled mail, the `rules_for` hook-up once the per-source filters PR lands.

## ADR-060: Each source chooses the kinds of file it takes and the flows that run on them
Status: accepted (2026-12-04; the owner's "from a source, what sort of files are we picking up? ... allow user to
specify only pick audio files or only pick video ... but just run these 2 or 3 pipelines, like maybe not video
pipeline ... but I still might want to run the transcription").
Context: a watched folder took every file whose type was in the global `extensions` list (recordings only) and every
automatic flow ran on what it brought. A folder of screen recordings couldn't skip transcription, a folder of calls
couldn't skip keyframes, a folder of photos couldn't be watched at all, and with no speech model set up the watcher's
run stopped before any file, so nothing was catalogued (SC.4's gap).
Decision:
- **Two options per source**, beside its filters in the folder's `options` (no schema change): `kinds`, a list from
  `audio, video, image, document, email, webpage, archive, other` (absent or empty: recordings, as before; `audio` or
  `video` alone narrows the recordings; other kinds add their file types), and `flows`, `{"<flow id>": false}` to keep
  a flow off the source's files (`true` or absent: the flow's own default). `transcription` is the flow id for the
  watcher's own run. Shared code: `fusion_reads::sources` (`SourceRules`, `kind_of_ext`, `clean`, `folder_of`), so the
  IMAP mailboxes being built (watched accounts) carry the same two options.
- **The watcher** lists the folder's kinds' types, leaves out other kinds, and sends to a run only recordings it would
  transcribe. The rest (another kind, a folder with transcription off, or no speech model set up yet) is catalogued at
  once as a resource of its own (origin `found`, `watch_path` = the folder) and `resource.added` is published, as
  silent screen captures were (ADR-045). On by `Watcher::set_catalogue_rest`, which the app turns on; the CLI's
  `watch` and the parity probe keep the original's behaviour. A file catalogued first and transcribed later is the
  same resource: `for_media` links the recording to it instead of making a second.
- **The flow engine** asks `Host::admits(flow, resource)` before an automatic run (an event, a schedule, step.done)
  takes a resource in; the app answers from the source the file came from (its folder by path, or a recording's
  remote). Runs started by hand take everything.
- **Where it's set:** the folder dialog's "Kinds of file and flows" (web), `PATCH /api/watch/{id}` and `POST
  /api/watch` (`options.kinds`, `options.flows`, checked: an unknown kind or a value that isn't on or off is refused),
  and `fusion sources [<folder> --kinds a,b|all --flow <id>=on|off|default]`. "Try a path" says `kind` when a folder's
  kinds leave a file out.
Consequences: one-way doors (named for the owner): the option names `kinds` and `flows`, the kind names (the
resources' own), and `transcription` as the watcher's flow id in `flows`. Defaults unchanged: a folder without the
options takes and runs what it did before, except that with no speech model its recordings are now catalogued
instead of the run failing. Not done: other kinds on a storage remote (only recordings are fetched; a remote folder
with transcription off leaves its files alone for now); `true` doesn't start a manual-only flow automatically; a file
catalogued without a transcript isn't sent to a run by itself once a model is set up until the app restarts (Retry
does it at once).

## ADR-059: Restoring and upscaling: sound repaired as a file, faces restored, pictures and keyframes upscaled
Status: accepted (2026-12-04). Asked for by the owner ("audio restore as a node as well, then face restore like
CodeFormer as a step, and face upscale or the frame upscale as well").
Context: the transcription pipeline already repairs a recording's sound (the restoration chain of restore.py: ffmpeg's
declip, declick and dehum, GTCRN, cathar's isolation, bandwidth extension and de-reverb) and keeps a listening copy when
`save_restored` is on, but only inside `pipeline.transcribe`. Pictures had no restoring or upscaling at all. Rules: one
binary, local models through ONNX Runtime, downloaded on first use and pinned by checksum, licence-clean defaults
(MEMORY 2026-12-03), every capability an optional node with a default flow, within the memory limit (ADR-053).
Decision:
- **`audio.restore_file`** (derive, `take-in/audio`): the pipeline's chain on any audio or video resource, at 48 kHz
  mono: measure (`quality`), plan (`auto` or named steps, `denoiser`), ffmpeg's DSP steps, the model steps
  (`restore::run_steps`), a FLAC with loudness evened to -18 LUFS (`loudness`), kept as derivative `restored:flac`
  with the steps, the report and the measurements. Named for its job because the atomic-nodes work owns
  `audio.restore` (16 kHz samples inside a transcription flow). `memory_mb` 1200.
- **`image.upscale`** (derive, `take-in/image`): Real-ESRGAN x2plus or x4plus (BSD-3-Clause; FaceFusion's ONNX exports
  at a pinned revision, 70 MB each), `scale` 2 or 4, in tiles (`tile` 192 with 16 pixels of overlap, dropped again;
  x2plus's sides padded to even), the result capped at `max_side` (8192). On a picture (or a frame another node made)
  it gives `upscaled:picture`; given a video's keyframes (`frames`, from `video.keyframes`) it upscales each, kept as
  `upscaled:<keyframe key>` at the frame's time under its keyframe. Whole-video upscaling is not built (heavy; later).
- **`image.restore_faces`** (derive): YuNet finds the faces (as `image.faces`), the largest `max_faces` first; each is
  warped onto FFHQ's 512 × 512 template from its five landmarks (facexlib's numbers), restored, and pasted back
  through the inverse warp with edges that fade over the outer tenth, `strength` of it. The picture is kept as
  `restored:picture`; each restored face as `restored_face:face=NNN` (512 × 512: the "face upscale"). **GFPGAN v1.4
  (Apache-2.0) is the default. CodeFormer (S-Lab License 1.0, non-commercial use only) runs only when the node's
  `model` is set to `codeformer`**, and the parameter's text says so; its `fidelity` (0..1) is the model's f64
  `weight`, which the runner now widens from f32 for any input the model takes as f64. GPEN and RestoreFormer were left
  out (non-commercial or unclear licences). Nothing is read off a face: it changes only how a face looks.
- **Models** (fusion-ml `models.rs`, pinned URL, size, SHA-256, licence): `real-esrgan-x2`, `real-esrgan-x4`,
  `gfpgan-1.4`, `codeformer`. They are large, so each loads under the memory limit (admitted with its file size, a
  fifth more and 600–800 MB for its buffers) and is unloaded when room is needed or after the idle time, never while
  it runs; the other picture models stay as they were. `FUSION_MODEL_DOWNLOAD=0` stops the download and the nodes
  wait on `models`.
- **Default flows, run by hand:** `audio-restore` (the one node), `picture-restore` (upscale ×2, then faces), and
  `video-frames-upscale` (keyframes, then each upscaled ×2). No existing flow or default changes.
Consequences: one-way doors picked here (owner to confirm): the step names `audio.restore_file`, `image.upscale`,
`image.restore_faces`, the flow ids above and the derivative kinds `restored`, `restored_face`, `upscaled`. Reversible
otherwise: nothing runs until a flow or node is run, and the models download only then (70 to 377 MB each). Restored
faces are a model's guess at detail that wasn't there: they look sharper, not truer, so they are never used for face
recognition (faces.match reads `image.faces`' own crops). GFPGAN's weights are Apache-2.0 but were trained on FFHQ
(Creative Commons BY-NC-SA images): the licence of the weights is what applies, noted here for the owner. Refine later:
whole-video upscaling (frames through ffmpeg and back), a before/after view on the resource page, progress per tile.

## ADR-062: Workflows get their own page; webhooks start or resume runs; tags trigger flows
Status: accepted (2026-12-04; the owner's "the workflow graph itself deserves its own page and its own menu ... workflow
details ... executions and their details ... debugging ... running manually ... triggered by some sort of hook ... we
need to document the hooks", "if the Cloudflare tunnel is connected, we should have webhooks ... to trigger any step
during any step of the workflow, or to trigger the workflow itself", and "we can use tag as a trigger").
Context: flows were an advanced item (Flows) with a list, a runs tab, the canvas and a run page; nothing outside
Fusion could start one, a run couldn't wait for something outside, and a step's time wasn't kept.
Decision:
- **Workflows in the main menu** (`/workflows`: Workflows, Runs, Webhooks tabs; `/workflows/<id>` a workflow's page:
  how it starts, its webhooks, its steps, runs and versions; `/workflows/<id>/edit` the canvas; `/workflows/runs/<run>`
  a run). The old `/flows…` addresses still open them. "Flow" stays the word in the API and files.
- **Debugging a run:** flows.db schema 3 adds `items.started` (when the last try started); `Runner::step_stats` and
  `GET /api/flows/runs/{run}/steps` give each node's counts, tries, retried items, crashes, mean and longest time,
  latest error. The run page has a Steps table and an item inspector (inputs, outputs, times, tries, error; Retry,
  Replay from here, which is ADR-050's replay).
- **Webhooks** (fusion-steps `hooks.rs`): a hook names one flow and an action, `start` (a run over the scope the call
  names, else the hook's; trigger `hook:<id>`, a run by hand for the sources' rules) or `resume` (items waiting at
  this hook's `hook.wait` steps go on). Hooks in `<home>/hooks.json` with their last 20 calls; tokens (`fh_` + 256
  random bits) in `<home>/hook-secrets.json`, a vault file (ADR-042: the system's secret store). Called at
  `POST /hooks/<id>`: the app's guard lets that one path through without sign-in, Host or X-Fusion, and the token is
  the check (Bearer, `X-Fusion-Hook-Token`, or GitHub's `X-Hub-Signature-256` HMAC over the body); an unknown hook and
  a wrong token answer the same 401. Through the Cloudflare tunnel: the MCP server's gate hands `POST /hooks/<id>` on
  its tunnel hostnames to the app's handler (`fusion_mcp::server::set_hook_handler`), marked `X-Fusion-Via: tunnel`.
  Management at `/api/hooks…` (signed in).
- **`hook.wait`** (control): answers `pending` (looked at again hourly) until its hook's call leaves the body in
  `<home>/hooks/payloads/<item>.json`; `Runner::wake_item(item)` (new, shared with the approval node's thread) runs it
  at once; it puts out `value` and `payload`.
- **Tag triggers:** `tag.added:<tag>` and `tag.added` (any), live like `step.done`, fed by the app bus's
  `tag.added` events (published by the tags work) through `observe`.
Consequences: one-way doors (named for the owner): the path `/hooks/<id>`, the header names, the token form, the file
names `hooks.json` and `hook-secrets.json`, the step `hook.wait` and its ports, the trigger strings `tag.added[:<tag>]`
and `hook:<id>`, `items.started`, the reserved flow id `hooks`. A webhook from the internet needs the tunnel; it can
start whole runs and resume `hook.wait`, not yet run one chosen step of a run. Refine later: a time limit on
`hook.wait`, `fusion hooks` on the command line, MCP tools for hooks (MCP's tools only read today), rate limits on
calls, payloads pruned when their run ends unwoken.

## ADR-063: A person's approval as a flow node (Approvals page, Telegram buttons, timeout, audit)
Status: accepted (2026-12-04; the owner's "human approval needs to be a node ... consent from a human, either through
Telegram, like a message, and we can put the buttons for consent or not within that message, as well as through
application itself ... through notification, go to the approvals page").
Context: the engine already had review gates (`data.review`: an item `waiting` until `Runner::approve`), but a gate
can't branch (a rejected item is cancelled, so what follows is skipped), doesn't tell anyone, has no timeout and keeps
no record of who answered. The Workflows thread is adding webhook waits with the same need: a step that waits for
something outside and goes on the moment it comes.
Decision:
- **The node** `flow.approve` (fusion-steps `approve.rs`, role control, group `control`, not memoized): input `value`
  (optional), outputs `approved`, `rejected` (the value on the one answered, nothing on the other, so the other branch
  is skipped as after `control.if`) and `answer` (`{approved, state, by, via, at, note, approval}`). Params `title`,
  `message` (`{file}`, `{flow}`, `{value}` filled in), `timeout_minutes` (0: wait for a person), `on_timeout`
  (`reject` | `approve`, default reject), `telegram` (default on).
- **Waiting is the long-job reply** (ADR-036's `pending`): the first run records the request and answers pending with
  the request's id kept in the item's checkpoint; the item waits in `retry` without a worker and without counting
  tries, and looks again every 5 minutes (or at its deadline) by itself. **`Runner::wake_item(item)`** (shared with
  the Workflows thread's webhook waits, same name and shape) moves a `retry`/`blocked` item to ready at once; an
  answer calls it.
- **Requests and their answers** are kept in `<home>/approvals.json` (`{next, approvals: [...]}`, written atomically,
  one writer: the app): id, state (`pending` → `approved` | `rejected` | `withdrawn`), title, message, flow, run,
  node, item, resource and its name, the value (cut at 4000 characters), created, deadline, on_timeout, telegram,
  answered_at, answered_by, answered_via (`app`, `telegram`, `api`, `timeout`, `run ended`), note. The first answer
  counts; a later one is refused with who answered. A request whose run ended first is withdrawn as the list is read
  or as it's answered.
- **Telling people:** a notification (kind `approval`, level both, link `/approvals?id=N`; not added to the settable
  kinds so the recorded parity cases stay as they are) and, when the bot is on and linked and the node asks, a Telegram
  message with ✅ Approve / ❌ Reject buttons (callback data `ap:<id>:y|n`; getUpdates now asks for `callback_query`).
  Only the linked owner's presses count; the bot records them through the app's own API
  (`POST /api/approvals/{id}/answer`, via telegram) and the message is edited to say how it was decided, buttons gone.
  The `approval` notification isn't forwarded to Telegram as an alert (it has its own message). Approval messages go
  whatever the alerts setting is.
- **API** (`/api/approvals`, `/api/approvals/{id}`, `/api/approvals/{id}/answer`) and the **Approvals page** (side
  bar; waiting, approved, rejected, all; a note with each answer).
Consequences: one-way doors for the owner to confirm: the node id and its ports and params, approvals.json's shape,
the callback data. Not done: several approvers or quorums, approving from the desktop app's own notification, an MCP
tool (Fusion's MCP server only reads), webhooks (the Workflows thread).

## ADR-064: An AI agent node and a model judge, on the chat's own loop, for falling back to a stronger model

**Date:** 2026-12-04. **Status:** accepted (the owner asked for it: "a step within the workflow by giving a prompt to
the objective to an AI ... in a micro sandbox with all the tools or select one or many or all tools", with if/else so
frontier models are used only where local models fail; and the controls: "maximum turns, context size, auto
compaction"; and the example: entities, an LLM as judge, below a confidence to a frontier model).

**Decision.**
- **No second agent runtime.** `agent.run` (fusion-steps `agent.rs`) runs the Ask chat's loop: fusion-ask's new
  `agent` module builds the chat's `Sources` (the recordings, meaning, graph, fixes, conversations, web, the file's
  folder, the microVM shell of ADR-031 with the file's folder read-only at `/work/in`) and runs `research::Run` with an
  objective instead of a question. Endpoints, keys, the fallback model, JSON mode for models without tool calling,
  replies carried on past the output limit and the conversation compacting are the chat's.
- **Tools picked per node:** groups (`recordings`, `meaning`, `graph`, `fixes`, `conversations`, `web`, `files`,
  `shell`), single tool names, or `all`; `Sources::only` filters the specs the model sees and `tools::call` refuses
  any other (in the shell's bridged commands too). Default: recordings, meaning, graph, files, shell; web,
  conversations and fixes only when picked.
- **Limits in the shared loop:** `research::Limits` (tokens over the run, compact at a percent of the context, how much
  the recent part keeps, carry-on rounds) beside the run's steps and minutes; the chat runs with the defaults (85 %,
  35 %, 8: what it did before, so the chat is unchanged). `Run::instructions` and `Run::finish` replace the chat's
  opening and its out-of-budget prompt; `Run::follow_up` gives the node one turn to mend an answer not in shape.
  The node's params: max_turns 12, minutes 10, max_tokens 200000, context_tokens and answer_tokens (0: Settings ›
  AI's), compact_at 85, compact_keep 35, continuations 8, pages 5.
- **Answer:** JSON checked against the node's schema (default: summary, tags, items with confidences, metadata,
  confidence); items kept as an `agent` derivative (results in search, ADR-044) and their labels as text; `metadata`
  as model facts only when `facts` is on. Role extract. Tokens are the run's cost. The state is the item's checkpoint,
  so a retried agent goes on from its last step. Lane `remote:llm:<endpoint>`.
- **`llm.judge`** (`judge.rs`): each item scored 0 to 1 with a reason against the text (40 a call, through steps'
  `Model`, so the gate, lanes and budgets apply); `low` carries nothing when none is under the threshold.
- **Built-in flow `entities-check`** (manual): `llm.prompt` (entities as JSON) → `llm.judge` → `control.if`
  (`/low_count > 0`, its `then` into the agent's `go` and `data`) → `agent.run` → `control.merge`.

**Names** (one-way doors picked by the thread, owner to confirm): `agent.run`, `llm.judge`, `entities-check`, the
derivative kind `agent`, the params above.

**Refine later:** the shell's microVM never ran in the cloud box (no `--features sandbox` there); per-call budget
checks once the spend ledger lands (it hooks `fusion_ask::llm::Client::chat`); a canvas editor for the tool picker
(today a list of words); an agent writing tags and metadata through the search/metadata thread's nodes as tools.

## ADR-065: AI spend and budgets: every model call priced and written down, budgets as a guard, and budget nodes
Status: accepted (2026-12-04; the owner's "define ... a default budget ... workflow for workflow per item ... or a
monthly budget ... take default pricing or ask user if it is paid or not ... user can also use if else conditions or
calculations or date ... to calculate if the budget allows user to actually selectively send this").
Context: model calls counted only tokens, per run (`budget.max_cost`, P6), and only in flows; the chat, the app's own
AI work and remote training weren't counted at all, nothing knew a free local model from a paid one, and a flow had no
way to look at what was left before it sent a call.
Decision:
- **Crate `rust/spend` (fusion-spend)**, no fusion-* or pytts-* dependencies: the ledger `<home>/spend.db` (table
  `calls`: when, the month and day in local time, source `flow|chat|agent|training|app`, flow, run, node, item,
  resource, endpoint, provider, model, tokens in and out, USD, paid, estimated); prices `<home>/prices.json`; budgets
  `<home>/budgets.json`. One process-wide ledger (`fusion_spend::install`, done by the app at start).
- **Prices** (USD per million tokens), first found: the user's entry for the endpoint (by id, provider or server;
  `paid: false` makes it free); the user's entry for the model (a `*` pattern); free when the server is on this
  computer or the local network; Fusion's default table (dated, labelled an estimate); else a fallback ($5/$25,
  estimated) so an unknown paid model still counts.
- **Budgets**, none by default: a calendar month (all calls), a workflow's month, a run and an item (one resource in a
  run), the last two as defaults with per-workflow overrides. `on_over`: `queue` (default; the call is refused before
  it is sent and a flow item is blocked on `budget`, released when budgets are saved, a new month, or the engine's
  usual look) or `stop` (it fails).
- **The guard is in the clients**, so nothing can go round it: fusion-reads' `llm::Client::chat` (every LLM node, the
  judge, the app's AI work) and fusion-ask's `llm::Client::chat` (the chat, the agent node). Before a call: the prompt's
  tokens (3.5 characters a token) and the answer's most (`max_tokens`) priced, added to what's spent plus what calls
  still running hold (a ticket), checked against each budget. After: the tokens the provider reported (else
  estimated) priced and written, the hold let go. The flow context reaches the chat's client as a tokio task-local
  (`fusion_spend::scoped`); steps' `with_model` sets it on the client.
- **Nodes, not a subsystem:** `budget.state` (query: spent and left per budget, the tightest `remaining`, today's date
  parts), `budget.estimate` (query: the cost of a call with this text on the model the params pick, `fits`),
  `budget.check` (control: the value on `ok` or `over`, with `keep`), and `math.expr` (control: an expression over
  inputs `a`..`d` and today's date, objects' fields by name, an unset budget infinite; `then`/`else` on a boolean).
  `math.expr` uses evalexpr 11.3.1, the last MIT release (12 and later are AGPL).
- **Routes** `/api/spend` (a month's report), `/api/spend/calls`, `/api/spend/runs/{run}`, `/api/spend/budgets`,
  `/api/spend/prices`, `/api/spend/estimate`; Settings › AI spend; each workflow's card and each run's page show spend.
Consequences: the run's own `budget.max_cost` (tokens) stays as it was. Every LLM error gains `over_budget`. Calls a
plugin makes through `fusion.http` aren't priced yet (a compute plugin's reported `cost` should go to
`Spend::record_usd`). New one-way doors the owner should confirm: the file names `spend.db`, `budgets.json`,
`prices.json`, their keys, and the node ids `budget.state`, `budget.estimate`, `budget.check`, `math.expr`.

## ADR-066: Search, metadata and tags as nodes; voices and faces indexed, searched and tagged by flows
Status: accepted for building (2026-12-04; the owner's "dedicated nodes for searching ... first class citizen ...
metadata conditions, get metadata, put metadata, update metadata ... index voices, search from the indexed voices, as
well as index faces ... tagging people with faces as well", and "be able to tag any resource ... a metadata field
called tags ... added by a plugin or by a workflow ... use tag as a trigger"). The names below are one-way doors (saved
flows, plugins and searches carry them): **confirmed by the owner on 2026-12-05**.
Context: a resource's facts (`resource_facts`, ADR-047) had no row of the person's own that nodes could change, so
nothing but the file's own sources set metadata; the graph, transcripts, results and faces could be searched only from
the API and the web app; voiceprints were kept only for recordings (speakers), and faces were named only by group.
Decision:
- **Tags** are the key `tags` in the person's own facts row (`source = 'user'`, `producer = 'user'`): a list of texts,
  each trimmed, inner spaces one, lower case, at most 100 characters, once (`fusion_flow::tag_norm`); at most 200 a
  resource. Everything the person, a node or a plugin sets goes in that one row, changed in place, so the person's
  value wins over the file's own (FactSource::User is the best source).
- **A change** is `fusion_flow::MetaChange {set, remove, tag, untag}` (dot paths in `set`/`remove`); `StepOutputs.meta`
  carries it from a node, the plugin contract's reply `metadata` from a plugin. Only roles that may write facts (all but
  Output, Control and Query) may give one. The core makes it in the commit's transaction (fusion-resources `metadata::change_in`).
- **The event:** each tag new to a resource is published after the commit, on the app's bus, as
  `{"type": "tag.added", "resource": <id>, "tag": "<tag>", "by": "user" | "step:<node kind>"}`. The `tag.added`
  trigger itself is the workflows thread's (HookEvent, `wakes`).
- **Conditions:** the fact test gains `cmp: "like"` (case and end spaces ignored; contains; any item of a list) and
  dot paths in `key` (`exif.make`). A run's facts are read again at each item, so a node's change is seen by an if
  after it.
- **Nodes** (fusion-steps): `meta.get`, `meta.put`, `meta.update`, `tag.add`, `tag.remove`, `search.tags`,
  `search.graph` (exact, contains or fuzzy by Jaro-Winkler over names and other names), `search.content`
  (transcripts, results, files; typo-tolerant through the search index), `voice.index`, `voice.search`, `face.index`,
  `face.search`, `face.tag`.
- **Voices indexed from flows** go in a new extension table `voice_prints` (extension `fusion_voices`: resource,
  speaker, model, unit float16 vector, seconds, the `voices` row it was named after, how alike), named after the
  closest person at least `group_sim` (0.70) alike, one person per resource. Faces stay in `face_prints` (ADR-049);
  `face.tag` and the web app's per-face naming use `POST /api/faces/name {prints, name}`. A face's person is the same
  `voices` row as their voice (people are the hub). Face recognition stays opt-in and local: with it off, Index faces keeps nothing,
  and Face search and Tag a person's face fail saying to turn it on.
- **Routes** for agents: `GET`/`PATCH /api/resources/{id}/metadata`, `POST /api/resources/{id}/tags`, `GET /api/tags`,
  `GET /api/tags/resources`.
Consequences: a forward-only, additive change (a new extension table, a row kind that already existed); nothing changes
for a resource until something tags it or sets its metadata. Renaming `tags`, the event's shape or a node kind later
would need a migration of saved flows.
Amended 2026-12-07 (owner: "on person profile/voices page, show suggestions for near or close voices and face page
shows faces", "allow listening to each voice labelled person on the page as well"): a person's page suggests voices
and faces that are close to theirs and aren't theirs, to confirm or turn down. Additive and forward-only:
`fusion_voices` v2 adds `speaker_rejects(speaker_id, voice_id)` (a speaker said not to be this person, never
suggested for them again; the faces' `face_rejects` plays the same part). Voices are compared by the person's
`voices.centroid` against every recording's speaker centroid (cosine, at least 0.45 by default, the unnamed speakers'
own suggestion bar); faces by the mean of the person's prints, at least the Faces page's group threshold, leaving out
faces the user named for someone else. Routes: `GET /api/voices/{name}/suggestions|clips`,
`POST /api/voices/{name}/reject|unreject`, `GET /api/faces/suggestions`, `POST /api/faces/reject|unreject`.
Confirming uses the existing `POST /api/speakers/name` and `POST /api/faces/name`. A clip is a speaker's longest turn
from its start, at most 8 s (`turns`, else their first voiceprint window). Nothing about a person is inferred beyond
whose voice or face it is.

**Amended 2026-12-26: voices a workflow found are suggested too.** `fusion_voices` v3 (additive, forward-only):
`voice_prints` gains `confirmed`, `t0`, `t1` (the clip), and `voice_print_rejects(print_id, voice_id)` plays
`speaker_rejects`' part. A suggestion carries `print` in place of a speaker's `id`. New route `POST
/api/voices/{name}/prints` (`{prints, undo?, was?}`); `reject` and `unreject` take `prints` beside `ids`. A name the
owner confirmed, or turned down, outlives the workflow indexing that file again (matched by voice, cosine 0.9). A
confirmed print links the file to the person's Resources tab, the people graph and the archive copy's metadata.

## ADR-067: Sensitive content in pictures (P10): `image.moderate`

**Date:** 2026-12-04. **Status:** accepted (owner's standing go-ahead for P10; owner can still veto before release).

**Decision.** One atomic node, `image.moderate`, not in a built-in flow. Nudity from AdamCodd's ViT NSFW detector
(Apache-2.0, quantized ONNX, 88 MB, pinned, first use; 384 px, two logits); violence and weapons from CLIP (the
models `image.embed` uses), a softmax at ×100 over three prompts each and eight ordinary ones (a kitchen knife on a
board among them), each category's prompts summed. Each is a likelihood 0-1; flagged at 0.5 (the node's `flag_at`).
Out: the fact `moderation` `{nudity, violence, weapons, flagged}`, a `moderation` derivative with flagged items, the
`tags` port. No words go into search: a flagged picture isn't found by "nudity", only filtered by the fact. These
are guesses about the picture, never a person's trait.

**One-way doors.** Node id `image.moderate`; fact `moderation` and its keys; derivative kind `moderation`; the model
name `vit-nsfw-q+clip-vit-b32-q`.

**Alternatives.** CLIP alone for nudity too (weaker on it); a vision LLM (slow, may refuse); NudeNet (boxes, but
AGPL-licensed weights in some releases).

## ADR-068: What people and their apps wrote about a picture (P10): `meta.sidecar`; `source.scan` is ADR-060

**Date:** 2026-12-04. **Status:** accepted (owner's standing go-ahead for P10; owner can still veto before release).

**Decision.**
- One atomic node, `meta.sidecar` (extract, io lane, memo off because sidecars change beside a file that doesn't),
  for pictures and videos. It reads XMP inside the file (the first 4 MB), an XMP sidecar beside it (`<stem>.xmp`,
  `<name>.xmp`) and Google Takeout's JSON (`<name>.json`, `<name>.supplemental-metadata.json` and the shortened
  names Takeout cuts long ones to). A sidecar wins over the XMP inside; Takeout fills what both leave out.
- Read: `dc:title`, `dc:description`, `dc:subject` (keywords), `xmp:Rating`, `photoshop:DateCreated` /
  `exif:DateTimeOriginal` / `xmp:CreateDate`, `exif:GPSLatitude`/`GPSLongitude` (every XMP form), IPTC Core location
  and `photoshop:City/State/Country`, people from MWG face regions (`mwg-rs:Name`), Microsoft Photo regions and
  `Iptc4xmpExt:PersonInImage`; Takeout's title (not when it is only the file name), description,
  `photoTakenTime`, `geoData` then `geoDataExif` (0,0 is none), `people`, `favorited` (rating 5).
- Out: sidecar facts `{title, description, keywords, rating, taken, latitude, longitude, place, people, from}`,
  only the keys written, so `meta.place` names a Takeout fix when wired after it; and `sidecar` words (title,
  description, keywords, place, people). quick-xml (MIT) reads the XMP.
- IPTC-IIM (the binary APP13 block) isn't read: the apps that write it also write XMP.
- **`source.scan` is not built.** Its job, other kinds of file in watched folders, is ADR-060's: a folder's `kinds`
  take pictures, documents and the rest and catalogue them as resources. A second scanner would be a second
  subsystem for one job.

**One-way doors.** Node id `meta.sidecar`; the fact keys above; text kind `sidecar`; `from` values `xmp`,
`xmp-sidecar`, `takeout`.

**Not done.** Tagged people's names are facts and words, not yet linked to the people the Faces page names (the face
regions' boxes could name faces directly); writing XMP back.

## ADR-069: Tagged names in written metadata point to person records

**Date:** 2026-12-04. **Status:** accepted (owner's go-ahead via the coordinator: "people stay the hub").

**Decision.**
- `meta.sidecar` links each name it reads (MWG and Microsoft face regions, `PersonInImage`, Takeout `people`) to
  the one person record of that name, the same `voices` row faces and voices use (`faces::person`, made when there's
  none, matched case-insensitively).
- The link lives in a new table, `tagged_people(resource_id, voice_id, source, name, created)`, keyed by
  (resource, person, source). Each run replaces that resource's `sidecar` rows, so names taken out of a sidecar
  drop their tag. Deleting a resource or a person removes their rows; merging two people moves them.
- Finding a person's pictures (`face.search` by name, `/api/faces/prints?person=`) adds the pictures they're tagged
  in after the ones their faces are in, marked `how: "tagged"` with the `source`. The person page's Faces tab lists
  them.
- No face is named from a region's box yet: a tag says who is in the picture, not which face.

**One-way doors.** Table `tagged_people` (forward-only, created with `IF NOT EXISTS` in the faces extension's step 2);
`how` value `tagged`; `source` value `sidecar`.

**Not done.** Naming faces from region boxes; tags from other sources (mail, documents) use the same table with their
own `source`.

## ADR-070: A built-in picture captioner (BLIP-large on candle)

**Date:** 2026-12-04. **Status:** accepted (coordinator's go-ahead: "a built-in local captioning model (permissive
licence, ONNX or candle) so image.caption works without a remote model").

**Decision.**
- Model: Salesforce's BLIP-large captioner (BSD-3-Clause), quantized to q4k by candle's maintainers
  (`lmz/candle-blip` at `73d3c462`, 271 MB, plus its 0.7 MB tokenizer). Both are pinned by revision, size and SHA-256
  and download on first use into `<cache>/blip`. It runs on candle-transformers' `quantized_blip` (MIT/Apache-2.0),
  which joins fusion-candle. Greedy decoding writes at most 40 tokens, on the CPU (Metal on Macs). A picture takes
  about 1 s on a laptop CPU.
- Why not the others: Florence-2 (MIT) captions better, but needs four ONNX graphs and a hand-written
  encoder-decoder loop with no Rust implementation to reuse. Moondream 2 is 1.9 GB. ViT-GPT2 writes weaker captions.
  BLIP comes with tested Rust model code.
- New atomic node `image.describe` ("Describe picture (built-in)", extract, CPU class). `image.caption` stays the
  vision-language-model node, unchanged, so no existing default moves. Both write the same `caption` derivative
  (`{caption, activities, model}`, with model `blip-large-q4k` here and activities empty) and `caption` words, so
  either can stand in for the other.
- fusion-images gets `describe` (384 × 384 squeeze, CLIP normalisation; BLIP's made-up "arafed"/"araffe" and an
  opening "there is" dropped) and `infer::set_caption_runner`. The app registers BLIP behind that runner, as it does
  the ONNX models.

**One-way doors.** Node id `image.describe`; model name `blip-large-q4k` in kept captions; runner id `blip`.

**Not done.** Florence-2 (detailed captions, OCR, regions) as a later, better built-in. Captions for video keyframes
come through `video.frames` into this node, as they do for the others.

## ADR-071: Florence-2 as a second built-in captioner, finder and reader

**Date:** 2026-12-04. **Status:** accepted (coordinator's go-ahead: "Florence-2 (MIT) as a richer built-in option
for image.describe, plus OCR and grounding if it comes cheaply. Keep BLIP as the light default").

**Decision.**
- **Model:** Microsoft's Florence-2 base, fine-tuned (MIT), in onnx-community's int8 export at `e88a44ea`. Four
  graphs (vision encoder 94 MB, word vectors 39 MB, encoder 44 MB, decoder without past 98 MB) and the tokenizer,
  275 MB in all. Each is pinned in fusion-ml's model list and downloaded on first use. They load as "heavy" models
  under the memory limit (ADR-053) and are let go when idle.
- **Generation** is `fusion_ml::florence::generate`:
  - the picture's 577 vectors, then the task prompt's, go through the encoder;
  - the decoder starts at token 2, with BOS forced, and runs greedy, with no 3-gram repeated (as the model's
    generation settings ask), up to 256 tokens;
  - with no past cache, each step re-runs the short decoder sequence.
  - On a laptop CPU, a short caption takes about 3 s and grounding about 2 s. Beam search (the model's default of 3)
    isn't done.
- **Runner:** it is behind fusion-images' caption runner. The runner now takes a prompt (BLIP ignores it), with ids
  `blip` and `florence-2`. fusion-images `florence` builds the 768 × 768 ImageNet-normalised pixels and the task
  prompts, and turns `<loc_N>` tokens (thousandths) into boxes: 4 per box, 8 per OCR quadrilateral.
- **No new nodes; a param on three existing ones.** Their defaults are unchanged:
  - `image.describe`: `model` (`blip` by default, or `florence-2`) and `detail` (`short`, `detailed`,
    `paragraph`);
  - `image.find`: `model` (`owlv2` by default, or `florence-2`, phrase grounding per query, certainty 1.0);
  - `image.ocr`: `engine` (`ocrs` by default, or `florence-2`, which reads text with regions, lines top to bottom).
  - Results keep their shapes: `caption`, `found` and `ocr`, with model name `florence-2-base-ft-q8`.

**One-way doors.** Param names and values above; model name `florence-2-base-ft-q8`; runner id `florence-2`.

**Not done.** Beam search; a past-key-value decoder (faster long answers); Florence-2's other tasks (dense region
captions, segmentation polygons); Florence-2 large.

## ADR-072: Documents read in the binary; scanned pages read by OCR; any document made a searchable PDF/A with anytopdf

**Date:** 2026-12-04. **Status:** accepted (the owner said "sure" to the coordinator's next unit: atomic document nodes,
PDF text with an OCR fallback reusing image.ocr, DOCX, XLSX, PPTX, Markdown, HTML and EPUB to text, page and section
splitting, metadata, conversion to PDF; integrate anytopdf-rs rather than reinvent; pure Rust in the single binary).

**Decision.**
- **A crate `rust/documents` (fusion-documents)**, its own workspace like fusion-mail, depending on fusion-steps and
  fusion-vision. Every reader gives one shape: a `Doc` (format, metadata, parts: pages, slides, sheets, chapters or
  sections by heading).
- **Libraries (all pure Rust, permissive):** PDF text with lopdf 0.44 (anytopdf's own extractor and its 64 MB
  inflate cap per page, not pdf_oxide as the plan said: one PDF parser fewer, as anytopdf-pdf brings lopdf anyway);
  PDF metadata and page drawing with hayro 0.9 (Apache-2.0/MIT; standard fonts and CMaps embedded; JBIG2, CCITT and
  JPEG 2000 scans decoded in Rust); Word, PowerPoint, OpenDocument and EPUB as zip (already in the binary) plus
  quick-xml (already in the binary); spreadsheets with calamine 0.39 (MIT); Markdown with pulldown-cmark (MIT); HTML
  with scraper (already in the binary); plain text with chardetng and encoding_rs. No pdfium, Poppler or LibreOffice:
  Office files are text only (§0, 2026-12-03).
- **anytopdf integrated, not copied:** `anytopdf-pdf` and `anytopdf-core` are git dependencies pinned to
  `cdce7540` (MIT OR Apache-2.0), as §0 allows (anytopdf-pdf with -core only). `doc.to_pdf` builds anytopdf's
  `DocumentGraph` (text units, or visual units with positioned OCR annotations) and renders it with `PdfARenderer`
  (PDF/A-3a, tagged, DejaVu Sans bundled). anytopdf-pdf needs printpdf 0.12.8 (0.12.14 moved to lopdf 0.47), so the
  lock files pin printpdf at 0.12.8 (`cargo update -p printpdf --precise 0.12.8`).
- **OCR** reuses image.ocr's reader (fusion-vision `Ocr::shared`, ADR-046) and its helpers (`kept`, `items`) over
  pages hayro draws; only pages with fewer than 16 letters or digits of their own are read unless asked.
- **Nodes** (names are one-way doors picked by the thread, owner to confirm): `doc.meta` (meta), `doc.text` (extract;
  texts `page` with the page number, or `body`; derivative `pages`), `doc.render` (derive; `page_image` per page,
  key `page=NNNNN`), `doc.ocr` (extract; `ocr` derivatives and texts per page), `doc.split` (derive; derivative
  `chunks`, key `by=<how>`), `doc.to_pdf` (derive; derivative `pdf`, key `pdfa`). Built-in flows `document`
  (resource.added + manual: meta, text, ocr, split) and `document-pdf` (manual: text, ocr, to_pdf), brought by the
  crate like fusion-mail's `email`. Per-source kinds and flows (ADR-060) apply: `kinds` must include `document`, and
  `flows: {"document": false}` keeps it off a source.
- **Limits:** zip entries 256 MB, a zip 1 GB (zip bombs refused), 64 M characters of text, 200,000 rows a sheet,
  100,000 PDF pages, drawn pages at most 10,000 px a side.

**Consequences:** additive (no stored data changes shape; new derivative kinds and texts only). The binary grows by
hayro's fonts and CMaps and krilla. `.doc`, `.ppt`, `.rtf`, Outlook `.msg`, XPS and Visio are refused with a plain
message (refine later). anytopdf's PDF metadata title is its own ("anytopdf") until anytopdf-pdf takes a title from
the graph (an upstream change).

## ADR-074: Pictures looked at by themselves: the built-in `pictures` workflow

**Date:** 2026-12-07. **Status:** accepted (the owner asked why the picture nodes never ran; the audit of 7 Dec found
CLIP, objects, captions, moderation, sidecars and OCR on photos in no workflow, and kind `image` with no automatic
one). The flow id `pictures` is a name folder options carry (`flows: {"pictures": false}`): picked by the thread,
owner to confirm.

**Decision.**
- A built-in flow `pictures` (resource.added + manual, takes kind `image`): `image.meta` → `meta.place`,
  `meta.sidecar`, `image.decode` → (`image.colors`, `image.codes`, `image.phash`, `image.embed`, `image.detect`,
  `image.describe` with BLIP, `image.moderate`), and `image.ocr` on the picture. The model steps read the decoded frame,
  so RAW, HEIC, TIFF and GIF go the same way as JPEG. `image.caption` (a vision model server) and `image.find` (needs
  words) stay out; faces are their own flow (ADR-073).
- `picture-facts` stays as it was (manual), for those who want the steps with no model only.
- On by default, like `document` and `video-frames`: models download once on first use, pinned by checksum;
  `FUSION_MODEL_DOWNLOAD=0` stops that. A source keeps it off with `flows: {"pictures": false}` (ADR-060).
- Older pictures: a new flow's live run starts at the catalogue's head, so nothing old is touched by itself. "Look
  at my pictures" (Files page; Search page beside picture results) starts a background run over scope all; memo keys
  skip what was done.
- Agents: MCP tool `search_pictures` over `GET /api/pictures/search`.

**Consequences:** additive (new results only, no stored data changes shape). Each new picture costs a few seconds of
CPU and about 600 MB of models on first use.

**Amended 2026-12-07 (video keyframes).** `image.embed` takes an optional `frames` (a video's keyframes) and accepts
video: a vector per keyframe in `picture_vectors` (key = the keyframe's key, `t=000012.500`), `tags` derivatives and
words at the keyframe's time. `video-frames` goes to v4 (after v3, ADR-075) with `embed` after Keyframes. `nearest` (picture search) now
gives each hit's `name`, `kind`, and for a keyframe `t` and `image` (the keyframe derivative's file URL). Additive.

**Amended 2026-12-08 (photo text by meaning; find by words with no flow).** The audit of 8 Dec found text read off
photos missing from search by meaning and `image.find` in no default flow. (1) `pictures` goes to v2: `text.embed`
(ADR-075) after `image.ocr` (`ocr.text` → `meaning.after`), as in `video-frames`. Older pictures need nothing: the
app's meaning backfill already takes every resource with `ocr`/`caption` text. (2) `image.find` needs words, so it
can't sit in an automatic flow; instead `GET /api/pictures/search` takes `boxes=1` (and `boxes_top`, default 12):
OWLv2, the same model and certainty as `image.find`, looks for the search words in the closest hits and adds
`found: [{label, confidence, box}]` to each (box as fractions). Read only: nothing is kept, so a search is never a
write. A model that won't load gives `boxes_error` and the hits as they were. Search page: a **Show where** switch
(off by default: 155 MB and about a second a picture; kept in the browser). MCP `search_pictures` takes
`show_where`. Additive: no stored data changes shape; the flow id and node ids are unchanged.
## ADR-073: Faces found and recognised by themselves, in videos' keyframes and in pictures

**Status:** accepted, 2026-12-07 (owner's standing autonomy; the owner asked for faces to be recognised from video
files by themselves). Builds on ADR-048 (faces found), ADR-049 (recognition, off until turned on), ADR-060
(automatic runs and `Host::admits`), ADR-066 (face nodes).

- **The gap.** Detection, prints (SFace), the face index, matching to person records and the Faces page were built,
  but no built-in flow ran them: turning "Recognise faces" on did nothing until the owner composed a flow, and
  `image.faces` read only a picture, never a video's keyframes.
- **`image.faces` takes keyframes.** A new optional `frames` input (Keyframes' `FrameSet`) and videos in `accepts`:
  the faces on each keyframe, a `faces` derivative per keyframe (key the keyframe's `t=…`, at its time, parent the
  keyframe) and a `face` crop per face, key `t=000012.500/face=000`. Each detection item also carries `key`,
  `frame` and `t`. Pictures are unchanged (`face=NNN`). A video with no keyframes fed has no faces.
- **Matching per frame.** `faces.match` and `face.index` take each item's `key` (else `face=NNN`) and match frame by
  frame (`faces::index_frames`): two faces on one frame are never the same person, one person is found on frame
  after frame and their unnamed faces join the earlier frames' group. `faces.match`'s `people` fact names each
  person once.
- **Two built-in flows.** `video-faces` ("Faces in videos": Keyframes → Faces → Who is in it; triggers
  `media.added`, `resource.added`, manual) and `picture-faces` ("Faces in pictures": Faces → Who is in it;
  `resource.added`, manual). Keyframes has `video-frames`' settings, so its frames are made once (same memo key).
- **Off means off.** Automatic runs of the two flows are admitted only while `faces.json` says `recognize: true`
  (`builtin::runs_by_itself`, called from the app's `Host::admits`): with recognition off nothing new is detected or
  printed. Runs started by hand always go.
- **Files already here.** Turning recognition on in the Faces page also starts both flows over everything, in the
  background; the page's "Find faces in my files" does it again. Agents do the same with `POST
  /api/flows/{video-faces|picture-faces}/runs {"scope": {"by": "all"}, "backfill": true}` or `fusion flow run`.
- **Engine.** A node's optional resource input that can't hold the resource (a picture input, given a video) no
  longer makes the node skip it: the step works from its other inputs. This also fixes `video-frames-upscale`,
  whose upscaler was skipped over videos.

One-way doors this fixes: the flow ids `video-faces` and `picture-faces`, the keyframe face key
`<keyframe key>/face=NNN`, and the items' `key`, `frame` and `t`. Additive: no stored data changes shape.

## ADR-075: Files' text searched by meaning beside the recordings (`text.embed`)

**Status:** accepted, 2026-12-07.

**Context:** documents' pages, emails and the text read from scans, pictures and video keyframes were kept in
`resource_text` and searchable by words only, though the nodes' help said "by meaning". Search by meaning (Ask's
`search_meaning`, in the app and over MCP) covered the recordings' passages alone.

**Decision:**

- **One index, one model.** The files' passages go in the same `lancedb/vectors.db` as the recordings', in tables of
  their own (`text_chunks`, `text_index`), embedded with the model Settings › Ask chooses (rag.rs `Embedder`, its
  adapter included). Code: `fusion_reads::rag_texts`. Kinds searched: `page`, `body`, `subject`, `ocr`, `caption`
  (labels and cells stay words only). A file's rows, in order, the same text twice in a row once (keyframes repeat),
  are packed into passages of about 1,400 characters with its title or name at the head; a digest of what they're
  made from keeps a file from being embedded again until its text changes.
- **A node in the default flows.** `text.embed` ("Index text by meaning", role extract, input `after: Any`, outputs
  `passages`, `skipped`; params `paid`, `force`), last in `document` (v2), `email` (v2) and `video-frames` (v3). A
  new name in saved flows: picked by the thread under the owner's standing autonomy; rename before others build on
  it if the owner prefers another.
- **Costs decide when.** Embeddings that cost nothing (fastembed in the binary, Ollama, LM Studio) are made at once,
  and the app catches up older files in the background a minute after it starts. An AI provider's embeddings are
  made only when the node's *Paid embeddings too* is on or the owner builds the index in Settings › Ask (which now
  covers files too). The node then puts out why it skipped instead of failing.
- **Search.** `search_meaning` searches both and merges them by closeness; a file's passage is cited `[x12 p.3]` or
  `[x12 @ hh:mm:ss]` (resource_info opens it). A conversation scoped to a collection or a recording searches only the
  recordings, as before.

**Consequences:** additive: two new tables in vectors.db, made on first use; nothing in the catalogue changes shape.
The first file indexed with the built-in model downloads it once (Qdrant's quantised ONNX copy), as for recordings. Exact search
over every passage, like the recordings'; an approximate index is for later, at hundreds of thousands of passages.

## ADR-076: Namespaces (Work, Home, ...): one home folder each

**Status:** accepted, 2026-12-08 (the owner said to merge all open PRs, this design among them; proposed 2026-12-07).

**Context:** the owner wants separate spaces inside one install, such as *Work* and *Home*, each kept apart in every
way (sources, catalogue, people, flows, settings, chats, datasets), a menu to switch between them quickly (drag to
reorder), search in the app with the namespace as a facet (this one, some, or all), and MCP able to list namespaces
and search one or all of them. Today everything an install keeps is under one home folder (`brand::home`:
`pytts.db`, `config.yml`, `flows.db`, `ask.db`, `lancedb/`, `derived/`, `datasets/`, `telegram.json`, `web.token`,
...), and the server holds its home in process-wide `OnceLock`s (`place.rs`, `settings.rs` `Paths`).

**Decision:**

- **A namespace is a home folder.** Everything that is the user's data or settings stays per home, so each namespace
  is apart in every way with no new filtering code and no catalogue column. Nothing is shared but downloaded models.
- **The existing home is the namespace `default`, unchanged.** No file moves, no catalogue change: upgrading does
  nothing to the owner's data. Its display name can be changed (to "Home", say); its id stays `default`.
- **Other namespaces live in `<home>/spaces/<id>/`**, each a full home made on first use (its own `pytts.db`,
  `config.yml`, `flows.db`, token, ...). Backups, offsite copies and anything that walks the home skip `spaces/`
  (each namespace has its own backup settings).
- **The list is `<home>/namespaces.json`**: `{"version":1,"active":"default","order":["default","work"],
  "spaces":{"default":{"name":"Home"},"work":{"name":"Work","color":"#..."}}}`. Ids are lowercase slugs
  (`[a-z0-9-]{1,32}`), chosen from the name at creation and never changed; names, colours and order are free to
  edit. Deleting a namespace moves its folder to `<home>/spaces/.trash/` (undo), never removes it.
- **Shared, not copied: models.** `models/`, `whisper.cpp/`, model downloads in `cache/`, the Python runtime and the
  web app come from the top home through one helper (`brand::shared_home`), so a new namespace downloads nothing
  again. Everything else (including tune adapters and voice/face prints) is per namespace.
- **Switching restarts the server on the other home** (the front door re-runs itself with `FUSION_HOME` set; the
  desktop shell and `fusion serve` do the same), and the page reloads. A namespace that isn't open does no
  background work; its watched folders catch up when it is opened. Keeping several running at once (one `fusion
  serve` per namespace on its own ports) is a later, two-way change: it changes processes, not files.
- **Searching others reads their files.** In-app search gets a *Namespace* facet (this one by default; tick others or
  all) with a count per namespace. Other namespaces' catalogues and vector stores are opened read-only from disk, so
  no other server needs to run. Each hit carries its namespace id.
- **MCP:** a new tool `list_namespaces` (id, name, active, counts). Read tools (`search_words`, `search_meaning`,
  `search_pictures`, `search_faces`, `graph_find`, `recording_info`, `read_recording`, ...) take an optional
  `namespace`: omitted means the active one, an id means that one, `all` means every namespace. Ids inside a
  namespace are unchanged; across namespaces a recording is cited `[#work/42 @ hh:mm:ss]` and the tools accept that
  form. No MCP tool writes to a namespace other than the active one.
- **Switcher:** the namespace menu at the top of the sidebar: the current name and colour, the list in your order
  (drag to reorder), `Ctrl/Cmd+1..9` to switch, *New namespace* (name only, Enter creates and switches), rename and
  delete with undo. The same is reachable over the API (`/api/namespaces`), the CLI (`fusion ns list|new|use`) and
  MCP (list only; switching stays the user's).

**Consequences:** additive and reversible for existing installs: nothing moves; `namespaces.json` and `spaces/` appear
only when a second namespace is made. Disk: each namespace has its own catalogue and indexes; models are shared.
RAM: unchanged (one server at a time). Switching takes a server restart (a few seconds). One-way: the folder layout
(`spaces/<id>/`), the file `namespaces.json`, the id `default`, and the `#<ns>/<id>` citation form, which MCP clients
and saved flows may carry.

**Amended 2026-12-08 (as built):**

- **Shared things are links.** A namespace's home links `models/`, `whisper.cpp/` and `python/` (once the top home
  has them) and the files `web.token` and `node.key` to the top home's, made when it's created and checked each
  time it opens (`fusion_config::namespaces::link_shared`). So every code path that reads `<home>/models` works
  unchanged and signing in works in every namespace. Where links can't be made (Windows without the right), files
  are copied and folders left out (models download again).
- **The home rule.** `brand::home` is now the open namespace's home; `brand::root_home` is the top home. A process
  pins its namespace the first time it asks (`namespaces::current`), so a switch written meanwhile waits for the
  restart. `FUSION_NAMESPACE=<id>` picks one for a process. A space home keeps config.yml (the native settings place
  is one per install), and starts with the main namespace's addresses and ports (`INSTALL_SETTINGS`).
- **Switching** uses the existing restart (`fusion_server::ask_restart`, status 75, `fusion serve` starts the API
  again). Open pages' `/api/events` streams now end when the server stops: before, an open page kept the old API
  alive for as long as it stayed open, which blocked every restart (settings ones too).
- **The switcher** is in the header beside "Fusion", not the sidebar (always visible). Its keys are Alt+1..9 (Option
  on a Mac): Ctrl/Cmd+1..9 switch browser tabs, and Cmd+Shift+3..5 take screenshots on a Mac.
- **Search** across namespaces runs each one's catalogue search (`fusion_reads::catalog::search`) and puts the results
  one after another in the switcher's order, totals and facet counts added up. Relevance isn't comparable between
  catalogues, so results aren't interleaved. A row from another namespace has `namespace` and opens with `?ns=<id>`,
  which switches first; it can't be picked for batch actions.
- **MCP:** `namespace` is on Ask's recordings tools. The other API tools (pictures, faces, search_results, ...)
  work on the open namespace for now (refine later).

## ADR-077: OAuth 2.1 for the MCP server, with Fusion as its own authorization server

**Status:** accepted, 2026-12-07.

**Context:** the owner asked for the auth OpenAI's apps need (developers.openai.com/plugins/build/auth) so ChatGPT
can use Fusion's MCP server. ChatGPT takes no API keys or bearer tokens typed in: it signs in with OAuth (authorization
code with PKCE S256), finds the server's metadata from the 401, registers by Client ID Metadata Document or dynamic
registration, sends `resource` (RFC 8707) and wants `iss` in the authorization response (RFC 9207). The MCP
authorization spec asks the same of other remote clients. Fusion is one binary for one person: no identity provider,
no other service.

**Decision:**

- **Fusion is its own authorization server**, in pytts-mcp (`rust/mcp/src/oauth.rs`), on the MCP server's port, so it
  is reachable through the tunnel and nothing else of the app is. The issuer is the address a request came to
  (`https://<tunnel hostname>`, or `http://<host:port>` on this computer); the resource is `<issuer>/mcp`.
- **The owner allows each app**, on a page Fusion serves at `/oauth/authorize`: press Allow in Settings › MCP and
  remote access (the page polls and goes on), or paste the MCP token there (ten wrong tokens in ten minutes stop the
  form for a while). Deny sends `access_denied` back. Requests last ten minutes, in memory.
- **Clients:** an `https://` client id is a metadata document, fetched over https only (no redirects, 5 s, 64 KiB,
  never a private address, the resolved address pinned), kept an hour; other clients register at `/oauth/register`
  (at most 100; the oldest unconnected go first). Public clients only: `token_endpoint_auth_method` `none`.
  Redirect URIs: https, http on this computer (any port, RFC 8252), or an app's own scheme.
- **One scope, `fusion.read`** (the tools only read). OpenID scopes a client adds are ignored; others are refused.
- **Token formats (one-way door):** access tokens `fmcp_at_` + 32 random bytes in URL-safe base64, one hour;
  refresh tokens `fmcp_rt_` + 32 bytes, 30 days, replaced at each use, the previous one remembered so its reuse
  disconnects the app; codes `fmcp_code_` + 32 bytes, two minutes, once. Opaque, not JWTs: the server that checks
  them is the one that made them. Only their SHA-256 (hex) is kept.
- **Storage (one-way door):** `<home>/mcp-oauth.json` (owner-only, written whole): `{"version": 1, "clients":
  [{id, name, redirect_uris, how, created}], "grants": [{id, client_id, client_name, scope, resource, created,
  used, access, access_expires, refresh, refresh_expires, previous}]}`. Registered ids are `fmcp_client_<16 bytes>`,
  connections `fmcp_grant_<12 bytes>`.
- **The gate** takes the MCP token as before or an access token for the address the request came to; its 401 names
  the resource metadata. Tools carry `_meta.securitySchemes` `[{"type": "oauth2", "scopes": ["fusion.read"]}]`.
- **The app's API:** `GET /api/mcp` adds `oauth` (requests, apps); `POST /api/mcp/oauth/answer`,
  `POST /api/mcp/oauth/disconnect`.
- **Amended 2026-12-29:** the page can't count on its script (Cloudflare's Rocket Loader stopped it on the first
  try with the real ChatGPT): Continue on it posts `action=continue`, the same request again (same client, `state` and
  challenge) is the one already waiting, and the code is made when the page picks the answer up. `oauth` in
  `GET /api/mcp` adds `finishing`: allowed, and not picked up yet.

**Consequences:** additive: the MCP token and every client using it work as before; a new file appears once an app
registers or connects. A quick tunnel's address changes each start, so apps connected through it connect again.
Refine later: check ChatGPT's mTLS client certificate (needs TLS at the tunnel's edge, which Cloudflare ends),
`private_key_jwt` against the client's JWKS, a notification when an app asks, the profile tool for several accounts.

## ADR-086: Loops as nodes that run a body flow (`flow.for_each`, `flow.repeat`, `flow.input`, `flow.output`)

**Status:** accepted, 2026-12-08 (the owner asked for every open PR to be merged, taken as the OK for these names).

**Context:** the owner couldn't find a loop node, and asked for "while true" too. ADR-061 gave every node an `each`
(run once per element of a list input), set in the inspector's *For each* picker, which nobody finds, and left loops
that go round until something holds for later, since the engine runs no cycles (a flow is a DAG; memo keys, item
rows and the trace view all assume one item per node and resource).

**Decision:**

- **Loops run a body flow, as Rivet's *Loop Until* runs a subgraph,** instead of cycles in the engine. The body is an
  ordinary flow (build it, run it by itself, debug its runs); each element or round is one nested run of it on the
  same resource, exactly as `flow.call` runs a sub-flow (`control::run_sub`, shared). No change to the DAG, the memo
  keys or the item table.
- **Steps (fusion-steps `loops.rs`, group control, role Control):**
  - `flow.for_each` (*For each (loop)*): input `list` (Json); params `flow`, `max_items` (1,000; 1 to 10,000; a longer
    list fails), `on_error` (`stop` | `skip`); outputs `results`, `count`, `done`. Elements one after the other.
  - `flow.repeat` (*Repeat (while / until loop)*): input `value` (the first round's); params `flow`, `until` (an
    `OutputTest`, the if's test shape, on the round's result), `max_rounds` (100; 1 to 10,000), `wait_seconds`,
    `on_limit` (`stop` | `fail`); outputs `value`, `rounds`, `results`, `hit_limit`, `done`. No `until` and no stop is
    "while true", ended by the cap.
  - `flow.input` (*Loop input*): outputs `value`, `index`; params `value`, `index` are its test values.
  - `flow.output` (*Loop result*): inputs `value`, `stop` (anything arriving is a break); outputs `value`, `stop`.
    A round's result is the first Loop result's non-null value (no Loop result: every node's outputs, as
    `flow.call`'s `values`).
- **Handing the body its element: `RunOptions.input`** (fusion-flow): an object whose fields are laid over the params
  of the flow's `flow.input` nodes (`fusion_flow::INPUT_STEP`) for that run only, in the run's stored definition, so
  the run page shows what it was handed. `POST /api/flows/{id}/runs` takes `input` too (a bare value is `{"value":
  ...}`), so agents can run a body as a loop does.
- **Safety:** both caps are clamped to 10,000; the run's cancel token stops a loop between rounds, in a wait and
  inside a round (the child run is cancelled); a loop can't run its own flow, directly or through others
  (`control::CALLERS` widens `flow.call`'s check to the loop steps).
- **Flow pickers:** a param schema's `"x-pick": "flow"` makes the canvas show a picker of the workflows (the loops'
  body and `flow.call`'s flow).
- **Examples:** built-in `loop-body-example` (add 1, stop at 5) and `loop-example` (Repeat from 0 → 5 in five rounds;
  For each over [1, 2, 3] → [2, 3, 4]), by hand only.

**Consequences:** additive: older flows and older builds are unaffected (a flow using the new steps doesn't compile
on an older build, as with any new step). Each round costs a run row and the scheduler's turn (rounds wait 20 ms at
first, then up to 250 ms, to see their child finish), so loops suit tens to thousands of rounds, not millions.
Refine later: rounds folded under their loop in the Runs list (today each is a run of its own), opening the body from
the loop node on the canvas, elements side by side (`parallel`), and pruning old round runs.

## ADR-080: The mesh: Fusion is a Nebula certificate authority (part 1 of the mesh unit)

**Status:** accepted, 2026-12-07. The certificate design is a one-way door; the owner approved it on 2026-12-07.

**Context:** plan §0 (2026-12-03) agreed a mesh: Fusion machines and the owner's phones and laptops reach each other
privately through NAT, Nebula-compatible, managed by Fusion with nothing for the user to run, phones joining with
Mobile Nebula, Fusion the certificate authority (QR enrolment, one-click revoke). No Rust implementation of Nebula
exists that Fusion can use: the one Rust PKI crate (trifid-pki) is AGPL-3.0. Mobile Nebula's own enrolment
(Defined Networking's API) is fixed to api.defined.net, so it can't point at Fusion.

**Decision:**

- **Certificates exactly as Nebula makes them.** A new crate, `rust/mesh` (fusion-mesh), writes and reads Nebula's
  certificates both ways, ported from slackhq/nebula v1.12.0 (MIT): v2 (ASN.1 DER, the default since 1.10) and v1
  (protobuf). Every certificate is signed in both, like `nebula-cert`, and sent together, so old and new Nebula (and
  Mobile Nebula, on nebula 1.12) take them. Only Curve25519: Ed25519 signatures, X25519 host keys. Tests check
  certificates made by `nebula-cert` byte for byte (read, checked, fingerprinted, written back the same), and, with
  `FUSION_NEBULA_BIN`, that the real `nebula-cert verify` and `nebula -test` accept what Fusion signed and the
  configs it writes (`rust/tools/mesh_interop.sh` builds nebula from source to run it).
- **The CA.** One Ed25519 key, named "Fusion mesh <6 hex>", ten years, limited to the mesh's network. The key is a
  secret (`mesh-ca.key`, in `fusion_config::vault::FILES`): in the OS store when the home keeps its secrets there,
  else an owner-only file, in nebula-cert's PEM. Made only when the mesh is first used.
- **The network** is 10.73.0.0/16 (Lens's) by default; it can change only before anything is signed. This machine is
  the network's first address (10.73.0.1), groups `fusion-node` and `fusion-lighthouse`; its own X25519 key is
  `mesh-host.key`.
- **Lives.** Fusion machines' certificates last 30 days and are renewed when a third of their life is left (a thread
  checks every six hours); phones' and laptops' last a year, since they can't renew themselves ("Renew" signs a new
  one to scan).
- **Joining.** "Add a device" takes the device's own public key (Mobile Nebula: Share public key) and never sees its
  private key; with no key, Fusion makes the pair and shows the private key once, keeping nothing. The answer has QR
  codes for Mobile Nebula (certificate, CA, the private key when made here), a Nebula config for a laptop
  (lighthouse, relay, punching, a firewall letting `fusion-node` in, the blocklist) and the steps. Devices are
  grouped `fusion-device` plus their kind.
- **Revoking** puts every certificate a device was ever given on the blocklist that configs carry
  (`pki.blocklist`, `disconnect_invalid`); restoring is the undo. A revoked device can be removed only once its
  certificate has expired, so the blocklist keeps it out until then.
- **Surfaces.** `/api/mesh…` (GET, PUT; devices POST, GET, PUT, DELETE; reset), `fusion mesh …`, Settings › Mesh, and
  a read-only MCP tool `mesh_status` (no keys or certificates).

**Consequences:** additive: `mesh.json` and two secrets, made on first use; nothing changes for a home that never
turns the mesh on.

**Part 2, the tunnel (2026-12-07).** `fusion-mesh::tunnel` runs this machine as a Nebula host inside the binary while
the mesh is on (a thread started with the API; it rereads `mesh.json` every five seconds, so turning off, revoking
and renewing take effect at once). Ported from nebula v1.12 (MIT) as a responder and lighthouse: Noise IX over
Curve25519/AES-GCM/SHA-256 via snow's raw split, data sealed with the header as associated data and the counter as
the nonce behind the 8192-counter replay window, the handshake certificate rebuilt from the Noise static key and
checked against the CA of its version, life and blocklist, the answer in the device's certificate version, tests
answered, `RecvError` for unknown indexes, `HostUpdateNotification` (ack), `HostQuery` (reply plus a punch notice
to the queried device). Fusion's own address is a userspace IPv4/TCP stack (smoltcp, 0BSD): pings answered, TCP to
the web app's and the API's ports carried to loopback; a packet whose source isn't its device's certificate address
is dropped. A device on the mesh is therefore trusted like a local browser, which is why only the owner's CA signs
it. Device configs now listen on `0.0.0.0` (as Fusion does), not `[::]`, which fails where IPv6 is off. Checked
against nebula built from source: `rust/tools/mesh_interop.sh` runs `tests/tunnel.rs`, where the real nebula in a
TUN device of its own carries 26 KB of TCP through Fusion's tunnel and back. Not yet: relaying (`Control`
messages are ignored, so devices fall back to direct paths), this machine starting handshakes, IPv6.

**Amended 2026-12-14 (add a phone with one QR).** Settings › Mesh › **Add a phone** joins a phone with one QR code.
The QR holds a link, `http://<home-network address>:<port>/join/<token>`, to a small listener Fusion opens on all
interfaces on a random port only while the link is live (the web app stays on 127.0.0.1). The page offers Mobile
Nebula (0.8.1 or newer, for Add site › From file) and `fusion.yml`. The phone's key is now made on the computer, at
download, and sent once over the home network inside `fusion.yml` (certificate, CA, private key, lighthouse,
inline); Fusion doesn't keep it. The link works once and for 10 minutes, with a 128-bit random token; then, or on
Cancel or a new link, the listener closes. This trades some of the "key never leaves the phone" property for 14
steps instead of 21: someone on the same Wi-Fi who sees the traffic or the QR in those 10 minutes could take the key
first. The old public-key path stays, under the device form, for anyone who wants the key to stay on the phone. API:
`POST`, `GET` and `DELETE /api/mesh/phone`. Built against Mobile Nebula's source (PR #352); not yet tried on a real
phone.

## ADR-078: Every video looked at by itself; lookalikes, nearby and Find duplicates over pictures and frames

**Date:** 2026-12-07. **Status:** accepted (the owner asked for upscaling faces and frames, keyframes, objects, face
detection, scene detection and "the others" to run on videos, then pHash similarity, sorting, nearby, and find
duplicates on the System page). The table names below and the new node id `video.scenes` were picked by the thread.

**Decision.**
- `image.detect`, `image.describe`, `image.phash` and `image.restore_faces` take an optional `frames` (a video's
  keyframes) and accept video, as `image.ocr`, `image.embed`, `image.faces` and `image.upscale` already did. Results
  sit at each keyframe's time and under it (derivative `parent`). Step versions are unchanged (saved flows name them).
- New node `video.scenes` (derive, no model): keyframes in time order, a new scene where one's difference hash is more
  than 20 bits from the one before, or its brightness jumps by more than 40; scenes under 2 s join the one before.
  `scene` derivatives `scene=001` with t0/t1 and their keyframes; fact `scenes`.
- `video-frames` v5 (title "Videos: keyframes, scenes, text, objects, captions and faces"): after Keyframes, OCR (then
  meaning), CLIP, phash, scenes, objects, BLIP caption per keyframe (a repeat kept once), `image.faces` (finding
  only), `image.restore_faces` on keyframes that have a face (only the 512 × 512 faces kept, the keyframes left as
  they are), and `image.upscale` x2 with a new param `only_below: 720` (only keyframes whose longer side is under
  720 px: small videos, so HD videos don't double on disk). Finding faces is not recognition: `faces.match` stays in
  `video-faces`, opt-in (ADR-073). No node reads age, gender, mood or any trait.
- `fusion_pictures` v2: `picture_hashes(resource_id, key, hash)` (key '' for a picture, a keyframe's key for a frame),
  written by `image.phash`; pictures hashed before v2 are copied in from their `phash` fact when read
  (`lookalike::catch_up`). `lookalike_distinct(a, b)`: pairs the person said are not duplicates.
- Routes: `GET /api/pictures/similar` gains `key` (a keyframe), `by=copies` (perceptual hash, ≤ 10 bits) and
  `sort=date|name` (search too); `GET /api/pictures/nearby` (within `hours`/`km`, and a keyframe's neighbours within
  `around` s); `GET /api/library/duplicates` (same sha256 or content key; pictures within 8 bits, union-find; videos
  sharing ≥ 60% of the shorter one's keyframes within 3 bits, candidates from 16-bit hash chunks);
  `POST /api/library/duplicates/distinct`. MCP: `similar_pictures`, `nearby_pictures`, `find_duplicates`.
- Web: "Like this" on picture and video pages, sort on picture search, "Look at my videos" (backfill: a `video-frames`
  run over everything; memo keys skip what was done), Find duplicates on the System page and the Duplicates page.
  Review only: nothing is hidden or deleted.

**Consequences:** additive (new tables, new results; no stored data changes shape). A new video now costs more CPU:
a caption per keyframe (about a second each with BLIP) and GFPGAN on keyframes with faces; models download once
(BLIP 271 MB, YOLOX 36 MB, GFPGAN 340 MB, Real-ESRGAN 70 MB). Lookalike grouping of pictures is pair by pair
(capped at 60,000 pictures a pass). Refine later: a scene view on the video page, merge or hide duplicates with undo,
audio-print duplicates for recordings in the same list (they stay on the Duplicates page's recordings section).

**Amended 2026-12-08 (same video is strict):** the owner found a similar video listed as the same video. Sharing
≥ 60% of the shorter one's keyframes, in any order, at any length, only says the two share shots (a cut, a trim, an
edit, a re-shoot). `same video` now needs both lengths known and within 1 s (or 1% of the longer), ≥ 90% of the
longer one's keyframes lining up in the same order (longest common run, frames within 3 bits, at most 2,000 frames
each), and those frames at the same times (median offset within the same tolerance, ≥ 90% of them on it). Pairs that
share ≥ 50% but fail that are `similar video`, listed apart as pairs with `score` (2 × lined-up / both frame counts,
times shorter / longer length) and `why` in plain words. `looks alike` (pictures) gains `score` (1 − bits / 64). No
stored data changes; the response gains a `how` value, which the web app and MCP pass through. Same day: Find
duplicates runs as a job (`POST /api/library/duplicates/look`), each look is kept (`fusion_pictures` v3,
`lookalike_found`) and answered at once with `?cached=1`, and file sha256s are kept by path, size and modified time
(`lookalike_file_keys`), so the page never waits on re-reading unchanged files.

## ADR-082: "Same or not?": faces, voices and pictures judged in pairs, an adapter per kind

**Status:** accepted, 2026-12-07.

**Context:** the owner asked for a quick "hot or not" style page where they judge whether two things are the same,
and for the answers to drive dataset creation and fine-tuning. Search by meaning's fine-tuning (ADR-034) already
judged passage pairs, in Label Studio only. Faces (ADR-049, ADR-073), voices (ADR-066) and pictures (ADR-051) are
compared by fixed models' prints, with no way for the owner's judgement to move them. Project rule: no node infers
traits from faces or voices, so the page judges identity and similarity only.

**Decision:**

- **One page, four kinds** (`/same`, web `pages/SamePage.tsx`): faces (face prints' crops), voices (the recordings'
  speakers, each a clip of its longest turn, 8 s at most), pictures (pictures and keyframes), passages (the existing
  `/api/tune/pairs`, with undo added). One key each; blind (no names shown).
- **Pairs** (fusion-tune `same`, `rust/tune/src/same/`): picked from the prints Fusion has (`face_prints`,
  `speakers.centroid`, `picture_vectors`, the most common model of each), scored through the adapter in use: per ten,
  four nearest the line (answers' midpoint once there are three of each, else 0.40 faces, 0.60 voices, 0.80
  pictures), three hard negatives (near but put with two different people), two nearest, one random; never twice,
  never two faces of one picture. Tables `same_pairs`, `same_labels`, `same_adapters`: fusion_tune v2, added only
  (safe twice).
- **Dataset:** answers are kept rows of `same-faces` / `same-voices` / `same-pictures` (fusion-datasets `stage`,
  row kind `same_pair`, input `a | b`, output `same` / `not_same`, split by anchor as training splits it); the draft
  follows changed and taken-back answers.
- **Training:** the linear adapter of ADR-034 (`train`, `eval`) on the prints, with the owner's names as free labels
  (weight 0.3: two prints they named one person are the same, two people not; two faces of one picture not), saved
  with `adapter::save` under `<home>/tune/adapters/<kind>s-<n>`.
- **Using it:** `<home>/tune/same.json` `{kind: {base, adapter}}`, loaded at start (`same::view::load`), told to
  `fusion_reads::rag::set_view(base)`. faces.rs (`seen`: every stored print compared, and a new print before it is
  matched), voices.rs (`alike_as`: search by voice, person suggestions), pictures.rs (`nearest` for a picture's own
  vector; words via CLIP's text side stay as they are) compare through `rag::viewed`. Stored prints never change.
  Switching faces regroups them (`POST /api/faces/regroup`).
- **API, agent-first:** `/api/same…` (8 routes). No MCP tool: the MCP server's tools are read-only.

**Consequences:** additive (three tables, one file). The default changes nothing until the owner presses Use it.
Naming speakers during transcription (the pipeline and its parity cases) still uses raw centroids. Refine later: an
MCP read tool for pairs; an end-to-end small model on crops and clips (Unsloth or similar in the sandbox) from the
same dataset; voice_prints from flows as a pair source; per-kind threshold in Settings.

## ADR-079: Inngest-style flow control, events, waits, traces and experiments in Fusion's own engine

**Status:** proposed, 2026-12-07 (the owner asked for "everything relevant" from Inngest; the field names below wait
for the owner's OK on the decision card, since saved flows carry them). All three parts are built.

**Context:** the owner looked at Inngest for running workflows. Adopting it would add a server (Go plus a queue and a
database) beside the binary, against "one binary, no extra services". Fusion's engine (rust/flow) already had durable
steps, retries with backoff, leases, exactly-once commits, per-run priority and limits, pending waits, webhooks and
replay from a step. What it lacked: flow control per key, events as a first-class input, sleep and wait-for-event
steps, cancel on an event, per-attempt traces and logs, a dashboard, bulk re-runs, shadow runs and A/B scoring. This
copies the patterns and names (not code or branding) into the engine. Shipped in three PRs.

**Decision (part 1, flow control and events):**

- **The unit.** One resource going through a flow is Inngest's "function run". Throttle, rate limit and debounce look
  at resources starting the flow (an entry node's whole item, not a replay); concurrency at items running; priority
  at which ready item is claimed first; `cancel_on` at a resource's unfinished items.
- **Flow format (format 1, additive; older builds ignore the fields).** Top-level, Inngest's names in snake case:
  `concurrency: [{limit, key?, scope?: "flow" | "all"}]` (at most two), `throttle: {limit, period, burst?, key?}`,
  `rate_limit: {limit, period, key?}`, `debounce: {period, key?, timeout?}`, `priority: {run: [{when: <predicate>,
  add: -600..600}]}` (rules in place of Inngest's expression, since flows have predicates and no expression language),
  `cancel_on: [{event, match?: "resource" | "any", if?: <output test on the event's data>}]`, `retries: n` (tries
  again for nodes with no `retry` of their own). Times are `30s`/`5m`/`1h`/`2d`/`1w` or seconds. A key is `resource`,
  `kind`, `ext`, `mime`, `origin`, `folder`, `collection`, `parent` or `fact:<name>` (none: the whole flow). A new
  trigger `event:<name>`.
- **Engine.** Concurrency: the scheduler counts running items per counter (`<flow>|<i>|<key>`, or `*|<key>` with scope
  all) and leaves out items whose key is full; with a key, candidates are taken round-robin by key so a busy key
  can't hold every place (fair share); 512 extra ready items are looked at per claim for such flows. Priority: those
  candidates are sorted by the first rule's seconds, then by id. Throttle, rate limit, debounce: decided once per
  (run, resource) when its first entry item would start, remembered in a new flows.db table `control` (schema 4);
  a held item goes to `retry` with a `pending` failure (no try counted, no lane taken) and the reason; a dropped one
  is `skipped` with the reason (`rate_limited`, `debounced`). Throttle is a sliding window (`limit + burst` starts per
  `period`); debounce keeps the latest resource per key and marks the one it replaced `debounced`.
- **Events.** `fusion_flow::Event {name, resources, data}`; sources: the app's bus events (`Runner::observe`, so
  `tag.added`, `resource.added`, `media.*`), `Runner::send_event` (`POST /api/events`, agents), and webhooks with the
  new `event` action. Listeners: live `event:<name>` runs (the named resources enter), `flow.wait_event` items, and
  `cancel_on`. Heard events are kept in flows.db `bus` (last 10,000; the app's own only when something took them),
  listed by `GET /api/events/heard` (`GET /api/events` is the app's live stream).
- **Waits.** `flow.sleep` (`for` or `until`) and `flow.wait_event` (`event`, `match`, `if`, `timeout`, default 7d)
  live in fusion-flow (`waits.rs`) and answer `pending` with their deadline in the item's checkpoint; the engine wakes
  a waiting `flow.wait_event` item by writing the event into its checkpoint and making it ready. Only events after the
  wait starts count (as in Inngest).

**Parts 2 and 3 (next PRs, same ADR):** per-attempt spans and structured step logs in flows.db, per-minute metrics
(runs, failures, throughput, latency, queue depth) behind a dashboard and a run timeline, bulk re-run and cancel over a
time range; shadow flows (`shadow_of: <flow id>`: same triggers and data, nothing written to the catalogue, nothing
sent out) and A/B variants (`variant: {group, weight}`), scores on nodes (`score: {name, from}`) and from steps, a
compare view, and scored rows exported for the eval set builder.

**Consequences:** a flow file with these fields read by an older build runs without them (unknown fields are
ignored). flows.db schema 4 adds two tables; nothing else changes shape. In-flight items keep their state. Limits:
debounce keyed by `resource` can't replace a resource still going through a live run (a re-fed resource waits for its
items to finish); events that come while a `flow.wait_event` step is still starting can be missed (it isn't waiting
yet).

**Decision (part 2, traces, logs, dashboard, bulk actions; built 2026-12-07):** flows.db schema 5 adds `spans` (one row
per try: flow, run, item, resource, node, step, attempt, `queued` when it became ready, `started`, `ended`, how it
ended, kind, error; written as a try ends, a memo hit is `cached`, a held start `retry` with no start time), `logs`
(steps' own lines through `StepCtx::log` / `Checkpoint::log`, a no-op by default so other checkpoints are unchanged,
and the engine's line on each failed try; fields cut at 4 KB) and `gauges` (ready, running, waiting, blocked items and
runs going, sampled each minute), plus `items.queued` (kept from `updated` as a try starts). Tries and samples are kept
30 days, the last 200,000 log lines. Metrics are counted from `spans` when asked (no second table). Reads:
`Runner::trace`, `Runner::metrics`, `Runner::bulk` (`retry` = the run's retry over those states, `cancel`, `rerun` =
one new run per flow over the files that failed, so done steps come from the memo), behind `GET
/api/flows/runs/{run}/trace`, `GET /api/flows/metrics`, `POST /api/flows/bulk`. The queue's depth is sampled for all
flows together, not per flow.

**Decision (part 3, shadows, variants, scores; built 2026-12-07):** flow format, additive: `shadow_of: <flow id>`,
`variant: {group, weight (1..1000, default 1)}`, a node's `score: {name, from: <output port>}`; a new run trigger
`shadow:<flow>` that only the engine writes (a flow saying it is a problem). A shadow has one live run (`arm_live`
wants `shadow:<main>` instead of its own triggers); whenever any run of the main flow takes a resource (`enter`), the
shadow's live run takes it too. In a shadow's run, Output, Dataset and Source steps are skipped and nothing is
committed to the catalogue or the memo (values stay in flows.db, `step.done` flows don't hear of it). Variants: a live
run takes a resource only when an FNV-1a hash of `group:resource` modulo the group's total weight lands on it (enabled
flows of the group, sorted by id); manual and webhook runs take all they are given. Scores: flows.db schema 6
`scores` (flow, run, resource, node, name, value, source `node`|`api`, note, the flow's shadow_of and variant group),
kept when a scored node is done (or a memo hit) and through `Runner::add_score`; `Runner::compare` (per name and flow,
and paired over each resource's latest score) and `Runner::scores` (the eval rows). Routes `POST|GET /api/flows/scores`
(`format=jsonl`), `GET /api/flows/compare`. A shadow can't be a variant. Limits: a file a shadow's step writes is not
kept (only values); changing a group's members or weights moves some resources to another variant.

## ADR-081: Eval sets carved from frozen versions; base and fine-tuned models compared as nodes
Status: accepted (2026-12-07, the owner asked for "evals, eval set builder").
Context: fine-tuning (speech and now chat) gave no way to say whether the model got better. Splits already keep a
recording's rows together, and frozen versions are digested, so a held-out set can be fixed without anything new.
Decision:
- `fusion_datasets::evalset`: a set is a frozen version's `test` (or `validation`) rows, minus rows whose normalised
  input is also a train input, up to `size` (100) picked by a seeded hash, sorted by row id. Written once to
  `<home>/evals/sets/<slug>-v<N>-<split>-<sha10>/` as `set.jsonl` and `manifest.json` (`format:
  fusion-eval-set/1`, the version's digest, seed, size, `left_out`, the set's own digest). Built again: the same set.
- Nodes (group `datasets/evals`, role dataset): `eval.set` (blocked while the version is a draft, as the export is)
  and `eval.compare` (Remote, lane of the base's server): the base model from the node's model params, the
  fine-tuned one from `tuned_*` params, else the `model` input, else the newest done `tune/chat` run of the set's
  dataset. Scores: exact match and SQuAD-style word F1 against the reference, means to three decimals; optional
  pairwise judge (the base's endpoint or `judge_model`), the answers' order fixed per row by a hash. `better` is the
  judge's majority, else F1 beyond 0.01.
- Flows run per item, so a comparison is made once per (set digest, both models, prompt, rows, judge) under a mutex
  and kept as `<home>/evals/runs/<key>.json` (`fusion-eval-report/1`); other items read it, and so does a later run.
- A built-in flow `dataset-eval` ("Evaluate: fine-tuned vs base model", manual, takes audio/video) wires
  `eval.set` (work-tech-qa, test, 100) to `eval.compare` (50 rows).
Consequences: new ids saved flows can carry (`eval.set`, `eval.compare`, `dataset-eval`) and two file formats;
additive only. Model calls go through `with_model`, so the AI budgets apply. Word F1 is a weak measure for long
answers; the judge is the better one and costs a call per row.

## ADR-083: Benchmarks: trusted evaluation data for an agent, made in a review-and-improve loop
Status: proposed (2026-12-08; the owner sent the loop as a diagram, Prepare -> Enrich -> Use -> Improve around
"Trusted evaluation data", with a write-up of how it was done: real and simulated conversations, risky cases, simple
expert labels, a judge calibrated against them, replies regenerated from feedback, pools split by purpose).
Context: ADR-081's eval sets compare two models on a dataset's held-out answers, with word overlap or a pairwise judge.
Nothing judged an agent (instructions plus tools, over several turns) the way the owner's experts would, nor said
whether a model judge can be trusted, nor turned expert feedback into better reference answers.
Decision:
- A benchmark is files under `<home>/evals/bench/<slug>/`: `bench.json` (`fusion-bench/1`: the agent's system prompt,
  tools and mock data; the agent, simulator and judge model params; the annotation guide; the questions; the risky
  categories; seed; the kappa from which the judge is trusted), `items.json` (`fusion-bench-items/1`), `coverage.json`,
  `runs/<key>.json` (`fusion-bench-run/1`), `exports/*.jsonl` (`fusion-bench-row/1`). No new database, no service.
- Items are conversations (`user`, `assistant`, `tool_call`, `tool` turns) from `real` (imported or Ask chats, masked
  with the datasets' masker and the people graph's names), `simulated` (goals derived from the agent's design, a model
  playing the customer) or `targeted` (goals probing one risky category). The agent calls tools in plain text
  (`CALL <tool> <JSON>`) so any chat model can play it; a model answers every tool call from the mock data, so nothing
  real is ever called.
- Questions have two or three options and a passing option; a reply is good when every gate passes. An expert's good
  label on the newest reply makes it the reference; otherwise the item is to improve, and `improve` writes a candidate
  from the prefix, the earlier reply, the failed questions and the feedback, with the same tools. Candidates go back to
  review. An expert may also write the reply themselves.
- Experts' agreement: pairwise Cohen's kappa per question. The judge's calibration: kappa and agreement with the
  experts' majority label on original replies, per question, only for labels made with the current guide (a digest of
  guide and questions); trusted when every question reaches `trust_kappa` (0.6).
- Coverage: customer messages embedded with search by meaning's embedder (free models only unless asked), per source:
  centre cosine to the real messages, nearest-real cosine (mean, median, p10), the share farther than 0.8, and a 2D
  PCA (power iteration, fixed start) for the picture.
- The split: an item with expert labels on its original reply can calibrate (failures kept), one with a reference can
  benchmark; one that can do both goes by a seeded hash (`calibration_share`, 0.5); portions dev/heldout by another
  (`heldout_share`, 0.3). Benchmark portions are also written as ADR-081 eval sets (`bench-<slug>-<portion>-<sha10>`).
- A run: the agent (any model params) answers each benchmark prefix with its tools; the judge labels the reply by the
  guide and against the reference (yes / partly / no); the tool calls are matched to the reference's (longest common
  run in order). Made once per (agent, judge, guide, items).
- Nodes (group `datasets/evals`, role dataset, class remote): `bench.simulate`, `bench.judge`, `bench.improve`,
  `bench.run` (output `good` for ADR-079 scores); each works once per flow run (a marker under `flows/`). Built-in
  flow `bench-loop`. API `/api/bench…` (11 routes); page `/benchmarks`.
Consequences: new ids saved flows can carry (the four nodes, `bench-loop`) and five file formats; additive only, no
migration. Every model call goes through steps' `Model`, so the gate and the AI budgets apply (source `benchmark`, or
the flow's scope). Mock tools are a model's guess at the tool: good for coverage, not for checking real tool output.
Kappa is unweighted for three-option questions.

## ADR-084: "Better answer?": grounded prompts and answers from several models, picks as SFT and DPO rows at once

**Status:** accepted, 2026-12-08.

**Context:** the owner asked: show topics, have several models write grounded prompts, several models answer each
prompt, the owner picks hot-or-not style, and SFT and DPO data come out at the same time; then, the owner can edit an
answer inline when picking, and give optional feedback on the rejected answer that goes back into generation. Same or
not? (ADR-082) set the page pattern; datasets (ADR-028) and the chat fine-tune (ADR-041 amended) take rows with input
and output; AI spend (ADR-065) guards every model call. The eval loop (ADR-083, `/benchmarks`) judges one agent model
per run with rubric and expert review; this is pairwise preference data, so nothing is shared beyond the datasets.

**Decision:**

- **Module** `fusion_tune::prefer` (`rust/tune/src/prefer/`), tables `prefer_prompts`, `prefer_answers`,
  `prefer_picks`: fusion_tune schema v3, added only (safe twice).
- **Topics** are `sources::topics` (graph things but people and dates, ontology topics, graph groups) or `w:<words>`.
- **Grounding** (`passages`): the lines a thing's (or a group's things') `kg_evidence` points at, a line either
  side, then FTS5 over `segments_fts` and `resource_fts` on the topic's name; up to 5 passages of 1,500 characters,
  each `{n, ref, resource, text}`. A prompt keeps its passages; every answer is written from them only, citing `[n]`.
- **Models** are endpoints: `main` (Settings › AI) and Settings › Ask › Models' endpoints (keys from
  `ask-secrets.json` through the vault), each through `fusion_reads::llm::Client::chat`, so priced and budgeted, spend
  source `prefer`. Prompts: each writer writes `n` (3) as JSON `[{prompt, cites}]`, kept once per topic and text.
  Answers: each answerer answers each prompt `each` times (1; 2 with one answerer, the second at temperature 0.9).
  Long work runs as an in-process job (a thread, progress in memory, results in the catalogue), or synchronously
  with `wait`.
- **Picking:** before a prompt's first pick all its answers show; after, its best against answers it was never
  judged with (rewrites). Answers shuffled stably per prompt, writers hidden until after the pick. A pick is the best
  and the worst (two answers: the other is the worst). **Edit:** the owner's text becomes an answer (`how =
  edited`, `model = owner`) and the chosen one; the original is rejected too. **Feedback** on the worst is kept on it
  and (unless `rewrite: false`) sends it back to its model with the feedback (`how = rewritten`, `parent_id`).
- **Rows, at once:** `prefer-sft` row kind `chat_sft` (input the prompt, output the chosen; `chat_line` reads it as
  is) and `prefer-dpo` rows kind `chat_dpo` (output the chosen, `data.rejected` the rejected) for the worst and for an
  edit's original; kept rows of the drafts, provenance the first passage's resource, flow `better-answer`, step
  `prefer.pick@1`, split by topic. A later pick's SFT row drops the prompt's earlier ones; undo drops a pick's rows
  and keeps the previous pick's SFT row again. A pick whose passages belong to no resource writes no rows
  (`left_out`). `POST /api/prefer/dpo-files` writes a frozen DPO version as TRL and OpenAI preference JSON Lines.
- **API, agent-first:** `/api/prefer…` (10 routes); page `/prefer` (web `pages/PreferPage.tsx`). No MCP tool: the
  MCP server's tools are read-only.

**Consequences:** additive (three tables). Nothing runs until the owner presses a button; defaults unchanged. Names
(`prefer-sft`, `prefer-dpo`, `chat_sft`, `chat_dpo`, `/api/prefer`) are one-way doors picked by the thread: owner to
confirm. Refine later: a flow node (`prefer.generate`) to fill the queue on a schedule; search by meaning as a
grounding source; more DPO pairs per pick (best against every other answer); a model judge that pre-sorts the queue;
a DPO trainer in the compute plugins.

## ADR-087: Atomic nodes from the owner's analysis scripts; Keyframes split into Frames, Shot cuts and Drop repeats

**Status:** accepted, 2026-12-08.

**Context:** the owner attached five old Python and shell tools (a Moondream video analyser, a visual-search service,
a SAM/YOLO/OpenPose training pipeline, a video analyser CLI) and asked for every node Fusion doesn't have, down to
atomic operations, without duplicating existing nodes, breaking bigger nodes into smaller ones. The scripts were read
as reference only (never run). Most of their operations already exist: OCR with boxes (`image.ocr`), objects
(`image.detect`), open-vocabulary find (`image.find`), captions and questions (`image.caption`, `image.describe`),
faces and matching, colours, scenes from keyframes, video metadata (`meta.probe`), diarization (`voice.prints`), ASR
(`asr.whisper`), image and text embeddings, keyword, vector and face/voice search, dataset split and JSONL export.

**Decision:**

- **22 new step kinds**, each one operation, in fusion-steps (`clips.rs`, `picture_ops.rs`, `sound.rs`, `words.rs`,
  `export.rs`), version 1, roles as listed: video `video.frames` (derive), `video.cuts` (derive), `frames.dedupe`
  (derive), `video.motion` (extract), `video.clip` (derive), `video.summary` (make), `frames.video` (make),
  `frames.pdf` (make), `objects.track` (extract); pictures `image.boxes` (derive), `image.resize` (derive),
  `image.segments` (extract), `image.corners` (extract); sound `audio.features` (meta), `transcript.speakers`
  (extract); text `text.keywords`, `text.links`, `text.sentiment`, `text.entities` (extract), `text.clean` (derive);
  exports `export.file` (output, not memoized), `export.boxes` (dataset). New palette groups `take-in/text` and
  `output/files`. New derivative kinds: `shot`, `motion`, `clip`, `summary`, `timelapse`, `frames-pdf`, `tracks`,
  `boxed`, `resized`, `segments`. New text kinds: `keyword`, `link`, `entity`.
- **No model** except `text.entities` (Settings › AI's model through the existing LLM client, so priced, budgeted and
  in the spend ledger). ffmpeg (found or fetched, ADR-032) for video; arithmetic for the rest: SLIC superpixels, Harris
  corners, realfft spectra (the same realfft as fusion-audio), RAKE key phrases, VADER sentiment with its MIT lexicon
  built in (`rust/steps/assets/vader_lexicon.tsv`, licence beside it, about 100 kB). The frames PDF is written by hand
  (JPEGs as DCTDecode, Helvetica), no PDF crate.
- **Splitting a bundled node:** `video.keyframes` (interval + scene change + near repeats) stays as it is, with the same
  name, params and outputs, and the built-in flows keep using it. Its parts are now `video.frames` (interval only,
  same `keyframe` derivatives and `t=…` keys, so every frame node reads them), `video.cuts` (scene changes from every
  frame, as shots) and `frames.dedupe` (the same rule, now one function `video::keep_mask` that both use). Saved flows
  are untouched; nothing renamed.
- **Persons:** no emotion, age, gender or gaze node. `objects.track` follows boxes and never identifies anyone.
  `text.sentiment` accepts only documents, emails and web pages and reads words, never a face or a voice.
  `audio.features` measures the sound, not the speaker.
- **Files written outside the derived store** go only under `<home>/exports/<resource id>/` (`export.file`,
  `export.boxes`); names are sanitised (`export::safe_name`).
- **Not built (refine later):** pose keypoints, gaze and SAM masks (need large models with a pinned local build); a
  general sound embedding (CLAP); zero-shot video classification over keyframes; SQL over the catalogue from a flow
  (too wide a reach); the scripts' Celery/Redis/OpenSearch/LanceDB/PostgreSQL plumbing (Fusion is one binary and one
  catalogue).

- **Default flows:** two built-in flows, run by hand (no live trigger, so nothing changes for existing files):
  `video-analysis` ("Video analysis, step by step": cuts → summary; motion; keyframes → dedupe → PDF; keyframes →
  objects → track) and `text-analysis` ("Text: key phrases, links, tone, names": clean → keywords, links, sentiment,
  entities). Both ids are reserved.

**Consequences:** 22 new kind names are now carried by any flow that uses them (one-way door: picked by the thread
under the owner's standing autonomy; owner to confirm). The canvas lists them from the catalogue with no web change.
Docs: `docs/nodes/analysis-atoms.md`.

## ADR-088: Body pose, gaze, Segment Anything cut-outs and CLAP sound search, on pinned open models

**Status:** accepted, 2026-12-08.

**Context:** ADR-087 left out pose keypoints, gaze, SAM masks and a general sound embedding because no local model
was pinned. The owner asked to fill those gaps.

**Decision:**

- **Models**, pinned by URL, size and sha256 in `rust/ml/src/models.rs`, downloaded on first use, run by ONNX
  Runtime through `fusion_ml::vision`:
  - `vitpose`: ViTPose base simple, int8 (onnx-community, Apache-2.0), 87 MB. Top-down on YOLOX people.
  - `gaze`: MobileGaze MobileOne-S0 (yakhyo/gaze-estimation release `weights`, code MIT), 5 MB. The weights are
    trained on Gaze360 (research and personal non-commercial use); fine for a personal local app, noted in the docs.
  - `slimsam-encoder` / `slimsam-decoder`: SlimSAM-77 uniform, int8 (Xenova, Apache-2.0), 9 + 5 MB.
  - `clap-audio` / `clap-text` / `clap-tokenizer`: CLAP HTSAT unfused, int8 (Xenova port of laion, Apache-2.0),
    34 + 127 + 2 MB. The feature extractor (48 kHz, 64 Slaney mels, 10 s repeat-padded windows) is ported in
    `rust/ml/src/clap.rs` with realfft; checked against the Python extractor.
  - `vision::run` now widens f32 inputs to int64 when a model asks for int64 (SAM's point labels).
- **Nodes (version 1):** `image.pose` "Body pose", `image.gaze` "Where they look", `image.masks` "Cut out (Segment
  Anything)" (all extract, take-in/image, pictures or frames), `sound.embed` "What it sounds like" (extract, audio),
  `search.sounds` "Find sounds by words" (query). New derivative kinds `pose`, `gaze`, `masks`, `sounds`; new text
  kind `sound`. Masks are stored as COCO RLE.
- **Sound search:** a catalogue extension `fusion_sounds` with one table `sound_vectors` (resource, t0, t1, model,
  embedding); `GET /api/sounds/search?q=` and `GET /api/sounds/similar?resource=&t=`; MCP `search_sounds`; a
  "Moments that sound like…" block on the Search page. Kept apart from text meaning search: CLAP's text side is a
  different space from the text embedder, and mixing scores would rank badly.
- **Tags** from `sound.embed`: a fixed list of everyday sounds, scored by softmax share among the tags (scale 30,
  share ≥ 0.25, cosine ≥ 0.10); speech is the average of "a man / a woman / a person speaking" and only ever labelled
  "speech"; near silence (RMS < 0.003) is "quiet". No laughter or crying tags.
- **Persons (rule 6):** pose gives joint positions only; gaze gives a direction and what lies along it. No identity,
  emotion, age or gender from either.
- **Default flows:** `sounds` (live on media.added and resource.added for audio and video, plus manual);
  `bodies-and-gaze` and `video-bodies-and-gaze` (manual only: SAM's encoder is about 3 s a picture). Ids reserved.

**Consequences:** five new kind names, four derivative kinds, one table and three flow ids are carried from now on
(one-way door, picked under the owner's standing autonomy; owner to confirm). Every new audio or video file now also
gets a CLAP pass (about 0.25 s per 10 s of audio). Docs: `docs/nodes/bodies-and-sounds.md`.

## ADR-089: Video workflows by frames and by shots, a scene index, and video training sets

**Status:** accepted, 2026-12-08.

**Context:** the owner pasted the description of a three-workflow video tool (frame-based; shot-based with video
understanding and video embeddings; video embedding search with text and image queries), asked for the pipeline shape
ingest → segment → keyframe → embed → search, sent a reference scene-search screen (text and image tabs, a grid of
keyframe cards with % match, title, shot number, timecodes and Open clip), and Hugging Face's video-dataset-scripts
(scene split, key frames, Florence-2 captions, LAION aesthetic and watermark scores, NSFW, optical-flow motion, shot
categories, reference similarity, parquet packaging), asking for every missing node, the workflows and the views.

**Decision:**

- **13 new step kinds**, version 1, in fusion-steps `shots.rs` and `scenes.rs`: `video.segments` (derive),
  `shots.frames` (derive), `shots.clips` (derive), `shots.embed` (extract), `shots.describe` (extract),
  `shots.classify` (extract), `shots.motion` (derive), `image.aesthetic` (extract), `image.watermark` (extract),
  `frames.like` (derive), `shots.filter` (derive), `export.video_dataset` (dataset), `search.scenes` (query). Every shot
  node takes and gives `scenes` (the `Scenes` port type Shot cuts already gives), adding its own field (`keys`, `clip`,
  `caption`, `labels`, `motion`, `aesthetic`, `watermark`, `like`), so they chain in any order. New derivative kinds:
  `shot-caption`, `shot-labels`; `clip` derivatives keyed `shot=NNN`.
- **The scene index** is a catalogue extension of its own, `fusion_scenes` v1 (`shot_vectors`: resource, shot, t0,
  t1, key of the frame that stands for it, model, unit-length f32 blob), additive, made on first use. A video's shots
  replace its earlier ones (one cut at a time). Frame vectors are shared with `picture_vectors` (read if
  `image.embed` made them, written if not), so picture search finds those frames too.
- **Video embedding = the mean of a shot's frames' CLIP vectors** (the existing `clip-vit-b32-q`, so text and picture
  queries land in the same space). No new video model is pinned in this unit: X-CLIP / Cosmos-Embed1-class models need
  a pinned ONNX build and licence review (refine later). Bedrock Nova Multimodal Embeddings and TwelveLabs Marengo are
  cloud services: by rule 2 they may only come as plugins, behind the spend guard (ADR-065); not built.
- **Aesthetic score:** LAION's aesthetic predictor for ViT-B/32 (`sa_0_4_vit_b_32_linear`, MIT), the 513-float linear
  head built into the binary (`rust/steps/assets/aesthetic-vit-b32.bin`, 2 kB, sha256 recorded beside its licence),
  applied to the CLIP vector. **Watermark** is CLIP zero-shot (labelled a guess, not LAION's detector, which is a
  separate model). **NSFW** stays `image.moderate`. **Motion** is frame differencing on 64 px greys, not optical flow.
  **Shot categories** are CLIP zero-shot lists (shot size, light, colour, place), never a person's traits.
- **Shot captions:** Florence-2 or BLIP on the middle frame (built in), or the shot's frames together to a vision model
  through the existing LLM client (Settings › AI or a named endpoint; spend source and budgets as every LLM node). The
  prompt asks it not to name anyone or guess age, mood or traits.
- **Four built-in flows** (ids reserved): `video-by-frames`, `video-by-shots`, `video-dataset` by hand; `video-scenes`
  automatic on `media.added` / `resource.added` for videos (new runs start at the head, so old videos only run through
  Scene search's *Index my videos* backfill). Per-folder choice is the existing ADR-060 `flows` switch.
- **API and agents:** `GET /api/scenes/search` (`q`, or `resource` + `key`; `limit`, `min`), `POST /api/scenes/search
  {image}` (a data URL; the page shrinks pictures to 448 px first), MCP `search_scenes` (words or like a picture).
  **Web:** the Scene search page `/scenes` in the main sidebar.
- **Training set export** goes only under `<home>/exports/<resource>/<name>/`: `videos/`, `videos.txt`,
  `prompts.txt`, `metadata.jsonl`, `metadata.csv`, `shots.jsonl`. No parquet (no new dependency); Hugging Face reads the
  video folder as is.

**Consequences:** 13 kind names, 4 flow ids, two derivative kinds and the `fusion_scenes` table are carried by saved
flows and the catalogue (one-way doors, picked by the thread under the owner's standing autonomy; owner to confirm).
`video-scenes` runs on every new video by default (CLIP on one 384 px frame per shot after an ffmpeg scene pass);
switch it off per folder or on the Workflows page. Docs: `docs/nodes/video-workflows.md`.
## ADR-090: Making datasets from documents, topics and pictures: atomic nodes, prompt templates, label trees, arena and playground

**Status:** accepted, 2026-12-08.

**Context:** the owner pasted the feature list of an existing dataset-making tool (document splitting with chunk
editing, question and answer generation with reasoning, a domain label tree, multi-turn and image datasets, topic
distillation, eval questions, judge and arena, project prompts, genre and audience pairs, a model playground) and asked
for the nodes Fusion lacks, with flows and views, without duplicating anything and without copying that tool's
branding. Already in Fusion and reused, not rebuilt: document reading and OCR (`doc.*`), rule-based cleaning
(`text.clean`), PII masking (`data.mask`), quality scoring (`data.judge`, `data.filter`), split, review, freeze and
export, eval sets and judge-scored compare (`eval.set`, `eval.compare`), blind pick of the better answer
(ADR-084), AI spend by model, day and source (ADR-065, the token dashboard), and the flow-run dashboard (ADR-079, the
task centre).

**Decision:**

- **11 new step kinds**, version 1, in fusion-steps (`chunk.rs`, `makedata.rs`):
  - `text.chunk` (derive): splits text into passages; strategies auto, markdown (by headings, the heading path kept),
    recursive, fixed and code; size, overlap and minimum in characters.
  - `data.questions`, `data.answers` (with `reasoning` into `data.cot` and an `improve` pass), `data.dialogue`
    (multi-turn `conversation` rows in `data.messages`), `data.ga` (genre and audience pairs per document),
    `data.labels` (builds or grows a label tree), `data.tag` (tags passages with tree paths "Top › Child"),
    `data.distill` (a topic tree and questions with no documents), `eval.questions` (true/false, single choice,
    multiple choice, short answer, open; `eval` rows), `data.image_qa` (`image_text` rows), all role dataset.
  - `text.clean.llm` (derive): cleaning with a model, in pieces.
- Every model call goes through the existing LLM client (Settings › AI, local by default), its budget guard and the
  spend ledger. Text is masked before any call: the dataset nodes take only masked passages.
- **Prompt templates per home:** `<home>/prompts.json` (`{format: 1, templates: {key: {system, prompt, updated}}}`),
  keys `questions answers refine dialogue ga labels tag distill eval image_qa clean`. A node's own `prompt`/`system`
  param wins, then the home's template, then the built-in text. Unknown `{placeholders}` are left as they are.
- **Chunk cuts by hand:** `<home>/chunks/<resource id>.json` (`{digest, cuts, strategy, updated}`), used only while the
  text's digest matches, so an edited document falls back to the automatic split.
- **Label trees:** `<home>/labels/<dataset>.json`, one per dataset, merged (never replaced) by `data.labels` and
  `data.distill`, edited on the Make data page.
- **Passages** gain optional `heading`, `span` and `ga` fields (skipped when empty, so old rows read the same).
- **Default flows,** run by hand only (no trigger, nothing changes for existing files): `dataset-doc-qa`,
  `dataset-doc-dialogue`, `dataset-doc-eval`, `dataset-distill`, `dataset-image-qa` (steps crate) and `dataset-pdf-qa`
  (documents crate: PDF pages rendered, then picture questions). Datasets `doc-qa`, `doc-dialogue`, `doc-eval`,
  `distilled`, `image-qa`. All ids reserved.
- **Arena:** `GET /api/prefer/leaderboard` ranks models from the blind picks already made on "Better answer?" (wins,
  losses, win rate, Elo from 1000 with K 32). No new store.
- **Playground:** `GET /api/playground`, `POST /api/playground/ask`: one prompt to up to three models side by side,
  each with its own history; spend source `playground`.
- **Chat export:** a row with two or more `data.messages` exports as one whole chat in the chat fine-tune files.
- **Routes:** `GET /api/prompts`, `PUT|DELETE /api/prompts/{key}`, `POST /api/chunks/preview`,
  `GET|PUT|DELETE /api/chunks/{id}`, `GET /api/labels`, `GET|PUT /api/labels/{dataset}`, plus the arena and playground
  routes above. Web: a Make data page (`/make-data`: flows, chunks, label trees, prompts), a Playground page
  (`/playground`) and a leaderboard on Better answer?.
- **Not built (refine later):** pictures from a ZIP (import the ZIP first, then run the image flow); latency per model
  on the spend page; scoring per eval question type beyond exact match in `eval.compare`.

**Consequences:** 11 kind names, 6 flow ids, 5 dataset names and the three home files above are one-way doors, picked
by the thread under the owner's standing autonomy; owner to confirm. Docs: `docs/user/make-data.md`,
`docs/nodes/make-data.md`.

## ADR-094: pytts is gone from Fusion's code, messages and docs (R2 of ADR-026)
Status: accepted (2026-12-08; the owner: "anywhere we have pytts replace it with the fusion"). Plan: ADR-026's R2.
Context: ADR-026 (R1) renamed the product and kept the crates' `pytts_*` names, the command line's and server's
messages, the desktop app's executable and the web build's folder (`pytts/webapp/dist`) for later. The owner still saw
pytts everywhere: in messages, Activity Monitor (`pytts-desktop`), the docs and the build.
Decision:
- **Crates:** every shipped crate is `fusion-*` (`fusion-config`, `fusion-ml`, `fusion-reads`...; the app crate is
  `fusion`, the desktop app `fusion-desktop`), with each `Cargo.lock` updated. Kept as they are: the four rust-anything
  probe crates (`rust/store`, `rust/settings`, `rust/ports`, `rust/reads-probe-rs`), whose Python module names and
  recorded bridges must match the generator's, and are never in the binary.
- **Messages:** the command line, server, desktop app and web app say `fusion` (a command) or Fusion (the product)
  whichever name runs them. Error kinds the API returns (`pytts.audio.ToolMissing`...) keep their recorded names.
- **The parity gates compare the name as one word:** `cli_parity`, `cli_setup_parity`, `cli_rag_backup_voice_parity`,
  `dbpedia_parity` and `serve_parity` map Fusion/fusion to pytts on both sides before comparing, and the HTTP replay
  (`rust/app-cases/rust-anything.json`) has a `product-name` normalizer. No recorded case changed.
- **The web build** writes `web/dist` (was `pytts/webapp/dist`), which the binary embeds; `FUSION_WEB_DIST` still
  points elsewhere.
- **Desktop:** the executable is `fusion-desktop`; the login item is written again at every start while opening at
  login is on, so it names the new path. The menu bar icon is a template image of the mark
  (`icons/tray-template.png`, from `brand/build.mjs`). Cmd+, (Ctrl+, elsewhere) is the app menu's Settings…, opening
  Fusion's Settings page; the window's Preferences moved to Cmd+Option+,. The window's token variable is
  `FUSION_WEB_TOKEN` (set and read by the app itself). The server also takes `X-Fusion-Desktop` beside
  `X-Pytts-Desktop`.
- **Kept, because saved data, other machines or the OS carry them (one-way doors):** `~/.config/pytts` as an
  existing home, `pytts.db` and the files beside it, `PYTTS_*` variables (FUSION_ ones win), the `pytts` link, the
  `X-Pytts` header and `pytts_token` cookie, `pytts://` links, `.pyttsignore`, the bundle id `local.pytts.desktop`,
  launchd/systemd names (`com.pytts.serve`, `pytts.service`), a node's `bin/pytts` and `~/pytts` on remote machines,
  the Noise prologue `pytts-node/1`, the backup description `pytts-backup.json`, the tunnel `pytts-mcp`, the desktop
  menu's action ids (`pytts_pause`...: shortcuts in saved settings name them), the notes editor's BlockSuite ids,
  `kitchen.toml` (the generator's own answers), and the original Python app in `pytts/` with its `tests/`, the parity
  reference.
- **History is left as written:** `rust/HANDOFF.md`, this file, `CHANGES.md`'s past versions, `rust/research/`, and
  code comments that describe the original.
Consequences: a new install never shows pytts except where it reads an old home or name. A script that matched the
old messages (`pytts: ...`) sees `fusion: ...`. Building needs `web/dist` (made by `make` and CI); an old checkout's
`pytts/webapp/dist` is no longer read.
## ADR-091: Face matching by a person's closest few good faces, and faces put right by hand

**Context (2026-12-08):** the owner found faces taken for the wrong people (strangers, unlike them, matched as
them). Causes found in the code: (1) every face was matched and could become an example, however small, blurred or
turned (YuNet keeps faces from 20 px; a 20 px face blown up to 112 × 112 gives an SFace print close to many people's);
(2) a face was taken for the person with the single most similar example at cosine 0.40, so one wrong or rough
example pulled strangers in; (3) matches at 0.60 became examples themselves, so a wrong match spread; (4) unnamed
faces joined the group of their single most similar member, so a chain of lookalikes became one group, and naming
that group made every member an example. The preprocessing was checked against OpenCV's own (YuNet BGR, SFace RGB
0..255, ArcFace 5-point template, YuNet's landmark order) and is right. Inferring any trait from faces to keep people
apart is ruled out (project rule 6); matching itself is made better.

**Decision:**
- **Good faces only** (`fusion_images::faces::good_enough`): at least 40 px (`MATCH_MIN_SIZE`), sharp and frontal, as
  image.faces already measures. Others are kept and can be named by hand, but are not matched, grouped or used as
  examples (a named rough face has `example = 0`). A print with no measured quality counts as good.
- **A person's score** is the mean similarity of the face's 3 closest examples of theirs (`TOP_K`), and it must be
  5 points (`MARGIN`) ahead of the next person's (`best_person`), else the face is left unnamed. Thresholds keep
  their meaning and defaults (name 0.40, learn 0.60, group 0.45). Suggestions use the same score.
- **Groups** are joined by similarity to the group's mean print, not its nearest member (`group`, `index_picture`).
- **Rematch** (`POST /api/faces/rematch`, Faces page **Match again**): every face not named by the user is matched
  again from the user's named good faces, surest face of a picture first, then the rest regrouped. Named faces and
  rejects never change. No stored print changes.
- **`faces.json` gains `rules`** (1 when absent: matched by the old rules; 2 now). The Faces page offers Match again
  while it is 1; rematch writes 2. A file without it reads as before, so the change is additive.
- **Editing by hand:** `GET /api/faces/suggestions?group=<n>` (lookalikes of a group's mean), `POST /api/faces/group`
  `{prints, group?}` (into a group, or each into one of its own; user-named faces untouched); the web's FaceEditor
  (Faces page dialog and the person page's Faces tab) with Select all / Select none, take away, add from lookalikes or
  another person's faces, and a live How alike slider that can be kept for matching.

**Consequences:** the `rules` field and the two routes are one-way doors (names saved files and agents carry), picked
under the owner's standing autonomy; owner to confirm. Some faces that were matched before become unnamed (they were
the unsure ones). Refine later: a stronger recognition model than SFace with a permissive licence (the common ArcFace
weights are non-commercial); MCP tools for rematch and grouping; per-face "too rough" list on the Faces page.

## ADR-092: Topics word cloud, datasets made about topics, and refining in OpenRefine or Label Studio from a dataset's page

**Status:** accepted, 2026-12-08 (names picked by the thread under the owner's standing autonomy; the owner may
rename before much data carries them).

**Context:** the owner asked for every topic of the namespace as a word cloud with a grid to pick several; a topic's
own page listing every dataset made about it; Generate showing the topics' grounded data first, with Open in
OpenRefine that comes back by itself when OpenRefine is closed; then models (or a new one), a number of samples,
grounded or general, and an editable prompt; the datasets on every chosen topic's page. Then: no separate Refine tab;
every dataset by name, its page opening it in OpenRefine (a new version on return) or Label Studio with a template
picked or customised. Reused, not rebuilt: the topics and passages of "Better answer?" (ADR-084), its model list,
client and job runner; the datasets store, masking, review and versions (ADR-031's line); OpenRefine's VM, sessions
and bring-back (ADR-056); Label Studio's VM and client (ADR-034).

**Decision:**

- **Topics:** `fusion_tune::sources::weighed`: the topics "Better answer?" already used, each with a name and a weight
  (a graph thing's evidence count, an ontology topic's assignments in `onto_assign`, a group's size). Scoped to the
  open namespace because each namespace has its own catalogue (ADR-076).
- **fusion_tune v4** (tables only added): `topic_runs` (`topics` JSON `[{ref, name, text}]`, `sources`, `state`
  review|making|made|failed, `settings` JSON `{models, samples, grounded, prompt}`, `dataset`, `made`, `error`) and
  `topic_run_topics` (run, topic key), which is how a topic's page finds its datasets.
- **Datasets per run:** `topic-sources-<run>` (kind `passage`, `data.topic`, `data.ref`, `data.resource`; kept; masked
  before anyone sees them) holds what the models are grounded in: its newest version, less dropped rows.
  `topic-data-<run>` (kind `chat_sft`, waiting for review; `data.topics`, `data.topic`, `data.model`, `data.endpoint`,
  `data.grounded`, `data.cites`, `data.run`; flow `topic-data`; steps `topics.passages@1`, `topics.generate@1`).
- **Rows not made from the library:** `fusion_datasets::store::Origin.resource_id` 0 now means none (provenance and
  member `resource_id` NULL), so samples about a general topic can be kept. Existing callers always pass a real id.
- **Prompt:** placeholders `{n}`, `{topic}`, `{grounding}`, `{passages}`; grounded, a prompt with neither gets the
  passages at its end. Calls ask at most 5 pairs each; spend source `topics`.
- **Label Studio for a version** (fusion-refine, which now depends on fusion-tune): a project per open, one task a row
  (`data.row` its digest); templates `review`, `fix`, `rate`, `label`, or the owner's own XML. Coming back: control
  `keep` (Keep/Drop) sets the state, `fixed_input`/`fixed_output` replace those fields, any other control goes in
  `data.<name>`; through `work::bring_rows`, so edits are masked again and the recipe keeps
  `{tool: "labelstudio", template, config, answered}`. Sessions in `<home>/refine/labelstudio-projects.json`; the
  project stays in Label Studio.
- **Closed means done:** the page opens the tool's window itself and brings the project back when that window closes;
  when it has no handle on the window, it brings it back when Fusion gets the focus again and the project has
  operations (OpenRefine) or answers (Label Studio). Bring it back now and Close without changes stay.
- **Routes:** `GET /api/topic-data`, `GET /api/topic-data/topics`, `GET /api/topic-data/topic?ref=`,
  `GET|POST /api/topic-data/runs`, `GET /api/topic-data/runs/{id}`, `POST /api/topic-data/runs/{id}/generate`;
  `GET /api/refine/projects/{project}`; `GET /api/refine/labelstudio`, `POST /api/refine/labelstudio/open`,
  `GET|DELETE /api/refine/labelstudio/projects/{project}`, `POST /api/refine/labelstudio/projects/{project}/back`.
- **Web:** Datasets › Topics (cloud, grid, Generate; the ontology's topics below as "Topics for flows"), also in the
  Data menu; `/datasets/topic/<ref>`, `/datasets/make/<run>`; the Refine tab removed (`/datasets/refine` shows the
  list), its tools on every dataset's page (`RefineBar`).

**Consequences:** each run adds two datasets to the list; the owner can delete either. Refine later: OpenRefine's own
"project closed" isn't observable over its API, so a tool opened outside Fusion's window (or reopened from another
browser) relies on the focus check or the buttons; Label Studio projects aren't deleted on return; topics from other
namespaces aren't mixed into one cloud.
## ADR-093: One person per name on the page, and Merge people that keeps everything (Unmerge puts it back)

**Status:** accepted, 2026-12-08.

**Context:** the owner saw two "Sameen" rows under a recording's waveform and asked why the same name isn't one
person, and for Merge people and Unmerge. A person is a `voices` row and names are unique, so both rows were already
the same person: the diarizer had split her voice into two speakers in that recording, both named Sameen, and the
player drew one row (and one colour) per speaker. Merging already existed (renaming a voice onto a taken name, with
"Take out" on the person's page), but it moved only the speakers and then deleted the other `voices` row, so
everything else that points at a person by `voice_id` was lost: faces and the voices flows found lost their person
(`ON DELETE SET NULL`), people tagged in pictures and "not them" answers were deleted (`ON DELETE CASCADE`), email
addresses were unlinked, and the person's graph entity lost its link, leaving two entities with their mentions apart.

**Decision:**

- **The page groups by person.** The player's speaker rows and colours (`personSlots`, `personKey` in `theme.tsx`;
  `Timeline.tsx`, the waveform's badges) group speakers named as the same person, compared trimmed and ignoring case.
  Unnamed speakers keep a row each. The Speakers panel still lists each speaker, so a wrong split can be renamed.
- **A merge moves everything** (`pytts_catalogue::people`): before the person merged in is deleted, every row of
  `face_prints`, `face_rejects`, `tagged_people`, `voice_prints`, `speaker_rejects`, `mail_addresses` and
  `kg_entities` pointing at them is moved to the person kept, in the same transaction. A row the kept person already
  has (the same picture tagged for both) can't move: it is set aside as JSON. Each move is written down in the new
  catalogue extension `fusion_people` (table `person_merge_links`: merge id, table, rowid or set-aside row). The
  extension is made only when the person merged in has such rows, so a catalogue with speakers alone keeps the
  tables it had (the store parity scenes are unchanged).
- **The graph follows** (`pytts_reads::people_merge`): the entity the person merged in had joins the kept person's
  entity (the one with their name, else the oldest) through the graph's own merge (`graph_edit::merge`, rule
  `person`), so their name becomes an alias and their mentions the kept person's. The `kg_merges` id is written down
  too.
- **Unmerge** (`POST /api/merges/{id}/undo`, "Take out", the Undo on the message) undoes those graph merges first,
  newest first, then brings the person back as before and moves back what the merge moved that is still with the
  kept person (or with nobody), and puts the set-aside rows back. A merge that brought no speakers can now be taken
  out too (it used to say "none of X's speakers are in Y any more").
- **Merge people** on the People page (pick two or more, Merge, choose the name to keep) and
  `POST /api/people/merge {into, names}` for agents; it renames each onto `into`, so every merge is one row in
  `voice_merges` and can be taken out on its own. `GET /api/merges` adds `links` and `links_still` to a merge only
  when it moved something beyond speakers.

**Consequences:** forward-only: one new extension table, nothing changed or dropped; older merges (made before this)
stay as they were and can't bring back what they already lost. The catalogue's moves and the graph merge are
separate transactions: a crash between them leaves the person merged with the two graph entities both pointing at
them, which Merge in the graph (or Find similar) joins. Same-name variants (" sameen" vs "Sameen") are one row on the
page but stay two people until merged. Refine later: suggest merging people whose names differ only in case or
spacing; an MCP tool to merge (the MCP server only reads today).

## ADR-095: Topic, person and graph node pages in three panes (left rail, page, reader)

**Status:** accepted, 2026-12-10.

**Context:** the owner showed the entity page of their own knowledge-graph explorer and asked that clicking a topic
or a person in Fusion look like it, with Fusion's own features added. That page has three panes: a rail of cards
(what it is and its counts; its descriptions; relationships grouped by type with counts; sources with mention
counts; citations marked stated or inferred, each paged), a block-editor page in the middle (an auto summary over
the user's notes, page or canvas), and a reader of the clicked source with every mention highlighted and "1 of N"
arrows. Fusion had the data spread over four pages: Datasets › Topics › a topic (datasets only), the person page
(ten tabs), the graph's node page (a mention stepper, the AI profile, claims, the node panel) and the notes page.

**Decision:**

- **One component, three uses.** `web/src/thing/ThingPage.tsx` is the page; a graph topic (`/datasets/topic/e<id>`),
  a person (`/people/<name>`, by their voice) and a graph node (`/graph/node/e<id>` or `v<id>`) render it, each adding
  its own buttons and what goes under the page (a topic's datasets and Generate; a person's faces and tabs). Word,
  ontology and group topics, recordings and speakers keep their pages.
- **Two read-only routes**, in `fusion_reads::dossier`: `GET /api/graph/node/{nid}/dossier` (about, aliases, what's
  said: the entity's description, its connections' descriptions and its stated claims; connections grouped by how
  they read from it, through `graph_links`' reverse names; sources from `kg_evidence` per recording and, where the
  resources extension holds them, `kg_resource_evidence` per document; quotes newest first; `page`/`qpage` paging)
  and `GET /api/graph/node/{nid}/reader?media_id=|resource_id=` (all lines of a source, up to 5,000, and this thing's
  marks in them). A person with no entity yet gets their recordings as sources and their own lines as marks. Nothing
  is stored, so no upgrade step.
- **The page in the middle is the notes page that was there** (BlockSuite, page or canvas, @ and #). A person's stays
  on `v<voice>` so existing notes keep showing; a thing's is `e<id>`.
- **The summary is the graph's existing AI profile** (`POST /api/graph/entities/{id}/profile`, every sentence citing
  a line), renamed Summary on the page; the shared pieces moved to `web/src/thing/Profile.tsx`.
- **Simple by default, Advanced on a switch** (remembered as `fu-pages-advanced`): Advanced shows raw link names,
  hidden connections, how each quote was found (rules = said, llm = Fusion's reading, metadata, DBpedia, user), ids,
  DBpedia, the claims, the node panel's tools (rename, retype, merge, connect, hide) and Read it again.
- **Agents**: MCP tool `get_dossier` (read-only, `node` as graph_find gives it) cuts the dossier down for a model.

**Consequences:** the graph's node page, the person page and a graph topic's page look and work alike. Mention order in
the reader is the source's line order; quotes in the rail are newest first. Refine later: highlight a person's own
lines when they have an entity too, a reader for emails as threads, and word topics on this page from search hits.

## ADR-096: The name review: word lists, then DBpedia, then AI in batches, then duplicates

**Status:** accepted, 2026-12-10.

**Context:** the owner's topic and person pages listed everyday Roman Urdu and Punjabi words as people (Hoon, Dekhi,
Kaha, Bahar, Ghar) and places (zara 59, dete 53, Bade 47, jao 38, Office 13), beside real ones (Karachi, Dubai,
Thailand). Causes, all in the rules build (`graph_build`): speech-to-text capitalises a line's first word and words
after pauses, and the capitalised-run rule took any capitalised word mid-sentence; DBpedia Spotlight (mode `text`)
spotted lower-case surfaces it could type ("zara", "jao") and `link_pending` typed some as people; and a name seen in
two recordings became "known" and was then matched in every line in lower case, so junk fed itself. The owner asked
for AI used efficiently to keep correct people, places, organisations, projects, events and dates: graph and DBpedia
first, AI in batches, and a scheduled job that removes junk and groups duplicates under one.

**Decision:**

- **Free first, in the build.** A graph-only list of everyday Roman Urdu, Punjabi and Hindi words
  (`words::NOT_NAMES_UR`, part of `stopwords::words("graph")`, shown and switchable in Stop words) is never a name;
  stop words at a capitalised run's ends are trimmed ("Woh Office" -> "Office"); a run stops where something else was
  found ("Naila Thailand"); Spotlight surfaces need a capital and no stop word; names known only from rules in 2+
  recordings ("weak") are matched only where written with a capital; more countries and cities are places.
  Given names that are also words (Zara, Naila, Sabah, Sara) are not listed: case decides.
- **The review** (`fusion_reads::graph_review`, table `kg_reviews(key, name, keep, type, same_as, by, why,
  entity_id, created)`, made with CREATE TABLE IF NOT EXISTS on first use, so existing installs need no step).
  1. `sweep`: unchecked names that are everyday words or lower case only are hidden (by `words`).
  2. `review_batch`: unchecked names, most mentioned first, 40 per call with two quotes each and up to 80 known names
     (voices first); the model answers entity/type/spelling/same_as as JSON. Not a name: hidden. Type changed. Same
     as a known name, or its spelling is one already there: merged (`graph_edit::merge`, logged and undoable; a voice's
     person keeps the names). Else renamed with the old name kept as an alias.
  3. `pairs_batch`: open duplicate pairs of tiers A and B (`graph_dupes`, looked for again daily) judged 25 per call;
     the same ones merged through `graph_dupes::decide_as` (rule "AI review: the same"), the others dismissed.
  Each name is asked about once ever (its verdict keyed by name), the builds read verdicts (`Context::reviewed`): a
  dropped name isn't created again, a reviewed type is used. Calls go through `llm::Client` (Settings › AI, local by
  default; spend ledger and budgets apply).
- **Yours win.** Names that are kept (your edits), have a voice, are dates or come from metadata are never reviewed.
  `POST /api/graph/entities/{id}/fix` (not a name, or a type) marks the name kept; `POST /api/graph/review/undo` shows
  a hidden name again and makes it yours.
- **Scheduled.** The server's graph loop (`keep_graph`) runs `graph_review::scheduled` after each catch-up: the sweep
  every round, one AI batch of names and one of pairs at most every minute while there's work (ten minutes when
  there's none or a call failed). Switches `review_auto` and `review_ai` (both on) live in `kg_meta`, set from the
  page (`PUT /api/graph/review`), not the settings table (generated from the Python reference).
- **Projects** are a type (`Project`) for edits, the review and the web's type look.
- Agents: the routes above, `fusion graph review [--no-ai]`; the web: **Clean up names** popover and a **⋯** menu on
  People, Places and the page's own name, Undo in a toast instead of a confirm.

**Consequences:** the rules build no longer matches the Python reference's graph exactly (graph_build_parity's
capitalised and Spotlight cases differ by design). Refine later: let the AI read whole recordings only for names it
can't settle from two quotes; review names found in documents and email (`kg_resource_evidence`) the same way; an
MCP tool (the MCP server only reads today); show the review's spend on the AI spend page by source.


## ADR-097: Homes, the PARA way: projects, areas and resources, one home per thing, organised just enough

**Status:** accepted, 2026-12-13 (the owner said "build it" to the Life OS design of 2026-12-11, whose open choices
this takes as recommended there: one home per thing, goals later, the catalogue's own SQLite tables, no starting
templates yet).

**Context:** Fusion had seven ways to group things (collections, sources, tags, fields, graph groups, the ontology
topics' `area` column and notes) and none of them said where a thing belongs for the owner. The design
(`/mnt/project-files/organise-model/`, proposed.prisma) borrowed Life OS's one trick that keeps it tidy: one hub of
projects, areas and resources everything links to, an inbox that is just "has no home yet" and an archive that is just
a flag. The owner's rule: organise just enough to keep things easier.

**Decision:**

- **Catalogue extension `fusion_homes`** (ADR-025's mechanism, v1, made the first time a home is made or a thing
  filed; readers never create it): `homes(id AUTOINCREMENT, kind project|area|resource, name, parent_id, status
  active|paused|done (projects), archived, review_every_days, last_reviewed, aliases JSON, note, by you|upgrade,
  created, updated)`, unique (kind, name) case-insensitive; `filings(target PRIMARY KEY, home_id, by
  you|alias|graph|upgrade, score, confirmed, at)`. Each namespace's catalogue has its own homes (ADR-076).
- **Targets** are the strings Fusion already uses: `e7` graph thing, `t9` ontology topic, `g3` graph group, `v3`
  person, `d4` dataset, `c2` collection, `m12` recording, `x45` file, `f:<id>` workflow. These names are now stored,
  so they are a one-way door.
- **One home per thing.** Recordings and files are rarely filed by hand: their home is the home of the topics they're
  most about (`kg_evidence` mentions of filed graph things, plus `onto_assign` scores of filed ontology topics); a
  filing by hand wins. A home's page shows its own homes, what's filed in it and its homes, the recordings that mention
  its topics and the people heard in them.
- **Needs a home** is a view: graph things that are topics (not people, dates or times), ontology topics, groups,
  named people, datasets and collections with no filing, the most mentioned first. Each shows a guess from the cheap
  rungs only: a home's name or alias is its name or a whole word in it (`alias`), else a graph thing it's linked to
  is filed (`graph`). Nothing is filed without the owner picking it (one button files every guess on the page).
  The embedding, DBpedia-type and AI rungs of the design come later.
- **Review**: a project asks for a look every `review_every_days` (7 by default) from its last look; done and
  archived projects never do.
- **Upgrade** (`POST /api/homes/seed`, a button, safe to run twice): each ontology topic marked project, area or
  resource (archive: an archived resource) and each graph `Project` becomes a home of its name with that topic filed
  in it.
- **Undo, not confirm**: deleting a home answers everything needed to put it back (`POST /api/homes/restore`);
  filing answers where each thing was before.
- **Agents**: `/api/homes` (list, make), `/api/homes/{id}` (page, change, delete), `/api/homes/{id}/reviewed`,
  `/api/homes/needs`, `/api/homes/of?target=`, `PUT /api/homes/file`, `/api/homes/seed`, `/api/homes/suggestions`,
  `/api/homes/restore`; MCP `list_homes` and `get_home` (read-only, as every MCP tool). Changes publish a `homes`
  event.
- **Web**: Homes in the Library menu (`/homes`, `/homes/needs`, `/homes/review`, `/homes/{id}`), and a Home picker on
  topic, person and graph node pages.

**Consequences:** the ontology half of the design (per-namespace classes with aliases, examples and DBpedia types;
typed relations; every topic and entity classed, "Thing" until then) is the next unit: the classes already in
`onto_classes` (fusion_datasets v1) move into it with an upgrade step. Refine later: the embedding and AI rungs, a
nightly realign that proposes new homes, a day page, goals (`kind` goal), quick-action buttons that run a flow, an
export of a namespace's homes as a template, a flow node that files.

## ADR-098: Kinds of things: every graph thing has one kind (or none), kinds nest, typed links between things

**Status:** accepted, 2026-12-13 (the ontology half of the Life OS design of 2026-12-11; the owner asked to build the
whole design with full autonomy, and its open choices are taken as recommended there).

**Context:** ADR-097 gave things a home (where they belong). The design's other half says what each thing is: a class
(the owner's word in the design; "kind" on pages, which is plainer), classes nested, typed relations between classes,
and every entity classed ("Thing" until it is). Fusion already had `onto_classes` and `onto_relations` (fusion_datasets
v1, ADR-028) with names, parents, definitions and the graph types a class covers, used by the Datasets page only.
ADR-097 expected those to move into a new store; moving them gains nothing (they are already per namespace, one per
catalogue, ADR-076) and would risk the Datasets page's data, so they stay and are shared.

**Decision:**

- **Catalogue extension `fusion_kinds`** (ADR-025's mechanism, v1, made the first time a kind, classing or link is
  written, after fusion_datasets; readers never create it; registered for salvage by `fusion_datasets::register`):
  `onto_class_extra(class_id PRIMARY KEY → onto_classes, aliases JSON, examples JSON, dbpedia JSON)`;
  `onto_classing(target PRIMARY KEY, class_id → onto_classes, by you|dbpedia|alias, score, at)`;
  `onto_links(id AUTOINCREMENT, src, relation_id → onto_relations, dst, by, at, UNIQUE(src, relation_id, dst))`.
  Targets are ADR-097's strings (`e7`, `v3`, `t9`, `g3`, `d4`, `c2`, `m12`, `x45`, `f:<id>`). No existing table changes.
- **A thing's kind**: its own classing; else, for a graph thing, the deepest accepted kind whose `graph_types` hold its
  type (a person who speaks, `v`, is a Person); else none, a "Thing". Rejected kinds never count.
- **Picking a kind sets the graph type** when the kind, or the nearest kind above it that names graph types, covers
  types and the thing's type isn't one of them (through `graph_review::fix`, so the name is kept). The answer says the
  type before, and Undo (`PUT /api/kinds/classify` with `type`) puts it back. Guesses taken in bulk set no type.
- **Needs a kind** is a view: graph things not hidden, not Date/Time, with no classing and a type no kind covers, the
  most mentioned first. Guesses use the cheap rungs only: the entity's DBpedia classes (`uri_types`, most specific
  first) against a kind's `dbpedia`, then a kind's name or alias as whole words in the name. Nothing is classed
  without the owner picking it (one button takes every guess, with Undo).
- **Starter kinds and relations** (`POST /api/kinds/seed`, a button, safe to run twice, adds only names not there):
  Person, Organisation (covers Organization), Place (Location), Project, Event, Product, Concept, with other words and
  DBpedia classes; works_on (Person→Project), member_of (Person→Organisation), located_in (→Place), attended
  (Person→Event), knows (Person→Person), part_of.
- **Links are checked** against the relation's kinds: a thing that has a kind must be of the relation's from/to kind
  or a kind under it; a thing with no kind may link (classing it is a separate choice). A thing can't link to itself.
- **Undo, not confirm**: deleting a kind answers its row, extra, classings, kinds under it and relations from or to
  it (`POST /api/kinds/restore` puts them back with the same id); deleting a relation answers it and its links.
- **Agents**: `GET /api/kinds`, `POST /api/kinds/seed`, `POST /api/kinds/classes`, `PATCH|DELETE
  /api/kinds/classes/{id}`, `POST /api/kinds/restore`, `GET /api/kinds/needs`, `GET /api/kinds/of?target=`, `PUT
  /api/kinds/classify`, `POST /api/kinds/guesses`, `POST /api/kinds/relations`, `PATCH|DELETE
  /api/kinds/relations/{id}`, `GET|POST /api/kinds/links`, `DELETE /api/kinds/links/{id}`; MCP `list_kinds` and
  `get_kind` (read-only). Changes publish a `kinds` event.
- **Web**: Kinds in the Library menu (`/kinds`, `/kinds/needs`, `/kinds/relations`, `/kinds/{id}`), and a Kind picker
  plus a Links dialog on topic, person and graph node pages.

**Consequences:** the extension's table names and the `by` values are stored, so they are a one-way door; the targets
were already one (ADR-097). Refine later: embedding and AI rungs for kinds and homes, a nightly realign proposing kinds
and links from the graph's own relations (`kg_relations` types into `onto_links`), kinds for files and recordings by
what's in them, a class list file to share kinds between namespaces, the day page, goals.

## ADR-099: AI guesses wait for the owner, the daily pass only guesses, the day page is a view

**Status:** accepted, 2026-12-13 (the rest of the Life OS design of 2026-12-11: the AI rung, the nightly pass, the
day page; built with full autonomy as the owner asked, the choices below taken as the design recommended).

**Context:** ADR-097 and ADR-098 guess homes and kinds from cheap clues only (names, aliases, DBpedia, the graph). Most
things have no such clue. The design adds an AI rung, a nightly realign, and a day page that joins everything by date.

**Decision:**
- **AI guesses are stored, never applied.** Two new forward-only steps: `fusion_homes` v2 adds `home_guesses(target
  PK, home_id NULL → homes CASCADE, by, score, why, at)`; `fusion_kinds` v2 adds `onto_guesses(target PK, class_id
  NULL → onto_classes CASCADE, by, score, why, at)`. `by` is the model's name; a NULL id means "the model saw none
  that fits", so it isn't asked again. A thing is asked again only once a home (kind) was added or changed after it
  was asked. AI guesses come after the cheap ones and show as the same buttons with `how`/`by` "ai" and the model's
  reason; nothing is filed or classed until the owner presses them (or "take every guess").
- **Batches of 40**, with the home names/aliases/notes (or the kind tree with DBpedia classes) and up to a few quotes
  per thing; the model answers JSON (`{"items": [{"n", "home"|"kind", "sure", "why"}]}`), parsed leniently. Calls go
  through the usual LLM client, so they are logged in the AI spend ledger (source `homes`/`kinds`) and stop at the
  budget. `POST /api/homes/ai` and `POST /api/kinds/ai` run up to 25 batches as a background job (400 with "AI isn't
  set up" otherwise).
- **The daily pass** is a hook, not a new scheduler: `graph_review::add_organiser(source, fn)` registers organisers,
  and the graph review's scheduled run calls `organise` (up to 5 batches each) after its own work, at most once a day
  (`kg_meta.organise_at`). It only stores guesses.
- **Links from the graph are offered, not copied.** `GET /api/kinds/links` adds `suggested`: the thing's
  `kg_relations` whose type (folded) is a relation's name or one of its link types, that fit the relation's kinds and
  aren't links yet. One press links one. (ADR-098's "nightly realign into `onto_links`" becomes this view, so the
  owner decides.)
- **The day page stores nothing.** `GET /api/day?date=YYYY-MM-DD` (the computer's time zone, today by default) or
  `?from=&to=` (the page sends the browser's own day): recordings by `COALESCE(birthtime, mtime_ns)`, files (not
  recordings, not mailboxes, state ok) by `COALESCE(dated, mtime_ns, first_seen)`, Person things heard in that day's
  recordings, filings made that day, notes written that day; each recording/file/person with its home; `prev`/`next`
  the nearest times with a recording or file. Up to 300 of each. MCP `get_day` (read-only). Web: Library › Day,
  `/day` and `/day/{date}`.

**Consequences:** the two guess tables and their `by` values are stored (a one-way door, additive). Guesses go stale
by design when homes/kinds change, and are kept until then. Refine later: guesses from meaning (embeddings), flow runs
and emails' own day on the day page, a week view, goals, buttons on a home that run a workflow.

## ADR-100: A sandbox runs where its placement says: this machine or a compute node, over private routes only

**Status:** accepted, 2026-12-13 (asked by the owner: "when running any sandbox allow choosing node ... use the
private ip and nebula based traffic"; the owner approved the saved names below on 2026-12-13).

**Context:** six tools start microVMs (the chat's shell, `exec.cli`, `agent.run`, OpenRefine, Label Studio, speech
training), each with its own copy of the microsandbox code, all on this machine. Compute nodes (Noise link, ADR on
nodes) already run flows; the Nebula tunnel (ADR-080, PR 80) gives nodes mesh addresses.

**Decision:**
- **One abstraction, a placement.** New crate `fusion-sandbox` (`rust/sandbox`): `Place` (`""` the default, `here`,
  `node:<id>`), `Plan` (image, mounts, CPUs, memory, user, env, network, published ports, bridge), and the `Exec`
  trait. `exec_for(&Place)` gives the runner; `local()` is the one microVM runner, `Remote` (registered by the nodes
  crate) runs on a node. Every tool goes through it; a new caller adds a `run_on` and nothing else.
- **Kept names (the one-way door):** the param `run_on` (format `sandbox-place`) on `exec.cli` and `agent.run`; the
  chat setting `sandbox_on`; `run_on` in OpenRefine's and Label Studio's setup files and speech training's options;
  `place` and `serve_nodes` in `<home>/sandboxes.json`. Values are the text above; empty means the default.
- **Remote runs** use the existing nodes link (Noise, request/response plus new byte streams `{"s", "d"|"end"}`):
  `sandbox.hello/have/put/run/rpc/ports/connect/get/done/stop/manage`. Folders go as tars cached by fingerprint;
  only changed files of writable folders come back; `staying` folders live on the node (`keep/`). The chat's tools
  are relayed back as the bridge's rpc files. Published ports are forwarded as streams to `127.0.0.1` on the host,
  never opened on the node's network.
- **Private routes only:** a node is dialled only at mesh addresses (Settings › Mesh, preferred) or private ones
  (RFC 1918, 100.64/10, ULA, link-local, loopback); a host name must resolve to such addresses only. Otherwise the
  node is shown as unable to run sandboxes, with the reason.
- **A node opts in:** it runs sandboxes for others when its build has them and `serve_nodes` is on (default on).
- `data.python` is unchanged: it runs in Fusion's built-in Python, not a VM.

**Consequences:** callers lost their own microVM code (one runner, one memory admission). A remote run costs a
first upload of the folder; cached after. Refine later: dialling over Fusion's own userspace mesh tunnel and node
members initiating handshakes (next PR), relays and IPv6 underlay, streaming logs from a node's VM live.

## ADR-101: DBpedia through one of the owner's nodes, answered from that node's own services

**Status:** accepted, 2026-12-13 (the owner: "do allow running it via a node (and microsandbox on node)", after
choosing DBpedia off for new installs).

**Context:** the graph's DBpedia lookups send names (and in *text* mode, lines) to DBpedia's public servers. The
owner wants them answered on their own machines. English DBpedia Spotlight needs about 16 GB of memory, more than the
laptop should give, so it belongs on a bigger node.

**Decision:**
- **The choice is stored with the DBpedia cache**, not in the settings table (which mirrors the original app): a
  `prefs(key, value)` table in `<catalogue>.dbpedia.db`, key `node` (a node's id or name; empty for none). Additive.
- **Questions, not HTTP, cross the node link.** With a node chosen, `DBpedia::lookup` (after this machine's label copy),
  `spot` and `sparql` send `{t: "dbpedia", kind: lookup|spot|sparql, ...}` over the existing Noise session
  (`NodesApi::dbpedia_via`, registered with `fusion_reads::dbpedia::set_via`). Answers are cached here like the
  services' answers (kind `node:<kind>`). With no node link running, the lookup fails as "link down"; it never falls
  back to the internet.
- **The node answers from its own network only** (`fusion_reads::dbpedia::serve`): its label copy, then a Lookup at a
  local address (loopback, private ranges, 100.64/10, `.local`, fc00::/7), then Spotlight's links for the whole name;
  `spot` needs a local Spotlight; `sparql` with no local endpoint answers nothing. A public address is refused with a
  message saying what to do. A node never forwards to another node.
- **Spotlight in a microsandbox VM on the node** (`rust/app/src/dbpedia_node.rs`, sandbox builds): image
  `dbpedia/dbpedia-spotlight` pinned by manifest digest, `spotlight.sh en`, 2 CPUs, 16 GiB (admitted through Fusion's
  memory limit), port 80 published on 127.0.0.1 only, the model kept in `<home>/graph/spotlight`. The first start may
  reach `*.dbpedia.org` on 443 to download the model; later starts have no network. Started, stopped and checked from
  the asking machine with `{t: "dbpedia.service", action}`.
- API: `GET|PUT /api/graph/dbpedia/node`, `POST /api/graph/dbpedia/node/service` (`{action, on?}`),
  `POST /api/graph/dbpedia/node/test` (`{name}`); Settings › Knowledge graph shows the picker, the VM buttons and a
  try-a-name box.

**Consequences:** the `dbpedia` and `dbpedia.service` message types and the `prefs` table are new names other
versions see (one-way, additive; an older node answers "no such request"). The Spotlight image is amd64 only, so the
node must be x86-64. The "Run any sandbox on a chosen node" work (ADR-100) may move the VM onto its placement
abstraction later, keeping the digest, memory, mount and first-start-only egress. Refine later: a DBpedia Lookup VM
(needs an index built from the Databus), other Spotlight languages, the label dump fetched onto the node from the UI.

## ADR-102: Fusion runs the mesh: nodes join by themselves, Fusion relays, handshakes both ways, IPv6 underlay

**Status:** accepted, 2026-12-13 (asked by the owner: "build it", including relaying, Fusion-to-Fusion handshakes and
IPv6; "a self managed by fusion app but allow management by user as well"). The `mesh.json` additions are optional
fields with defaults, so older files read the same.

**Context:** ADR-080 made Fusion a Nebula CA with a responder-only tunnel (part 2) at 10.73.0.1. Compute nodes are
reached over the Noise nodes link at addresses typed by hand; ADR-100 sends sandboxes to them over private routes,
mesh first, but nothing put a node on the mesh, the tunnel couldn't start a handshake, and Nebula clients behind
strict NATs had no relay.

**Decision:**
- **Members.** A machine without its own CA can be a *member* of another Fusion's mesh: `mesh.json` gains `member`
  (hub name, network, CA PEM, its certificates and address, lighthouses `{address, at}`, revoked list, joined) and
  `settings.auto_nodes` (default true). Its key is made the first time (`member_key`); `join` checks the certificate
  is for that key and signed by the CA given. A member's tunnel reports to the hub as its lighthouse and doesn't
  relay.
- **Fusion manages it, the person can override.** The nodes link's hello carries `info.mesh` (hub, auto, network,
  address, UDP port, certificate fingerprints, revoked count, CA mark). After a hello the hub enrols a linked node
  that isn't on a mesh (`mesh.key` → sign as kind `fusion` → `mesh.join`), renews it when a third of its life is left
  or the revoked list changed, and sends `mesh.leave` to a revoked one; a node reaching a hub asks itself
  (`mesh.enrol`). `auto_nodes` off on the hub: nodes join only by hand; off on a node (set by **Leave**): it doesn't
  rejoin. A revoked node is never re-signed until restored; a node on one hub's mesh refuses another's CA.
- **Handshakes both ways** (Noise IX initiator), with retries; packets for a peer with no tunnel wait (64) while one
  starts; when both start at once the lower mesh address's handshake wins.
- **Relays** as Nebula's `relay_manager`: the hub answers `CreateRelayRequest`/`Response` and forwards
  `Message/Relay` packets; its lighthouse replies name itself as relay (fields 5 and 7). Checked with two real
  nebula 1.10 clients whose direct path was dropped.
- **IPv6 underlay:** one dual-stack UDP socket; IPv4 peers are sent to as mapped addresses. Addresses inside the
  mesh stay IPv4.
- **Dialling over the mesh from inside Fusion** without a TUN device: `tunnel::dial(vpn, port)` gives a loopback
  TCP stream carried by the userspace stack. The nodes link (and so sandboxes on nodes) tries a peer's mesh
  address first whenever this machine's tunnel reaches it; the tunnel also serves the nodes port at the mesh
  address. The link's own Noise authentication is unchanged.

**Consequences:** adding a node in Nodes is enough to put it on the mesh; traffic between Fusion machines no longer
depends on their private addresses staying the same. The hub is a single lighthouse and relay (a second hub is not
supported). Refine later: IPv6 inside the mesh, a member's lighthouse address learned when the hub moves, relays by
members.

## ADR-103: The learning loop: corrections → a frozen dataset version → an adapter judged against the model in use → used only when better, with roll back and a budget

**Date:** 2026-12-13 · **Status:** accepted (unit LL; the owner's second review asked for one complete,
validated continuous-learning workflow)

**Context:** every stage existed on its own page (Same or not? answers, datasets and versions, adapter training,
held-out evaluation, Use it), but nothing joined them, so "Fusion learns from you" was a claim, not a loop.

**Decision:**
- One loop per kind Same or not? trains: faces, voices, pictures (`fusion_tune::learn`). A turn: count corrections
  (answered pairs; "not sure" doesn't count) → stop if the day's budget of trainings is spent → stop if there is
  nothing new → `same::to_dataset` and **freeze** a new version of `same-<kind>s` → train with the same options as
  Same or not? (`same::fit_against`) → score the base, the adapter in use and the new adapter on the same held-out
  answers (pairs AUC; the split is by anchor hash, so held-out answers stay held out across turns) → if the gain over
  the one in use is below `min_gain`, keep what is in use; otherwise switch at once (`switch = auto`) or wait for the
  owner (`switch = ask`, the default). Switching uses `same::view::switch`; faces are regrouped after.
- Roll back switches to the adapter that was in use before the newest switch still in use.
- Settings per loop (defaults: off, every 20 new corrections, ask, 0.01, 4 trainings a day) and every run are kept
  in two new tables of the tune extension, `learn_loops` and `learn_runs` (schema step V5, additive). Runs keep the
  dataset version, both adapters' names and all three scores, so a past decision can be checked.
- Running by itself: a `learning` thread looks every 10 minutes and runs loops that are on and have enough new
  corrections. The engine's triggers are about resources, not counts, so the thread does the counting; the
  `learning-faces/voices/pictures` workflows (`learn.turn` → `control.if` waiting → `flow.approve` → `learn.switch`)
  run the same turn by hand with the owner's approval in the Approvals page and Telegram.
- API under `/api/learning`, MCP `learning_status` (reads only), the Learning page under Data.
- A demo world (`learn::demo`): invented face prints of 6 people under two lights, answered by the truth, so the
  loop shows a real gain on held-out answers in CI and in the demo home. Refused when the home has faces.

**Consequences:** `learn_loops` and `learn_runs`, the step names `learn.turn` and `learn.switch` and the workflow ids
`learning-<kind>s` are names saved flows and other versions see (additive). Speech (Whisper LoRA) and meaning
(embedding adapters) are not in the loop yet: they train from their own pages and the Learning page links there.
Refine later: those two loops, on a node or a rented GPU within the AI budget; a trigger kind for "N new rows" so
the thread can become a flow trigger; the demo seeder wired into the demo home's loader.

## ADR-104: Invalid source files: a stored result kind `invalid`, apart from `failed`

**Date:** 2026-12-14 · **Status:** accepted (the owner asked for it and confirmed the stored name `invalid` on
2026-12-14)

**Context:** on the owner's archive most recordings counted as failed were corrupt source files (no codec
parameters, no moov atom, 0 bytes). The Dashboard showed them as a red share of "failed", which made Fusion look
unreliable when the runs had done nothing wrong. Failed files (triage, Watch) already told "Unreadable" and "0 bytes"
apart, but only as a reason worked out on the page, never as what the catalogue keeps.

**Decision:**
- A new `results.kind`, **`invalid`** (label "Invalid source file"), for a run stopped by the file itself: the file is
  there and this computer may read it, and it holds 0 bytes or ffmpeg's or the pipeline's readers say it can't be
  decoded (the words in `fusion_catalogue::invalid::WORDS`, the list triage's "Unreadable" already used). Words that
  blame this computer (permission denied, operation not permitted, input/output error, an iCloud file still
  downloading, no such file) keep it `failed`. Status lines read `invalid source file: <what was said>`; the error
  (traceback) is kept as for a failure.
- Written at decode time by the pipeline (`batch/files.rs`, `invalid_source`). A run's summary gets an `invalid`
  count only when it had one (`not_run` subtracts it), so runs with none read as before.
- **Forward-only reclassification** as the catalogue opens (`Store::open`, beside CLASS_FILL): `failed` rows whose
  status or error carries a decode word, or whose catalogued size is 0, become `invalid` (the status's `FAILED: `
  becomes `invalid source file: `). It reads first and writes only when a row is waiting, touches only `failed` rows,
  and nothing turns `invalid` back into `failed` except a new run of that file. No meta marker (store parity records
  the meta table). Tested on a copy of the fixture catalogue.
- Failed files (`/api/triage`) list both kinds, each item with its `kind`, `kind=failed|invalid` filters, the listing
  gives `invalid` and `kinds` counts; Check their sound moves a failed recording whose file it proves broken to
  `invalid`. Try again by ids takes either; by folder or all it takes failed ones unless `kind` says `invalid` or
  `all`. The watcher doesn't take unchanged `invalid` files again by itself, as for `failed`. Search leaves them out
  unless a Status is chosen (`f.kind=invalid`). `/api/failed` stays failures only, with an `invalid` count when there
  are some; the run's dashboard outcomes get `invalid` when a run had any.
- The Dashboard shows them grey ("Invalid source files", opening Watch on them), leaves them out of the Transcribed
  share, and never counts them as failed.

**Consequences:** `invalid` is a stored name that saved searches and the API carry: a one-way door. Python's pytts
never writes it; parity cases don't change (the fixture has no failed rows, and every new key appears only when
non-zero). Notifications for failures don't fire for invalid sources. Refine later: a re-check that probes all
invalid files on a schedule and returns repaired ones to the queue by themselves.

## ADR-105: Fusion's own chat model (provider `fusion`), compute plugins built into the binary, nodes' builds from the public releases

**Date:** 2026-12-14 · **Status:** accepted (the owner kept the provider name `fusion` and the `plugins/.bundled/`
folder, both one-way doors, on 2026-12-14)

**Context:** the setup-steps count (docs/setup-steps.md) found the highest friction in four places: every AI feature
needed Settings › AI and a provider's key (6 steps), the compute plugins only came from `make plugins` in a source
checkout (14 steps on a Mac), the Linux tarball had no sandbox (a source build for 11 features), and nodes asked the
private repository's `releases/latest`, which skips pre-releases, so a Linux node always built Fusion there.

**Decision:**
- **Fusion's own chat model.** fusion-candle's `chat` (Qwen2.5-1.5B-Instruct, Apache-2.0, Qwen's q4_k_m GGUF, 1.1 GB,
  and its tokenizer), downloaded on first use and pinned by revision, size and SHA-256 like every model. The binary
  serves it on 127.0.0.1 (a port the system picks, a random key per run) in the OpenAI chat format, streamed or not,
  tool calls in Qwen2.5's `<tool_call>` form turned into OpenAI's. fusion-reads holds the hook
  (`llm::set_builtin`), so the three AI clients (reads, ask, steps) reach it as they reach LM Studio, unchanged.
  It's used when the provider is `fusion`, and when AI isn't set up at all (provider unset or `openai`, no server
  address, no key in settings or the environment); any provider or key set switches it off. The model loads on the
  first reply; while it downloads, requests get 503 with Retry-After, which the clients wait on. One reply at a time.
  It makes no embeddings (`embed_provider: auto` keeps the built-in MiniLM when it's in use). Its calls cost nothing
  in AI spend (a local server). `FUSION_BUILTIN_AI=0` turns it off (CI, and the parity tools, which compare with
  the Python original that has none). Not in the settings table's provider choices (recorded parity cases keep
  them); the web pages add `fusion` to their lists.
- **Compute plugins built in.** `make plugins-wasm` builds the five compute plugins as WebAssembly beside their
  plugin.yml; rust/app's build.rs embeds every `rust/plugins/compute/<id>/` that has its .wasm, and each read of
  the plugins unpacks them into `<home>/plugins/.bundled/<id>/` first (written aside and renamed; `<id>.sha256`
  says which files, so it's rewritten only when they change). Built-in plugins are read after your own and your
  links, and give way, silently, to a plugin of the same id. `make` (all) and the release builds run it; a
  plain `cargo build` without the .wasm files builds a fusion with none. Their `fusion:` range is `>=0.1` (it was
  `>=2.17`, which refused the public 0.1.0).
- **The Linux tarball with the sandbox** (desktop.yml), as the Mac's: the microVM runtime downloads on first use.
- **Nodes' builds from adeelahmad/fusion.app**, the newest release that has the platform's build (drafts skipped,
  pre-releases taken, the 30 newest looked at), no token for it (a token only when `FUSION_RELEASES_REPO` names
  another repository).

**Consequences:** a fresh install answers AI questions with no setup, slowly and plainly (a 1.5B model on the CPU or
Metal, 8k tokens); Ask's longer research still wants a larger model, and the docs say so. The binary grows by the
plugins' .wasm (a few MB). `fusion` as a provider and `.bundled` as a folder are names that flows, settings and homes
carry. Notarisation (an Apple Developer ID) stays out of scope.

## ADR-106: The serverless track: companies run their Step Functions and Lambda code on their own machines, apart from the personal app

**Date:** 2026-12-14 · **Status:** proposed (the owner chose "full serverless track" on 2026-12-14; the names below
are this ADR's picks and are fixed when the owner merges it)

**Context:** the owner asked why Amazon States Language (ASL) support was rated low value and said companies and
people want to go serverless: they should be able to bring their Step Functions and Lambda code to Fusion and run it
on their own machines and mesh. The scoping (14 Dec, `/mnt/project-files/asl-aws-scope/`, artifact
TsTQMFPXBFLfRW946PZWdN) sized it: ASL as one interpreter node ~25-35 thread-days, AWS plugin core ~20-25, AWS
machines as mesh nodes +7-10. Fusion's rules say "one person and their own data" and "no extra services", which a
company's serverless platform breaks, so the track needs its own rules, and the names that saved flows, ASL
definitions and plugin manifests will carry need fixing before four threads build on them.

**Decision:**

1. **A separate track.** "The serverless track" is the work that lets a company or person run their ASL state
   machines and Lambda-compatible functions on machines they own (this one, their compute nodes, the Nebula mesh,
   their own cloud accounts). It is built in five units: (1) this ADR; (2) the `aws` plugin; (3) `flow.states`;
   (4) Lambda-compatible functions in microsandbox (AWS's runtime images and its Runtime Interface Emulator);
   (5) EC2/Fargate GPU machines as mesh nodes. Each later unit writes its own ADR for its own one-way doors.
2. **It never touches the personal app.**
   - Off until turned on (a setting, or using one of its nodes or pages by hand). Nothing it adds runs in a built-in
     or automatic flow, and no built-in flow changes.
   - It reads and writes none of the owner's catalogue rows, people, recordings or derived files unless a user's own
     flow hands them to it. Its own state lives in flows.db (runs, as every flow does) and its own files in its own folders
     (`<home>/functions/`, `<home>/flows/states/`); no new catalogue extension without a later ADR.
   - Every personal-app gate stays green and unchanged (cli_parity, flow_default_parity, flows_e2e, pages_sweep,
     the store and settings gates); a unit of this track that changes a recorded case is wrong.
   - Its code sits in its own crates, plugin and pages (a `Serverless` menu entry only when turned on).
3. **An exception, for this track only, to two rules:**
   - "One person and their own data": the track may serve a company's people and its programs (callers of a
     function, starters of an execution), with their own tokens. The personal app's wording and sign-in stay as they
     are.
   - "No extra services": the track may keep long-lived things running (warm function sandboxes, an endpoint that
     takes invocations and execution starts). It still adds no outside database, queue or server program: state in
     flows.db and files, functions in microsandbox VMs Fusion starts, one binary. AWS's runtime images download on
     first use pinned by digest, as OpenRefine's do (ADR-056); Fusion itself still needs no runtime.
   Every other rule holds for the track: local first (AWS's own services only through the `aws` plugin), one binary,
   forward-only migrations, one-way doors by ADR, no new trait inference.
4. **`flow.states`** (label "State machine", role `control`) is the one node that runs an ASL definition, kept
   exactly as written: param `definition` (the ASL JSON object inline, so a saved flow carries it) or `file` (an
   `.asl.json` in `<home>/flows/states/`). Input port `input`; output ports `output`, `error`, `cause`, `status`.
   Fusion's flow format 1 is not replaced and the engine stays a DAG: cycles, Catch and the JSON document live
   inside the node, checkpointed after each transition in the item's checkpoint as `{state, document, context,
   attempts}`. A failed Fusion step is `States.TaskFailed` with the step's error kind as the cause's kind; a timeout
   is `States.Timeout`.
5. **Task resources.** In a `Resource`:
   - `fusion:step:<kind>` runs that Fusion step kind (any registered kind, plugins too), for example
     `fusion:step:image.ocr` or `fusion:step:plugin.aws.s3_get`. `Parameters` fields named after the step's input
     ports feed those ports, the rest are its params; the Task's result is the step's outputs by port name.
   - `fusion:flow:<flow id>` runs a saved flow, handed the input as its Loop input value (as `flow.for_each` does).
   - `fusion:function:<name>` runs a local Lambda-compatible function (unit 4).
   - The `fusion:` prefix is Fusion's; any other `fusion:<what>:` form needs a new ADR.
   - `arn:aws:states:::<service>:<action>` (with `.sync` and `.waitForTaskToken`) runs the matching `plugin.aws.*`
     node; unit 3 keeps the table, built from the node ids below.
   - A Lambda resource (`arn:aws:states:::lambda:invoke` with `FunctionName`, or a function ARN) runs the local
     function of that name when one exists, and real AWS Lambda only when none is and the `aws` plugin
     is set up. Local first.
   - A resource that maps to nothing is refused when the definition is checked, naming it, never at run time.
6. **One `aws` plugin.** The SageMaker plugin (`rust/plugins/compute/aws`, id `aws`) grows into it: id stays `aws`,
   its name becomes "AWS", keys and region are set once, `plugin.aws.train` keeps its name and params. Node kinds are
   `plugin.aws.<id>` (the manifest rule `plugin.<plugin>.<id>`), ids `<service>_<action>` in snake_case:
   `s3_get`, `s3_put`, `s3_list`, `s3_delete`, `s3_presign`, `dynamodb_get`, `dynamodb_put`, `dynamodb_query`,
   `lambda_invoke`, `sqs_send`, `sqs_receive`, `sqs_delete`, `sns_publish`, `events_put`, `sfn_start`,
   `sfn_describe`, `batch_submit`, `ecs_run_task`, `ec2_run`, `ec2_terminate`, `sagemaker_process`,
   `sagemaker_transform`. A node's params are the snake_case of AWS's own request fields (`Bucket` → `bucket`,
   `FunctionName` → `function_name`); a node id not listed here is added by the unit that builds it and recorded in
   its ADR, using the same rule. The exception is a node that fills a cross-provider compute group, which keeps
   that group's shared id in every provider plugin: `train` (group `compute/train`) and `machine` (group
   `compute/machine`, so `plugin.aws.machine`).
8. **Rented machines** (unit 5): such machines join as a sandbox place `pool:<id>` (ADR-100's placement), pools are
   kept in `<home>/pools.json`, and a provider plugin starts them through its `compute/machine` node. GPU EC2
   instances (g5, g6) have no KVM, so sandboxes there need nested-virtualisation instance types or `.metal`; GPU work
   on them runs as native steps.

7. **Local functions** (unit 4): node `function.invoke`; a function is a folder `<home>/functions/<name>/` holding
   `function.json` (fields `runtime`, `handler`, `memory_mb`, `timeout_s`, `env`, `net` (`none` or a list of https
   hosts), `run_on`) and `code/`. Runtime ids are AWS's own (`python3.12`, `python3.13`, `nodejs20.x`, `nodejs22.x`,
   `provided.al2023`, `java21`, `ruby3.3`), each pinned to a `public.ecr.aws/lambda` image by digest. A function's
   failure keeps Lambda's `errorType` as the step's error kind. Page Workflows › Functions; CLI
   `fusion functions ls|add|invoke|rm`.

**Consequences:** the names above (`flow.states` with its params and ports, the `fusion:step:`, `fusion:flow:` and
`fusion:function:` resources, `plugin.aws.<id>` and its param rule, `function.invoke` and `function.json`, `pool:<id>`, `pools.json`, `compute/machine`) are one-way doors once flows are saved with them. The project's working rules, MEMORY.md and the
plan carry the track's exception, scoped to the track. The personal app's behaviour and the owner's data are the
test: any change to them from this track is a bug. Not decided here: an HTTP invoke address for functions
(unit 4's ADR), JSONata (unit 3, phase 2), auto-scaling on the mesh (unit 5).

## ADR-107: Anonymous usage statistics: opt-in, off by default, a fixed set of fields to GA4

**Date:** 2026-12-14 · **Status:** accepted (the owner asked for anonymous install and version counts with a
first-run question on 2026-12-14; this supersedes the 2026-12-03 "no usage telemetry" exclusion)

**Context:** the owner wants to know how many installs there are, which versions and systems they run, and which
parts of the app get used. Fusion is local first and its docs promised no trackers, so trust is the cost to manage:
the answer must be the user's, and what leaves must be small, fixed and inspectable.

**Decision:**
- **Off until the user says yes.** The web app asks once, on first run, in a banner under the header (*Send
  anonymous statistics* / *No thanks*); ignoring it leaves it off. A computer that never opens the web app is never
  asked. Settings › Privacy and `fusion usage-stats on|off|status|preview` change the answer.
  `FUSION_NO_USAGE_STATS=1` or `DO_NOT_TRACK=1` forces it off whatever was chosen.
- **What is sent, at most daily** (and on an update): a random 128-bit install id made on yes and thrown away on no;
  `app_version`, `os` (family), `arch`; events `fusion_install`, `fusion_update` (`from_version`), `fusion_active`,
  and `fusion_feature` (`feature`, `uses`), where `feature` is the first word after `/api/` of a non-GET request
  when it's in the fixed `FEATURES` list, else `other`. Nothing else: no paths, names, text, people or settings.
  Tests pin the payload's fields. The exact next send is shown in Settings and by `fusion usage-stats preview`.
- **Where:** Google Analytics 4 through its Measurement Protocol, the same Google account as the website's GTM, so
  no new service to run. The measurement id and API secret are compile-time (`option_env!`) from the release
  workflow's secrets `FUSION_GA_MEASUREMENT_ID` / `FUSION_GA_API_SECRET`, overridable at run time by the same
  variables. A build without them never asks and can't send. The secret is extractable from a binary; the worst a
  holder can do is send fake counts to the project's property, which is accepted (no user data is reachable with it).
- **Quiet when offline:** a background thread looks once an hour; a failed send says nothing and keeps the counts on
  disk. The choice and counts live in `<install home>/usage-stats.json`, shared by every namespace.

**Consequences:** the event and parameter names are what reports and saved explorations carry, and the opt-in
default is a promise in the privacy docs: both are one-way doors. Changing what is sent needs a new ADR and the
docs updated in the same change. No crash reporting or update check is added. Refine later: a CLI first-run question
for headless installs (still default no), and a self-hosted collector if GA4 is ever unwanted.

## ADR-108: The AWS layer for plugins: every operation from AWS's own models, snake_case params, AWS errors as Fusion's classes

**Date:** 2026-12-14 · **Status:** proposed (unit 2 of the serverless track, ADR-106; the owner merges it)

**Context:** ADR-106 grows the SageMaker plugin into one `aws` plugin with some 20 nodes over a dozen services, and
`flow.states` must run `arn:aws:states:::<service>:<action>` Tasks with their `Parameters` as written. Each service
speaks one of AWS's protocols (JSON 1.0/1.1, REST-JSON, REST-XML, Query, EC2 Query), and hand-writing each call
drifts from AWS. The owner pointed at aws-sdk-rust's Smithy models (`aws-models/`). The SDK itself (tokio, hyper)
doesn't build for `wasm32-wasip1` and plugin nodes have no sockets (ADR-037): calls go through the host's
`fusion.http`. The engine only knew transient or permanent from a plugin, so a throttled AWS call retried at once.

**Decision:**

1. **`fusion_compute_kit::aws`** (in `rust/plugins/compute/kit`, beside SigV4) is the one AWS layer for plugin nodes:
   `Aws::from_job(job)` builds a client from the plugin's settings, `Aws::call(model, Operation, params, extra)`
   sends any known operation in its service's protocol and answers JSON; `json`, `rest_json`, `query` and `s3` stay
   for calls outside the table. A small XML reader of its own (no crate) reads Query and S3 answers.
2. **Operations come from AWS's Smithy models, generated, pinned.** `rust/tools/aws_models/`: `ops.txt` lists the
   operations Fusion uses (one line each), `fetch.sh` downloads those models from awslabs/aws-sdk-rust at a pinned
   commit and checks `SHA256SUMS`, `gen.py` (development only, `python3 -I`) writes
   `kit/src/aws/model.rs`: for each operation its method, URI and status, and for every shape it reaches each
   member's snake_case name, wire names and HTTP location. No docs, no validation, no types per shape: the table
   is ~480 shapes for 38 operations, and only the plugins that call `Aws::call` link it. A new operation is one line
   and a regenerate; the build needs neither the models nor Python.
3. **Names.** Params are the snake_case of AWS's member names, as aws-sdk-rust names them (`QueueUrl` → `queue_url`,
   `ETag` → `e_tag`), at every level. AWS's own names are taken too, in any letter case, so a Step Functions
   `Parameters` block works as written. Answers are snake_case. A param the operation doesn't take is refused
   with the list it does take. Blobs inside JSON bodies are base64 (as AWS takes them); a payload (an S3 object, a
   Lambda event) is sent as given, or streamed from the work folder with `extra.body_file`, and saved with
   `extra.save_to` (ADR-041's host keys).
4. **Settings the `aws` plugin's nodes read** (one-way doors, kept in `plugins.json`): `access_key_id`,
   `secret_access_key` and `session_token` (secrets), `region`, `endpoint` (every service to one address: LocalStack,
   moto), `<service>_endpoint` (one service elsewhere, keyed by the model name or endpoint prefix: `s3_endpoint`,
   `sqs_endpoint`, `sagemaker_endpoint`), `assume_role_arn`, `external_id`, `role_session_name` (STS AssumeRole
   before every job; its keys last an hour).
5. **Errors.** AWS's error code is read from any protocol (JSON `__type`, `x-amzn-errortype`, S3 and Query XML, EC2's
   `<Errors>`, or the status alone) and classed: throttling codes and HTTP 429 → rate limited (AWS's `Retry-After`,
   else 10 s); 5xx and AWS's internal errors, or no answer → transient; the rest → permanent, with a hint in words
   (which key to check, "the bucket is in another region", "check its IAM policy"). `Fault::reply()` is the node's
   reply.
6. **The plugin contract gains rate limiting:** an error reply with `"retry": true` and `"retry_after_s": N` is
   `rate_limited` with that wait (`rust/flow/src/contract.rs`); without `retry_after_s` it stays transient. Old
   plugins are unchanged.
7. **Tests use emulators, never an account:** unit tests with the kit's stand-in network, and
   `rust/tools/aws_emulator_e2e.sh` runs `kit/tests/emulator.rs` against moto 5.2.7 on this computer (STS, S3, SQS,
   SNS, EventBridge, Step Functions, DynamoDB, EC2, Lambda and Batch errors).

**Consequences:** later units of the track build nodes as a param check plus one `Aws::call`; `flow.states` can hand
`Parameters` straight through. The setting names above and the snake_case rule are fixed once flows are saved.
Not done here: XML request bodies (S3 DeleteObjects, PutBucket*), event streams, presigned URLs (stage 2's
`s3_presign` signs locally), the SageMaker training node's move onto the layer (it keeps its own calls until the
rented-machines thread's changes to that plugin land).

## ADR-109: Rented machines: pools that start when work waits, join as nodes, and stop when idle

**Date:** 2026-12-14 · **Status:** proposed (serverless track unit SL5, ADR-106 §8; the names below are ADR-106's)

**Context:** ADR-106 made "EC2/Fargate GPU machines as mesh nodes" unit 5 of the serverless track and fixed its
names (`pool:<id>`, `<home>/pools.json`, `compute/machine`, `plugin.aws.machine`). The website's "auto-scaling,
coming soon" line is this. Two facts shaped it: EC2's GPU types (g5, g6) have no KVM (nested virtualization is
C8i/M8i/R8i and a few more; .metal types have KVM), and Fargate has neither GPUs nor KVM, so a microVM on a rented
machine needs a nested-virtualization or .metal type, and GPU work there needs Fusion's own native steps on that node
(a later unit). Rented machines also must never get the owner's data beyond what a sandbox is handed.

**Decision:**
1. **One crate, `rust/scale` (fusion-scale),** holds pools, the provider contract, the keeper and the start-up
   script; `rust/nodes/src/rented.rs` is the nodes side; `fusion-sandbox` gets `Place::Pool` and a `Pools` trait.
   No new service, queue or database: the keeper is a task in the running Fusion, its state two JSON files.
2. **Off until a pool is made.** With no `<home>/pools.json` (and no machine left in `<home>/pools-state.json`)
   nothing starts and nothing is rented. No built-in flow uses `pool:<id>`.
3. **Demand is sandboxes waiting.** A sandbox for `pool:<id>` takes room on a joined machine (`slots` each); when
   none has room it waits, and the keeper starts machines up to `max` (`min` are kept running). A machine with no
   runs for `idle_minutes` stops (never under `min`); every machine stops after `max_hours`, busy or not, and turns
   itself off after that long even if Fusion is gone (`shutdown -h` in its script; the plugin sets terminate on
   shutdown). One that hasn't joined within `boot_minutes` is stopped. After a restart Fusion keeps the machines it
   knows and stops any other machine tagged with one of its pools.
4. **Budget first.** Before a start, the price (`quote`) × `max_hours` must fit the AI budgets (ADR-065, source
   `machines`, the pool as node); what a machine cost is written to the ledger when it's gone.
5. **The provider contract** (`compute/machine`, node id `machine` in every provider plugin, as `train` is):
   `params.action` `quote`, `check`, `launch {pool, name, machine_type, user_data, ports, max_hours}` → `{id}`,
   `list {pool}` → `{machines: [{id, name, state, address}]}`, `terminate {id}`.
6. **Joining:** Fusion makes the machine's nodes-link key before it starts and trusts it as a peer with
   `options.rented: {pool}`; the start-up script downloads the Fusion build (https, SHA-256 checked before it runs),
   writes the key, runs `fusion node init --trust-pubkey <this machine's>` and `fusion serve`. Fusion dials it at its
   public address (Noise, both keys pinned), it joins the mesh by itself (ADR-102), and sandboxes reach it over the
   mesh only (ADR-100). It's "ready" when it's on the mesh and says it runs sandboxes.
7. **No catalogue on rented machines.** A sync with a rented peer is the hello and the mesh only; its requests other
   than `hello`, `mesh.*` and `sandbox.*` are refused. When it stops, its key is forgotten and its mesh certificate
   revoked.
8. **Saved names** (one-way doors, ADR-106's): `pool:<id>`; `pools.json` `{pools: [{id, name, plugin, node,
   machine_type, min, max, slots, idle_minutes, max_hours, boot_minutes, binary_url, binary_sha256, enabled}]}`;
   the peer option `rented`; the machine name `fusion-<pool>-<n>` and the provider tag `fusion:pool`.

**Consequences:** the API is `GET/PUT /api/sandboxes/pools`, `POST /api/sandboxes/pools/{id}/stop|check`; the page is
Settings › Sandboxes › Rented machines. The key in the start-up data is readable to whoever can read instance user
data in the owner's account; it is made for one machine and revoked when it stops. While Fusion's releases are
private, a pool needs a build address the machine can download (an S3 link). Not built here: the EC2 node
(`plugin.aws.machine`, next, on ADR-108's AWS layer), GPU work as native steps on a rented node, Fargate (no KVM, no
GPU), spot capacity. Tested with a pretend provider (`fusion_scale::Fake`), never a real account.

**Amended 2026-12-14 (the owner: no AWS GPUs; GPUs from spot and neoclouds, only on need, with the owner's grant and
inside budgets).**
- **Grant (one-way door: pool fields `grant` = `ask` | `standing`, `grant_until`; `spot`; state `asks`,
  `interrupted`).** A pool starts a machine only with the owner's grant. `ask` (the default) makes an approval
  request per start (`fusion_steps::approve::request`: item 0, no flow waits on it; the Approvals page, a
  notification, Telegram's buttons) and starts once it is approved; a rejection fails the waiting runs, which wait for
  an answer up to a day. `standing` needs none until `grant_until` (0: open-ended). The keeper takes the hook as
  `fusion_scale::Grants {ask, answer}` so the cost layer (ADR-112) can replace it without touching the keeper.
- **Spot.** `spot` is passed to the plugin on every call; a provider lists a machine it took back as `interrupted`.
  The keeper writes its cost, counts it, and marks its node lost; `fusion_sandbox::Pools::lost(node)` (it looks at the
  provider first) lets `PoolExec` try a run whose machine was taken back again on another, up to
  `POOL_TRIES` = 3 in all. A run that failed for another reason is never retried.
- **EC2 node built:** `plugin.aws.machine` in the aws plugin (one wasm answers every node): RunInstances with
  `CpuOptions.NestedVirtualization=enabled`, shutdown behaviour terminate, tags `fusion:pool` and `Name`, IMDSv2,
  spot as one-time with terminate on interruption and the owner's price as `MaxPrice`; the price is the owner's
  setting (`machine_usd_per_hour`), never a guess. List maps `Server.SpotInstance*` state reasons to `interrupted`.
- **On the cost layer (ADR-112, same day).** The app's hooks now use it: `Grants.ask` is `Spend::ask` for a
  `Kind::Machine` use (`machine:<plugin>:<type>`, scope source `machines`, the pool as node), so a pool that asks
  waits on a grant in Settings › Costs (not the Approvals page); a yes gives a `Go` kept for the next start.
  `fusion_scale::Spend.meter` (`Meters {start, tick, stop}`) starts a meter per machine (`Machine.meter`, kept in
  `pools-state.json`, additive), ticks it every round and stops the machine when the meter says so (grant cap or a
  budget), and stops the meter when the machine is gone; `record` stays for providers run with no meters. The
  budget check before a start stays `would_cross` (a standing grant skips the grant, not the budgets).
- **GPUs: training, not pools.** AWS GPU types stay out (the owner). GPU work is training through the compute
  plugins, which the owner starts (pressing Train is the grant): RunPod gains spot (`spot`, `bid_usd_per_hour`), an
  interruptible pod through RunPod's GraphQL `podRentInterruptable` (the REST API v2 has no spot; GraphQL is retired
  early 2027, so this moves when v2 gains it), on the run's network volume; a pod that ends without a result is
  replaced on the same volume up to 6 times, and the trainer (`train.py`) keeps its state in `FUSION_CHECKPOINT_DIR`
  after each epoch and resumes from it. Lambda has no spot. Fusion's own GPU steps on rented machines need a way to
  send a step to a node that has no catalogue: built 2026-12-26 for `asr.whisper` (ADR-134).
- **Amended 2026-12-15: your own machines first.** A run asking for `pool:<id>` first goes to one of the owner's own
  nodes that can run sandboxes (the nodes' `Remote::machines`, rented ones left out) and has room; a machine is
  rented only when none has. Two new keys in `pools.json`, both with defaults so older files read unchanged:
  `own_first` (default `true`) and `own_slots` (runs of the pools one own machine takes at once, default 1). Room on
  own machines is counted in memory only. The pool's log says where each run went.

## ADR-110: The built-in `ask-agent` flow, and Fusion signing in to its own Label Studio for the owner

**Date:** 2026-12-14. **Status:** accepted (owner's ask: cut setup steps, thread "Cut Label Studio, datasets and agent setup steps").

**Context.** The Fable recount counted 21-26 steps to try the AI agent node and 27-33 to label a dataset in Label Studio. Building a workflow around the agent, typing a Label Studio login and picking a template were most of them.

**Decision.**
- A built-in flow with id `ask-agent` ("Ask an AI agent"): one `agent.run` with a sample objective, manual trigger only, tools at the node's default. The id joins `fusion_steps::builtin::RESERVED`, so a flow of the owner's can no longer be saved under it. Its id is carried by saved runs, so it is kept from now on.
- `POST /api/refine/labelstudio/open` signs in to Fusion's own Label Studio (the VM's login Fusion made) through its Django login form and answers with `Set-Cookie: sessionid=…; Path=/; HttpOnly; SameSite=Lax`. Cookies don't tell ports apart, so the browser sends it to Label Studio on its own port of the same host. Only when Fusion was opened on `127.0.0.1` or `localhost` (the project's address is given on the same host name), never for a Label Studio at the owner's own address, and never from another computer. On any failure the project opens as before and the login is shown.

**Consequences.** Any other app on 127.0.0.1 that reads a cookie named `sessionid` sees Label Studio's session (it is the owner's own machine; the session only opens Fusion's own Label Studio, whose login Fusion already shows). Checked against a stand-in that answers as Django does, not yet against Label Studio 1.23.2 itself.

## ADR-111: The aws plugin's first service nodes: S3 and Lambda, and item files sent from /input

**Date:** 2026-12-14 · **Status:** proposed (unit 2 of the serverless track, ADR-106, stage 2; the owner merges it)

**Context:** ADR-106 fixed the `aws` plugin's node names (`plugin.aws.<service>_<action>`) and ADR-108 built the layer
they call. A node that uploads the item it runs on had to copy the item's file into its work folder first, because
the host's `fusion.http` only sent `body_file` from `/work`; a 4 GB video would be copied before every upload.

**Decision:**

1. **Six nodes, one module.** `plugin.aws.s3_get` (role source, group `aws/s3`: the object comes in as a new item, a
   child of the run's item, with `facts.s3`), `s3_put` (output), `s3_list` (query), `s3_delete` (output),
   `s3_presign` (query; signed here, nothing sent) and `lambda_invoke` (output, group `aws/serverless`). The one
   `train.wasm` answers every node by the job's kind; `plugin.aws.train` is unchanged.
2. **Params** are the snake_case of AWS's request fields (ADR-108): `bucket`, `key`, `version_id`, `content_type`,
   `storage_class`, `server_side_encryption`, `ssekms_key_id`, `metadata`, `tagging`, `prefix`, `delimiter`,
   `start_after`, `max_keys`, `function_name`, `qualifier`, `invocation_type`, `log_type`, `payload`,
   `client_context`. Fusion's own are few and plain: `kind` (s3_get), `method` and `expires_in` (s3_presign). An
   input port of the same name (`key`, `prefix`, `text`, `json`, `payload`) wins over the param. `s3_put`'s key may
   use `{name} {stem} {ext} {id} {kind} {digest} {date}`.
3. **Outputs:** s3_get `object`; s3_put `object` (bucket, key, e_tag, version_id, url); s3_list `objects`, `keys`,
   `prefixes`, `more`; s3_delete `deleted`; s3_presign `url`, `expires`; lambda_invoke `result`, `status`, `log`,
   `version`. A Lambda function error is the node's error ("the function X failed: type: message", the log tail in
   the hint); one that timed out is transient.
4. **Network:** `*.amazonaws.com`, `*.amazonaws.com.cn`, and `localhost`/`127.0.0.1` for an emulator set as the
   `endpoint` (plain http stays allowed to those two only). New settings: `endpoint`, `assume_role_arn`,
   `external_id` (ADR-108 4). The plugin is now named "AWS", version 0.3.0.
5. **Host change (all plugins):** `fusion.http`'s `body_file` may name `/input/<name>`, the item's own file, read in
   place from the input folder (only plain path parts; no `..`). `/work` is unchanged. A plugin without an input
   folder gets the same refusal as before.
6. **S3 links** are SigV4 in the query string (`Aws::presign`, kit), 1 s to 7 days, path-style on an `endpoint`;
   `us-east-1` S3 uses the global `s3.amazonaws.com` host.

**Consequences:** the node names, params and output names above are fixed once flows are saved. Tests: unit tests
with the kit's stand-in network, the moto e2e (now with a presigned GET), and the plugins crate loads every node in
its group. Not done: S3 as a source of new items (needs runs without an item, the `flow.states` unit's ADR), SQS,
SNS, EventBridge, Step Functions, Batch/ECS, EC2, SageMaker processing and DynamoDB nodes.

**Amended 2026-12-14 (stage 3): queues, topics and buses.** Five more nodes in group `aws/messaging`, same rules
(names fixed once flows are saved): `plugin.aws.sqs_send` (output; params `queue_url` or `queue_name`,
`queue_owner_aws_account_id`, `message_body`, `message_attributes`, `delay_seconds`, `message_group_id`,
`message_deduplication_id`; output `message`), `sqs_receive` (query; the queue, `max_number_of_messages` 1-10,
`wait_time_seconds` 0-20, `visibility_timeout`, Fusion's own `delete`; outputs `messages`, `bodies`,
`receipt_handles`, `count`, `queue_url`), `sqs_delete` (output; the queue, `receipt_handle`; output `deleted`),
`sns_publish` (output; `topic_arn`, `target_arn` or `phone_number`, `message`, `subject`, `message_structure`,
`message_attributes`, the FIFO ids; output `message`) and `events_put` (output; one entry: `source` default
`fusion`, `detail_type` default `Fusion item`, `detail`, `event_bus_name`, `resources`; output `event`). The wired
`body` input is the message or detail; with nothing set the item's own details (`{"resource": ...}`) are sent.
Plain message attributes (`{"k": "v"}`, `{"k": 3}`) become SQS/SNS String/Number attributes; AWS's own form passes
as it is. EventBridge's failed entry is the node's error (throttling and internal failures retried). The plugin is
version 0.4.0. An SQS queue as a trigger waits on runs without an item, like S3 as a source.

**Amended 2026-12-14 (stage 4): Step Functions, DynamoDB, Batch and ECS.** Seven more nodes (plugin 0.5.0):
`plugin.aws.sfn_start` (output, group `aws/serverless`; `state_machine_arn`, `input`, `name` with the `{id}`-style
fields, `trace_header`, Fusion's `wait`; outputs `execution_arn`, `status`, `output`, `start_date`, `stop_date`,
`error`, `cause`) and `sfn_describe` (query; `execution_arn`; same outputs); `dynamodb_get` (query, group
`aws/dynamodb`; `table_name`, `key`, `consistent_read`, `projection_expression`, `expression_attribute_names`;
outputs `item`, `found`), `dynamodb_put` (output; `table_name`, `item`, `condition_expression`, the expression
names and values; output `written`) and `dynamodb_query` (query; `table_name`, `key_condition_expression`,
`index_name`, `filter_expression`, `projection_expression`, the expression names and values,
`scan_index_forward`, `consistent_read`, `limit` up to 1000; outputs `items`, `count`, `more`); `batch_submit`
(output, group `aws/containers`; `job_queue`, `job_definition`, `job_name` default `fusion-{id}`, `parameters`,
`container_overrides`, `array_properties`, `retry_strategy`, `timeout`, `tags`, `wait`) and `ecs_run_task` (output;
`cluster`, `task_definition`, `launch_type` default `FARGATE`, `capacity_provider_strategy`, `count` 1-10,
`network_configuration`, `overrides`, `platform_version`, `started_by`, `tags`, `wait`). DynamoDB items, keys and
expression values are plain JSON both ways (DynamoDB's typed form is taken as it is); big numbers stay text.
`wait` uses the plugin contract's `pending` with a checkpoint (`execution_arn`, `job_id`, `task_arns`), polled every
15 s (Step Functions) or 30 s (Batch, ECS). A failed execution or job, or a container exiting non-zero, is the node's
error; ECS with no room (`RESOURCE:*`) is transient. Cancelling a run does not stop the work on AWS (no stop hook
for plugins yet). Batch/ECS running time isn't metered into spend yet (ADR-112's meters are host-side).

**Amended 2026-12-14 (stage 5): SageMaker processing and batch transform.** `plugin.aws.sagemaker_process`
(output, group `aws/sagemaker`; `image_uri`, `role_arn` (else the plugin's `role_arn` setting),
`processing_job_name`, `container_entrypoint`, `container_arguments`, `environment`, `inputs` and `outputs` as
`[{"name", "s3_uri", "local_path"}]` (AWS's own form kept), `instance_type` default `ml.m5.xlarge`,
`instance_count`, `volume_size_in_gb` 30, `max_runtime_in_seconds` 3600, `network_config`, `tags`, Fusion's
`unique` and `wait`; outputs `job_name`, `job_arn`, `status`, `outputs`, `started`, `ended`) and
`sagemaker_transform` (output; `model_name`, `s3_uri`, `s3_data_type`, `content_type`, `split_type`,
`compression_type`, `s3_output_path`, `accept`, `assemble_with`, `transform_job_name`, `instance_type` default
`ml.m5.large`, `instance_count`, `max_payload_in_mb`, `max_concurrent_transforms`, `batch_strategy`,
`environment`, `data_processing`, `tags`, `unique`, `wait`; outputs `job_name`, `job_arn`, `status`,
`s3_output_path`, `started`, `ended`). Job names are the template filled, letters/digits/`-` only, with the Unix
time added unless `unique` is false (names are unique per account); polled every 60 s. Plugin 0.6.0. With this the
ADR-106 node list is built except `ec2_run`/`ec2_terminate` (the rented-machines pools, ADR-109) and S3 as a source.

**Amended 2026-12-14 (stage 6): S3 as a source and a queue as a trigger, on runs with no resource (ADR-113).**
`plugin.aws.s3_import` (source, group `aws/s3`; `bucket`, `prefix`, `start_after`, `newer_than_s`, `max_objects`
1-1000, `kind`; outputs `objects`, `count`, `more`) brings every object under a prefix in as resources. `s3_get`
gains an `event` input (S3 event notifications: `Records[].s3`, an SNS envelope's `Message`, an SQS body as text,
EventBridge's `detail`, or lists of them; keys URL-decoded) and the outputs `objects` and `count`; an object deleted
since its event is skipped. Every resource the S3 nodes bring in carries `part` `s3://bucket/key` (`?versionId=` for
a version), so in a run with no resource it is found again and not added twice. `sqs_delete` takes a
`receipt_handles` list. Plugin 0.7.0.

**Amended 2026-12-14 (stage 7): the jobs that bill by the hour follow ADR-112's meter contract.** `batch_submit`,
`ecs_run_task`, `sagemaker_process` and `sagemaker_transform` first reply `pending` with a quote,
`meter {key, service, usd_per_hour, hours, what, running: false}` (services `aws:batch:<queue>`,
`aws:ecs:<cluster>`, `aws:sagemaker:<instance type>`; keys `batch`, `ecs`, `processing`, `transform`), and start
only when called again with that checkpoint (`quoted: true`, plus the SageMaker job's name so the job started is the
one quoted, or the ECS price found). While waited for, every poll carries the meter with `running: true`; the host
meters it (`meter_start`/`meter_tick`/`meter_stop` in plugin_cost). A checkpoint with `fusion_stop` makes the node
stop the job (`TerminateJob`, `StopTask` for each task, `StopProcessingJob`, `StopTransformJob`) and fail with the
why. A job not waited for is booked at its quote as the reply's `cost`, since Fusion can't see it end. Prices: the
node's `usd_per_hour` (the whole job's), else SageMaker list prices for CPU instances (us-east-1) and the train
node's GPU table times the instance count, else Fargate's per vCPU and GB hour for the overrides' or the task
definition's CPU and memory (`ecs DescribeTaskDefinition` added to the generated operations) times the count, else
0 (Batch, ECS on EC2: the compute isn't known). `hours`: the node's, else the Batch timeout or SageMaker's
`max_runtime_in_seconds`, else 1. Plugin 0.9.0. Not changed: the train node (it has its own price confirm), and
cancelling a run still doesn't stop the job on AWS (only the cost layer's stop does).

**Amended 2026-12-15: callbacks (`.waitForTaskToken`).** A Task whose `Resource` ends in `.waitForTaskToken` runs
its work, then waits for its `$$.Task.Token` to come back. The suffix is accepted on `arn:aws:states:::<service>:<action>`
(as on AWS) and on `fusion:step:<kind>` and `fusion:flow:<id>` (no new `fusion:` form: the same resources with AWS's
integration-pattern suffix); a Lambda function ARN with it is refused. Answers come by `POST /api/states/task-success`
`{taskToken, output}`, `/task-failure` `{taskToken, error, cause}`, `/task-heartbeat` `{taskToken}`, and by
`POST /api/states` in Step Functions' JSON 1.0 protocol (`X-Amz-Target: AWSStepFunctions.SendTask*`), so an AWS SDK
with `AWS_ENDPOINT_URL_SFN` pointed at Fusion works unchanged. These four take no sign-in (the guard lets them
through like a webhook): the token (UUID v4, 122 random bits) is the check, as on AWS. `GET /api/states/tasks` (signed
in) lists waiting Tasks. `HeartbeatSeconds`/`HeartbeatSecondsPath` are enforced from the end of the work
(`States.HeartbeatTimeout`); `TimeoutSeconds` covers work and wait. Tokens are kept in memory only: after a restart
the Task runs again with a new token (Standard workflows' at-least-once Task, as already documented). Names that
saved definitions and outside programs carry (the routes, the error names `TaskDoesNotExist`, `InvalidToken`,
`InvalidOutput`) are one-way doors, taken from AWS's API; the owner asked for the remaining gaps to be built without
asking (2026-12-15).

**Amended 2026-12-15: JSONata.** `QueryLanguage: "JSONata"` (machine or state; a state can't go back to JSONPath
in a JSONata machine) is run as Step Functions documents it: `Arguments`/`Output`/`Assign`, `{% %}` strings anywhere
in a field, `$states.input|result|errorOutput|context`, no `…Path` fields, Choice `Condition`, Map `Items`, Catch
`Output`, Step Functions' `$partition`, `$range`, `$hash`, `$random(seed)`, `$uuid`, `$parse`, no `$eval`; failures,
undefined results and expressions over 1 s are `States.QueryEvaluationError`. Engine: the crate `jlens-core` pinned
`=0.39.0` (MIT, pure Rust, serde_json in and out; 1,969 of 2,006 jsonata-js suite cases in our harness against
1,968 for `jsonata-core` 2.3.3, which carries more dependencies and `Rc` values). Integrate, don't reinvent. Branches
and Map processors take the machine's language. Only Distributed Map is left of ASL.

**Amended 2026-12-15: Distributed Map.** `ProcessorConfig.Mode: "DISTRIBUTED"` runs on the machine like an inline Map,
up to 1,000 children at once (AWS: 10,000) and 100,000 items per reader unless `MaxItems` says fewer; `ExecutionType`
is kept, EXPRESS runs as STANDARD. `ItemReader` goes through `Host::task` like a Task: `s3:getObject` read as CSV (AWS's
rules: text fields, quotes, `\` escapes, short rows padded, long rows cut), JSON (`ItemsPointer`) or JSONL;
`s3:listObjectsV2` every page, items named as AWS names them (`Etag`, `Key`, `LastModified`, `Size`, `StorageClass`,
from AWS's answer or the aws plugin's snake_case one), `LOAD_AND_FLATTEN`; any other Task resource giving a list or a
file's text. `ItemBatcher`, `ToleratedFailureCount/Percentage` (none set: one failure fails the Map, as AWS; over the
limit is `States.ExceedToleratedFailureThreshold` and stops the rest), `ResultWriter` (`WriterConfig` alone returns
the transformed results; with `s3:putObject` it writes `SUCCEEDED_0`, `FAILED_0` and `manifest.json` under
`<Prefix>/<run id>/` and returns `MapRunArn` + `ResultWriterDetails`), `Label`. A failed child's result is its NONE
entry (`Status`, `Error`, `Cause`), as AWS returns it. The children's place is saved at most once a second (a crash
reruns a few finished items: at least once, as AWS's EXPRESS children). Not built: `PARQUET` and `MANIFEST` readers
(refused by name). The names are AWS's, so no new one-way door.

## ADR-112: Costs as one layer: estimate, budgets, the owner's OK, the real cost, for every external use

**Date:** 2026-12-14 · **Status:** accepted (the owner asked to make cost "a first-class citizen" for every external
usage, the way their Lense app does it, on 2026-12-14). Extends ADR-065.

**Context:** ADR-065 priced and budgeted model calls only. External usage is growing at once: the AWS plugin
(ADR-108), rented machines and GPU clouds (ADR-109), remote fine-tuning (ADR-041), Bedrock. Each was about to grow its
own budget check (`would_cross` hooks in three places) and none asked the owner before starting something that
bills by the hour. Lense does it in one place: an activity ledger with prices per unit (tokens, time, minutes,
characters), budgets per resource with `on_over: ask`, estimates before a run, held runs the owner decides, and a
meter in the top bar.

**Decision:**
- **One layer, in `fusion_spend` (`rust/spend/src/cost.rs`).** A use is `Use { kind, service, what, quantity,
  unit, usd_per_unit?, usd? }`. Kinds: `model`, `http`, `aws`, `machine`, `training`, `plugin`, `storage`. Services
  are named `<provider>:<service>:<what>`: `aws:s3:PutObject`, `machine:runpod:A40`, `training:lambda`,
  `http:<host>`. Every caller does the same four steps: `estimate_cost`, `ask` (returns `Go` with a ticket held
  against the budgets, or `Hold::Over` / `Hold::Grant`), `record_cost` (the bill when known), and for things that
  bill by time `meter_start` / `meter_tick` / `meter_stop`, where a tick writes the hours since the last and says
  stop at the grant's cap or a budget.
- **Prices:** the caller's own (a quote or a bill) first; else `services` in `<home>/prices.json` (per `request`,
  `hour`, `gb`, `minute`, `character`, `*` patterns, longest match); else `SERVICE_DEFAULTS` (common AWS prices,
  dated 2026-12-14, estimates); else nothing counted.
- **Budgets:** ADR-065's month, workflow month, run and item hold every kind; `kinds` in `budgets.json` adds a
  month cap per kind.
- **Grants (the owner's OK):** `grants` in `budgets.json`: `always` (default `machine`, `training`), `above_usd`
  (default 1.0, one use costing more asks), `hours` (a yes lasts 24 h). A grant is a row in `spend.db` (`waiting`,
  `yes`, `no`, cap, spent); asking again reuses the waiting one; a yes covers the same kind, service and workflow up
  to its cap until it runs out. Model calls never ask (ADR-065's guard is enough). A yes given where the price was
  shown (`fusion_spend::cost::confirm`: the command line's `--yes` or "Start it?", a price box's `confirmed: true`)
  is the grant, used once within ten minutes. Flow steps wait on capability `grant` (or `budget`) through
  `fusion_steps::budget::held`, and answering wakes them.
- **Plugins' calls out:** every `fusion.http` call is named (`fusion_plugins::net::service_of`, from the host and
  AWS's `X-Amz-Target`/path/query) and passed to a `Meter` the app installs: priced calls are asked for and
  written; free ones pass unrecorded. A refusal answers the module `{"status": 0, "refused": true, "cost": true}`.
- **Billed model calls:** when an answer's `usage.cost` is present (OpenRouter), both LLM clients write that bill
  (`record_billed`, not estimated) instead of the table's price.
- **Ledger schema 2 (forward only):** `calls` gains `kind`, `service`, `what`, `quantity`, `unit`, `grant_id`
  (added when missing; old rows are `model`); new tables `grants` and `meters`.
- **Shown:** `GET /api/spend` adds `kinds`, `services`, `waiting`, `meters`, `grant_rules`; routes `GET
  /api/spend/grants`, `POST /api/spend/grants/{id}`, `POST /api/spend/cost`, `GET /api/spend/meters`; Settings ›
  Costs and a header button while anything waits.

**Consequences:** the kind names, the service naming, the `grants`/`kinds` keys in `budgets.json` and the ledger's
new columns are one-way doors (saved files and plugins' expectations carry them): the owner to confirm. Rented
machines (ADR-109) and the fine-tune price box move from their own `would_cross` hooks onto `ask`/`meter_*` in
their PRs. Not yet: prices fetched from providers' pricing APIs, a live spot price, S3 transfer-out by bytes (the
`gb` unit is there; the call site doesn't count bytes yet), a plugin reply's own `cost` on any node (compute
plugins' `facts.usd` already counts), the assistant deciding a grant (Lense's `on_over: assistant`).

- **Plugin jobs billed by the hour (amended same day):** a plugin step's reply may carry `meter` (`{key, service, usd_per_hour, hours, what, running}`). fusion-flow hands it to the app's cost hook: `running: false` is a quote, asked for before the job starts (the item waits on `grant`/`budget`); `running: true` is metered; at the OK's cap or a budget the engine puts `fusion_stop` into the next checkpoint and the plugin stops its job. The final reply's `cost` adds only what the bill came to beyond the meter. The field names are part of the plugin reply contract.

## ADR-113: Runs with no resource: scope `none`, one item for resource 0, what it finds kept at the top

**2026-12-14. Status: accepted (serverless track, ADR-106; needed by S3 as a source and the SQS trigger, and by
`flow.states` executions started from outside).**

Every run so far was over resources from the catalogue: an item per resource per node. A Step Functions execution, a
queue message or a bucket listing isn't about any resource the catalogue has, so it had nothing to run on.

**Decision.**

- A run's scope may be `{"by": "none"}` (`fusion_flow::Scope::None`; the saved form of a run's scope gains this
  value). The run has one resource, id 0 (`fusion_flow::NO_RESOURCE`), which no catalogue row has. The engine sees it
  as the view `{"id": 0, "kind": "none"}` (the runner wraps the app's `Resources` so every app gets this without a
  change). A flow whose `takes` asks for a kind takes nothing from such a run.
- What the run works on comes in its input (`RunOptions.input`, read by `flow.input` nodes): `POST
  /api/flows/{id}/runs` with `"scope": {"by": "none"}, "input": ...`, or a hook with scope `none`, whose payload
  (less `scope`) becomes the input's `value`.
- Commits for resource 0: derivatives, facts, text and metadata about the resource are dropped (there's nothing to
  put them on), and nothing is memoized (no content to key on). Resources the steps find (`children` in
  `StepOutputs`, `resources` in a plugin's reply) become resources of their own: no parent, origin `imported`, found
  again by their `part` (the step's name for them, such as `s3://bucket/key`) so a second run doesn't add them twice.
  Their file, when given, is their content. Made things (`made`) are kept as before.

**Why one item for a pretend resource, not runs without items.** Items are how the engine schedules, retries,
checkpoints, leases and shows work; a run without them would need a second path through all of that. Id 0 keeps
one path; the only places that know about it are the wrapper in the runner and the commit in the catalogue.

**Not changed.** Every saved flow, scope and hook keeps working as before; the personal app's built-in flows never
start such a run. The run's page shows the item under resource 0 (no resource page to open).

**Amended 2026-12-14 (the owner OK'd it on a card): schedules with no resource.** A schedule trigger may end in
` none`: `schedule:every 5m none` starts a run with scope `none` each time, instead of over everything the flow
takes (`fusion_flow::schedule_without_resource`). Saved flows without it are unchanged. It is how an S3 import or a
queue poll (ADR-111, stage 6) runs on its own.

## ADR-114: Local functions: Lambda handlers in AWS's own runtime images, one warm sandbox per function, Lambda's errors kept

**Date:** 2026-12-14 · **Status:** proposed (unit 4 of the serverless track, ADR-106; names below are fixed when the
owner merges it)

**Context:** ADR-106 fixed `function.invoke`, `fusion:function:<name>`, `<home>/functions/<name>/function.json` +
`code/` and the AWS runtime ids, and left this unit the rest: how a handler actually runs, what `function.json` holds
beyond the ADR's fields, the error names a flow sees, the sandbox's lifetime, and the API.

**Decision:**

1. **AWS's own images, AWS's own emulator.** A function runs in a fusion-sandbox `Plan` (ADR-100, so `run_on` works:
   here or a node) from `public.ecr.aws/lambda/<runtime>` pinned by its multi-platform index digest
   (`rust/functions/src/runtimes.rs`; a new image is a digest change there). The sandbox runs
   `/usr/local/bin/aws-lambda-rie --runtime-interface-emulator-address 0.0.0.0:8080 <bootstrap>` with `_HANDLER`
   set: `<bootstrap>` is the image's `/var/runtime/bootstrap`, or the function's own `/var/task/bootstrap` for
   `provided.al2023`, exactly what the images' `/lambda-entrypoint.sh` does. The code folder is mounted read-only at
   `/var/task`; port 8080 is published at `127.0.0.1:<free port>`; Fusion POSTs the event to the emulator's
   `/2015-03-31/functions/function/invocations`. Nothing of AWS's is rebuilt or vendored.
2. **`function.json`** holds ADR-106's fields plus `description` and `idle_s` (seconds a warm sandbox waits; 0 means
   300). `net` is `"none"` or a JSON list of HTTPS hosts (`["api.example.com"]`): none still lets the sandbox answer
   its port (fusion-sandbox `Net::Ingress`), a list is `Net::Https`. Limits as Lambda's: memory 128-10240 MB (the VM
   gets at least 256; 2 CPUs from 1769 MB), timeout 1-900 s. Lambda's reserved variable names are refused in `env`.
   Each function's printed output goes to `<home>/functions/<name>/logs/invocations.log` (this machine only).
3. **One warm sandbox per function** (`fusion-fn-<name>`, labels `fusion.by=function`, `fusion.function=<name>`).
   Started by the first invocation, kept while used, stopped after `idle_s` idle, replaced when `function.json` or a
   code file changes (a digest of both) and after a timeout or a sandbox failure. One invocation at a time per
   sandbox, as one Lambda execution environment; no concurrency setting yet. The sandboxes live on the functions'
   own small runtime so they outlast the run or request that started them.
4. **Errors are Lambda's.** A handler's error comes back as `{errorType, errorMessage, stackTrace}` and becomes a
   permanent step error with kind = `errorType` (flow.states' Retry/Catch match it). The emulator's own outcomes keep
   their names: `Runtime.ExitError` (crash), `Sandbox.Timedout` (over the time limit). Fusion adds
   `Lambda.ServiceException` (the sandbox couldn't run it: no sandbox, the image or VM failed; transient, so the
   engine tries again) and `Lambda.ResourceNotFoundException` (no such function).
5. **API and CLI.** `GET /api/functions`, `GET|PUT|DELETE /api/functions/{name}` (PUT takes the settings and
   `files: {path: text|null}`), `PUT /api/functions/{name}/code` (a .zip body; paths outside the folder refused),
   `POST /api/functions/{name}/invoke` (the event; `{ok, result|error, logs, duration_ms, cold}`), `POST
   /api/functions/{name}/stop`. CLI `fusion functions ls|add|show|invoke|stop|rm`. Page Workflows › Functions.

**Not decided here:** a Lambda-compatible invoke address for outside callers (`POST /2015-03-31/functions/{name}/
invocations` with its own tokens, so AWS SDKs and `aws lambda invoke --endpoint-url` work); layers;
container-image functions; asynchronous invocation (`Event`). Each comes with its own ADR or amendment.

**Amended 2026-12-26: several sandboxes per function.** `function.json` gains `concurrency` (1 to 20, default 1, left
out when 1, so existing folders keep their version digest). An invocation takes a free sandbox (the one used last), else
starts another while the function has fewer than `concurrency`, else waits its turn, first come first served. The first
sandbox keeps the name `fusion-fn-<name>` and `logs/invocations.log`; the others are `fusion-fn-<name>.2`, `.3`… and
`logs/invocations-2.log`…. All sandboxes of one version share its `opt/`; a new version stops the old ones. `GET
/api/functions` gains `sandboxes` (how many are warm); CLI `--concurrency`. One invocation at a time per sandbox stays.

**Consequences:** the names in 2-5 (fields, error names, routes, VM name) are one-way doors once flows and scripts
use them. Tested end to end against AWS's emulator built from its source (`FUSION_TEST_RIE`), with a shell custom
runtime; the real images in a real microVM need a machine with KVM or the Mac.

## ADR-115: Screen capture on Macs through ScreenCaptureKit: private windows cut out, the computer's own sound (unit SC)
Status: accepted (2026-12-14; the owner approved adopting screencapturekit-rs for Mac capture after the Rust crates
evaluation the same day: "leave private windows out instead of pausing, and record system audio").
Context: ADR-045 records the Mac screen with ffmpeg's avfoundation grabber. avfoundation can't record the computer's own
sound (the other side of a call), and it can't leave a window out, so an excluded app in front stops the whole file.
Apple's ScreenCaptureKit does both: a content filter cuts chosen windows out of a display's picture, and a stream can
carry system audio and (macOS 15) the microphone; SCRecordingOutput (macOS 15) writes an MP4 with the system's encoder.
screencapturekit-rs (MIT or Apache-2.0, pinned `=12.0.2`) wraps it through a small Swift bridge built by its build
script with Xcode's `swift` and linked into the binary; the framework is weak-linked, so the binary still starts on
older macOS.
Decision:
- **On a Mac with macOS 15 or later, capture goes through ScreenCaptureKit** (`rust/server/src/capture/mac.rs`); older
  Macs, a `source` of the owner's own, and the new setting `engine: "ffmpeg"` keep ADR-045's ffmpeg path unchanged.
  Linux and Windows are unchanged. The crate is a macOS-only dependency of fusion-server (always built on Macs, no
  feature flag), with `macos_15_0`.
- **Private windows are cut out, not a pause.** The same `exclude_apps` and `exclude_titles` lists select windows from
  the system's window list (app name any case; a title holding a word); the stream's filter is the display minus
  those windows. The list is read again every 500 ms and the filter updated when it changes, so a private window that
  opens is out of the picture within about half a second. Excluded apps no longer hold recording on this path; pause,
  off and stop still do. `status.left_out` names what's cut out now.
- **Sound:** new setting `system_audio` (off by default) records the computer's own sound (Fusion's own excluded);
  `audio` records the microphone through the same stream. A file with either is handed to the watcher to be
  transcribed, as before.
- **Files** are `screen-<UTC time>.mp4` (H.264, the stream's audio as AAC) beside the `.mkv` files of the ffmpeg path,
  sized in pixels (points times the display's scale), `fps` as the minimum frame interval, cursor shown. The sweep
  deletes `screen-*.mp4` as well as `screen-*.mkv`; catalogued silent files carry `video/mp4`.
- `GET /api/capture` adds `platform.screencapturekit` (this computer records through it now),
  `platform.screencapturekit_here` (it could), `leaves_windows_out` and `system_audio`; Settings › Screen capture
  shows the computer-sound switch, the ffmpeg switch and the new wording only where they apply.
Consequences: the Mac build needs Xcode's command line tools (`swift`), already needed for Tauri and whisper's Metal
build. A private window may show for up to half a second after it opens (the list is polled; ScreenCaptureKit has no
window-opened callback). Names that saved settings carry (`system_audio`, `engine` with `auto`/`ffmpeg`) are one-way
doors. Not tested on a real Mac from the cloud: the Swift bridge and the stream are type-checked for aarch64-apple-darwin
only; the pure parts (which windows, which engine, sound, file names, the sweep) are unit-tested.

## ADR-117: Similarity sets: passages the owner chooses, each judged beside its nearest; the answers as a dataset and an audit trail
Status: accepted (2026-12-14; the owner asked for it: "go to Search, find some messages, build a similarity index …
two similar passages shown left or right … if they're not similar find another … if they are similar save that as a
dataset for fine-tuning"). First slice of the owner's similarity / facts and questions / reranking / Build Q&A ask;
the later slices get ADRs of their own.
Context: search by meaning's fine-tuning (ADR-034) already asks "similar?" about passage pairs (`tune_pairs`,
`tune_labels`) on Same or not? › Passages (ADR-082) and trains an adapter from them, but Fusion picks every pair. The
owner wants to start from passages they choose, see the nearest first, move on to the next nearest when it isn't
similar, keep what they said as a dataset they own, and have every change versioned, audited and traced.
Decision:
- **A similarity set** (`tune_sets`, `tune_set_seeds`, `tune_set_pairs`, fusion_tune schema v6, tables only added) is
  the passages the owner chose: lines in Search (the index passage holding the line; the line's words when it isn't
  indexed), whole recordings or files (3 passages spread over each) or words given, at most 200. Each keeps its text
  and its vector of the base model (search by meaning's embedder without an adapter).
- **The nearest come from the index Fusion already has** (`chunks` of recordings, `text_chunks` of files, one pass for
  all chosen passages, scored through the adapter in use), never the passage itself, lines overlapping it, the same
  text, or a pair already asked. 2 are asked about first; the pairs are ordinary passage pairs (`why = seed`, the
  chosen passage on the left), so training, Label Studio and the old queue see them as any other.
- **Not similar** (or skipped) with none waiting brings the next nearest, up to 12 a passage; **similar** closes the
  passage and deletes its pairs never shown (a pair another set also holds stays); **taken back** opens it again when
  nothing else said similar.
- **Names:** passage refs `m<recording>:<first>-<last>` (ADR-034's), `x<file>:c<text passage>` (the index row of a
  file passage; the pair keeps its text and vector, so a later re-index doesn't change what an answer meant) and
  `w:<12 hex of SHA-256>` (words given); routes `/api/tune/sets…`, `POST /api/tune/dataset`,
  `GET /api/tune/pairs/{id}/history`; `why` value `seed`.
- **The dataset `similar-passages`** (title Similar passages, task pair-classification): every owner answer about two
  passages (sets and Fusion's own picks; topic pairs left out), row kind `text_pair`, input the left passage, output
  `similar` or `not_similar`, and `data.sentence1`, `data.sentence2`, `data.label` (1/0), as sentence-transformers
  reads pairs, plus both refs, their resources and recordings, the pair, the model and the sets. Split by the left
  passage (`store::split_of`, as training splits). Staged as kept rows in the draft per resource (lineage: Origin
  resource and recording, trace step `similar.answer@1`, model `embed`); a row whose answer changed is dropped from the
  draft; frozen versions never change (fusion-datasets' versioning).
- **The audit trail** `tune_label_log`: every answer given or taken back about a passage pair, in order (label, by, via,
  at). `tune_labels` keeps only the answer as it is now.
Consequences: a recording's passage in the dataset makes its resource row if it had none (`for_media`). The nearest
search reads the whole index once per set and once per "not similar" that runs out: fine for tens of thousands of
passages; an ANN index is for later (as for search by meaning). The names above (refs, `text_pair`, `similar-passages`,
`data.sentence1/2/label`, `seed`) are one-way doors, picked by this thread under the owner's standing autonomy.
## ADR-116: Ask's conversations exported, and collections of what the AI read in them
Status: accepted (2026-12-14; the owner asked for exports as JSON in "the standard conversation format with the role
system, role user, tool calls and everything in between", Markdown, HTML or PDF, of one, several or all conversations,
combined or not, and for a collection made of the resources the agent read in them).
Context: Ask keeps each conversation in the catalogue (`chats`, `chat_messages`: the question, the answer, and in the
answer's meta its sources, the last 120 steps cut to 1,500 characters, the run id) and each question's full
conversation with the model in Ask's own store (`checkpoints.state.messages`, already in OpenAI's chat shape). Nothing
could take a conversation out, and what the AI read was only visible step by step.
Decision:
- **JSON is OpenAI's chat messages shape, not a new one.** `messages`: `system` (the first question's instructions,
  only when asked for), then per question `user`, the `assistant` messages with `tool_calls`
  (`{id, type: "function", function: {name, arguments}}`, arguments a JSON string) and a `tool` message per call
  (`tool_call_id`, `content`), then the `assistant` answer. Fusion's own facts go under `metadata` (`source:
  "fusion.ask"`, `conversation_id`, `title`, ISO times, `recording_id`, `collection_id`, `turns[]` with model, status,
  sources, report, attachments). **JSON Lines** is one `{"messages": [...]}` row per conversation with nothing else,
  so it is a dataset as it is. The steps come from the checkpoint (what the model was sent after the question,
  assistant tool calls and their tool results only); a question with no checkpoint falls back to the kept steps with
  ids `call_<question>_<n>`. JSON-mode runs (a model without tool calls) take that fallback too.
- **Markdown, HTML and PDF** show each question, its steps (optional), the answer, its sources and its report (the
  saved report's Markdown, headings moved under the question). HTML is one self-contained page (light and dark, `lang`,
  landmarks, steps in `<details>`); any HTML in an answer is shown as text and `javascript:`/`data:` links are cut. PDF
  uses the transcript exporter's writer (`fusion_reads::pdf`) with a system font when there is one, else Latin-1.
  Times are UTC, 24-hour.
- **Several conversations** go in one file (`combine`) or a zip of one file each; JSON Lines is always one file.
  Names: `ask-<id>-<slug>.<ext>`, `ask-conversations-<n>.<ext>`, `ask-conversations-<n>-<ext>.zip`.
- **What the AI read** is the library files it opened through its tools: `read_recording` and `recording_info`
  (`file_id`), and `read_file` (and read folder sources) when that path is in the library; `cited` adds the recordings
  the answers cite. Search hits alone don't count. **Make a collection** puts them in a new hand-made collection
  (`collect.create`, the same as Ask's Build a collection), named `Read in: <title>` or `Read in <n> conversations`
  unless given; its members are fixed.
- Routes: `GET|POST /api/ask/export` (`chats` ids or `all`, `format` json|jsonl|md|html|pdf, `combine`, `system`,
  `steps`, `inline` for text as JSON), `GET /api/ask/chats`, `GET /api/ask/read`, `POST /api/ask/collection`. CLI:
  `fusion chats ls|export|read|collect` (reads the files directly; the app needn't run). MCP: `list_chats`,
  `export_chat` (json, jsonl, md; read-only like every MCP tool, so no collection tool there).
Consequences: zip and pulldown-cmark (both already in the binary) are now fusion-ask dependencies. The `metadata`
field names, the routes and the CLI words are one-way doors once scripts use them. Usage statistics count these under
the existing `ask` name (no new name). The instructions (system prompt) are off by default in the UI, on by default in the CLI and API (`--no-system`,
`system=0`).

## ADR-118: Facts and questions on every resource: two small local models, each question checked; editable, versioned, audited
Status: accepted (2026-12-14; the owner asked for it: "the capability to find the questions and answers from the text
… deepset RoBERTa … extractive question answer generator, we won't be using LLM … by default questions and facts
extracted … additional tabs like facts and questions … editable … versioned … audit … lineage"). Second slice of the
ask that ADR-117 started.
Context: Fusion keeps every resource's text (a recording's lines and their translation, a file's `resource_text`),
but nothing says what that text states or which questions it answers. The owner wants that by default, on every
resource, with small local models and no LLM, so it can become reranking and Q&A data later (ADR-119+).
Decision:
- **Two models, no LLM**, on candle in this binary (`fusion_candle::qa`), downloaded on first use at pinned revisions,
  checked by size and SHA-256, into `<cache>/qa`: `lmqg/t5-small-squad-qg-ae` (T5-small, CC-BY-4.0, rev cfdfef7) picks
  the answers a highlighted sentence holds and writes the question each answers; `deepset/tinyroberta-squad2`
  (CC-BY-4.0, rev 12b287c), an extractive SQuAD 2.0 reader, reads the passage for each question. **A question is kept
  only when the reader's answer matches the writer's (SQuAD F1 ≥ 0.5)**; the sentence it came from is then a fact. So
  every fact is a sentence of the text and every question is answered by it.
- **What is read**: a recording's lines (their English translation where there is one) in passages of about 700
  characters (`m<rec>:<first>-<last>`), a file's text as search by meaning cuts it (`x<file>:<n>`); English passages
  only (the models are English); at most 12 passages, 4 sentences a passage, 24 questions a resource. Read again only
  when the passages (or the models) change (`facts_runs.digest`).
- **Where it runs**: the node `text.facts` (own file, one registration line) at the end of the `document` (v3) and
  `email` (v3) flows, after `text.embed`; it never fails a flow (what went wrong is its `note` output). Recordings are
  read when their Facts or Questions tab first opens: the transcription flow is parity-gated and unchanged.
- **The `fusion_facts` catalogue extension** (new crate `rust/facts`, tables only added): `facts_items` (kind
  fact|question, text, answer, passage ref, the passage's words as read, byte span, time or page, the fact a question
  was asked about, the reader's score, source model|owner, the models, the run, state auto|edited|added|removed|
  replaced, version), `facts_log` (every change: version, action made|edited|added|removed|restored|replaced, the
  fields before and after as JSON, by owner|flow|api, via page|api|flow, at), `facts_runs` (each resource's last read).
- **The owner's word wins**: a read again replaces only what the models made that nobody touched (kept as
  `replaced`, logged); what the owner edited, added or took out stays, and neither the words they removed nor the
  words they replaced are said again.
- **Names:** routes `/api/facts…` (8), node `text.facts` (outputs facts, questions, note; param force), item kinds
  `fact`/`question`, the states and actions above, usage-stats feature `facts`.
Consequences: about 570 MB of models on first use; a resource takes seconds to read on a CPU (three model calls a
question). English only: Urdu read in Latin letters is skipped, and the tab says why. The names above are one-way
doors, picked by this thread under the owner's standing autonomy.

## ADR-119: Reranking picks and Build Q&A: the owner's questions as `reranking` and `grounded-qa` datasets
Status: accepted (2026-12-14; the owner asked for it: "once we get the question then we can use the DPR technique or
similarity index technique to find the similar messages and ask us which one is the right answer … select
vertically which one is closer … that's how we'll be building ranking data" and "a button for building Q&A right out
of that, factual grounded pairs, from any resource"). Third and fourth slices of the ask ADR-117 started.
Context: ADR-118 gives every resource checked questions with their passage. Search by meaning (the dense index of
ADR-075, a DPR-style bi-encoder) finds the passages nearest any question. The owner wants to say which passage
answers best, and to turn chosen resources' questions into a dataset in one press.
Decision:
- **A ranking** (`facts_ranks`, fusion_facts schema v2, tables only added): a question (an item, or words typed), its
  answer, and up to 5 passages in the order shown: the question's own passage (when the models made it) placed at a
  spot fixed by the question's words among the nearest others from the recordings' and the files' index (overlapping
  lines and the same file's overlapping words left out). Each candidate keeps its ref, its words, its resource and
  recording, its score, and whether it was the own passage. `picked` is the candidate's place, -1 none of them, null
  not yet; `state` waiting|answered|skipped; `version` counts the picks. **Every pick, change and undo** is in
  `facts_rank_log` (action asked|picked|none|skipped|taken back, before and after, by, via, at).
- **The `reranking` dataset** (title Reranking, task reranking): a row per pick (none-of-them left out), kind
  `rerank`, input the question, output the passage picked, `data.query`, `data.pos` [text], `data.neg` [texts], their
  refs, `own_picked`, the question, the ranking, the embedding model; trace step `rerank.pick@1`; split by the
  question's words (10% test, 10% validation); a changed pick drops its old row from the draft.
- **Build Q&A**: `POST /api/facts/dataset {resources}` reads each resource that wasn't read (ADR-118) and stages its
  questions as they stand now in **`grounded-qa`** (title Grounded Q&A, task question-answering): kind `qa`, input the
  question, output the answer, `data.question`, `data.answer`, `data.context` (the passage as read), `data.answer_start`
  (characters, -1 when an edited answer isn't in the passage) and SQuAD's `data.answers {text, answer_start}`, plus the
  fact, passage ref, item, version, state, score and models; trace step `facts.question@1` (or `qa.owner@1` for the
  owner's own); a question changed or taken out drops its old row from the draft. It runs as a background job (kind
  `facts`); `wait: true` answers at once.
- **Names:** routes `/api/facts/ranks…` (5) and `POST /api/facts/dataset`; the page `/rank` (Data › Which passage
  answers?); the datasets `reranking` and `grounded-qa`; the row kinds `rerank` and `qa`.
Consequences: rankings need search by meaning built (a question with no other passage to compare isn't put up, and
the reply says how many). The nearest are found through the adapter in use, so reranking data reflects the search
the owner has now. The names above are one-way doors, picked by this thread under the owner's standing autonomy.

## ADR-120: Fusion's metadata written into the archive's copies as XMP, in pure Rust, with Fusion's own namespace
Status: accepted (2026-12-14; the owner asked for archived items to carry Fusion's metadata "directly into the files
so that we have the lineage and all that stuff including our internal IDs", with exiftool named as the way. The
namespace URI and property names are a one-way door picked by the thread: owner to confirm).
Context: the default store (archive_store, unit 6) keeps a copy of every transcribed recording; the owner wants the
archive to stand on its own: a copy opened anywhere, years later, should say what it was in Fusion (its ids, where it
came from, its tags, people, homes and collections, and the original's checksum). exiftool is Perl: shipping it would
break "one binary". The owner's originals must never change.
Decision:
- **A new pure-Rust crate `rust/xmp` (fusion-xmp)** writes an XMP packet into a COPY of a file: JPEG (APP1, after the
  JFIF/Exif segments), PNG (uncompressed `iTXt` `XML:com.adobe.xmp` before the first `IDAT`), MP4/MOV/M4A (a top-level
  `uuid` box BE7ACFCB-97A9-42E8-9C71-999491E3AFAC appended at the end, so no offset moves), WAV (a `_PMX` chunk
  appended, RIFF size set), MP3 (ID3v2.3/2.4 `PRIV` frame owned by `XMP`, the tag rewritten with its other frames as
  they were), PDF (the catalogue's `/Metadata` stream, uncompressed, in an incremental update after the original's
  bytes, through lopdf 0.44, already in the binary). The file's own XMP is never lost: Fusion's part is one
  `rdf:Description` between `<!--fusion:begin-->` and `<!--fusion:end-->` added to the file's packet (replaced, not
  doubled, when a copy is archived again); an old top-level XMP box, QuickTime `moov/udta/XMP_` atom or `_PMX` chunk is
  renamed `free`/`JUNK` in place (bytes kept) so readers see one live packet. Anything else (HEIC/AVIF, Office files,
  text, odd or cut-off files, encrypted or >512 MiB PDFs) is copied byte for byte with `<copy>.xmp` beside it.
- **Namespace:** `https://fusion.app.adeelahmad.net/ns/archive/1.0/`, prefix `fusion`. Properties: `resourceId`,
  `resourceUid`, `mediaId`, `kind`, `origin`, `parentUid` (lineage), `originalPath`, `originalName`, `originalSize`,
  `originalSha256`, `contentKey`, `dated`, `archivedAt`, `archivedBy`, `tags` (Bag), `people` (Bag of `personId`,
  `name`, `how` = voice|face|tagged; `personId` is the one person record, the `voices` row), `homes` (Bag of `homeId`,
  `name`, `homeKind`), `collections` (Bag of `collectionId`, `name`). Standard properties other programs show are added
  only where the file has none of its own: `dc:subject` (tags), `Iptc4xmpExt:PersonInImage` (people),
  `xmpMM:DocumentID` = `fusion:<uid>`, `xmpMM:DerivedFrom` (the original's path and id), `dc:title`,
  `xmp:MetadataDate`, `xmp:CreatorTool`.
- **The default store writes them** (rust/stores/src/archive.rs): each recording copied there, and now pictures,
  videos, sounds and documents with files of their own (resources of kind image|video|audio|document, not parts, not
  recordings: those go through the recordings' copier as before; the same content key is copied once), is first
  written to `<home>/archive-staging/` with the record inside, then sent with rclone `copyto`, and the staging file
  removed. People are only those the owner named (`voices.auto = 0`, faces, tagged people); homes only confirmed
  filings. A staging file that can't be written (a full disk) sends the original as before, without metadata, and the
  log says so; a recording only in a remote is copied remote to remote without it.
- **Checksums of the originals are kept:** the SHA-256 and size of the original, read while the copy is made, go into
  the copy (`fusion:originalSha256`) and into a new catalogue extension `fusion_archive` (table `archive_copies`: one
  row per resource and store with path, size, the original's sha256 and size, `format` = where the XMP is inside, or
  NULL = beside, `why`, errors and tries). `GET /api/storage/copies` and `fusion storage` status add
  `metadata_inside`, `metadata_beside`, `metadata_missing`, `other_copied`, `other_failing` once that table exists.
- **Backups are not changed:** a backup must give back the owner's files byte for byte, so its recordings stay as they
  are; the archive (default store) is where the metadata lives.
Consequences: the archive's copies differ from the originals by design (rclone's check against an original no longer
matches; Fusion's own `copies` rows were never compared that way). Copying a recording now reads it twice for formats
whose packet is near the start (JPEG, PNG, MP3: a checksum pass first) and needs room for one staging copy in the home.
Metadata is as it was when the copy was made; refreshing archived copies when tags or people change is the next step.

- **Amended 2026-12-15: copies follow changes.** Each copy keeps a fingerprint of the record it carries (`archive_copies.record`, fusion_archive v2); the copier compares copies with what Fusion knows now, the longest unchecked first, and writes a changed one again to the same place. Copies made before the fingerprint take today's without being resent.
Checked against exiftool 13.10 (`-validate`: OK for every format, the file's own XMP kept) and ffmpeg (every written
media file still decodes); exiftool is a test oracle only, never shipped or called. Names in the namespace are a
one-way door: archived files carry them for good.
## ADR-123: A cheap model for bulk work: endpoint `cheap`, hosted (DeepSeek) or local (Ollama), metered either way

**Date:** 2026-12-14 · **Status:** accepted (the owner asked for "a very cheap model" for cleaning up the graph,
classifying, finding questions and answers and ranking at scale, hosted or free through Ollama, with a cost value per
100,000 tokens for the local one, on 2026-12-14). Builds on ADR-065, ADR-096 and ADR-112.

**Context:** bulk work (name review, the daily guesses of homes and kinds, labels and tags for datasets, questions and
answers, judging) runs thousands of small, simple calls on the main model in Settings › AI, which is often a large,
paid one. A small model (DeepSeek's at about $0.14 in and $0.28 out per million tokens, or a free one through
Ollama) does these well enough. Local models count as free in the spend ledger, so their use was never seen.

**Decision:**
- **One setting, not a subsystem:** `<home>/cheap-model.json` (`on`, `provider` = `deepseek` | `ollama` | `fusion` |
  `custom`, `base_url`, `model`, `use_for`); the key in the secret store as `cheap-model-secrets.json` (`api_key`;
  `DEEPSEEK_API_KEY` too). DeepSeek is an OpenAI-compatible `custom` server for the clients, so `ai_provider`'s list
  (parity with the Python reference) is unchanged. Code: `fusion_reads::cheap`; routes `GET`/`PUT /api/ai/cheap`,
  `POST /api/ai/cheap/test`; Settings › AI › Cheap model.
- **Tasks:** `use_for` names `names` (graph name review and Refine graph), `labels` (homes, kinds, `data.topics`,
  `data.labels`, `data.tag`), `qa` (`data.questions`, `data.answers`), `rank` (`data.judge`, and the reranking
  datasets that come next). Off, not ready, or the task not listed: the main model, as before.
- **Nodes:** `endpoint: "cheap"` on any model node picks it; the bulk nodes above take it by themselves when it is on
  for their task and they name no endpoint, provider or model (`fusion_steps::llm::choose_for`, `Model::for_bulk`).
  Make data's and Better answer?'s model pickers list it as `cheap`.
- **Cost (ADR-112):** its calls go through the same guard and ledger as every model call, endpoint `cheap`. Its price
  is `endpoints.cheap` in `prices.json` (USD per million, shown per 100,000 tokens), else the default table (DeepSeek
  added, read 2026-12-14), else the fallback. A local one (Ollama, Fusion's own model, a LAN server) gets
  `endpoints.cheap` = $0.01 per 100,000 tokens in and out the first time it is used or saved, so local use is metered;
  the owner edits it.

**Consequences:** the endpoint id `cheap` (saved in flows' `endpoint` and in the ledger), the file names and the task
names are one-way doors: the owner to confirm. Switching it on changes which model bulk nodes call, so their memo
keys change and they run again once. Not yet: a per-task model (one cheap model for all tasks), prices read from
DeepSeek's off-peak hours.


## ADR-122: Email comes in only when it's relevant: the Inbox, people a file is about, every message archived (unit P14b)
Status: accepted (2026-12-14; the owner asked for it: "email should be very very relevant … attachments of PDF,
documents, voice calls or video … otherwise not, like everyday junk"; "a page called inbox … show the rest of email
but dim them or hide them by default"; "assign it to one or more people … under resources, just like transcripts";
and "everything goes to the archive, whether we show that email or not").
Context: ADR-058 catalogues every message a watched account takes as an email resource, so newsletters and notices
fill the catalogue, search and the graph. A person's page lists only recordings. Backups hold the catalogue, settings,
transcripts and recordings, not the mail itself.
Decision:
- **A relevance rule decides before anything enters the catalogue** (`rust/mail/src/relevance.rs`). Relevant: a
  meaningful attachment (PDF, documents, spreadsheets, slides, RTF, CSV, ePub, audio, video, or a picture of 200 KB or
  more), or an address linked to a person (the account's own address doesn't count), or, unless it's bulk mail
  (`List-Id`, `List-Unsubscribe`, `Precedence: bulk|list|junk`, `Auto-Submitted`), a named person's name or a graph
  name (not hidden; 4 letters or more; not one lower-case word) in its subject or body, whole words, any case. The
  verdict keeps its reasons in plain words. A cheap-model judge can come later behind the same `Verdict`.
- **Held-back mail is not a resource.** Every message is still fetched once and kept on disk as before
  (`<home>/mail/<account>/spool`), and gets a row in the new **`mail_inbox`** table (fusion_mail schema v2): file,
  headers, attachments, the verdict, and its resource when it has one. Relevant mail is catalogued at once (and goes
  through the `email` flow as before); held-back mail becomes a resource only when the user takes it in.
- **The account setting `filter`** (in `mail.json`): `relevant` (the default, also for accounts saved before) or `all`
  (every message catalogued, as before).
- **People a resource is about:** new table **`resource_people(resource_id, voice_id, relation, by, at)`**
  (fusion_resources schema v7), pointing at the one person record (`voices`). The one relation name is **`about`**;
  `by` is `you` or `step:<kind>`. A person's resources are those rows plus the email they're in through addresses
  linked to them (`how`: `about` or `in the email`).
- **Routes:** `GET /api/mail/inbox`, `GET /api/mail/inbox/{id}`, `POST /api/mail/inbox/{id}/import`,
  `GET|PUT /api/resources/{id}/people`, `GET /api/people/{name}/resources`. Pages: **Library › Inbox** (relevant
  shown; All dims the rest with muted ink and the words "Held back"; Held back shows only those), people on a file's
  page, a person's **Resources** tab, and a **Type** picker on Search (recordings, email, documents, pictures, videos,
  every file).
- **Every email is archived.** Backups can take a new content, **`email`** (kept apart from the original app's four
  so their defaults stay the same), and it's also taken whenever `recordings` is, so the default and backup places
  set up before it take mail too: every kept message, relevant or held back. The copy in the backup
  starts with `X-Fusion-…` headers (Archived, Account, Resource `x<id>`, Inbox id, Status taken in/held back, Why,
  People; non-ASCII as RFC 2047 encoded words); the message on disk is never changed.
Consequences: the names `mail_inbox`, `resource_people`, the relation `about`, the `filter` values and the backup
content `email` are kept by saved settings and catalogues from now on. Migrations are forward-only (two new tables,
nothing rewritten); email catalogued before this stays a resource and is added to the Inbox as it's first listed.
A message restored from a backup carries the `X-Fusion-…` headers, so its checksum differs from the catalogue's;
it still reads as the same email. Writing Fusion's metadata into other archived files (XMP in PDFs, pictures and
video) is a separate unit. The rules can miss relevant plain-text mail from people not yet linked; All and Held back
in the Inbox show it, and taking it in (or linking the sender on People) fixes that sender from then on.

## ADR-121: A language on every resource (BCP-47), and documents read like transcripts
Status: accepted (2026-12-14; the owner asked for documents "displayed exactly as we display transcripts" with no
player, and "a standard first class attribute on every resource called language", native and translated, filled in by
language detection everywhere).
Context: resources already had a `language` column (fusion-resources v1), filled from whatever a source said
(`English`, `en_US`, `roman-urdu`) or left empty. Recordings keep the Python app's labels in `results.language`
(`english`, `roman-urdu`, `urdu`, `mixed`) for parity. Documents, email and web pages opened as a plain details page;
the names they say never reached the graph (`kg_resource_evidence`, v5, was never written).
Decision:
- **`language` is a BCP-47 tag** (`en`, `ur`, `ur-Latn`, `pa-Arab`, `en-GB`; `mul` for several languages): language
  lowercase (ISO 639-1 where it has one, else 639-3), script Titlecase, region uppercase. It is the resource's own
  (native) language. Any label Fusion knows (`English`, `roman-urdu`, `farsi`, `mixed`) becomes a tag when the
  canonical columns are recomputed; facts keep what the source said.
- **`translations`** (new column, fusion-resources step 8) is a JSON list of tags the resource has been translated
  into, the union of every source's `translations` fact, its own language left out. A recording with a translation
  counts as translated into `en`.
- Recordings keep their labels in `results.language` (parity); reads map them to tags (`roman-urdu` → `ur-Latn`).
- **Detection is local**: `whatlang` 0.18 (MIT, pure Rust) over the first 20,000 characters, plus a Roman Urdu word
  list it can't tell from English. Kept as a `derived` fact (`language`, `language_by`) by producer `lang.detect@1`,
  so a user's, an embedded or a sidecar language always wins. Too little text (under 20 letters): no language.
- New nodes `lang.detect` and `text.names` (app-only) run in the `document` (v4) and `email` (v4) flows; a backfill
  pass in the app does the same for files read before this, a few hundred at a time.
- **Names into the graph**: `text.names` reads a document's text with the transcript rules and writes
  `kg_resource_evidence` (origin `rules`, offsets in characters), producer `graph.document@1`. Graph tidy keeps an
  entity that a document evidences.
- Routes: `GET /api/resources/{id}/reader` (the text in blocks by page, names marked with UTF-16 offsets, the names
  it says), `POST /api/resources/names`, `GET /api/languages` (each tag with its English name and counts),
  `POST /api/languages/detect`; `language=` filters on `/api/resources` and `/api/resources/search` (RFC 4647 basic
  filtering: `ur` takes `ur-Latn`). Ask's `read_document`; MCP `read_document`, `list_files`, `list_languages`.
- The resource page shows a document, an email or a web page like a recording's page with no player: the reader
  (pages, find, names highlighted, `lang` attributes) beside the people, mentioned, graph, ask, tags, notes,
  language, datasets and analysis panels.
Consequences: the tag format, the `translations` column, the step and producer names and the routes are one-way doors.
Detection is a guess: short or mixed text may be wrong, and the owner can set a language (a `user` fact) that
overrides it. No new trait is inferred from people; language is about text.

## ADR-124: The marketplace: workflows and plugins shared through Git registries, published as pull requests; nodes that wrap an API, a program or an MCP tool with no code

**Date:** 2026-12-14 · **Status:** accepted (the owner approved the formats and the official repository on 2026-12-14;
the registry layout, the manifest keys and the workflow bundle below are one-way doors, now fixed)

**Context:** the owner: "within the application, I can build a workflow using existing nodes and then publish it ...
when they click publish, it will actually use Git to create a pull request to that marketplace repository. Once merged
... everyone can use it", "if you have a custom node ... bundle your plugin with your workflow, just like a Claude
plugin system", and "abstract [plugins] in a way that it could work with anything, any external API, anything like a
CLI ... and put them as a node", as the agentic app the canvas came from (Rivet: HTTP Call, Shell, MCP tool nodes)
does. Plugins already install from Stash-style indexes with the owner's approval (ADR-037), the compute plugins ship
in the binary (ADR-105), and kit::aws reaches every AWS operation (ADR-108); but a node needed a WebAssembly module
or a program written for Fusion's job format, and flows had no way to travel.

**Decision:**

1. **Three node kinds that need no code**, beside `wasm` and `exec` (a node has exactly one of the five):
   - `http:` an API call made by the host: `method`, `url`, `headers`, `query`, one of `json` / `body` / `form`, or
     `body_file: input` (the item's file), and `outputs: {<port>: <JSON pointer>}` into the answer (left out: the
     answer, JSON or text, goes to the first output). Only to the plugin's `permissions.network` hosts, HTTPS, metered
     by the cost layer: the rules of `fusion.http` (ADR-037, ADR-112). 429 waits and tries again, 5xx tries again,
     other 4xx fail with the answer's words.
   - `cli:` a program with its arguments filled in: `argv`, optional `stdin`, `env`, and `stdout: text | json |
     reply` (`reply`: it answers Fusion's job format itself), with `outputs` pointers for `json`. A program, so it
     runs only once the owner allows the plugin's programs (ADR-036).
   - `mcp:` one tool of an MCP server: `command: [argv]` (stdio; a program, so allowed first) or `url:` (Streamable
     HTTP; a declared host), `tool`, `arguments`, `outputs` pointers into the tool's result (left out: its text).
   - **Templates** in every string of these: `{{params.x}}`, `{{settings.x}}`, `{{inputs.port}}`,
     `{{resource.id | path | name | kind}}`, `{{work}}`, `{{dir}}`; `| json` and `| url` filters. A string that is
     one template alone keeps the value's type. Secrets reach only the call; anything said back is blanked (ADR-036).
2. **A registry is a Git repository** (or a `.tar.gz` URL, or a folder on this computer): `marketplace.yml` at its top
   (`format: 1`, `name`, `description`), `plugins/<id>/` (a plugin folder, as ADR-027), and `workflows/<id>/`
   holding `workflow.yml` and, under `workflows/<id>/plugins/<pid>/`, the plugins it bundles. No central index: Fusion
   reads the folders, so pull requests never collide on one file. GitHub registries are named `github:<owner>/<repo>`
   (`#<ref>`, default `main`) and fetched as one tarball pinned to the commit they resolve to.
3. **The official registry** is `github:adeelahmad/fusion-marketplace`, named `official`, on in every home; the owner
   adds or removes others (the Marketplace page, `fusion market registry add|remove`, `<home>/marketplace.json`).
4. **`workflow.yml`** (format 1): `id`, `name`, `version` (semver), `description`, `author: {name, github}`,
   `fusion` (range), `tags`, `requires: {plugins: [{id, version}]}` (plugins it uses but doesn't bundle: built in or
   from a registry), and `flow:` (the flow as the canvas saves it). A plugin a flow uses that is in `plugins/.bundled`
   is required, never bundled; any other is bundled.
5. **Installing** a workflow installs its bundled plugins first, with one approval for everything they ask (hosts,
   programs, hooks; ADR-037's rule for updates), then saves the flow to `<home>/flows/<id>.json` **turned off**; the
   owner turns it on. What came from where is kept in `marketplace.json` (`installed`: registry, version, commit).
6. **Publishing** builds the bundle (checked as an install would check it; secrets never leave
   `plugin-secrets.json`; a flow param equal to a plugin secret refuses; files ≤ 10 MiB, 50 MiB a bundle) and opens a
   pull request on the registry through GitHub's REST API: a fork when the publisher can't push there, a branch
   `fusion/publish/<kind>-<id>-<version>`, one commit, the PR. The token comes from the Marketplace page (a secret),
   else `gh auth token` when GitHub's CLI is signed in, else `GITHUB_TOKEN`. No Git or gh is needed; both are used
   when there. `--dry-run` writes the bundle to a folder instead.

**Consequences:** the names `http`, `cli`, `mcp`, the template forms, `marketplace.yml`, `workflow.yml`, the folder
layout and `official` are carried by plugins, registries and homes: one-way doors. Installed plugins and workflows
take effect at the runner's next start (the catalogue is fixed at start), as today. Not yet: signatures beyond
GitHub's review, the registry's CI rebuilding `.wasm` from source, ratings and download counts, paid items.

## ADR-125: EmbeddingGemma 2 is the default local embedding model; an index per model, side by side

**Date:** 2026-12-15 · **Status:** accepted (the owner asked for it on 2026-12-15: "we need to use latest gemma
embeddings from google ... make the change and push"; then "give user option in settings to have multiple indexes
using different models, we can preserve already indexed data using old and have another index", "search allows us to
choose or defaults to gemma", "the mcp tools get an additional param")

**Context:** search by meaning (ADR-075) and collections' indexes embedded text with one local model, the multilingual
MiniLM (fastembed's, 2021), or an AI provider's embeddings. Google released EmbeddingGemma 2 on 6 Oct 2026 (Apache
2.0, Gemma 4 architecture, 100+ languages, 768 numbers with Matryoshka truncation, 8,192-token context; MTEB
multilingual 61.4, code 78.7). Its text model is 270M parameters. onnx-community publishes ONNX exports of every part,
so it runs on ONNX Runtime in Fusion's own process like MiniLM, with no new dependency. The vectors of two models
can't be compared, so changing the model means embedding everything again; the owner wants the old index kept, not
thrown away.

**Decision:**
1. **The model:** `google/embeddinggemma-2`, the text model only, from `onnx-community/embeddinggemma-2-ONNX`
   (`onnx/model_quantized.onnx` + `.onnx_data`, 8-bit, 314 MB; cosine 0.9997 to full precision by its card), pinned
   to commit `daa72c51243991dfcaf9f9137d2c573d8f7790c0` with every file's size and SHA-256 (fusion-ml `textembed`);
   downloaded on first use into `<home>/models/fastembed`, Hugging Face's layout. The graph's own
   `sentence_embedding` output is read (mean-pooled and projected to 768 by the graph); the picture, video and sound
   inputs are fed empty. Inputs are cut at 2,048 tokens.
2. **Task prefixes:** documents are embedded as `title: none | text: …`, queries as `task: search result | query: …`
   (its model card). `Embedder::embed` is for what's found, `embed_query` for what's looked for; other models get the
   text as it is.
3. **Default:** an empty `embed_model` with the local embedder (`embed_provider: fastembed`, or `auto` with no AI
   embeddings) is now EmbeddingGemma 2, index id `fastembed:google/embeddinggemma-2`. `embed_provider: fastembed`
   keeps its name (saved settings carry it). MiniLM stays built in and is picked by naming it in `embed_model`.
4. **An index per model, side by side.** The vectors were already keyed by model id (`chunks.model`,
   `text_chunks.model`, `text_index.model`, `rag_index.model`), so no schema change: the MiniLM index stays as it is.
   Search uses the index of the model in use; `Embedder::for_index(id)` and `Meaning::with_index` search or build any
   other kept index. Settings › Ask › Search by meaning lists every index (recordings, files, passages), marks the one
   in use, and offers **Use for search** (sets `embed_provider`/`embed_model`), **Add and build** (a built-in local
   model) and remove (`POST /api/ask/meaning/remove {index}`; never the one in use, nor one being built).
5. **Catching up in the background** (the app's meaning backfill, a minute after start): for every free index kept,
   files whose text has none or changed are embedded; for the index in use, recordings that an older index has and it
   hasn't are embedded again too. Nothing is deleted. An AI provider's index is still built only when asked.
6. **MCP and Ask:** `search_meaning` takes an optional `index` (a model id); left out, the one in use.

**Consequences:** the first search after updating downloads 350 MB once; the catch-up embeds the archive's files and
already-indexed recordings again with Gemma, slower than MiniLM (a bigger model) but local and free. Keeping MiniLM's
index up to date costs a second pass; remove it in Settings to stop that. Adapters trained on MiniLM (ADR-034, ADR-103)
stay with MiniLM's index; new ones are trained on the model in use. The index id `fastembed:google/embeddinggemma-2`
and the `index` parameter are carried by saved vectors and MCP clients: one-way doors. Not yet: Matryoshka shorter
vectors, Gemma's picture, video and sound embeddings (a later node can put them in the same space), a Search page box.

## ADR-126: A learning loop for every model Fusion trains, on by itself

**Date:** 2026-12-15 · **Status:** accepted (the owner asked to "get all remaining items complete"; the feature audit
listed the loop as faces, voices and pictures only, and never running by itself). Extends ADR-103.

**Context:** ADR-103's loop covered the three Same or not? adapters. Search by meaning (ADR-034, ADR-117), reranking
picks (ADR-119), the speech model (ADR-038) and the cheap model (ADR-123, fine-tuned through ADR-041's chat plugins)
each trained from their own page, by hand. The loop's thread ran only loops the owner had turned on, and none were.

**Decision:**
- **Seven loops, one shape** (`fusion_tune::learn::Loop`, `LOOPS`): `face`, `voice`, `picture`, `meaning`, `rerank`,
  `speech`, `cheap`. Every turn keeps ADR-103's steps (corrections → frozen dataset version → train → held-out score
  against what is in use → decide → roll back). Per loop (`learn::more`):
  - `meaning`: corrections are the owner's passage answers (`tune_labels`, similarity sets' included); the
    `similar-passages` draft is frozen; `fit::fit_against` trains the embedding adapter and judges the adapter in use
    on the same held-out answers; score pairs AUC; switching is `adapter::switch`.
  - `rerank`: corrections are answered picks (`facts_ranks`, read as SQL: no crate dependency); split by the
    question's words (`split_of("q:<words>")`); the adapter is trained on the picks (picked passage similar, the
    others not) plus the owner's passage answers in training's part; score is how often the picked passage comes
    first among those shown (held-out picks); it is search by meaning's adapter, so it switches the same way.
  - `speech`: corrections are checked lines (corrected or picked); a turn prepares and starts a speech run
    (`job::start` in Fusion's VM, a node's, or `remote::start` on a compute plugin) and the run is `training`; a later
    look reads the run's own report once it is `imported`; score is word accuracy (1 − WER) on test recordings,
    before (the model in use when it started) against after; switching is `speech::models::switch`.
  - `cheap`: corrections are Better answer? picks; needs the cheap model on and on a server that can fine-tune
    (DeepSeek and Ollama can't: `needs_setup`); the `prefer-sft` draft is frozen and `chat::start` fine-tunes the cheap
    model's model on a fine-tuning plugin (its price checked against the AI budgets there); when done, the tuned and
    the current model answer the version's test rows (at most 30, calls metered as source `learning`) and are scored
    by token F1 against the owner's chosen answers; switching sets the cheap model's `model`.
- **Higher is better** for every score, so `gain` and `min_gain` mean the same in every loop.
- **On by itself by default**: every loop but `cheap` (it costs money: ADR-112's owner's OK). A loop runs when
  `every` new corrections are in (20; speech 50), or, once it has trained, any new one `days` (7) after its last
  training. A loop whose newest turn found nothing to do with the same corrections (failed, `needs_corrections`,
  `needs_setup`, stopped by its budget) rests a day. Each look (every 10 minutes) first finishes trainings away from
  here. Defaults apply only to loops the owner never saved settings for.
- **New names (additive):** loop names `meaning`, `rerank`, `speech`, `cheap` in `learn_loops.kind`/`learn_runs.kind`
  and `/api/learning/{kind}`; run states `training` and `needs_setup`; settings `days` and `where` kept in
  `learn_loops.options` (JSON, fusion_tune schema step 7, a column and an index); workflows `learning-meaning`,
  `learning-rerank`, `learning-speech`, `learning-cheap`; status fields `metric`, `correct_where`, `training`.

**Consequences:** speech and cheap-model turns depend on what ADR-038 and ADR-041 need (a VM or plugin, keys); their
judging is tested here with the training stubbed, not end to end. The meaning and rerank loops share one adapter
slot (search by meaning's), each judged on its own held-out corrections. The names above are one-way doors picked by
this thread under the owner's standing autonomy.

## ADR-127: AI apps make datasets over MCP; the scope fusion.datasets; what they write waits for the owner's review

**Date:** 2026-12-15 · **Status:** accepted (closes the feature audit's gap "Datasets via MCP: MCP is read-only, agents
can't make datasets"; the owner asked on 2026-12-15 to "get all remaining items complete", and the coordinator asked
for write tools "with the owner's approval where it fits" and the OAuth scopes kept right)

**Context:** the MCP server (ADR-077) only read, and it had no dataset tools at all, so an assistant that found good
material in the archive couldn't turn it into training data. Datasets already have an approval step: rows in a draft
can be `review` (waiting), `kept` or `dropped`, the Datasets page's Review decides them, and a version refuses to
freeze while rows wait (ADR-092's generated rows work this way). OAuth connections carried one scope, `fusion.read`.

**Decision:**
1. **Tools.** Three that read, in `fusion.read`: `list_datasets`, `get_dataset`, `read_examples` (a page of a
   version's rows; the draft by default, else the newest). Six that make datasets, in the new scope
   `fusion.datasets`: `create_dataset`, `add_examples` (at most 500 a call), `edit_example`, `new_dataset_version`,
   `freeze_dataset_version`, `export_dataset_version`. They are thin calls over the app's own routes
   (`/api/datasets...`, as the web app asks them). None deletes a dataset, drops a row or moves splits.
2. **The owner's review is the approval.** Every row an app adds goes in as `state: review`, `made: build:mcp` (the
   Datasets page shows it as built), with the app's name as its model in the provenance; a row's own `state` in the
   call is ignored. An app's `edit_example` sends `app: <name>` to `PATCH /api/datasets/{id}/rows/{row}`: the new
   row waits for review again ("changed by app:<name>: keep or drop it") and the decision is recorded `by: app:<name>`
   instead of `owner`. `freeze_dataset_version` never sends `drop_waiting`, so a version freezes only after the owner
   kept or dropped every waiting row. Exports are written on the owner's computer only, of a version the owner let
   freeze. The approvals of ADR-063 (`flow.approve`, `approvals.json`) are for flows waiting on a yes/no; a dataset's
   rows have their own, finer review, so no approval request is made per call.
3. **Scopes.** `fusion.read` stays every connection's. An OAuth authorization request asking for `fusion.datasets`
   gets `fusion.read fusion.datasets` once the owner allows it; the Allow page and Settings › MCP say "It also asks to
   make datasets" and each connection shows "can make datasets" or "reads only". No scope asked: `fusion.read`. Any
   other scope (but OpenID's habits, left out) is `invalid_scope`. A refresh may keep or narrow the scopes, never widen
   them. `scopes_supported` lists both; tools' `_meta.securitySchemes` list `fusion.read` and, for the six,
   `fusion.datasets` too. The MCP token is the owner's own and has both.
4. **Enforcement.** The gate puts an `Access {who, datasets}` in the request's extensions (removing any that came
   with it); `tools/list` leaves the six out for a connection without `fusion.datasets`, and `tools/call` answers
   them with an error saying how to get it.

**Consequences:** existing OAuth connections keep `fusion.read` and see no change; apps using the MCP token see six
more tools. An app can fill a draft with rows the owner then has to review (up to 500 a call); dropping them all is
one action on the Review page. One-way doors: the scope name `fusion.datasets` (kept in `mcp-oauth.json` grants and in
apps' configuration), the tool names and the provenance step `build:mcp` (kept on rows). Not yet: deleting or
dropping from MCP, moving splits, a per-dataset grant, a notice when an app adds rows.
## ADR-128: Functions' invoke address (Lambda's own Invoke API, private and mesh routes only, invoke keys) and layers

**Date:** 2026-12-15 · **Status:** proposed (serverless track, ADR-106; closes two of ADR-114's "not decided here"; the
names below are fixed when the owner merges it)

**Context:** local functions (ADR-114) could be called only from Fusion itself (the page, `function.invoke`,
flow.states, `fusion functions invoke`). Companies' code calls Lambda through AWS's SDKs and the `aws` command, and
shares libraries between functions with layers. The feature audit listed both as the functions' gap.

**Decision:**

1. **The invoke address is Lambda's own API**, on Fusion's API port: `POST /2015-03-31/functions/{name}/invocations`
   (`{name}` as Lambda takes it: a name, `name:qualifier` or a function ARN). AWS SDKs and `aws lambda invoke
   --endpoint-url` work unchanged. Answers are Lambda's: the result with 200; a handler's error with 200,
   `X-Amz-Function-Error: Unhandled` and Lambda's error body; `X-Amz-Log-Type: Tail` → `X-Amz-Log-Result` (last 4 KB,
   base64); `X-Amz-Invocation-Type: Event` → 202 and run in the background (no retries), `DryRun` → 204;
   `X-Amz-Executed-Version: $LATEST`. Refusals carry `x-amzn-ErrorType` (`AccessDeniedException`,
   `UnrecognizedClientException`, `InvalidSignatureException`, `MissingAuthenticationTokenException`,
   `ResourceNotFoundException`, `InvalidRequestContentException`, `ServiceException`) and `{"Type", "message"}`.
2. **Private and mesh routes only (ADR-100).** The request's Host must be loopback (`localhost`, 127.0.0.1, ::1), a
   private address (RFC 1918, 100.64/10, link-local, ULA: `fusion_sandbox::route::private`) or this machine's mesh
   address; a request with `X-Forwarded-For`, `Forwarded`, `X-Real-IP`, `CF-Connecting-IP` or `CF-Ray` (a tunnel or
   proxy in between) is refused. The MCP server's tunnels never forward it (only `/hooks/`). The web app's own port
   doesn't forward it either: callers use the API's port.
3. **Its own keys, never the sign-in.** The web app's guard lets the path through (as it does `/hooks/{id}`); the
   address checks **invoke keys**: an access key id `FKIA` + 16 capitals and digits, a 40-character secret, a label
   and an optional list of functions it may call, in `<home>/functions/.keys.json` (mode 0600). A request is signed
   with AWS Signature Version 4 for service `lambda` (any region, the Host header signed, 15 minutes of clock skew,
   the path's segments encoded twice as AWS's SDKs do or once), or carries `Authorization: Bearer <secret>` for
   plain HTTP. With no keys the address is off. API: `GET|POST /api/function-keys` (the POST's answer is the only
   place a secret is shown), `DELETE /api/function-keys/{id}`; CLI `fusion functions keys ls|add|rm`.
4. **Layers as Lambda's.** A layer is `<home>/functions/.layers/<name>/` (`layer.json`: `description`,
   `compatible_runtimes`, `version`, counted up on each new content; `content/`: its .zip unpacked, Lambda's layout).
   `function.json` gains `layers` (up to 5 names or layer ARNs; written only when not empty). At a sandbox's start the
   layers are copied over each other in order (a later file wins) into the function's own `opt/`, mounted read-only
   at `/opt`; the function's version digest includes its layers' files, so a new layer content gives a fresh sandbox.
   Only a layer's latest version is kept; a layer in use can't be removed. API `GET /api/function-layers`,
   `PUT|DELETE /api/function-layers/{name}`, `PUT /api/function-layers/{name}/content` (.zip, up to 256 MB); CLI
   `fusion functions layers ls|add|rm`, `fusion functions add --layers`.

**Not decided here:** keeping old layer versions, Lambda's other management APIs (CreateFunction,
PublishLayerVersion, …), container-image functions, a dead-letter target for `Event` invocations.

**Amended 2026-12-26: `Event` invocations are retried**, as Lambda's are: after 1 and 2 minutes, `function.json`
`event_retries` times (0 to 2, default 2, left out when 2; CLI `--event-retries`). A missing function isn't retried.
Each failed try and its end go to `logs/events.log`. Waiting tries are in memory only and end with the app: no queue is
added (rule 4). Existing functions get the default, so a handler called with `Event` may now run up to three times.

**Consequences:** the route, header and error names are AWS's own (not ours to change); `layers`, `.layers/`,
`.keys.json` and the `FKIA` prefix are one-way once scripts and copied function folders carry them. Tested: the
layers end to end through AWS's emulator built from source (in order, a new version → a fresh sandbox), the
signatures against boto3 and the aws command through the real app (`rust/tools/functions_e2e.py`), the route and key
rules by unit tests. The /opt mount in a real microVM needs the Mac.


## ADR-130: Page layout of documents through docling.rs: four atomic nodes, docling's permissive models, one ONNX Runtime environment

Status: accepted (2026-12-15)

**Context.** The owner asked for "the LayoutLM side of things" for documents, naming "docify rs or something we
discussed" (ADR-019 listed docling.rs as "later, for documents"), and asked that it be built as nodes and workflows.
Fusion read a document's words but not where they are: no headings, tables, forms or reading order. LayoutLMv3's
weights are CC BY-NC-SA (non-commercial), so they can't ship. docling.rs (github.com/docling-project/docling.rs,
MIT, now under docling-project) is docling's own Rust port: the heron layout model (RT-DETRv2, Apache-2.0),
TableFormer (CDLA-Permissive-2.0 AND Apache-2.0), reading order and PP-OCR (Apache-2.0), on ort, pages drawn in
pure Rust, no Python and no pdfium by default.

**Decision.**
1. **docling-pdf `=2.100.1` in a new crate `rust/layout` (fusion-layout)**, features `ml`, `ort-load-dynamic`,
   `glyph-list` (no pdfium, no download of ONNX Runtime binaries at run time). Unix only for now: the Windows build
   would link ONNX Runtime statically, which docling-onnx's dynamic loading doesn't take; there the nodes wait with
   "not on Windows yet".
2. **One ONNX Runtime environment.** ort allows one environment per process, and docling builds its own. On Unix
   `fusion_ml::environment()` loads the binary's ONNX Runtime library as before (sherpa-onnx's, beside the binary),
   then takes docling-onnx's environment (telemetry off) and every model shares it. docling-onnx also sets glibc's
   mmap threshold once (to stop heap fragmentation from TableFormer's caches).
3. **Models pinned, downloaded on first use** from docling.rs's release `models-v1` into `<home>/models/docling`
   (about 310 MB: `layout_heron_int8.onnx`, TableFormer `encoder_fp16`, `decoder_kv` + data, `bbox` + data, PP-OCRv6
   detection and recognition with its dictionary, text-line orientation), each by size and SHA-256
   (`rust/layout/src/models.rs`); `FUSION_MODEL_DOWNLOAD=0` stops it. docling finds them through
   `DOCLING_RS_MODELS_DIR`, which `main` sets first thing (before any thread) unless the person set it.
4. **Four atomic nodes** (Take in › Document): `doc.layout` (extract; runs the models; output `layout`: pages,
   regions with label/text/page/box, tables as rows, docling's key/value pairs, the text layer's lines; derivatives
   `layout` per page with items, and `layout:docling`, docling's JSON); `doc.reading_order` (derive; Markdown and
   blocks; a table or picture docling put last is moved to where it stands); `doc.tables` (extract; `table`
   derivatives with rows, CSV, Markdown); `doc.fields` (extract; keys and values from docling's pairs, check boxes,
   `Key: value` lines, a scan's paragraphs, `Key:` with its value beside or below; facts under `fields`; optional
   `ocr` input from `doc.ocr`). The last three only read `layout`, so each can be swapped or left out. The pipeline is
   loaded once and kept under Fusion's memory limit (ADR-053), let go when room is needed.
5. **Flows.** `document` v5 runs the four on every new document; `document-layout` (manual) runs text, OCR and the
   four over older ones. Documents other than PDFs get an empty layout with a note (their own structure is kept).

**Not decided here:** Office files' layout (docling.rs reads docx/pptx/xlsx natively; a later step could feed
`doc.tables` from them), docling's enrichments (picture classes, code and formulas, ~1.3 GB), a trained key/value
model (LiLT is MIT but needs a fine-tuned checkpoint and an ONNX export Fusion would host), Windows.

**Consequences:** node kinds `doc.layout`, `doc.reading_order`, `doc.tables`, `doc.fields`, the `layout` value's
keys, derivative kinds `layout`/`reading`/`table`/`fields`, the facts key `fields` and the flow id `document-layout`
are carried by saved flows: one-way once released. Tested: unit tests on docling's JSON shape, reading order,
tables, fields; the real models through the binary's own ONNX Runtime on an invented invoice, digital and scanned
(headings, the 5 x 3 table, Name / Invoice date / Account number). Not tried on the Mac or with real files.

## ADR-131: Voice chat: whisper.cpp hears, the system's speech synthesizer answers, one component for every chat

**Date:** 2026-12-15 · **Status:** accepted (the owner asked for it on 2026-12-15: "make the chat voice first ... use
one of the whisper models like we already have for transcription, and maybe use native Mac OS X as a speech
synthesizer service for text to speech ... just like say CLI does")

**Context:** Ask (and the in-app assistant) took typed questions only. Fusion already links whisper.cpp
(transcription) and macOS ships AVSpeechSynthesizer, the engine behind `say`, with every voice the owner installed.

**Decision:**
1. **Hearing:** the page records the microphone (Web Audio, echo cancellation on), makes 16 kHz mono 16-bit WAV and
   sends it to `POST /api/voice/transcribe` (body up to 16 MB, 8 minutes); the pipeline's built-in whisper.cpp hears
   it with the transcription's model, language (or Settings › Voice's), threads and whisper_args, beam at most 5.
   Clips under 0.3 s or near-silent give no words (whisper invents some); whisper's `[BLANK_AUDIO]`-style markers
   are dropped. `POST /api/voice/warm` loads the model when the microphone first opens. Nothing is stored.
2. **Speaking:** `POST /api/voice/speak {text, voice?, rate?, markdown?}` gives `audio/wav`. New crate `rust/voice`
   (fusion-voice): on macOS, AVSpeechSynthesizer's `writeUtterance:toBufferCallback:` in-process (objc2-avf-audio),
   buffers gathered into a WAV; when it gives nothing within 3 s, `/usr/bin/say -o` writes the file (in
   `<home>/voice/`, removed at once), and that process uses `say` from then on. On the owner's Mac (macOS 26, Dec 15)
   the in-process synthesizer gave no buffers from a command-line process (they likely wait for a main run loop the
   server doesn't turn), so `say` is what speaks there today: same engine, same voices. Elsewhere 501, and the page uses the browser's `speechSynthesis`. Answers are
   cut into sentences (about 300 characters) so the first plays while the next is made; Markdown, citations, links and
   code are not read (`fusion_voice::speakable`, and the same in the page for browser voices).
3. **Modes:** push-to-talk (hold the button or Space, a click toggles) and hands-free (a level detector with a
   rising noise floor: about 130 ms of voice starts a turn, 900 ms of quiet ends it; it waits while an answer is
   worked on). Talking over a spoken answer (a higher threshold while speaking), Talk, Esc or Stop interrupts it.
   An answer is spoken only when its question was asked by voice.
4. **One component:** `web/src/voice/` (`VoiceControls` with `onTranscript`, `busy`, `reply`; `speakReply`,
   `stopSpeaking`, `useSpeaking`) is mounted in Ask's composer; the assistant dock reuses AskPanel, so it has it too.
5. **Settings:** `voice.json` in Fusion's home (`voice`, `rate` 0.5–2, `mode` `push-to-talk`|`hands-free`,
   `speak_replies`, `language`, `engine` `fusion`|`browser`); `GET /api/voice`, `PUT /api/voice/settings`,
   `GET /api/voice/voices` (id, name, language, quality). Settings › Voice has the voice picker and Try the voice.
6. **Desktop:** `desktop/src-tauri/Info.plist` gains `NSMicrophoneUsageDescription`; wry grants the page's
   microphone request.

**Consequences:** no new runtime or model download (the speech model is the transcription's; voices are the
system's). No voice traits are inferred (non-negotiable 6). Without a speech model the microphone is off and says
why. The `voice.json` keys and route names are new names saved settings carry: one-way doors picked by the thread,
owner to confirm. Not yet: streaming partial words while you talk, Windows SAPI and Linux voices in Fusion itself,
wake word.

## ADR-129: An assistant on every page that can do any action, from one action registry, with permission modes

**Date:** 2026-12-15 · **Status:** accepted (the owner asked for "any action in the application done by an AI", a chat
on every page, PII and secrets tools, and on the same day reframed Fusion as agent-first, "Agentic AI Factory", with
Claude Code-style permissions: ask for everything, autopilot, allow everything)

**Context:** Ask (ADR-110) has a research loop with tools over the archive and a sandboxed shell whose CLIs are made
from the tool specs. The rest of the app (datasets, fine-tuning, flows, people, settings, machines) was only reachable
by clicking. Writing a tool per feature by hand would never keep up, and every new page would need one.

**Decision:**
1. **One registry, crate `fusion-actions`.** `registry::ACTIONS` names about 110 actions by area, each one line:
   name, method, route, params (a short DSL: `q! per_page:integer`), risk and, where one exists, the action that
   undoes it. `routes.json`, written by `rust/tools/actions_routes.py` (a `--check` gate), lists every route the web
   app calls or a module declares in `ROUTES` (726 today); two generic tools, `fusion_routes` (find routes by words)
   and `fusion_api` (call one), reach all of them, so a new page's routes become tools with no line of their own.
2. **Calls go through the app itself,** in process, through the same router, guard, jobs, budgets and cost layer
   (ADR-112) a click goes through, marked `X-Fusion-Agent: assistant`. A fixed list keeps the AI away from what
   grants power: permissions and approvals, budgets and grants, letting code run, sign-in, tokens, secrets and keys,
   usage statistics and the assistant's own settings.
3. **Risk and modes.** Each call is read, local (this computer's files), change, destructive or paid. Modes
   (`assistant.json`): *Ask for everything*; *Autopilot* (default: reads and changes run, local files, deleting and
   sending ask); *Allow everything* (only paid steps still ask). Asking shows a card in the chat: Allow once, Allow in
   this conversation, Don't allow (with a note the AI reads). Paid steps can't be allowed for a whole conversation.
   Unanswered questions end after 30 minutes as "not allowed".
4. **Steps are logged** (`assistant-steps.jsonl`) with their undo; the chat shows each step with Undo where the
   registry names an undo action.
5. **The chat** is Ask's (chats, storage, export) with `assistant: true` kept on the conversation, docked on every page
   (⌘I / Ctrl+I), open to a full page at `/ask?chat=`.
6. **PII and secrets:** `fusion_datasets::secrets` (20 local rules for keys and tokens, placeholders left alone) joins
   the masker's finders; nodes `text.pii`, `text.secrets`, `text.redact`; routes `POST /api/pii/find`,
   `/api/pii/mask`, `/api/pii/credentials`; actions `pii_find`, `pii_mask`, `secrets_find`. Spans give places and
   types, never the details.

**Consequences:** any feature with a route is usable by the assistant on the day it ships; adding a curated action is
one line. One-way doors: the action names (the AI and saved chats name them), the node kinds `text.pii`,
`text.secrets`, `text.redact`, the mode words `ask`, `autopilot`, `everything`, and the files `assistant.json` and
`assistant-steps.jsonl`. Not yet: multi-step plans shown before they run, assistant questions on the Approvals page
and Telegram, a local NER model for names the graph doesn't know (graph names act as NER today).

**Amended 2026-12-15 (part 2):** (1) `show_plan`: before work of three or more changing steps the assistant shows
its plan; *Run it all* allows the plan's steps for the conversation (never paid ones), *Step by step* leaves them
to the mode, *Don't do it* stops; in Allow everything it's only shown. (2) Every question is also an approval no
flow waits on (`flow: "assistant"`, item 0, ADR-109's kind), so the Approvals page and Telegram show it; the first
answer wins and an answer there allows once. (3) The chat's sandbox gets `/fusion/tools/<tool>.json` per tool and
`fusion search <words>` (openai/mcpfs's layout, without the dependency). (4) `text.pii` and `text.redact` take
`model_names`: the model Settings › AI names (local by default) finds names the graph doesn't know (people,
places, organisations), masked with the rule `model`. One-way doors: the tool name `show_plan`, the param
`model_names`, the approval flow name `assistant`.

## ADR-132: Facts, questions and OCR in other languages and scripts, with local models

**Date:** 2026-12-15 · **Status:** accepted (the feature audit's two gaps; the owner asked on 2026-12-15 to "get all
remaining items complete"; the owner works in Urdu and Punjabi)

**Context:** facts and questions (ADR-118) used two English models and skipped every other passage; Roman Urdu
recordings without a translation got nothing. OCR (ADR-046) used ocrs, which reads Latin letters only: Urdu on a
picture or a scan came out as junk. Every language now has a BCP-47 tag (ADR-121). No released question-writing model
covers Urdu (lmqg's and mT5 ones cover other languages, and the multilingual mT5-base one has no licence); Fusion's
own chat model (Qwen2.5-1.5B-Instruct, Apache-2.0, already pinned and run in the binary as the `fusion`
AI provider, ADR-105) writes in Urdu, Roman Urdu, Hindi and Arabic. PaddleOCR publishes PP-OCRv5 mobile recognisers per script
as ONNX (Apache-2.0), 8 to 17 MB each, which rten (ocrs's runtime, pure Rust) runs.

**Decision:**
1. **Facts and questions by passage language.** Each passage is read in its own language
   (`fusion_facts::make::passage_language`): English text (the English check) by the English models; any other
   language found by `fusion_reads::lang::detect`, else the resource's own `language`, by the many-languages models
   (`Family::Many`). Text whose language can't be told isn't read. A resource with both is read by both; each item
   records the models that made it. Resources with only English passages keep their digest, so they aren't read again.
2. **The many-languages models:** for each sentence Fusion's own model writes questions with their answers (`Q:`/`A:`
   lines) at temperature 0, shown two worked examples in the sentence's script first (Urdu, Roman Urdu, Hindi, else
   English; the 1.5B model follows examples far better than instructions in Urdu); answers must be words of the
   sentence, a question that contains its answer is dropped, the script's question mark is added when missing, and
   the reader must be at least 0.5 sure (`MANY_SURE`). Every question is
   checked as before (same answer, F1 ≥ 0.5) by `deepset/xlm-roberta-base-squad2` (CC-BY-4.0, 100 languages),
   pinned to `a5fab99` with size and SHA-256, its tokenizer from `FacebookAI/xlm-roberta-base@e73636d`; 1.1 GB, in
   the `qa` model cache. Sentences end at `۔ ؟ । 。` too, and `text::worth_any` picks them in any language.
3. **OCR in other scripts.** ocrs still finds the lines. Each line is also read by the PP-OCRv5 mobile recogniser of
   every script asked for (`fusion_vision::scripts`: arabic, devanagari, cyrillic, greek, korean, thai, tamil, telugu,
   chinese), each pinned to a Hugging Face revision of PaddlePaddle's `*_PP-OCRv5_mobile_rec_onnx` with the ONNX file's
   and `inference.yml`'s (its character list) size and SHA-256, downloaded on first use into
   `<home>/models/ocr-scripts/`. The surest reading (mean character probability ≥ 0.75) with at least 60% of its letters
   in its own script wins; else ocrs's Latin reading stays. Right-to-left output is put back in reading order
   (PaddleOCR's `pred_reverse`), and Arabic-script text with Persian or Urdu letters gets their kaf and yeh.
4. **The `scripts` parameter** on `image.ocr` and `doc.ocr`: `auto` (default: Arabic script, and the script of the
   resource's `language` fact), `latin`, `all`, or script ids separated by commas. The step versions are unchanged
   (`image.ocr@1`, `doc.ocr@1`): saved results stay; files read before are read in other scripts when their flow
   runs again.

**Consequences:** Urdu in Naskh, Hindi and mixed Latin/Urdu lines are read (checked on rendered pages, real models);
Nastaliq Urdu is read poorly by a model trained mostly on Naskh, and Gurmukhi has no PP-OCRv5 recogniser. Each line
costs one more small model run per script (auto: one). Non-English facts need 2.2 GB of models once, and Fusion's
own model is slower than T5 (a few seconds a question on a CPU). The `scripts` name and its values are carried by
saved flows (a one-way door, named here); the many-languages models' ids appear in lineage. Later: a Nastaliq
recogniser, Gurmukhi, Apple Vision on the Mac.

## ADR-133: Transcribe the rest of partly transcribed recordings (`--fill-gaps`)

**Date:** 2026-12-15 · **Status:** accepted (the owner asked on 2026-12-15: recordings transcribed only where a
voiceprint matched had no way to get their missing parts transcribed)

**Context:** with `only_known_voices` and a collection's "transcribe only these voices" rule, or a "leave these
voices out" rule, a run mutes the other speakers' turns before whisper and keeps only the kept speakers' lines. The
result's `settings.voice_rules` says so (`applied`, `lines_left_out`) and the recording shows a badge. "Transcribe
again" ran the same rules again, so the parts stayed out, and a full re-run would have replaced the lines the owner
had corrected.

**Decision:**
1. **`fusion run --fill-gaps`** (implies `--overwrite`; `--partial` adds every partly transcribed recording in the
   catalogue). For each file: no voice rules, no language probe or deferral, no partial file, no reuse of parts heard
   before. The catalogue's lines' times (original clock) are mapped onto the prepared audio and muted (a copy in the
   run's temp folder, never the recording), so whisper hears only what no line covers. A new line mostly (≥ 50 %)
   inside an old line's time is dropped. Speakers come from the catalogue's `turns` (same labels as the old lines);
   only a recording without turns gets voiceprints made and kept.
2. **Merge, never replace** (`fusion_reads::gaps::merge`): a version "Before transcribing the rest" is kept first
   (and "As transcribed" when there's none yet), then the new lines are slotted in by start time; the old lines keep
   their text, speaker, language and translation, and every table that points at a line by number moves with it
   (`edits`, `line_scores`, `line_tags`, `notes`, `highlights` `idx0`/`idx1`, `kg_evidence`, `kg_claims`). Then
   `results.transcript` and the files next to the recording are rewritten from the catalogue.
3. **Partly transcribed** = `results.kind = 'ok'`, `voice_rules.applied` not empty or `lines_left_out > 0`, and no
   `settings.filled_gaps` (`{at, lines_added}`, written after a fill, also when nothing new was said). Search term
   `is:partial`, rule field `partial`, `GET /api/files/partial`, the "Transcribed in part" badge.
4. **Where:** `POST /api/files/{id}/transcribe-rest`, `POST /api/files/transcribe-rest` (`{ids}` or `{all: true}`),
   the reprocess action `rest` (so any batch target: picked rows, a whole search, a collection), one background job
   each. Web: the recording page's button and Reprocess menu, the table's "Transcribe the rest" bar action, a notice
   on Search with "Transcribe the rest of all". MCP: `partial_recordings` (read) and `transcribe_rest`, which only the
   owner's own MCP token gets (`Access.owner`; no OAuth app may start work on the recordings). Assistant actions
   `partial_recordings`, `transcribe_rest`, `transcribe_rest_many`.
5. **A fill that fails or finds nothing changes nothing:** its errors are the run's outcome only; the result row,
   the `.skipped` marker and the lines stay as they were.

**Consequences:** the names `fill_gaps`/`--fill-gaps`, `--partial`, `filled_gaps`, `is:partial` and the reprocess
action `rest` are kept from now on. New lines get no translation until the recording is translated again. Dataset
rows made from a recording's lines keep the line numbers they were made from (the datasets database isn't moved).

## ADR-134: Fusion's own GPU steps on another machine: `run_on` on `asr.whisper`, `step.*` on the node link, Lambda GPU pools

**Date:** 2026-12-26. **Status:** accepted (the feature audit's row "Rented pools / EC2 node"; the owner: merge without asking).

**Context.** Pools (ADR-109) ran sandboxes only, and a sandbox can't use a GPU. A rented machine has no catalogue, so a
flow's step can't simply run there. The owner ruled AWS's GPUs out. The one built-in step of class Gpu is `asr.whisper`.

**Decision.**
1. **A step travels as an order, not as a flow.** `fusion_sandbox::native`: a `Task` (kind, version, params, files
   by name) goes out, a JSON answer comes back. A step that can travel is one line in `fusion_steps::away::JOBS` and a
   function that works from the order alone. The engine, the memo and the writing stay here.
2. **Same road as sandboxes.** The node link, mesh and private addresses only, `serve_nodes` as the switch. Messages
   `step.hello|have|put|run|wait|done`. Files go by fingerprint. A recording's sound gets a fingerprint salted per
   run and is deleted after it; the model is kept. The link is dialled again up to 3 times and the run goes on; the far
   side gives up work nobody asked after for 180 s. One order at a time per machine. A rented machine may never send
   `step.*`.
3. **Default is here.** `run_on` defaults to `""` and stays out of the memo key then, so flows and kept results are
   unchanged. The sandboxes' default place doesn't move steps: sound leaves this computer only when a node says so.
4. **Pools.** `Pools::acquire_step(pool, what, kind)`: own nodes that report a GPU for the step first (when
   `own_first`), then a rented machine. Only a machine its provider took back earns another try (`POOL_TRIES`).
   Lanes `remote:pool:*` take as many runs as the io lanes, since the pool itself decides what runs at once.
5. **GPUs come from Lambda.** `plugin.lambda.machine` in the lambda plugin (0.2.0): price and capacity from the API,
   instances tagged with the pool, no spot. Lambda doesn't say a powered-off instance stops costing money, so the
   machine must end itself through the API at its hour limit: `end_itself` is required, and it puts the API key on
   the machine. The check refuses when the firewall rules don't let in TCP 8790 and UDP 4242. RunPod pods are left out:
   containers with no UDP, which the mesh needs.
6. **The build.** Release builds have no CUDA. `make linux-gpu` packs one for the pool's `binary_url`. A rented machine
   with a graphics card and a CPU-only build is refused with that advice, so nobody pays for a GPU that isn't used.

**One-way doors:** `run_on` on `asr.whisper` (`""`, `here`, `node:<id>`, `pool:<id>`), the schema format `step-place`
with `x-step`, `step.*` and the hello fields `steps` and `steps_device`, `plugin.lambda.machine`, the lambda settings
`machine_region` and `machine_firewall`.

**Consequences:** tested over a real node link on loopback, with pretend pools and a stand-in Lambda API. Never run on a
real GPU or a paid machine. Transcription outside flows still uses the nodes as before.

## ADR-135: Google's MediaPipe models run on the ONNX Runtime Fusion already has, converted in Rust

**Date:** 2026-12-26. **Status:** accepted (the owner: "We need all of these features", of Google's MediaPipe guides).

**Context.** The guides' models come as LiteRT (`.tflite`) files and `.task` or `.litertlm` bundles, made for Google's
own C++ runtime. Shipping that runtime would add a second engine beside ONNX Runtime, on every platform. Most models
have no official ONNX export, and exports by others differ from Google's.

**Decision.**
1. **Google's own files, converted here.** `rust/litert` (fusion-litert, no dependencies) reads a `.tflite` graph or a
   bundle's part and writes the same graph as ONNX bytes in memory, which the one ONNX Runtime runs. The files are
   downloaded as Google publishes them, pinned by commit, size and SHA-256, under ids that start with `mp-`.
2. **Weights stay as small as they came.** 4 and 8-bit weights become `MatMulNBits` or `DequantizeLinear`, half-size
   floats stay so; sparse ones are filled in.
3. **What surrounds the models is ours**, written from the guides and checked against the results Google publishes for
   its own test pictures: `fusion_images::mediapipe` (hands, face, body, cut-outs, classes, following),
   `fusion_ml::yamnet`, `slm`, `spm`, `sentiment`. Not Google's one-person holistic bundle: `image.whole_body` puts the
   body, hands and face models together, for everyone in the picture.
4. **They join, they don't replace.** YOLOX stays the detector unless another is picked (`image.detect` gained `model`
   with no default, so kept results stay valid), SFace and YuNet stay the ones that match faces to people, VADER stays
   the tone of a text. The new workflows (`picture-detail`, `video-follow`, `sound-classes`) run by hand.
5. **No traits.** The face's 51 movements are given only when asked for, as shapes for an avatar, and never named as a
   mood. YAMNet's laughter, crying, sighs and child or adult voices are left out or folded into Speech and Singing.

**One-way doors:** the node ids `image.hands`, `image.face_boxes`, `image.face_mesh`, `image.pose3d`,
`image.whole_body`, `image.classify`, `image.look`, `image.cutout`, `image.touch`, `image.background`,
`objects.follow`, `sound.classify`; `image.detect`'s `model` values `yolox`, `rf-detr`, `efficientdet`; the schema key
`x-names` (what an enum's choices are called on the canvas); `POST /api/pictures/cutout`.

**Consequences:** a new model from Google needs its entry in `models.rs` and, if it uses an operation not met before,
that operation in `rust/litert/src/convert.rs`, which says which one is missing.

## ADR-136: One search over everything, and decisions, with EmbeddingGemma 2 and Laya

**Date:** 2026-12-26. **Status:** accepted (as ADR-135).

**Context.** The guides for the semantic retriever, the universal embedder and the decision maker. Fusion searched
words, passages, pictures (CLIP), scenes and sounds (CLAP) each on its own, and asked a chat model for every judgement.

**Decision.**
1. **EmbeddingGemma 2 also sees and hears.** `media.embed` keeps what a picture, a stretch of a video's keyframes or half
   a minute of sound means, beside the passages, in the same vector space (`fusion_reads::rag_media`). The workflow
   `meaning` fills it and runs by hand: reading a whole library takes hours, and nobody asked for that by updating.
2. **Answers come in groups** (recordings, files, pictures, videos, sounds). How close words are to a picture and to a
   passage are not the same measure, so one ranked list would put one kind always last. Dates, tags and collection
   narrow all of them.
3. **CLIP and CLAP stay** for the searches and tags built on them.
4. **Decisions:** `decide.choice`, `decide.yes_no`, `decide.score`. Laya (many languages) reads texts, its results
   within 0.0015 of Google's own on their 201 test rows; EmbeddingGemma 2 compares pictures and sounds with the
   answers, and a few examples of each answer fit a small classifier on the spot. Nothing is trained or kept.
5. Laya is the text model; GLiNER2.5-Decide, the guide's alternative for the same three questions, isn't built in.

**One-way doors:** the node ids `media.embed`, `search.everything`, `decide.choice`, `decide.yes_no`, `decide.score`, the
workflow id `meaning`; `GET` and `POST /api/search/everything`, `POST /api/decide` (questions as Google's Decision Maker
or a JSON schema writes them); the MCP tools `search_everything` and `decide`; the derivative kind `decision` (one for
each node, under its name).

## ADR-137: Proofreading, summaries and tone from small local models

**Date:** 2026-12-26. **Status:** accepted (as ADR-135).

**Context.** The guides' text tasks: proofread, summarise, classify. Fusion does the first two with whatever model
Settings › AI names; with none set up they didn't work.

**Decision.** `text.proofread` and `text.summarise` run Google's 200-million-weight models (118 MB each, Gemma Terms of
Use) with no AI set up; the LLM steps stay for other languages and own instructions. English only: a text in another
language comes out as it was, with a note. Proofreading goes line by line, at most 256 pieces at once, and an answer
much shorter or longer than its line is thrown away. A long text is summarised in parts, then the summaries.
`text.sentiment` gained `model` (`words` or `mobilebert`, no default, so kept results stay valid). Google's
average-of-words classifier is left out: MobileBERT does the same better.

**One-way doors:** the ids `text.proofread` and `text.summarise`, their outputs (`text`, `changes`, `pieces`, `note`;
`summary`, `points`, `note`), the derivative and text kind `summary`.

**Amended 2026-12-26, speech.** `text.speak` reads text aloud with Kokoro (Apache-2.0) and `asr.parakeet` transcribes with
Parakeet TDT 0.6b v3 (CC-BY-4.0), both through the sherpa-onnx already in Fusion. whisper stays what transcribes
recordings: Parakeet knows 25 European languages and none of the owner's others. Voice chat can speak with Kokoro
(`voice.json` `engine: "kokoro"`), on every system, when picked. Kokoro's usual English front end (espeak-ng) is GPL and
needs data files, so `fusion_ml::speech` has its own: the model's pronouncing dictionary, numbers in words, and
letter-to-sound rules for names. For Hindi, whose spelling says nearly everything, rules drop the vowels nobody says
(`fusion_ml::hindi`); for Japanese, `fusion_ml::japanese` reads MeCab's IPA dictionary (13 MB, downloaded once) to know
how kanji are read. French, German, Spanish, Italian, Portuguese and Dutch, and eight more English voices, are Pocket
TTS's (Kyutai, CC BY 4.0), written on candle (`fusion_candle::pocket`) and read from the file Google publishes for
MediaPipe: only the byte ranges a voice needs are downloaded (about 125 MB a language, of 760), each with its SHA-256.
It has the fixed voices only: Fusion doesn't copy a voice from a recording. Phonon, a smaller English-only model, is not
needed beside these. One-way doors: the ids `text.speak` and `asr.parakeet`, their
outputs (`speech`, `note`; `transcript`), the derivative kind `speech`, the voice names.

## ADR-138: A dictionary, a clipboard history, and a Mac keyboard over the archive

**Date:** 2026-12-26. **Status:** accepted (the owner chose pictures as separate files on 2026-12-26).

**Context.** The owner asked for a keyboard on the Mac that searches, uses and builds a custom dictionary and content
from the archive, then for a clipboard history like Paste's (forbidden apps, limits or none; theirs passed 11 GB in
Paste's one database), as much of it in Rust as possible, and no paid Apple account.

**Decision.**
1. **One small crate for every keyboard.** `rust/dictionary` (serde only: an iPhone keyboard gets about 50 MB) holds the
   entries (`<home>/dictionary.json`: word or snippet, text, shortcut, note), their ranking, what changed since a
   cursor (deletes stay as marks; the newest edit wins), and what each key does (`typing`). `;;` searches.
2. **Routes** `/api/dictionary…` (entries, changes, push, archive lines, ideas) and `/api/clips…`. The assistant and the AI
   tools may use the dictionary, never the clips (`never()` in rust/actions).
3. **Clips** (`rust/clips`, `<home>/clips/`): texts up to 64 KB and an FTS5 index in `clips.db`; pictures and longer texts
   as files named by their SHA-256. Measured with 520,000 invented clips (11 GB): search 1 to 4 ms, opening 1 to 4 ms.
   With the pictures inside the database, deleting half took 41 s and gave no space back until an 80 s compaction.
   Off until turned on; not in backups; secrets, forbidden apps and what an app marks as secret or passing are left out.
4. **Fusion.app watches and inserts** (`desktop/src-tauri/src/clipboard.rs`), since only a desktop program can. A short line
   is typed as key events, the rest pasted with the old clipboard put back, and only into the app that was in front.
5. **The Mac keyboard** (`desktop/keyboard`) is an input method in Rust over InputMethodKit. macOS wants it as an app of
   its own in `~/Library/Input Methods`, so Fusion.app carries it and copies it there when asked: the one program that
   lives outside the app, by macOS's rule. It reads `dictionary.json` itself and asks Fusion's API for the rest.

**One-way doors:** `dictionary.json`'s fields, `clips/` (layout and `clips.db`), `clips.json`, the bundle id
`local.fusion.inputmethod.Keyboard` (macOS remembers input sources by it), `;;`.

**Consequences:** the keyboard uses the last Latin layout; other scripts go through Quick Search. macOS asks for
Accessibility once, and again after a rebuild signed ad-hoc (`make signing` avoids that).

**Amended 2026-12-28 (the owner: "we do need it to capture regardless").**
6. **A pause of its own.** `clips.json` gains `until` (0: not paused, -1: until resumed, else the time it ends) and `since`:
   nothing copied before `since` is kept. A pause that ends, a resume and turning the history on move it, so what was
   copied meanwhile stays out even when it's still on the clipboard. The watcher says when it looked at each copy.
7. **While Fusion is closed**, the same Fusion.app with `--clipboard` watches: no window, no server, no models. A
   LaunchAgent, `local.fusion.clipboard`, starts it at login, and it's there only while the history is on and `closed` is
   (`clips.json`, on by default). It removes itself when either is off or the app is gone. One lock (`clips.watching`) says
   who watches, so nothing is saved twice; Fusion.app has it while it's open. `clips.helper` says that the part runs.
8. **It keeps nothing itself.** Each copy goes to `fusion clips take` by a pipe, which has the same rules and the key of a
   locked archive, and ends. It takes a turn on `databases.turn`, which locking the databases and going back to an older
   copy take alone. Pictures copied meanwhile are listed in `clips/to-read` until Fusion has read their words.
9. Pictures and long texts are written through `fusion_crypt::door` (ADR-150, 10).

**One-way doors (added):** `clips.json`'s `closed`, `until` and `since`; `local.fusion.clipboard`; `clips.watching`,
`clips.helper`, `databases.turn`. An older Fusion passes over the new fields and keeps no pause.

## ADR-139: Fusion on iPhone and iPad: an app and a keyboard in Rust, paired phones, `/phone/v1`

**Date:** 2026-12-26. **Status:** accepted (the owner asked for iPad and iPhone apps "with Custom Keyboards" that use the
archive "via icloud sync or cloudflared tunnel and nebula", "most if not all in rust", sideloaded for now; iCloud
waits for the owner to say what it should carry).

**Context.** A keyboard extension gets about 50 MB, may be opened at any moment without a network, and can't run
Fusion. The owner has a free Apple account: it allows app groups and shared keychains, and forbids iCloud, VPN
extensions and associated domains (Apple's capability table, read 2026-12-26). The tunnel exposed the MCP server and
webhooks only.

**Decision.**
1. **The dictionary travels, the archive doesn't.** The device keeps the whole dictionary (`rust/dictionary`, ADR-138,
   the same code and file as Fusion's) and syncs it by its change feed. Archive lines and clips are asked for. The 50
   newest clips' text is kept too, only while the device may have clips.
2. **`rust/phone` is everything but the drawing:** pairing link, client (each address in turn; a refused token ends the
   pairing, an unreachable one tries the next), store, sync and the keyboard's logic. Plain Rust, tested on any
   computer. `ios/` is UIKit through objc2, plus two C files of one call each, because Xcode wants a `main` and iOS
   looks the keyboard's class up before Rust runs. No Swift, no code generator, no bridge.
3. **A phone has its own token,** not the API's or MCP's: `fph_` and 32 random bytes, its SHA-256 in
   `<home>/phones.json`, the token in the device's keychain (the app group's, so the keyboard reads it). Paired by a
   one-time code (10 minutes) in a QR of `fusion-phone://pair?c=CODE&a=ADDRESS…`. Unpairing ends it at once.
4. **Eight calls and no more** under `/phone/v1/`: `pair`, `hello`, `me` (leave), `changes`, `push`, `archive`, `clips`,
   `clip`. The last five hand over to the dictionary's and clips' own routes. They answer on the API's port (for the
   mesh) and through the tunnel (the MCP server hands them over, as it does webhooks). Clips are off for each phone
   until turned on in Settings › iPhone and iPad (`GET /api/phones`, `POST|DELETE /api/phones/pair`,
   `PATCH|DELETE /api/phones/{id}`). No agent may call `/api/phones`: the list carries the pairing code.
5. **Tunnel first, then mesh.** HTTPS everywhere but the mesh's own addresses, which are encrypted by Nebula (App
   Transport Security allows plain HTTP to 10.73.0.0/16 only, which needs iOS 17). Redirects are refused, so a token
   can't be carried elsewhere. A quick tunnel's address changes: the page says so.
6. **The keyboard sends only a search's words.** Not what's typed. Without Full Access it types and suggests from the
   dictionary on the device, reading only.
7. **Unpaired from the computer, the device keeps its dictionary** (words added offline aren't lost) and loses its
   account and clips; unpaired on the device, it loses everything.

**One-way doors:** `phones.json`, `/phone/v1/` and its eight calls, the `fph_` prefix, the scheme `fusion-phone`.

**Consequences:** checked by unit tests, the phone's own code against a real Fusion (`rust/tools/phone_e2e.py`) and type-checking for iOS (`rust/tools/ioscheck/check.sh`); never built with
Xcode or run on a simulator or a device, which needs a Mac. A free account's signature lasts 7 days (`make iphone`
renews it). The app's ids carry the owner's team, so another account's build is another app. Letters are English
QWERTY. iCloud and a paid account's Nebula inside the app would each be a later decision.

## ADR-140: The whole app through the Cloudflare tunnel, behind a sign-in we don't build

**Date:** 2026-12-27. **Status:** accepted (the owner: "allow exposing the app via cloudflared tunnel but in that case
we must have authentication which we should not build rather use oauth yet still allow someone who knows nothing about
auth use basic auth on app"). Amends ADR-022, whose tunnel carried the MCP server alone.

**Context.** The tunnel's origin is the MCP server's port, with webhooks (ADR-062) and paired phones (ADR-139) handed
to the app. The app's own check is one token meant for this computer. A quick tunnel's name changes at every start,
and an OAuth provider returns only to an address it was told.

**Decision.**
1. **One tunnel, one hostname.** `/mcp`, `/oauth/…`, webhooks and phones answer as before, with their own checks.
   Everything else at a tunnel's hostname is the app's, only when the owner opened it, and only through
   `rust/mcp/src/signin.rs`. No second tunnel, port or program. The server runs for the app alone too: with the MCP
   server off, `/mcp` answers 404.
2. **OAuth is the providers' and the crates'.** Google or any OpenID Connect issuer by `openidconnect` (discovery, PKCE,
   state, nonce, the ID token's signature), GitHub by `oauth2`. Fusion's part is the owner's list: addresses the
   provider has verified, or an account's id. It works on the owner's own hostname only.
3. **"Basic auth" is a username and password on a sign-in page,** not HTTP Basic: a browser sends Basic's password with every
   request and has no way to sign out, a password manager fills it badly, and its header is the one MCP uses. The
   hash is Argon2id's (`argon2`), at least 12 characters, tries limited, and Fusion can make one. It works on any tunnel.
4. **No way to sign in, no app.** It's refused when saved and looked at again at every request; settings that can't
   be read keep it closed.
5. **A session is not the app's token.** A `__Host-` cookie, its SHA-256 on disk, 30 days, 7 unused, listed in
   Settings and ended there; any change to who may sign in ends them all. The gateway drops the caller's
   credentials and forwarding headers and calls the app in process with `web.token`, which never goes out.
6. **The door is changed from inside.** Through the tunnel nobody can change who may sign in, the tunnel's or MCP's
   settings, or read the MCP token. No AI may call `/api/remote-app`.
7. **No shared cache.** Cloudflare caches by file extension what an origin calls public. Every answer through the
   tunnel is `private`, with `CDN-Cache-Control: no-store`.
8. **Our own way from the edge to the server** (`rust/mcp/src/proxy.rs`), in place of cloudflare-quick-tunnel's, which
   mishandled chunked answers, 304 and HEAD: harmless for MCP's small JSON, not for event streams and media.

**Not chosen:** cloudflared's e-mail PIN for quick tunnels (`--allowed-mail`, September 2026): it stands in front of the
whole hostname, so MCP clients, webhooks and phones would be stopped, and the origin gets nothing it can check.
Cloudflare Access in front: the same, and it needs an account; as an OpenID provider it works here. Passkeys: a later
addition beside the password if wanted.

**One-way doors:** `/signin/callback` (the address people give their provider), `remote-app.json`,
`remote-app-sessions.json`, the secrets `remote_app_password_hash` and `remote_app_client_secret`, `/api/remote-app`,
and the id forms `google:`, `github:`, `oidc:`.

**Consequences:** whoever signs in can do what the owner can, but for point 6. Cloudflare ends the TLS and could see the
traffic; the mesh stays the private route. IIIF and public links need the sign-in through the tunnel. Quick tunnels
aren't made for event streams, so live progress may lag there. Tested against stand-ins
(`rust/mcp/tests/signin_http.rs`, `rust/tools/remote_app_e2e.py`), not against a real tunnel, Google or GitHub.

## ADR-141: Search like Google: one list over every kind of file, an AI answer beside it, web results from the owner's SearXNG

**Date:** 2026-12-27. **Status:** accepted (the owner: "We should also allow searching like google and google advance
search and search tools like interface and features including ai answers", then "just integrate with public instance yet
allowing custom endpoint").

**Context.** Search was several searches: recordings by words, files by words, everything by meaning in separate groups.
The pages are being redesigned from a mockup the owner picks, so this is the part under them.

**Decision.**
1. **Google's operators join the language there is** (`rust/reads/src/rules.rs`), not a second one: every operator becomes
   a rule, so saved searches, smart collections and the Search page's box read them too. `site:` with no dot in it stays a
   field of the owner's own.
2. **One ranked list** (`rust/steps/src/finder`), amending ADR-136's "groups are never merged": what the words find and
   what meaning finds are merged by their places in each list (reciprocal rank fusion, 60), never by their scores, which
   don't compare. Meaning counts half, and a file with the words in its title goes up. `/api/search/everything` keeps its
   groups.
3. **The answer never holds up the results.** Its own route, streamed. It's written by the model questions use when that's
   on this computer or network, else Fusion's own; one online only when picked for this. The model has no tools, is told
   the files are material and not instructions, and a number that names no source is taken out. Only questions get one by
   themselves.
4. **Web results come from one SearXNG address the owner gives, off at first.** No public server is built in: of the 78
   listed on 27 Dec 2026 none let an app search. Only the typed words and the web's operators go out. Fusion doesn't read
   DuckDuckGo's or Google's result pages for this; it links to them.

**One-way doors:** the operators' names (`intitle`, `allintitle`, `intext`, `allintext`, `inurl`, `allinurl`, `site`,
`filetype`, `AROUND`, `type`, `tag`, `person`, `sender`, `recipient`, `subject`, `related`), as saved searches keep them;
`GET /api/search/{all,language,compose,complete,answer,web}`; in `ask.json` `search.{web,answers,model}` and
`web.searxng.user`; the secret `searxng_password`; the actions `search_all` and `answer_search`.

**Consequences:** the settings for answers and web results have no page yet: they come with the search page. Tested by
the crates' own tests and `rust/tools/search_e2e.py` (stand-ins for the model and the web server).

## ADR-142: The iPhone and iPad app opens the library: more calls, a switch for each, screens as data

**Date:** 2026-12-27. **Status:** accepted (the owner approved the redesign's mockups, phone screens included: "Looks
good go ahead and lets get these done"). Widens ADR-139's "eight calls and no more".

**Context.** The approved phone screens (Home, Library, Capture, People, More) show the whole library, play recordings,
add files and answer what waits. A phone could ask for eight things, all for its keyboard. The web app through the
tunnel (ADR-140) needs a sign-in in a browser and can't record in the background or keep a file until it's sent.

**Decision.**
1. **A list, not a door.** `PASSED` in `rust/app/src/phones.rs` names each call, the one route of the app's that answers
   it and what the phone must be allowed. Nothing else is reachable with a phone's token. The app answers in its own
   process, so a phone sees what the web app sees and no route is written twice.
2. **Three switches for each phone:** `library` (search and open), `change` (add, name faces, approve) and `clips`.
   Library and change are on for a phone paired from now on, off for one paired before: what an earlier pairing allowed
   doesn't grow by itself. Clips stay off until turned on.
3. **Files come in pieces** (`POST /phone/v1/add`, 8 MB each from the app, 16 MB at most): a tunnel takes 100 MB in one
   request. They're kept in `<home>/from-devices/<day>/` under a name made safe, then taken in like any other file. The
   phone keeps its copy until the last piece is answered.
4. **The player's cookie.** iOS's player fetches a recording by itself and sends cookies, not our header, so `sound` and
   `file` take the token as the cookie `fusion_phone` too; both only read.
5. **Small pictures** (`small=1`, 480 pixels at most) are made on the computer when asked for, so a list of photos
   doesn't cross the tunnel whole.
6. **A screen is data.** `rust/phone/src/screens.rs` turns Fusion's answers into a `Page` of blocks, tested on any
   computer against a real Fusion; `ios/` draws blocks. The same page makes an iPhone's and an iPad's.
7. **A phone belongs to the space it was paired in.** While another is open, its calls answer 409 and say which to open.

**One-way doors:** the calls' names in `PASSED` and `add`, `library` and `change` in `phones.json`, the folder
`from-devices`, the cookie's name.

**Consequences:** a lost, unlocked phone shows the library until it's unpaired (Settings › iPhone and iPad), which is why
each phone has its own switches. Sending stops when iOS suspends the app and goes on when it's opened. The assistant,
Teach, Automate and Settings open in the browser. Not run on a device yet.

**Amended 2026-12-27: a phone does what the web app does with a recording, what waits and how things are put in order.**
The owner: "we don't want to lose any of those features, and I mean including in the UI". `PASSED` grows by the calls
that read along, fix and share a recording, answer everything on To review, and keep homes, collections, tags, kinds,
people and catch-ups; reads need `library`, all else `change`. Still no call that reaches settings, sign-in, workflows,
plugins or files outside the library: those pages open as Fusion's own web pages in Safari's view inside the app
(SFSafariViewController), behind ADR-140's sign-in, which the app never sees. `rust/phone/src/places.rs` lists every
page, and a test fails when the web app's list (`web/src/shell/places.ts`, `web/src/settings/topics.ts`) has one it
doesn't. A phone somebody else holds could now rename, merge and delete a collection or a home too, each of which can be
undone or keeps the files; the answer stays the same: unpair it, or turn off `change`.
Share to Fusion is an extension of its own (`$(FUSION_ID).share`, class `FusionShare`), with the app's folder and
keychain, the way the keyboard is; background sending is the task `$(FUSION_ID).send`. Both names stay.

**Amended 2026-12-27: sending and looking up from anywhere on an iPhone and iPad.** The owner: "integrate sharekit
action kit ... as well as finder extension on ios and mac ... such as sending anything to fusion". Search in Fusion is an
extension too (`$(FUSION_ID).look`, class `FusionLook`): the app's own screens over another app. What goes with a sent
thing (note, people, tags, a collection: ADR-152's four, in its words) is asked for on Share's own screen after the file is
kept, so nobody waits for a form, and no third extension is needed: a free Apple account may make ten app ids in a week.
The Files app shows one folder of ours, Send to Fusion, whose files are moved to the outbox. New calls: `known` (has
Fusion this file? by its content key; needs `library`), `choices` and `with` (needs `change`). Names that stay: the
extension's id, the folder's name, and `with=` on `add`.
Documents and family (ADR-148) are answered on the phone too. `papers/{id}/show` isn't passed on: a hidden number shows
on the computer only, though a phone that may see the library can open the file it's written in.

## ADR-143: Sync between devices is sealed files in a folder they share

Status: accepted (2026-12-27; the owner asked for "The clipboard n search index data maube allow user to choose from
things", and chose "Lock with a passphrase" on a card that showed this format).

**Context.** The owner's Apple account is a free one: no iCloud entitlement, so no CloudKit and no app container. What
any app can use is iCloud Drive's folder, which moves whole files, in any order, whenever it likes. A SQLite file there
can be replaced while it's open. Apple holds iCloud Drive's keys unless Advanced Data Protection is on, and a clipboard
history can hold anything.

**Decision.**
1. **A folder, not a service.** `Fusion Sync/<device>/` in iCloud Drive, or in any folder something else keeps the same.
   Each device writes its own folder and reads the others', so no file has two writers and nothing has to be merged.
2. **Whole, sealed parts.** `key.json` (the salt and Argon2id's numbers, in the clear), `index.fsy` (the list) and
   `parts/<name>.fsy`. A part is deflated, then sealed with XChaCha20-Poly1305 under a key from the passphrase; its name
   is a keyed hash of what's in it, and the device and the name are bound into the seal. The list is written last, and a
   reader waits for a part it names that isn't there yet.
3. **Kinds of parts:** `dictionary`, `clips` (one a day), `clip-file`, `gone`, `files` (blocks of 64), `meaning` (vectors
   as int8, with the model's name). A kind or a field a reader doesn't know is passed over.
4. **Chosen, each by itself,** on each device, all off at first: dictionary, clipboard (pictures and days apart), the
   files' words (by kind; email off), their meaning. What's off is neither sent nor taken in.
5. **Others' files stay others'.** They're kept in `<home>/sync/theirs.db` and shown under the search's own results,
   never in the catalogue: they can't be played, counted, trained on or read by Ask.
6. **Clips merge into the history** by the rules of the device they arrive at (its forbidden apps, days and pictures).
   Deleting one is told to the others for a year; clearing isn't.
7. **A copied home is another device.** The list has a number; a Fusion that finds its own list further on than it left
   it takes a new id. `sync.json` and `theirs.db` aren't backed up.
8. **Only the same namespace** is shared. No AI, assistant or MCP app may call `/api/sync`.

**One-way doors:** the folder's and files' names, the `FSYN` header with its version, the key's derivation, the kinds and
their fields, `sync.json`, `sync-secret.json`, `/api/sync`.

**Consequences:** forgetting the passphrase everywhere loses only the folder's copy. A changed block of files is sent
again whole. The number, sizes and times of the parts can be seen by whoever holds the folder. The iPhone app can read
the folder later with the same crate (without its `kept` feature); an extension can't open a folder the app was given, so
the app would copy what the keyboard needs.

## ADR-144: Catch up: what people said they'd do for each other, by rules

Status: accepted (2026-12-27; the owner asked for what people would "love live and use", for social animals, and "for
masses not for one": no money for tokens). Names picked by the thread; the owner to confirm.

**Context.** Fusion knows who said what, but nobody opens an archive before calling a friend. What people forget is
small: the photos they said they'd send, the daughter's exam, that it's been two months. A large model finds these
well, but costs money or a strong computer, and a small one invents some.

**Decision.**
1. **Rules first, and enough.** `rust/catchup` finds promises, agreed requests and news in a conversation's lines with
   no model. It would rather miss one than bring up small talk. English (or the English translation), and future
   endings in Urdu, Hindi and Punjabi, in either script.
2. **Every item is a line.** It keeps the recording, line, time and quote; the page plays it.
3. **By label, not by person.** An item keeps the speaker's label in its recording, so naming, correcting or merging
   voices moves it with no work. Only what's between the owner and one other person shows.
4. **The owner decides.** Done, not a promise, never bring them up. A later "I sent them" is a hint, never a tick.
5. **AI only when pressed.** Read closer uses the model in Settings › AI, says if it's free, only adds, and drops a
   find whose words aren't in the line.
6. **Nothing goes out.** No message is written or sent. No mood, trait or score of anyone.
7. **Nothing about being in touch is stored:** the usual gap is worked out from recordings and email each time.

**One-way doors:** the catalogue extension `fusion_catchup` (tables `catchup_items`, `catchup_reads`, `catchup_people`,
their kinds `promise|news|note`, sides and states), the step `people.catch_up`, the workflow `catch-up`,
`/api/catch-up…`, the page `/catch-up`, the MCP tool `catch_up`, the usage name `catch-up`.

**Consequences:** the rules need their words kept up (`cues.rs`), and miss what's said in unusual ways. Nothing shows
until voices are named and the owner says which is theirs. Other languages wait for a translation or for Read closer.

## ADR-145: A new install suits the computer it starts on, and costs nothing

Status: accepted (2026-12-27; the owner: "what good if a person does not have money for tokens so … build for masses
not for one").

**Context.** A new install took the settings of its first user, who has a fast Mac: Whisper large-v3 (a 3.1 GB download,
about ten times slower than the recording on four cores without a graphics card), `language: en` (which goes with their
own Roman Urdu model; OpenAI's Whisper turns every other language into English with it), no limit on memory, and Settings
showing a paid AI provider with an empty key though Fusion's own free model was already doing the work.

**Decision.**
1. **`fresh.rs` seeds a home Fusion never ran in, and only that.** `language: auto`, `ai_provider: fusion`,
   `language_probe_seconds: 0` (recordings in the order they came), and by the computer: `model: light` unless whisper
   runs on a graphics chip and there are 14 GB of memory, and a memory limit of 60% (at least 2.5 GB) below 17 GB. With `light`, `workers: 1`. An
   existing home isn't read or written.
2. **`light` is several small models behind one name** (`rust/pipeline/src/light.rs`). `whisper::transcribe` hands over
   to it when the model file is `light.bin`, so transcription, the microphone, Repair and `asr.whisper` all have it:
   - `light.bin` is Whisper base in 5 bits (60 MB). It tells the language of each half minute, judged together with the
     recording around it;
   - Parakeet (ADR-137) writes down its 25 European languages, whatever is likely enough in one of them;
   - Whisper large-v3-turbo in 5 bits (574 MB) hears every other language. Whisper small was faster (0.4 against 1.2
     times the length) but got 38% of Urdu words wrong against 16%.
   It finds out which of them by itself: base takes spoken Urdu for Hindi.
   Each is downloaded the first time it's needed, pinned like every model. A set `language` skips the telling.
3. **A run sent to another machine takes the turbo file along,** since a node knows no `light`.
4. **Windows gets a release build:** `fusion-Windows-X64.zip` and `site/install.ps1`, both tried on the runner that
   makes them.

**One-way doors:** the setting's value `light` and the file name `light.bin` (kept in results as the model).

**Consequences:** nobody pays or signs up for anything. The first recording in a language outside Europe downloads
574 MB more and takes one to two times as long as it lasts. Parakeet takes no `whisper_args` and no beam. Fine-tuning from `light`
starts from its turbo file. Numbers: `docs/models.md`; measure again with
`rust/pipeline/examples/speech_bench.rs`.

## ADR-146: A model of your own is a LoRA on Fusion's own chat model, taught on this computer

Status: accepted (2026-12-27; built under the owner's "here's your chance"; the names below are the owner's to confirm).

**Context.** Fusion's aim is that someone's knowledge ends as an AI model they own. For chat models the last step
wasn't here: fine-tuning one meant uploading examples to a provider (ADR-081), whose own service closed to new jobs on
15 December, and it took six pages to get there. Fusion already runs a chat model of its own (Qwen2.5-1.5B-Instruct,
Apache 2.0, ADR-105) inside the binary.

**Decision.**
1. **Taught in the binary, on candle.** No Python, no graphics card needed. `fusion_candle::teach` trains a LoRA on the
   last layers only. The layers below never change, so each example goes through them once and what comes out is kept;
   every round after that costs only the top. Only the answers' words count towards the loss, and examples are packed
   side by side, each seeing only itself.
2. **Over the same quantized weights that answer.** What's learned fits the model as it runs, and nothing else is
   downloaded. Our own Qwen2 layers (`fusion_candle::qwen`) replace candle-transformers' for both, tested to give the
   same numbers.
3. **Facts, not rows.** A model learns facts: an answer, and the ways someone might ask for it. The AI in Settings › AI
   writes them from the files you tick, you read them, and one way to ask each is held aside.
4. **The score is on what it never saw.** The held-aside questions are asked before and after, and every answer is
   shown, the wrong ones too. Another held-aside set picks the best round, so the test stays clean.
5. **One base, many models.** `local_ai` keeps one base in memory and puts a model's weights on and off as it's asked for
   by name. Each model is an endpoint in Ask by itself, there once it's taught and gone once it's deleted. The AI
   used by background work stays the one in Settings › AI.
6. **In Ask it looks before it remembers.** The passages it learned from that a question is about are opened first
   (`mine::notes`), and with a page open the base model reads it without the learned weights: with them on, it said
   what it remembered over what the page said ("Who gave Amina the jar?": wrong with, right without). From memory it
   answers on its own page, in the test and over the API.
7. **It can leave.** `adapter_model.safetensors` and `adapter_config.json` are the PEFT layout, which other tools read.
8. **Real names stay in.** Unlike a dataset, nothing is masked: a model about your grandmother should know her name. The
   page and the downloaded README say that the file can repeat what it learned.

**One-way doors:** the folder `<home>/tune/mine/<id>/` with `model.json`, `facts.json` and the PEFT files; the model
names `mine/<id>`; the Ask endpoints `mine-<id>` (saved with conversations); `/api/mine…`; the job kind `your_model`.

**Consequences:** a new base model needs every model taught again, from the same facts. A model of 1.5 billion parameters
learns facts and turns of phrase, not judgement, and answers wrongly with confidence when asked about something near
what it learned; Ask, which reads the files as well, is the place to use it.

## ADR-147: A copy of the databases and settings before a new version changes them

**Date:** 2026-12-27. **Status:** decided.

**Context.** Migrations only add (ADR-025), and an older program opens an archive a newer one has used, which
`upgrade_e2e.py` checks. That protects against what we thought of. A mistake in a new version, a full disk or a crash
halfway could still harm the one place a person's transcripts, people and notes are, and Fusion made no copy unless the
person had set up backups.

**Decision.** `fusion_stores::before_update` runs before anything opens a database.
1. **When:** a build other than the last one used on this home (its version, and its file's size and time, since two
   builds can say the same version).
2. **What:** every SQLite database and settings file at the top of the home, `clips/clips.db`, `flows/` and `prompts/`,
   and a catalogue or config.yml kept elsewhere. Not the recordings, made files, models or search indexes (large, and
   never rewritten by an update), and never a file named for a secret, token or key.
3. **No copy, no update.** With too little room, older copies go first, never the newest. If it still doesn't fit, the
   program stops having changed nothing and says how much to free. `fusion copies skip` is the person's way past it. We
   chose stopping over starting with a warning: a disk that full can't hold what Fusion writes next either.
4. **Whole or not there:** made in `<time>.part`, synced, renamed, then the program is noted. Going back saves what's
   there now, lays every file beside its place, then renames; a stop halfway is finished at the next start.
5. **Three are kept.** Files made since a copy stay when going back.

**One-way doors:** `<home>/before-updates/<UTC time>/copy.json` (`format` 1), `last.json`, `go-back.json`; the command
`fusion copies`; `/api/before-updates`.

**Consequences:** the first start of a new version takes as long as copying the databases (no time on APFS, Btrfs and
XFS, which clone). Someone developing Fusion gets a copy for each build they run on a home, three at most.

## ADR-148: Documents under people, and family: suggested by rules, filed by a press

Status: accepted (2026-12-27; the owner asked for relationships between people as a graph, documents under one or more
people with their numbers and dates, and suggestions that "a human clicks and approve"; then "maintaining and adding
them is a hasle"). Names picked by the thread; the owner to confirm.

**Context.** People keep family papers in folders with names like "passport new" and "passport old", and give up on
keeping them in order. A notes app can hold them, but every field is typed by hand and every file moved by hand. Fusion
already reads documents, pictures and email, and people are its hub.

**Decision.**
1. **A document is a file already in the library**, with a type, a section, fields and the people it's about. Nothing
   is copied. Whose it is goes in `resource_people` (`by = 'papers'`), as for any file about a person.
2. **Rules, no model.** `rust/papers` knows 30 types by their words and the strip at the foot of a passport
   (ICAO 9303, its check digits checked). Whose it is comes from the names on it, never from a face or a voice.
3. **Nothing is filed until the owner says so.** What was left out isn't suggested again.
4. **The measure is presses:** one for a file, one for everything that waits, one for a newer version, which also marks
   the old one as replaced. `rust/tools/papers_e2e.py` counts them and fails above that.
5. **Relationships are said once.** One link reads both ways (`parent_of` is mother, child, daughter in the owner's own
   words). What seems to follow is a question. A document never spreads along a relationship.
6. **Hidden numbers.** A field marked `secret` is read and written only by `hidden.rs`. It isn't in lists or search, and
   showing one is refused to agents. `fusion_config::screen` takes hidden values out of what goes to an AI model that
   isn't Fusion's own or on the owner's network, to MCP and to Telegram; datasets mask them and won't export one. They
   are plain in the catalogue file until ADR-150 encrypts the whole of it.
7. **No passwords.** That's a password manager's job.
8. **Fusion's own folder is looked in when it's the watched one.** Files added by hand are kept in `<home>/added`, and
   the watcher left out everything under the home, so they were kept but never read.

**One-way doors:** the catalogue extension `fusion_papers` (tables `papers`, `paper_fields`,
`paper_people`, `tie_words`, `tie_answers`), its states `waiting|filed|no`, sections, types and field names; the link
kinds `parent_of`, `partner_of`, `sibling_of`, `grandparent_of`, `relative_of`, `friend_of`, `works_with`, `knows`; the
step `people.papers`, `/api/papers…`, `/api/family…`, the pages `/papers` and `/family`, the MCP tools
`list_documents` and `list_family`, the usage names.

**Consequences:** the rules need their words kept up (`cues.rs`), and read English best. A number that wasn't read
can't be taken out of what's sent. The file itself still shows everything to whoever opens it. A picture of a paper
isn't sent to a model elsewhere at all when it holds a hidden number.

## ADR-153: Worth knowing, and a guided session on an invented family

Status: accepted (2026-12-27; the owner asked to test everything in one session, with a demonstration of what only such
a program can do: connect what's in different files, say where each fact is from, notice what needs attention, act on a
press, and learn from a correction). Names picked by the thread; the owner to confirm.

**Context.** Search finds what you look for, and Catch up lists promises. Nothing told anyone that the trip booked by
email is on the day of the operation they promised by phone to drive to. And there was no way to see Fusion work without
first giving it a life's worth of files: the demo holds six meetings, all read beforehand.

**Decision.**
1. **`rust/noticed` puts files side by side by rules.** It keeps facts (a trip, a party, a food someone can't have, a
   price, a bill, a passport's last day), each with its words and its place, and joins them into notices of four kinds.
   It uses Catch up's promises and Documents' fields rather than reading for those again. No model, so it's free, works
   offline and gives the same answer twice.
2. **Every notice shows the steps it rests on.** A step that isn't in the files says it's common knowledge, and a notice
   that rests on something only usually so says it's a guess.
3. **A wrong step is taken back where it's shown.** What rested on it goes at once, and the same words aren't read that
   way again.
4. **It never acts outside Fusion.** It drafts a message to copy, and puts a thing on the Catch up list when asked.
5. **The guided session is a namespace** (ADR-076) made from `rust/demo/family.tar.gz`. A `try.json` in its home makes it
   the session's; nothing of `/api/try` writes to a home without one. Deleting it is deleting the namespace.
6. **What it shows is Fusion's own work.** Three recordings were read by Fusion as the pack was made, and kept with its
   mistakes. The rest is read in front of the person. There's no prepared answer anywhere in it, and the page says so.
7. **Days are written as it's made,** in the email, on the passport and in the catalogue, so what's to come always is.
8. **A step is an entry in a list** (`web/src/tryout/steps.tsx`, `hands.tsx`): what to do, what to see, where. A feature
   adds its own.

**One-way doors:** the catalogue extension `fusion_noticed` (its tables), notice kinds and keys, `/api/noticed…`,
`/api/try…`, `/noticed`, `/try`, `try.json`, step ids (marks are kept under them), `fusion try`, the usage names
`noticed` and `try`.

**Consequences:** rules see only what they know, in English or through a translation; the page says not to rely on it
alone. The pack adds to the binary. While the session is open the owner's own new files wait, as with any namespace.

## ADR-149: Siri, Shortcuts, links from other apps and the Apple Watch ask one thing: a question in, an answer out

**Date:** 2026-12-27. **Status:** accepted (the owner: "Apple Watch version should allow you to add things or query
things, and Siri integration, like having ability to ask Siri to get something, and shortcuts application implementation
as well, or X callback"). Names picked by the thread; the owner to confirm. Builds on ADR-139 and ADR-142.

**Context.** Four doors to the same few things: ask, search, add, hear what waits, catch up. The owner wants most of it
in Rust and has a free Apple account. Apple's rules decide the rest: App Intents are read out of Swift source as the app
is built; a Watch app draws with SwiftUI alone; Rust ships no ready-made standard library for the older Watches
(`arm64_32`); SiriKit, push and associated domains need a paid account, App Intents, App Shortcuts, URL schemes and
Watch apps don't.

**Decision.**
1. **One question, one answer.** `rust/phone/src/quick.rs` takes a `Quick` (`ask`, `search`, `note`, `waiting`, `decide`,
   `catch_up`, `copied`) and gives a `Said` (words to speak, the whole text, results, whether it waits). It's tested on
   any computer against a real Fusion. Siri, Shortcuts, links and the Watch each carry it and add nothing.
2. **Swift only where nothing else works:** `ios/shared/Intents.swift`, a bridge to four C functions of ours, and
   `ios/watch/`. No logic in it.
3. **The Watch has no pairing.** It asks the iPhone over WatchConnectivity, which starts the iPhone's app when needed. So
   a lost Watch holds no token, and it may do what its iPhone may. Recordings and notes wait on the Watch as files.
4. **A link proves nothing about who sent it** (iOS doesn't say). One that opens a screen does so. One that adds
   something shows it, each time. One that wants an answer (x-callback's `x-success`) shows the question and the app it
   goes to: once, always, or no. An app is known by its scheme; answers never go to the web, mail, calls or Fusion's own
   schemes. The allowed ones are listed in Set up and are forgotten with the pairing. A link never starts the microphone.
5. **Every App Intent needs an unlocked device,** adding included. Approving isn't one: a misheard word would do it. The
   Watch has buttons for it.
6. **The token can be read while the iPhone is locked**, once it was unlocked since it started, on that device only: a
   Watch asks an iPhone in a pocket. It was readable only while unlocked. An app updated from before keeps it again once.
7. **Over in 24 seconds.** iOS gives a background action about 30. Ask searches first, so a slow model still leaves the
   closest match.
8. **No tool intents for now.** Apple's Siri AI preview (iOS 27.3) lets Siri fill in a question by itself, but an app that
   has one tool intent loses its App Shortcuts in Siri, and it's a preview. Asked again when it's released.
9. One more call for a paired device: `GET /phone/v1/catchup` (Library).
10. **On the Mac, Fusion.app is the same door.** `scripts/shortcuts.sh` compiles the same Swift into the app, and
    `desktop/src-tauri/src/shortcuts.rs` has the same C functions. It calls `/phone/v1/…` on this computer with the
    owner's token (`PhonesState::here`), which that address takes only from a local name and never through the tunnel.
    An answer to another app is asked about each time: the Mac app has no list to take a standing yes back from.
    Without Xcode the app is built without the actions. On Windows and Linux such links only open the page.

**One-way doors:** the scheme `fusion` on iOS; the links' actions (`ask`, `search`, `add`, `record`, `open`) and their
parts (`q`, `limit`, `text`, `url`, `ref`, `name`, `person`, `screen`), what comes back (`text`, `found`, `kept`,
`errorCode`, `errorMessage`); the App Intents' type and parameter names, which people's shortcuts keep; the Watch app's
id `<app id>.watch`; `catchup`; `links.json` on the device.

**Consequences:** Siri asks for the question after the phrase: Apple lets a phrase hold no free text. English phrases only
so far. Two apps can claim one scheme, and iOS picks which gets an allowed answer. A Mac whose Xcode has no watchOS builds
the app without the Watch.

## ADR-150: What Fusion keeps is locked, with one key

**Date:** 2026-12-27. **Status:** decided (the owner chose "Lock what Fusion keeps" that day); built in steps, each switched
on only for an archive whose owner says so.

**Context.** Passwords, backups and sync are encrypted. The databases, the files Fusion makes and the copies in a plain
default store are not: whoever reads the disk or the remote reads everything. The owner asked for encryption at rest as
Signal Desktop does it, with SQLCipher and rclone's crypt. Measurements and traps:
`rust/research/encryption-2026-12-27.md`.

**Decision.**
1. **One key.** 32 random bytes, the ones the backups already have (`backup-key.json`, in the system's secret store). Each
   use has its own keys from it (HKDF-SHA256, `Keys::of(master, key id, purpose)`), so nothing sealed for one use is
   taken for another. It never changes when the passphrase does.
2. **Ways in.** `keys.json` holds the key locked by the passphrase (scrypt) and by the recovery key, as backups always
   had it, and lies beside whatever leaves the computer. Its new list `more` is room for others: `{"kind": "recovery",
   "sealed": ..}` is the key locked by a further recovery key. A kind that a version doesn't know is passed over. A GPG
   key (or a YubiKey) opens the archive this way: the further recovery key is encrypted to it, so Fusion needs no GnuPG,
   and what `gpg --decrypt` prints goes where the recovery key goes. Optional, and out of sight for everyone else.
3. **Databases** in the SQLCipher 4 format, through SQLite3 Multiple Ciphers (MIT): no OpenSSL, and SQLCipher itself opens
   the files. Not ChaCha20, which is faster but which few other tools open.
4. **Files Fusion makes** in rclone's crypt format, read and written in Rust, with size and checksum in the locked
   database (the format doesn't notice a file cut at a block's edge).
5. **The person's own folders stay as they are.** A private vault is there for what they choose to put in it.
6. **An existing archive** is locked only after the person has typed the recovery key back and a backup has been
   checked. A copy is locked, compared row by row and only then takes the original's place. The readable one stays until
   they say it can go.
7. Signal's code is AGPL-3.0: its design, none of its code.
8. **As built for the databases (2026-12-27).** The purpose is `databases`; its contents key is SQLCipher's raw key, the same
   for every database of a home. A file's first 16 bytes say whether it's locked, so plain and locked ones work side by
   side and a stop halfway leaves an archive that opens. `<home>/databases-locked.json` (format 1) says they're locked and
   holds what `keys.json` holds, so the passphrase or the recovery key opens an archive whose secret store is gone. The
   readable ones stay as `<file>.readable` until the person deletes them; Fusion suggests it after 14 days and never does
   it by itself. A database that comes out of another computer's backup gets this computer's key, or brings its own to a
   computer that has none.
9. **The default store (2026-12-27).** "Lock what goes there" makes a secure store (rclone crypt over chunker, 64M) in
   `<place>/locked`. Its two passwords are the archive's keys for `default store <id> password` and `default store <id>
   salt`, base64url; `<place>/locked-keys.json` holds the id and the same `keys` as `keys.json`. So the recovery key opens it
   on a new computer, and rclone opens it with the two passwords. A store in use moves only when the person asks; its
   readable copies stay, and are counted.
10. **The files Fusion makes (2026-12-27).** The purpose is `files`; its contents key locks each file of `<home>/derived`
    in rclone's crypt format, names as they are. Everything reads and writes them through `fusion_crypt::door`, plain or
    locked, so both work side by side. A row's size and digest are the contents'. A program that needs a file gets a
    readable copy in the step's work folder, deleted with it. New files are locked once the databases are. Those from
    before are locked when the person deletes the readable databases, since until then "go back" is one press; going
    back unlocks them all, while Fusion runs. What the person had made (`made`) stays readable: they open it themselves.
    These files aren't in backups and can be made again, so a lost key costs time, not data.
    (2026-12-28: the clipboard history's pictures and long texts too, `clips/<2 hex>/`. An archive locked before that has them
    locked at the next start; `databases-asked.json` says so with `clips`. They can't be made again, but the history was
    never in backups.)
11. **The vault (2026-12-27).** A file of the person's own goes in only when they ask for that file, and only once the
    databases are locked. It becomes `<home>/vault/<16 hex>/file.<ending>`, the transcripts beside it `1.<ending>`, …, and
    `about.json` (`{format: 1, id, name, at, files: [{file, was, size, sha256}]}`), each locked with the contents key of
    `files`. The file's row points there; the table `vault` says what's inside. The locked copy is read back and
    compared before the row changes, and the original is compared again before it's deleted. ffmpeg reads a locked file
    from an address on this computer that nobody can guess (`fusion_crypt::serve`), so playing one leaves nothing readable.
    Unlike the files Fusion makes, these may be the only copy, so `vault` belongs in every backup.
    (They go with the home, ADR-164.) On a computer that has a key already, what comes back is locked again with that.
12. **A GPG key (2026-12-28).** Its entry in `more` is a `recovery` one with `openpgp: {fingerprint, who, at, message}`: the
    key's own recovery key, encrypted to it as an armored OpenPGP message (the container with AES-256 that every GnuPG since
    2.0 opens). The crate `pgp` (rPGP; MIT or Apache-2.0) reads the public key and writes the message. Fusion checks that
    the key signed itself, wasn't revoked or expired, and has a part that encrypts. A version that doesn't know `openpgp`
    still takes the recovery key it gives. It's a restic password too, `fusion GPG key <last 16>`.

13. **The files that were left out (2026-12-29).** The owner picked closing them over an encrypted disk (ADR-188). In a locked
    archive `made`, `shared`, `datasets`, `evals`, `tune`, archived messages (`mail/*/{spool,failed}`), the cache's `web` and
    `tracks`, and logs nobody writes on go through the same door with the same key. (This replaces the last lines of 10 about
    `made`.) What the person downloads from a page is readable. A folder other programs work in is left readable with a
    `.left-open` file while they do (`door::leave_open`, `door::lock_up`): a training's run. Label Studio's data, trainers'
    environments and public models aren't touched. A locked Whisper model is read by whisper.cpp through the door, and goes to
    another machine as its contents.
    `databases-asked.json` says with `all` that one full pass is done, so an archive locked by an older Fusion gets one at
    its next start, and with `swept` when Fusion last looked: a file that came since (a restore, a stopped Fusion) is locked
    at the next start. In a backup these files are their contents with the time they had, so locking sends nothing again,
    and what's put back is locked in the home and readable elsewhere. An older Fusion can't read the locked ones
    of these folders; going back (`fusion encryption unlock`) comes first.

**One-way doors:** the two formats; the purposes' names (`databases`, `snapshot`, `files`); `databases-locked.json`;
`more`, its kind `recovery` and that kind's `openpgp`; that the backups' key is the key
for everything; `locked/` and `locked-keys.json` in a default store, and its two purposes; the vault's folder, its names and `about.json`.

**Consequences:** with the computer, the passphrase and every recovery key gone, nobody can open the archive. Whoever is
already inside an unlocked computer still reads it. `rust/tools/encryption_speed.py` measures what locking costs; on a Mac
it's still to be run, on the next build tried there. Until then Fusion locks nothing unless asked and suggests nothing.

## ADR-156: The Mac is in charge, and nothing stops when it's away

**Date:** 2026-12-27. **Status:** decided (the owner chose "Keep the Mac in charge" on the card that listed the new files
and messages).

**Context.** One computer (the Mac) holds the archive. Nodes, rented machines, iPhone, iPad and Watch all needed it there:
a step on a node was thrown away 180 seconds after the Mac went quiet, and lost when either side restarted. The owner
wants a node to "continue doing that unless I pause it or stop it and keep the results to itself", and devices to work
from what they saved. Their words for it: central authority, distributed autonomy.

**Principles, and what they mean here.**

| Principle | Here |
|---|---|
| Graceful degradation | Each device does what it can alone, and says that the Mac isn't connected |
| Eventual consistency | What was done apart comes together by itself on reconnecting |
| Distributed autonomy | A node needs nothing from the Mac for a task it has |
| Offline-first | A connection adds to what works; it isn't what makes it work |
| User sovereignty | No server of anyone else's: the machines talk to each other |

| Component | Mac connected | Mac away |
|---|---|---|
| iPhone, iPad | Everything | Recording, what was opened before, changes queued |
| Apple Watch | Recording and questions | Recording, what it saved |
| Nodes, rented machines | Take and do work | Go on with the work they have |
| Mac | Coordinates | Brings the changes together when it's back |

**Which work goes on without the Mac.** Work that was handed over whole before it went: the step, its settings and its
files. A machine starts nothing else. It never decides to spend money, use a key, send a message or write to the archive.

**Decision.**
1. **Hand tasks over** (`fusion-nodes` `handed`, `kept`). A step for a node is written down on the Mac, its files go over in
   pieces with a checksum each, and from then on the node owns it: a queue on its disk, through restarts. A pause of the
   run holds its tasks there; a cancel deletes them. A node says it knows this with `keeps: 1` in `step.hello`; others
   work as before.
2. **Durable acknowledgement.** A node deletes a result only when the Mac says so, and the Mac says so only when the
   result is in the archive on its disk. Where backups are on, it waits for a backup that began later than that.
3. **Scoped delegation.** A node takes tasks only from machines it trusts, and each has its time limit. A rented machine
   stops at its hour limit with or without the Mac.
4. **Crash-safe.** Each task has an id made once, and asking for it again changes nothing. Every file is written beside
   its place and moved there. So either side can stop at any moment.
5. **Locked while it waits.** Files and results on a node are in rclone's crypt format (ADR-150), with a key only that
   machine has.
6. **Who's in charge** (`turn`). A Mac restored from a backup has the lost one's identity, so nodes know it. Each takeover
   raises a number that goes with every message. A machine that heard a number refuses those before it, for good. Two
   takeovers from one backup get the same number, and their random ids decide, the same way everywhere. The one refused
   gives out no more work and says so. Taking over is always a person's act: a Mac asleep and a Mac lost look the same.
7. **Work done for the lost Mac isn't done again.** The new one may not know of it. The node keeps it for a week, and
   when the new Mac sends the same work, that is its result.
8. **Edits on both sides** go through the nodes' sync as before: different things merge; for the same thing both sides
   pick the same one, and the other transcript stays in the recording's History. After a takeover a node reads the new
   Mac's changes from the start again, because they are counted anew.
9. **iPhone and iPad** keep the answers behind what was opened (`rust/phone/src/kept.rs`, in the app alone, 200 MB) and a
   list of changes (`changes.json`). A change goes in its order with an id of its own in the address (`_once`), and
   Fusion remembers the last 500 of each device (`phone-changes.json`), so one told twice counts once. The device also
   says which takeover it heard of last (`_turn`): a computer that was replaced answers 421 and the device goes on to the
   next address. A device can't prove a takeover, so what it says never stops the nodes' work.
10. **No date decides** between machines, except claims on watched files, which had one already; a claim of a node that's
    away now holds a day longer.

**Not chosen:** a database where every machine is equal. Each kind of data would need its own rule for conflicts, and one
person with one main computer doesn't need it.

**One-way doors:** the requests `step.begin`, `step.piece`, `step.ready`, `step.tasks`; `turn` and `newer` on messages;
`coordinator.json`; `_once` and `_turn` on a device's calls, `phone-changes.json`; the folders `sandbox-remote/kept` and `sandbox-remote/handed`; `node-task-key.json`.

**Where a principle doesn't hold yet.**
- A machine that reaches only the old Mac follows it until it hears of the new one.
- A copy of a home made by other means than Fusion's restore (Migration Assistant, Time Machine) has no number of its own:
  two such Macs running at once look like one. Press Take over on the one to keep.
- An old Mac's own edits after it was replaced stay on it. To bring them over, it has to become a node with a key of its
  own, which Fusion doesn't do by itself yet.
- On iPhone and iPad a page shows a change only once the Mac has it, and recordings to play and whole files need the Mac.
- A change the Mac made just before it lost power, before it noted the change's id, is made again when it's told again.
- A rented machine that reached its hour limit before the Mac came back is gone with its results; that work is done again.
- Recordings sent to a node's inbox (Send to) stay there as ordinary files, as they always did.
- A node with an older Fusion needs the Mac connected, as before.

**Next, when it's wanted:** a read-only copy of the Mac on another machine, which answers searches while the Mac is off
and can be made the one in charge. It needs nothing changed here: messages may carry fields that others don't know, and
making it the one in charge is a takeover. Several Macs that all accept changes come after that, if still needed.

## ADR-151: Photos out of iCloud become plain files, with a list that proves they came

**Date:** 2026-12-27. **Status:** decided.

**Context.** The owner asked whether Apple allows integrating iCloud Photos, then: "the idea is to get the hell out" of
Apple's ecosystem. So this is a way out, not a link. Apple has two doors a person may open themselves: the copy of their
data (privacy.apple.com), and PhotoKit on a Mac, which also fetches originals that are only in iCloud. The web API that
some tools use is unofficial, wants the person's Apple password, and breaks; we don't touch it.

**Decision.**
1. **Files, not a store.** `rust/photos` writes `YYYY/YYYY-MM/NAME.EXT`, byte for byte, with second copies in folders of
   their own (Live Photo videos, Before editing, RAW, Hidden, Recently deleted, Other files). What a file doesn't say
   itself goes in an `.xmp` beside it, which other photo programs read. The folder is then a watched one like any other.
2. **A list is the proof.** `What came over.jsonl` has a line a picture, written after its files are flushed and renamed.
   It's what resuming, keeping duplicates once and "Check every file" go by. The numbers at the end are counted from the
   list and the files, not from what the run thinks it did.
3. **Nothing is dropped in silence.** Apple documents neither its download's layout nor its checksum. Files are told by
   what's in them; what isn't recognised is copied and counted; names in Apple's lists without a file, missing zips and
   albums whose picture can't be told are shown. Apple's checksum (SHA-1 with a prefix, worked out by others) only ever
   says that a file is right, never that it's wrong.
4. **PhotoKit in a process of its own** (`fusion photos-app`, JSON lines). macOS ends a process that asks for photos
   without the app's permission text, and iCloud can hang; neither may take Fusion down.
5. **Read only.** There's no call in the crate that changes a library. PhotoKit has no read-only level, so macOS says
   "Full Access"; the page says why.
6. **Albums are collections**, each picture put in once, so taking one out lasts.
7. **Pictures' dates.** The library's date and place now also come from a picture's own facts (`taken`, `latitude`,
   `longitude`), the note beside it before the camera's. Pictures taken in before get theirs once, in the background.

**One-way doors:** the folder names above and `What came over.jsonl` (a folder made now must still resume later),
`<home>/photos.json`, `<home>/photos-albums.json`, `/api/photos…`, `fusion photos`. Picked by the thread for the owner to
confirm.

**Consequences:** photos take their size again on a disk. When everything Fusion stores is encrypted, this folder stays
plain unless the person says otherwise: it's theirs, outside Fusion's home, and meant to open without Fusion. Face names,
captions and Memories don't come: Apple gives them to nobody.

## ADR-157: Recording on iPhone, iPad and Apple Watch: grows on the device, leaves it only when Fusion has it

**Date:** 2026-12-27. **Status:** decided.

**Context.** The owner: record sound, video and the whole phone's screen, on the Watch too, "regardless of the connection
and synchronous when the Mac is available", with consent, and keep a web page only when asked. Asked about protected
video: "Ofcourse we respect drm".

**Decision.**
1. **A file that only grows, of use at every moment.** Sound is AAC in ADTS frames; video is H.264 and AAC in MP4
   fragments of 2 seconds, straight from Apple's writer. A crash, a flat battery or a call costs seconds. Each break starts
   a new part; the parts one after the other are the file. A `.tape-<id>` folder in the outbox (`rust/phone/src/tape.rs`)
   holds them, with what's known of the recording in `about.json`.
2. **The same `add` as every file.** The pieces go as they're made (`up`, `from`), so there's no second way to stream. The
   last says `sha` (SHA-256 of the whole), `began` and `about`. Fusion answers only when the file is on its disk with that
   checksum, and only then does the device delete its own.
3. **An ordinary recording on the computer.** `rust/app/src/incoming.rs` puts it in an ordinary container (`.m4a`, `.mp4`;
   nothing is encoded again), adds it to the catalogue, and queues it for transcription. What a stop interrupts is
   done at the next start.
4. **What's known stays with it**: metadata `recorded.on`, `recorded.how` (`sound`, `camera`, `screen`), `recorded.agreed`
   and `recorded.gaps` (`at`, `lasted`, `why`: `paused`, `interrupted`, `protected`, `cut`), shown on its page.
5. **Never out of sight.** It starts only by a press. A Live Activity shows it (iOS demands one). The app asks to tell
   people, has a line to hold up, and keeps who agreed.
6. **Protected video stays out.** iOS blacks its picture but hands over its sound; while the screen is black the phone's
   own sound is left out too, and a gap says so. The mix is ours (`mix.rs`), 2.5 seconds behind, so the sound is hushed
   from the moment the screen turned black.
7. **ReplayKit's extension**, though iOS 27 has ScreenCaptureKit: Xcode 26 is what builds this now, and the extension
   works on both.
8. **Safari through Share**, not a Safari extension: `share/Page.js` runs in the page only when Fusion is picked. Hidden
   fields and scripts are left out.
9. **Swift** for the Live Activity, the widgets and the actions alone (`ios/widgets`, `ios/app/Live.swift`,
   `ios/shared/Recording.swift`): Apple has no other way.

**One-way doors:** the metadata names above, `sha`/`began`/`about` in `add`, the actions `StartRecording`, `PauseRecording`,
`StopRecording`, the widget kinds `record` and `record-control`. Picked by the thread for the owner to confirm.

**Consequences:** two more app ids (`.screen`, `.widgets`): a free Apple account may make 10 in 7 days, and Fusion uses 6.
Phone calls can't be recorded, and the camera stops with the screen locked. A protected video in a part of the screen has
its picture blacked by iOS, but Fusion can't tell and keeps its sound.

## ADR-166: Copies made from a recording, by workflows that take their settings for one run

**Date:** 2026-12-27. **Status:** decided by the thread, names for the owner to confirm.

**Context.** The open items of the features list: subtitles, blurring faces and private text along a video, splitting a
long meeting, converting, enlarging a whole video, loudness, two-channel calls, lining up a text, Apple's own text
recognition. They have to work for somebody who never opens the canvas, and be nodes like everything else.

**Decision.**
1. **One node a job, one built-in workflow a wish.** "Make a copy" on a recording's page runs a built-in workflow over that
   file (`POST /api/flows/{id}/runs`) with `params`: settings by node id, for that run only. They're checked as saved
   ones are, and never change the workflow.
2. **The original is never written to.** What is made is a derivative of the file, in Fusion's own store.
   `DELETE /api/resources/{id}/derivatives/{did}` deletes one, and only of the kinds in `COPIES`: nothing else a file has
   can be deleted that way.
3. **Hiding is meant for sharing.** `video.redact` follows a face between looks and keeps it hidden a little before and
   after, silences the private words said, and writes none of the original's metadata. It can miss, and says so
   wherever it's offered.
4. **What a model draws in is a guess**, and enlarging with `detail` says so. `quick`, which has no model, is the default.
5. **Loudness is measured, not felt.** `audio.loudness` gives LUFS and the louder stretches. It names no mood.
6. **Apple's text recognition is a choice** (`engine: apple` in `image.ocr` and `doc.ocr`), never the default. Off a Mac
   the built-in reader does the job, so a workflow made on a Mac works everywhere.
7. **`source.scan` stays unbuilt.** ADR-060's watcher already takes every kind of file in, which ADR-068 found too.
8. **Saying who somebody is, through MCP,** takes the owner's own token (`confirm_person_suggestions`,
   `reject_person_suggestions`). Any connected app may read `person_suggestions`.

**One-way doors.** Steps: `video.subtitles`, `video.add_subtitles`, `media.parts`, `media.split`, `video.transcode`,
`video.cues`, `video.redact`, `video.upscale`, `audio.loudness`, `audio.channels`, `audio.align`. Workflows: `video-subtitles`,
`video-script-subtitles`, `video-blur`, `split-recording`, `video-convert`, `video-larger`, `video-quiet-parts`, `call-sides`,
`loudness`. Derivatives: `subtitled`, `subtitles`, `subtitles-found`, `redacted`, `part`, `converted`, `sound`, `enlarged`, `call`,
`aligned`, `loudness`, `cues`. The run's `params`. The three MCP tools.

**Consequences:** copies take room on the disk until they're deleted. Subtitles that are pictures (DVD, Blu-ray) aren't read.

## ADR-152: One folder that other apps send through

**Date:** 2026-12-28. **Status:** decided.

**Context.** The owner asked for ShareKit, action and Finder extensions on iOS and the Mac, for "sending anything to
fusion". Every system has its own doors (Services, Share and Finder Sync extensions; Explorer's and the Linux file
managers' menus; a browser's share), each in a process of its own, and Fusion is often closed. The owner also wants no
part of Fusion to depend on Apple.

**Decision.**
1. **The way in is a folder, not a call.** `rust/send` writes `<home>/sent/<id>/what.json` and copies of the files under a
   hidden name, flushes them and renames the folder. So a sender needs no server, no token and no database, and can't
   leave half a thing. The running app looks there every second and takes in what it finds as if it had been added in
   Fusion; the waiting copy is deleted once the file is in the library.
2. **Copies only.** What's sent is never moved, changed or linked to. On APFS, Btrfs and XFS the copy is a clone.
3. **Contents decide.** A file Fusion has already (its content key) isn't added again; the note, people and tags go on
   the one there is.
4. **What goes with it is the same everywhere:** `note`, `people`, `tags`, `collection`, asked in that order, all optional.
5. **The Mac's doors belong to Fusion.app:** services in its Info.plist, answered by the app; two small Rust extensions
   (`desktop/send`) in `Contents/PlugIns`. An extension must be sandboxed; its entitlements allow Fusion's home and, for
   Finder's, reading files and asking 127.0.0.1. Finder's extension is an extra: the services do its job without it.
6. **Windows and Linux entries are plain files and registry values under the person's own account**, each running
   `fusion send`. An installed Fusion writes them once at its first start, and `fusion menus off` takes them away for good.
7. **Finder's marks are cheap:** `/api/known` looks at a file's place, then its size, and reads the start and end of it
   only when the library has something as big.

**One-way doors:** the folder `sent/` with `what.json` (`v` 1), `files/` and `choices.json`; the commands `fusion send`,
`fusion known` and `fusion menus`; `/api/sent…` and `/api/known`; the bundle ids `local.pytts.desktop.share` and
`local.pytts.desktop.finder`; the notification kind `sent`. Picked by the thread for the owner to confirm.

**Consequences:** `sent/` holds plain copies until they're taken in, and `choices.json` holds names, both readable only by
the account; the work on encrypting what Fusion keeps has to cover them. A home moved with `FUSION_HOME` is out of the
extensions' reach. Without a paid Apple account the extensions run only once the person has opened Fusion.app and turned
them on.

## ADR-155: Talking with Fusion: Apple's on-device speech where it hears a language, Fusion's own everywhere else

**Date:** 2026-12-27 · **Status:** accepted (the owner asked for it: "leverage the Apple's built-in speech synthesizer and
speech to text, where we have like ask have like microphone where you could talk with LLM")

**Context.** Voice chat (ADR-131) sent a whole recording once the person stopped, and read an answer once it was all
written. Apple has three ways to turn speech into words. `SFSpeechRecognizer` and WebKit's `SpeechRecognition` may send
sound to Apple. `SpeechAnalyzer` with `SpeechTranscriber` (macOS and iOS 26) runs on the device only. It is Swift only.

**Decision.**
1. **Only `SpeechTranscriber`.** Never `SFSpeechRecognizer` or the browser's recognition, so no sound can reach Apple.
   `rust/voice/apple/Ear.swift` wraps it in C functions, compiled by `build.rs` on a Mac (Swift is linked already,
   ADR-115). A Mac whose tools can't build it gets a Fusion without it. The iPhone app compiles the same file.
2. **Per language.** Apple's hears the languages it has a model for. Fusion's whisper.cpp hears the rest (Urdu, Punjabi
   and Hindi among them), and everything on Windows, Linux and older Macs. No language set: Apple's starts in the
   system's language, and after 2 s Fusion's model says which language it is and takes over when it's another. Nothing
   depends on Apple: `hearing: "fusion"` never uses it.
3. **Words while you speak.** The page sends pieces to `POST /api/voice/hear?id=` (`next`, `last`, `drop`, `language`,
   `system`) and gets the words so far. One route, answered at once, not a socket: it goes through the tunnel and the
   sign-in like every other. A turn Fusion doesn't know is 410, and the page sends all of it to `/api/voice/transcribe`.
4. **Reading while it's written.** Whole sentences only, never inside code or a link.
5. **Talking over it.** The answer is turned down first; sound that stays loud is the person, not the answer coming back
   through the microphone.
6. **The microphone says it's on**, with the words and a button that turns it off, for as long as it is.
7. **Yes and no by voice** only for the assistant's steps with risk `read` or `change`. `local`, `destructive` and `paid`
   need a press, since words can be misheard or come from someone else in the room.
8. **A voice that can read the text's writing**, or a message that there is none.

**One-way doors:** `hearing` (`auto`, `fusion`) in `voice.json`; `POST /api/voice/hear` and its parameters.

**Measured** on the owner's Mac (macOS 26.5, very busy), from a command-line program: ten languages (Cantonese, Chinese, English,
French, German, Italian, Japanese, Korean, Portuguese, Spanish); first words after 1.1 s, the last 0.4 to 1.2 s after the end;
no permission asked. Urdu, Punjabi and Hindi aren't among them (`DictationTranscriber`, the older one, has Hindi). macOS
speaks Hindi, not Urdu or Punjabi. A model's install can hang unless its language is reserved first. `rust/tools/applespeech/probe.swift` prints all this.

**Consequences:** macOS downloads a language's model from Apple when it's first needed (`docs/network.md`). Building
Fusion on a Mac needs the macOS 26 SDK for Apple's hearing; with it, a build that fails there stops. Every program with
fusion-voice in it needs `/usr/lib/swift` in its rpath (its own `build.rs`), or it doesn't start on a Mac.

**Amended 2026-12-27: the iPhone and iPad.** The same turn (`fusion_voice::turn`) runs on the device: Apple's ear for a
language it has, and the paired computer for the rest, asked over the phone's own calls. The conversation is
`rust/phone/src/talk.rs`; the app only brings sound in, reads aloud and draws (`ios/src/talk.rs`). `Ear.swift` is in the app
alone: `app/main.c` hands its functions to Rust, so the keyboard and Share to Fusion, which share the Rust library, link no
speech. A question from a phone is an Ask question that only reads, whatever the caller sends: a phone can lie on a
table. The microphone is off when the screen closes or the app leaves the front.
**One-way doors:** `/api/talk`, `/api/talk/{id}`, `POST /api/voice/language`, and the phone's calls `talk`, `heard` and
`language` (all need `library`).

## ADR-158: Cameras, microphones and screens at once become one ordinary video, a track for each

**Status:** accepted, 2026-12-27.

**Context.** The owner asked to pick cameras and sound devices on the Mac, several at a time, with the desktop too. The
screen capture there was (ADR-045, ADR-115) records one screen in the background in short pieces, and stays as it is. The
phone's recordings (ADR-157) end as one file that says how it was made.

**Decision.**

1. **No new stored shape.** A finished recording is one MP4 (M4A without a picture) in `<home>/added`, read like any file
   added by hand. The main picture and a mix of all the sound come first, so every player and every step that takes "the"
   picture or sound gets the right one. Then each other picture and each sound is a stream of its own, named
   `<kind>: <name>` in `handler_name` (kinds: mix, camera, microphone, sound, screen, window). A file whose tracks have no
   such names is an ordinary video.
2. **Written as it goes, each track alone.** While it records, `<home>/recorder/<time>/` holds a file for each track (video
   readable when cut short, sound as plain samples with a table of clock points) and a journal. A crash or a full disk
   costs at most the last two seconds; the next start puts the rest together. One device failing ends its own track only.
3. **One clock.** Devices' clocks drift apart by seconds over hours. Every piece is stamped with the computer's own clock
   and each sound is resampled, by a line fitted through its clock points, to that clock.
4. **The system's own way on a Mac** (AVFoundation for cameras and microphones, ScreenCaptureKit for screens, windows and
   sound), ffmpeg elsewhere, behind one trait (`source::Backend`).
5. **Only a press at the computer starts it.** A request through the tunnel or from a paired device sees that it records,
   and can pause or stop it. `/api/recorder` is out of reach for every AI (`fusion_actions::never`). Opening the page
   turns nothing on. The bar on every page and the menu bar icon say it's recording. The sentence about telling everyone
   stands beside the button and doesn't block it, as on the phone; names of who agreed are optional.
6. **Protected video isn't recorded**, and nothing is done to get round that. Whether macOS hands over the sound of a
   film whose picture is black can't be told from the outside, so the page speaks of the picture only.
7. **How it was made** is kept as metadata with the phone's names: `recorded.on`, `recorded.how`, `recorded.agreed`,
   `recorded.gaps`.

**One-way doors:** the track names in `handler_name` and the four `recorded.*` keys. `<home>/recorder.json` (sets) and
`recorder-waiting.json` can change with a Fusion that reads the old ones.

**Consequences:** while it's put together, a recording takes its size twice on the disk; the check before recording
counts that. macOS ends a program that opens a camera without the app's permission text, so a Fusion started some other
way than an app that has it lists no cameras and says why.

## ADR-165: What you use is counted by feature, on this computer only

**Date:** 2026-12-27. **Status:** decided.

**Context.** The owner asked whether use is still tracked after the redesign, to decide what to change and build. It was,
badly: ADR-107 counts the first word of a changing route, so 48 words of newer routes fell under `other`, 13 names in its
list matched nothing, pages and searches were never seen, and without a yes and a key there was nothing at all. They
also said features they already use are tested, which nothing recorded.

**Decision.**
1. **One list of features,** `rust/app/uses.json`: id, name, place, pages, the requests that are its use, the steps that
   run by themselves, where earlier use left a trace, its rows in features.json, and the ADR-107 name it is sent under.
   `rust/tools/feature_use.py --check` (CI, `make features CHECK=1`) fails when a page, a changing route, or an untested
   feature isn't in it.
2. **Counted here, sent nowhere.** `rust/app/src/feature_use.rs` keeps opened, used and went wrong by day in
   `<install home>/feature-use.json`. On by default, since it never leaves; a switch, Clear, and ADR-107's two variables
   turn it off. An address is matched and dropped, never stored.
3. **Only a person's use:** requests with the web app's header and without the assistant's, players' files, exports and
   paired phones. 2xx and 3xx are a use, other answers a failure, except 401, 403 and 409. The same thing read again
   within 30 s is one use.
4. **Earlier use** is read from the open namespace's databases each time the page is shown, and not stored.
5. **"These work" is the person's word,** never inferred: used features are proposed, one press confirms, and no agent may
   call it (`rust/actions` `never`). `--apply` turns an exported file's list into `verified`.

**What is sent (ADR-107) keeps its shape:** the same event with the same two fields, names from the same fixed list. Five
names joined the list (`fields`, `notes`, `notifications`, `prefer`, `system`) and three that matched nothing left it.
Sending pages opened or searches would be a new kind of data, and needs the owner's OK.

**One-way doors:** the ids in `uses.json` (they key the saved counts), `feature-use.json`, the export's `kind`
`fusion-feature-use`, `/api/feature-use`.

## ADR-161: The Python node calls sites, uses packages and has ports of its own

**Date:** 2026-12-27. **Status:** decided (the owner asked for every open item to be built).

**Context.** ADR-040 gave the Python node no network, one input, one output, and a packages folder filled by hand.

**Decision.**
1. **Calls.** The param `network` names hosts (`api.example.org`, `*.example.org`). The code calls `fusion.http(url, …)`.
   This CPython build can't call the host, so a call is a file in a folder of its own that a thread answers under the
   plugins' rules (`net::call_for`: HTTPS, no redirects, caps). What the owner approves is the code **and** its hosts
   (`approval_text`); code without hosts has the hash it always had. A node that calls out isn't memoised.
2. **Ports.** The params `inputs` and `outputs` (`[{name, type, optional}]`) replace the node's ports. The engine asks a
   step for the shape its params give it (`Step::fitted`), so any step can do this.
3. **Packages.** `fusion python add` fetches pure-Python wheels from PyPI with what they need, checks each SHA-256 and
   unpacks them into the home's packages folder. A compiled package is refused in words.
4. **The engine can swap steps while it runs** (`Runner::replace_steps`): runs under way finish with the ones they had.

**One-way doors:** the params `network`, `inputs`, `outputs`; `import fusion` with `http`, `Answer`, `CallError`; the first
line of the approved text (`# May call: …`).

**Consequences:** nodes saved before this run as they did, with their approval. A package runs with the code's own
limits: it sees what the code sees and nothing more.

## ADR-162: Plugins have screens, themes and a say in Fusion's API, and their programs a sandbox

**Date:** 2026-12-27. **Status:** decided (the owner asked for every open item to be built).

**Context.** ADR-027 planned a plugin's own UI, scoped API tokens and a sandbox for programs, and full-trust scripts in the
app. Until now a plugin had nodes only, its programs ran as the owner, and every change waited for a restart.

**Decision.**
1. **Screens** (`ui.pages`, `ui.panels`) are HTML files shown in a frame with an origin of its own
   (`sandbox="allow-scripts allow-forms"`). Fusion answers one document with its parts put in and a policy that loads
   nothing, and the app's own page lets a frame go nowhere else. A screen's one way out is `window.fusion`, messages to
   the app around it.
2. **The API** (`permissions.api`): a list of calls (`GET /api/resources/{id}`). What a plugin may ask for at all is a
   short list of areas; the owner's OK is kept per call. The app makes a screen's call at `/api/plugins/{id}/as/api/...`: the
   plugin is in the address, so a call that lost it on the way fails instead of running as the owner. A program calls
   `/as-plugin/api/...` with a token (`fpl_...`), made for each run of Fusion and handed over in its job's `server`, or made
   by hand and kept as a SHA-256. The assistant can't allow, install, or make tokens.
3. **Themes** (`ui.theme`) are style sheets, checked so that they can load nothing.
4. **Programs run in the system's sandbox:** Landlock and seccomp on Linux, `sandbox-exec` on macOS, nothing on Windows
   (AppContainer needs rights on every folder it reads; for later). Newly allowed programs start in it; ones allowed
   before run as they did until the owner turns it on. The system can't tell hosts apart, so a named host opens the
   internet. If the sandbox can't start, the program doesn't run.
5. **Changes take effect while Fusion runs:** the plugin folders are looked at every 3 seconds, and the engine swaps the
   steps (`Runner::replace_steps`, ADR-161).
6. **No full-trust scripts** (ADR-027's `ui.js`): one of them could do anything the owner can, and a frame that asks
   covers what plugins need.

**One-way doors:** the manifest's `ui` (`pages`, `panels`: `id`, `title`, `file`, `doc`, `kinds`; `theme`) and
`permissions.api`; `window.fusion` (`api`, `about`, `open`), its messages, the `--fusion-...` colours; the job's `server`;
the token's `fpl_`; plugins.json's `confined`, `allow_api` and `theme`; the file plugin-tokens.json.

**Consequences:** a plugin can be only screens, or only a theme. A theme can still hide or disguise parts of the app: it's
worn only when the owner picks it, and leaves with the plugin.

## ADR-168: IPv6 inside the mesh: each machine has an IPv6 address that ends with its IPv4 one

**Date:** 2026-12-27. **Status:** decided (the owner asked for every open item to be built).

**Context.** ADR-102 left addresses inside the mesh IPv4. Nebula takes several networks in a v2 certificate, and a v1
certificate holds IPv4 only.

**Decision.**

1. **A new mesh gets a private IPv6 network** with its certificate authority: `fd` and 40 bits of the CA's public key
   (RFC 4193), a /96. A machine's IPv6 address is that prefix and its IPv4 address in the last 32 bits, so there is one
   address to give out, and either names the machine.
2. **Off until turned on** (`settings.ipv6`): Nebula doesn't start on a machine with IPv6 turned off when its
   certificate holds an IPv6 address. On, v2 certificates hold both addresses and v1 ones the IPv4 one as before, and
   the configs Fusion writes start handshakes in v2 (`pki.initiating_version`), as a v1 tunnel carries no IPv6.
3. **Fusion's tunnel knows machines by the IPv4 address.** An IPv6 packet, a lighthouse question or a relay request is
   matched to it; a packet's source must still be the sender's own address, and a tunnel made with a v1 certificate
   carries no IPv6.
4. **A mesh made before this stays IPv4.** Its CA allows only the IPv4 network, and a new CA would cut off every device
   until it joins again. Resetting the mesh makes a new one, with IPv6.

**One-way doors:** `network6` and `settings.ipv6` in `mesh.json` (optional; older files read the same); the /96 with the IPv4 address in it.

## ADR-169: Work spread over the owner's machines, and a pool's as the queue grows: `run_on: spread`

**Date:** 2026-12-27. **Status:** decided (the owner asked for every open item to be built).

**Context.** A step could run on one node or one pool picked in the flow (ADR-134). With several machines, all but one
stood idle, and nothing started a machine because of a long queue.

**Decision.**
1. **Two more values of `run_on`:** `spread` (this machine, then ready nodes that are free, the ones with a GPU first)
   and `spread:pool:<id>` (the same, then the pool). `""` stays this machine, so saved flows, their memo keys and where
   sound goes are unchanged. Nothing is rented unless the flow names a pool.
2. **One queue in the process** (`fusion_sandbox::spread`), one piece at a time per machine. The lane `remote:spread` is
   as wide as the io lanes, since the queue decides.
3. **A pool is asked for one more machine when more than two pieces wait for each machine in use.** The pool's own rules
   stay in charge: its most machines, idle stop, hour limit, grant and budget (ADR-109, ADR-112).
4. **A machine that can't do its piece rests for five minutes** and the piece goes elsewhere. A failure of the work
   itself (a bad file) isn't tried on other machines.
5. **This machine takes none while the library is being transcribed**, as the GPU lane does.

**One-way doors:** the values `spread` and `spread:pool:<id>`.

**Consequences:** tested with pretend nodes and pools. Only `asr.whisper` travels so far; another step joins with its
line in `away::JOBS`.
- Spread work isn't handed over to a node to keep (ADR-156): the machine is held until its answer comes, and work whose
  machine goes away is done again on another. An item that waits by itself would free its machine here and could be sent
  to a second one when it's looked at again. A place picked in the flow (`node:`, `pool:`) is handed over as ADR-156 says.

## ADR-159: Pausing stops everything and frees its memory
Status: accepted (2026-12-27). Amends ADR-053 (when idle models go) and what "Pause now" did (`rust/server/src/pause.rs`).
**Context.** The owner paused their Mac and Fusion's programs still held over 12 GB. "Pause now" froze the transcription
program with SIGSTOP, all its memory held; models in Fusion's own process stayed loaded, for good without a memory limit;
and indexing, backfills, learning, mail, sync, workflows' own runs and jobs didn't ask whether work was paused at all.

**Decision.**
1. **One question.** Whatever works in the background asks `fusion_reads::rest`: `begin(what)` before it starts, `hold()`
   between two pieces, `Job::go_on()` in a job. `what` is what the screen names while it finishes. New background work
   must ask too. Work a person starts themselves and waits for (Ask, a backup, an install) goes ahead.
2. **Pause now ends programs, it doesn't freeze them.** The transcription is told to stop, saves the pieces it's on, and
   is ended after 15 s. After Resume its unfinished files are first, from what they saved. A workflow's item goes back to
   ready, uncounted, and `asr.whisper` and teaching keep their place. A paused workflow run does the same after 10 s.
3. **The memory goes back.** While paused, a model unused for 30 s is unloaded, and freed memory is handed to the system
   (`malloc_trim`; `malloc_zone_pressure_relief` on a Mac). Models outside the budget register with `fusion_memory::also`.
4. **Idle models go after 10 minutes with or without a limit** (`idle_minutes` in `memory.json`; 0: never). No limit stays the
   default.
5. **The screen says what's so:** `/api/pause` has `memory_mb` and `models`; `state` is `paused` only when nothing works.

**One-way doors:** none. `/api/pause`'s bodies and `paused.json` are as they were; the two fields are added.

**Consequences:** Resume loads the models again (seconds), and up to one piece of a long recording is heard twice when it
takes over 15 s. A job started by hand isn't kept through a restart, as before.

## ADR-154: Any app action by asking for it in the Ask chat, with a model of any size

**Date:** 2026-12-27. **Status:** decided. Builds on ADR-129.

**Context.** The owner asked to do any app action by asking for it in the Ask chat, with permissions like a coding
agent's. ADR-129 gave that to the assistant at the foot of each page, for models good at calling tools. Fusion's own
model (1.5B, 8,192 tokens) isn't one: given tools, it said "I've stopped the background job for you" and had done
nothing. People without a paid model have only that one.

**Decision.**
1. **Ask acts too.** `act: true` on `POST /api/ask` gives a conversation the assistant's actions under the same three
   modes, picked beside the question box. Without it Ask only reads, as before.
2. **Everything has a name, or a reason.** A route without an action in `rust/actions` must be in `left-out.txt` under
   a reason, or its tests fail. Actions carry what people say (`say`), what each part is (`parts`), and which parts may
   be given by name (`named`). `pages.json`, made from the web app's own lists, is what `open_page` opens.
3. **A large model gets the 40 nearest actions,** and `find_actions` and `do_action` for the rest. `find_actions`
   replaces `fusion_routes`.
4. **The small model never decides alone that something was done.** Code runs the steps: a page's name opens it; the
   embedding model (ADR-125) compares the request with every action's words and with questions people ask of their
   archive; one clear winner is it; when two are close the model picks a number, and if it doesn't agree with the
   nearest the person is offered up to four. The model fills in the parts as JSON, and code drops what the person
   didn't say. Then the action runs under the mode, and the model says what came of it. An error is told as an error.
5. **Out of reach in every mode,** as in ADR-129: the mode, answers to its own questions, budgets, keys, sign-in.
6. **AI apps over MCP get nothing new.** The owner asked for this in Ask. *(Replaced by ADR-223 on 2026-12-30.)*

**Measured** by `rust/tools/actions_try.py` with Fusion's own model, on requests nothing was tuned on
(`asks_held_out.txt`, the fourth
round of them, English with some Urdu, Spanish and French): of 48 things to do, 37 were right at once, 5 more were among
the few offered, 6 were wrong. In Autopilot none of the 6 would have changed anything: each only looked something up or
asked again. Earlier rounds: about 31 and 9 of 49, then 33 and 7 of 47. Most answers take 1 to 20 s on 4 busy processors.

**One-way doors:** `act` on `POST /api/ask`; the tool names `find_actions`, `do_action`, `open_page`; action names, since
"Allow in this conversation" and the steps log keep them.

**Consequences:** the vectors of the actions' words are kept in `models/fastembed/actions.vec` and made again when the
words change. Until the embedding model (314 MB) is here, the match is by words, and the person is offered more choices.

## ADR-163: To-dos are one small table, and anything short is added the way a file is

**Date:** 2026-12-27. **Status:** accepted (the owner: "some basic features should still work, like add this to my Fusion
list or something, or to-dos or tasks or something, or area or project or something", also with no connection). Names
picked by the thread; the owner to confirm. Builds on ADR-097, ADR-139 and ADR-149.

**Context.** Fusion had projects and areas and nowhere to say what there is to do in them. Catch up (ADR-144) holds what
people said to each other, found in recordings; that isn't a list someone writes. A phone or Watch must be able to add
while the computer is asleep, and nothing may be added twice or lost.

**Decision.**
1. **Catalogue extension `fusion_todos`**, v1, one table `todos(id, uid, text, home_id, due, by, done, deleted, created,
   updated)`, made with the first to-do (`rust/reads/src/todos.rs`). No lists of its own: a project, an area or a
   resource is the list, or none is.
2. **`uid` is made where the to-do is written** and is unique. The same one again answers the to-do as it is, so a device
   that lost an answer sends it again. A deleted one keeps its row (`deleted`), so it doesn't come back and other
   devices hear of it. `updated` is the computer's clock. Calls take the number or the uid.
3. **A home is named as people say it:** its name, then its other words, a project before an area before a resource. No
   match: the to-do is added without one and the answer says so (`home_missing`). No home is made by guessing.
4. **A deleted home leaves its to-dos.** They point at its id, which is never used again, so Undo puts them back.
5. **Offline there's no new queue.** The phone's outbox takes a small file whose name ends in `.fusion-add`:
   `{"what": "todo"|"project"|"area", "text", "home"}`. It's told to Fusion as what it is, under the file's own id. The
   Watch hands the iPhone the same file. One that Fusion refuses (an older Fusion) waits and doesn't hold up others.
   `POST /api/homes` takes `same_ok`, for a project sent twice.
6. **Paired devices** get `todos` (Library) and `todo` (add, change, delete; Change), and make projects through `homes`.
7. **No reminders.** The day is shown, not announced.

**One-way doors:** the table and its columns; `/api/todos`; `.fusion-add` and its keys; the links `todo`, `project` and
`area` with `text`, `home`, `name`; the App Intents `AddTodoToFusion`, `AddProjectToFusion`, `AddAreaToFusion`,
`TodosInFusion` and their parameters.

**Consequences:** ticking off or changing a to-do offline is the sync work's (ADR-156), which uses the uid.

## ADR-160: Old mail, websites, chats and archives come in as what they are

**Date:** 2026-12-28. **Status:** decided.

**Context.** Much of what a person has is inside something else: years of mail in one `.mbox`, a chat in an exported
text file, a folder in a zip, a site's articles behind a feed. The owner asked for the open features to be built.

**Decision.**
1. **What's inside becomes files of its own.** `email.split` and `archive.split` put what they take out in Fusion's
   folders as items of their kinds, and the flows of those kinds do the rest. The container stays as it is. Limits on
   files and bytes stop a zip that swells.
2. **Feeds are a watched folder with a list.** `<home>/feeds.json` holds the sites followed; each new entry is a page or
   an episode in `feeds/<title>/`. A feed is fetched by the same guarded client as Ask's web pages, which refuses
   addresses on the person's own network.
3. **A conversation is worked out, not stored in the mail.** `mail_threads` joins messages by their Message-ID,
   In-Reply-To and References; the subject alone never joins two.
4. **Tagging from an AI app needs the owner's own token**, as other writes do.
5. **The rough index for meaning search is in memory only.** One bit a number, made from the stored vectors when there
   are 40,000 or more, and the best of it compared exactly. Nothing on disk changes, so it can be replaced freely.
6. **A published dataset is private unless the person says otherwise**, and only a finished version goes.

**One-way doors:** the flows `web-page`, `archive` and `mailbox`; the steps `archive.split`, `doc.records`,
`doc.embedded`, `email.split` and `email.thread`; `<home>/feeds.json` and the folder `feeds/`; the tables
`mail_threads` and `mail_inbox.thread`; the Parquet columns `id, split, kind, input, output, data, pii, source, image`;
the MCP tools `tags`, `tag_files` and `read_conversation`. Picked by the thread for the owner to confirm.

**Consequences:** signing in to Google or Microsoft mail still needs an app registered by the person, so app passwords
stay for now.

## ADR-167: Things are made by workflows, and a private podcast feed and email sign-in open two narrow doors

**Date:** 2026-12-28. **Status:** decided.

**Context.** The open features left for "Make" and "Outputs" were text, speech, pictures, translations, a podcast feed,
and email to oneself. Signing in to email without an app password was open too: Google and Microsoft ask for an app
registered with them, and Fusion has none.

**Decision.**
1. **Making is a workflow with no file** (ADR-113). The Make page starts one of five built-in flows, and what comes out
   is a made resource with its sources, model and settings (`generations`). There is no other store or queue.
2. **What a run is asked can't choose where text goes.** The `ask` input sets words, files and voices, never the
   server or provider. Those are the node's.
3. **ComfyUI stays outside.** Fusion talks to one the person runs, on this computer unless the owner's allowed
   addresses say otherwise.
4. **The podcast feed is read without signing in**, because podcast apps can't sign in. Its address holds a 256-bit
   random key, off until asked for, renewed or ended in one press, and compared in constant time. It serves only
   recordings made as episodes. The tunnel's own sign-in still comes first.
5. **Email goes only to the account's own address.** The step has no field for another one.
6. **Email sign-in uses the person's own registered app**, with PKCE and a one-time state, and the browser returns to a
   page on this computer. The refresh token is kept where passwords are, and access tokens only in memory.

**One-way doors:** the steps `make.text`, `make.translate`, `make.speech`, `make.image` and `out.email`; the flows
`make-text`, `make-episode`, `make-speech`, `make-translation` and `make-picture`; the ports `f1` and `gain` of
`eval.compare`; `<home>/podcast.json` and the addresses `/public/podcast/{key}/…`; `mail.json`'s `smtp`; the kept
sign-in `{provider, client_id, client_secret, refresh}`; `GET /api/changes` and its `after`, `next` and `what`; `FUSION_PROGRESS`, which compute plugins set for the trainer.
Picked by the thread for the owner to confirm.

**Not done, and why:** videos from video sites need a program that Fusion can't ship in one binary, so they're left for a
plugin. Training vision and computer-use models, and larger language models than ADR-146's, needs a rented or large GPU.

## ADR-164: Backups are restic repositories, written by Fusion

**Context.** Backups never finished on a large archive in use. One cause was the copy of the catalogue (it started over at
every write, fixed in PR 260). The other was the format, the original app's: pieces of 1 MiB, each a file of its own.
4 GB made 9,101 files and took 168 s on a local disk, and a cloud drive takes about two new files a second. A backup that was
stopped had to list and read everything again, documents and pictures weren't in it, and only a Fusion that knew the format could
open it. The owner chose restic's format on 2026-12-27.

**Decision.**
1. **The format is restic's**, repository version 2, at `<place>/<machine>/repository/`. rustic_core (Rust, MIT or Apache-2.0)
   reads and writes it inside the binary. Cloud drives go through the rclone Fusion already has (`rclone serve restic`
   on 127.0.0.1, with a password made for each run). Chunks are 1 to 8 MiB, 4 on average, so the index of a very large archive
   stays small. The same 4 GB takes 14 s and 125 files.
2. **One key.** The repository's key comes from the backups' key (`Keys::of(master, key id, "restic repository")`), so the
   recovery key and the passphrase go on opening everything (ADR-150). Each is also a restic password: its key file is made
   when it's set and kept in keys.json under `restic`. `fusion backup password` shows a third, for this computer.
3. **What's in it:** files at their own paths, and `/fusion-backup/{catalogue,settings,email}` with `files.jsonl`
   (`["recordings", "/path"]` a line). A snapshot has the tag `fusion`, and `partial` while a large backup is under way; its
   description is JSON (`format` 1).
4. **Fusion's home goes in whole**, but for a list of what can be made or downloaded again. What a new feature keeps is
   backed up without anyone listing it.
5. **A computer's identity** (its node key, the mesh, paired phones, the tasks it handed out) goes back only to the same computer or to
   one that has nothing yet, so two never act as one.
6. **No passphrase to start.** The first place makes the key and shows the recovery key. A passphrase is a choice.
7. **Nothing of the person's is deleted.** Backups in the old format are read and put back, never pruned. A damaged file at
   the place is moved to `damaged/`. Only Fusion's own backups are thinned out, as the place's settings say, and a
   snapshot made with restic itself is left alone.

**Not taken:** running the restic program (a second binary to install and to talk to), and our own format mended (nobody
else's tools would open it, and we'd test alone what restic's users test every day).

**One-way doors:** the place of the repository, the key's purpose name, the paths under `/fusion-backup`, the tags, and
`restic` in keys.json.

**Consequences:** an older Fusion doesn't see the new backups. rustic_core is a beta library, so its version is pinned, and
`rust/tools/backup_e2e.py` has restic itself check and restore what it writes.

## ADR-171: Videos are made from what the person has; the studio's voices are ready-made ones

2026-12-28. `make.clip` puts the person's own pictures and moments of videos in a row, with words read aloud over them,
by ffmpeg. With words only it looks for their own pictures that fit (the CLIP index). `make.speech` also takes `lines`:
`[{text, voice, pace, pause}]`, which the voice studio in Home › Make writes.

**Why this and not generated video:** the models that make moving pictures from words need a strong graphics card and
several GB. ComfyUI runs them for whoever has both, through `make.image`'s way of calling it. A video of what really
happened is what most people want to send.

**No voice copying.** Pocket TTS can copy a voice from a few seconds of it, but its makers give out the part that listens
only on request, and an archive full of other people's voices is the wrong place to make it easy. If the owner wants
their own voice in the studio, it takes their going-ahead, that part of the model, and a sentence read on the spot, never
a recording from the archive.

**One-way doors:** the step's name `make.clip`, the flow `make-clip`, and the parameters `items` (`ref`, `key`, `start`,
`end`, `seconds`), `shape`, `each_s`, `sound`, and `lines`.

## ADR-172: Who may have a file is a property of the file, and a package holds only that

2026-12-28. The label is the person's own property `privacy` (ADR-066's metadata): `private`, `shareable` or `public`.
Library › Share makes a zip of the files at or above an audience's label: `index.html`, `files/` and `words/`.

- **A file without a label never goes in**, and labels are read again when the package is made. The safe answer is the
  one that happens by itself.
- **Nothing is sent.** Hosting would need an account or an open port, and once something is out it can't be called back.
- **Hidden things are taken out where that can be done surely:** pictures are written again, videos and recordings are
  copied without their metadata and data tracks. When that fails, the file stays out and the page says why. Documents go
  in as they are, and the page says so.
- **It isn't access control.** The label doesn't change what search, plugins or AI apps read (namespaces and scopes do).

**One-way doors:** the property's key and its three words, which the person's searches and workflows can name.

## ADR-173: A dataset leaves only as a package with everyone's yes, and stays the owner's

2026-12-28. "Package to license" on a finished version writes a zip (`fusion-gym/1`): `README.md`, `TERMS.txt`,
`data/<part>.jsonl`, `tasks/tasks.jsonl`, `tasks/answers.jsonl`, `tasks/grade.py`, `images/`, `manifest.json`.

- **People first.** Someone is "in" an example when they're named in it, or their voice, face or name is on a file it was
  made from. That takes in too many rather than too few. Without a yes and how it was said, the package isn't made, or
  their examples are left out.
- **The record stays home.** `gym-consent.json` beside the version says who agreed, how, and to which examples. The
  package has only how many. Examples go out without ids of recordings or files.
- **Held out for real.** Tasks are the version's own test part, or a fixed pick by id; a question that's also in the
  examples to learn from isn't a task.
- **No market.** Fusion doesn't send, host, price or sell. The terms are plain words to start from.
- `grade.py` is for whoever gets the package. Fusion never runs it, so Fusion still needs no Python.

**One-way doors:** the package's format word and its file names, which other people's tools will read.

## ADR-170: A phone's calls are locked end to end, inside of whatever carries them

**Date:** 2026-12-28. **Status:** accepted (the owner: "we need everything encrypted ... not only encrypted in transit, but
also encryption at rest"; format picked by the thread). Builds on ADR-139 and ADR-142.

**Context.** A phone reaches Fusion through a Cloudflare tunnel. Its HTTPS ends at Cloudflare, which passes the call on
through its own encrypted tunnel, so Cloudflare's computers hold the phone's token, searches, transcripts and recordings
in the open for a moment. The mesh has no such place.

**Decision.**
1. **One locked call around any other.** `POST /phone/v1/sealed` carries a whole call (method, path, token, time, body)
   and its answer, in `rust/envelope`. What's said is the same as before, and answered by the same code.
2. **Noise `NK_25519_ChaChaPoly_SHA256`**, a message each way, with the crate the nodes use (`snow`). The phone knows
   Fusion's key; Fusion knows the phone by the token inside. Each message holds a fresh key, and what follows is locked
   with it in pieces of 64 KiB (STREAM, ChaCha20-Poly1305), so a long file is locked as it's sent and one that's cut short,
   reordered or changed isn't taken. No cryptography of our own.
3. **Fusion's key** is `phones.key` in the install's top home, one for every space, in the OS's secret store where the home
   uses it. Its public half is `k=` in the pairing link. A phone paired before learns it from its next `hello`, and never
   takes another after that.
4. **No way back.** A phone with the key never sends an open call. An open answer, another key's, or "you're unpaired" said
   outside of the lock is nobody's word: the phone keeps its pairing and says what to do.
5. **A call is taken once,** and within 5 minutes of its time by the computer's clock. The list of those taken is in
   memory: a call caught just before Fusion restarts could be sent again within those minutes.
6. **iOS's player** can't lock calls, so the app fetches for it, in parts of 1 MB. The cookie stays for older apps.

**What it doesn't hide:** that there was a call, when, from where and how big. A call's contents are safe as long as
`phones.key` is; an answer's stay safe even if that key is stolen later. An app from before this, webhooks, the MCP server
and the web app through the tunnel are as they were: whoever runs the tunnel can read those.

**One-way doors:** `/phone/v1/sealed` and its format (`FSE1`), `k=` in the link, `key` in `hello`, `phones.key`.

**Consequences:** a Fusion from before this can't read a newer pairing's calls: going back to one needs the phone paired
again. A video played this way can't be sent to a TV with AirPlay from the player.

## ADR-176: Notes from other apps become plain Markdown files, and a list beside them remembers which is which

**Date:** 2026-12-28. **Status:** accepted (the owner asked for Trilium, Notion and Apple Notes, large exports in the
background, from any device; the formats were picked by the thread).

**Context.** Notes in another app are in its own format, and its export is a snapshot: ids in file names, links that work
only inside the zip, a database as a table. Taken in like any other zip, they'd lose their folders, links and dates.

**Decision.**
1. **Files, not a new store.** `rust/notes` turns an export into `<home>/added/Notes/<app>/…`: Markdown with a small YAML
   front matter, attachments beside it, links rewritten. That folder is watched like any other, so reading, search, people
   and backups need nothing new.
2. **A list per app** (`<home>/imports/<app>.jsonl`): for each note its key in the other app, its path, its checksum, its
   parent, links and groups. It's what makes a second export bring only what's new, a second part mend the first one's
   links, and a file the person changed stay. It's added to as it goes, so a stop or a power cut costs one note.
3. **The library is told once the file is in it:** facts from source `sidecar`, producer `notes.import@1`
   (`title`, `dated`, `note: {from, id, folder, position, types}`, `fields`), tags, and ordinary collections for notebooks and
   databases. `<app>-filed.json` remembers what was told, so what the person takes off stays off.
4. **One job, one queue in a file** (`imports/notes.json`). It's in the Jobs list, stops between two notes and goes on at the
   next start. A file lock keeps the command and the app apart.
5. **Sent in pieces.** `POST /api/import/upload` says how much of a file it has; the page sends from there. The id is made of
   the file's name, size and date, so the same file chosen again goes on.
6. **Known by what it is.** `archive.split` asks first whether a zip is an export of notes, by the names in it, and hands it
   over. A plain folder of Markdown in a zip is still unpacked as before.
7. **Apple Notes without Apple's database.** Apple's own copy (privacy.apple.com) or the Notes app over `osascript`, ten notes
   at a time. Reading Notes' private database would keep ticks and link addresses, but needs Full Disk Access and breaks
   when Apple changes it.
8. **Papers on a remote** (`app/src/remote_papers.rs`): a watched folder on a storage remote whose kinds include documents,
   web pages or email has those copied to `added/<remote>/…`. rclone turns Google's own files into Office ones. Nothing is
   copied unless the folder names those kinds, as before.

**One-way doors:** the folder `added/Notes/<app>`, the names in the front matter (`title`, `created`, `updated`, `tags`,
`fields`), `note.from`'s values (`trilium`, `notion`, `apple`, `markdown`), the producer `notes.import@1`, `/api/import…`.

**Not tried:** a real export of any of the three, and the Notes app on a real Mac.

## ADR-175: A collection holds anything, in the person's own order

2026-12-28. The owner: "we should use single collections allowing user to org anythign within it and use icons or maybe
something to indicate which resource is which even allow sorting image notion".

- **One kind of collection.** Collections already had recordings (`collection_members`) and files
  (`collection_resources`), but the page showed recordings only. The same collection now also holds people, topics,
  groups, datasets, workflows and other collections, named by the strings homes use (ADR-097). No second kind, no
  database page beside it.
- **Only added to.** Catalogue extension `fusion_shelf` v1, made at the first write: `collection_things` (what isn't a
  file), `collection_order` (each thing's place, a number between its neighbours), `collection_views` (a name, `list`,
  `gallery`, `table` or `board`, and its settings) and `collection_options` (`rule_files`). Nothing existing is moved or
  rewritten, an older Fusion opens the catalogue as before, and deleting a collection deletes its rows.
- **Columns are fields.** A collection's own columns are field definitions of the new scope `item` with subtype
  `c<id>`. The fields it already gave its recordings, and what a notes import wrote on a file (`resource_facts`,
  `fields` and `note`), show as columns too. A typed value covers an imported one and never changes it.
- **Rules pick files only when asked.** `collection_resources.how` gains `rule`. It's on for new collections with rules
  and off for every collection made before, so nobody's collection changes by itself.
- **Homes stay.** A home is where a thing belongs, one each; a collection is what you put side by side, as many as you
  like.
- **One set of routes** under `/api/collections/{id}` (`things`, `order`, `values`, `columns`, `views`).
  `GET /api/collections/{id}` answers as it did.
- **Summaries and Ask read it all** (added the same day): a summary has the files' text after the recordings, and a
  collection's conversation sees its own files (`list_things`, `read_document`, both searches) and no others.
- **Not done:** the index's own answers, words, the graph and voice rules still read a collection's recordings.

**One-way doors:** the four tables, the field scope `item`, `how = 'rule'`, and the four names of a view's kind.

## ADR-179: Gemma 4 and GLiNER2.5-Decide join the models on this computer, and a page looks as it happens

**Date:** 2026-12-28. **Status:** accepted (the owner: "We need all of these features", and again on 28 Dec). Builds on
ADR-105, ADR-135, ADR-136 and ADR-137.

**Context.** Going through Google's MediaPipe and EmbeddingGemma 2 pages line by line again showed what Fusion had left out: a live
camera and microphone, Phonon's voices, the average-word tone classifier, the other decision models, keeping what a
decision learnt, and one search from words, a picture and a sound at once. Google's own small model that sees and hears
(Gemma 4 E2B) was missing too.

**Decision.**
1. **Gemma 4 E2B is a choice, not the default.** Google's 4-bit weights run on candle next to Fusion's own chat model, behind
   the same loopback server, as the model `gemma-4-e2b-it`. What sees and hears runs on ONNX Runtime. The small model stays
   the default: Gemma needs about 5 GB of free memory, which an ordinary computer may not have (ADR-145).
2. **`media.ask`** answers a question about a text, picture or sound in words. The decision nodes' *Model* gains `gemma4`
   and `gliner`; `auto` is as it was.
3. **What a decision learnt travels as JSON** (`taught`): the head's numbers and the name of the vectors it reads
   (`embeddinggemma-2`). Another name is refused, so an old one never decides quietly wrong.
4. **`POST /api/live`** runs one look on one frame or up to ten seconds of sound, in memory, and keeps nothing. It answers for
   steps that find shapes, objects and kinds of sound, never for one that knows a person. The page sends a frame only once the last is
   answered, so a slow computer skips frames instead of falling behind.
5. **Words' times in a spoken text** are worked out from the sound's pauses and the words' lengths for every voice, kept as `speech_words`.

**Left out, and why.** Google's own runtimes, hardware switches and per-platform packages: Fusion has one engine per system.
More detectors of the same 80 kinds (EfficientDet-Lite2, SSD): RF-DETR and YOLOX find more. MedGemma, TranslateGemma and the like:
other subjects.

**One-way doors:** the step `media.ask`, the kinds `answer` and `speech_words`, the option names `gliner`, `gemma4` and `average`,
the model name `gemma-4-e2b-it`, the voices `freya`, `claire`, `lukas`, `sofia` and `lucas`, and the shape of `taught`.

**Amended 2026-12-29: following, words and writing as they happen.** `POST /api/live` also keeps a *session* in memory: what
is followed (`objects.follow`, up to five things, EdgeTAM at 256 or 512), or the sound of the line being said
(`asr.parakeet`, `asr.whisper`, at most a minute of it). At most six sessions, each forgotten a minute after its last call. Words
are heard again from the start of the line at each call, because neither model hears a stream; Silero decides where a
line ends. A press that adds or takes a part cuts that part on its own and joins the two cut-outs: EdgeTAM given a cut-out and
points together ignored the points. `POST /api/write` streams what the small proofread and summary models write; they
read English only, so other languages go to the person's own AI model and the page names it. Nothing here is kept.

**Amended 2026-12-29: what Google's own demos do for a person.** The owner asked again whether every link was built. The models
were, but five things the demo pages let a person *do* were only nodes, or not there. They are now:
- **The page `/check`**: questions about something pasted (`/api/decide`, which takes a sound too), how alike two things are
  (`POST /api/compare`), a text's tone (`POST /api/tone`), a passport or badge photo (`POST /api/photo`) and drawing. Nothing is kept.
  How alike two things are is said in words measured per kind of pair, because a text and its picture never come as close
  as two texts do. The photo is measured from the face mesh, the cut-out of the person and its pixels; only the rules in
  plain words are a model's guess. Movements of a face are used as movements (eyes shut, mouth open), never as a mood.
- **Live** puts glasses, hats or a drawn face on the mesh, light on the fingertips, and lets a held sign do one of four things.
  All of it is drawn in the browser.
- **`video.spotlight`** and the workflow `video-spotlight`: the things pressed on followed to both ends of a video, then
  blurred or kept. Going backwards it holds six seconds of pictures at a time. For hiding, a thing is hidden where it was
  and where it will be between two looks; for keeping, one outline fades into the next.

**One-way doors added:** the step and workflow `video.spotlight` / `video-spotlight` with its `marks`, `how`, `looks` and
`size`, the copy kind `spotlight`, and the three new routes' shapes.

**Amended 2026-12-31: what a small model writes about a text is held against the text.** Measured on invented notes, the to-dos job found 17 of 45 and
other jobs mixed facts up. To-dos are now found by a classifier over EmbeddingGemma's vectors and given in the text's own words. Other answers are compared
with the text sentence by sentence, by rules: a wrong sentence gives way to the text's own, or is named as the AI's where the person asked for more than
their own words. A second model as a judge was left out: it costs memory and time, and small ones judge no better than they write. `POST /api/write`'s end
gains `own`, `marked`, `swapped` and `note`; a caller that ignores them loses nothing.

## ADR-177: Highlights and comments on a PDF stay beside it, and go out as the PDF's own annotations

2026-12-28. The owner asked for PDF annotation as in Logseq, notes linking to a highlight, and printing and exporting
with annotations and without; saving them in Fusion's own database was picked on a card.

**Decision.**
1. **The file is never written.** Highlights and comments are rows: `resource_highlights` and `resource_comments`
   (fusion-resources, schema step 9). A PDF that's read-only, on a store or in the vault can be highlighted like any other.
2. **Where one is, is what a PDF would say:** the page from 1, and rectangles `[x0, y0, x1, y1]` in the page's user space
   (points, before the page is turned). Any viewer can show it, and a PDF annotation's QuadPoints are the same numbers.
   The words are kept too, in `quote`. An area (a figure, a scan) is one rectangle and has no words.
3. **An area's picture isn't kept.** `GET /api/resource-highlights/{id}/image` draws it from the PDF each time.
4. **A comment is found by search:** it's also a piece of the file's text, kind `comment`.
5. **A link to a highlight** is `/resource/x12?highlight=7#ref=x12`. Its number is never used again, so an old link says
   the highlight was removed and never opens another.
6. **Out, two ways each.** Export and Print both ask: with highlights and comments, or without. With: a copy whose
   highlights are the PDF format's own `Highlight` and `Square` annotations, appended after the file's own bytes
   (an incremental update), so other PDF apps show them and can change them. Without: the file itself.
7. **pdf.js shows the pages** (Mozilla, Apache-2.0), with its fonts and character maps in the app. A PDF's own scripts are
   never run. Nothing of Logseq's code is used: its licence (AGPL) isn't Fusion's.

**What it doesn't do:** annotations already in a PDF are shown, not turned into Fusion's. A locked PDF opens with its
password and can be highlighted and printed, but no annotated copy of it is made.

**One-way doors:** the two tables and how a place is written, the kind `comment`, and the link's form.

## ADR-180: What there is to do is collected, not copied

2026-12-28. The owner's ask ("collect todos and show on home for the namespace"). Builds on ADR-163 (to-dos), ADR-144
(Catch up), ADR-122 (email) and ADR-076 (namespaces).

**Context.** What there is to do is written in four places: the to-do list, checkboxes in pages of notes, promises in
calls, and email. A second table of all of them would soon say something else than the places they came from.

**Decision.**
1. **A line stays where it's written.** `rust/todos` reads the places as the list is asked for, and ticks a line off
   there. `GET /api/todos/all` gives them all, each with a `ref`: `list:<uid>`, `notes:<page>:<block>`, `talk:<item>`,
   `email:<item>`. `/api/todos` (phones, Watch, Siri) is as it was.
2. **What a person wrote is on the list; what Fusion found is suggested.** Checkboxes and to-dos are on it. A promise or
   an email's ask is on it once the owner presses Add. "Not a to-do" lasts.
3. **Notes are read and ticked in Rust** (`yrs`, MIT): the page's own Yjs state gets the edit the editor would make. An
   open page is told (`{type: "page"}`) and merges it, so nothing typed is lost.
4. **Email asks are found by Catch up's rules**, never a model, once a letter: in letters from someone linked in People,
   or by the owner, to at most four people, of the last 45 days. Kept in `todo_mail` (extension `fusion_todo_mail`).
5. **A namespace's list is its own**, as each has its own catalogue.
6. **Home shows at most five, and two suggestions.** Nothing shows when there's nothing.

**One-way doors:** the tables `todo_mail` and `todo_mail_reads`, the four `ref` forms.

**Consequences.** A checkbox has no day and no project, as the editor has neither. Phones don't show collected lines
yet: their to-dos have number ids. An older Fusion ignores the new tables.

## ADR-181: Fusion speaks Punjabi and Urdu, and in the person's own voice after a yes said aloud

**Date:** 2026-12-29. **Status:** accepted (the owner, told Fusion couldn't do either: "we need that"; model and names picked
by the thread). Adds to ADR-137 and ADR-171, and changes ADR-171's "the studio's voices are ready-made ones".

**Context.** Neither Kokoro nor Pocket TTS reads Punjabi or Urdu, and Pocket TTS's makers give out the part that copies a
voice only on request. ZONOS3-Mini reads both languages, copies a voice from 192 numbers, and comes in a quantized form that
fits an ordinary computer.

**Decision.**
1. **ZONOS3-Mini in Rust** (`rust/candle-models/src/zonos`), on candle, pinned by checksum, 1.1 GB on first use. It was
   compared with the original at each stage: the talker's scores, the sound and the voice numbers.
2. **Four made voices:** `pa_ananya`, `pa_arjun`, `ur_ananya`, `ur_arjun`. A Punjabi voice reads Gurmukhi and Shahmukhi; an
   Urdu one reads Urdu letters and Roman Urdu.
3. **`mine` is the person's own voice,** and the only one Fusion copies. There's no way to give it a file: the page records.
   The person reads a sentence that says yes, with four of twenty words picked at random and good for 15 minutes, then a
   passage. Fusion hears the words, and compares the voices of the yes, the passage and each half of it (at least 0.55 alike.
   On 15 people in five languages, one person's halves were 0.70 to 0.95 and two people at most 0.46).
4. **The archive has a say.** A voice that best matches somebody else named in it is refused, and so is one far from the
   owner's own prints.
5. **What's kept:** the 192 numbers, the language, the date and the yes's words, in `my-voice.json` with the other secrets.
   No recording is written. Deleting it is one press.
6. **Everything Fusion makes this way says so** in the file's comment: "Made by AI with Fusion", and "in a copied voice".

**What it doesn't stop.** Someone at this computer could play a recording made to say the four words, a close relative may
pass the comparison, and a comment can be taken out of a file. With no named voices in the archive, only the yes stands
between Fusion and another person's voice. Whoever controls the computer controls the check.

**One-way doors:** the voice names `pa_ananya`, `pa_arjun`, `ur_ananya`, `ur_arjun` and `mine`, which saved flows carry, and
`my-voice.json`.

**Consequences:** a voice recorded only in English reads Punjabi and Urdu badly (the original model does too), so the page
asks for the language Fusion will read. The model needs about 2 GB of memory while it speaks.

## ADR-174: The phone keyboard rewrites a text on the owner's computer, and shows it before it goes in

**Date:** 2026-12-29. **Status:** accepted (the owner: "forced click on edit should ask which tone/template (settable in
app) else default template would be used"). Builds on ADR-138, ADR-139 and ADR-170.

**Context.** The owner wanted what Grammarly's iPhone keyboard has, in Fusion's own look: suggestions, a button for help
with the text, and an AI pencil with tones.

**Decision.**
1. **A tap does, a hold asks.** A tap on the pencil runs one template at once; touch and hold opens the menu in place of
   the keys. Nothing goes into the text until the person taps **Use it**.
2. **Templates** are 16 built in and the person's own, in `writing.json` in each space's home: what a tap uses, which are
   off the menu, and the own ones. A phone keeps a copy to draw the menu without a connection.
3. **The owner's Ask model writes it**, local unless they chose another. It has no tools, gets the text, the instruction
   and the dictionary's spellings that are in the text, and nothing of the library. The text is marked as what to work on,
   never an instruction.
4. **A phone needs Library on** to use it, and **Add and change** to alter the templates. The text goes only when the pencil
   is used, inside the locked call.
5. **Slow models are waited for:** an answer not ready in 12 seconds is asked for again by its number, because a phone's
   call ends after 20. A run nobody came for is dropped after 5 minutes. No text is saved or logged.
6. **What needs no AI is done on the phone:** sums, numbers, units, dates, emoji, and spelling with iOS's own dictionary.

**One-way doors:** `writing.json` and the built-in templates' ids; the calls `writing`, `reword`, `reworded`, `template`.

**Consequences:** the keyboard sees only the text iOS gives it near the cursor. Without the computer the pencil says so;
everything else on the bar goes on working.

## ADR-175: The app listens for its keyboard, and only when the keyboard just asked

**Date:** 2026-12-29. **Status:** accepted (told to the owner before it was built). Builds on ADR-139, ADR-155 and ADR-174.

**Context.** iOS gives no keyboard extension the microphone. Other keyboards that dictate open their own app, which records
and goes on recording while the person is back where they were typing.

**Decision.**
1. **The keyboard leaves a wish** (`dictate-asked.json`) in the folder it shares with the app, then opens `fusion://dictate`.
   The app listens only for a wish less than a minute old that it hasn't taken yet. The link alone, which any app or web
   page can open, turns nothing on.
2. **The app writes what it hears** (`dictate.json`) and the keyboard shows it. All of it goes in at the cursor once the
   person taps Done there. Both files go when the words are in, or thrown away. The sound is never written.
3. **It hears as the conversation does** (ADR-155): the device's own model for the languages it has, else the owner's
   computer. Nothing is asked of the AI.
4. **It ends by itself** after a minute without a new word, after 15 minutes, or when another app takes the microphone. iOS
   shows its orange dot throughout.
5. **Opening the app** isn't something iOS offers keyboards: the keyboard asks up its chain of responders. If Apple closes
   that, the panel says to open Fusion by hand, which works the same.

**One-way doors:** none: both files are private to one version of the app.

**Consequences:** the person goes back by a swipe; iOS has no call for it.

## ADR-182: Music from words, by Magenta RealTime 2 on this computer

**Date:** 2026-12-28. **Status:** accepted (the owner asked for music and for Google's open models; the model and names picked
by the thread). Builds on ADR-167 and ADR-171.

**Context.** Home › Make reads aloud and makes videos, but had no music. The rules: one binary with no Python, models that run on
an ordinary computer, and licences an MIT app may use.

**Decision.**
1. **Magenta RealTime 2, the small model** (Google DeepMind, 230M parameters, weights CC BY 4.0, code Apache-2.0). Google claims
   no rights in what it makes. Its ONNX export (Moonbox, int8, about 1 GB) is downloaded on first use, each file pinned by size
   and SHA-256, and runs on the ONNX Runtime Fusion already has. The pipeline around it is Fusion's own Rust (`fusion_ml::music`).
2. **One step, `make.music`,** and its flow `make-music`. `make.speech` and `make.clip` take `music`, a description too, so an
   episode, a reading and a video get theirs with no second workflow. The words come first: music is set against how loud they
   are, and goes down while they're read.
3. **No named artist and no singer.** The model can't sing words. A description that names someone after words like "in the
   style of", or asks for a voice, is refused with how to say it instead. That is a check of wording, not a filter of what the
   model knows; the page and the docs say what's asked of the person.
4. **At most five minutes,** and a minute of music for under something longer, played again.

**Looked at and not taken:** the base model and RealTime 3 (about 10 GB, a graphics card); ACE-Step 1.5 (MIT, sings, several GB and
slow without a graphics card: the one to look at next, for songs); Stable Audio (a licence with conditions on who uses it);
MusicGen and YuE 2 (non-commercial weights).

**One-way doors:** the names `make.music`, `make-music` and the param `music`, which saved flows carry.

## ADR-183: Ask's own model learns to turn a request into actions

**Date:** 2026-12-29. **Status:** accepted. The owner chose what Ask starts with on the same day: the taught 1.5B model, for
everyone.

**Context.** The owner asked for a small model (about 4 billion parameters, 4-bit) fine-tuned with Fusion itself and used for
Ask, because Ask "really is like tool calls". Until now Ask's own model answered in two rounds: which one action, then its
details. It could never do two things asked at once.

**Decision.**
1. **Measured first.** `rust/calls` has 149 held-out requests written by hand (one action, several, none, something missing)
   and one way to mark them. Nothing is taught from them or tuned to them.
2. **One format.** The model sees up to ten of the nearest actions, one line each, and writes one call a line, or `none`. What a
   request didn't say is dropped, and a missing part is asked for, as before. `calls::WORDING` numbers the format: a model
   taught on another number isn't used.
3. **What it learns from.** Invented practice requests made from the actions' own descriptions, and requests of their own that
   the person picks (the dataset `ask-requests`). Requests answered by OpenAI, Anthropic or Google models aren't offered:
   their terms limit teaching another model with them (`learn/terms.rs`).
4. **It's one of the learning loops** (ADR-184): `ask_model.rs` is its `Teacher`. There's no second scheduler.
5. **The larger model** is Qwen3 4B (Apache-2.0), run by Fusion's own engine, offered on computers with 12 GB of memory or more. It isn't
   anyone's default.
6. **The taught 1.5B model comes inside the program** (`rust/app/assets/ask`, 10.6 MB at half precision, read from memory and never
   written to the home). It answers as `ask/fusion`. One the person taught comes before it, and has to beat it first.
   A new `calls::WORDING` needs a new one: a test says so.
7. **Without a taught model that fits, Ask works as it did**, two rounds and all: with the larger model until it's taught, and with
   `models.untaught` in `ask.json` (Settings › Ask).

**Measured** (149 requests, a 4-core server with no graphics card):

| | All 149 | One call (105) | Several (17) | No call (22) | Something missing (5) | Changes not asked for | Each |
|---|---|---|---|---|---|---|---|
| Ask as it is: 1.5B, two rounds | 77 | 57 | 0 | 16 | 4 | 18 | 2.7 s |
| 1.5B, one round, not taught | 31 | 13 | 2 | 15 | 1 | 10 | 11.4 s, with other work running |
| **1.5B, one round, taught** | **100** | 68 | 6 | 21 | 5 | 20 | 6.5 s |
| Qwen3 4B, one round, not taught | 76 | 56 | 5 | 11 | 4 | 18 | 16.8 s, with other work running |
| **Qwen3 4B, one round, taught** | **113** | 80 | 8 | 21 | 4 | 11 | 15.4 s |

The 1.5B model was taught on 531 practice requests (two rounds, 3.6 hours on that server). It gets 34 requests right that Ask as it is gets wrong,
and 11 the other way round: more than luck would give. It's slower, because it reads ten actions before it answers.

The 4B model was taught on the same 531 requests, once through (3.9 hours). It gets 43 right that Ask as it is gets wrong, and 7 the other
way round. Against the taught 1.5B it's 22 and 9: better, though by less than those numbers make sure of (p = 0.03), and it
takes more than twice as long to answer.

**As it ships** (30 December, half precision, and the actions other work had added by then): 97 of 149 right, against 70 for Ask the way it was, on
the same day's actions. At full precision it's 96. Both fell as new actions came (a new one can be nearer, or read like the one that was
meant), so it's worth teaching again when many have. It proposes a change nobody asked for 25 times, the old way 18: a step that deletes or
sends still asks first, and most others can be undone.

**Memory.** Teaching the 4B model took 13.3 GB at its busiest the lighter way, and more than the server's 15 GB otherwise, where Fusion set aside 6.8.
The 1.5B model takes about 7.5 GB the lighter way. `teach::room` now works it out from the model's file, and the lighter way is used
unless the faster one fits in 60% of the computer's memory. So teaching the 4B model wants a computer with more than 16 GB; using it needs 12.

**One-way doors:** the dataset's name `ask-requests` and its rows (`tool_call` with `run` or `way_of`, and `days`), and the folder
`tune/ask/<name>/` in Fusion's home.

## ADR-186: Summaries and podcasts to listen to, and talking to the AI

**Date:** 2026-12-29. **Status:** accepted (the owner: "use AI to summarize things or maybe create summaries or podcasts by using
multiple hosts, or uh, talk to AI even"; the shape and names picked by the thread). Amends ADR-167; builds on ADR-131 and ADR-137.

**Context.** Making an episode took files one by one, had two fixed hosts, and cut long material off at what the model could read.
A summary could be read but not heard, and voice chat was a button inside Ask.

**Decision.**
1. **No new step or service.** A spoken summary is a style (`spoken`) of `make.text`, read by `make.speech` in the `make-episode`
   workflow, as an episode is. `hosts` is a list of `{name, voice}`, one to four; without it, two for a conversation.
2. **What it's made from** may be a file, a collection (`c4`), a person or a topic (`v5`, `e6`), the last days, or what a search
   for its subject finds (`find`).
3. **Long scripts are written in parts, long material is read into notes first.** Fusion's own model has room for 8,192 tokens.
   The length is held to what the material can fill, and the result says when it's shorter than asked (`shorter`).
4. **Each host gets their own voice** in the script's language. With no voice for the language it fails and says so.
5. **When each sentence is said is kept** with the sound (`how.script`), so the words can follow it. `GET /api/made/{id}/script`.
6. **Listening makes nothing:** the page asks for a sentence at a time from `POST /api/voice/speak`. A file is made only by asking.
7. **What one page asks another to do is handed over in memory**, never in an address, so no link can start a run or a microphone.

**One-way doors:** the style `spoken`, the params `hosts` and `find`, the inputs `title` and `sources` of `make.speech`, and
`make-episode` at version 2. Older saved workflows keep working: each is optional.

**Consequences:** the small free model writes about three minutes of talk at a time and can get details wrong; the page and the docs
say so.

## ADR-184: Every local model learns by itself, at night, when the person says so

**Date:** 2026-12-29. **Status:** accepted (the owner asked for it; the shape and the names picked by the thread). Builds on
ADR-103, ADR-126 and ADR-159.

**Context.** The owner wants every model Fusion runs to be taught by itself, not only a language model: each night, when nobody
is using the computer, if it's turned on. The learning loop already freezes, trains, judges, switches and rolls back for
faces, voices, pictures, search by meaning, reranking and speech. It only learns from answers people gave, it runs in the
middle of the day, and a new model (the one behind Ask) couldn't join it.

**Decision.**
1. **Any model can join the loop.** The part of the app that owns a model gives the loop a `Teacher` (`learn/teacher.rs`): the
   dataset it learns from, how it trains, stops and carries on another night, a score for each held-out example, and how it is
   switched. The loop keeps the rest. Without a teacher the loop isn't there.
2. **Luck isn't used by itself.** Before a loop switches without asking, the held-out examples are drawn again a thousand times.
   The new model must come out ahead in nine draws of ten. Otherwise it waits for the person.
3. **One pass a night, off until turned on** (`learn/night.rs`, `<home>/tune/night.json`). A pass is owed from the night's
   start and runs at the first moment the computer is free: nobody there, nothing else busy, on mains power, cool
   (`fusion_vitals::busy::idle`, ADR-185), 5 GB free, no backup running, Fusion not paused. It is checked every five seconds and
   the pass ends when it stops being so, to go on later. While nights are on, the loops start nothing by day; while they're
   off, everything is as it was. No scheduler was added: it is the learning thread's own look every ten minutes.
4. **Examples Fusion makes itself** (`learn/made.rs`), only where they aren't its own guesses: the questions written about files
   and checked by a reader (ADR-118) teach search by meaning; faces the person named teach the face model. Voices, pictures,
   reranking and speech learn from the person's answers alone: most voice names were put there by the model that would learn.
   Whole files, and whole pictures, are kept aside to judge by.
5. **Stored vectors are never rewritten in place.** What is taught for search by meaning, faces, voices and pictures is an
   adapter over a fixed base model. The base vectors stay, a switch applies the adapter to them, and going back is another
   switch: nothing is embedded again, and no switch can leave an index half old and half new. A switch writes one
   more copy of the index, so it happens only for a model that is surely better, never every night for its own sake.
6. **Two models on one adapter.** Search by meaning and reranking share theirs, so a new one that is worse at the other's
   held-out examples by more than 0.01 waits for the person.
7. **Where.** This computer; for speech, one of the person's own nodes when this one can't. Never a rented machine or a
   plugin unless the person set the loop to it. Two nights cut short on this computer, and it asks for another.
8. **The connected AI writes examples only by its own choice**: a yes to that provider by name, which doesn't carry over to another;
   a monthly limit in USD counted by ADR-065's ledger; refused when the model's price isn't known. The page says what the
   provider's terms say about teaching a model with its answers (`learn/terms.rs`, read 2026-12-29). A local reader checks every
   question either way.

**Not done:** a night that rents a machine; examples for the cheap model; questions for reranking.

**One-way doors:** the loop's name `ask` in `learn_runs`, `learn_loops` and the routes; `why = 'night'` in `learn_runs`; the
table `learn_nights` (fusion_tune schema step 8); the routes `/api/learning/night…`; the notification kind `learned`; the
fields of `night.json`.

## ADR-185: Background work gives way when the computer is busy

**Date:** 2026-12-29. **Status:** accepted (the owner asked that Fusion pause by itself, adaptively, when the computer is heavily
used, "by load averages and all that", and that it be intelligent about it). Builds on ADR-159 and the Monitor.

**Context.** Fusion works for hours in the background: transcription, workflows, indexing. The owner had to pause it by hand
to use the computer for anything else, and remember to resume it. A load average alone can't decide: Fusion's own work is
most of it, so a pause at a number would stop Fusion for being Fusion, start it again, and so on.

**Decision.**
1. **One judge, on the Monitor's readings** (`fusion_vitals::busy`): what other programs use of the processor, the load average
   shared out the same way, graphics while Fusion is at rest, memory pressure, heat, battery. Fusion's own programs are taken off
   first, and a local model server's while it answers Fusion. No new sampler, service or dependency.
2. **Steps, not a switch.** Half as much at once, one thing at a time, nothing. A step down needs 10 s, a step up a minute of
   calm at 10 points under the limit, and that minute doubles (up to 15) each time it turned back too soon. Only heat, a battery
   under 20% and memory nearly gone stop everything at once.
3. **It holds what Fusion began, never what a person waits for.** `rest::begin` gives way; `rest::start` and jobs don't;
   `rest::steady` (backups, their checks, snapshots) goes on slowly. A workflow's run gives way when its priority is at most a
   live run's, which backfills and sub-flows of such runs are too. The watcher still takes files a person added or tried again.
4. **It's a second hold beside the person's pause.** `rest::state()`, `paused.json` and `/api/pause` still mean the person's
   pause only. This one has `/api/ease`, ends by itself, and never resumes what a person paused.
5. **Nothing waits for ever.** After 2 hours held, the work gets 15 minutes, one thing at a time.
6. **On by default,** said on every page while work waits, with "Go on anyway" for an hour and a switch in Settings.
7. **"Is the computer idle?" has one answer,** `fusion_vitals::busy::idle(time)`, for work that waits for the night.

**Looked at and not taken:** a pause at a load average (above); running everything at a low priority of the system's (`nice`): it
helps the processor but not memory, graphics or heat, and on Unix a program can't take it back without being root.

**One-way doors:** none. `ease.json` (`{"on": true}`) and the three routes are new; no saved flow or manifest names them.

**Consequences:** no system here says whose work the graphics do, so another program's use of them counts only while Fusion
does next to nothing. A computer that builds all day gets its transcriptions later than before, unless the switch is off.

## ADR-187: Fusion's doors outside the app on Apple's devices are extras, and each reads what the app left

**Date:** 2026-12-29. **Status:** accepted (the owner asked for everything Apple offers that Fusion can use; the names picked by
the thread). Builds on ADR-149, ADR-156, ADR-157 and ADR-163.

**Context.** The app could be asked by Siri and recorded from the lock screen, and nothing else of Fusion showed outside it.
A free Apple account has no notices from a server and no iCloud. Nothing in Fusion may depend on Apple.

**Decision.**
1. **What each door holds is Rust, tested anywhere** (`rust/phone/src/outside.rs`, `apart.rs`); `ios/src/outside.rs` hands it to
   iOS, and Swift has only what Apple offers to Swift alone: widgets, the Focus filter, the on-device model.
2. **The widgets never ask the network.** The app writes `glance.json` (at most eight lines of each kind) in the folder they
   share, and tells iOS to draw them again. A tick runs in the app, which has the pairing.
3. **The device makes its own notices.** It asks Fusion when the app is open, is left, or iOS gives it a moment in the background,
   which can be hours apart. A thing is told once. They're off until the person turns them on. Approve and Reject on a notice
   need an unlocked device.
4. **The device's search** gets the title, the kind and the short description of the 1,000 newest files, and people's names: not
   their text. It's locked while the device is, filled at most every three hours, emptied when it's switched off or unpaired.
5. **While the computer is away**, a question is looked up in the pages kept on the device (ADR-156), and Apple's model on the
   device may word the answer from them. It gets nothing else, says so when they don't hold the answer, and is never asked
   while the computer answers. Without that model the matching pages are shown.
6. **The Watch face has buttons only.** Numbers there would need a folder shared on the Watch and a push from the iPhone.
7. **No widget of its own on the Mac:** it shows the iPhone's.

**One-way doors:** names that placed widgets, shortcuts and Focuses keep. Widget kinds `todos`, `waiting`, `ask`; controls
`ask-control`, `talk-control`, `todos-control`; Watch face kinds `ask`, `record`, `add`, `todos`; the intents `OpenAskInFusion`,
`TalkInFusion`, `OpenTodosInFusion`, `TickInFusion` and `QuietInFocus` with their parameters.

**Consequences:** two new needs in signing: the widgets have the app group, and the Watch's buttons are one more app id of the few
a free account may make in a week. Siri doing any app action stays unbuilt until the owner says yes.

## ADR-188: Where Fusion's home lives, moving it, and one limit on all of it

**Date:** 2026-12-29. **Status:** accepted (the owner asked for the place, the move and the limit, and picked the lock over an encrypted disk). Builds on ADR-039, ADR-147, ADR-150 and ADR-164.

**Context.** The owner wants to choose where Fusion's folder is, move it later, cap everything it takes, and have the data be of
no use to anyone while Fusion is closed. The path of the home is written in many places: stored paths, Keychain accounts, the
phone link, services, backups' ids.

**Decision.**
1. **The home keeps its address; a link there points to where it lives** (a symlink; on Windows a link or a junction). Nothing that
   names the home changes, so keys, phones, services and backups go on as before: a backup finds its earlier snapshots and
   sends only what changed. Paths that come back resolved are turned back to the address (`homeplace::back`).
2. **A note beside the address, `<home>.place.json`,** says which folder it is, by an id that's also in the folder (`place.json`). A
   drive mounted under another name is found by it, and a folder that only looks like the home is never taken for it.
3. **The move copies while Fusion runs,** all but the databases; then the API restarts and, with nothing open, copies the
   databases and what changed, and switches. Every file is written, flushed, read back past the cache and compared by
   SHA-256. Each step is noted first, so a start after a crash finishes it or takes it back (`homeplace::settle`). On the same disk it's a rename.
4. **The old folder is kept,** renamed, until the person deletes it.
5. **A home that isn't there is waited for.** Servers answer 503 with why; other commands stop. No new home is ever made in its
   place. A running Fusion stops when the drive goes.
6. **Not on network drives, folders a cloud drive syncs, or FAT and exFAT:** they lose locks, links or permissions, and SQLite with them.
7. **`total_gb` in storage.json** counts everything. Room is made only from what can be made or fetched again, then what a
   default store takes; then new things are refused (`StorageFull`). A recording that's going, the databases and the copy before an update are never cut short, so
   it can go over by those.

**An encrypted disk image, looked at for the third wish.** On a Mac an encrypted sparse bundle hides everything, names and sizes
too, and has a size of its own. Against it: only a Mac has it (Windows' is in Pro, Linux' needs root), and nothing in Fusion
may depend on Apple; while it's open every program of that user reads it; after a crash it stays open; one damaged band can
lose the file system; and it needs a key of its own. The lock Fusion has (ADR-150) works on every system, holds while Fusion
runs, and is in the backups. It leaves some folders out. The owner was asked, and picked closing
those over a second kind of encryption (2026-12-29): they follow, for archives that are locked.

**One-way doors:** the names `<home>.place.json` and `place.json`, and the link. Going back is `fusion home back`. An older Fusion
follows the link, but doesn't know to wait for a drive: without it, it would make a new home if the link were gone, and stop with an error while the link is there.

**Consequences:** the Mac's Share and Finder extensions can't follow the link out of their sandbox to another drive; the
right-click services can.

## ADR-189: Data as tables: one page and one guarded door for reading the library, files and GitHub in SQL

**Date:** 2026-12-29. **Status:** accepted (the owner asked for what fits from datasette and github-to-sqlite; the shape and
the names picked by the thread).

**Context.** Fusion could list what it has, search it and draw it, but not answer "how many hours did I record each month" or
"which of these rows cost more than 100". The raw SQL tab (System) reads the catalogue as it's stored: names nobody should have
to know, which change between versions, and off by default. Spreadsheets were read as text only. What people keep on GitHub
could only come in as a zip.

**Decision.**
1. **The library as 20 named tables** (`rust/tables/src/library.rs`): recordings, lines, notes, recording_notes, pages, files, people, emails, topics,
   links, claims, tags, collections, projects, todos, and five that join them (speakers, mentions, collection_files, file_people, email_people). They're temporary views over the open catalogue. Nothing is stored, and
   a change to the catalogue's schema is a change to a view, not to anyone's query.
2. **Reading is kept to by SQLite, not by looking at the words.** The file is opened read only; an authorizer lets a query
   read only through those views, refuses every write, `ATTACH` and `PRAGMA`; one statement; 20 seconds; and limits on size.
   A test asks for every real table by name, also behind a query that calls itself after a view.
3. **Files are looked at where they are.** A spreadsheet is read into a database in memory; a SQLite file is opened read only.
   Nothing goes into the catalogue. A file sent from another device is Fusion's copy in `data/`.
4. **GitHub comes in twice from one look:** as rows (`github.db`, opened by `fusion_db` and so locked and backed up with the
   rest), and as Markdown in `added/GitHub`, which the ordinary document flow reads. So search, Ask and the graph need nothing
   new. Issues, comments and commits are asked for only since the last look (`since`); at GitHub's limit it waits until the time GitHub gives.
   The token is the Marketplace's.
5. **Giving away is a file, not a server.** datasette's `publish` puts a server on the internet; here a table is one HTML file
   with its rows, a search box and its licence, which asks nobody for anything.

**A second database file,** `github.db`, is outside "one catalogue" on purpose: it is a copy of something kept elsewhere, can be
deleted and fetched again, and would triple the catalogue's tables.

**Looked at and not taken:** datasette's plugins, its own accounts and its write API (Fusion has all three); its server for
others to query (a page to give away covers it with nothing left running); apple-notes-to-sqlite (ADR-176 brings Apple Notes in,
with folders, pictures and links); GitHub's events and emoji tables; following a repository's code (the nodes read files, and
a clone in a watched folder does it).

**One-way doors:** the names of the tables and their columns (saved queries carry them), `data.json`, `github.db`, and
`added/GitHub/<owner>/<name>/`.

## ADR-190: Asking the graph in Cypher, with a small reader of our own

**Date:** 2026-12-29. **Status:** accepted (the owner asked for what fits from graphqlite; the shape and the names picked by
the thread).

**Context.** SQL over the Data page's tables answers "how many". "How are these two people connected" or "who is heard with
people who know Ash" is a pattern and a path, which SQL can only say with long recursive queries that an AI model gets wrong.
graphqlite adds Cypher to SQLite as an extension written in C, over tables of its own that hold a second copy of the graph.

**Decision.**
1. **`rust/cypher`: a parser and a runner for the part of Cypher that reads,** over a graph in memory. MATCH, OPTIONAL MATCH, WHERE,
   WITH, RETURN, UNWIND, UNION, paths of any length, shortestPath, EXISTS and COUNT, CASE, lists and sums. A word that writes
   is refused by name. 20 seconds, a limit on rows, and a limit on a query's length. No C, no extension to load, no second copy on disk.
2. **The graph is the Data page's tables, joined up** (`rust/app/src/data_graph.rs`), so it shows nothing they don't. It's read
   when it's asked for and kept until the library changes, for at least 30 seconds.
3. **People are the hub:** a topic that is a person is one thing with them.
4. **The same page, routes, saved queries and files as SQL:** its source is `graph`. `CALL pagerank()` and the others are the sums
   the map already uses.

**Looked at and not taken from graphqlite:** writing (the graph is made from the library, and changed there), its tables, and
the rest of its 15 algorithms (the five that answer a question people ask are here; adding one is a line in `call`).

**One-way doors:** the names of things and links (saved queries carry them): Person, Topic, Recording, File, Collection, Project,
Todo, Tag, Claim, SPOKE_IN, MENTIONED_IN, IN, SENT, RECEIVED, ABOUT, TAGGED, PART_OF, FOR, SAID_IN; the five `CALL` names; and `graph` as
a source.

## ADR-191: A folder is searched where it is, by words and by meaning

**Date:** 2026-12-29. **Status:** accepted (the owner asked for what fits from ck; the shape and the names picked by the thread).

**Context.** Search and Ask cover the library. Ask can also run a pattern over the folders its owner allows, but a pattern finds
only what's spelled the same, and nobody but the model could use it. ck searches code by meaning with an index in each folder.

**Decision.**
1. **`rust/app/src/folder_search.rs` puts together what's there:** the allowlist, git's ignore rules and the names of key files from
   `fusion_ask::folders`; sections from `fusion_steps::chunk` (a function, a heading's text); the embedding model search uses.
   Words are ranked by BM25 over sections, meaning by closeness, and the two lists are joined by rank, as the search box does.
2. **Nothing is written in the folder, and no text is kept.** `<home>/lancedb/folders.db` has each file's path, its time and size, and
   for each section its lines and its vector. A result's text is read from the file. The database is locked like the others.
3. **Only a model on this computer reads by meaning.** At most 60,000 sections are kept. The app reads in the background, and gives way like
   other background work; `fusion grep` reads for 8 seconds, or everything with `--meaning`.
4. **For an agent it is `Local`:** it reaches files outside Fusion's own data, so it is asked for as reading a file is.

**Looked at and not taken from ck:** an index in every folder, a watcher, a TUI, and its own MCP server (Fusion's has the action).

**One-way doors:** the command `fusion grep` with its options and exit codes, and `folders.db` (it can be deleted; it's made again).

## ADR-192: A recording is cut by its words, a line at a time

**Date:** 2026-12-29. **Status:** accepted (the owner asked for what fits from audapolis; the shape and the names picked by the thread).

**Context.** audapolis edits speech by editing its text. Fusion has the transcript and "Make a copy" (ADR-166), but no way to leave
something said out of a copy.

**Decision.**
1. **`media.cut` is one more step, and `cut-by-words` one more flow of "Make a copy".** It takes the times of lines, to leave out or to
   keep alone, and the longest silence to leave. The original never changes, so there is no edit list to save and nothing to undo.
2. **Whole lines, not single words.** The transcript has a time for each line, not each word. A cut inside a line would be a guess.
3. **The copy is encoded once, in one run.** Each moment that stays gets its time from the original's own clock, so sound and picture
   don't drift apart however many cuts there are.
4. **Each choice of lines is a copy of its own** (`cut=<hash of what stays>`), so a second clip doesn't replace the first.

**Looked at and not taken from audapolis:** its document format, its editor, and its models (Fusion has its own).

**One-way doors:** the step `media.cut` with `lines`, `keep` and `quiet_s`, the flow `cut-by-words`, and the kind of copy `cut`.

## ADR-193: Sections and kinds of document are the owner's, and birthdays are kept beside people

**Date:** 2026-12-29. **Status:** accepted (the owner asked for "everything … manageable, including the categories of the documents", for
birthdays "like a personal CRM", and for adding documents from the phone and the desktop; the shape and the names picked by the thread).

**Context.** ADR-148 fixed eleven sections and thirty kinds in code. A section of the owner's own was only a name on a document. Every
document needed a person. The phone could only scan. The desktop app's window kept dropped files from the page: Tauri's own drop handler takes them.

**Decision.**
1. **What the owner changes is stored, what Fusion ships isn't.** `paper_sections` and `paper_kinds` hold only differences: a name, a place, an
   order, "taken away", and whole kinds of the owner's own (`own_<slug>`). A better rule in a new Fusion still reaches everyone, and anything
   Fusion came with can be put back.
2. **Nothing done to a section or a kind deletes a document.** A section taken away moves its documents and kinds where the owner says. A kind
   taken away stops being suggested; documents filed as it stay. *Other* (`other`) can be renamed, not removed, so there's always somewhere to go.
3. **A kind of the owner's is rules too:** words that are on it, and fields found by their names. No model is taught or asked.
4. **A document may be nobody's**, when the owner files it so. A suggestion with nobody still asks whose.
5. **Birthdays are rows of their own (`person_dates`), on the person's voice.** Kind (`birthday`, `anniversary`, `other`), month and day, a
   year if it's known, a note, and how many days before to be reminded. Merging people carries them along. `date:<id>` is how @ refers to one.
6. **One that a document says is asked about once** (`person_date_answers`), as relationships are. Nothing comes from a face or a voice.
7. **The reminder is one notification of the kind `birthday`**, before and on the day, checked by the running app; a phone sets its own notices from
   the list, so they come with the computer off.

**Looked at and not taken:** tags as sections (a document would be in several places, and moving one would mean two edits); reading calendars (ADR-201's).

**One-way doors:** catalogue extension `fusion_papers` step 2 with the four tables above, ids `own_<slug>`, references `date:<id>`, the page
`/birthdays/<id>`, the notification kind `birthday`, and the phone's calls `papersetup`, `papersection`, `papertype`, `dates`, `date` and `notdate`.

## ADR-194: Files: your folders as they are on disk, with stars, a trash and earlier versions

**Date:** 2026-12-29. **Status:** accepted (the owner asked for Fusion to replace Google Drive; the shape and the names picked by the thread).

**Context.** The Library shows every file by its day and kind. Nobody could see the folder a file is in, make a folder, rename or move
anything, or get a deleted file back, which is what people open Drive for every day.

**Decision.**
1. **A folder in Fusion is a folder on disk.** `rust/files` (fusion-files) lists what is there, so Finder, Explorer and Fusion always
   agree, and leaving Fusion leaves an ordinary folder. The roots are `<home>/added` (My files), `<home>/from-devices` and each watched
   folder on this computer. Nothing outside them is shown or changed; links and hidden names are refused.
2. **A file keeps its id.** Rename, move, a new version, the trash and back again all change `path` in one transaction with the rename
   on disk, after a line in `files_moving`; a stop halfway is undone at the next start. Transcripts, faces, tags and links stay.
3. **The trash is a folder beside the files** (`.fusion-trash` in each root, the same disk, so nothing is copied). `resources.state` is
   `trashed`, and a recording's `media_class.chosen` is `trashed`, which every list and search already leaves out. After 30 days the
   file is deleted; the row stays as a missing file's does.
4. **A replaced file is an earlier version**, kept in `.fusion-versions`. Going back keeps what was there as a version too.
5. **Six small tables in the catalogue** (`files_star`, `files_folders`, `files_trash_entries`, `files_trash`, `files_versions`,
   `files_moving`), made when first needed. A folder has a number only once something needs to name it: a star, or an @ link.
6. **Deleting for good is the person's alone.** An AI can put things in the trash and take them out; `POST /api/files/empty` and
   `DELETE /api/files/versions/{version}` are out of its reach.
7. **A link opens one file or folder for whoever has it** (`files_links`). `/s/<link>` is 32 random bytes, needs no sign-in, and is
   answered here and at the tunnel before the app's own sign-in. It ends on a day (a week unless said) or when it's stopped, may have a
   password (Argon2id; ten wrong ones a minute at most, all of a link's together), follows the file when it moves and opens nothing
   while it's in the trash. A visitor reads what's in the folder and nothing beside it: hidden names, links on disk and `..` are
   refused, a web page or an SVG is only ever saved, and no page tells where the file is on the computer. There is no way in until the
   person opens one (their own tunnel, or Cloudflare's quick one from the Files page), and making a link is a step an AI asks about
   first, as sending something is.
8. **A phone keeps only the files the person picks**, in its own storage and out of its own backups. Nothing is fetched again by itself.
   Pairing with another Fusion, unpairing, or being unpaired from the computer removes them all.

**One-way doors:** the reference `folder:<id>`, the state `trashed`, the two hidden folders' names, and the tables above. (`/s/<link>`
isn't one: links end, so another form can be answered beside it.)

## ADR-195: Photos by day, edits beside the file, and Google's own download

**Date:** 2026-12-29. **Status:** accepted (the owner asked for photos good enough to replace Google Photos; the shape and the names picked
by the thread).

**Context.** Faces, picture search, duplicates and the way out of iCloud (ADR-151) were there, but no page to look at one's photos: a list of
files in the order they came. Pictures are resources (`x12`) and videos are media (`m3`), in two tables. Most people's photos are at Google.

**Decision.**
1. **One crate, `rust/gallery`, one table, `gallery_items`.** It has what only this page needs: when a photo was put away, and how it's shown.
   Everything else is read from where it is: albums are collections, people come from faces, favourites from the shared star, places from GPS facts.
2. **The order is kept in memory, not in the database.** Every photo's day, size and place is read once and again when the library changes. The
   page asks for the days first, then only for what's on the screen.
3. **A photo's day is when it was taken by the clock there.** From its own facts, else the time in its file's name, else the file's date, which
   is shown as unsure and never used for memories.
4. **An edit is a line of JSON beside the file** (`turn, flip, angle, crop, auto, light, contrast, colour, warmth, grey`), drawn when the photo is
   shown. The file never changes, there is no second copy, and "as it was taken" is always one press away. Only this page draws it so far.
5. **HEIC is read by heif-oxide** (Rust, MIT or Apache-2.0) on Linux and Windows. A Mac keeps its own reader. FFmpeg stays for AVIF.
6. **Google's download is one more export of `rust/photos`.** The same folders, list, checks and page; its own state file, so the two imports
   don't mix. What Google knew and the file doesn't say goes in the `.xmp` beside it, with names as `PersonInImage`, never as a face.

7. **The iPhone's camera roll goes by itself, once it's turned on.** The app asks for each photo's own files, checks by content that Fusion
   doesn't have it, and hands it to the outbox. It only reads the camera roll. Wi-Fi only until mobile data is allowed.

**Looked at and not taken:** Immich and PhotoPrism as a server beside Fusion (another database and service), and writing edits into the files.

**One-way doors:** the table `gallery_items` and its edit JSON, `/api/gallery…`, `photos-google.json`, `photos-google-albums.json`, the folder names
"Photos from Google" and "Live Photo videos", a Live Photo's film sent as `<photo>.live.mov`.

## ADR-196: Email is a whole mail app, and only the person sends

**Date:** 2026-12-29. **Status:** accepted (the owner asked for a redesign to "match it with the Gmail or something", so it "could be
user's primary email client as well", with "add to documents" on what an email holds; the shape and the names picked by the thread).

**Context.** ADR-122's Inbox showed what the library took and what it held back. It could not be anyone's mail app: no folders, no
sending, nothing told to the server.

**Decision.**
1. **The server stays the truth.** Each account's folders are read (`mail_folders`, `mail_places`: which message is where), the newest
   first, and kept in step. What a person does shows at once and waits in `mail_ops` until the server has been told, so it works with no
   connection. When the server refuses, it's put back and said.
2. **One message, one row.** `mail_inbox` stays the table of messages; a message in two folders is one row with two places. Bringing in
   the whole mailbox (`whole` on an account; new ones have it) fills Email. The library still takes only what ADR-122 says is worth keeping,
   and nothing from spam, the bin or drafts.
3. **A message is shown as a page that can do nothing.** Its HTML is read with html5ever and written again from a list of what's allowed,
   shown in a frame with no scripts, under a policy that lets it load nothing. Pictures from the web are left out until asked for.
4. **Only the person sends.** Sending is a press on the page. `POST /api/mail/drafts/{id}/send` is in the actions' `never()`: the assistant,
   Ask, MCP and workflows can make a draft, not send one. `out.email` still writes only to the account's own address (ADR-167).
5. **Sending can't happen twice.** A message waits 10 seconds (Undo), gets its Message-ID before it goes, and one that was with the server
   when Fusion closed is marked `unsure` and never sent again by itself. Bcc is never in the message.
6. **A draft is here only.** It isn't put on the server, so a half-written one isn't in two places.
7. **Add to documents is Documents' own form** (ADR-148, ADR-193), on the attachment's own file or the email's.

**One-way doors:** the tables `mail_folders`, `mail_places`, `mail_ops`, `mail_drafts` and `mail_words` and the columns added to `mail_inbox`
(schema steps 6 and 7), the account settings `whole`, `from_name` and `signature`, and the views' names in `/inbox?view=`.

## ADR-197: One @ that links anything to anything, and links read both ways

**Date:** 2026-12-29. **Status:** accepted (the owner asked: anything, anywhere, connects to anything with @; the shape and the names
picked by the thread).

**Context.** @ worked in notes, in two kinds of comment and in Ask. A to-do, a home, a collection or a paper had plain boxes, only
some things said what mentioned them, and the tables of what can be linked were kept in four places.

**Decision.**
1. **`rust/reads/src/links.rs` is the one place that knows what can be linked** (`KINDS`: how it's written, the page it opens) **and
   where people write** (`WRITTEN`). A new kind, or a new place, is a line there. `web/src/mention/refs.ts` has the same table of kinds.
2. **A mention stays in the words, and nowhere else.** It's a Markdown link in the text, as in comments since PR 328. What links to
   a thing is read out of what was written when it's asked for, so there is no index to go out of step. Looking is a `LIKE` per place,
   over tables one person writes by hand.
3. **A pair linked by hand is a row in `thing_links`** (catalogue extension `fusion_links`, made with the first one). It has no direction.
4. **A kind that isn't there yet reads as nothing.** `date:` looks for a table of birthdays; without it, none is offered, so that feature
   can arrive before or after this. A folder of Files gets its lasting id (ADR-194) when @ offers it or its details are opened.
5. **Links follow a merge.** Merging two people rewrites the mentions in what was written, and keeps the words as they were
   (`SAYS` in `catalogue/src/people.rs`). Unmerge puts them back, unless they were changed since. Someone who is mentioned or linked
   stays when their last recording goes to someone else, and forgetting a person takes the link off their name in what was written.
6. **They don't leave Fusion.** Text for an email, an export or a model is `pages::plain`: the name, without the link.
7. **One part in the web app:** `useAt` for any box, `MentionArea` for a text box, `Said` to show it, `Linked` for what a thing is
   linked with. No page has its own.

**One-way doors:** the references `todo:<id>`, `date:<id>`, `mail:<id>`, `folder:<id>` and their pages (`/todos/<id>`, `/birthdays/<id>`,
`/inbox?id=<id>`, `/files?folder=<id>`), written into people's text; the table `thing_links`. The rest were already in use.

**Not decided:** links between two people's Fusions (families, Mastodon, Matrix). A reference is only this library's number, so one from
elsewhere needs a prefix that says whose it is; nothing here is in the way of that.

## ADR-198: A note of your own is a Markdown file with a page beside it

**Date:** 2026-12-29. **Status:** accepted (the owner asked for "Gmail, Notion, Drive, all in one"; the shape and the names picked by the thread).

**Context.** Every thing had a page of notes (`pages`, by target), but there was no note that is only a note: nothing to press "New" on, no
pages inside pages, no versions, no trash. Notes brought from other apps (ADR-176) were files to read, not to write in.

**Decision.**
1. **A note is an ordinary resource,** `x<id>`: a Markdown file in `<home>/added/Notes/My notes`. Search,
   Ask, collections, homes, tags, @, datasets and backups take it as they take any document. Its page is the one `x<id>` already had in
   `pages`, at `/notes/x<id>`. There is no second kind of page and no new store of words.
2. **The page is what's edited, the file is what's kept for everyone else.** `rust/pages` writes the file from the page's blocks a few
   seconds after the last change. A note whose words are only in its file (brought in, or made with text) opens from the file, and its
   page begins with the first change. Opening one changes nothing.
3. **Where notes are is a table,** `note_tree` (parent, place, icon, star, template, day, where it came from), in `fusion_pages`' own schema
   beside the catalogue's. Moving one changes the table, not the file. Folders are rows with no file (`n<id>`). The imported tree is read into it once.
4. **Saves are merged, not replaced.** `PUT /api/pages/{target}` merges the Yjs state it's sent with what's kept, says what others wrote
   since, and refuses a page that isn't the kept one (409, open it again), as after an older version is put back.
5. **Versions are Yjs states,** at most one every ten minutes, thinned as they age (`page_versions`).
6. **There is one trash,** Files' (ADR-194). A note put there from either page is in both, and a note's file renamed in Files is
   the note renamed.
7. **A row of a collection that opens as a page is a note in the collection.** No new kind of row; its columns show on the note.

**Looked at and not taken:** blocks as rows of a database (what Notion and AFFiNE do): nothing else could read the notes. The file as the
only copy: canvases, tables' columns and two windows at once don't fit in Markdown.

**One-way doors:** the addresses `/notes`, `/notes/x<id>`, `/notes/n<id>`; the routes under `/api/my-notes`; the tables `note_tree` and
`page_versions`; the folder `added/Notes/My notes`; and how blocks are written as Markdown (a thing in a page is a line `[title](address)`).

## ADR-199: Important email is decided by rules, and a phone is told by Web Push

**Date:** 2026-12-29. **Status:** accepted (the owner asked for "a notification on my Apple Watch and my phone if there is an important
email"; the route, the rules and the names picked by the thread).

**Context.** The owner's Apple account is a free one, so Fusion's iPhone app can't be sent notices by a server; what it makes itself
(ADR-187) comes when iOS lets it look, which can be hours. Email is useful only in minutes. Nothing may depend on Apple.

**Decision.**
1. **Web Push, from Fusion itself.** Since iOS 16.4 a web app on the Home Screen can be sent notices with no developer account, and an iPhone
   passes them to its Watch. Android and desktop browsers take the same. There is no server of Fusion's in between: `rust/push` signs
   (RFC 8292) and locks (RFC 8291) each notice for one device and gives it to that device's maker. It needs an https address, which is
   the app through the tunnel behind its sign-in (ADR-140).
2. **It only sends to the four makers' own services** (Apple, Google, Mozilla, Microsoft), whatever address a page gives, and no AI can add a
   device.
3. **It hears the one notifier every notice goes through.** Quiet hours and kinds turned off hold for phones too. `email`, `approval` and
   `briefing` are told from the start; any other kind can be ticked. A new kind is a line in `fusion_reads::notify::KINDS` (and in
   `fusion_push::devices::TOLD` to be on from the start).
4. **Important is rules, not a model:** from someone known, an answer, an ask, a warning from a known and vouched-for sender. Free on any
   computer, the same every time, and each says why. In order: the owner's mark on the message, never, always, words, the rules. A model
   could be one more reason later; it would never be the only one.
5. **Important isn't relevant.** Relevant (ADR-122) decides what comes into the library, important what tells the owner. The redesigned
   Email page uses this same mark.

**Looked at and not taken:** ntfy, Pushover and the like (an account or a server more, and most can read the text), Telegram (stays; it
can say all this already to who has it), iMessage or a calendar alarm (tricks that depend on Apple), a paid Apple account.

**One-way doors:** the notification kind `email`; `mail-important.json`, `push.json`, `push-key.json` (a new key ends every
subscription); columns `important`, `important_why`, `important_by` (fusion_mail step 8); `/api/push…` and `/api/mail/important`.

## ADR-200: The morning and evening briefing is put together by rules, and a podcast episode is the same words read aloud

**Date:** 2026-12-29. **Status:** accepted (the owner asked for a podcast in the morning of what matters today and one in the evening of
what happened and what's coming; the shape and the names picked by the thread).

**Context.** Fusion knows the to-dos, who wrote, birthdays, papers that run out, what sites brought and the day itself, each on a page of its
own. ADR-186 can read a text aloud or talk it through. A summary written by a small local model gets times and names wrong, and needs a model.

**Decision.**
1. **Rules gather and rules word it** (`rust/briefing`: `gather`, `words`). A time or a name is always the one that was gathered. It's
   instant, free, works with no model, and is made anew each time it's opened, so nothing about the day is stored to say it.
2. **It works with nothing chosen:** Home has a card with Listen. Nothing is made or told by itself until the owner turns that on, for the morning
   and the evening apart (time, days). The rest is optional: parts, length, voices, speed, how long episodes are kept.
3. **An episode is the flow `make-briefing`:** the step `make.briefing` gives the text and a script, and ADR-186's `make.speech` reads it. It's
   in Make and in the private podcast feed like any other. A conversation written by the owner's AI is `make-episode` with the briefing as its
   source; if that fails, the plain one is made.
4. **The clock is a thread in the app,** as birthdays and feeds have. It starts early enough to be ready on time, catches up for six hours after sleep,
   makes one a day at most, and tells with one notification of the kind `briefing`.
5. **Old episodes are deleted after two weeks by default,** only those this made by itself, never anything else.
6. **What strangers wrote is hardly read out:** titles and names in one line, without addresses; never the notes of an event.

**Looked at and not taken:** a node in the default flows of files (a briefing has no file); a model that writes it by default.

**One-way doors:** the step `make.briefing`, the flow `make-briefing`, the notification kind `briefing`, `<home>/briefings.json` and
`briefings-made.json`, the page `/briefing`.

## ADR-201: Other calendars are read by their iCal address, and never written

**Date:** 2026-12-29. **Status:** accepted (the owner asked for events and calendars in the briefings; the shape and the names picked by the thread).

**Context.** Fusion couldn't read a calendar. Google, Apple and Outlook each have their own API with an app to register and a sign-in. All three
also give a calendar's address in iCalendar format (RFC 5545), and invitations in email are the same format.

**Decision.**
1. **One reader for all of them** (`rust/calendar/src/read.rs`): an address or an `.ics` file. No app to register, no sign-in.
2. **Only read.** A change is made where the event lives. The owner's own events are Fusion's, in files, and can be taken out as `.ics`.
3. **The address is a secret.** It stays in `<home>/calendars/calendars.json`, readable by the owner alone, and is never given back by the
   API, never in an error or a log.
4. **Invitations come from email already read.** From somebody linked in People they go on the calendar; from anybody else they wait for a yes, since
   a stranger's invitation on the calendar is a known way to send junk. Nobody is answered.
5. **Files, not the catalogue:** calendars are read again whenever needed, so there's nothing to migrate.

**Looked at and not taken:** CalDAV (a password for each service), Google's and Microsoft's calendar APIs (an app to register), EventKit on a Mac
(Apple only, and asks for a permission); each can come later behind the same `Book`.

**One-way doors:** the files in `<home>/calendars/`, the page `/calendar`, `/api/calendar`.

## ADR-204: Email rules are searches, and only the person's own words decide what happens to their mail

**Date:** 2026-12-30. **Status:** accepted (the owner linked Flectar Mail, Hyperbox, Mailcraft and Noura: take what makes sense; the choice and the
names picked by the thread).

**Context.** Email is a whole mail app since ADR-196. What people miss first after Gmail is tidying by itself (filters, mute, block), and the small
things of a good one: templates, a nudge when nobody answers, a sign-in code to copy, an account set up from its address.

**Decision.**
1. **A rule is a search and what to do with what it finds,** in the language of the search box, so there's one thing to learn. It marks as read,
   stars, or puts mail in one place. There's no rule that sends, answers or forwards: only the person sends (ADR-196), and forwarding by rule is how a
   stolen mailbox leaks.
2. **Rules run here, once for each new message,** through the same acts a person has, so the server and every other mail app see it and Undo works.
   They don't run while Fusion is off. A message moved back stays (`ruled`), and mail older than a week when it comes is left alone.
3. **Block is a rule to spam.** Mute is a mark on the conversation (`muted`); its answers go to the archive.
4. **A reminder is on the sent message** (`nudge`): the conversation shows in the inbox when the time has come and nobody but a machine has written
   since. Nothing is moved on the server.
5. **Codes are found by rules** (`codes.rs`), never by a model, and shown for an hour.
6. **An account's servers are found from the domain:** providers Fusion knows, the domain's own autoconfig file, Thunderbird's public list, then who takes its
   mail (MX). Only the domain is sent, over HTTPS, when an address is typed whose provider isn't known. A server without TLS is never offered.
7. **Rules, templates and searches are in `mail.json`,** three short lists: no new store.

**Where it came from.** Ideas only from Flectar Mail (AGPL-3.0) and Hyperbox (GPL-3.0-or-later): Fusion is MIT, so none of their code is here.
Mailcraft (MIT or Apache-2.0) gave the idea of search with OR and groups; the code is Fusion's own. Noura has no mail in it. New to `rust/mail` and already in the binary:
`quick-xml` and `hickory-resolver` (MIT; MIT or Apache-2.0).

**Looked at and not taken:** Sieve (few big providers let an app set it, and Gmail none), JMAP (Fastmail alone among the big ones), PGP and S/MIME
(few people have a key; a page of its own), a model that sorts mail (rules say why).

**One-way doors:** `rules`, `templates` and `searches` in `mail.json`; the columns `muted`, `ruled`, `nudge`, `code` of `mail_inbox` and `remind` of `mail_drafts`
(mail schema 9 and 10); `/api/mail/own`, `/api/mail/rules`, `/api/mail/servers`.

## ADR-207: Mattermost channels are read into files, and one shared part answers from any chat app

**Date:** 2026-12-30. **Status:** accepted (the owner asked to connect any existing Mattermost channel for reading in, and to let people talk to
Fusion there; the shape and the names picked by the thread).

**Context.** The Telegram bot had its own way of asking Fusion and of writing answers. Chats exported from WhatsApp and Telegram already become
conversations, a part a day. Mattermost has a documented API that needs no app to register, on servers people run themselves.

**Decision.**
1. **A channel's day is a file** (`<home>/mattermost/<server>/<channel>/<day> <channel>.json`, `fusion_chat: 1`), in a watched folder, so everything
   after that is what any document gets. The day is written again when it changes. No table of messages, no queue.
2. **The form is any chat app's,** not Mattermost's. `document.read` knows it beside WhatsApp's and Telegram's; another app only has to write it.
3. **Read as the owner, answer as a bot.** The owner's own session sees the channels they're in; a bot only those it was added to. Either half works
   alone. Fusion calls the server (REST and its WebSocket); no webhook, no port.
4. **Who wrote is linked, never made** (step `chat.people`): by an email address linked to somebody, else a name that's exactly one person's.
   `resource_people` rows with `by = 'step:chat.people'`, replaced each time the day is read.
5. **The bot answers the owner only.** The owner is the account signed in with, or whoever sends the pairing code. Others are added one by one with a
   plain warning, since an answer can come from anything in the library. In channels it's silent until that's turned on.
6. **`rust/chatapp` is what chat apps share:** pairing, secrets, asking through `/api/talk`, sources, formatting, commands, and making a stranger's
   text harmless. Telegram uses it too; the next app brings its client and its settings page.

**Looked at and not taken:** a Mattermost plugin or slash command (an administrator has to install it, and the server would have to reach Fusion);
outgoing webhooks (the same); a table of messages; alerts and approvals through Mattermost (Telegram and the phones have them; can come later);
showing the people added only a part of the library (needs permissions Fusion doesn't have).

**One-way doors:** the file form `fusion_chat` 1 and its folder; the step `chat.people` and `document` flow version 8; `mattermost.json`,
`mattermost-state.json`; secrets `mattermost_<id>_token` and `mattermost_<id>_bot_token`; `/api/mattermost`.


## ADR-202: Calendars and contacts are kept in step with other services over CalDAV and CardDAV

**Date:** 2026-12-29. **Status:** accepted (the owner asked for calendars and events to be first class, with CalDAV, and for contacts with
syncing; the shape and the names picked by the threads). It takes the place of what ADR-201 says of CalDAV and of never writing.

**Context.** ADR-201 only reads other calendars. A calendar that's lived in has to be changed where one is, and be the same on the phone.
iCloud, Google, Fastmail, Nextcloud and most others speak CalDAV and CardDAV, which are nearly the same protocol; Microsoft speaks neither.

**Decision.**
1. **One client for both** (`rust/dav`, fusion-dav): finding what's there, what changed since last time, reading and writing by version (`If-Match`,
   so nothing newer is ever written over). It knows nothing of events or people: `rust/calendar` and the contacts bring those.
2. **One list of accounts** (`<home>/dav-accounts.json`, no passwords): signed in once, an account serves calendars and contacts.
3. **Passwords where email's are** (`rust/signin`, taken out of fusion-mail): the vault file `mail-secrets.json`, under `dav-<id>`. An email
   account's app password can be used again without typing it.
4. **Google by its own sign-in,** the only way it allows for these, with the person's own app as for email (ADR-167). The browser comes back
   to the same page as email's, so an app registered for email needs no new address.
5. **A password goes to its own server only:** over https (or on the person's own network), and never on to another site a redirect names.
6. **The calendar is a calendar, not a list** (`rust/calendar`, from 2026-12-30): an event is kept as the iCalendar text its server gave, and
   a change is made to that text, so what Fusion doesn't know of stays in it. What's changed here is done here first and waits its turn
   (`items.rs`' queue): without a connection everything works, and when the server has something newer, the change is made again on that.
   Deleting wins over changing. A change a server refuses stays on the event with the reason. Undo puts the text back.
7. **An event is a resource like any other:** `event:<id>`, sixteen hexadecimal digits, opens at `/calendar?event=<id>`. `calendar_events` in the
   catalogue has a row for each, for search and links; it's made again from the files and holds nothing of its own. `@` in an event's notes
   stays a link in Fusion and is only the name in what's sent, so no address of Fusion's leaves it.
8. **Reminders are Fusion's for its own calendars.** For an account's, the phone reminds already, so there they start off. The notice's kind
   is `event`.
9. **Fusion writes to no guest.** (Since ADR-228 it does, once the person says so.) Guests are shown and never added, since a server emails them; an answer to an invitation is given by the
   calendar's own service. Changing one with guests needs `guests: "told"`, which makes an AI's step one that asks first.

**Looked at and not taken:** RustiCal (a server, and AGPL: ideas only), Google's and Microsoft's own APIs (one more each to keep up with),
CalDAV's Digest passwords (old, and no large service asks for them), a server of Fusion's own for other apps to sync from (later, maybe).

**One-way doors:** `<home>/dav-accounts.json`, the secrets' names `dav-<id>`, `<home>/calendars/<id>.items.json`, the calendars' kinds `local` and
`caldav`, the reference `event:<id>` and its address, the catalogue's table `calendar_events`, the notice kind `event`.

## ADR-208: Save to Fusion, a browser extension with a key of its own

**Date:** 2026-12-30. **Status:** accepted (the owner: "Analyze lense and being in any features we need"; the shape and the names picked by the
thread). Builds on ADR-152.

**Context.** Lense has a web clipper. Fusion could read an address, which misses pages behind a sign-in, what was selected, and what a page's
own scripts draw. The bookmark of ADR-152 only opens a window with the address.

**Decision.**
1. **One extension for Chrome's family and Firefox** (Manifest V3, plain files in the binary, no build). Fusion writes its folder; the person adds
   it by hand, since the shops need an account.
2. **It saves the page as it's seen**, read in the browser with Mozilla's Readability (Apache-2.0), as a web page file through the same outbox as
   everything sent to Fusion. A selection, a part pointed at, a link, a picture and a PDF go the same way.
3. **It has a key of its own, made in the browser.** The person sees the same eight letters in both windows and allows it once. Fusion keeps the
   key's SHA-256 only (`<home>/browsers.json`). The key opens three calls under `/browser/v1/`: who am I, the names to choose from, and send. It
   opens nothing in the library, and it's taken away under Capture › Browser.
4. **What's saved while Fusion is closed waits in the browser** and goes when it's open again.

**One-way doors:** `/browser/v1/`, the extension's Firefox id `save@fusion.app.adeelahmad.net`, `browsers.json`.

**Consequences:** another program on this computer that knows the key could add things. It couldn't read any.

## ADR-209: A clip is a place in a recording, not a file

**Date:** 2026-12-30. **Status:** accepted (the shape and the names picked by the thread; from Lense's clips).

**Decision.**
1. **A clip is a recording, a start, an end and a name** (catalogue extension `fusion_moments` v1, table `moments`, made at the first clip). It
   plays from the recording in the app's one player, several of them back to back. `media.cut` (ADR-192) makes a file when one has to leave Fusion.
2. **`k<id>` names a clip** beside `m`, `x`, `v` and the rest, so a collection holds clips in the person's own order (ADR-175): no second kind of
   playlist.
3. **Not `/api/clips`:** those are the clipboard's (ADR-138). A clip's routes are `/api/moments`.

**One-way doors:** the table `moments`, the reference `k<id>`, `/api/moments`, the page `/clips`.

**Consequences:** a recording forgotten takes its clips along. An older Fusion ignores the table and shows collections without their clips.

## ADR-210: A question asked again keeps the first answer

**Date:** 2026-12-30. **Status:** accepted (the shape and the names picked by the thread; from Lense's chat).

**Decision.**
1. **The conversation in the catalogue is always the version shown.** Asking a question again, changed or not, moves it and all that follows to
   `versions` in ask.db, whole. Showing a version swaps the two. Every reader of conversations (search, exports, what the next question knows, an
   older Fusion) needs no change.
2. **Any question, not only the last.** A later question's versions go with the conversation they were in and come back with it.
3. **Marks (`ratings`) are on an answer's run,** so they stay with it. An answer marked not good is never offered for teaching Ask's model.

**One-way doors:** none that matter outside ask.db: both tables only add.

**Consequences:** search finds the version shown, not the others. What an answer changed in Fusion stays changed when it's asked again.

## ADR-214: What the AI reads gives it no orders

**Date:** 2026-12-30. **Status:** accepted (from Lense's own defence, MIT, the same author; the shape picked by the thread).

**Context.** Ask, the assistant and agents read email, web pages and documents, and can change things (ADR-154, ADR-205). Text can be written to
steer them.

**Decision.**
1. **Marked, not filtered.** A tool's result goes to the model between two markers with a code made from the text and a secret of the running
   program. Control words of chat templates in it are broken up by a space. The markers are put on as the messages leave, never kept.
2. **Orders are told, and change what's allowed.** A short list of patterns (English) finds text that speaks to an AI. The person sees a note, and
   from then on whatever isn't only a look asks, in Autopilot too and whatever was allowed before. *Allow everything* stays what it says.
3. **No made-up addresses.** Once anything was read, an address that isn't in the person's words or in what was found isn't opened, and an action
   that carries one asks first: an address is how what was read would get out.
4. **Fusion's own small model** gets the control words broken up and no markers, which would confuse it more than help; it has no tool that changes
   anything.

**One-way doors:** none.

**Consequences:** a web address the model remembers by itself has to be searched for first. A page about prompt injection makes a conversation
careful; a new conversation isn't.

## ADR-211: Other apps ask the library at an OpenAI-compatible address

**Date:** 2026-12-30. **Status:** accepted (the shape and the names picked by the thread; from Lense's own such address).

**Context.** MCP lets an AI app read the library, with that app's own model. Many chat apps, note apps and scripts only know how to talk to a
model at an OpenAI-compatible address.

**Decision.**
1. **The library is a model:** `/library/v1/models` lists `fusion` and `fusion-deep`; `/library/v1/chat/completions` asks Ask. The answer ends
   with what its citations stand for, since the other app can't open Fusion's pages.
2. **It only asks.** As for `/api/talk`: no change, no action, no folder, whatever the request says. An app's own tools are ignored.
3. **A key for each app** (`fak_…`, shown once, its SHA-256 in `<home>/app-keys.json`), made under Settings › Apps that ask. The key opens those
   two calls and nothing else; Fusion's own token doesn't open them.
4. **This computer and the mesh only,** as the rest of the API. Not through the tunnel.
5. **What's asked is kept in Ask,** so the owner sees it. An app that sends back an answer it got goes on in the same conversation.
6. **Streamed answers come at the end,** with a sign of life every ten seconds: Ask can start an answer again, and words sent can't be taken back.

7. **An AI may list the apps and take a key away, never make one:** the answer is the key.

**One-way doors:** `/library/v1/`, the model names `fusion` and `fusion-deep`, `app-keys.json`.

## ADR-226: The vault can have a passphrase of its own, and Fusion forgets what's in it while it's locked

**Date:** 2026-12-30. **Status:** accepted (the owner asked for encryption "like a vault usually is", and picked "Add both" on the card that
offered this and a second lock on phone calls).

**Context.** The vault of ADR-150 is locked with the key of everything else, which the computer keeps and Fusion takes by itself. So whoever sits at
the unlocked computer sees what's in it, as does any AI that may read the archive. A password manager's vault doesn't work like that.

**Decision.**
1. **A random key of its own that this computer doesn't keep.** `<home>/vault/lock.json` has it twice, by AES-256-GCM: under
   Argon2id (256 MB, 3 passes) of the vault's passphrase, and under HKDF-SHA256 of the recovery key, which can so still save what's in it. Off until
   the person sets a passphrase; nothing in an archive changes before that.
2. **A file with that key starts with `FVAULT1` and a zero,** and is rclone's crypt format after it. So what it is shows while the key isn't there,
   backups take it as it is, and nothing takes it for a file of the home's key.
3. **Locked, the words aren't there.** Hiding rows in every query of every page, tool and step would fail at the first one forgotten. So what was
   found in a file (every row that goes with it when it's forgotten, names in the graph known from it alone, what steps remember, vectors, the
   runs' record) leaves the databases for `found.json` in the file's folder, with the vault's key, and comes back when it's opened. A row other
   things point to by number stays, with nothing in it but "In the vault".
4. **Written and read back before anything is deleted,** in one transaction of the catalogue. Stopped at any point, the next lock or the next start
   finishes it. While it's open, `open.key` has the key under the home's, for that; it goes when the vault locks.
5. **It locks itself** after 10 minutes without use, when the clock shows the computer slept, and when Fusion closes. After five wrong tries each
   next one waits, up to five minutes.

**What it doesn't do.** The key is in memory while the vault is open, also while the computer sleeps, until it wakes. What the person made from a file
before (datasets, chats, notes elsewhere, exports, shares) and backups from before stay as they are. Deleted words can stay in the search
index's own pages until they're written over, under the home's key. Sizes, dates and a file's ending show. No fingerprint yet: the system's prompt
would need the key kept on the computer, which is a choice of its own.

**One-way doors:** `vault/lock.json`, `vault/open.key`, `vault/<folder>/found.json` (all `format` 1), the first eight bytes `FVAULT1\0`, the column
`sealed` of `vault` (its schema 2), `/api/encryption/vault/{passphrase,open,used,close,change,plain}`.

## ADR-212: Long videos stream in pieces made as they're watched (HLS), with FFmpeg and hls.js

**Date:** 2026-12-30. **Status:** accepted (the owner asked for something like PeerTube's WebTorrent, then for smooth streaming built on what
exists; the pieces picked by the thread).

**Context.** A video the browser can't play waited for a whole 720p copy to be made and kept on the disk. A heavy one over the tunnel or a
shared link stopped again and again, since only the original could be sent. PeerTube itself stopped playing by WebTorrent in version 6 and
plays HLS; sharing pieces between viewers helps when many watch at once, which one person's archive never has.

**Decision.**
1. **HLS** (RFC 8216), the format every phone and Safari play by themselves, Chrome and Edge since 2025, and VLC and mpv too.
2. **FFmpeg makes the pieces.** It's already how Fusion reads video (ADR-032), run as a separate program. No new crate: the playlist is worked out from
   the video's length before anything is made, about twenty lines of text.
3. **Made on request, a few seconds ahead, kept only in memory** (64 MB). FFmpeg writes to a pipe and waits when nobody reads it. Nothing goes to
   the disk: a computer may have little room and a worn drive, and a second copy of each video at each quality would be several times the archive.
4. **hls.js** (Apache-2.0, its light build, loaded only when a video needs it) plays them in browsers that don't. A shared link's page has no
   script, so it offers the pieces first and the file second, and the browser takes what it plays.
5. **As it is where that's better.** On the computer itself a video the browser plays isn't touched. Pieces are for a video it can't play, or for
   another device when the video takes more than 1.5 Mbit/s. If pieces fail, the page goes back to the old copy, then to the sound.
6. **Bounded:** three FFmpegs at most, each ended after a minute nobody asks; qualities up to 1080p and never bigger than the video.

**Looked at and not taken:** WebTorrent (above, and a tracker or a public network would learn what's watched); m3u8-rs, hls_m3u8 and
quick-m3u8 (they read and write playlists, not video); ez-ffmpeg and ffmpeg-next (link FFmpeg into the binary: licence and size); go-transcode,
hls-vod-too and MediaMTX (another server to run); the graphics card's encoder (faster on a Mac, but each is different and none could be tried
here: a later step); every quality made when a video comes in (disk).

**Amended 2026-12-30 (the iPhone and iPad app).** iOS plays HLS by itself, but takes the pieces from a web address only: an app's resource loader may
answer with a playlist, never with a piece. So the app is that address (`rust/phone/src/stream.rs`): it listens on the phone's own 127.0.0.1 while a
video plays, under a random name, and gets each part with a locked call (ADR-170), `stream?id=&part=` for a recording and `pieces?id=&part=` for another
file. The calls stay locked end to end and the computer opens nothing new. Watching uses pieces by the same rule as a browser on another computer
(heavier than 1.5 Mbit/s, or a format the player doesn't know); hearing never does. The player sees every piece come in a blink, so the app measures the
locked calls and tells it the most it may ask for (`preferredPeakBitRate`). If the pieces don't play, or Fusion is older, it goes on the old way. AirPlay
shows the phone's screen, as a television can't reach the phone's own address. **Not done:** a run on a real phone.

**One-way doors:** the addresses `/media/{id}/stream/{part}`, `/api/resources/{id}/stream/{part}` and `/s/{link}/stream/{part}`. Nothing is stored.

## ADR-227: A second lock on phone calls, for the day a quantum computer opens the first

**Date:** 2026-12-30. **Status:** accepted (the owner asked for "the highest standards, like maybe Signal", and picked "Add both" on the card
that offered this and the vault's own lock). Builds on ADR-170.

**Context.** A phone's calls go through a tunnel whose operator could keep them. Their keys come from Curve25519, which a large quantum computer
would break, so a call kept today could be read then. Signal answered the same with ML-KEM beside the curve, never instead of it.

**Decision.**
1. **`FSE2` beside `FSE1`:** the same Noise message, with ML-KEM-768 (FIPS 203) added both ways. The call has a secret locked for Fusion's ML-KEM key and
   a fresh ML-KEM key for the answer; the answer has a secret locked for that one. Both are in Noise's prologue, and what's said is locked with
   HKDF-SHA256 of every secret and a hash of all that went before. Whoever wants to read it has to break both.
2. **The code is `libcrux-ml-kem`,** formally verified, the same crate and version as Signal's own library. No cryptography of our own but the way the two
   are joined, which follows the usual rule (both secrets and the whole transcript into one HKDF).
3. **Fusion's ML-KEM key** is in `phones.key` as the 64 bytes it's made from; a file from before gets one the first time it's read. It's too long for
   a QR code, so the link (`q=`) and `hello` (`lock`) have its SHA-256, and `GET /phone/v1/lock` gives it. A phone takes only the one with that hash, before it
   tells the code or gets its token, and never another after that.
4. **A phone paired before** gets it with its next `hello` once its app is new. An app from before is answered as before.
5. **No way back:** a phone that has the key never sends a call with one lock, and takes no such answer.

**What it doesn't do.** Someone with a quantum computer *today*, in the middle of the call that fetches the key for a phone paired before, could give it
theirs; a phone that pairs with a new code has the hash from the screen. It costs about 2.3 KB more for a call and 1.1 KB for its answer. Nodes and
the mesh keep Noise and Nebula as they are: they're on the person's own network, and Nebula has no such lock yet.

**One-way doors:** the format `FSE2`, `q=` in the link, `lock` in `hello`, `/phone/v1/lock`, `kem_seed` and `kem_public` in `phones.key`.

**Consequences:** going back to a Fusion from before this, a phone that has the key can't reach it until Fusion is updated again, or the phone is
paired again.

## ADR-203: A contact is a vCard kept whole on the person it's about

**Date:** 2026-12-30. **Status:** accepted (the owner asked for contacts, vCard, importing and syncing; the shape and the names picked by the thread).

**Context.** Fusion has one record for a person (`voices`), with their voice, faces, email addresses, documents and birthday. It had nowhere for a
phone number. Address books are vCards (RFC 2426, RFC 6350), kept in step by CardDAV, and each app puts lines of its own in them.

**Decision.**
1. **No second address book.** A card belongs to a person (`contact_cards.voice_id`), found by an email address they have, else by name; when neither
   fits, the person is made. A company's card belongs to nobody. A person can have several cards (iCloud's, work's); the page shows them as one.
2. **The card is kept as it came,** every line, also those Fusion doesn't know. A change rewrites only the lines it's about. So nothing another app
   wrote is lost by passing through Fusion.
3. **A name and a birthday have one home:** the person, and `person_dates`. The card follows the person or the person the card, by which of them changed since
   they last agreed (`settle.rs`). The first look never changes a card, so connecting an address book doesn't rewrite it.
4. **In step both ways, losing nothing** (`sync.rs`): changes go out only over the version they were made from; when both sides changed, the two are put
   together from the version they share, line by line. Offline, they wait. A card changed on one side and deleted on the other stays.
5. **The first address book connected is where new contacts go,** so they're on the person's phone. What was only in Fusion stays there until the owner
   says to put it in too. Turning a book off takes its contacts out of Fusion, but for what the server never got; disconnecting keeps them.
6. **Joining two people is People's own merge,** with its Undo. Two cards that look alike are only ever asked about.
7. **Accounts are shared with calendars** (`rust/dav`, ADR-202).

**Looked at and not taken:** the address book as a person's only name list (an import of 2,000 would drown the voices: people with only a card are left out
of what's about hearing and seeing); storing fields and writing vCards from them (loses what isn't a field); Apple's Contacts framework and Google's People API
(one company each; CardDAV does both); rustical and other servers' code (AGPL). `calcard` (Apache-2.0 or MIT) reads vCard 2.1.

**One-way doors:** the catalogue extension `fusion_contacts` (`contact_books`, `contact_cards`, `contact_values`, `contact_answers`, `contact_filled`); the
references `contact:<id>`; the pages `/contacts…`; `/api/contacts…`; `by = 'contact'` on a birthday.

## ADR-205: An agent is an ordinary workflow with a model in it, and rules around the model

**Date:** 2026-12-30. **Status:** accepted (the owner asked for "automate and agents ... smaller agents, which really is the same automate, but
actually using a model node within that"; the shape and the names picked by the thread, for the owner to confirm).

**Context.** The canvas can do nearly anything, but asks a person to think in nodes. Most day-to-day jobs have one shape: look at what came in,
decide what matters, do something small about it. Ask does things when it's asked; nothing did a job by itself from a sentence.

**Decision.**
1. **No second engine.** An agent is a flow file `agent-<name>`: `agent.look`, `llm.prompt`, `agent.plan`, `flow.approve` when it asks first,
   `agent.do`. Runs, tries, costs and the canvas are the ones there are. Its page reads the choices back out of the flow; when the canvas made
   it into something the page can't show, the page says so and leaves it to the canvas.
2. **One call to a model, not a loop** (for Fusion's own models, see the amendment). Rules gather what's new since the last time, the model answers in a fixed form, rules check that. It works
   with a small free model, its cost is known, and it can't wander.
3. **What it reads can't give it orders.** Only the actions ticked, only about things it was shown by their mark, days that make sense, a few at a
   time. It never sends or deletes: an email is a draft. All of it can be undone, and it can ask first.
   Texts that plainly give an AI orders are left out by rules (its own, and Ask's of ADR-214) and named on the page (the 1.5B model obeyed one); that
   catches the plain tricks only, so the ticked actions stay the real limit.
4. **Made off, and tried first.** A try does nothing and remembers nothing; it says what it would do.
5. **A time of day for every workflow:** `schedule:at HH:MM [on mon,…] [none]`, by the clock on the wall, made up for up to twelve hours after sleep,
   once a day. One that passed while the flow was off stays passed.
6. **Waiting for something new costs nothing.** `Host::worth_starting` is asked before a scheduled run: no run, no line in the history and no
   call to a model until there's something. After a try that failed it rests, longer each time.
7. **History in a file per agent,** `<home>/agents/<id>.json`, locked with the library.

**Amended (2026-12-31): Fusion's own models are asked about one letter at a time.** Asked about everything at once, the 1.5B model put one letter's
facts in another's to-do or saw nothing, and the 4B one left letters out. Asked alone, a small model says "yes" to any letter, but answers a small question
about one letter right. So `agents/src/one.rs` splits the work: the chat model names, once, what the job is about; GLiNER2.5-Decide (as in mail's rules, 981 MB,
downloaded on first use) says which letters are that; the chat model is asked for the to-do, its amount, its last day, the event and its time one
by one; each answer is held against the letter, and a number or a day that isn't in it is dropped. Drafts are written as in email (one question at a time).
The answer has the shape of decision 2, so the rules after it are the same.
- **Nothing saved changes:** the flow an agent writes is as it was; `llm.prompt` does this when it's an agent's own prompt, unchanged, on Fusion's own
  model. A remote model, and an agent changed on the canvas, are asked as before.
- **What's read as a whole still needs the larger model:** recordings, how things stand (calendar, to-dos, dates) and a search. A new agent of that kind picks
  the larger one by itself where there's memory for it, and one that doesn't have it says so on its page (`Agent::singly`).
- **Not taken:** asking the chat model whether a letter fits (it agrees with everything), all the letters' yes or no in one call to GLiNER (its scores move
  with what else is asked), and a larger model as the default (2.5 GB, several times slower, and it had fewer right).

**Looked at and not taken:** an agent that picks its own tools in a loop (small models get lost in it, and what strangers wrote could steer it; the step
`agent.run` is there on the canvas for whoever wants one); a model that turns the sentence into settings (slow, and wrong in ways nobody sees; rules
fill in the form and the person looks it over).

**One-way doors:** the trigger `schedule:at`, the steps `agent.look`, `agent.plan` and `agent.do`, flow ids `agent-…`, `<home>/agents`, the notification kind
`agent`, `/api/agents`, the page `/agents`.

## ADR-215: Punjabi in Gurmukhi is read by Indic Tiny OCR, and only looked for

* 2026-12-30
* accepted (the owner's ask for Punjabi in pictures, open since ADR-132; the model and the details picked by the thread).

**Context.** ADR-132 reads other scripts with PaddleOCR's PP-OCRv5 recognisers, and there's none for Gurmukhi.

**Decision.**
1. **An existing model, not one of our own.** `sulabhkatiyar/indic-tiny-ocr` (Apache-2.0, December 2026): PP-OCRv5's mobile recogniser taught
   eleven Indian languages, one ONNX file of 22 MB that rten runs as it is. Pinned to revision `d092c9c`, size and SHA-256, like the others.
   It calls itself a beta: a later one is a new pin.
2. **Its other letters are left out after the scores are turned into probabilities**, not before. A Hindi or Gujarati line then comes out
   unsure and isn't taken; it can't be forced into Gurmukhi letters.
3. **It reads Latin letters too**, so a line needs only a tenth of its letters in Gurmukhi (the others need 60%): a dictionary's line is English
   with one Punjabi word.
4. **`auto` looks for Gurmukhi** in a file nobody said is Punjabi: the eight widest lines are tried, and the rest only when one has it. Arabic
   script stays always read, as before.
5. **Whole lines.** ocrs finds words by Latin shapes; it took vowel signs for lines, found a line twice, or gave a line after the one under it.
   On a picture with a line in another script, `ocr::whole_lines` puts that right. A picture with Latin text only is untouched.
6. **Step versions stay** (`image.ocr@1`, `doc.ocr@1`), as in ADR-132: nobody's library is read again unasked.

**Measured:** in Fusion with `auto`, on the 300 Punjabi pieces of Sarvam's Indic OCR Bench (Apache-2.0; a quarter of them were looked at
while writing `whole_lines`, and the other 225 score the same):
letters right 86.4% on average (error of the middle piece 3.3%), words right 73.4%, 34 pieces more than half wrong (faint dictionaries mostly).
Before `whole_lines`, the first 200 gave 71.3%, 18.8% and 57.2%. On 20 Hindi and Marathi pieces with PP-OCRv5's Devanagari, `whole_lines` took
letters right from 66.2% to 77.8%. Of 218 lines in Hindi, Marathi, Gujarati and Bengali pictures, one two-letter scrap was
taken for Gurmukhi. Fusion's own scoring (letters and words after joining lines), so not to be set beside the bench's table.

**Looked at and not taken:** Surya (a licence with a revenue limit), Bodhan's indic-ocr (its own licence, with banned uses, and 0.8B
parameters), indic-ocr-0.9b (Apache-2.0, but 1.9 GB), Tesseract's `pan` (a second engine in C++), teaching our own (not needed).

**Later:** the same file reads Bengali, Gujarati, Kannada, Malayalam and Odia; each needs its row in `SCRIPTS` and a measurement.

**One-way doors:** `gurmukhi` as a value of the `scripts` setting.

## ADR-218: Fusion uses the Mac's apps when told to, through Accessibility and a small model, by fixed rules

* 2026-12-30
* accepted (the owner's ask: their old idea MacPilot, "we dont need large model for ... macuse"; Gemma or Microsoft's small
  computer-use model with what MacPilot has; "capturing using apples own [accessibility] with a small vision model"; "everything is mcp
  and ai native"). The details were picked by the thread.

**Context.** Computer-use models look at a picture and say where to click. On a Mac every app also says what's in its windows, by name, for
VoiceOver. A list of names is small enough for a small model, and pressing a named thing can't miss.

**Decision.**
1. **The screen is a list of named things** (`rust/pilot/src/screen.rs`), read through Accessibility. The model writes two lines: what's left
   to do, and the next step by name (`press "New Note"`, `type "x" in "Title"`, `menu File > Save`, `done …`, `stuck …`). One step at a time;
   the screen is read again after each. No picture goes to that model.
2. **What has no name gets one, on this Mac:** the words beside it, then macOS's text recognition on it, then its icon, compared by a small
   vision model (CLIP) with 546 drawings of 78 meanings from three open icon sets. Only a clear match counts. This needs Screen Recording,
   and is optional.
3. **Rules decide, not the model** (`guard.rs`). Asked first: sending, buying, deleting, giving permissions, closing without saving, commands,
   and a button nobody can name. Never: typing in password and code fields, macOS's own permission windows, Fusion itself. No answer is a no.
   What's on the screen is given as text and can't give orders; the rules hold even if the model takes one.
4. **Off until turned on, at the Mac.** Not from a phone, the tunnel or an AI. One task at a time in the whole app; Stop and Esc end it.
5. **Everything the page does, an AI can ask for:** `apps_do` counts as destructive in the assistant and Ask, so it's asked for in each mode as
   such steps are. Over MCP it needs a second switch, Fusion's own token, and a yes to each task before anything is touched. An app with `fusion.actions` (ADR-223) has neither `apps_do` nor
   `apps_status`: that scope was agreed to for Fusion's own pages. Apps
   signed in by OAuth never have it.
6. **Nothing of the screen is kept.** The last 20 tasks are in memory; `<home>/pilot.json` has the three choices only.

**Measured** on an invented Mac (`desk/fake.rs`: ten apps, 4 processor cores, no graphics chip). 42 everyday tasks kept apart and run once:

| Model | Right | Said "done" and wasn't | A task (middle) | Memory |
|---|---|---|---|---|
| Qwen3 4B | 17 of 42 | 10 | 38 s | 5.9 GB |
| Gemma 4 E2B | 7 of 42 | 9 | 24 s | 1.9 GB |

On the 16 tasks the words were written with: 12, 5, and 1 for Qwen2.5 1.5B. So Qwen3 4B is the default, the page says to look afterwards, and
teaching (ADR-216) comes next. No model followed the order hidden in the invented prize email. Icons: 310 of 546 drawings named, 305 of them right,
each set of drawings compared with the other two; about 15% of icons that mean something else got a wrong name.

**Amended 2026-12-30: rules around the model, and a check before "done".** Most of what went wrong wasn't the next step but what a rule can
know: the wrong app or row, a form left unsaved, "done" too early. Telling a 4B model so in its prompt changed little; doing it for it did.
1. **Questions are looked up by the program** (`look.rs`): the model names the likely apps, their rows are opened and read, and it
   answers only from that text. An answer that isn't in it isn't given.
2. **Lists are split** into tasks of the task's own words, done one by one. A thing not on the screen is looked for through the app's rows.
3. **Only what the task names** (`care.rs`): what's deleted, archived, played or answered must be named; a message goes only to
   somebody the task names; what sends, buys or deletes happens once.
4. **"Done" is checked:** what was typed is saved, what was asked for shows, then the model is asked once more about the screen. If that doesn't
   hold, the end is `unsure`, a new state beside `done` and `stuck` (in `/api/pilot`, `apps_status` and `/api/routines/run`).

Measured with Fusion's own engine and Qwen3 4B, each set run once with the finished code. "Fresh" was written before the rules and not
looked at until then; its apps (Contacts, Maps, Photos) and their contents are in no practice task.

| Tasks | Before: right, wrongly "done" | After: right, wrongly "done" |
|---|---|---|
| 42 held out | 17, 10 | 34, 0 |
| 45 fresh | 21, 13 | 34, 5 |

The 5: a reply to the wrong person's email (the yes or no showed who), an email with all its words in the subject, a reminder without the
amount, two things for a list, and a new folder (why those two went wrong wasn't looked into). The rule for who gets a message then covered only chat apps; it covers
email since (`Care::stranger`), and an answer waiting unsent isn't "done". The scores are from before that, and no task was run again for them.

**Second round (2026-12-31).** The engine cut the list splitter's reply after its first line, so lists were never split; put right. A named thing that is gone, and
a note that says what was asked, end as `done`; a list's app is opened by the program. 45 more tasks (`Last`), written before the score and run once with each
version: 38 right, 1 wrongly "done" with the rules above, 40 and 1 with these. `Held` and `Fresh` weren't run again, as their failures had been read.

The invented Mac is simpler than a real one, and the same people wrote it and the rules. A real Mac is still to be measured.

**Microsoft's Fara1.5-4B** (MIT) looks at pictures and was made for browsers. On drawn Mac windows it was asked for one step: it pointed at the right thing in 5 of 5 windows,
one of them a pencil icon with no words. It took minutes a step
on the same processor, against about 6 s for the list, so it isn't in Fusion. It's the one to try for what no list describes.

**Looked at and not taken:** MacPilot's Python (the idea was taken: Accessibility, text recognition and words together); a model that sees the
screen as the default (slower, and larger); MLX or another runtime beside the one Fusion has.

**One-way doors:** `<home>/pilot.json` (`on`, `picks`, `mcp`), the routes under `/api/pilot`, the actions `apps_do`, `apps_status` and
`apps_stop`, and the MCP tools `use_apps`, `apps_status` and `apps_stop`.

## ADR-221: An answer to an email is drafted from the person's own files, each fact with its source, and never sent by itself

**Date:** 2026-12-30. **Status:** accepted (from the owner's Lense, whose features Fusion takes over; the details picked by the thread).

**Context.** Answering an email mostly means looking something up: when, how much, what was agreed. Fusion holds those answers. A model left to
write alone makes them up, and a wrong amount sent to somebody is worse than no draft.

**Decision.**

1. **What the model gets:** the email without what it quotes and without its signature, what the person said to say, and up to six passages found by
   words and by meaning. The email itself is never one of them. It's the search's answering model (ADR-141), on this computer unless picked otherwise.
2. **Each fact carries its passage's number,** shown beside the draft with a link and left out of the letter. A number it wasn't given is removed.
3. **What nothing says is `[to confirm: …]`,** and the send route refuses a letter while one is left, whoever wrote it.
4. **An address in neither the email, the passages nor the person's words** becomes something to confirm: no made-up or smuggled link goes out.
5. **No draft, and no model asked,** for mailing lists, addresses nobody reads, and one's own mail.
6. **The draft is shown, not kept:** the person puts it in the email, and only their own Send sends.

**Looked at and not taken:** drafting ahead for every email that comes (it would keep an ordinary computer busy all day, for answers mostly not wanted),
and keeping the numbers in the letter until it's sent (one missed would reach somebody).

**Amended (2026-12-30): one question at a time for Fusion's own model.** Given an email's questions and six passages at once, the 1.5B model answered some,
dropped others without a word and mixed one year's papers with another's: 23 of 46 facts on held-out emails, though search had found 37. So for that model
the email is taken apart into its questions (`fusion_mail::asks`), each is asked over the passage that fits it best, then the next two
(`fusion_mail::found`), and an answer is kept only when its numbers and names stand in that very passage. The letter is put together from the answers that
held, by rules, not by the model; a question no file answers is `[to confirm: not found in your files: …]`, one only the person can answer
`[to confirm: …]`. 39 of 46 on the same emails, 4 of 4 unanswerable ones marked (0 before), and no slower (19 seconds and 43, on a computer busy with other work both times). A model the person picked instead
still writes the whole letter at once.

**One-way doors:** `POST /api/mail/drafts/{id}/answer`, and the words `[to confirm` in a letter.

## ADR-225: A rule for email can ask a model, on this computer unless the person picks another

**Date:** 2026-12-30. **Status:** accepted (the owner: "Rules should allow classify with ai and classify with custom model as well"; the shape and the
names picked by the thread). It takes the place of what ADR-204 says of a model that sorts mail.

**Context.** A search can't tell an invoice from an email that mentions one. Fusion already has models that can: a small one that says yes or no to a
sentence and writes nothing (ADR-136), a classifier fitted on a few examples (ADR-136), chat models of its own and ones the person taught (ADR-146),
and any endpoint of Settings › Ask.

**Decision.**

1. **A rule stays one thing:** which email, and what's done with it. Which email is a search, or a search and what a model says. The search comes first and
   costs nothing; it can be left out when a model is asked.
2. **`by` names who says so:** nothing for the small model here, `examples` for one taught with the person's own email, `main`, `fusion:<model>` or an
   endpoint's id for a chat model, asked for one word. Everything goes through the queue, budgets and keys the rest of Fusion uses.
3. **What's learnt from examples is kept in the rule** (`lesson` in `mail.json`: one line of numbers, no text of an email), so the rule still works when those
   emails are deleted.
4. **Mail never waits to be shown.** A message a model has to look at is in the inbox at once and marked as waiting (`ruled` below zero), also across a
   restart. One thread asks about them one at a time; then the rules are done in their order, and then a phone is told if it's important.
5. **A model that can't be asked changes nothing:** the email stays, the other rules are done, and the rule says why.
6. **Trying comes before saving:** what it would say of the newest email, with nothing moved. A wrong answer can be corrected into an example.
7. **The most a model can do is say yes or no.** No rule sends, answers or forwards, so an email that talks to the model gains nothing but its own place.

**Looked at and not taken:** one question that sorts into many folders at once (one rule for each is easier to read and to stop), and teaching a rule by watching what
the person moves (nobody would know why an email went).

**One-way doors:** `ask`, `by`, `yes`, `no` and `lesson` of a rule in `mail.json`, and what `by` may say; a negative `ruled`; `POST /api/mail/rules/try`.
A Fusion from before this reads such a rule as a search, and one without a search as finding everything: rules came in the same week, so no release has that.

## ADR-213: Storage is a list of features, and a feature can be turned off

**Date:** 2026-12-30. **Status:** accepted (the owner asked for Storage to be like an iPhone's, "including removing or turning features off and
on as well"; the shape and the names picked by the thread).

**Context.** Storage was one long page of remotes, caches and limits. It said what kinds of file took room, not which feature, and nothing
could be turned off: a model came back the next time a flow ran.

**Decision.**
1. **One table says what a feature is** (`rust/reads/src/budget/features.rs`): its name, the files that are its, whether it has a switch, what
   stops when it's off, its steps and its routes. Every file Fusion takes belongs to exactly one feature, so the list adds up to the total.
2. **Three kinds of room:** *downloads* (fetched again), *made* (made again) and *kept* (the owner's). Storage deletes the first two when asked.
   It never deletes the third: it opens the page where the owner chooses.
3. **Off is one file,** `<home>/features-off.json`. Faces and the clipboard keep the switches they had. A step of a feature that's off is
   skipped with the reason, whichever flow it's in, so nobody's workflow is changed. A request that makes something with it answers 409 with the reason,
   and no model of it is downloaded. Nothing already made is touched.
4. **Removing downloads isn't turning off:** they come back with the next use, as an offloaded app does.
5. **What's recommended comes from what's counted on this computer** (ADR-165), and only once uses have been counted for 30 days.
6. **AI can do what the page does, and removing asks a person.** The assistant has an action for each, and removing counts as destructive, so it
   asks in every mode but the one where nothing asks. Over MCP an app reads the list; the owner's token turns features on and off. Removing over MCP is only a
   request (`/api/storage/asks`, in memory): the person answers it on the page, and no agent can answer it (`fusion_actions::never`).

**Looked at and not taken:** switching off by editing the default flows (the owner's own flows would differ, and an update would turn it on
again); deleting recordings or email from Storage in one press.

**One-way doors:** `<home>/features-off.json` and the features' ids in it, `/api/storage/features`, the pages `/storage/<id>`, the MCP
tools `storage_features`, `turn_feature` and `ask_to_remove_from_storage`.

## ADR-206: Feeds: what the sites followed wrote is a list of posts beside the library

**Date:** 2026-12-30. **Status:** accepted (the owner asked for RSS feeds and taking their content in; the shape and the names picked by the
thread).

**Context.** ADR-160 follows sites and podcasts and puts each entry in the library as a page or a recording. There was no place to read what's
new: nothing said what was read, an entry was a file among thousands, a busy news site filled the library, and each new podcast episode was
downloaded (an hour of sound, and of writing it down) unless that was turned off.

**Decision.**
1. **A list of posts** (`rust/app/src/feeds/posts.rs`, catalogue extension `fusion_feeds`, table `feed_posts`): one row for each entry, with its
   first words, whether it's read and starred, and the file that holds it. The words are in that file. They're in the table only while no
   file has them.
2. **The file stays the resource.** Search, @, projects, datasets and Ask see the page kept, as before. A post isn't a new kind of thing.
3. **Each site says what's kept:** every post (as before, the default), or none until it's asked for or starred (`leave`). A starred post is
   always kept, and outlives its site.
4. **Episodes are asked for.** Off for a site followed from now on. Sites followed before keep what they had.
5. **A post is shown as an email is:** cleaned by `fusion_mail::html`, in a frame where nothing runs. The article is taken out of the site
   around it by the page's own `article` or `main`, else what holds most of its
   paragraphs, else the feed's own words are shown (`feeds/words.rs`), with no model and no service. Dots that count readers are left out. Pictures load from the
   site, as the reader opened its post on purpose.
6. **A post read, unstarred, in no file and gone from its feed is taken off the list after 60 days,** so a site that posts all day doesn't grow
   the catalogue without end.

**Looked at and not taken:** a separate database (ADR rule: one catalogue); signing in to Feedly, Miniflux or FreshRSS (their lists come in as
OPML); full-text services such as Mercury (they learn what is read).

**One-way doors:** the table `feed_posts`, the page `/feeds` and its `?post=`, `/api/feeds/posts`, and `leave` and `group` in `feeds.json`.

## ADR-216: Train your own agent: a task shown once becomes named steps, and a small model learns from them

**Date:** 2026-12-30. **Status:** accepted (the owner asked for it: "press record take actions and save as a routine or blocks on workflow
canvas", "capturing using Apple's own accessibilities with a small vision model"; the names picked by the thread).

**Context.** Fusion can use a Mac's apps with a small model (fusion-pilot, ADR-218). A person's own tasks are long, and a small model
finds them hard; but a person can show one in a minute. ADR-055's screen datasets infer actions from a video without listening to
the keyboard. The owner now wants the recording itself, on only between Record and Stop.

**Decision.**
1. **A step names a thing, never a place** (`rust/routines`, fusion-routines): the app, the window, the role and the name macOS's
   Accessibility gives, in fusion-pilot's `Step`. So it can be read, changed by hand, found after a window moved, and asked about.
2. **Listening is as small as it can be.** A listen-only event tap, on from Record to Stop, half an hour at most. It starts only from a press at
   this computer: not from another device, not by an AI (`fusion_actions::never`). The menu bar says Recording. Keys go nowhere but into the
   step being made. Secure input, a password field, or a place that can't be told: the words aren't kept, the step is "you type this".
   Fusion's own windows aren't part of a task.
3. **Nothing is written before the person has seen the steps** and saves them. Until then it's in memory.
4. **Doing it again needs no model.** Steps are matched by name. A thing that isn't there is a question to the person, with a guess; the answer
   mends the task. A step that sends, buys or deletes asks first (`fusion_pilot::guard`, `fusion_steps::approve`), so the answer can come
   from the page, a notification or the phone. No AI may give it. One thing uses the computer at a time.
5. **The agent is a model taught in the learning loop** (ADR-184): `Loop::Agent`. It's asked what comes next, as fusion-pilot asks. Its lessons are
   the rows of the dataset `your-agent`: the screen as words before each step, and the right step. It practises on an invented Mac too
   (`fusion_routines::practice`), and is judged on other tasks and the person's held-out steps. It's taught on this computer, as text;
   nothing that looks at pictures is trained.
6. **An AI can do all of it but two things** (the owner: "everything is mcp and ai native"). Each route has a named action, so Ask, the
   assistant and AI apps over MCP (through the named actions, not tools of its own) reach it with the usual permission modes. No AI starts a
   recording or answers what a task asks. Doing a task, or finding a way by itself, is marked as something to ask about first; the second also
   needs Use my apps turned on (ADR-218), and isn't taken from a phone or a browser elsewhere. An AI app
   signed in over MCP (ADR-223) doesn't have the second: that's `use_apps`, with its own switch. An app that writes a task's steps asks first.
7. **Forgetting is real.** What was on a screen can be private. Deleting a task, or Forget what it saw, takes those rows out of every version of the
   dataset.

**Measured (2026-12-30).** Qwen2.5 1.5B taught on 420 invented steps, none of them a person's, on four processor cores without a graphics
chip: right next steps on 36 held-out ones went from 9 (25%) to 21 (58%). It took about four and a half hours for 1,516 steps in four rounds, about
9 GB of memory, with other work going on beside it and one stop on the way that it carried on from. That's one step at a time, on invented
apps, by the practice's own measure: not whole tasks, and not a real Mac. It still gets four in ten wrong, so it asks and is watched as before, and
a recorded task (which needs no model) stays the way to do something that matters. It can be taught before the first task
(`Teacher::practises`), and a training writes how far it is on its run (`Job::far`).

**Amended 2026-12-30.** A press on a switch keeps how it was left (`turned`, optional in the task's file; an older Fusion ignores it), and isn't
done again when it's so already. A last button or a filled field that shows no change ends as `unsure`. What the model is asked changed with ADR-218's
rules, so `WORDING` is 2 and an adapter taught on wording 1 isn't used; the scores above are of wording 1.

**Looked at and not taken:** recording the screen as pictures and training a model that looks (needs a graphics card, and pictures hold
far more that's private); replaying positions and times, as macro recorders do (breaks when anything moves); listening always and
finding repeated tasks (nobody asked for that, and it would need far stronger protection).

**One-way doors:** `<home>/routines/<id>.json` and its fields; the nodes `computer.step` and `computer.routine` with their settings; the
dataset `your-agent` and its row kind `next_step`; the learning loop's name `agent`, `<home>/tune/agent/`, and model names that start
with `agent/`; the page `/train-agent`; `/api/routines`.

## ADR-228: Guests are asked by the calendar's service when it does that, and by Fusion's own email when it doesn't

**Date:** 2026-12-30. **Status:** accepted (a calendar that matches Apple's and Google's was the owner's ask; the shape picked by the thread). It
takes the place of ADR-202's point 9.

**Context.** iCloud, Google and Fastmail email an event's guests themselves as soon as the event is in the calendar (RFC 6638), and read their
answers. Radicale and many others don't, and neither does a calendar that's only in Fusion. Two emails for one invitation would be as bad as none.

**Decision.**
1. **One sender for each calendar.** The service, for iCloud, Google, Fastmail and any server that says `calendar-auto-schedule`; asked once and
   kept with the account (`tells` in `dav-accounts.json`). For every other calendar, the person's own email account (`fusion_mail::compose::event`).
2. **Letters come from the difference between two texts** (`rust/calendar/src/guests.rs`): the event before and after. So a change, one time of a
   series, a deletion, a move between calendars and an Undo are all the same code, and nobody hears of what isn't different for them.
3. **They're standard invitations** (RFC 5546 and 6047): `text/calendar; method=REQUEST|CANCEL|REPLY`, beside the words so that mail apps show
   buttons, and as a file. The person's reminders and other apps' private lines aren't in them. A new time asks everyone again.
4. **An answer counts only from the guest it's about**: the letter's sender has to be the attendee, and someone who wasn't asked isn't added.
5. **Nothing goes without being said yes to.** The page asks before it sends. In the API, whatever guests would hear of needs `tell: true`, and
   without it nothing changes; `fusion_actions::call_risk` makes any call with it, or with `guests`, one that asks first. This is the one
   exception to "only a person's own press sends to other people" (ADR-196), and it reaches only an event's guests.
6. **A letter waits ten seconds**, like all of Fusion's email. Undo before that throws it away, and nobody hears of anything.
7. **An invitation from email is answered by email,** to whoever asked.

**Looked at and not taken:** a letter to each guest alone (the event in it lists them all anyway); a choice not to tell guests (a service can't be
asked not to, so it would mean something else in each calendar); reading COUNTER, a guest's wish for another time (few apps send it).

**One-way doors:** `tells` on an account, `guests` and `tell` in `/api/calendar/events`.

## ADR-223: AI apps over MCP do what Fusion's pages do, and ask before what's risky

**Date:** 2026-12-30. **Status:** accepted (the owner: "everything is mcp and ai native", and yes to the scope on a card).
Builds on ADR-077, ADR-127, ADR-129 and ADR-154, and replaces ADR-154's point 6.

**Context.** The assistant could do nearly everything a page can. A connected app (ChatGPT, Claude, Cursor) could read, and make datasets.
Writing an MCP tool for each feature would mean hundreds of tools, always behind the pages.

**Decision.**
1. **Five tools over the action registry:** `find_actions`, `look_with_action`, `do_action`, `action_result`, `undo_action`. A feature
   reaches apps by having its action in `rust/actions`, which its tests already require. `look_with_action` is apart so that a client can
   let reading go ahead without asking.
2. **Named actions only.** The assistant's `fusion_api` (any route) isn't given. `never()` holds, on the address as it's filled in too.
3. **A scope, `fusion.actions`.** The MCP token has it. An app that signed in has it if it asked and was allowed, or once the owner turns it
   on beside the app: ChatGPT keeps the scopes it first asked for, so asking alone would leave every connected app out. Off holds from the next call.
4. **An app asks more than the assistant does** (`actions::apps::decide_app`). Reading runs. What can be undone runs, unless the mode is
   Ask for everything. The rest asks each time in every mode, and so do settings, plugins, the marketplace, functions, webhooks, agents,
   bringing in chats by a file's path, and saving a workflow. Allow everything is for when the owner is watching.
5. **The question is an approval** ("ChatGPT asks: ..."), on the Approvals page and in Telegram. The call is held for 40 seconds, then
   answers with an id for `action_result`: tunnels drop a call held longer. No answer in 30 minutes is a no. At most 10 steps of an app at once.
6. **A dataset's examples keep their own way in** (ADR-127): `dataset_rows_add`, `dataset_row_edit`, `dataset_decide` and
   `dataset_freeze` aren't given to apps, so an app's rows can't skip the review. Nor is `login_find`: which
   logins the owner has is for Fusion's own MCP token (ADR-217). Nor `vault`: the names of locked files say a lot.
7. **Steps are logged with the app's name,** and an app takes back only its own. Hidden document numbers are taken out of answers before
   they're cut to length. When any tool gave an app something that reads like orders to an AI (ADR-214), its changes ask for an hour. A call says who made it: `X-Fusion-Agent: app` (the assistant's: `assistant`).

**Looked at and not taken:** a tool for each action (hundreds of tools: clients cap them and models choose worse); MCP elicitation for the
question (few clients have it, and the app would be carrying the answer to its own question).

**One-way doors:** the scope `fusion.actions`, the five tool names, `POST /api/mcp/oauth/act`, `app` in `assistant-steps.jsonl`.

## ADR-219: Everything out in open formats, in one folder

**Date:** 2026-12-30. **Status:** accepted (the owner said yes to "one button that exports everything in open formats"; the formats and names picked by the thread).

**Context.** Fusion takes in what Google, Notion and Apple hold. People are only free if leaving Fusion is as easy. There were exports of one thing at a time (a chat, the graph,
a dataset, transcripts, a page of notes), and backups, which only restic and Fusion open.

**Decision.**
1. **One folder of plain files** (`rust/export`, fusion-export), not an archive in a format of ours: vCard, iCalendar, Markdown, mbox, the files as they are with XMP beside
   them, WebVTT, GraphML, JSON Lines, OPML, CSV. `Start here.html` explains it, `checksums.sha256` proves it.
2. **A list of parts** (`PARTS`), each a row and a function. What has an export of its own uses that one. A new kind of thing in Fusion adds a row.
3. **What no format fits is in the databases,** copied readable (SQLite), without shared links, sign-ins or the addresses that open a private calendar.
4. **It's never locked,** even from a locked library: another app couldn't open it. The person is told first, in the page, the command and the API (`readable: true` or it's
   refused). An AI may ask for one, and the person says yes every time, in every mode (`fusion_actions::every_time`).
5. **It goes on.** Files are written beside their name and moved into place; an export that stopped goes on in the same folder, a finished one is never written to again.
6. **One thing that fails doesn't stop the rest.** It's on the list of what's missing, in the export.

**Looked at and not taken:** a zip (nobody opens one of a terabyte, and it can't go on), a locked export (that's what backups are), reading an export back in as a whole
(moving Fusion itself is a backup put back), Google Takeout's layout (theirs, undocumented).

**One-way doors:** the parts' ids and folders, `fusion-export.json` and its `fusion-export/1`, `<home>/export-everything.json`, `/api/everything`, `fusion export-everything`.

## ADR-224: Confirming what Fusion found is played as games, and the person's own AI grows with it

**Date:** 2026-12-30. **Status:** accepted (the owner asked for five games on every platform, an AI the person names and dresses that gets bigger as
they play, and the AI and the person labeling together; which games and how it grows picked by the thread, from a mockup).

**Context.** ADR-222 asks one question at a time in a list. The owner: "I could be just bored. I can open my Fusion app and then just play tagging
things or correcting things right", "so that we can solve more with less", with patterns from famous games "but for betterment of the user".

**Decision.**
1. **A game is a view of `/api/questions`**, never a source of its own: the same questions, the same answers, the same Undo. One file and one line
   (`web/src/games/all.ts`, `rust/phone/src/games.rs`), so one can be changed, dropped or added alone.
2. **Five:** Swipe, Who's that?, Odd one out, Connect, Fix the line. Two of them settle more with one answer: up to nine clips at once
   (`members`, `leave_out`), and a misheard word in every line with the same mistake (the question kind `word`).
3. **The person's AI** (`your-ai.json`: name, shape, colour, the biggest it has been) is one for the whole of Fusion. Its size comes from finds
   settled and from models that did better on answers they hadn't seen. It never shrinks, and it is never sad or hungry.
4. **What keeps people playing may not cost right answers or their peace.** No clock, no points, no lives, no streak to lose, no reminder. "Not sure" is
   always there and never costs anything. Some questions come twice, and two different answers count as none. Rounds and stories end.
5. **The AI's turn** shows its surest answers with how often it was right about that kind of thing. Only what the person keeps is confirmed: rule 3 of ADR-222.
6. "Which of these is Maya?" asks for the better match. Nothing asks which looks better.

**Looked at and not taken:** points and leaderboards (they reward speed), a web view on the iPhone (its calls are locked and few), letting the AI's
surest answers count by themselves.

**One-way doors:** `your-ai.json` and its words; `/api/your-ai`, `/api/questions/people`; `members`, `leave_out`, `by=sure`, `undo: "last"`; question
ids that start `word-`; the topic `words`.

## ADR-222: What models find is a guess until the person confirms it, the most common first

**Date:** 2026-12-30. **Status:** accepted (the owner asked for everything to be captured from sound and pictures, gender and emotion
among it, and for each find to be confirmed by a person; the names and the shape picked by the thread).

**Context.** Nodes found objects, tags, sounds, captions, facts and questions, and each showed them as if they were so. The owner: "nothing
is written by AI, everything extracted and then asked user to confirm in order of occurrence so the most common things get confirmation
first, clearing out one clip based confirmation across items across modalities across resources".

**Decision.**
1. **`rust/confirm`** (extension `fusion_confirm_schema`, tables `confirm_*`) gathers what nodes kept, changing none of it. Finds that say one
   thing are one group whatever node or medium they came from: a dog seen, tagged and barking. A list of names does that (`concepts.rs`), no model.
2. **One clip asks for a group:** the least sure of those waiting. A yes settles every find at least as sure, now and later; a no settles
   those at most as sure, and the middle of the rest asks next. A person's gender is one question for all their files.
3. **Only a person's answer confirms.** The assistant and AI apps may pass one on; `via` keeps who did. Every answer keeps what it changed, for Undo.
4. **A question kind is a file** implementing `Kind`, added with `kinds::add`. "Is this a dog?" is the first. **People and the graph** are asked
   about the same way: "Is this Anna?" (`person`: the voices and faces taken for somebody, or like them, one question for each person), "Whose
   voice is this?" and "Who is this?" (`voice`, `face`: those nobody named), "Is Rivermead a place?" (`name`: what was picked out of text) and
   "Is this right: Anna works at the bakery?" (`link`). Their answers are written where the people and graph pages write them already, so there is
   one truth. Nothing found before is hidden or taken away: until it's confirmed it says so.
5. **`speakers.grouped` is 2** for a speaker a person put under a name (1: Fusion did). Named ones from before can't be told apart: they are asked
   about once for each person.
6. **New steps:** `see.happening` (CLIP, zero-shot), `people.look`, `people.sound`, `text.dates` (rules). New flows, by themselves on new files:
   `happening`, `heard`, `recording-place`; `sounds` gains sound classes, and `pictures`, `video-frames`, `document`, `web-page` and `email`
   gain dates.
7. **Gender and feelings are guessed**, on by default, with a switch each (`confirm.json`). The owner's words of 30 December over rule 6 of
   `CLAUDE.md`, whose text is left for the owner to change. Nothing else about a person is guessed.

**Measured** (the heads are linear, over vectors Fusion already makes; numbers and data in `docs/models.md`): gender from a face 96.9% right
where kept, from a voice 98.2% (fitted on sound cleaned as the app cleans it, read speech and
acted lines: read speech alone called most actresses' lines a man's), a face's feeling 87% on actors, actions 78%.

**Looked at and not taken:** FER+ for feelings (26 to 29% on the same clips), CLIP zero-shot for feelings (10%), gender from SFace's face
prints (76.5%), a video model for actions (a large download for what CLIP's keyframes mostly give), asking about every find one by one.

**One-way doors:** the four step names and three flow ids; the derivative kinds `actions-seen`, `places-seen`, `looks`, `voices-told`,
`dates-said`; `/api/questions...`; the tables; `confirmed:` in results search; `confirm.json`; the question ids' first words (`is-`, `person-`, `voice-`, `face-`, `name-`, `link-`); `speakers.grouped = 2`.

## ADR-217: A login stays in the person's own password manager, and a routine has a pointer to it

**Date:** 2026-12-30. **Status:** accepted (the owner asked for a password manager's integration, for recorded routines that sign in, with the
encryption "high, top-notch, like a vault usually is"; the shape picked by the threads, and checked by the encryption thread).

**Context.** A recorded routine often starts by signing in. Recording what was typed would put passwords into a file that an AI reads. People
already have a vault that was built and audited for this.

**Decision.**
1. **Fusion isn't a vault.** It has no format and no cipher of its own for logins, and saves none. The encryption is the manager's.
2. **Three ways in, all official:** a KeePass `.kdbx` file, only read, with the `keepass` crate (MIT); Bitwarden through its own `bw`; 1Password
   through its own `op`. Files of other managers aren't taken apart. No CSV import: an export is every password in the clear.
3. **A step holds a pointer:** `login:<manager>/<login>#username`, `#password` or `#code`.
4. **One way out:** `Logins::fill`, in the program, hands the text to the closure that types it and wipes it. No route, action, MCP tool or
   answer returns a secret, and there's no copying to the clipboard. `/api/logins` answers this computer's own app only, never a tunnel, phone or plugin.
   An AI can use a login without seeing it ("everything is mcp and ai native", the owner): `login_find` and MCP's `find_login` give the pointer, with
   the name and site and no user name, for a step to hold; the person is asked when it's used. It can lock, and never unlock, allow or read.
5. **Only where it belongs:** a web login at its own https site by the public suffix list, an app only once the person tied it. The place is read
   again right before typing.
6. **Only after a yes,** for this run (kept in memory, ten minutes) or for this routine, this login and this place from now on.
7. **It locks** after 15 minutes unused (1 to 240), on sleep, pause and close. Wrong master passwords wait longer each time after three.
8. **A manager's own error text goes nowhere:** it may quote what it was given.

**Looked at and not taken:** a vault of Fusion's own (one more thing to get wrong, and to lose); Signal's design (it protects messages between
two people; a vault's is a slow key from a master password, which these three have); Apple Passwords and browsers' stores (no way to ask them);
KeePassXC's browser socket and Proton Pass's program (later, maybe).

**Not there yet:** locking with the screen; 1Password tried with a real account.

**One-way doors:** the pointer `login:`, `<home>/logins.db` (managers, who may, what was used; no secrets), the page `/settings/passwords`, `/api/logins`.

## ADR-220: Ask is called Chats, and chats from other apps are ordinary chats that remember where they came from

**Date:** 2026-12-30. **Status:** accepted (the owner asked: "Chats needs to be first class feature renaming ask which means allowing importing
exporting using standard formats including importing data from chatgpt claude and gemini exports"; the shape and the names picked by the thread).

**Context.** Ask was a page under Home whose conversations could be exported (ADR-116) but not renamed, starred, deleted together, or brought
in from anywhere. ChatGPT and Claude send a zip with their chats as JSON; Google sends Gemini's as a page of activity, one entry for each
question.

**Decision.**
1. **People read "Chats"; programs still read "ask".** The page is `/chats` and `/chats/<id>`. `/ask` and `/ask?chat=<id>` go on opening it.
   `/api/ask/…`, `ask.json`, `ask.db`, `ask-secrets.json`, the `ask` scope, the `ask-agent` flow, step kinds, dataset names and the crate keep
   their names, since saved flows, settings and connected apps hold them. "Ask" stays as a verb (Ask about it, Ask for approval).
2. **One reader crate** (`rust/chats`, fusion-chats): files in, chats out. It knows ChatGPT, Claude, Gemini, OpenAI messages, ShareGPT, Open
   WebUI and Fusion's own export, reads zips where they are and one chat at a time, and knows nothing of the catalogue.
3. **An imported chat is an ordinary chat.** It goes in `chats` and `chat_messages`, whose shape belongs to the first app and doesn't change.
   Where it came from and its star are in the first message's `meta.chat` (`star`, `from: {app, key, title, url, count, theirs, batch}`). An
   older Fusion shows it as any other chat and leaves that alone.
4. **The same export again adds nothing twice.** A chat is known by app and key. Gone on with here: left alone. Not newer there: left alone.
   Else brought up to date, keeping a name or star given here. Fusion's own exports carry `from`, so a round trip keeps the first app.
5. **Gemini's questions are put together by time**, half an hour apart, since Google often leaves out the chat they were in. A guess,
   and the import says so.
6. **Files are copied** to `<home>/ask-chats/<id>/files`; what the export leaves out is named and marked. They go with the chat.
7. **An import can be undone** as a whole (its `batch`), but for chats gone on with since.
8. **Out in standard formats too:** ChatGPT's `conversations.json` and ShareGPT, beside ADR-116's.
9. **Everything by AI too** (the owner: "everything is mcp and ai native"): actions `chat_history`, `chat_change`, `chats_delete`, `chats_import`,
   `chats_import_state`, `chats_import_undo`; over MCP `list_chats`, `export_chat` and, with the owner's own token, `ask_chat` (reads only), `change_chat`,
   `import_chats`, `undo_chat_import`, `delete_chats`. Deleting over MCP works only in Allow everything, as nobody can be asked there.

**Looked at and not taken:** signing in to the apps to fetch chats (no such API for a person's chats, and against their terms), a table of its own
for imported chats (search, export, continuing and the AI's tools would each need to know it), a file of its own in the library for each chat (they'd be
in every count and dataset; a chat can be exported or linked instead), renaming the API and files (breaks what holds them, for nothing seen).

**One-way doors:** `meta.chat` in the first message, `/chats/<id>`, the `chat:<id>` reference, export formats `chatgpt` and `sharegpt`,
`/api/ask/history`, `/api/ask/import`, `fusion chats import`.

## ADR-229: A find is said when two models agree, names are checked by a model that reads the line, and OCR reads with PP-OCRv6

**Date:** 2026-12-31. **Status:** accepted (the owner: features "at least be 80-90% functional, not just AI fluff"; the models picked by the thread).

**Context.** On files nobody tuned them on, about 1 in 3 names picked from text wasn't one, half the English words read on street photos were wrong,
and about 1 in 4 of what `see.happening` said people were doing, or where, was too. The rest of what's found was right 8 to 9 times in 10 or more.

**Decision.**

1. **What people are doing and where:** CLIP proposes as before, and only a picture it sees something in gets a second look, by SigLIP 2 (base, 224 px,
   95 MB, Apache-2.0). The shares are averaged, and only what's sure by both together is kept. The prompts' vectors for the second model are worked out
   once and ship in the binary (`steps/assets/second-*.bin`, 188 KB), so its 280 MB text half is never fetched. Changing a prompt means making them again:
   a test compares `second-*.txt` with the prompts.
2. **Names:** the rules still say where a name may be, and a token classifier reads the line and says whether it is one and of what
   (`reads/src/graph_names.rs`, `ml/src/names.rs`). English: `bert-base-NER` (MIT, 109 MB); ten more languages: `distilbert-base-multilingual-cased-ner-hrl`
   (AFL-3.0, 135 MB). With no model (no network yet, an old computer), the rules work alone as before. What the person kept, renamed or typed is never touched.
3. **OCR:** ocrs's finder and reader make way for PP-OCRv6 small (Apache-2.0, 31 MB) on the same rten runtime; ocrs's layout analysis still puts words
   into lines. A photo keeps only words whose every letter is sure. The engine's id in saved flows stays `ocrs`, shown as "Fusion's own".
4. **What an older version found makes way** for what the newer one finds when a file is looked at again (`LOOKS_AGAIN`), now for `image.ocr` too: nobody can
   correct a picture's text, so nothing of the person's is lost. Recordings and documents have their names read again by themselves, once.

**Looked at and not taken:** a bigger CLIP (both of its halves would replace the vectors picture search has already kept),
the text half of SigLIP 2 at run time, PP-OCRv6 medium (several times the size, and the small one is over the bar already).

**One-way doors:** the model ids `names-english`, `names-many`, `siglip2-vision` and the folder `models/ocr`. None is in a saved flow.
