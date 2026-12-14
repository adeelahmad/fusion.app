# Setup steps: from nothing to each feature, on a Mac and on Linux

<!-- written by rust/tools/setup_steps.py from docs/features/features.json; edit the script, not this file -->

How many atomic steps it takes to go from a computer with nothing of Fusion's on it to using each feature end to end. An **atomic step** is one click, one command, one typed value or one wait. Counting starts at the [v0.1.0 release](https://github.com/adeelahmad/fusion.app/releases/tag/v0.1.0): the DMG on a Mac (Apple silicon, macOS 13.4 or later), the tarball on Linux (x86-64).

- Shared setup is counted once, as **blocks**: the base install, then each block a feature needs, then its own steps.
- Each cell reads **total (base + extra)**. `?` means at least one step was worked out from the code and docs but not run on a real machine. `n/a` means the feature can't be had on that system.
- The fewest steps are counted: the demo when it shows the feature, the Terminal way past Gatekeeper on the Mac (without Terminal the Mac base is 12 steps), a remote AI key rather than installing Ollama.
- Not counted: making accounts and keys at other services (listed under prerequisites), and labelling or answering, which you repeat as often as you like (counted once).
- The base and the blocks were worked out from the code (the release workflow, the desktop shell, the server's routes, the Makefile) and the docs. A feature's own steps follow its journey in the feature list and its user page; button names are as the docs give them. Nothing here was timed on a clean machine yet.

## In short

- 154 built features a person uses (7 more rows are build, CI or research work with nothing to set up; 37 are planned and not in v0.1.0).
- **Base install:** 9 steps on a Mac, 7 on Linux.
- **Median from nothing to a feature:** 15 steps on a Mac, 14 on Linux. Fewest: 9 and 7. Most: 41 and 37.
- **The biggest jump is the sandbox on Linux:** the Linux tarball is built without it, so 11 features (Label Studio, OpenRefine, Run a command, the AI agent, Ask's shell, Whisper fine-tuning, compute plugins) need Fusion built from source: 15 steps instead of 7, and a long build.
- **The biggest jump on the Mac is the compute plugins:** the release has none built, so training on a rented GPU needs a source checkout, Xcode's tools, Homebrew and Rust (14 steps) before any key is typed.

## The base install

| # | Mac (DMG) | Linux (tarball) | Linux from source (for the sandbox) |
|---|---|---|---|
| 1 | Open the v0.1.0 release page | Open the v0.1.0 release page | Open a terminal |
| 2 | Click `Fusion-0.1.0-macOS-ARM64.dmg` | Click `fusion-Linux-X64.tar.gz` | `sudo apt-get install -y git curl build-essential cmake clang libclang-dev ffmpeg` |
| 3 | Wait for the download | Wait for the download | Type your password |
| 4 | Double-click the DMG | Open a terminal | Install nvm (`curl -fsSL https://raw.githubusercontent.com/nvm-sh/nvm/master/install.sh \| bash`): the web app needs Node 20-22 and Ubuntu's is 18 |
| 5 | Drag Fusion onto Applications | `cd ~/Downloads && tar xzf fusion-Linux-X64.tar.gz` | Open a new terminal |
| 6 | Open Terminal (Cmd+Space, Terminal) | `./fusion serve --open` | `nvm install 22` |
| 7 | Paste `xattr -dr com.apple.quarantine /Applications/Fusion.app`, press Return | Wait for the browser tab (the link's token signs it in) | `curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs \| sh -s -- -y` |
| 8 | Double-click Fusion in Applications |  | `. ~/.cargo/env` |
| 9 | Wait for the first start (the small starting window, then the app) |  | `git clone https://github.com/adeelahmad/fusion.app.git fusion && cd fusion` |
| 10 |  |  | `make FEATURES=sandbox` |
| 11 |  |  | Wait for the build (?) |
| 12 |  |  | `sudo usermod -aG kvm $USER` (where /dev/kvm is not already yours) (?) |
| 13 |  |  | Log out and back in (?) |
| 14 |  |  | `cd fusion && make run` |
| 15 |  |  | Open the link it prints |

Then the Welcome screen offers **Explore the demo** and **Add a folder**. Nothing else is installed by hand: ffmpeg and every model download, checked by hash, the first time a step needs them ([models](models.md)).

## Blocks

| Block | Mac | Linux | Steps | Prerequisites |
|---|---|---|---|---|
| Demo data | 2 | 2 | Click **Explore the demo** on the Welcome screen; Wait for it to load | none |
| A watched folder | 4 | 4 | Click **Add a folder** (Welcome screen or Library › Watched folders); Type the folder's path; Click **Add** (watching starts by itself; a Mac may ask once to allow Documents, Desktop or Downloads); Wait: ffmpeg, the Whisper model (large-v3, 3.1 GB) and each step's models download, then the first files run | files of your own; about 4 GB free for models |
| An AI model (Settings › AI) | 6 | 6 | Press Cmd+, (Ctrl+, on Linux); Open **AI**; Pick the provider; Paste the API key; Pick the model; Save | a provider account and key (or Ollama on this computer: about 5 more steps to install it and pull a model) |
| Face recognition on | 4 | 4 | Open **People**; Open **Faces**; Turn **Face recognition** on; Wait for the backfill | none |
| The sandbox (microVM) | 1 | 0 (+8 for the source base) | Wait, the first time, for the sandbox runtime and the tool's image to download (?) | Mac: Apple silicon. Linux: KVM, and Fusion built from source with FEATURES=sandbox |
| Compute plugins (`make plugins`) | 14 | 4 (+8 for the source base) | In Terminal: `xcode-select --install`; Click **Install**; Wait; Paste Homebrew's install line; Type your password; Wait; `curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs \| sh -s -- -y`; `. ~/.cargo/env`; `git clone https://github.com/adeelahmad/fusion.app.git fusion && cd fusion`; `make tools`; `make plugins`; Wait for the build (?); Quit Fusion (Cmd+Q); Open Fusion again<br>Linux: `make plugins`; Wait for the build; Stop Fusion (Ctrl+C); `make run` again | a source checkout and the Rust toolchain: the release has no plugins built |
| The Telegram bot | 12 | 12 | Open @BotFather in Telegram; Send `/newbot`; Type the bot's name; Type its username (ends in bot); Copy the token; Press Cmd+, (Ctrl+,); Find **Telegram**; Paste the token; Click **Save the token**; Click **Make a link**; Click **Open your bot and press Start**; Press **Start** in Telegram | a Telegram account |
| An email account (IMAP) | 7 | 7 | Press Cmd+, (Ctrl+,); Open **Email accounts**; Type the server; Type your address; Paste the app password; Click **Watch this inbox**; Wait for the first mail | an app password (Gmail, iCloud, Fastmail: about 5 steps at the provider). Microsoft 365 needs an OAuth2 token, which Fusion can't get for you yet |
| The MCP server, for an AI app on this computer | 7 | 7 | Press Cmd+, (Ctrl+,); Open **MCP and remote access**; Turn the MCP server on; Copy the token; In the AI app, open its MCP settings (?); Paste Fusion's address and token (?); Restart the AI app (?) | an MCP-capable AI app (Claude, Cursor, VS Code...) |
| Remote access (Cloudflare quick tunnel) and OAuth | 10 | 10 | Press Cmd+, (Ctrl+,); Open **MCP and remote access**; Turn the MCP server on; Click **Start** a quick tunnel; Copy the https address; In ChatGPT (or another app), add a connector (?); Paste the address (?); Click Create (?); Sign in when it asks (?); In Fusion, Settings › MCP: allow the app | an account at the remote AI app |
| The mesh, with one phone | 21 | 21 | Press Cmd+, (Ctrl+,); Open **Mesh**; Turn on **Take part in the mesh**; On the phone, open the app store; Search Mobile Nebula; Install it; Open it, add a site; Name it Fusion; Certificate › **Share public key**; Send the key to the computer; In Fusion, type the device's name; Paste the key; Click **Add device**; Phone: Certificate › QR Code; Scan the certificate code; Phone: CA › QR Code; Scan the CA code; Hosts: add 10.73.0.1 as the lighthouse; Type the address Fusion shows; Save; Turn the site on | a phone; for use away from home, a forwarded UDP port (4242) |
| A second machine as a node | 9 | 9 | On this computer: `ssh-copy-id you@other-machine`; Type that machine's password; Press Cmd+, (Ctrl+,); Open **Nodes**; Click **Add a node**; Type its address; Type the SSH user; Click **Set it up**; Wait (copy or build, trust, first sync) | SSH to the other machine; passwordless sudo there when Fusion must build on it (see the notes) |
| Label Studio | 8 | 8 | Open **Data › Datasets**; Open a dataset; Open **Finish and use**; Click **Open in Label Studio**; Pick a template; Start it; Wait (355 MB image, about 1.5 GB unpacked); Label, then bring the answers back | about 2 GB free |
| OpenRefine | 6 | 6 | Open **Data › Datasets**; Open a dataset; Open **Finish and use**; Click **Open in OpenRefine**; Wait (a Java image); Edit, then bring it back as a new draft | none |
| Screen capture | 6 | 6 | Press Cmd+,; Open **Screen capture**; Turn it on; Click Open System Settings when macOS asks (?); Turn Fusion on under Screen Recording (?); Quit and reopen Fusion (?)<br>Linux: Log out (?); Pick an Xorg session at the login screen (capture uses x11grab, not Wayland) (?); Log in (?); Press Ctrl+,; Open **Screen capture**; Turn it on | Linux: an X11 session |
| A storage remote (rclone) | 7 | 7 | Press Cmd+, (Ctrl+,); Open **Storage**; Click **Set up a new remote**; Pick its kind; Type its account or key (?); Type its secret (?); Save | an account at a storage service (S3, Drive, B2, SFTP...) |

## Every feature

### Platform and core

| Feature | Mac steps | Linux steps | Prerequisites | Notes |
|---|---|---|---|---|
| Renamed pytts to Fusion, first step | 9 (9+0) | 7 (7+0) | None. | Nothing to do: it is how Fusion is named. |
| Rename, second step | 10 (9+1) | 8 (7+1) | None. | Own steps: Press Cmd+, (Ctrl+,) to see Settings.  |
| One binary | 9 (9+0) | 7 (7+0) | None. | Nothing to do: ffmpeg and models download by themselves on first use. |
| Resources and catalogue extensions | 12 (9+3) | 10 (7+3) | Blocks: Demo data. | Own steps: Open a recording.  |
| Node roles | 13 (9+4) | 11 (7+4) | Blocks: Demo data. | Own steps: Open **Workflows**; Open a workflow (its nodes show their role).  |
| Exactly-once commits | 9 (9+0) | 7 (7+0) | None. | Nothing to do: always on. |
| Resource pages | 13 (9+4) | 11 (7+4) | Blocks: Demo data. | Own steps: Search; Click a result.  |
| Secrets in the OS store (Keychain, Credential Manager, Secret Service) | 15 (9+6) | 13 (7+6) | Blocks: An AI model (Settings › AI). a provider account and key (or Ollama on this computer: about 5 more steps to install it and pull a model). | Happens when any key is saved. Linux needs a Secret Service (GNOME Keyring or KWallet) running (?); on a server without one secrets go to a file only you can read. |
| Settings in the native place | 9 (9+0) | 7 (7+0) | None. | Nothing to do. |
| rclone config encrypted, its password in the OS secret store | 16 (9+7) ? | 14 (7+7) ? | Blocks: A storage remote (rclone). an account at a storage service (S3, Drive, B2, SFTP...). |  |
| Memory limit | 9 (9+0) | 7 (7+0) | None. | On by default; change it in Settings › Memory (3 steps). |
| Local storage limit | 22 (9+13) ? | 20 (7+13) ? | Blocks: A watched folder, A storage remote (rclone). files of your own; about 4 GB free for models; an account at a storage service (S3, Drive, B2, SFTP...). | Own steps: Set the storage limit; Save.  |
| Pins, streaming cache, datasets and fine-tuning files counted inside the storage limit | 21 (9+12) ? | 19 (7+12) ? | Blocks: A watched folder, A storage remote (rclone). files of your own; about 4 GB free for models; an account at a storage service (S3, Drive, B2, SFTP...). | Own steps: Open **Library › Storage**.  |
| Streaming through rclone's VFS cache | 19 (9+10) ? | 17 (7+10) ? | Blocks: A storage remote (rclone). an account at a storage service (S3, Drive, B2, SFTP...). | Own steps: Add a folder on the remote (remote:path); Click Add; Play a recording.  |
| Watched folders | 13 (9+4) | 11 (7+4) | Blocks: A watched folder. files of your own; about 4 GB free for models. | Nothing more to do. |
| Sandbox (microsandbox VMs) on by default in the Mac build | 11 (9+2) ? | 16 (15+1) ? | Blocks: The sandbox (microVM). Mac: Apple silicon. Linux: KVM, and Fusion built from source with FEATURES=sandbox. | Own steps: Open **Workflows › Sandboxes**. The DMG's `fusion` is not on PATH, so `fusion sandbox check` needs the full path (/Applications/Fusion.app/Contents/MacOS/fusion) or the separate Mac tarball. |
| Sandboxes page | 11 (9+2) ? | 16 (15+1) ? | Blocks: The sandbox (microVM). Mac: Apple silicon. Linux: KVM, and Fusion built from source with FEATURES=sandbox. | Own steps: Open **Workflows › Sandboxes**.  |
| Mesh part 1 | 30 (9+21) | 28 (7+21) | Blocks: The mesh, with one phone. a phone; for use away from home, a forwarded UDP port (4242). | Not yet verified on real devices (docs/user/mesh.md). |
| Remote access | 19 (9+10) ? | 17 (7+10) ? | Blocks: Remote access (Cloudflare quick tunnel) and OAuth. an account at the remote AI app. | Quick tunnel needs no Cloudflare account; your own domain needs a Cloudflare tunnel token (more steps). |
| Mesh part 2 | 30 (9+21) | 28 (7+21) | Blocks: The mesh, with one phone. a phone; for use away from home, a forwarded UDP port (4242). |  |
| Mesh part 3 (PR 132, 141) | 21 (9+12) | 19 (7+12) | Blocks: A second machine as a node. SSH to the other machine; passwordless sudo there when Fusion must build on it (see the notes). | Own steps: Press Cmd+, (Ctrl+,); Open **Mesh**; Turn on **Take part in the mesh**. Other Fusion machines join by themselves over the node link; no phone needed. |
| Namespaces (Work, Home and more) | 13 (9+4) | 11 (7+4) | None. | Own steps: Open the namespace switcher; Click **New**; Type a name; Click **Create**.  |
| Homes, the PARA way | 14 (9+5) | 12 (7+5) | Blocks: Demo data. | Own steps: Open **Library › Homes**; Open **Needs a home**; Pick a home for one.  |
| Kinds of things (the ontology) | 14 (9+5) | 12 (7+5) | Blocks: Demo data. | Own steps: Open **Library › Kinds**; Open **Needs a kind**; Pick a kind for one.  |
| AI guesses for homes and kinds (Ask AI to guess, and once a day by itself; nothing filed… | 21 (9+12) | 19 (7+12) | Blocks: Demo data, An AI model (Settings › AI). a provider account and key (or Ollama on this computer: about 5 more steps to install it and pull a model). | Own steps: Open **Library › Homes**; Click **Ask AI to guess**; Wait; Press **File** on a guess.  |
| A stopping server waits at most 10 s for open connections | 9 (9+0) | 7 (7+0) | None. | Nothing to do. |
| Stable Mac signing (the Keychain asks once, not every build) and the web app built with a… | 9 (9+0) | 7 (7+0) | None. | Only for builds made on the Mac (`make signing` once); the DMG is ad-hoc signed. |
| Top bar groups pages into menus so nothing overlaps | 9 (9+0) | 7 (7+0) | None. | Nothing to do. |
| Pages that showed errors for nothing fixed, after a sweep of every page | 9 (9+0) | 7 (7+0) | None. | Nothing to do. |
| Add a Linux GPU machine from the Mac | 20 (9+11) ? | 18 (7+11) ? | Blocks: A second machine as a node. SSH to the other machine; passwordless sudo there when Fusion must build on it (see the notes). | Own steps: Set **Device** to CUDA (NVIDIA); Wait for the build on the node (about 15 min) (?). v0.1.0 looks for builds at adeelahmad/Fusion (private) and `releases/latest`, which skips pre-releases, so a public v0.1.0 always builds on the node: that needs passwordless sudo there for apt/dnf. The prebuilt Linux release needs glibc 2.39 (Ubuntu 24.04+). |
| Datasets page redesign | 13 (9+4) | 11 (7+4) | Blocks: Demo data. | Own steps: Open **Data › Datasets**; Open a dataset.  |
| Topic passages show their real text and source (not the topic's name) | 13 (9+4) | 11 (7+4) | Blocks: Demo data. | Own steps: Open **Data › Topics**; Open a topic.  |
| Long actions run in the background | 9 (9+0) | 7 (7+0) | None. | Nothing to do: any long action shows in **Jobs**. |
| Built-in demo | 11 (9+2) | 9 (7+2) | Blocks: Demo data. |  |
| Mac DMG with the fusion program inside Fusion.app, built and attached to a GitHub release… | 9 (9+0) | n/a | None. | This is the Mac base install. |
| Models page (docs/models.md) | 9 (9+0) | 7 (7+0) | None. | A docs page; `fusion doctor` lists the same (needs the full path on a DMG install). |
| Work spread over nodes | 22 (9+13) | 20 (7+13) | Blocks: A watched folder, A second machine as a node. files of your own; about 4 GB free for models; SSH to the other machine; passwordless sudo there when Fusion must build on it (see the notes). |  |

### Workflows and canvas

| Feature | Mac steps | Linux steps | Prerequisites | Notes |
|---|---|---|---|---|
| Flow engine in the app | 13 (9+4) | 11 (7+4) | Blocks: A watched folder. files of your own; about 4 GB free for models. | Nothing more to do: every run uses it. |
| Transcription shown as the built-in default flow | 13 (9+4) | 11 (7+4) | Blocks: A watched folder. files of your own; about 4 GB free for models. |  |
| Canvas | 14 (9+5) | 12 (7+5) | Blocks: Demo data. | Own steps: Open **Workflows**; Open a workflow; Click **Dry run**.  |
| Model and web steps | 24 (9+15) | 22 (7+15) | Blocks: Demo data, An AI model (Settings › AI). a provider account and key (or Ollama on this computer: about 5 more steps to install it and pull a model). | Own steps: Open **Workflows**; Copy a workflow; Drag in a Prompt node; Connect it; Type the prompt; Save; Click **Run**.  |
| Rivet-style run visualizer | 14 (9+5) | 12 (7+5) | Blocks: Demo data. | Own steps: Open **Workflows**; Open a run; Click a file.  |
| Workflow engine status and limits on the System page | 10 (9+1) | 8 (7+1) | None. | Own steps: Open **Workflows › System**.  |
| Atomic audio nodes | 16 (9+7) | 14 (7+7) | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Open **Workflows**; Open `transcription-steps`; Click **Run**.  |
| Control flow | 17 (9+8) | 15 (7+8) | Blocks: Demo data. | Own steps: Open **Workflows**; Copy a workflow; Drag in an If node; Connect it; Save; Click **Run**.  |
| Run a program (exec.cli) | 19 (9+10) ? | 24 (15+9) ? | Blocks: Demo data, The sandbox (microVM). Mac: Apple silicon. Linux: KVM, and Fusion built from source with FEATURES=sandbox. | Own steps: Open **Workflows**; Copy a workflow; Drag in **Run a command**; Type the command; Connect it; Save; Click **Run**.  |
| More small nodes (PR 88) | 17 (9+8) | 15 (7+8) | Blocks: Demo data. | Own steps: Open **Workflows**; Copy a workflow; Drag in the node; Connect it; Save; Click **Run**.  |
| Body pose (ViTPose), where people look (MobileGaze), Segment Anything cut-outs (SlimSAM) | 16 (9+7) | 14 (7+7) | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Open **Workflows**; Open `bodies-and-gaze`; Click **Run**. Folder of pictures; models (vitpose, gaze, slimsam) download in the wait. |
| Sound search (CLAP) | 16 (9+7) | 14 (7+7) | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Open **Find › Search**; Pick **Moments**; Type a sound (applause). CLAP (160 MB) downloads on first use. |
| Loop nodes | 18 (9+9) | 16 (7+9) | Blocks: Demo data. | Own steps: Open **Workflows**; Copy a workflow; Drag in **For each**; Pick its body flow; Connect it; Save; Click **Run**.  |
| Workflows page | 12 (9+3) | 10 (7+3) | Blocks: Demo data. | Own steps: Open **Workflows**.  |
| Webhooks | 16 (9+7) | 14 (7+7) | Blocks: Demo data. | Own steps: Open **Workflows › Webhooks**; Click **New webhook**; Pick the workflow; Copy its URL; Call it (curl). From outside this computer: add the tunnel block. |
| Inngest-style flow control | 15 (9+6) | 13 (7+6) | Blocks: Demo data. | Own steps: Open **Workflows**; Open a workflow's settings; Set concurrency or a trigger; Save.  |
| Traces, step logs, Dashboard, Events and a run timeline | 13 (9+4) | 11 (7+4) | Blocks: Demo data. | Own steps: Open **Workflows**; Open a run.  |
| Shadow runs, A/B variants, scores and the Compare tab | 16 (9+7) | 14 (7+7) | Blocks: Demo data. | Own steps: Open **Workflows**; Open a workflow; Add a variant; Save; Open **Compare**.  |
| Heard events at GET /api/events/heard | 10 (9+1) | 8 (7+1) | None. | Own steps: `curl` the route with the token. For agents. |
| Human approval node (flow.approve) | 19 (9+10) | 17 (7+10) | Blocks: Demo data. | Own steps: Open **Workflows**; Copy a workflow; Drag in **Approve**; Connect it; Save; Click **Run**; Open **Workflows › Approvals**; Click **Approve**. Telegram buttons: add the Telegram block. |
| AI agent node (agent.run) | 25 (9+16) ? | 30 (15+15) ? | Blocks: Demo data, An AI model (Settings › AI), The sandbox (microVM). a provider account and key (or Ollama on this computer: about 5 more steps to install it and pull a model); Mac: Apple silicon. Linux: KVM, and Fusion built from source with FEATURES=sandbox. | Own steps: Open **Workflows**; Copy a workflow; Drag in **AI agent**; Type its objective; Pick its tools; Save; Click **Run**.  |
| Model as judge (llm.judge) and the 'Entities, judged, doubtful ones to an agent' flow | 20 (9+11) | 18 (7+11) | Blocks: Demo data, An AI model (Settings › AI). a provider account and key (or Ollama on this computer: about 5 more steps to install it and pull a model). | Own steps: Open **Workflows**; Open 'Entities, judged'; Click **Run**.  |
| AI spend ledger and budgets | 21 (9+12) | 19 (7+12) | Blocks: Demo data, An AI model (Settings › AI). a provider account and key (or Ollama on this computer: about 5 more steps to install it and pull a model). | Own steps: Press Cmd+, (Ctrl+,); Open **AI budgets**; Set a monthly budget; Save.  |
| Costs as one layer | 14 (9+5) | 12 (7+5) | Blocks: Demo data. | Own steps: Press Cmd+, (Ctrl+,); Open **Costs**; Click **Yes** on what waits. Something must ask first: a training run or a rented machine (their own blocks). |

### Plugins and sandbox

| Feature | Mac steps | Linux steps | Prerequisites | Notes |
|---|---|---|---|---|
| WebAssembly plugins in the binary (wasmtime), opt-in programs, plugin secrets, fusion… | 10 (9+1) | 8 (7+1) | None. | Own steps: `fusion plugin list`. The DMG's `fusion` needs its full path. |
| Plugins call out through the host, hooks as flows, install from an index with approval,… | 13 (9+4) | 11 (7+4) | None. | Own steps: Press Cmd+, (Ctrl+,); Open **Plugins**; Pick one from the index; Approve it.  |
| Python node | 18 (9+9) | 16 (7+9) | Blocks: Demo data. | Own steps: Open **Workflows**; Copy a workflow; Drag in **Python**; Type the code; Approve the code; Save; Click **Run**. CPython for WASI downloads once, pinned. |
| microsandbox VMs for tools (Label Studio, OpenRefine, Run a program, chat shell, agent… | 11 (9+2) ? | 16 (15+1) ? | Blocks: The sandbox (microVM). Mac: Apple silicon. Linux: KVM, and Fusion built from source with FEATURES=sandbox. | Own steps: Open **Workflows › Sandboxes**.  |

### Chat (Ask)

| Feature | Mac steps | Linux steps | Prerequisites | Notes |
|---|---|---|---|---|
| Whole answers, continue where it stopped, auto-compaction, attachments, per-chat folders | 20 (9+11) | 18 (7+11) | Blocks: Demo data, An AI model (Settings › AI). a provider account and key (or Ollama on this computer: about 5 more steps to install it and pull a model). | Own steps: Open **Find › Ask**; Type a question; Press Return.  |
| Ask with Quick or Deep research (steps and minutes you set), Build a collection, and Also… | 22 (9+13) | 20 (7+13) | Blocks: Demo data, An AI model (Settings › AI). a provider account and key (or Ollama on this computer: about 5 more steps to install it and pull a model). | Own steps: Open **Find › Ask**; Pick **Deep research**; Type a question; Press Return; Wait.  |
| Several models in Ask | 21 (9+12) | 19 (7+12) | Blocks: Demo data, An AI model (Settings › AI). a provider account and key (or Ollama on this computer: about 5 more steps to install it and pull a model). | Own steps: Open **Find › Ask**; Open **Sources and models**; Add a second model; Save. A local second model needs Ollama (install + pull). |
| A shell per conversation in a microVM, Fusion's tools as commands | 21 (9+12) ? | 26 (15+11) ? | Blocks: Demo data, An AI model (Settings › AI), The sandbox (microVM). a provider account and key (or Ollama on this computer: about 5 more steps to install it and pull a model); Mac: Apple silicon. Linux: KVM, and Fusion built from source with FEATURES=sandbox. | Own steps: Open **Find › Ask**; Turn the shell on for the chat (?); Ask for something that needs it.  |
| Ask searches documents, emails and on-screen text by meaning too, citing pages | 22 (9+13) | 20 (7+13) | Blocks: A watched folder, An AI model (Settings › AI). files of your own; about 4 GB free for models; a provider account and key (or Ollama on this computer: about 5 more steps to install it and pull a model). | Own steps: Open **Find › Ask**; Type a question; Press Return. A folder with documents. |

### Audio (the original app, kept)

| Feature | Mac steps | Linux steps | Prerequisites | Notes |
|---|---|---|---|---|
| Transcription with whisper.cpp | 13 (9+4) | 11 (7+4) | Blocks: A watched folder. files of your own; about 4 GB free for models. | The default model is 3.1 GB; `turbo` (1.6 GB) is faster. |
| Same-named speakers become one person, plus Merge and Unmerge people | 14 (9+5) | 12 (7+5) | Blocks: Demo data. | Own steps: Open **People**; Pick two; Click **Merge**.  |
| No more '0 transcribed' notifications | 9 (9+0) | 7 (7+0) | None. | Nothing to do. |
| Sound repair before transcribing | 16 (9+7) | 14 (7+7) | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Open the folder's settings (Edit); Pick the repair steps; Save.  |
| Speakers | 15 (9+6) | 13 (7+6) | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Open a recording; Name a speaker.  |
| Music or talk, reuse parts heard before, garbled-line repair, translation, sentiment and… | 13 (9+4) | 11 (7+4) | Blocks: A watched folder. files of your own; about 4 GB free for models. | Translation and garbled-line repair with AI need the AI block. |
| Restore the sound of a whole file (audio.restore_file) to a 48 kHz FLAC | 16 (9+7) | 14 (7+7) | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Open a recording; Open **⋯**; Click **Restore the sound**.  |
| Waveform player with people at their timecodes (their face, else a letter), under the… | 13 (9+4) | 11 (7+4) | Blocks: Demo data. | Own steps: Open a recording; Press Play.  |
| Emotion analysis | 16 (9+7) | 14 (7+7) | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Open a recording; Open **Mood**; Click to run SenseVoice. SenseVoice (240 MB) downloads on first use. |
| Sentiment analysis | 13 (9+4) | 11 (7+4) | Blocks: Demo data. | Own steps: Open a recording; Open **Mood**.  |

### Screen, meetings and video

| Feature | Mac steps | Linux steps | Prerequisites | Notes |
|---|---|---|---|---|
| Screen and meeting capture (source.screen) | 16 (9+7) ? | 14 (7+7) ? | Blocks: Screen capture. Linux: an X11 session. | Own steps: Wait for the first piece.  |
| Every video node runs by itself on keyframes (video-frames v5) | 14 (9+5) | 12 (7+5) | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Open a video. A folder with videos. |
| OCR on keyframes and pictures (image.ocr), searchable at its time, MCP on_screen | 14 (9+5) | 12 (7+5) | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Search for words seen on screen.  |
| Picture search finds moments in videos (CLIP on keyframes) | 16 (9+7) | 14 (7+7) | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Open **Find › Search**; Pick **Pictures**; Type what you see.  |
| Faces in videos found and recognised by themselves (flow video-faces, while recognition… | 18 (9+9) | 16 (7+9) | Blocks: A watched folder, Face recognition on. files of your own; about 4 GB free for models. | Own steps: Name a face.  |
| Lookalikes, nearby and Find duplicates (Duplicates page, System card, MCP) | 15 (9+6) | 13 (7+6) | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Open **Library › Duplicates**; Click **Find duplicates**.  |
| Duplicates only when truly the same | 14 (9+5) | 12 (7+5) | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Open **Library › Duplicates**.  |
| Existing videos in watched folders get the same treatment as screen recordings | 13 (9+4) | 11 (7+4) | Blocks: A watched folder. files of your own; about 4 GB free for models. |  |
| Actions on screen inferred by a vision model from keyframe pairs (clicks, typing, keys,… | 23 (9+14) ? | 21 (7+14) ? | Blocks: Screen capture, An AI model (Settings › AI). Linux: an X11 session; a provider account and key (or Ollama on this computer: about 5 more steps to install it and pull a model). | Own steps: Open a screen recording; Open **Steps on screen**. Needs a vision-capable model in Settings › AI. |
| Task label by the person, review and correction of each step ('Steps on screen'), action… | 25 (9+16) ? | 23 (7+16) ? | Blocks: Screen capture, An AI model (Settings › AI). Linux: an X11 session; a provider account and key (or Ollama on this computer: about 5 more steps to install it and pull a model). | Own steps: Open **Steps on screen**; Type the task; Fix a step; Save.  |
| Video playback on its page, watching copy, poster, WebVTT captions | 15 (9+6) | 13 (7+6) | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Open a video; Press Play.  |
| Small video nodes from the owner's scripts | 18 (9+9) | 16 (7+9) | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Open **Workflows**; Copy a video workflow; Drag in the node; Save; Click **Run**.  |
| Video workflows by frames and by shots | 15 (9+6) | 13 (7+6) | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Open **Find › Scene search**; Type words.  |
| Video training set (video-dataset) | 17 (9+8) | 15 (7+8) | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Open **Workflows**; Open `video-dataset`; Click **Run**; Wait.  |

### Pictures

| Feature | Mac steps | Linux steps | Prerequisites | Notes |
|---|---|---|---|---|
| Every new picture goes through the pictures flow by itself (facts, place, sidecars,… | 13 (9+4) | 11 (7+4) | Blocks: A watched folder. files of your own; about 4 GB free for models. | A folder of pictures. |
| Pictures with no model | 14 (9+5) | 12 (7+5) | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Open a picture.  |
| HEIC / HEIF (iPhone photos) through macOS ImageIO | 13 (9+4) | n/a | Blocks: A watched folder. files of your own; about 4 GB free for models. | macOS only (ImageIO). |
| Faces found on this computer (YuNet) | 14 (9+5) | 12 (7+5) | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Open a picture.  |
| Face recognition for people you name (SFace), off until turned on, local only | 18 (9+9) | 16 (7+9) | Blocks: A watched folder, Face recognition on. files of your own; about 4 GB free for models. | Own steps: Name a face.  |
| Faces page | 17 (9+8) | 15 (7+8) | Blocks: A watched folder, Face recognition on. files of your own; about 4 GB free for models. |  |
| Right face matches | 21 (9+12) | 19 (7+12) | Blocks: A watched folder, Face recognition on. files of your own; about 4 GB free for models. | Own steps: Open a person; Open **Faces**; Select the wrong ones; Click **Not them**.  |
| Find pictures by what they show | 16 (9+7) | 14 (7+7) | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Open **Find › Search**; Pick **Pictures**; Type words.  |
| Objects (YOLOX), find in picture by words (OWLv2), captions | 15 (9+6) | 13 (7+6) | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Open a picture; Type what to find.  |
| Built-in captioners | 14 (9+5) | 12 (7+5) | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Open a picture. Florence-2 (about 280 MB) downloads on first use. |
| XMP / IPTC metadata and sidecars, Google Takeout JSON (meta.sidecar) | 13 (9+4) | 11 (7+4) | Blocks: A watched folder. files of your own; about 4 GB free for models. | Sidecars beside the pictures. |
| image.moderate | 13 (9+4) | 11 (7+4) | Blocks: A watched folder. files of your own; about 4 GB free for models. |  |
| Restore faces (GFPGAN; CodeFormer opt-in, non-commercial) and upscale (Real-ESRGAN x2/x4,… | 16 (9+7) | 14 (7+7) | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Open a picture; Open **⋯**; Click **Restore faces** or **Upscale**.  |
| People in this picture | 20 (9+11) | 18 (7+11) | Blocks: A watched folder, Face recognition on. files of your own; about 4 GB free for models. | Own steps: Open a picture; Click a face; Type the name.  |
| A person's page suggests 'Looks like them' faces and 'Sounds like them' voices, with… | 14 (9+5) | 12 (7+5) | Blocks: Demo data. | Own steps: Open **People**; Open a person; Click **It's them**.  |
| Text read off photos searchable by meaning | 15 (9+6) | 13 (7+6) | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Search for words in a photo; Click **Show where**.  |

### Documents, email and web

| Feature | Mac steps | Linux steps | Prerequisites | Notes |
|---|---|---|---|---|
| Document nodes | 14 (9+5) | 12 (7+5) | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Open a document. A folder with documents. |
| Search by meaning over documents, emails and OCR text (text.embed in the document, email… | 15 (9+6) | 13 (7+6) | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Search; Pick **By meaning**. MiniLM downloads on first use. |
| Watched email accounts over IMAP | 16 (9+7) | 14 (7+7) | Blocks: An email account (IMAP). an app password (Gmail, iCloud, Fastmail: about 5 steps at the provider). Microsoft 365 needs an OAuth2 token, which Fusion can't get for you yet. |  |
| Kinds of file and flows per watched folder (and per mailbox) | 16 (9+7) | 14 (7+7) | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Edit the folder; Pick kinds and flows; Save.  |

### Search, tags and graph

| Feature | Mac steps | Linux steps | Prerequisites | Notes |
|---|---|---|---|---|
| Search | 13 (9+4) | 11 (7+4) | Blocks: Demo data. | Own steps: Type in the search box; Press Return.  |
| Knowledge graph | 12 (9+3) | 10 (7+3) | Blocks: Demo data. | Own steps: Open **Find › Graph**.  |
| Graph views | 13 (9+4) | 11 (7+4) | Blocks: Demo data. | Own steps: Open **Find › Graph**; Pick a view.  |
| Refine the graph with AI | 21 (9+12) | 19 (7+12) | Blocks: Demo data, An AI model (Settings › AI). a provider account and key (or Ollama on this computer: about 5 more steps to install it and pull a model). | Own steps: Open **Find › Graph**; Select on the map; Click **Reprocess**; Click **Refine with AI**.  |
| A recording's page | 12 (9+3) | 10 (7+3) | Blocks: Demo data. | Own steps: Open a recording.  |
| Notes pages (BlockSuite), fields on everything, links with fields, highlights and… | 14 (9+5) | 12 (7+5) | Blocks: Demo data. | Own steps: Open a recording; Open **Notes**; Type.  |
| Topic and person pages in three panes, like your knowledge-graph explorer | 13 (9+4) | 11 (7+4) | Blocks: Demo data. | Own steps: Open **People**; Open a person.  |
| Junk people and places cleaned up | 22 (9+13) | 20 (7+13) | Blocks: Demo data, An AI model (Settings › AI). a provider account and key (or Ollama on this computer: about 5 more steps to install it and pull a model). | Own steps: Open **People**; Open **⋯**; Click **Clean up names**; Wait; Review the decisions. The DBpedia stage is off for new installs (needs your own DBpedia). |
| DBpedia through one of your nodes | 20 (9+11) ? | 18 (7+11) ? | Blocks: A second machine as a node. SSH to the other machine; passwordless sudo there when Fusion must build on it (see the notes). | Own steps: Run DBpedia Spotlight on that node (?); Settings › Graph: pick the node. Running DBpedia Spotlight on the node is its own setup (a Java service and a language model). |
| Faces and Datasets tabs on each recording's page | 13 (9+4) | 11 (7+4) | Blocks: Demo data. | Own steps: Open a recording; Open **Faces** or **Datasets**.  |
| Tags and metadata as nodes | 12 (9+3) | 10 (7+3) | Blocks: Demo data. | Own steps: Open **Find › Tags**.  |
| search.tags, search.graph, search.content | 16 (9+7) | 14 (7+7) | Blocks: Demo data. | Own steps: Open **Workflows**; Copy a workflow; Drag in a search node; Save; Click **Run**.  |
| Knowledge editor | 14 (9+5) | 12 (7+5) | Blocks: Demo data. | Own steps: Open a recording; Open **Notes**; Type /.  |
| Visual whiteboards | 13 (9+4) | 11 (7+4) | Blocks: Demo data. | Own steps: Open a notes page; Switch to the whiteboard.  |
| Connected notes | 13 (9+4) | 11 (7+4) | Blocks: Demo data. | Own steps: Open a notes page; Type @ and a name.  |

### Datasets and evals

| Feature | Mac steps | Linux steps | Prerequisites | Notes |
|---|---|---|---|---|
| Datasets v1 | 26 (9+17) | 24 (7+17) | Blocks: A watched folder, An AI model (Settings › AI). files of your own; about 4 GB free for models; a provider account and key (or Ollama on this computer: about 5 more steps to install it and pull a model). | Own steps: Open **Data › Datasets**; Open 'Work and tech Q&A'; Click **Run**; Wait; Keep or drop rows; Click **Freeze**; Click **Export JSONL**.  |
| Screen-text datasets for vision models (data.frames) | 18 (9+9) ? | 16 (7+9) ? | Blocks: Screen capture. Linux: an X11 session. | Own steps: Open **Data › Datasets**; Make one from screen frames; Click **Run**.  |
| Action datasets for computer-use models (data.actions) | 24 (9+15) ? | 22 (7+15) ? | Blocks: Screen capture, An AI model (Settings › AI). Linux: an X11 session; a provider account and key (or Ollama on this computer: about 5 more steps to install it and pull a model). | Own steps: Open **Data › Datasets**; Make one from steps on screen; Click **Run**.  |
| Speech dataset | 17 (9+8) | 15 (7+8) | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Search; Tick lines; Click **Add to speech dataset**; Check their words.  |
| Eval sets and base-vs-tuned compare (eval.set, eval.compare, flow dataset-eval) | 23 (9+14) | 21 (7+14) | Blocks: A watched folder, An AI model (Settings › AI). files of your own; about 4 GB free for models; a provider account and key (or Ollama on this computer: about 5 more steps to install it and pull a model). | Own steps: Open **Fine-tune › Evals**; Pick the eval set; Pick base and tuned; Click **Compare**. Needs a tuned model first (a fine-tuning row). |
| Benchmarks | 21 (9+12) | 19 (7+12) | Blocks: Demo data, An AI model (Settings › AI). a provider account and key (or Ollama on this computer: about 5 more steps to install it and pull a model). | Own steps: Open **Data › Benchmarks**; Click **New**; Click **Run**; Review a failure.  |
| Better answer? page (hot or not for answers) | 21 (9+12) | 19 (7+12) | Blocks: Demo data, An AI model (Settings › AI). a provider account and key (or Ollama on this computer: about 5 more steps to install it and pull a model). | Own steps: Open **Data › Better answer?**; Pick a topic; Click **Generate**; Pick best and worst. Several models: add a second one in Ask's Sources and models. |
| Refine a dataset in OpenRefine (in a VM) or with Python, back as a new draft, re-masked | 18 (9+9) ? | 23 (15+8) ? | Blocks: Demo data, The sandbox (microVM), OpenRefine. Mac: Apple silicon. Linux: KVM, and Fusion built from source with FEATURES=sandbox. |  |
| Make data from documents | 23 (9+14) | 21 (7+14) | Blocks: A watched folder, An AI model (Settings › AI). files of your own; about 4 GB free for models; a provider account and key (or Ollama on this computer: about 5 more steps to install it and pull a model). | Own steps: Open **Data › Make data**; Pick documents; Pick what to make; Click **Make**.  |
| Picture questions and answers (pictures, or a PDF's pages as pictures) and distilling a… | 22 (9+13) | 20 (7+13) | Blocks: A watched folder, An AI model (Settings › AI). files of your own; about 4 GB free for models; a provider account and key (or Ollama on this computer: about 5 more steps to install it and pull a model). | Own steps: Open **Data › Make data**; Pick pictures; Click **Make**. Needs a vision-capable model. |
| Eval questions (true/false, single choice, multiple choice, short answer, open) from… | 22 (9+13) | 20 (7+13) | Blocks: A watched folder, An AI model (Settings › AI). files of your own; about 4 GB free for models; a provider account and key (or Ollama on this computer: about 5 more steps to install it and pull a model). | Own steps: Open **Data › Make data**; Pick **Eval questions**; Click **Make**.  |
| Genre and audience pairs per document, and every dataset prompt editable for the home… | 22 (9+13) | 20 (7+13) | Blocks: A watched folder, An AI model (Settings › AI). files of your own; about 4 GB free for models; a provider account and key (or Ollama on this computer: about 5 more steps to install it and pull a model). | Own steps: Open **Data › Make data › Prompts**; Edit a prompt; Save.  |
| Topics word cloud and grid per namespace, a page per topic, and datasets generated from… | 20 (9+11) | 18 (7+11) | Blocks: Demo data, An AI model (Settings › AI). a provider account and key (or Ollama on this computer: about 5 more steps to install it and pull a model). | Own steps: Open **Data › Topics**; Pick topics; Click **Generate**.  |

### Fine-tuning and training

| Feature | Mac steps | Linux steps | Prerequisites | Notes |
|---|---|---|---|---|
| Fine-tune the embedding model | 16 (9+7) | 14 (7+7) | Blocks: Demo data. | Own steps: Open **Fine-tune**; Answer pairs (repeat); Click **Train**; Wait; Click **Use it**. Trained inside Fusion: no sandbox, no GPU. |
| Same or not? page | 15 (9+6) | 13 (7+6) | Blocks: Demo data. | Own steps: Open **People › Same or not?**; Answer pairs (repeat); Click **Train**; Click **Use it**. The demo already has 100 answers. |
| Label Studio labelling (in a VM or your own), Fine-tune page, publish adapters to Hugging… | 20 (9+11) ? | 25 (15+10) ? | Blocks: Demo data, The sandbox (microVM), Label Studio. Mac: Apple silicon. Linux: KVM, and Fusion built from source with FEATURES=sandbox; about 2 GB free. | Publishing to Hugging Face also needs a token (Settings, 3 steps). |
| Whisper LoRA on your corrected and picked lines, WER before / after, switch and back | 19 (9+10) ? | 24 (15+9) ? | Blocks: A watched folder, The sandbox (microVM). files of your own; about 4 GB free for models; Mac: Apple silicon. Linux: KVM, and Fusion built from source with FEATURES=sandbox. | Own steps: Tick lines in Search (speech dataset); Open **Fine-tune › Speech**; Click **Train**; Wait (?); Click **Switch**. Trains in a VM on the CPU here: slow. Or choose a rented GPU (plugins). |
| Train on a rented GPU | 37 (9+28) ? | 33 (15+18) ? | Blocks: A watched folder, Compute plugins (`make plugins`). files of your own; about 4 GB free for models; a source checkout and the Rust toolchain: the release has no plugins built. | Own steps: Press Cmd+, (Ctrl+,); Open **Plugins › RunPod**; Paste the API key; Paste the S3 key; Paste the S3 secret; Save; Open **Fine-tune › Speech**; Click **Train on RunPod**; Confirm the price; Wait. The release has no plugins: they are built from source with `make plugins`. |
| Lambda Labs and Azure ML GPU training plugins | 41 (9+32) ? | 37 (15+22) ? | Blocks: A watched folder, An AI model (Settings › AI), Compute plugins (`make plugins`). files of your own; about 4 GB free for models; a provider account and key (or Ollama on this computer: about 5 more steps to install it and pull a model); a source checkout and the Rust toolchain: the release has no plugins built. | Own steps: Press Cmd+, (Ctrl+,); Open **Plugins › OpenAI-compatible**; Paste the base URL and key; Save; Open **Fine-tune › Chat model**; Pick a frozen dataset; Click **Start**; Wait. Lambda and Azure take more keys (see docs/user/remote-training.md). |
| The learning loop | 15 (9+6) | 13 (7+6) | Blocks: Demo data. | Own steps: Open **Data › Learning**; Click **Train**; Wait; Click **Switch**.  |

### Outputs and integrations

| Feature | Mac steps | Linux steps | Prerequisites | Notes |
|---|---|---|---|---|
| Telegram bot, notifications, MCP server through the Cloudflare tunnel, transcript exports… | 21 (9+12) | 19 (7+12) | Blocks: The Telegram bot. a Telegram account. | Exports need no setup: open a recording › Export (2 steps). |
| Encrypted backups and restore | 19 (9+10) ? | 17 (7+10) ? | Blocks: A storage remote (rclone). an account at a storage service (S3, Drive, B2, SFTP...). | Own steps: Open **Backups**; Type a passphrase; Click **Back up now**.  |
| MCP tools added | 17 (9+8) ? | 15 (7+8) ? | Blocks: The MCP server, for an AI app on this computer. an MCP-capable AI app (Claude, Cursor, VS Code...). | Own steps: Ask the AI app about your archive.  |
| MCP sign-in with OAuth 2.1 so ChatGPT and other remote apps can connect | 19 (9+10) ? | 17 (7+10) ? | Blocks: Remote access (Cloudflare quick tunnel) and OAuth. an account at the remote AI app. |  |
| Real Telegram buttons for approvals (bot linked) | 25 (9+16) | 23 (7+16) | Blocks: The Telegram bot, Demo data. a Telegram account. | Own steps: Make and run a workflow with **Approve** (6 steps); Press **Approve** in Telegram.  |

## Highest friction

| Feature | Mac | Linux | Why |
|---|---|---|---|
| Lambda Labs and Azure ML GPU training plugins | 41 (9+32) ? | 37 (15+22) ? | A watched folder, An AI model (Settings › AI), Compute plugins (`make plugins`) |
| Train on a rented GPU | 37 (9+28) ? | 33 (15+18) ? | A watched folder, Compute plugins (`make plugins`) |
| Mesh part 1 | 30 (9+21) | 28 (7+21) | The mesh, with one phone |
| Mesh part 2 | 30 (9+21) | 28 (7+21) | The mesh, with one phone |
| Datasets v1 | 26 (9+17) | 24 (7+17) | A watched folder, An AI model (Settings › AI) |
| AI agent node (agent.run) | 25 (9+16) ? | 30 (15+15) ? | Demo data, An AI model (Settings › AI), The sandbox (microVM) |
| Task label by the person, review and correction of each step ('Steps on screen'), action… | 25 (9+16) ? | 23 (7+16) ? | Screen capture, An AI model (Settings › AI) |
| Real Telegram buttons for approvals (bot linked) | 25 (9+16) | 23 (7+16) | The Telegram bot, Demo data |
| A shell per conversation in a microVM, Fusion's tools as commands | 21 (9+12) ? | 26 (15+11) ? | Demo data, An AI model (Settings › AI), The sandbox (microVM) |
| Label Studio labelling (in a VM or your own), Fine-tune page, publish adapters to Hugging… | 20 (9+11) ? | 25 (15+10) ? | Demo data, The sandbox (microVM), Label Studio |
| Run a program (exec.cli) | 19 (9+10) ? | 24 (15+9) ? | Demo data, The sandbox (microVM) |

## Steps that could go

- **Build the Linux tarball with the sandbox** (`--features sandbox` in desktop.yml's Linux job, as the Mac job does). That alone takes 8 steps and a 15-30 minute build off every sandbox feature on Linux; Fusion already downloads the microsandbox runtime on first use (`ensure_runtime`).
- **Ship the compute plugins built** (the .wasm files in the release, linked on first start) instead of `make plugins`: removes 14 steps on a Mac and 4 on Linux, and the need for a source checkout.
- **Notarise the DMG** (an Apple Developer ID): removes 2 steps (Terminal and the xattr line), or 5 for people who use System Settings, and the scariest moment of the install.
- **A Linux package or AppImage that opens the browser by itself**: `./fusion serve --open` and the unpack command become one double-click.
- **A starter local model**: AI features all need Settings › AI (6 steps plus a key). A small local model fetched on first use, as Whisper is, would make the AI block 0 steps for Ask, summaries and making data.
- **Put `fusion` on PATH from the desktop app** (a menu item, like VS Code's "Install 'code' command"): docs say `fusion sandbox check`, `fusion doctor`, `fusion plugin ...`, but a DMG install has no `fusion` command.
- **Find nodes' builds where the release is**: v0.1.0 asks adeelahmad/Fusion (private) for `releases/latest`, which skips pre-releases, so adding a Linux node always builds there and needs passwordless sudo. Point it at fusion.app and include pre-releases: removes the build wait and the sudo requirement.
- **Telegram in one step**: a Telegram login link that makes the pairing link at once after the token is saved (Make a link + Open + Start are 3 steps).
- **Mesh by QR only**: generating the phone's key in Fusion (already possible) and putting the lighthouse in the QR code would cut the phone side from about 18 steps to about 6.
- **Screen capture on Wayland** (PipeWire portal): today Linux needs an Xorg session, 3 extra steps and a session most distributions no longer default to.

## Found while counting

- The Linux release tarball has no sandbox (desktop.yml builds it without `--features sandbox`), but docs (sandbox.md) only say `make FEATURES=sandbox` and don't say the release lacks it.
- README's Linux line said `./fusion ui` (the web app alone, by the guide); the release notes say `./fusion serve`, which starts the API and the web app and prints the signed-in link. The README now says `./fusion serve --open`.
- docs/install-macos.md and the README link to github.com/adeelahmad/Fusion/releases (private); the public copies are rewritten to fusion.app, but `rust/nodes/src/releases.rs` in v0.1.0 still names adeelahmad/Fusion.
- The Linux build needs glibc 2.39 (Ubuntu 24.04 or newer); older distributions must build from source.
- Ubuntu's own Node.js (18) is older than the web build allows (20-22), so a Linux source build needs nvm or NodeSource.
- The desktop app starts `fusion serve` without `--watch`, but adding a folder starts watching by itself (`POST /api/watch` with start defaulting to true), so no extra step is needed.

## Not counted

- 7 rows with nothing for a user to set up: Branding kit; Releases; Security updates; CI; Real-server proofs; North star; Competitor scan.
- 37 planned or idea rows: not in v0.1.0 ([the feature list](FEATURES.md)).

