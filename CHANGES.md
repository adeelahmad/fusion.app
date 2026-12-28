# 0.6.0 (2026-12-28)

Fusion 0.6.0: free and useful on an ordinary computer, now on Windows too. A new layout with search at the front, an AI
model you teach on your own computer, what to ask the people you care about, and Fusion on your phone and from any browser.

## Free, on the computer you have

- **Fusion suits an ordinary computer from the start, for free.** A new install without a graphics card uses small
  speech models that tell the language by themselves: a minute of English or Spanish is written down in about 12 seconds on
  four cores instead of ten minutes, and the first download is about 0.7 GB instead of 3.1 GB. Other languages download one more
  model (574 MB) and take up to twice as long as the recording. With under 16 GB of memory Fusion keeps to 60% of it. Settings › AI
  shows Fusion's own free model, with no key to fill in. Installs you already have keep their settings: choose `light` in
  Settings › Speech to text to switch.
- **Windows.** The first Windows build (64-bit Windows 10 and 11), with a one-line installer for PowerShell. It opens in your
  browser; there is no app window of its own yet.
- **Fusion's own AI fits an 8 GB computer.** A long question takes 2.5 GB of memory where it took over 5 GB, and its
  answer is written more than twice as fast.
- **Downloads finish on a slow or busy connection.** A model that stops part way goes on from there, waits when the
  server is busy, and a recording that only lacked a model is tried again by itself.
- **Recordings in Spanish, Hindi, Arabic and other languages say so.** They were marked unknown, or English.
- Make an AI model of your own (Teach › Your models): say what it should know, tick the files, read the questions Fusion wrote from them, and teach it on this computer, with nothing uploaded, nothing to pay and no graphics card: the page says about how long it takes before you start. See its answers before and after on questions it never trained on, use it in Ask, or download it for other tools (docs/user/your-models.md).

## Search and the new layout

- **A new layout, with search at the front.** Fusion opens on Home: one box to search or ask. The places are down the left (Home, Library, People, Capture, Teach, Automate, Settings), as tabs on a phone, and each lists its sections beside the page. Results show every kind of file in one list, with an AI answer and its sources on top, Tools to narrow it, Advanced search, and what Fusion knows about the file you pick beside it. Settings has a new part, Search answers and the web. Every page is still there: the recordings table is Library › Recordings, and the Dashboard is under Home. To review puts everything waiting for you in one list and lets you answer it there. Capture records, takes files you drop and keeps links. Library, People, Teach and Automate are lists with a card about what you pick: a person's voice, faces and files, a dataset's examples and whether there's enough to train on, a workflow's steps and last runs. Settings is topics you can search. The page with every setting is still there, at the end of Settings.
- **Search like Google.** Google's operators work in the search box: `"a phrase"`, `-word`, `OR`, `intitle:`, `inurl:`, `site:`, `filetype:`, `AROUND(3)`, `"a * b"`, `2019..2023`, `before:`, with Fusion's own `person:`, `type:`, `tag:` and `folder:`. Underneath, ready for the new search page: one ranked list over recordings, videos, pictures, documents, email and web pages, with tabs, tools, Advanced search and suggestions; an AI answer written from your files with the number of each source, by a model on your computer unless you pick another; and web results from a SearXNG address you give, off until turned on, with only the words you type sent. Docs: `docs/user/search.md` (ADR-141).
- **One search over everything, decisions, and speech.** *Find › Search › Everything, by meaning* takes a sentence or a picture and finds what was said, written, photographed, filmed or heard, with dates, tags and collections to narrow it. New steps: *Choose one*, *Yes or no* and *Score* decide about a text, a picture or a sound with a small local model and say how sure they are; *Read aloud* speaks a text in one of 59 voices (English, Chinese, Hindi, Japanese, French, German, Spanish, Italian, Portuguese and Dutch); *Transcribe (Parakeet)* is a quick transcriber for 25 European languages. Voice chat can answer in Fusion's own voices on every system. AI apps get `search_everything` and `decide` (ADR-136, ADR-137).

## People

- People › Catch up: before you see or call someone, what you said you'd do for them, what they said they'd do for you, what to ask about, and who you haven't talked to in a while. Each has the words and the moment to play. Free, found on your computer with no AI service; nothing is sent to anyone (docs/user/catch-up.md). On a phone, the top bar no longer runs off the side.
- People: a person's page also suggests voices your own workflows found (Speakers, then Index voices), with a clip. "It's them" puts the file on their page and in the people graph, and stays when the workflow runs again (docs/user/people.md).

## Dictionary, clipboard and keyboards

- A keyboard for your archive on the Mac. **Library › Dictionary** keeps your own words and snippets, with ideas from your recordings, documents and email. **Library › Clipboard** keeps what you copy once you turn it on: searchable, pictures too, with forbidden apps, and limits or none; no AI reads it. Quick Search (Option+Space) now inserts snippets, what you copied and lines of the archive into the app you're in, and Fusion's own Mac keyboard (menu bar › Set Up Keyboard…) types them as you go (ADR-138, docs/user/dictionary.md, docs/user/clipboard.md).
- Fusion's keyboard for the Mac no longer takes what Quick Search types for you as your own typing, so its last word isn't left underlined with suggestions.

## iPhone, iPad and your other devices

- **The iPhone and iPad app opens your whole library.** Search or ask from Home, look through your files by day, play a
  recording from any line, see who's in it, name faces and approve what waits. Under Capture, record, add photos and
  files, or paste a link: it waits on the device until your computer answers. An iPad shows the list and the details
  side by side. Settings › iPhone and iPad has a switch for each: Library, Add and change, Clipboard history. A device
  you paired before has the first two off: turn them on there. Not tried on a real device yet. Docs:
  `docs/user/iphone.md`.
- **Fusion on iPhone and iPad, with a keyboard.** An app and a keyboard that suggest your dictionary's words in any
  app, turn shortcuts into whole texts, and search your archive to insert what you find. The dictionary works without
  a connection; the archive is asked for over your Cloudflare tunnel, or the mesh. Pair a device in Settings › iPhone
  and iPad, and put the app on it with `make iphone` (a Mac with Xcode; a free Apple account is enough). Not tried on
  a real device yet. Docs: `docs/user/iphone.md`.
- **Open Fusion from anywhere.** The whole app through a Cloudflare tunnel, behind a sign-in page: with Google, GitHub or
  any OpenID Connect provider for the people you list, or a simple username and password. Settings › MCP and remote
  access: turn it on, press *Make one for me*, *Save the sign-in*, *Get an address*. Nothing opens without a sign-in,
  and you can sign any browser out there. Paired phones now also learn your own domain's address, which they didn't.
  Not tried with a real tunnel or provider yet. Docs: `docs/user/remote-access.md`.
- Sync between your computers through iCloud Drive or any other synced folder: your dictionary, clipboard history and search index, each only when you turn it on, locked with your passphrase before it leaves. Search shows what's on your other devices too (docs/user/sync.md).

## Workflows, models and functions

- **Google's small models, on your computer.** Fourteen new workflow steps: hands and gestures, face mesh, body pose in 3D, whole body, quick face finding, what kind of thing a picture shows, how alike two pictures look, cut-outs of people and things, changing a background, following a thing through a video, naming 521 sounds, proofreading, and summaries with no AI set up. On a picture's page, *Cut out* lets you draw over anything and save it as a PNG. *Objects* can use RF-DETR or EfficientDet, and *Tone of the text* MobileBERT. Three ready workflows. Nothing here says who someone is or how they feel (ADR-135, ADR-137, docs/nodes/google-models.md).
- **Transcribe on another machine's GPU.** A Transcribe (whisper) node on the canvas has **Run on**: this computer, one of your nodes, or a pool of rented machines. A pool tries your own GPU machines first, then rents one from Lambda Cloud with your approval and inside your budgets. Only the sound, the model and the node's settings go there, and the sound is deleted after the run. Rented GPU machines need a Fusion build with CUDA (`make linux-gpu`). Tested with pretend machines only. See [Rented machines](docs/user/rented-machines.md).
- Compare models scores each kind of eval question by its own rule (true or false, one choice, several choices, short answer, open) and shows a line for each kind, so you can see where the fine-tuned model got better (docs/user/fine-tuning-and-evals.md).
- Functions: "Sandboxes at once" lets a function answer up to 20 calls side by side, and background (`Event`) calls that fail are run again after 1 and 2 minutes, as on Lambda. Set "Retries for background calls" to 0 if running twice would do harm (docs/user/functions.md).

## Security and fixes

- **Old storage settings are locked again with a strong password.** Fusion 0.1.0 to 0.5.0 locked `rclone.conf` with a
  password that could be guessed. Fusion now finds such a file as it starts, locks it with a new password and checks
  that it opens before the old file goes; stopped halfway, it finishes the next time. Copies of the old file somewhere
  else (a shared or lost drive, Time Machine, a computer you added as a node) stay weakly locked. If somebody else may
  have one, change those storage passwords at each service. Adding a node no longer sends it an encrypted
  `rclone.conf`, which it could never open.
- **Keys only from secure random numbers.** The password that locks Fusion's storage settings (`rclone.conf`) was
  made from guessable random numbers in 0.1.0 to 0.5.0, on every system. New ones come from your computer's own
  secure random source. An old one is changed the first time this Fusion starts. Backup keys always asked the secure
  source first and need no change on a Mac; now Fusion stops with a message if the source fails. The docs also say
  that the default store's copies and catalogue snapshots are readable by the service that keeps them, unless the
  store is a secure store.
- **Saved keys on Linux stay in reach.** A malformed message from another program could cut Fusion off from the Secret Service (GNOME Keyring, KWallet), where it keeps your keys, until you restarted it (RUSTSEC-2026-0724). No key could leak. The keys you saved stay where they are: you don't have to do anything. In the desktop app on Linux, the same message can still stop the tray icon until the app restarts.
- **Plugins run on wasmtime 51.0.2.** It fixes three security holes (RUSTSEC-2026-0691, -0692 and -0693) that could let a WebAssembly plugin crash Fusion or write to its memory.
- **Watched folders are transcribed in a Fusion built from its source code.** With a speech model set by name (`large-v3`, `turbo` or `light`), recordings in a watched folder were only listed, with no transcript and no error. They're transcribed now, the ones already listed too, and the model is downloaded once if it isn't there.
- **Two tasks that need the same new model both get it.** When both asked while it was still downloading, the second could
  fail with "No such file or directory".
- **Resume carries on with every recording.** When you paused while Fusion was putting off an English recording until after the others, that recording waited until Fusion was started again. It's taken up again now.
- `make desktop`, `make install` and `make run` build the web app first when its sources changed, so an updated Fusion no longer comes with the old pages.

# 0.5.0 (2026-12-15)

Fusion 0.5.0: a Linux node set up from the Mac gets a Fusion that starts there. The Linux build now runs on Ubuntu
22.04, Debian 12 and newer (glibc 2.35), and when a node can't run it, Fusion says why.

## Nodes and Linux

- **Updating a Linux node from an installed Fusion works again.** The Linux release build is now made on Ubuntu 22.04 (glibc 2.35), so it starts on the node (0.4.0's needed glibc 2.43). Nodes get the release of this Fusion's own version first, a CUDA node gets the released build when this Fusion has no source to build from, and a build that can't start there says it needs a newer Linux instead of asking for source. Docs: `docs/user/nodes.md`.
- **The Linux install line checks the download starts before it installs it.** On a system too old for it, nothing
  is changed and it says what to do. Linux now needs glibc 2.35 or newer (was 2.39).

# 0.4.0 (2026-12-15)

Fusion 0.4.0, the fourth public alpha: the Agentic AI Factory. An assistant on every page that can do anything Fusion
can, voice chat, transcribing the rest of partly transcribed recordings, every model learning from your corrections, a marketplace for workflows and plugins, tables and fields
from your PDFs, facts and OCR in Urdu and other languages, a live monitor, and state machines that run more of Step
Functions.

## The assistant and voice

- **An assistant on every page that can do anything Fusion can.** Press ✦ Assistant (⌘I or Ctrl+I) and ask it to
  find, organise, clean, train or set something up: it calls Fusion's own actions, shows each step with Undo where it
  can, and asks before it touches your files, deletes, sends or spends. Pick how much it may do on its own in
  Settings › Assistant: Ask for everything, Autopilot or Allow everything. New nodes and tools find personal details
  and secrets and mask them. Docs: `docs/user/assistant.md`.
- **The assistant shows its plan first, and asks you anywhere.** Before multi-step work it shows the plan: Run it
  all, Step by step or Don't do it. Its questions also wait on the Approvals page and on Telegram. Find and Remove
  personal details can ask your local AI model for names Fusion doesn't know yet.
- **Voice chat: talk to Ask and hear the answers.** Hold **Talk** (or Space) to speak, or go hands-free (a pause
  sends, talking over an answer stops it). What you say is heard on this computer by whisper.cpp; answers are read by
  macOS's own voices or the browser's elsewhere. Pick the voice, pace and language in Settings › Voice
  (`docs/user/voice.md`).

## Models that learn

- **Every model learns from your corrections, by itself.** Data › Learning now has a loop for search by meaning,
  reranking, the speech model and the cheap model, beside faces, voices and pictures. Each turn freezes a dataset
  version, trains, scores the new model against the one in use on corrections it never saw, and uses it only when it
  is better, after your OK unless you let it switch by itself. The cheap model's loop costs money, so it stays off
  until you turn it on. Docs: `docs/user/learning.md`.
- **Search by meaning uses Google's EmbeddingGemma 2** on your computer by default (350 MB, once). Your existing
  index is kept: each embedding model has its own index, side by side, and Settings › Ask › Search by meaning picks
  which one search uses. MCP's `search_meaning` takes an optional `index`.
- **Fine-tuning on a rented GPU or a chat model takes five steps.** Paste the key where Datasets › Fine-tune asks,
  press the button, confirm the price, wait. RunPod no longer needs S3 keys, and the demo ships a frozen chat dataset
  to try it on. Docs: `docs/user/remote-training.md`.
- **AI apps can make datasets over MCP** (scope `fusion.datasets`): every example an app writes waits for your review
  on the Datasets page (`docs/user/mcp.md`).
- Better answer?: a Fill Better answer? node and a daily workflow (off until you turn it on) keep the queue of
  questions topped up.

## Documents and languages

- **Transcribe the rest.** Recordings that voice rules transcribed only in part are marked "Transcribed in part" and
  can be filled in from the recording page, picked rows, a whole search, `fusion run --fill-gaps`, over MCP or by the
  assistant. Only what the lines don't cover yet is transcribed; your corrections stay, and the version from before is
  kept (`docs/user/transcribe-the-rest.md`).
- **Tables and fields from your PDFs.** Each new PDF gets its page layout on your computer: headings, paragraphs,
  lists, tables, pictures, forms and check boxes. Tables are kept as rows, CSV and Markdown, fields like *Invoice
  date: 3 March 2026* become the document's facts, and the text comes out as Markdown in reading order. Four nodes
  (Page layout, Reading order, Tables, Fields) and a *Page layout* workflow; macOS and Linux for now
  (`docs/nodes/documents.md`).
- **Facts, questions and OCR in Urdu and other languages.** Facts and questions are found in every language a passage
  is in, Urdu and Roman Urdu included, and Read text (OCR) also reads Arabic script, Devanagari, Cyrillic, Greek,
  Korean, Thai, Tamil, Telugu and Chinese/Japanese with small local models (`docs/user/facts-and-questions.md`).
- Default store: archived copies are written again when their tags, people, homes or collections change.

## People

- People graph: faces, picture tags, emails and documents now link people too, not only shared recordings; a video's
  faces and voices count as one occasion.
- **"How do they know…"** on a person's page shows the chain of people between two people and how often each pair is
  together (`GET /api/graph/people?name=A&to=B`).

## Workflows, machines and state machines

- **Marketplace for workflows and plugins.** **Workflows › Marketplace** lists what's shared in Git registries; install
  asks once for everything an item needs, and **Publish…** on the canvas opens a pull request for you. Plugin nodes can
  now be an API call (`http`), a program (`cli`) or one MCP tool (`mcp`) written in YAML (`fusion market`).
- **Monitor: live processor, memory and graphics charts** (Apple Silicon through Metal, NVIDIA through CUDA) for this
  machine and every node or rented machine, three small bars in the header, and limits that raise an alert
  (Workflows › Monitor, `docs/user/monitor.md`).
- **Rented machine pools use your own machines first**, and rent one only when none has room.
- Functions: an invoke address answers Lambda's own Invoke API over your private network or the mesh, and layers
  (up to five per function) are laid at `/opt` as on Lambda (`docs/user/functions.md`).
- State machines wait for callbacks (`.waitForTaskToken`, `HeartbeatSeconds`), run JSONata (`QueryLanguage:
  "JSONata"`) and run Distributed Map (`ItemReader`, `ItemBatcher`, tolerated failures, `ResultWriter`) as Step
  Functions does (`docs/nodes/state-machines.md`).

## Install and the app

- **Homebrew:** `brew tap adeelahmad/fusion https://github.com/adeelahmad/fusion.app`, then
  `brew install --cask adeelahmad/fusion/fusion` for the Mac app or `brew install adeelahmad/fusion/fusion` for the
  command line (`docs/install.md`).
- The Dock shows Fusion's new icon after an update (`make dock-icon` refreshes it by hand).
- The feature list and the website catalogue mark every feature and journey as developed and tested, developed but
  not yet tested for real, or open.

# 0.3.0 (2026-12-14)

Fusion 0.3.0, the third public alpha. Facts, questions and new kinds of datasets from what you already have, email
that only brings in what's worth keeping, Fusion's details written into your archived files, a cheap model for bulk
work, documents that read like transcripts with a language on every file, and a better screen recorder on the Mac.

## Datasets and search

- **Facts and questions on every recording and file.** Two new tabs show the facts a resource's text states and the
  questions it answers, found by two small local models (no AI provider) and kept only when a reader model finds the
  same answer in the text. Edit, add or take out any of them; every change is a new version. New documents and emails
  are read as they arrive (`text.facts` node). Docs: `docs/user/facts-and-questions.md`.
- **Which passage answers? and Build Q&A.** Data › Which passage answers? shows a question with the passages search
  found for it: pick the best (keys 1 to 5, 0 for none) and **Save as dataset** makes the **Reranking** dataset.
  **Build Q&A** in Search puts every question your files answer in **Grounded Q&A**, with answer and passage.
- **Similarity sets from Search.** Tick lines and press **Build similarity set**: each passage is shown beside its
  nearest on Same or not? › Passages. **Save as dataset** makes **Similar passages**, ready to fine-tune an embedding
  model; the answers also train search by meaning.
- **Export Ask conversations** as OpenAI chat messages JSON, JSON Lines, Markdown, HTML or PDF, and **Make a
  collection** of the recordings, documents and pictures the AI read (`fusion chats`, MCP `list_chats`,
  `export_chat`).

## Documents and languages

- **Documents read like transcripts, and a language on every file.** A PDF, a scan, an email or a web page opens
  like a recording's page without the player: text by page with Find, names highlighted and linked, and the people,
  graph, ask, tags, notes, language and datasets panels beside it. Every file and recording has a language (its own
  and its translations), found on this computer when nothing else says it, Roman Urdu included; Files filters by it,
  and Ask and the MCP server can read documents and list files by language. Docs: `docs/user/documents.md`.

## People and email

- **Rank and clusters in the people graph.** The People page has Rank and Cluster columns and a Cluster filter; each
  person's page shows their rank and the others in their cluster. Path search on the map now uses petgraph
  (`GET /api/graph/people`).
- **Only email worth keeping comes in, the rest waits in the Inbox.** Mail with an attachment, or someone or
  something you know in it, joins your library; newsletters and everyday mail are held back. **Library › Inbox**
  shows them all, takes one in and assigns it to people. Search has a **Type** picker. Every message goes into
  backups with Fusion's details in its headers. Docs: `docs/user/email.md`.

## Archive and AI

- **Fusion's details inside your archived copies.** Every file copied to the default store carries its Fusion ids,
  where it came from, its tags, people, homes, collections and the original's SHA-256 as XMP (JPEG, PNG, MP4, MOV,
  M4A, WAV, MP3, PDF) or a `.xmp` beside it; originals are never changed (ADR-120, `docs/user/archive-metadata.md`).
- **A cheap model for bulk work.** Settings › AI › Cheap model: DeepSeek (hosted), any OpenAI-compatible server, or
  a free local one through Ollama, for name clean-up, labels, kinds, homes, Q&A and ranking at scale. Every call goes
  through Costs (ADR-123, `docs/user/cheap-model.md`).

## Capture and the app

- **Mac screen capture through ScreenCaptureKit** (macOS 15 and later): password managers and private browser
  windows are cut out instead of stopping the recording, and **Record the computer's sound too** records the other
  side of a call. Older Macs keep ffmpeg (`docs/user/screen-capture.md`).
- Also new since the 0.2.0 notes: the **"Signal to graph" logo** replaces the infinity mark, and the app, website
  and docs meet **WCAG 2.2 AA** (keyboard focus, Esc, 4.5:1 contrast, a new Largest text size; `docs/ACCESSIBILITY.md`).

# 0.2.0 (2026-12-14)

Fusion 0.2.0, the second public alpha. Less to set up, sandboxes anywhere, a private mesh you can add a phone to,
and the first steps that call AWS, plus a one-line installer and costs you approve first. Items marked *(experimental)* are built and covered by tests but have not yet
been run against real accounts or devices.

## Less to set up

- **AI works with nothing set up.** Fusion uses its own small model (Qwen2.5-1.5B, 1.1 GB, downloaded once on the
  first AI answer, on your computer) until you pick a provider in Settings › AI. A **Set up AI** button shows
  wherever something needs a model, with a model already picked for the provider: paste the key and save.
- **Plugins built in.** The compute plugins (RunPod, AWS, Lambda, Azure, OpenAI-compatible fine-tuning) come inside
  `fusion`; no `make plugins`.
- **The Linux download has the sandbox**, so Label Studio, OpenRefine, Run a command and the AI agent need no build
  from source. Adding a node copies the newest public release, with no GitHub sign-in.
- **Ask an AI agent**, a new built-in workflow: open Workflows, click Run… on it, then Run.
- **Open in Label Studio in one click**, at the top of every dataset; Fusion signs you in itself.
- **The Work and tech Q&A dataset no longer stops on a first run**: until Fusion knows your voice it uses every
  speaker's lines, so it works on the demo too.
- `docs/setup-steps.md` counts the fewest steps from nothing to each feature on Mac and Linux.

## Sandboxes, nodes and the mesh

- **Run any sandbox on a node**: the chat's shell, Run a command, the agent, OpenRefine, Label Studio and speech
  training each pick *this computer* or a compute node, over private or mesh addresses only (ADR-100).
- **Mesh, part 2**: your Fusion machines join by themselves when linked, Fusion relays for devices that can't reach
  each other and starts tunnels itself, with IPv6 on its UDP port (ADR-102). Linked nodes are more tightly limited
  in what they can do to each other's mesh and sandboxes.
- **Add a phone** in Settings › Mesh joins a phone with one QR code (Mobile Nebula 0.8.1 or newer), 14 steps instead
  of 21. *(experimental: not yet tried on a real phone)*

## Recordings and email

- **Broken recordings are "Invalid source files", not failures**: their own grey count on the Dashboard, left out of
  the failure count, with Check their sound, Try again, Archive and Delete on Watched folders.
- **Email accounts no longer warn when Gmail closes the connection**: a dropped connection is reopened at once and
  TCP keepalive keeps it from going quiet; real outages still warn.

## AWS steps for workflows *(experimental: tested against recorded AWS answers, not live accounts)*

- S3 get, put, list, delete and share links; invoke a Lambda function.
- SQS send, receive and delete; SNS publish; EventBridge put events.
- Step Functions executions, DynamoDB get, put and query, AWS Batch jobs and ECS (Fargate) tasks.
- SageMaker processing jobs and batch transforms.
- With your own AWS keys or a role to assume (Settings › Plugins › AWS; docs/nodes/aws.md, ADR-111). Throttled
  calls wait and retry (ADR-108).
- ADR-106 fixes the names for a separate serverless track (running Step Functions and Lambda code on your own
  machines); nothing in the personal app changes.

## Privacy

- **Anonymous usage statistics, opt-in and off by default** (ADR-107): if you say yes on first run, Fusion sends once
  a day a random install id, its version, the system and how often each part of the app was used, never file names,
  text or people. Change it in Settings › Privacy or with `fusion usage-stats off`; `DO_NOT_TRACK=1` forces it off.
  A build made without a statistics endpoint never asks and sends nothing.

## Website and docs

- fusion.app.adeelahmad.net: the brochure with a scroll tour, a full docs site (quick start, concepts,
  architecture, threat model, nodes, flows, plugins, API and MCP), an MCP page, phone layouts, and visit and
  download counting on the website only (docs/analytics.md).

## Install, costs and rented machines

- **One-line install for Mac and Linux**: `curl -fsSL https://fusion.app.adeelahmad.net/install.sh | sh` finds the
  newest release, checks its SHA-256, installs without sudo and updates Fusion when run again (docs/install.md).
- **Costs are one layer for everything that can charge you** (ADR-112): AWS calls, paid plugin calls, rented
  machines, remote training and billed router calls are estimated first, held to your budgets and recorded with what
  they really cost. Rented machines, training and anything over $1 ask for your OK in Settings › Costs.
- **Rented machines that start when work waits** *(experimental)* (ADR-109): a pool in Settings › Sandboxes rents a
  machine only when work waits and your grant allows it, joins it to your mesh without your catalogue, and stops it
  when idle or at the cap. Spot machines are supported. Off until you make a pool.

## Serverless track *(experimental: tested against recorded AWS answers and local sandboxes, not live accounts)*

- **State machine node** (`flow.states`) runs Amazon States Language definitions as AWS writes them, with Tasks that
  run Fusion steps, saved workflows and functions.
- **Functions** run AWS Lambda handlers unchanged in sandboxes made from AWS's runtime images, warm between runs
  (Workflows › Functions, `fusion functions`, ADR-114).
- **S3 as a source** and queues as triggers; schedules can run once with no item, and workflows can run without a
  resource (ADR-113).
- Batch, ECS and SageMaker jobs are priced before they start, metered while they run and stopped at your budget.

## Writing

- A content guide (docs/CONTENT_GUIDE.md) sets Fusion's voice and words; times in the app show on the 24-hour clock.

# 0.1.0 (2026-12-13)

The first public release of Fusion: a local-first app for your own recordings, videos, pictures, documents
and email, in one binary. What it does, area by area (docs/FEATURES.md lists every feature, what is verified, and its user journeys):

## Platform and core

- Renamed pytts to Fusion, first step: fusion command (pytts kept as a link), FUSION_ env vars win, Fusion.app, nothing recorded changes
- Rename, second step: Fusion everywhere (pytts renamed in code, messages and docs), the Fusion mark in the menu bar, Cmd+, opens Settings; stored names kept so nothing breaks
- One binary: no Python anywhere, remote nodes get the fusion binary, ffmpeg downloaded on first use and pinned, every model pinned with its licence
- Resources and catalogue extensions: every file a resource, facts by source of trust, derivatives, resources API
- Node roles: nine roles (source, meta, derive, extract, make, dataset, output, control, query), the core keeps each role's output, fusion plugin new
- Exactly-once commits: commit ledger, nothing written twice after a crash, Idempotency-Key on outgoing requests
- Resource pages: every file has a page (curated metadata on top, your notes below), one click from search, lists and runs; search over every node's results; analysis view; MCP search_results, resource_info
- Secrets in the OS store (Keychain, Credential Manager, Secret Service): AI, MCP, Telegram, Hugging Face, tunnel, backup, dataset and plugin keys
- Settings in the native place: plist on macOS, registry on Windows, XDG on Linux
- rclone config encrypted, its password in the OS secret store
- Memory limit: one budget for Fusion, its models, flows, plugins, VMs and child programs; runs pause when over
- Local storage limit: least-recently-used offload to the default store through rclone, fetched back when read, plain 'storage full' message
- Pins, streaming cache, datasets and fine-tuning files counted inside the storage limit; Biggest items list
- Streaming through rclone's VFS cache: everything streams, cached on first play, LRU eviction, held to a tenth of the limit
- Watched folders: half-written restored copies never picked up; a remote folder's first listing no longer holds up the queue; remotes listed 8 folders deep, soundless fragments skipped
- Sandbox (microsandbox VMs) on by default in the Mac build; fusion sandbox check boots it
- Sandboxes page: VMs by who started them, images, disk, Clean up, hourly clean-up of idle VMs; fusion sandbox ls, logs, stop, rm, prune, df
- Mesh part 1: Fusion is a Nebula certificate authority; phones and laptops enrolled by QR, revoke, Settings › Mesh, CLI, MCP
- Mesh part 2: the tunnel inside Fusion (Nebula responder, lighthouse, web and API at 10.73.0.1): no NAT trouble, no public IP
- Namespaces (Work, Home and more): kept apart in every way, each its own home; a switcher you can reorder; search across them as a facet; MCP lists them and searches one or all
- Homes, the PARA way: projects, areas and resources, nested; one home per topic, person, dataset or collection; recordings follow their topics; Needs a home with guesses; Review of projects; Undo; /api/homes, MCP list_homes and get_home
- Kinds of things (the ontology): Person, Organisation, Place, Project, Event and your own kinds, nested; typed links between things (works on, member of, attended…) checked against their kinds; Needs a kind with DBpedia and name guesses; Undo; /api/kinds, MCP list_kinds and get_kind
- AI guesses for homes and kinds (Ask AI to guess, and once a day by itself; nothing filed until you press), links offered from the graph (From the graph), and Library › Day: one day's recordings, files, people heard, things filed and notes, with Back and Next; /api/day, MCP get_day
- Branding kit: Fusion's name, infinity mark, icons and colours in one place for the web app, the desktop shell, the README and link previews
- A stopping server waits at most 10 s for open connections
- Stable Mac signing (the Keychain asks once, not every build) and the web app built with a supported Node
- Top bar groups pages into menus so nothing overlaps
- Pages that showed errors for nothing fixed, after a sweep of every page
- Add a Linux GPU machine from the Mac: Fusion copies the latest release build or builds itself there (CUDA when the GPU has it, CMake 3.18+ brought along, nvcc found, says why a build failed), then updates incrementally
- Releases: Conventional Commits checked, one version for every part, release notes from small files, a release PR that tags a version; 2.18.0 released
- Datasets page redesign: a builder and viewer (Examples, Make more, Finish and use), examples shown as words not JSON, simple by default, Advanced for tables, splits and prompts; Make them: a model writes new examples you keep or throw out
- Topic passages show their real text and source (not the topic's name); Find the passages again for older Sources datasets
- Long actions run in the background: the dialog closes, a Jobs list in the header shows progress and Stop, a toast says when it ends
- Security updates: wasmtime, snow, x25519-dalek and web libraries
- CI: Windows links the C runtime statically; builds and clippy 1.100 on the owner's self-hosted Mac runner (hosted runners blocked by billing); cargo fmt checked in every Rust workspace
- Built-in demo: six invented, transcribed meetings with named speakers, loaded from the first-run Welcome (Explore the demo) or `fusion demo load --use` into a namespace of their own (Demo)
- Mac DMG with the fusion program inside Fusion.app, built and attached to a GitHub release by the Desktop workflow (the full Tauri app, clippy with the sandbox feature, an unsigned DMG with READ ME FIRST)

## Workflows and canvas

- Flow engine in the app: typed ports, memo by content (done work never re-runs), lanes for CPU/GPU/disk/remote, retries with backoff, flows.db
- Transcription shown as the built-in default flow; your daily transcription runs exactly as before
- Canvas: wrong connections refused, versions kept, dry run, run page with pause, resume, cancel, retry, review steps
- Model and web steps: prompt (AI prompt node fed by earlier steps' text, data and resource), map, reduce, ask with citations, HTTP request with an allow-list; waits for a model server that isn't up
- Rivet-style run visualizer: one file's path through a run, replay from any step
- Workflow engine status and limits on the System page: runs at once, retries and waits, most steps per file
- Atomic audio nodes: decode, measure, restore, denoise, silence, VAD, level, cut, whisper, SenseVoice, voiceprints; flow transcription-steps
- Control flow: if / else, switch, by kind, merge, pick, for each, sub-flows (flow.call)
- Run a program (exec.cli): a command-line tool in the sandbox as a node, succeeded / failed branches
- More small nodes (PR 88): pictures (boxes drawn, resize, regions, corners), sound features (loudness, pitch, tempo), speakers onto transcript lines, text (keywords, links, tidy, tone of documents and email, names via the AI model), export as JSON / XML and boxes as COCO / YOLO; built-in flow text-analysis
- Body pose (ViTPose), where people look (MobileGaze), Segment Anything cut-outs (SlimSAM); built-in flows bodies-and-gaze and video-bodies-and-gaze, run by hand
- Sound search (CLAP): every new recording and video listened to every ten seconds, tagged (speech, music, applause, dog barking…); Search page 'Moments that sound like…', 'Listen to my recordings' backfill, MCP search_sounds
- Loop nodes: For each and Repeat (while / until, most rounds, cancel), each running a body flow
- Workflows page: workflows, runs, webhooks tabs; per-workflow page; Steps table; item inspector with Retry and Replay from here
- Webhooks: start or resume runs (hook.wait), called locally or through the Cloudflare tunnel, per-hook token in the keychain; tag.added triggers
- Inngest-style flow control: concurrency, throttle, rate limit, debounce, priority, cancel on an event, retries; event triggers; sleep and wait-for-event steps
- Traces, step logs, Dashboard, Events and a run timeline; bulk re-runs
- Shadow runs, A/B variants, scores and the Compare tab
- Heard events at GET /api/events/heard; the start-up crash from two /api/events routes fixed
- Human approval node (flow.approve): Approvals page, notification, Telegram Approve / Reject buttons, timeout, audit kept
- AI agent node (agent.run): objective, tools you pick, sandboxed shell, max turns, minutes, tokens, context size, compaction; local model or a frontier endpoint
- Model as judge (llm.judge) and the 'Entities, judged, doubtful ones to an agent' flow
- AI spend ledger and budgets: every model call priced, budgets per month, workflow, run and file; AI budget, Estimate AI cost, Within budget?, Maths nodes; remote training priced too

## Plugins and sandbox

- WebAssembly plugins in the binary (wasmtime), opt-in programs, plugin secrets, fusion plugin check/run/list/link/allow
- Plugins call out through the host, hooks as flows, install from an index with approval, Settings › Plugins
- Python node: CPython 3.12 for WASI in the sandbox, pinned, approved by code hash, fuel / memory / time caps
- microsandbox VMs for tools (Label Studio, OpenRefine, Run a program, chat shell, agent shell)

## Chat (Ask)

- Whole answers, continue where it stopped, auto-compaction, attachments, per-chat folders
- A shell per conversation in a microVM, Fusion's tools as commands; fix tools for transcripts and the graph, each fix a training label
- Ask searches documents, emails and on-screen text by meaning too, citing pages

## Audio (the original app, kept)

- Transcription with whisper.cpp: big batches, progress saved on long files, skip / backup / overwrite, Urdu-only mode, language probe
- Same-named speakers become one person, plus Merge and Unmerge people
- No more '0 transcribed' notifications: the count is right, and a run with nothing new stays quiet
- Sound repair before transcribing: declip, declick, dehum, GTCRN, LavaSR, dereverb, isolate; set per watched folder
- Speakers: CAM++ voiceprints, diarisation, known voices, voice rules; SenseVoice line tags kept as they are
- Music or talk, reuse parts heard before, garbled-line repair, translation, sentiment and mentions per line
- Restore the sound of a whole file (audio.restore_file) to a 48 kHz FLAC
- Waveform player with people at their timecodes (their face, else a letter), under the video too; offloaded files play from the store copy

## Screen, meetings and video

- Screen and meeting capture (source.screen): off by default, pause, excluded apps and titles, keep days; keyframes linked to who was speaking
- Every video node runs by itself on keyframes (video-frames v5): OCR, meaning, CLIP, scenes, objects, captions, faces found, face restore, upscale for small videos; 'Look at my videos' backfill
- OCR on keyframes and pictures (image.ocr), searchable at its time, MCP on_screen
- Picture search finds moments in videos (CLIP on keyframes)
- Faces in videos found and recognised by themselves (flow video-faces, while recognition is on); turning recognition on backfills
- Lookalikes, nearby and Find duplicates (Duplicates page, System card, MCP); review only, nothing deleted
- Duplicates only when truly the same: similar but different videos listed apart, under Similar, with a score; the Duplicates page loads again
- Existing videos in watched folders get the same treatment as screen recordings
- Actions on screen inferred by a vision model from keyframe pairs (clicks, typing, keys, scrolling)
- Task label by the person, review and correction of each step ('Steps on screen'), action dataset for computer-use models
- Video playback on its page, watching copy, poster, WebVTT captions
- Small video nodes from the owner's scripts: frames every N seconds, shot cuts, drop repeated frames (Keyframes in 3 parts, Keyframes kept), motion events and still stretches, cut a clip, summary reel, frames to a video or a PDF, objects tracked across frames; built-in flow video-analysis
- Video workflows by frames and by shots; Scene search page (/scenes): find shots by words, by a dropped or pasted still, or like a frame, with % match, timecodes and the clip; video-scenes runs by itself on new videos; MCP search_scenes
- Video training set (video-dataset): shots scored for looks (LAION aesthetic), watermark and motion, poor ones dropped, clipped, captioned (Florence-2), exported for finetrainers and as a Hugging Face video folder

## Pictures

- Every new picture goes through the pictures flow by itself (facts, place, sidecars, colours, codes, CLIP, objects, captions, moderation, OCR); 'Look at my pictures' backfills older ones
- Pictures with no model: decode, flatten, colours, QR and barcodes, EXIF, offline place names
- HEIC / HEIF (iPhone photos) through macOS ImageIO
- Faces found on this computer (YuNet)
- Face recognition for people you name (SFace), off until turned on, local only
- Faces page: name, not them, merge, forget, the recognition switch, lookalike groups, Find faces in my files
- Right face matches: fix wrong matches; Select all and Select none; a similarity slider; remove faces from a person or add other faces to them
- Find pictures by what they show: CLIP (image.embed), a picture search on the Search page, MCP search_pictures
- Objects (YOLOX), find in picture by words (OWLv2), captions
- Built-in captioners: BLIP and Florence-2 (captions, find, handwriting), downloaded on first use
- XMP / IPTC metadata and sidecars, Google Takeout JSON (meta.sidecar); tagged names linked to people
- image.moderate: flag sensitive pictures (nudity, violence, weapons), also a dataset filter
- Restore faces (GFPGAN; CodeFormer opt-in, non-commercial) and upscale (Real-ESRGAN x2/x4, pictures and keyframes)
- People in this picture: tag a person by their face; person page Faces tab
- A person's page suggests 'Looks like them' faces and 'Sounds like them' voices, with clips; It's them, Not them, Undo
- Text read off photos searchable by meaning; Show where draws a box around the words or thing you searched for in a picture (MCP search_pictures show_where)

## Documents, email and web

- Document nodes: doc.meta, doc.text, doc.render, doc.ocr, doc.split, doc.to_pdf (PDF/A via anytopdf-rs); PDF, DOCX, PPTX, XLSX/ODS, ODT/ODP, MD, HTML, EPUB, TXT
- Search by meaning over documents, emails and OCR text (text.embed in the document, email and video flows), older files caught up in the background, Ask and MCP search_meaning
- Watched email accounts over IMAP: email.parse, email.text, email.people, flow email, Settings › Email accounts
- Kinds of file and flows per watched folder (and per mailbox)

## Search, tags and graph

- Search: words, meaning, file names, spelling variants (Sonic), stop words, sort, columns, paging
- Knowledge graph: WebGL map, Same thing?, groups, claims, snapshots, DBpedia types, graph tools
- Notes pages (BlockSuite), fields on everything, links with fields, highlights and comments, collections as channels, duplicates
- Topic and person pages in three panes, like your knowledge-graph explorer: facts, People and Places cards, connections, sources and quotes on the left, notes in the middle, the source reader with mentions highlighted on the right; both sides and every card fold away; MCP get_dossier
- Junk people and places cleaned up: Urdu and English word lists, then DBpedia, then the AI model in batches, then duplicates grouped under one; runs on a schedule; ⋯ fix menus and Clean up names on pages; Undo; fusion graph review
- DBpedia through one of your nodes: name lookups, Spotlight and SPARQL go over the node link to your own machine, which answers from DBpedia Spotlight in a sandbox VM there (or its label copy) and refuses public addresses
- Faces and Datasets tabs on each recording's page: who is seen in it, and every dataset row made from it, its transcript or other derived files, linked
- Tags and metadata as nodes: meta.get/put/update, tag.add/remove, Tags page, tag.added events, 'like' test in If / Switch; names confirmed by the owner
- search.tags, search.graph, search.content; voice.index/search; face.index/search/tag

## Datasets and evals

- Datasets v1: Work and tech Q&A from your own voice, PII masked, review rows, frozen versions with a digest, no leakage between splits, JSONL export
- Screen-text datasets for vision models (data.frames)
- Action datasets for computer-use models (data.actions)
- Speech dataset: tick lines in Search, check their words (fix the transcript if needed), they join Fine-tune › Speech
- Eval sets and base-vs-tuned compare (eval.set, eval.compare, flow dataset-eval)
- Benchmarks: trusted evaluation data for an agent, in a review-and-improve loop: run, review where the model fails, fix rows, train again, compare
- Better answer? page (hot or not for answers): pick a topic, several models write questions grounded in your archive and answer them; pick best and worst blind; each pick is an SFT row (prefer-sft) and a DPO row (prefer-dpo) at once; inline edit; feedback sends the worst back to be rewritten; Leaderboard
- Refine a dataset in OpenRefine (in a VM) or with Python, back as a new draft, re-masked
- Make data from documents: split into chunks (by headings, paragraphs, size or code; fix cuts by hand on Make data › Chunks), domain label tree and tagging, questions in a style you pick, answers with reasoning and an improve pass, multi-turn conversations; flows dataset-doc-qa and dataset-doc-dialogue, run by hand
- Picture questions and answers (pictures, or a PDF's pages as pictures) and distilling a topic with no documents (topic tree, questions per area, answers with reasoning); flows dataset-image-qa, dataset-pdf-qa, dataset-distill
- Eval questions (true/false, single choice, multiple choice, short answer, open) from documents; a Leaderboard (Elo) from your blind picks on Better answer?; a Playground that asks up to three models side by side
- Genre and audience pairs per document, and every dataset prompt editable for the home (Make data › Prompts); tokens and cost per model, day and source on the AI spend page
- Topics word cloud and grid per namespace, a page per topic, and datasets generated from picked topics: review the grounded data first, OpenRefine round trip with automatic re-import, then models, sample count, grounded or general, and your own prompt; the Refine tab goes and each dataset opens in OpenRefine (new version) or Label Studio with a template

## Fine-tuning and training

- Fine-tune the embedding model: active-learning pairs, adapter trained in the binary, before / after evaluation, one-click switch
- Same or not? page: judge face, voice and picture pairs; trains an adapter, judged on held-out answers; Use it switches faces, voices and pictures to it
- Label Studio labelling (in a VM or your own), Fine-tune page, publish adapters to Hugging Face (private)
- Whisper LoRA on your corrected and picked lines, WER before / after, switch and back
- Train on a rented GPU: RunPod and AWS SageMaker compute plugins, priced and held to budgets, multipart uploads, a check and a cheap trial with your keys first
- Lambda Labs and Azure ML GPU training plugins; OpenAI-compatible chat fine-tuning with a custom base URL (Azure OpenAI and others); Fine-tune › Chat model and Evals pages
- Real-server proofs: a real IMAP server (Dovecot), the MCP SDK's OAuth client, nebula 1.10, the trainer on a CPU and each provider's API shape; four bugs fixed
- The learning loop: your Same or not? corrections become a frozen dataset version, an adapter is trained and judged on held-out answers against the model in use, and is used only when it is better (after your OK, or by itself if you say so); roll back in one click; a daily budget of runs; Learning page, learning-faces/voices/pictures workflows, learning_status MCP tool, a demo world

## Outputs and integrations

- Telegram bot, notifications, MCP server through the Cloudflare tunnel, transcript exports (text, subtitles, Markdown, JSON, PDF), IIIF
- Encrypted backups and restore; storage remotes; nodes over Noise with schedules; desktop app (Tauri)
- MCP tools added: search_results, search_faces, resource_info, video_frames, on_screen, search_pictures, search_meaning, similar_pictures, nearby_pictures, find_duplicates, mesh
- MCP sign-in with OAuth 2.1 so ChatGPT and other remote apps can connect; you allow each app in Settings › MCP
- Real Telegram buttons for approvals (bot linked)

## Vision and business

- North star: a platform for human-to-bot knowledge transfer (any modality in, curated datasets, models you own out, all local)
- Competitor scan: nobody does the full loop; watch Screenpipe
