#!/usr/bin/env python3
"""Write docs/setup-steps.md: the fewest atomic steps from nothing to using each feature, on a Mac and on Linux.

An atomic step is one click, one command, one typed value or one wait. Counting starts at the v0.1.0 release
(github.com/adeelahmad/fusion.app/releases/tag/v0.1.0) on a computer with nothing of Fusion's on it. Shared setup
is a block, counted once: the base install, then each block a feature needs (demo, a watched folder, an AI key, the
sandbox, ...), then the feature's own steps. A step marked (?) was worked out from the code and docs but not run.

    python3 -I rust/tools/setup_steps.py          # rewrite docs/setup-steps.md
    python3 -I rust/tools/setup_steps.py --check  # fail if it is stale, or a built feature has no entry

Every built row (status d or m) of docs/features/features.json needs exactly one entry in FEATURES below; a new
feature without one fails --check.
"""

import json
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
DATA = ROOT / "docs" / "features" / "features.json"
OUT = ROOT / "docs" / "setup-steps.md"
Q = " (?)"  # worked out from the code and docs, not run
PRIVATE = "adeelahmad/" "Fusion"  # the private repository (split so the public copy's rename leaves it alone)

# ---- the base: from nothing to Fusion's first screen ----

# site/install.sh (docs/install.md): finds the newest release, checks its SHA-256, installs without sudo, opens Fusion.
INSTALL_LINE = "`curl -fsSL https://fusion.app.adeelahmad.net/install.sh | sh`"
BASE_MAC = [
    "Open fusion.app.adeelahmad.net and copy the install line",
    "Open Terminal (Cmd+Space, Terminal)",
    f"Paste {INSTALL_LINE}, press Return",
    "Wait while it downloads, checks and opens Fusion (the small starting window, then the app)" + Q,
]
# by hand from the DMG, without Terminal: release page, click the DMG, wait, open it, drag, double-click, Done,
# System Settings, Privacy & Security, Open Anyway twice, password (the DMG is quarantined; curl's download isn't)
BASE_MAC_NO_TERMINAL = 12

BASE_LINUX = [
    "Open fusion.app.adeelahmad.net and copy the install line",
    "Open a terminal",
    f"Paste {INSTALL_LINE} (or `wget -qO- … | sh`), press Return",
    "Wait while it downloads, checks and opens the browser tab (the link's token signs it in)" + Q,
]

# The Linux tarball is built without the sandbox (.github/workflows/desktop.yml: `cargo build --release` with no
# --features), so anything that runs in a microVM needs Fusion built from source on Linux, replacing BASE_LINUX.
SRC_LINUX = [
    "Open a terminal",
    "`sudo apt-get install -y git curl build-essential cmake clang libclang-dev ffmpeg`",
    "Type your password",
    "Install nvm (`curl -fsSL https://raw.githubusercontent.com/nvm-sh/nvm/master/install.sh | bash`): the web app needs Node 20-22 and Ubuntu's is 18",
    "Open a new terminal",
    "`nvm install 22`",
    "`curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y`",
    "`. ~/.cargo/env`",
    "`git clone https://github.com/adeelahmad/fusion.app.git fusion && cd fusion`",
    "`make FEATURES=sandbox`",
    "Wait for the build" + Q,
    "`sudo usermod -aG kvm $USER` (where /dev/kvm is not already yours)" + Q,
    "Log out and back in" + Q,
    "`cd fusion && make run`",
    "Open the link it prints",
]

# ---- blocks: shared setup a feature may need, counted once ----
# mac / linux: the steps (None: not possible there). src: needs Fusion built from source on Linux.

BLOCKS = {
    "demo": dict(
        name="Demo data",
        mac=["Click **Explore the demo** on the Welcome screen", "Wait for it to load"],
        prereq="",
    ),
    "folder": dict(
        name="A watched folder",
        mac=["Click **Add a folder** (Welcome screen or Library › Watched folders)", "Type the folder's path",
             "Click **Add** (watching starts by itself; a Mac may ask once to allow Documents, Desktop or Downloads)",
             "Wait: ffmpeg, the Whisper model (large-v3, 3.1 GB) and each step's models download, then the first files run"],
        prereq="files of your own; about 4 GB free for models",
    ),
    "ai": dict(
        name="An AI model (Settings › AI)",
        mac=["Press Cmd+, (Ctrl+, on Linux)", "Open **AI**", "Pick the provider", "Paste the API key",
             "Pick the model", "Save"],
        prereq="a provider account and key (or Ollama on this computer: about 5 more steps to install it and pull a model)",
    ),
    "faces": dict(
        name="Face recognition on",
        mac=["Open **People**", "Open **Faces**", "Turn **Face recognition** on", "Wait for the backfill"],
        prereq="",
    ),
    "sandbox": dict(
        name="The sandbox (microVM)",
        mac=["Wait, the first time, for the sandbox runtime and the tool's image to download" + Q],
        linux=[],
        src=True,
        prereq="Mac: Apple silicon. Linux: KVM, and Fusion built from source with FEATURES=sandbox",
    ),
    "plugins": dict(
        name="Compute plugins (`make plugins`)",
        mac=["In Terminal: `xcode-select --install`", "Click **Install**", "Wait", "Paste Homebrew's install line",
             "Type your password", "Wait", "`curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y`",
             "`. ~/.cargo/env`", "`git clone https://github.com/adeelahmad/fusion.app.git fusion && cd fusion`",
             "`make tools`", "`make plugins`", "Wait for the build" + Q, "Quit Fusion (Cmd+Q)", "Open Fusion again"],
        linux=["`make plugins`", "Wait for the build", "Stop Fusion (Ctrl+C)", "`make run` again"],
        src=True,
        prereq="a source checkout and the Rust toolchain: the release has no plugins built",
    ),
    "telegram": dict(
        name="The Telegram bot",
        mac=["Open @BotFather in Telegram", "Send `/newbot`", "Type the bot's name", "Type its username (ends in bot)",
             "Copy the token", "Press Cmd+, (Ctrl+,)", "Find **Telegram**", "Paste the token",
             "Click **Save the token**", "Click **Make a link**", "Click **Open your bot and press Start**",
             "Press **Start** in Telegram"],
        prereq="a Telegram account",
    ),
    "email": dict(
        name="An email account (IMAP)",
        mac=["Press Cmd+, (Ctrl+,)", "Open **Email accounts**", "Type the server", "Type your address",
             "Paste the app password", "Click **Watch this inbox**", "Wait for the first mail"],
        prereq="an app password (Gmail, iCloud, Fastmail: about 5 steps at the provider). Microsoft 365 needs an OAuth2 token, which Fusion can't get for you yet",
    ),
    "mcp": dict(
        name="The MCP server, for an AI app on this computer",
        mac=["Press Cmd+, (Ctrl+,)", "Open **MCP and remote access**", "Turn the MCP server on", "Copy the token",
             "In the AI app, open its MCP settings" + Q, "Paste Fusion's address and token" + Q,
             "Restart the AI app" + Q],
        prereq="an MCP-capable AI app (Claude, Cursor, VS Code...)",
    ),
    "tunnel": dict(
        name="Remote access (Cloudflare quick tunnel) and OAuth",
        mac=["Press Cmd+, (Ctrl+,)", "Open **MCP and remote access**", "Turn the MCP server on",
             "Click **Start** a quick tunnel", "Copy the https address", "In ChatGPT (or another app), add a connector" + Q,
             "Paste the address" + Q, "Click Create" + Q, "Sign in when it asks" + Q, "In Fusion, Settings › MCP: allow the app"],
        prereq="an account at the remote AI app",
    ),
    "mesh": dict(
        name="The mesh, with one phone",
        mac=["Press Cmd+, (Ctrl+,)", "Open **Mesh**", "Turn on **Take part in the mesh**",
             "On the phone, open the app store", "Search Mobile Nebula", "Install it", "Open it, add a site",
             "Name it Fusion", "Certificate › **Share public key**", "Send the key to the computer",
             "In Fusion, type the device's name", "Paste the key", "Click **Add device**",
             "Phone: Certificate › QR Code", "Scan the certificate code", "Phone: CA › QR Code", "Scan the CA code",
             "Hosts: add 10.73.0.1 as the lighthouse", "Type the address Fusion shows", "Save", "Turn the site on"],
        prereq="a phone; for use away from home, a forwarded UDP port (4242)",
    ),
    "node": dict(
        name="A second machine as a node",
        mac=["On this computer: `ssh-copy-id you@other-machine`", "Type that machine's password",
             "Press Cmd+, (Ctrl+,)", "Open **Nodes**", "Click **Add a node**", "Type its address",
             "Type the SSH user", "Click **Set it up**", "Wait (copy or build, trust, first sync)"],
        prereq="SSH to the other machine; passwordless sudo there when Fusion must build on it (see the notes)",
    ),
    "labelstudio": dict(
        name="Label Studio",
        mac=["Open **Data › Datasets**", "Open a dataset", "Open **Finish and use**", "Click **Open in Label Studio**",
             "Pick a template", "Start it", "Wait (355 MB image, about 1.5 GB unpacked)",
             "Label, then bring the answers back"],
        prereq="about 2 GB free",
    ),
    "openrefine": dict(
        name="OpenRefine",
        mac=["Open **Data › Datasets**", "Open a dataset", "Open **Finish and use**", "Click **Open in OpenRefine**",
             "Wait (a Java image)", "Edit, then bring it back as a new draft"],
        prereq="",
    ),
    "capture": dict(
        name="Screen capture",
        mac=["Press Cmd+,", "Open **Screen capture**", "Turn it on", "Click Open System Settings when macOS asks" + Q,
             "Turn Fusion on under Screen Recording" + Q, "Quit and reopen Fusion" + Q],
        linux=["Log out" + Q, "Pick an Xorg session at the login screen (capture uses x11grab, not Wayland)" + Q,
               "Log in" + Q, "Press Ctrl+,", "Open **Screen capture**", "Turn it on"],
        prereq="Linux: an X11 session",
    ),
    "remote": dict(
        name="A storage remote (rclone)",
        mac=["Press Cmd+, (Ctrl+,)", "Open **Storage**", "Click **Set up a new remote**", "Pick its kind",
             "Type its account or key" + Q, "Type its secret" + Q, "Save"],
        prereq="an account at a storage service (S3, Drive, B2, SFTP...)",
    ),
}
for b in BLOCKS.values():
    b.setdefault("linux", b["mac"])

# ---- every built feature: (text found in its feature line, blocks, own steps, notes) ----
# own steps: a list (both systems) or {"mac": [...], "linux": [...]}; None on one system = not available there.
# notes: shown in the table. "internal" marks a row with nothing for a user to do (build, CI, docs, research).

I = "internal"
F = [
    ("Renamed pytts to Fusion, first step", [], [], "Nothing to do: it is how Fusion is named."),
    ("Rename, second step", [], ["Press Cmd+, (Ctrl+,) to see Settings"], ""),
    ("One binary: no Python anywhere", [], [], "Nothing to do: ffmpeg and models download by themselves on first use."),
    ("Resources and catalogue extensions", ["demo"], ["Open a recording"], ""),
    ("Node roles: nine roles", ["demo"], ["Open **Workflows**", "Open a workflow (its nodes show their role)"], ""),
    ("Exactly-once commits", [], [], "Nothing to do: always on."),
    ("Resource pages: every file has a page", ["demo"], ["Search", "Click a result"], ""),
    ("Secrets in the OS store", ["ai"], [], "Happens when any key is saved. Linux needs a Secret Service (GNOME Keyring or KWallet) running" + Q + "; on a server without one secrets go to a file only you can read."),
    ("Settings in the native place", [], [], "Nothing to do."),
    ("rclone config encrypted", ["remote"], [], ""),
    ("Memory limit: one budget", [], [], "On by default; change it in Settings › Memory (3 steps)."),
    ("Local storage limit: least-recently-used", ["folder", "remote"], ["Set the storage limit", "Save"], ""),
    ("Pins, streaming cache, datasets and fine-tuning files counted", ["folder", "remote"], ["Open **Library › Storage**"], ""),
    ("Streaming through rclone's VFS cache", ["remote"], ["Add a folder on the remote (remote:path)", "Click Add", "Play a recording"], ""),
    ("Watched folders: half-written restored copies", ["folder"], [], "Nothing more to do."),
    ("Sandbox (microsandbox VMs) on by default in the Mac build", ["sandbox"], ["Open **Workflows › Sandboxes**"], "The DMG's `fusion` is not on PATH, so `fusion sandbox check` needs the full path (/Applications/Fusion.app/Contents/MacOS/fusion) or the separate Mac tarball."),
    ("Sandboxes page: VMs by who started them", ["sandbox"], ["Open **Workflows › Sandboxes**"], ""),
    ("Mesh part 1:", ["mesh"], [], "Not yet verified on real devices (docs/user/mesh.md)."),
    ("Remote access: a Cloudflare quick tunnel", ["tunnel"], [], "Quick tunnel needs no Cloudflare account; your own domain needs a Cloudflare tunnel token (more steps)."),
    ("Mesh part 2:", ["mesh"], [], ""),
    ("Mesh part 3 (PR 132, 141)", ["node"], ["Press Cmd+, (Ctrl+,)", "Open **Mesh**", "Turn on **Take part in the mesh**"], "Other Fusion machines join by themselves over the node link; no phone needed."),
    ("Namespaces (Work, Home and more)", [], ["Open the namespace switcher", "Click **New**", "Type a name", "Click **Create**"], ""),
    ("Homes, the PARA way", ["demo"], ["Open **Library › Homes**", "Open **Needs a home**", "Pick a home for one"], ""),
    ("Kinds of things (the ontology)", ["demo"], ["Open **Library › Kinds**", "Open **Needs a kind**", "Pick a kind for one"], ""),
    ("AI guesses for homes and kinds", ["demo", "ai"], ["Open **Library › Homes**", "Click **Ask AI to guess**", "Wait", "Press **File** on a guess"], ""),
    ("Branding kit:", [], [], I),
    ("Accessible app, website and docs", [], [], "Nothing to do. Text size: Appearance › Text size."),
    ("A stopping server waits at most 10 s", [], [], "Nothing to do."),
    ("Stable Mac signing", [], [], "Only for builds made on the Mac (`make signing` once); the DMG is ad-hoc signed."),
    ("Top bar groups pages into menus", [], [], "Nothing to do."),
    ("Pages that showed errors for nothing fixed", [], [], "Nothing to do."),
    ("Add a Linux GPU machine from the Mac", ["node"], ["Set **Device** to CUDA (NVIDIA)", "Wait for the build on the node (about 15 min)" + Q],
     f"v0.1.0 looks for builds at {PRIVATE} (private) and `releases/latest`, which skips pre-releases, so a public v0.1.0 always builds on the node: that needs passwordless sudo there for apt/dnf. The prebuilt Linux release needs glibc 2.39 (Ubuntu 24.04+)."),
    ("Releases: Conventional Commits checked", [], [], I),
    ("Datasets page redesign:", ["demo"], ["Open **Data › Datasets**", "Open a dataset"], ""),
    ("Topic passages show their real text", ["demo"], ["Open **Data › Topics**", "Open a topic"], ""),
    ("Long actions run in the background", [], [], "Nothing to do: any long action shows in **Jobs**."),
    ("Security updates:", [], [], I),
    ("CI: Windows links the C runtime statically", [], [], I),
    ("Built-in demo:", ["demo"], [], ""),
    ("Mac DMG with the fusion program inside", [], {"mac": [], "linux": None}, "This is the Mac base install."),
    ("One-line install and update for Mac and Linux", [], [], "This is the base install (docs/install.md)."),
    ("Models page (docs/models.md)", [], [], "A docs page; `fusion doctor` lists the same (needs the full path on a DMG install)."),
    ("Work spread over nodes", ["folder", "node"], [], ""),
    ("Flow engine in the app", ["folder"], [], "Nothing more to do: every run uses it."),
    ("Transcription shown as the built-in default flow", ["folder"], [], ""),
    ("Canvas: wrong connections refused", ["demo"], ["Open **Workflows**", "Open a workflow", "Click **Dry run**"], ""),
    ("Model and web steps: prompt", ["demo", "ai"], ["Open **Workflows**", "Copy a workflow", "Drag in a Prompt node", "Connect it", "Type the prompt", "Save", "Click **Run**"], ""),
    ("Rivet-style run visualizer", ["demo"], ["Open **Workflows**", "Open a run", "Click a file"], ""),
    ("Workflow engine status and limits", [], ["Open **Workflows › System**"], ""),
    ("Atomic audio nodes:", ["folder"], ["Open **Workflows**", "Open `transcription-steps`", "Click **Run**"], ""),
    ("Control flow: if / else", ["demo"], ["Open **Workflows**", "Copy a workflow", "Drag in an If node", "Connect it", "Save", "Click **Run**"], ""),
    ("Run a program (exec.cli)", ["demo", "sandbox"], ["Open **Workflows**", "Copy a workflow", "Drag in **Run a command**", "Type the command", "Connect it", "Save", "Click **Run**"], ""),
    ("More small nodes (PR 88)", ["demo"], ["Open **Workflows**", "Copy a workflow", "Drag in the node", "Connect it", "Save", "Click **Run**"], ""),
    ("Body pose (ViTPose)", ["folder"], ["Open **Workflows**", "Open `bodies-and-gaze`", "Click **Run**"], "Folder of pictures; models (vitpose, gaze, slimsam) download in the wait."),
    ("Sound search (CLAP)", ["folder"], ["Open **Find › Search**", "Pick **Moments**", "Type a sound (applause)"], "CLAP (160 MB) downloads on first use."),
    ("Loop nodes: For each and Repeat", ["demo"], ["Open **Workflows**", "Copy a workflow", "Drag in **For each**", "Pick its body flow", "Connect it", "Save", "Click **Run**"], ""),
    ("Workflows page: workflows, runs, webhooks tabs", ["demo"], ["Open **Workflows**"], ""),
    ("Webhooks: start or resume runs", ["demo"], ["Open **Workflows › Webhooks**", "Click **New webhook**", "Pick the workflow", "Copy its URL", "Call it (curl)"], "From outside this computer: add the tunnel block."),
    ("Inngest-style flow control", ["demo"], ["Open **Workflows**", "Open a workflow's settings", "Set concurrency or a trigger", "Save"], ""),
    ("Traces, step logs, Dashboard, Events", ["demo"], ["Open **Workflows**", "Open a run"], ""),
    ("Shadow runs, A/B variants", ["demo"], ["Open **Workflows**", "Open a workflow", "Add a variant", "Save", "Open **Compare**"], ""),
    ("Heard events at GET /api/events/heard", [], ["`curl` the route with the token"], "For agents."),
    ("Human approval node (flow.approve)", ["demo"], ["Open **Workflows**", "Copy a workflow", "Drag in **Approve**", "Connect it", "Save", "Click **Run**", "Open **Workflows › Approvals**", "Click **Approve**"], "Telegram buttons: add the Telegram block."),
    ("AI agent node (agent.run)", ["demo", "ai", "sandbox"], ["Open **Workflows**", "Copy a workflow", "Drag in **AI agent**", "Type its objective", "Pick its tools", "Save", "Click **Run**"], ""),
    ("Model as judge (llm.judge)", ["demo", "ai"], ["Open **Workflows**", "Open 'Entities, judged'", "Click **Run**"], ""),
    ("AI spend ledger and budgets", ["demo", "ai"], ["Press Cmd+, (Ctrl+,)", "Open **AI budgets**", "Set a monthly budget", "Save"], ""),
    ("Costs as one layer", ["demo"], ["Press Cmd+, (Ctrl+,)", "Open **Costs**", "Click **Yes** on what waits"], "Something must ask first: a training run or a rented machine (their own blocks)."),
    ("WebAssembly plugins in the binary", [], ["`fusion plugin list`"], "The DMG's `fusion` needs its full path."),
    ("Plugins call out through the host", [], ["Press Cmd+, (Ctrl+,)", "Open **Plugins**", "Pick one from the index", "Approve it"], ""),
    ("Python node: CPython 3.12 for WASI", ["demo"], ["Open **Workflows**", "Copy a workflow", "Drag in **Python**", "Type the code", "Approve the code", "Save", "Click **Run**"], "CPython for WASI downloads once, pinned."),
    ("microsandbox VMs for tools", ["sandbox"], ["Open **Workflows › Sandboxes**"], ""),
    ("Whole answers, continue where it stopped", ["demo", "ai"], ["Open **Find › Ask**", "Type a question", "Press Return"], ""),
    ("Ask with Quick or Deep research", ["demo", "ai"], ["Open **Find › Ask**", "Pick **Deep research**", "Type a question", "Press Return", "Wait"], ""),
    ("Several models in Ask", ["demo", "ai"], ["Open **Find › Ask**", "Open **Sources and models**", "Add a second model", "Save"], "A local second model needs Ollama (install + pull)."),
    ("A shell per conversation in a microVM", ["demo", "ai", "sandbox"], ["Open **Find › Ask**", "Turn the shell on for the chat" + Q, "Ask for something that needs it"], ""),
    ("Ask searches documents, emails and on-screen text", ["folder", "ai"], ["Open **Find › Ask**", "Type a question", "Press Return"], "A folder with documents."),
    ("Transcription with whisper.cpp", ["folder"], [], "The default model is 3.1 GB; `turbo` (1.6 GB) is faster."),
    ("Same-named speakers become one person", ["demo"], ["Open **People**", "Pick two", "Click **Merge**"], ""),
    ("No more '0 transcribed' notifications", [], [], "Nothing to do."),
    ("Sound repair before transcribing", ["folder"], ["Open the folder's settings (Edit)", "Pick the repair steps", "Save"], ""),
    ("Speakers: CAM++ voiceprints", ["folder"], ["Open a recording", "Name a speaker"], ""),
    ("Music or talk, reuse parts heard before", ["folder"], [], "Translation and garbled-line repair with AI need the AI block."),
    ("Restore the sound of a whole file", ["folder"], ["Open a recording", "Open **⋯**", "Click **Restore the sound**"], ""),
    ("Waveform player with people", ["demo"], ["Open a recording", "Press Play"], ""),
    ("Emotion analysis: SenseVoice", ["folder"], ["Open a recording", "Open **Mood**", "Click to run SenseVoice"], "SenseVoice (240 MB) downloads on first use."),
    ("Sentiment analysis:", ["demo"], ["Open a recording", "Open **Mood**"], ""),
    ("Screen and meeting capture (source.screen)", ["capture"], ["Wait for the first piece"], ""),
    ("Every video node runs by itself on keyframes", ["folder"], ["Open a video"], "A folder with videos."),
    ("OCR on keyframes and pictures", ["folder"], ["Search for words seen on screen"], ""),
    ("Picture search finds moments in videos", ["folder"], ["Open **Find › Search**", "Pick **Pictures**", "Type what you see"], ""),
    ("Faces in videos found and recognised", ["folder", "faces"], ["Name a face"], ""),
    ("Lookalikes, nearby and Find duplicates", ["folder"], ["Open **Library › Duplicates**", "Click **Find duplicates**"], ""),
    ("Duplicates only when truly the same", ["folder"], ["Open **Library › Duplicates**"], ""),
    ("Existing videos in watched folders", ["folder"], [], ""),
    ("Actions on screen inferred by a vision model", ["capture", "ai"], ["Open a screen recording", "Open **Steps on screen**"], "Needs a vision-capable model in Settings › AI."),
    ("Task label by the person", ["capture", "ai"], ["Open **Steps on screen**", "Type the task", "Fix a step", "Save"], ""),
    ("Video playback on its page", ["folder"], ["Open a video", "Press Play"], ""),
    ("Small video nodes from the owner's scripts", ["folder"], ["Open **Workflows**", "Copy a video workflow", "Drag in the node", "Save", "Click **Run**"], ""),
    ("Video workflows by frames and by shots", ["folder"], ["Open **Find › Scene search**", "Type words"], ""),
    ("Video training set (video-dataset)", ["folder"], ["Open **Workflows**", "Open `video-dataset`", "Click **Run**", "Wait"], ""),
    ("Every new picture goes through the pictures flow", ["folder"], [], "A folder of pictures."),
    ("Pictures with no model:", ["folder"], ["Open a picture"], ""),
    ("HEIC / HEIF (iPhone photos)", ["folder"], {"mac": [], "linux": None}, "macOS only (ImageIO)."),
    ("Faces found on this computer (YuNet)", ["folder"], ["Open a picture"], ""),
    ("Face recognition for people you name", ["folder", "faces"], ["Name a face"], ""),
    ("Faces page: name, not them, merge", ["folder", "faces"], [], ""),
    ("Right face matches: fix wrong matches", ["folder", "faces"], ["Open a person", "Open **Faces**", "Select the wrong ones", "Click **Not them**"], ""),
    ("Find pictures by what they show", ["folder"], ["Open **Find › Search**", "Pick **Pictures**", "Type words"], ""),
    ("Objects (YOLOX), find in picture by words", ["folder"], ["Open a picture", "Type what to find"], ""),
    ("Built-in captioners: BLIP and Florence-2", ["folder"], ["Open a picture"], "Florence-2 (about 280 MB) downloads on first use."),
    ("XMP / IPTC metadata and sidecars", ["folder"], [], "Sidecars beside the pictures."),
    ("image.moderate: flag sensitive pictures", ["folder"], [], ""),
    ("Restore faces (GFPGAN", ["folder"], ["Open a picture", "Open **⋯**", "Click **Restore faces** or **Upscale**"], ""),
    ("People in this picture: tag a person", ["folder", "faces"], ["Open a picture", "Click a face", "Type the name"], ""),
    ("A person's page suggests 'Looks like them'", ["demo"], ["Open **People**", "Open a person", "Click **It's them**"], ""),
    ("Text read off photos searchable by meaning", ["folder"], ["Search for words in a photo", "Click **Show where**"], ""),
    ("Document nodes: doc.meta", ["folder"], ["Open a document"], "A folder with documents."),
    ("Search by meaning over documents, emails and OCR text", ["folder"], ["Search", "Pick **By meaning**"], "MiniLM downloads on first use."),
    ("Watched email accounts over IMAP", ["email"], [], ""),
    ("Kinds of file and flows per watched folder", ["folder"], ["Edit the folder", "Pick kinds and flows", "Save"], ""),
    ("Search: words, meaning, file names", ["demo"], ["Type in the search box", "Press Return"], ""),
    ("Knowledge graph: WebGL map", ["demo"], ["Open **Find › Graph**"], ""),
    ("Graph views: the map in 2D or 3D", ["demo"], ["Open **Find › Graph**", "Pick a view"], ""),
    ("Refine the graph with AI", ["demo", "ai"], ["Open **Find › Graph**", "Select on the map", "Click **Reprocess**", "Click **Refine with AI**"], ""),
    ("A recording's page: chapters on the left", ["demo"], ["Open a recording"], ""),
    ("Notes pages (BlockSuite), fields on everything", ["demo"], ["Open a recording", "Open **Notes**", "Type"], ""),
    ("Topic and person pages in three panes", ["demo"], ["Open **People**", "Open a person"], ""),
    ("Junk people and places cleaned up", ["demo", "ai"], ["Open **People**", "Open **⋯**", "Click **Clean up names**", "Wait", "Review the decisions"], "The DBpedia stage is off for new installs (needs your own DBpedia)."),
    ("DBpedia through one of your nodes", ["node"], ["Run DBpedia Spotlight on that node" + Q, "Settings › Graph: pick the node"],
     "Running DBpedia Spotlight on the node is its own setup (a Java service and a language model)."),
    ("Faces and Datasets tabs on each recording's page", ["demo"], ["Open a recording", "Open **Faces** or **Datasets**"], ""),
    ("Tags and metadata as nodes", ["demo"], ["Open **Find › Tags**"], ""),
    ("search.tags, search.graph, search.content", ["demo"], ["Open **Workflows**", "Copy a workflow", "Drag in a search node", "Save", "Click **Run**"], ""),
    ("Knowledge editor: BlockSuite", ["demo"], ["Open a recording", "Open **Notes**", "Type /"], ""),
    ("Visual whiteboards:", ["demo"], ["Open a notes page", "Switch to the whiteboard"], ""),
    ("Connected notes: @ links people", ["demo"], ["Open a notes page", "Type @ and a name"], ""),
    ("Datasets v1: Work and tech Q&A", ["folder", "ai"], ["Open **Data › Datasets**", "Open 'Work and tech Q&A'", "Click **Run**", "Wait", "Keep or drop rows", "Click **Freeze**", "Click **Export JSONL**"], ""),
    ("Screen-text datasets for vision models", ["capture"], ["Open **Data › Datasets**", "Make one from screen frames", "Click **Run**"], ""),
    ("Action datasets for computer-use models", ["capture", "ai"], ["Open **Data › Datasets**", "Make one from steps on screen", "Click **Run**"], ""),
    ("Speech dataset: tick lines in Search", ["folder"], ["Search", "Tick lines", "Click **Add to speech dataset**", "Check their words"], ""),
    ("Eval sets and base-vs-tuned compare", ["folder", "ai"], ["Open **Fine-tune › Evals**", "Pick the eval set", "Pick base and tuned", "Click **Compare**"], "Needs a tuned model first (a fine-tuning row)."),
    ("Benchmarks: trusted evaluation data", ["demo", "ai"], ["Open **Data › Benchmarks**", "Click **New**", "Click **Run**", "Review a failure"], ""),
    ("Better answer? page (hot or not", ["demo", "ai"], ["Open **Data › Better answer?**", "Pick a topic", "Click **Generate**", "Pick best and worst"], "Several models: add a second one in Ask's Sources and models."),
    ("Refine a dataset in OpenRefine", ["demo", "sandbox", "openrefine"], [], ""),
    ("Make data from documents:", ["folder", "ai"], ["Open **Data › Make data**", "Pick documents", "Pick what to make", "Click **Make**"], ""),
    ("Picture questions and answers", ["folder", "ai"], ["Open **Data › Make data**", "Pick pictures", "Click **Make**"], "Needs a vision-capable model."),
    ("Eval questions (true/false", ["folder", "ai"], ["Open **Data › Make data**", "Pick **Eval questions**", "Click **Make**"], ""),
    ("Genre and audience pairs per document", ["folder", "ai"], ["Open **Data › Make data › Prompts**", "Edit a prompt", "Save"], ""),
    ("Topics word cloud and grid per namespace", ["demo", "ai"], ["Open **Data › Topics**", "Pick topics", "Click **Generate**"], ""),
    ("Fine-tune the embedding model", ["demo"], ["Open **Fine-tune**", "Answer pairs (repeat)", "Click **Train**", "Wait", "Click **Use it**"], "Trained inside Fusion: no sandbox, no GPU."),
    ("Same or not? page: judge face, voice", ["demo"], ["Open **People › Same or not?**", "Answer pairs (repeat)", "Click **Train**", "Click **Use it**"], "The demo already has 100 answers."),
    ("Label Studio labelling (in a VM or your own)", ["demo", "sandbox", "labelstudio"], [], "Publishing to Hugging Face also needs a token (Settings, 3 steps)."),
    ("Whisper LoRA on your corrected and picked lines", ["folder", "sandbox"], ["Tick lines in Search (speech dataset)", "Open **Fine-tune › Speech**", "Click **Train**", "Wait" + Q, "Click **Switch**"], "Trains in a VM on the CPU here: slow. Or choose a rented GPU (plugins)."),
    ("Train on a rented GPU: RunPod and AWS SageMaker", ["folder", "plugins"], ["Press Cmd+, (Ctrl+,)", "Open **Plugins › RunPod**", "Paste the API key", "Paste the S3 key", "Paste the S3 secret", "Save", "Open **Fine-tune › Speech**", "Click **Train on RunPod**", "Confirm the price", "Wait"], "The release has no plugins: they are built from source with `make plugins`."),
    ("Lambda Labs and Azure ML GPU training plugins", ["folder", "ai", "plugins"], ["Press Cmd+, (Ctrl+,)", "Open **Plugins › OpenAI-compatible**", "Paste the base URL and key", "Save", "Open **Fine-tune › Chat model**", "Pick a frozen dataset", "Click **Start**", "Wait"], "Lambda and Azure take more keys (see docs/user/remote-training.md)."),
    ("Real-server proofs:", [], [], I),
    ("The learning loop: your Same or not? corrections", ["demo"], ["Open **Data › Learning**", "Click **Train**", "Wait", "Click **Switch**"], ""),
    ("Telegram bot, notifications, MCP server", ["telegram"], [], "Exports need no setup: open a recording › Export (2 steps)."),
    ("Encrypted backups and restore", ["remote"], ["Open **Backups**", "Type a passphrase", "Click **Back up now**"], ""),
    ("MCP tools added:", ["mcp"], ["Ask the AI app about your archive"], ""),
    ("MCP sign-in with OAuth 2.1", ["tunnel"], [], ""),
    ("Real Telegram buttons for approvals", ["telegram", "demo"], ["Make and run a workflow with **Approve** (6 steps)", "Press **Approve** in Telegram"], ""),
    ("North star: a platform", [], [], I),
    ("Competitor scan:", [], [], I),
]


def load_rows():
    d = json.loads(DATA.read_text())
    return [(a["area"], r) for a in d["areas"] for r in a["rows"]]


def match(rows):
    """Each entry to exactly one built row, and every built row to one entry."""
    built = [(a, r) for a, r in rows if r["status"] in ("d", "m", "w")]
    out, errors, used = [], [], set()
    for area, r in built:
        hits = [e for e in F if e[0] in r["feature"]]
        if len(hits) != 1:
            errors.append(f"{len(hits)} entries for: {r['feature'][:80]}")
            continue
        used.add(hits[0][0])
        out.append((area, r, hits[0]))
    for e in F:
        if e[0] not in used:
            errors.append(f"no built row for entry: {e[0]}")
    return out, errors


def steps_for(entry, os_):
    """(total, [(block name, steps)]) or None when the feature can't be had on this system."""
    _, blocks, own, _ = entry
    own_os = own.get(os_) if isinstance(own, dict) else own
    if own_os is None:
        return None
    src = os_ == "linux" and any(BLOCKS[b].get("src") for b in blocks)
    base = ("Base (from source)", SRC_LINUX) if src else ("Base", BASE_MAC if os_ == "mac" else BASE_LINUX)
    parts = [base]
    for b in blocks:
        s = BLOCKS[b][os_]
        if s is None:
            return None
        parts.append((BLOCKS[b]["name"], s))
    parts.append(("Its own steps", own_os))
    return sum(len(s) for _, s in parts), parts


def cell(r):
    if r is None:
        return "n/a"
    total, parts = r
    extra = total - len(parts[0][1])
    unv = any(Q in s for _, ss in parts for s in ss)
    return f"{total} ({len(parts[0][1])}+{extra}){' ?' if unv else ''}"


def short(f, n=90):
    """The feature's name: up to its first colon or semicolon, at most n characters."""
    cuts = [i for sep in (": ", "; ") for i in range(len(f)) if f.startswith(sep, i)
            and f[:i].count("(") == f[:i].count(")") and i < n]
    if cuts:
        return f[:min(cuts)]
    return f if len(f) <= n else f[:n].rsplit(" ", 1)[0] + "…"


def esc(s):
    return s.replace("|", "\\|")


def prereqs(entry):
    ps = [BLOCKS[b]["prereq"] for b in entry[1] if BLOCKS[b]["prereq"]]
    return "; ".join(ps) or "none"


def blocks_label(entry):
    return ", ".join(BLOCKS[b]["name"] for b in entry[1]) or "none"


def render():
    rows = load_rows()
    built, errors = match(rows)
    if errors:
        raise SystemExit("setup_steps: " + "\n".join(errors))
    user = [(a, r, e) for a, r, e in built if e[3] != I]
    internal = [(a, r, e) for a, r, e in built if e[3] == I]
    planned = [r for _, r in rows if r["status"] not in ("d", "m", "w")]
    counted = [(a, r, e, steps_for(e, "mac"), steps_for(e, "linux")) for a, r, e in user]

    L = []
    w = L.append
    w("# Setup steps: from nothing to each feature, on a Mac and on Linux")
    w("")
    w("<!-- written by rust/tools/setup_steps.py from docs/features/features.json; edit the script, not this file -->")
    w("")
    w("How many atomic steps it takes to go from a computer with nothing of Fusion's on it to using each feature end to "
      "end. An **atomic step** is one click, one command, one typed value or one wait. Counting starts at the "
      "install line on the website ([Installing Fusion](install.md)), which installs the newest release "
      "([v0.1.0](https://github.com/adeelahmad/fusion.app/releases/tag/v0.1.0)) on a Mac (Apple silicon, macOS 13.4 or "
      "later) or Linux (x86-64, glibc 2.39 or newer).")
    w("")
    w("- Shared setup is counted once, as **blocks**: the base install, then each block a feature needs, then its own steps.")
    w("- Each cell reads **total (base + extra)**. `?` means at least one step was worked out from the code and docs "
      "but not run on a real machine. `n/a` means the feature can't be had on that system.")
    w("- The fewest steps are counted: the demo when it shows the feature, the install line on the Mac "
      f"(by hand from the DMG without Terminal the Mac base is {BASE_MAC_NO_TERMINAL} steps), a remote AI key rather than installing Ollama.")
    w("- Not counted: making accounts and keys at other services (listed under prerequisites), and labelling or "
      "answering, which you repeat as often as you like (counted once).")
    w("- The base and the blocks were worked out from the code (the release workflow, the desktop shell, the server's "
      "routes, the Makefile) and the docs. A feature's own steps follow its journey in the feature list and its user "
      "page; button names are as the docs give them. Nothing here was timed on a clean machine yet.")
    w("")

    # the headline
    def top(os_, n=12):
        xs = [(c[3 if os_ == "mac" else 4], c) for c in counted]
        xs = [(r[0], c) for r, c in xs if r is not None]
        return sorted(xs, key=lambda t: -t[0])[:n]

    macs = [c[3][0] for c in counted if c[3]]
    lins = [c[4][0] for c in counted if c[4]]
    w("## In short")
    w("")
    w(f"- {len(counted)} built features a person uses ({len(internal)} more rows are build, CI or research work with nothing to set up; "
      f"{len(planned)} are planned and not in v0.1.0).")
    w(f"- **Base install:** {len(BASE_MAC)} steps on a Mac, {len(BASE_LINUX)} on Linux.")
    w(f"- **Median from nothing to a feature:** {sorted(macs)[len(macs)//2]} steps on a Mac, {sorted(lins)[len(lins)//2]} on Linux. "
      f"Fewest: {min(macs)} and {min(lins)}. Most: {max(macs)} and {max(lins)}.")
    srcn = sum(1 for c in counted if c[4] and c[4][1][0][0].startswith("Base (from"))
    w(f"- **The biggest jump is the sandbox on Linux:** the Linux tarball is built without it, so {srcn} features "
      f"(Label Studio, OpenRefine, Run a command, the AI agent, Ask's shell, Whisper fine-tuning, compute plugins) need "
      f"Fusion built from source: {len(SRC_LINUX)} steps instead of {len(BASE_LINUX)}, and a long build.")
    w(f"- **The biggest jump on the Mac is the compute plugins:** the release has none built, so training on a rented GPU "
      f"needs a source checkout, Xcode's tools, Homebrew and Rust ({len(BLOCKS['plugins']['mac'])} steps) before any key is typed.")
    w("")

    w("## The base install")
    w("")
    w("| # | Mac (install line) | Linux (install line) | Linux from source (for the sandbox) |")
    w("|---|---|---|---|")
    for i in range(max(len(BASE_MAC), len(BASE_LINUX), len(SRC_LINUX))):
        g = lambda xs: esc(xs[i]) if i < len(xs) else ""
        w(f"| {i+1} | {g(BASE_MAC)} | {g(BASE_LINUX)} | {g(SRC_LINUX)} |")
    w("")
    w("Then the Welcome screen offers **Explore the demo** and **Add a folder**. Nothing else is installed by hand: "
      "ffmpeg and every model download, checked by hash, the first time a step needs them ([models](models.md)).")
    w("")

    w("## Blocks")
    w("")
    w("| Block | Mac | Linux | Steps | Prerequisites |")
    w("|---|---|---|---|---|")
    for b in BLOCKS.values():
        mac = "n/a" if b["mac"] is None else str(len(b["mac"]))
        lin = "n/a" if b["linux"] is None else str(len(b["linux"]))
        if b.get("src"):
            lin += f" (+{len(SRC_LINUX) - len(BASE_LINUX)} for the source base)"
        steps = b["mac"] or b["linux"] or []
        lsteps = "" if b["linux"] is b["mac"] or not b["linux"] else "<br>Linux: " + "; ".join(b["linux"])
        w(f"| {b['name']} | {mac} | {lin} | {esc('; '.join(steps))}{esc(lsteps)} | {esc(b['prereq'] or 'none')} |")
    w("")

    w("## Every feature")
    w("")
    area = None
    for a, r, e, m, l in counted:
        if a != area:
            area = a
            w(f"### {a}")
            w("")
            w("| Feature | Mac steps | Linux steps | Prerequisites | Notes |")
            w("|---|---|---|---|---|")
        own = e[2] if not isinstance(e[2], dict) else (e[2]["mac"] if e[2]["mac"] is not None else e[2]["linux"]) or []
        ownt = ("Own steps: " + "; ".join(own) + ". ") if own else ""
        need = blocks_label(e)
        pre = ("Blocks: " + need + "." if need != "none" else "None.") + (" " + prereqs(e) + "." if prereqs(e) != "none" else "")
        w(f"| {esc(short(r['feature']))} | {cell(m)} | {cell(l)} | {esc(pre)} | {esc(ownt + e[3])} |")
        nxt = counted.index((a, r, e, m, l)) + 1
        if nxt == len(counted) or counted[nxt][0] != a:
            w("")

    w("## Highest friction")
    w("")
    w("| Feature | Mac | Linux | Why |")
    w("|---|---|---|---|")
    seen = set()
    for os_ in ("mac", "linux"):
        for _, c in top(os_, 8):
            if c[1]["feature"] in seen:
                continue
            seen.add(c[1]["feature"])
            w(f"| {esc(short(c[1]['feature']))} | {cell(c[3])} | {cell(c[4])} | {esc(blocks_label(c[2]))} |")
    w("")

    w("## Steps that could go")
    w("")
    for s in SUGGESTIONS:
        w(f"- {s}")
    w("")
    w("## Found while counting")
    w("")
    for s in FOUND:
        w(f"- {s}")
    w("")
    w("## Not counted")
    w("")
    w(f"- {len(internal)} rows with nothing for a user to set up: " + "; ".join(r["feature"].split(":")[0].split(",")[0] for _, r, _ in internal) + ".")
    w(f"- {len(planned)} planned or idea rows: not in v0.1.0 ([the feature list](FEATURES.md)).")
    w("")
    return "\n".join(L)


SUGGESTIONS = [
    "**Build the Linux tarball with the sandbox** (`--features sandbox` in desktop.yml's Linux job, as the Mac job does). "
    f"That alone takes {len(SRC_LINUX) - len(BASE_LINUX)} steps and a 15-30 minute build off every sandbox feature on Linux; "
    "Fusion already downloads the microsandbox runtime on first use (`ensure_runtime`).",
    "**Ship the compute plugins built** (the .wasm files in the release, linked on first start) instead of `make plugins`: "
    f"removes {len(BLOCKS['plugins']['mac'])} steps on a Mac and {len(BLOCKS['plugins']['linux'])} on Linux, and the need for a source checkout.",
    "**Notarise the DMG** (an Apple Developer ID): removes 2 steps (Terminal and the xattr line), or 5 for people who "
    "use System Settings, and the scariest moment of the install.",
    "**A Linux package or AppImage that opens the browser by itself**: `./fusion serve --open` and the unpack command "
    "become one double-click.",
    "**A starter local model**: AI features all need Settings › AI (6 steps plus a key). A small local model fetched "
    "on first use, as Whisper is, would make the AI block 0 steps for Ask, summaries and making data.",
    "**Put `fusion` on PATH from the desktop app** (a menu item, like VS Code's \"Install 'code' command\"): docs say "
    "`fusion sandbox check`, `fusion doctor`, `fusion plugin ...`, but a DMG install has no `fusion` command.",
    f"**Find nodes' builds where the release is**: v0.1.0 asks {PRIVATE} (private) for `releases/latest`, which "
    "skips pre-releases, so adding a Linux node always builds there and needs passwordless sudo. Point it at "
    "fusion.app and include pre-releases: removes the build wait and the sudo requirement.",
    "**Telegram in one step**: a Telegram login link that makes the pairing link at once after the token is saved "
    "(Make a link + Open + Start are 3 steps).",
    "**Mesh by QR only**: generating the phone's key in Fusion (already possible) and putting the lighthouse in the "
    "QR code would cut the phone side from about 18 steps to about 6.",
    "**Screen capture on Wayland** (PipeWire portal): today Linux needs an Xorg session, 3 extra steps and a "
    "session most distributions no longer default to.",
]

FOUND = [
    "The Linux release tarball has no sandbox (desktop.yml builds it without `--features sandbox`), but docs "
    "(sandbox.md) only say `make FEATURES=sandbox` and don't say the release lacks it.",
    "README's Linux line said `./fusion ui` (the web app alone, by the guide); the release notes say `./fusion serve`, "
    "which starts the API and the web app and prints the signed-in link. The README now says `./fusion serve --open`.",
    f"docs/install-macos.md and the README link to github.com/{PRIVATE}/releases (private); the public "
    f"copies are rewritten to fusion.app, but `rust/nodes/src/releases.rs` in v0.1.0 still names {PRIVATE}.",
    "The Linux build needs glibc 2.39 (Ubuntu 24.04 or newer); older distributions must build from source.",
    "Ubuntu's own Node.js (18) is older than the web build allows (20-22), so a Linux source build needs nvm or NodeSource.",
    "The desktop app starts `fusion serve` without `--watch`, but adding a folder starts watching by itself "
    "(`POST /api/watch` with start defaulting to true), so no extra step is needed.",
]


def main():
    text = render() + "\n"
    if "--check" in sys.argv:
        if not OUT.exists() or OUT.read_text() != text:
            raise SystemExit("docs/setup-steps.md is stale: run python3 -I rust/tools/setup_steps.py")
        return
    OUT.write_text(text)
    print(f"wrote {OUT.relative_to(ROOT)}")


if __name__ == "__main__":
    main()
