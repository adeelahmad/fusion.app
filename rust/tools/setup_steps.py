#!/usr/bin/env python3
"""Write docs/setup-steps.md: the fewest atomic steps from nothing to using each feature, on a Mac and on Linux.

An atomic step is one click, one command, one typed value or one wait. Counting starts at a release on a computer
with nothing of Fusion's on it: the next release (master as it is now), with v0.1.0's counts beside it (BLOCKS holds
v0.1.0's blocks, NEXT what changed since). Shared setup
is a block, counted once: the base install, then each block a feature needs (demo, a watched folder, an AI key, the
sandbox, ...), then the feature's own steps. A step marked (?) was worked out from the code and docs but not run.

    python3 -I rust/tools/setup_steps.py          # rewrite docs/setup-steps.md
    python3 -I rust/tools/setup_steps.py --check  # fail if it is stale, or a built feature has no entry

Every built row (status d or m) of docs/features/features.json needs exactly one entry in FEATURES below; a new
feature without one fails --check.
"""

import copy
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

# v0.1.0's base, by hand from the DMG or the tarball (for the "Since v0.1.0" numbers)
BASE_MAC_V010 = ["Open the release page", "Click the DMG", "Wait for the download", "Double-click the DMG",
                 "Drag Fusion onto Applications", "Open Terminal", "Paste the xattr line", "Double-click Fusion",
                 "Wait for the first start"]
BASE_LINUX_V010 = ["Open the release page", "Click the tarball", "Wait for the download", "Open a terminal",
                   "`tar xzf`", "`./fusion serve --open`", "Wait for the browser tab"]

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
        mac=["Click **Add a folder** (Welcome screen or Capture › Watched folders)", "Type the folder's path",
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
    "setupai": dict(
        name="An AI model, from the Set up AI button",
        mac=["Click **Set up AI** (shown wherever AI is needed)", "Pick the provider (a model is picked for you)",
             "Paste the API key", "Click **Save**"],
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
    "mattermost": dict(
        name="Mattermost",
        mac=["Press Cmd+, (Ctrl+,)", "Open **Connected apps**", "Click **Connect Mattermost**", "Type the server's address",
             "Type your username", "Type your password", "Click **Connect**"],
        prereq="an account on a Mattermost server",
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
        mac=["Press Cmd+, (Ctrl+,)", "Open **Mesh**", "Click **Add a phone** (turns the mesh on, shows one QR)",
             "Scan the QR with the phone's camera", "Tap **Get Mobile Nebula**", "Install it (0.8.1 or newer)" + Q,
             "Tap **Download Fusion site** (iOS asks Download once)" + Q, "Open Mobile Nebula, tap +" + Q,
             "Tap **From file**" + Q, "Pick fusion.yml" + Q, "Type a name (Fusion); the import leaves it empty" + Q,
             "Save" + Q, "Turn the site on" + Q, "Allow the VPN" + Q],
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
        mac=["Open **Teach › Datasets**", "Open a dataset", "Click **Open in Label Studio** (top of the dataset)",
             "Wait (the first time: 355 MB image, about 1.5 GB unpacked)",
             "Label, then close the tab (Fusion signed you in, and brings the answers back)"],
        prereq="about 2 GB free; the demo ships a dataset to open",
    ),
    "openrefine": dict(
        name="OpenRefine",
        mac=["Open **Teach › Datasets**", "Open a dataset", "Open **Finish and use**", "Click **Open in OpenRefine**",
             "Wait (a Java image)", "Edit, then bring it back as a new draft"],
        prereq="",
    ),
    "capture": dict(
        name="Screen capture",
        mac=["Press Cmd+,", "Open **Screen capture**", "Turn it on", "Click Open System Settings when macOS asks" + Q,
             "Turn Fusion on under Screen & System Audio Recording" + Q, "Quit and reopen Fusion" + Q],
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

# ---- what changed after v0.1.0 (the next release) ----
NEXT = copy.deepcopy(BLOCKS)
NEXT["sandbox"].update(
    linux=["`sudo usermod -aG kvm $USER` (where /dev/kvm is not already yours)" + Q, "Log out and back in" + Q,
           "Wait, the first time, for the sandbox runtime and the tool's image to download" + Q],
    src=False,
    prereq="Mac: Apple silicon. Linux: KVM (most PCs have it; most cloud VMs don't)",
)
NEXT["plugins"].update(
    name="Compute plugins (built in)", mac=[], linux=[], src=False,
    prereq="none: they come built into the release and show in Automate › Plugins",
)
NEXT["ai"].update(
    name="An AI model (Fusion's own, or Settings › AI)",
    mac=["Wait for the first answer: Fusion's own model (Qwen2.5-1.5B, 1.1 GB) downloads once" + Q],
    prereq="none for Fusion's own small model; a larger one is Settings › AI (6 steps and a provider's key, or Ollama)",
)
NEXT["ai"]["linux"] = NEXT["ai"]["mac"]
NEXT["node"].update(
    prereq="SSH to the other machine. The release build is copied (Linux needs glibc 2.35, Ubuntu 22.04+); "
           "otherwise Fusion builds there, which needs passwordless sudo",
)
# notes that changed (feature entry -> note)
NEXT_NOTES = {
    "Add a Linux GPU machine from the Mac": "With CUDA Fusion builds on the node. Without it, the newest release "
    "at adeelahmad/fusion.app (pre-releases included) is copied instead: no build, no sudo; it needs glibc 2.35 "
    "(Ubuntu 22.04+).",
    "Train on a rented GPU: RunPod and AWS SageMaker": "The compute plugins come built into the release.",
}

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
    ("Leftover copies in your storage found", ["folder", "remote"], ["Press **Find leftover copies**", "Press **Delete**", "Confirm"], ""),
    ("Local storage limit: least-recently-used", ["folder", "remote"], ["Set the storage limit", "Save"], ""),
    ("Pins, streaming cache, datasets and fine-tuning files counted", ["folder", "remote"], ["Open **Settings › Storage**"], ""),
    ("Fusion's metadata written into archived copies", ["remote"], ["Open **Settings › Storage**", "Pick the default store's remote", "Click **Save**"], "Then nothing more: every copy gets the metadata."),
    ("Streaming through rclone's VFS cache", ["remote"], ["Add a folder on the remote (remote:path)", "Click Add", "Play a recording"], ""),
    ("Watched folders: half-written restored copies", ["folder"], [], "Nothing more to do."),
    ("Sandbox (microsandbox VMs) on by default in the Mac build", ["sandbox"], ["Open **Settings › Sandboxes**"], "The DMG's `fusion` is not on PATH, so `fusion sandbox check` needs the full path (/Applications/Fusion.app/Contents/MacOS/fusion) or the separate Mac tarball."),
    ("Sandboxes page: VMs by who started them", ["sandbox"], ["Open **Settings › Sandboxes**"], ""),
    ("Mesh part 1:", ["mesh"], [], "Not yet verified on real devices (docs/user/mesh.md)."),
    ("Anonymous usage statistics, only if you say yes", [], ["Click **Send anonymous statistics** on the first-run banner"], "Off by default; Settings › Privacy or `fusion usage-stats on|off` changes it."),
    ("What you use: how often each feature", [], ["Open **Settings › What you use**"], "Nothing to set up; it counts by itself, on your computer only."),
    ("Docs site on MkDocs Material", [], ["Open fusion.app.adeelahmad.net/docs"], "Nothing to install: the docs are on the website."),
    ("Remote access: a Cloudflare quick tunnel", ["tunnel"], [], "Quick tunnel needs no Cloudflare account; your own domain needs a Cloudflare tunnel token (more steps)."),
    ("To review: everything waiting", [], ["Open **Home › To review**"], "Nothing to set up."),
    ("Capture: record with the microphone", [], ["Open **Capture**", "Press **Record**"], "The browser asks once for the microphone."),
    ("One box for everything (Cmd+K", [], ["Press **Cmd+K**", "Type what you want", "Press Enter"], ""),
    ("Search from any app with the keys you like", [], ["Press **Option+Space**", "Press **Change**", "Press **Cmd+Space**", "Press **Open Keyboard Settings**", "Open **Keyboard Shortcuts…**" + Q, "Open **Spotlight**" + Q, "Turn off **Show Spotlight search**" + Q, "Press **Done**" + Q], "Only to replace Spotlight on a Mac: Option+Space works from the start. macOS makes you turn its shortcut off yourself."),
    ("Search like Google", [], ["Open **Home**", "Type a search with operators"], "Web results also need the address of a SearXNG server."),
    ("Search a folder where it is", [], ["Open **Settings › Search and chats**", "Add a folder and **Save**", "Open **Search a folder**", "Type what you're looking for"], "Or in a terminal: `fusion grep \"what to look for\" folder`. Reading by meaning goes on in the background the first time."),
    ("Search in plain words", [], ["Open **Home**", "Type what you're looking for, like \"big videos from last month\""], ""),
    ("Open Fusion from anywhere", [], ["Press Cmd+, (Ctrl+,)", "Open **MCP and remote access**",
        "Turn on **Open Fusion to the internet, with a sign-in**", "Type a username", "Click **Make one for me** and keep the password",
        "Click **Save the sign-in**", "Click **Get an address**", "Open the address on the other device" + Q, "Sign in" + Q],
     "A quick tunnel needs no Cloudflare account. Google, GitHub or another provider needs your own domain and an OAuth client there (about 8 more steps)."),
    ("Mesh part 2:", ["mesh"], [], ""),
    ("Mesh part 3 (PR 132, 141)", ["node"], ["Press Cmd+, (Ctrl+,)", "Open **Mesh**", "Turn on **Take part in the mesh**"], "Other Fusion machines join by themselves over the node link; no phone needed."),
    ("iPhone and iPad app with a keyboard", ["tunnel"], [
        "Add your Apple account in Xcode › Settings › Accounts" + Q, "Connect the device and tap **Trust**" + Q,
        "Turn on **Developer Mode** on it" + Q, "Run `make iphone`" + Q, "Wait for the build" + Q,
        "Allow the app in Settings › General › VPN & Device Management" + Q, "Open **Capture › Phone**",
        "Click **Pair a device**", "Scan the code with the device's camera" + Q, "Tap the link" + Q,
        "Add the Fusion keyboard in the device's Settings" + Q, "Turn on **Allow Full Access**" + Q],
     "Needs a Mac with Xcode and Fusion's source; a free Apple account is enough, renewed every 7 days with `make iphone`."),
    ("Your library on iPhone and iPad", ["tunnel"], ["Open the app on the device", "Tap **Library**" + Q],
     "Once the app is on the device and paired (the row above)."),
    ("On iPhone and iPad, a recording as", ["tunnel"], ["Open a recording", "Tap a line" + Q], "Once the app is paired."),
    ("On iPhone and iPad, everything that waits", ["tunnel"], ["Open **More › To review**" + Q], "Once the app is paired."),
    ("On iPhone and iPad, people and library", ["tunnel"], ["Open **Library**", "Tap **Collections**, **Homes** or **Tags**" + Q], "Once the app is paired."),
    ("On iPhone and iPad, adding from anywhere", ["tunnel"], ["In any app, tap **Share**" + Q, "Pick **Fusion**" + Q], "Once the app is paired."),
    ("On iPhone and iPad, your photos", ["tunnel"], ["Open **More › Set up**", "Tap **Send new photos by itself**" + Q, "Allow your photos" + Q, "Pick **All of them** or **Only new ones**" + Q], "Once the app is paired."),
    ("Record on iPhone and iPad with or without", ["tunnel"], ["Open **Capture**", "Tap **Record**" + Q, "Tap **Stop and add**" + Q], "Once the app is paired."),
    ("A page kept from Safari", ["tunnel"], ["On a page in Safari, tap **Share**" + Q, "Pick **Fusion**" + Q], "Once the app is paired."),
    ("On iPhone and iPad, Fusion from any other app", ["tunnel"], ["Select words and tap **Share**" + Q, "Pick **Search in Fusion**" + Q], "Once the app is paired."),
    ("Rewrite what you type with AI", ["tunnel"], ["Tap the pencil on the Fusion keyboard" + Q, "Tap **Use it**" + Q],
     "Once the keyboard is on and paired. Needs a model for Ask: Fusion's own is enough."),
    ("Dictate with the iPhone and iPad keyboard", [], ["Tap the microphone on the Fusion keyboard" + Q, "Swipe back to your app and talk" + Q, "Tap **Done**" + Q],
     "Once the keyboard is on. iOS asks once if Fusion may use the microphone. Languages the device doesn't hear need the pairing."),
    ("Smart suggestions on the iPhone and iPad k", [], ["Type a sum on the Fusion keyboard" + Q, "Tap the result" + Q], "Once the keyboard is on."),
    ("On iPhone and iPad, words your archive", ["tunnel"], ["Open **More › Suggested words**" + Q, "Tap **Add**" + Q], "Once the app is paired."),
    ("On iPhone and iPad, every other page", ["tunnel"], ["Open **More**", "Tap a place, then a page" + Q, "Sign in (once)" + Q],
     "Once the app is paired, and the whole app is open through the tunnel (Open Fusion from anywhere)."),
    ("On iPhone and iPad, everything you opened before", ["tunnel"], [], "Nothing more to do once the app is paired."),
    ("Talk with Fusion on iPhone and iPad", ["tunnel"], ["Tap the microphone at the top" + Q, "Allow the microphone and speech recognition" + Q, "Ask your question" + Q], "Once the app is paired."),
    ("Siri, Shortcuts and links on iPhone and iPad", ["tunnel"], ["Say \"Ask Fusion\"" + Q, "Say your question" + Q],
     "Once the app is on the device and paired; Siri knows the phrases with no setting up."),
    ("Apple Watch app:", ["tunnel"], ["Open the Watch app on the iPhone" + Q, "Press **Install** beside Fusion" + Q, "Open Fusion on the Watch" + Q],
     "Once the app is on the iPhone and paired. The Watch app is put on only by `make iphone WATCH=1`."),
    ("Fusion outside its app on iPhone, iPad and W", ["tunnel"], ["Open **More › Set up › On this device**" + Q,
        "Turn on **Tell me what waits and what's due**" + Q, "Allow notices" + Q, "Add the To-dos widget to the Home Screen" + Q],
     "Once the app is on the device and paired. Search, Control Center choices and Handoff need nothing more."),
    ("Namespaces (Work, Home and more)", [], ["Open the namespace switcher", "Click **New**", "Type a name", "Click **Create**"], ""),
    ("Homes, the PARA way", ["demo"], ["Open **Docs › Homes**", "Open **Needs a home**", "Pick a home for one"], ""),
    ("Notes of your own", [], ["Open **Notes**", "Click **New note**", "Type"], ""),
    ("Working in a note", [], ["Open **Docs › Notes**", "Open a note", "Select some words", "Click **Ask AI**", "Click **Shorter**", "Click **Replace**"], "The model picked in Settings › AI answers. Until one is, Fusion's own downloads the first time."),
    ("Files: your folders", [], ["Open **Docs › Files**", "Drop a file or a folder on the page"], ""),
    ("Share a file or folder with a link", [], ["Open **Docs › Files**", "Press **⋯** beside a file", "Click **Share with a link…**", "Click **Make a link**"], "With no way in from outside yet, it offers a Cloudflare address, which needs no account."),
    ("Keep files on your iPhone or iPad", ["tunnel"], ["Open **Files**" + Q, "Tap **⋯** beside a file" + Q, "Tap **Keep on this device**" + Q], "Once the app is paired."),
    ("Clips: a moment of a recording", ["demo"], ["Open a recording", "Select what was said", "Click **Clip**", "Click **Keep it**"], ""),
    ("Subtitles made elsewhere as a recording", [], ["Open the recording", "Click **Reprocess**, then **Use subtitles made elsewhere**", "Click **Use**"], "A .srt or .vtt file beside the recording, or one to pick."),
    ("Words transcription wasn't sure of", [], ["Open a recording transcribed by Whisper", "Click **Edit** above the transcript", "Turn on **Only doubtful words**"], ""),
    ("Other apps can ask your library", [], ["Open **Settings › Apps that ask**", "Type the app's name", "Click **Make a key**", "Copy the address and the key into the app"], "An app that takes an OpenAI-compatible address."),
    ("Ask again or change a question", ["ai"], ["Open **Chats**", "Under a question, click **Edit**", "Change it and press Enter"], ""),
    ("What Chats reads can't give", ["ai"], [], ""),
    ("Collections of anything", ["demo"], ["Open **Collections**", "Open a collection", "Click **Add**", "Pick a file"], ""),
    ("To-dos in your projects and areas", [], ["Open **To-dos**", "Type what there is to do", "Press Enter"], ""),
    ("Everything there is to do, collected", ["demo"], ["Open **Home**", "Press **Add** beside a suggestion under **To do**"], "Checkboxes in your notes are there by themselves. Calls and email need Catch up to know which voice is yours."),
    ("Kinds of things (the ontology)", ["demo"], ["Open **Docs › Kinds**", "Open **Needs a kind**", "Pick a kind for one"], ""),
    ("AI guesses for homes and kinds", ["demo", "ai"], ["Open **Docs › Homes**", "Click **Ask AI to guess**", "Wait", "Press **File** on a guess"], ""),
    ("Branding kit:", [], [], I),
    ("Accessible app, website and docs", [], [], "Nothing to do. Text size: Appearance › Text size."),
    ("Photos from Apple", [], ["Ask for **iCloud Photos** at privacy.apple.com, and download the files" + Q, "Open **Capture › Photos from Apple**", "Click **Find it in Downloads**", "Click **Bring them over**"], "On a Mac with the library in Photos: choose **From the Photos app on this Mac** instead, and **Allow Full Access**."),
    ("Photos from Google", [], ["Ask for **Google Photos** at takeout.google.com, and download the zip files" + Q, "Open **Capture › Photos from Google**", "Click **Find it in Downloads**", "Click **Bring them over**"], ""),
    ("Photos: every photo and video by day", ["demo"], ["Open **Photos & videos**"], "Photos from watched folders, email and imports are there by themselves."),
    ("Change a photo: crop, turn, straighten", ["demo"], ["Open **Photos & videos**", "Click a photo", "Click **Edit**", "Click **Auto**", "Click **Save**"], ""),
    ("Notes from other apps", [], ["Export your notes there, as zip files", "Open **Capture › Notes from other apps**", "Click **Choose the zip files**", "Click **Bring them over**"], "On a Mac, Apple Notes can come straight from the Notes app: **Bring them from the Notes app**, and allow it."),
    ("Your library, spreadsheets, SQLite files as tables", ["demo"], ["Open **Docs › Data**", "Press a table"], ""),
    ("Ask the graph in Cypher", ["demo"], ["Open **Docs › Data**", "Press **Ask the graph**", "Pick a question under **Start from**", "Press **Run**"], "Recordings with named voices, or anything Fusion found people and topics in."),
    ("GitHub repositories, a person's", [], ["Open **Docs › Data**", "Under **GitHub**, type owner/name", "Press **Bring in**"], "Private repositories need a token, saved under Marketplace."),
    ("Catch up before you see or call someone", ["demo"], ["Open **People › Catch up**", "Pick your name (once)"], "Recordings with named voices, yours among them."),
    ("Worth knowing: what your files say together", ["demo"], ["Open **Home › Worth knowing**"], "Recordings, email, pictures or papers that Fusion has read."),
    ("Try everything: a guided session", [], ["Open **Home › Try everything**", "Press **Start**"], "It downloads the models each step needs, once. Asking and teaching a model need the chat model (1.1 GB)."),
    ("Documents under the people they belong to", [], ["Open **People › Documents**", "Drop a file or a folder", "Press **File it**"], "Reading a photo of a paper downloads the text reader once."),
    ("Agents for day-to-day jobs", ["ai"], ["Open **Automate & agents › Agents**", "Say what it should look after", "Click **Make the agent**", "Click **Save and try it**", "Turn it **On**"], ""),
    ("Morning and evening briefings", [], ["Press **Listen** on the briefing on Home"], "Having it made every day by itself is one switch more, on Home › Briefing."),
    ("Sign in with your password manager", [], ["Open **Settings › Passwords** and press **Connect** for yours", "Check the file or program Fusion found, and press **Connect**", "Type the master password and press **Unlock**"], "KeePass needs its .kdbx file. Bitwarden and 1Password need their own programs (bw, op), signed in once."),
    ("A calendar like the one on your phone", [], ["Open **Calendar** and press **Add your calendar**", "Pick where it is, and make an app password as the steps say", "Type your address, paste the password and press **Sign in**"], "Events you write yourself, and invitations in email Fusion reads, need nothing. An account whose email is here already is one press. Google needs an app of your own there, made once."),
    ("Contacts: how to reach people", [], ["Open **People › Contacts**", "Drop the .vcf or .csv file your phone, Google or Outlook exports"], ""),
    ("Contacts kept in step with your phone", [], ["Make an app password at account.apple.com" + Q, "Open **People › Contacts › Address books**", "Press **Connect an address book**", "Pick **iCloud**", "Type your address and the app password, and press **Sign in**"], "Fastmail is the same. Google needs an app you make once in Google Cloud; another server needs its address, your name and password."),
    ("Birthdays: everyone's, with a reminder", [], ["Open **People › Birthdays**", "Press **Add a birthday**", "Say who and when, and press **Add**"], ""),
    ("Family: who is what to whom", [], ["Open **People › Family**", "Say who someone is and press **Add**"], ""),
    ("People graph: rank and clusters", ["demo"], ["Open **People**", "Click the **Rank** column"], ""),
    ("A stopping server waits at most 10 s", [], [], "Nothing to do."),
    ("Stable Mac signing", [], [], "Only for builds made on the Mac (`make signing` once); the DMG is ad-hoc signed."),
    ("Places by what you do", [], [], "Nothing to do."),
    ("Pages that showed errors for nothing fixed", [], [], "Nothing to do."),
    ("Add a Linux GPU machine from the Mac", ["node"], ["Set **Device** to CUDA (NVIDIA)", "Wait for the build on the node (about 15 min)" + Q],
     f"v0.1.0 looks for builds at {PRIVATE} (private) and `releases/latest`, which skips pre-releases, so a public v0.1.0 always builds on the node: that needs passwordless sudo there for apt/dnf. The prebuilt Linux release needs glibc 2.39 (Ubuntu 24.04+)."),
    ("Releases: Conventional Commits checked", [], [], I),
    ("Datasets page redesign:", ["demo"], ["Open **Teach › Datasets**", "Open a dataset"], ""),
    ("Assistant on every page", ["demo", "ai"], ["Press **✦ Assistant** (⌘I)", "Type what you want", "Press Return"], "It asks before steps your mode doesn't allow: Settings › Assistant."),
    ("Do anything in the app by asking", [], ["Open **Ask**", "Type what you want done", "Press Return"], "With no AI set up, Fusion's own small model downloads once on the first question."),
    ("Assistant permission modes", [], ["Open **Settings › Assistant**", "Pick a mode"], ""),
    ("Find and remove personal details and secrets", ["demo"], ["Open **Workflows**", "Add **Remove personal details** after a text step", "Click **Run**"], "Or ask the assistant to find personal details."),
    ("AI apps make datasets over MCP", ["mcp"], ["Ask the AI app to make a dataset", "Open **Teach › Datasets › Review**", "Keep or drop what it wrote"], "An app on the web (ChatGPT) connects with OAuth instead and asks to make datasets: allow it in Settings › MCP."),
    ("AI apps do things in Fusion over MCP", ["mcp"], ["Ask the AI app to do something, such as add a to-do", "For a risky step, open **Approvals**", "Click **Approve**"], "An app on the web (ChatGPT) connects with OAuth instead: turn on **Can do things in Fusion** beside it in Settings › MCP."),
    ("Topic passages show their real text", ["demo"], ["Open **Teach › Topics**", "Open a topic"], ""),
    ("Long actions run in the background", [], [], "Nothing to do: any long action shows in **Jobs**."),
    ("All features on one page", [], ["Click **All** at the foot of the bar"], ""),
    ("A bar with a button for each kind of thing you have", [], ["Right-click the bar on the left", "Click **Change the bar**", "Drag a button", "Click **Done**"], ""),
    ("Marks on the bar's buttons", [], ["Look at the bar on the left"], ""),
    ("Slows down and waits by itself when the computer", [], [], "Nothing to do: it's on. The switch is in **Settings › Speed and memory**."),
    ("Live monitoring: processor, memory and graphics", [], ["Open **Settings › Monitor** (or click the bars top right)"], "Another machine's charts need it added as a node first."),
    ("Voice chat: talk with the AI in Chats", [], ["Open **Ask**", "Hold **Talk** and speak", "Let go", "Allow the microphone (once)"], "Needs a speech model (Settings › Speech to text › Model) and an AI model for the answer."),
    ("Your own dictionary and snippets", [], ["Open **Capture › Dictionary**", "Click **New entry**", "Type the word", "Click **Create**"], ""),
    ("Use the Mac's own apps by saying", [], ["Open **Automate › Use my apps**", "Switch on **Let Fusion use my apps**", "Press **Allow…**", "Turn Fusion on under **Accessibility** (once)", "Type what to do", "Press Return"], "A Mac. Fusion's own model (2.5 GB) downloads on the first task."),
    ("Clipboard history on the Mac", [], ["Open **Capture › Clipboard**", "Turn on **Keep a history of what you copy**", "Copy something"], "A Mac with Fusion.app open."),
    ("Quick Search inserts what it finds", [], ["Press **Option+Space**", "Type a word", "Press Return", "Allow Fusion in **Accessibility** (once)"], "A Mac, and something in the dictionary, the clipboard history or the archive. Elsewhere Return copies it."),
    ("Fusion's keyboard for the Mac", [], ["Menu bar: **Set Up Keyboard…**", "Choose **Fusion Keyboard** in the input menu"], "A Mac, and something in the dictionary."),
    ("Send to Fusion from any app", [], ["Right-click a file", "Click **Send to Fusion**"], "On a Mac, open Fusion.app once first; the Share menu and Finder's marks are turned on in System Settings › Extensions."),
    ("Save to Fusion, a browser extension", [], ["Open **Capture › Browser**", "Click **Get the extension**", "In the browser's extensions page, turn on **Developer mode**", "Click **Load unpacked** and choose the folder", "Click the Fusion button, then **Open Fusion**", "Click **Allow**"], "Firefox forgets an extension added this way when it closes."),
    ("Sync between devices through iCloud Drive", [], ["Open **Settings › Sync between devices**", "Click **Make one**", "Click **Save**", "Turn on **Sync with your other devices**", "Turn on what to sync", "Do the same on the other computer with that passphrase"], "Two computers with iCloud Drive on, or another folder they share."),
    ("Security updates:", [], [], I),
    ("CI: Windows links the C runtime statically", [], [], I),
    ("Built-in demo:", ["demo"], [], ""),
    ("Mac DMG with the fusion program inside", [], {"mac": [], "linux": None}, "This is the Mac base install."),
    ("One-line install and update for Mac and Linux", [], [], "This is the base install (docs/install.md)."),
    ("Homebrew tap in the fusion.app repository", [], [], "Another way to the base install, for people who have Homebrew (2 commands then a wait)."),
    ("Models page (docs/models.md)", [], [], "A docs page; `fusion doctor` lists the same (needs the full path on a DMG install)."),
    ("Work spread over nodes", ["folder", "node"], [], ""),
    ("Nodes carry on while your Mac is away", ["folder", "node"], [], "Nothing more to do once the node is added."),
    ("Flow engine in the app", ["folder"], [], "Nothing more to do: every run uses it."),
    ("Transcription shown as the built-in default flow", ["folder"], [], ""),
    ("Canvas: wrong connections refused", ["demo"], ["Open **Workflows**", "Open a workflow", "Click **Dry run**"], ""),
    ("Pause and resume: a node", [], ["Click **Pause** beside the search box", "Choose to stop now or finish first"], "Click **Resume** to carry on."),
    ("Model and web steps: prompt", ["demo", "ai"], ["Open **Workflows**", "Copy a workflow", "Drag in a Prompt node", "Connect it", "Type the prompt", "Save", "Click **Run**"], ""),
    ("Rivet-style run visualizer", ["demo"], ["Open **Workflows**", "Open a run", "Click a file"], ""),
    ("Workflow engine status and limits", [], ["Open **Settings › Queue and logs**"], ""),
    ("Atomic audio nodes:", ["folder"], ["Open **Workflows**", "Open `transcription-steps`", "Click **Run**"], ""),
    ("Control flow: if / else", ["demo"], ["Open **Workflows**", "Copy a workflow", "Drag in an If node", "Connect it", "Save", "Click **Run**"], ""),
    ("Run a program (exec.cli)", ["demo", "sandbox"], ["Open **Workflows**", "Copy a workflow", "Drag in **Run a command**", "Type the command", "Connect it", "Save", "Click **Run**"], ""),
    ("Functions: AWS Lambda handlers", ["sandbox"], ["Open **Automate › Functions**", "Click **New function**", "Type a name", "Pick a runtime", "Click **Make it**", "Click **Run**", "Wait, the first time, for the runtime's image (a few hundred MB)" + Q], ""),
    ("Function layers", ["sandbox"], ["Open **Automate › Functions**", "Click **New layer**", "Type a name", "Pick its .zip", "Click **Make it**", "Type the layer's name under **Layers** of a function", "Click **Save**"], "After a function exists (the row above)."),
    ("Function invoke address", ["sandbox"], ["Open **Automate › Functions**", "Click **New invoke key**", "Click **Make it**", "Copy the secret", "Run `aws lambda invoke --endpoint-url ...` on the calling machine"], "After a function exists; a machine on another network needs the mesh or Fusion's API listening there."),
    ("More small nodes (PR 88)", ["demo"], ["Open **Workflows**", "Copy a workflow", "Drag in the node", "Connect it", "Save", "Click **Run**"], ""),
    ("Body pose (ViTPose)", ["folder"], ["Open **Workflows**", "Open `bodies-and-gaze`", "Click **Run**"], "Folder of pictures; models (vitpose, gaze, slimsam) download in the wait."),
    ("Hands, face mesh, 3D bodies and 521 sounds (MediaPipe)", ["folder"], ["Open **Workflows**", "Open `picture-detail`", "Click **Run**"], "Folder of pictures; Google's small models download in the wait."),
    ("Live: hands, faces, bodies, objects", [], ["Open **Capture › Live**", "Pick what to look for", "Click **Turn on the camera**"], "The browser asks for the camera once; each model (4 to 40 MB) downloads the first time."),
    ("Check: ask yes or no", [], ["Open **Check**", "Paste a text"], "The model for texts (678 MB) downloads the first time, and EmbeddingGemma for pictures and sounds."),
    ("Gemma 4 on this computer", [], ["Open **Settings › AI**", "Click **Use Gemma 4**", "Save"], "3.4 GB, downloaded once with the first answer; about 5 GB of free memory."),
    ("Cut-outs: draw over anything in a picture", ["folder"], ["Open a picture", "Click **Cut out**", "Draw over the thing", "Click **Save as PNG**"], "Its model (31 MB) downloads the first time."),
    ("Proofread and Summarise with no AI set up", [], ["Open **Make › Proofread or shorten**", "Paste a text", "Click **Proofread it**"], "English; 118 MB each, downloaded on first use. Other languages use the model in Settings › AI. The same steps are on the canvas."),
    ("Search everything by meaning at once", ["folder"], ["Open **Docs › Recordings**", "Pick **Everything, by meaning**", "Click **Read my pictures, videos and sounds**", "Type a sentence"], "The parts of EmbeddingGemma 2 that see and hear download the first time."),
    ("Decisions without a chat model", ["folder"], ["Open **Workflows**", "Copy a workflow", "Drag in **Yes or no**", "Write the statement", "Connect it", "Save", "Click **Run**"], "Laya (678 MB) downloads on first use."),
    ("Read aloud", ["folder"], ["Open **Workflows**", "Copy a workflow", "Drag in **Read aloud**", "Connect it", "Save", "Click **Run**"], "The voice (125 to 160 MB for a language) downloads on first use."),
    ("Transcribe with Parakeet", ["folder"], ["Open **Workflows**", "Copy a workflow", "Drag in **Transcribe (Parakeet)**", "Connect it to **Decode**", "Save", "Click **Run**"], "Parakeet (670 MB) downloads on first use."),
    ("Sound search (CLAP)", ["folder"], ["Open **Docs › Recordings**", "Pick **Moments**", "Type a sound (applause)"], "CLAP (160 MB) downloads on first use."),
    ("State machines: run AWS Step Functions", ["demo"], ["Open **Workflows**", "Copy a workflow", "Drag in **State machine**", "Paste the definition", "Save", "Click **Run**"], ""),
    ("Loop nodes: For each and Repeat", ["demo"], ["Open **Workflows**", "Copy a workflow", "Drag in **For each**", "Pick its body flow", "Connect it", "Save", "Click **Run**"], ""),
    ("Workflows page: workflows, runs, webhooks tabs", ["demo"], ["Open **Workflows**"], ""),
    ("Webhooks: start or resume runs", ["demo"], ["Open **Workflows › Webhooks**", "Click **New webhook**", "Pick the workflow", "Copy its URL", "Call it (curl)"], "From outside this computer: add the tunnel block."),
    ("Inngest-style flow control", ["demo"], ["Open **Workflows**", "Open a workflow's settings", "Set concurrency or a trigger", "Save"], ""),
    ("Traces, step logs, Dashboard, Events", ["demo"], ["Open **Workflows**", "Open a run"], ""),
    ("Shadow runs, A/B variants", ["demo"], ["Open **Workflows**", "Open a workflow", "Add a variant", "Save", "Open **Compare**"], ""),
    ("Heard events at GET /api/events/heard", [], ["`curl` the route with the token"], "For agents."),
    ("Human approval node (flow.approve)", ["demo"], ["Open **Workflows**", "Copy a workflow", "Drag in **Approve**", "Connect it", "Save", "Click **Run**", "Open **Automate & agents › Waiting for you**", "Click **Approve**"], "Telegram buttons: add the Telegram block."),
    ("AI agent node (agent.run)", ["demo", "setupai", "sandbox"], ["Open **Workflows**", "Click **Run…** on **Ask an AI agent**", "Click **Run**"], "Without the sandbox (or KVM on Linux) the agent still runs, without its shell tool. Your own workflow around the node: copy one, drag in **AI agent**, type its objective, save (4 more)."),
    ("Ask an AI agent: a built-in workflow", ["demo", "setupai", "sandbox"], ["Open **Workflows**", "Click **Run…** on **Ask an AI agent**", "Click **Run**"], "Without the sandbox the agent runs without its shell tool."),
    ("Model as judge (llm.judge)", ["demo", "ai"], ["Open **Workflows**", "Open 'Entities, judged'", "Click **Run**"], ""),
    ("AI spend ledger and budgets", ["demo", "ai"], ["Press Cmd+, (Ctrl+,)", "Open **AI budgets**", "Set a monthly budget", "Save"], ""),
    ("Costs as one layer", ["demo"], ["Press Cmd+, (Ctrl+,)", "Open **Costs**", "Click **Yes** on what waits"], "Something must ask first: a training run or a rented machine (their own blocks)."),
    ("Cheap model for bulk work", ["demo"], ["Press Cmd+, (Ctrl+,)", "Open **AI**", "Turn on **Use a cheap model for bulk work**", "Paste the DeepSeek API key", "Click **Save**"], "Local instead: pick Ollama and type a model you pulled (Ollama install + pull are 2 more, no key)."),
    ("WebAssembly plugins in the binary", [], ["`fusion plugin list`"], "The DMG's `fusion` needs its full path."),
    ("Plugins call out through the host", [], ["Press Cmd+, (Ctrl+,)", "Open **Plugins**", "Pick one from the index", "Approve it"], ""),
    ("Nodes that wrap any API, program or MCP tool", [], ["Write a plugin.yml with an http, cli or mcp node", "`fusion plugin link <folder>`", "Quit Fusion and open it again"], "A cli node, or an mcp node that starts a program, also needs **Automate › Plugins › Allow programs** (1 more)."),
    ("Marketplace: workflows and plugins from Git registries", [], ["Open **Automate › Marketplace**", "Click **Install**", "Click **Install** again to approve" + Q, "Quit Fusion and open it again" + Q], "Publishing needs a GitHub sign-in once: `gh auth login`, or paste a token on the Marketplace page (1 more)."),
    ("Transcribe the rest", ["folder"], ["Open a recording marked **Transcribed in part**", "Click **Transcribe the rest**"], "Only recordings transcribed where a known voice spoke. For all of them: Search, then **Transcribe the rest of all**."),
    ("Whisper on another machine's GPU", ["folder", "plugins"], ["Press Cmd+, (Ctrl+,)", "Open **Plugins › Lambda**", "Paste the API key", "Type the SSH key name", "Turn on **Let the instance end itself**", "Type the firewall ruleset id" + Q, "Save", "Open **Sandboxes › Rented machines**", "Click **Add a pool**", "Pick **lambda** as the plugin", "Paste the build address and its SHA-256" + Q, "Click **Save**", "Open a flow and its **Transcribe (whisper)** node", "Set **Run on** to the pool", "Click **Run**", "Approve the start" + Q], "With a GPU node of your own: only the last four, without the approval. Making the CUDA build (make linux-gpu), putting it online and the firewall ruleset are more steps. Tried with pretend machines only."),
    ("Rented machine pools", ["plugins"], ["Press Cmd+, (Ctrl+,)", "Open **Plugins › AWS**", "Paste the access key id", "Paste the secret", "Type the image (AMI id)" + Q, "Type the security group" + Q, "Type the price an hour" + Q, "Save", "Open **Sandboxes › Rented machines**", "Click **Add a pool**", "Click **Save**", "Run a sandbox on the pool" + Q, "Approve the start" + Q], "Making the security group and picking the image happen in AWS's console (about 8 more steps there). Tried with a pretend provider only."),
    ("Spot GPUs for training on RunPod", ["folder", "plugins"], ["Press Cmd+, (Ctrl+,)", "Open **Plugins › RunPod**", "Paste the API key", "Paste the S3 key", "Paste the S3 secret", "Turn **spot** on", "Save", "Open **Fine-tune › Speech**", "Click **Train on RunPod**", "Confirm the price", "Wait"], "Tried against a stand-in RunPod only."),
    ("AWS steps for workflows", ["folder", "plugins"], ["Press Cmd+, (Ctrl+,)", "Open **Plugins › AWS**", "Paste the access key id", "Paste the secret", "Save", "Open **Workflows**", "Click **New**" + Q, "Add **Put in S3**" + Q, "Type the bucket" + Q, "Run it on a file" + Q], "Tried against an AWS emulator only. A role to assume or a region other than us-east-1 is one more step each."),
    ("Python node: CPython 3.12 for WASI", ["demo"], ["Open **Workflows**", "Copy a workflow", "Drag in **Python**", "Type the code", "Approve the code", "Save", "Click **Run**"], "CPython for WASI downloads once, pinned."),
    ("Webhooks: a limit on how often", ["demo"], ["Open **Workflows**", "Open a workflow with a webhook", "Click its **Webhook** trigger", "Type how many a minute", "Save"], ""),
    ("Approvals that need several people", ["demo"], ["Open **Workflows**", "Copy a workflow", "Drag in **Approve**", "Type how many must approve", "Save", "Click **Run**", "Press **Approve** on the notification" + Q], "The notification's buttons need the desktop app."),
    ("Conditions and an agent's tools picked from lists", ["demo"], ["Open **Workflows**", "Copy a workflow", "Click an **If / else** or an agent node", "Pick from the lists", "Save"], ""),
    ("Python node: calls the sites you name", ["demo"], ["Open **Workflows**", "Copy a workflow", "Drag in **Python**", "Type the sites and packages" + Q, "Type the code", "Approve the code", "Save", "Click **Run**"], ""),
    ("Everything a chat changed in one list", ["demo", "ai"], ["Open **Chats**", "Ask it to change something", "Click **Changes**", "Click **Undo**"], ""),
    ("Change what Fusion found about a file as properties", ["demo"], ["Open a file's page", "Press a value under **About it**", "Type yours", "Press Return"], ""),
    ("Windows download", [], {"mac": None, "linux": None}, "Windows only: open PowerShell, paste the line, press Return (3 steps)."),
    ("Plugin screens and themes", ["demo"], ["Open **Automate › Plugins**", "Install a plugin", "Allow it" + Q, "Open its page"], ""),
    ("IPv6 addresses inside the mesh", [], ["Open **Settings › Mesh**", "Turn the mesh on" + Q, "Turn on **IPv6 addresses inside the mesh too**"], "Each phone or laptop then needs its certificate renewed."),
    ("Work shared over your own machines", [], ["Open a workflow with a **Transcribe (whisper)** node", "Set **Run on** to **This computer and my other machines**" + Q], "Needs a second machine added in **Settings › Your machines**."),
    ("Sound read inside Fusion before ffmpeg is there", [], [], "Works as soon as a file is added."),
    ("microsandbox VMs for tools", ["sandbox"], ["Open **Settings › Sandboxes**"], ""),
    ("Whole answers, continue where it stopped", ["demo", "ai"], ["Open **Chats**", "Type a question", "Press Return"], ""),
    ("Chats with Quick or Deep research", ["demo", "ai"], ["Open **Chats**", "Pick **Deep research**", "Type a question", "Press Return", "Wait"], ""),
    ("Several models in Chats", ["demo", "ai"], ["Open **Chats**", "Open **Sources and models**", "Add a second model", "Save"], "A local second model needs Ollama (install + pull)."),
    ("A shell per conversation in a microVM", ["demo", "ai", "sandbox"], ["Open **Chats**", "Turn the shell on for the chat" + Q, "Ask for something that needs it"], ""),
    ("Chats from ChatGPT, Claude and Gemini", [], ["Open **Chats**", "Click **Import**", "Choose the zip the app sent", "Click **Import**"], "The zip first: ask ChatGPT, Claude or Google for your data (2 or 3 steps there, then they email a link)."),
    ("Your chats in one list", ["demo", "ai"], ["Open **Chats**", "Type a word in **Search your chats**"], ""),
    ("Export chats", ["demo", "ai"], ["Open **Chats**", "Ask a question", "Click **Export**", "Pick a format", "Click **Export**"], "Several at once: **Select** in the history, tick them (2 more)."),
    ("Make a collection from chats", ["demo", "ai"], ["Open **Chats**", "Ask a question", "Click **Make a collection**", "Click **Create**"], ""),
    ("Ask searches documents, emails and on-screen text", ["folder", "ai"], ["Open **Chats**", "Type a question", "Press Return"], "A folder with documents."),
    ("Search by meaning on Google's EmbeddingGemma 2", ["folder"], [], "Nothing to do: it downloads once (350 MB) and indexes in the background. Another index: **Settings › Search and chats › Search by meaning › Use for search** (2 steps)."),
    ("Transcription with whisper.cpp", ["folder"], [], "The default model is 3.1 GB; `turbo` (1.6 GB) is faster. Without a graphics card a new install picks `light` (0.7 GB) by itself."),
    ("Suits the computer it starts on, for free", ["folder"], [], "Nothing to set: Fusion picks it on its first start."),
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
    ("Cameras and screens: record several", [], {"mac": ["Open **Capture › Cameras and screens**", "Click **Allow…** beside the cameras, microphones and screen", "Say yes to each when macOS asks", "Quit and reopen Fusion, for screens" + Q, "Tick what to record", "Press **Record**"], "linux": ["Open **Capture › Cameras and screens**", "Tick what to record", "Press **Record**"]}, "One window alone and the computer's sound: Macs (Linux records its sound too)."),
    ("Mac screen capture through ScreenCaptureKit", ["capture"], {"mac": ["Turn on **Record the computer's sound too**"], "linux": None}, "macOS 15 or later (older Macs pause instead)."),
    ("Every video node runs by itself on keyframes", ["folder"], ["Open a video"], "A folder with videos."),
    ("OCR on keyframes and pictures", ["folder"], ["Search for words seen on screen"], ""),
    ("OCR in Urdu and other scripts", ["folder"], ["Search for words seen on a picture or a scan"], "Arabic script (Urdu) and the file's own language are read by default; the canvas node's Scripts picks others."),
    ("Text read from pictures and scans in Gurmukhi", ["folder"], ["Search for words seen on a picture or a scan"], "Indic Tiny OCR (22 MB) downloads on first use."),
    ("Picture search finds moments in videos", ["folder"], ["Open **Docs › Recordings**", "Pick **Pictures**", "Type what you see"], ""),
    ("Faces in videos found and recognised", ["folder", "faces"], ["Name a face"], ""),
    ("Lookalikes, nearby and Find duplicates", ["folder"], ["Open **Docs › Duplicates**", "Click **Find duplicates**"], ""),
    ("Duplicates only when truly the same", ["folder"], ["Open **Docs › Duplicates**"], ""),
    ("Existing videos in watched folders", ["folder"], [], ""),
    ("Actions on screen inferred by a vision model", ["capture", "ai"], ["Open a screen recording", "Open **Steps on screen**"], "Needs a vision-capable model in Settings › AI."),
    ("Task label by the person", ["capture", "ai"], ["Open **Steps on screen**", "Type the task", "Fix a step", "Save"], ""),
    ("Video playback on its page", ["folder"], ["Open a video", "Press Play"], ""),
    ("Small video nodes from the owner's scripts", ["folder"], ["Open **Workflows**", "Copy a video workflow", "Drag in the node", "Save", "Click **Run**"], ""),
    ("Video workflows by frames and by shots", ["folder"], ["Open **Photos & videos › Scenes**", "Type words"], ""),
    ("Video training set (video-dataset)", ["folder"], ["Open **Workflows**", "Open `video-dataset`", "Click **Run**", "Wait"], ""),
    ("Every new picture goes through the pictures flow", ["folder"], [], "A folder of pictures."),
    ("Pictures with no model:", ["folder"], ["Open a picture"], ""),
    ("HEIC / HEIF (iPhone photos)", ["folder"], [], ""),
    ("Faces found on this computer (YuNet)", ["folder"], ["Open a picture"], ""),
    ("Face recognition for people you name", ["folder", "faces"], ["Name a face"], ""),
    ("Faces page: name, not them, merge", ["folder", "faces"], [], ""),
    ("Right face matches: fix wrong matches", ["folder", "faces"], ["Open a person", "Open **Faces**", "Select the wrong ones", "Click **Not them**"], ""),
    ("Find pictures by what they show", ["folder"], ["Open **Docs › Recordings**", "Pick **Pictures**", "Type words"], ""),
    ("Objects (YOLOX), find in picture by words", ["folder"], ["Open a picture", "Type what to find"], ""),
    ("Built-in captioners: BLIP and Florence-2", ["folder"], ["Open a picture"], "Florence-2 (about 280 MB) downloads on first use."),
    ("XMP / IPTC metadata and sidecars", ["folder"], [], "Sidecars beside the pictures."),
    ("image.moderate: flag sensitive pictures", ["folder"], [], ""),
    ("A floating player", ["demo"], ["Open a recording", "Press **Play**", "Open **Home**"], ""),
    ("Long videos start in seconds", ["folder"], ["Open a video", "Press **Play**"], "A folder with videos. From another device: remote access or a shared link."),
    ("Media keys and Now Playing", ["demo"], ["Open **Library**", "Press **Play** on a recording", "Press the keyboard's play key"], ""),
    ("A two-channel call as text", ["demo"], ["Open a call", "Click **Make a copy**", "Click **As text, by the two sides of a call**", "Click **Create**"], "Shown for recordings with two channels."),
    ("Loudness as broadcasters measure it", ["demo"], ["Open **Automate**", "Open **Recording: how loud it is**", "Click **Run**", "Pick a recording"], ""),
    ("Subtitles on a video: drawn in", ["demo"], ["Open a video", "Click **Make a copy**", "Click **With subtitles**", "Click **Create**"], ""),
    ("Blur every face, private text", ["demo"], ["Open a video", "Click **Make a copy**", "Click **With faces and private text blurred**", "Click **Create**"], "The models that find faces and read text download on first use."),
    ("Press on something in a video", ["demo"], ["Open a video", "Click **Make a copy**", "Click **With something blurred, or on its own**", "Press on the thing", "Click **Create**"], "The model (40 MB) downloads the first time."),
    ("Convert a recording: smaller", ["demo"], ["Open a video", "Click **Make a copy**", "Click **Smaller, or another format**", "Click **Create**"], ""),
    ("Find the black, frozen and silent parts", ["demo"], ["Open **Automate**", "Open **Video: quiet parts and its own subtitles**", "Click **Run**", "Pick a video"], ""),
    ("Enlarge a whole video", ["demo"], ["Open a video", "Click **Make a copy**", "Click **Larger and sharper**", "Click **Create**"], "Detail downloads a model (70 MB) on first use."),
    ("Cut a recording by its words", ["demo"], ["Open a recording", "Click **Make a copy**", "Click **Without some of its words**", "Pick the lines", "Click **Create**"], ""),
    ("Split a long meeting into named parts", ["demo"], ["Open a recording", "Click **Make a copy**", "Click **Split into parts**", "Click **Create**"], ""),
    ("Every kind of file in a watched folder", ["folder"], [], ""),
    ("On a Mac, Apple's own text recognition", ["folder"], {"mac": ["Open **Automate**", "Open a workflow that reads text in pictures", "Click the reading node", "Pick **Apple's**"], "linux": None}, "macOS only (Apple's Vision)."),
    ("AI apps ask who else may be a person", ["demo"], ["Connect an AI app", "Ask who else may be someone"], ""),
    ("Restore faces (GFPGAN", ["folder"], ["Open a picture", "Open **⋯**", "Click **Restore faces** or **Upscale**"], ""),
    ("People in this picture: tag a person", ["folder", "faces"], ["Open a picture", "Click a face", "Type the name"], ""),
    ("A person's page suggests 'Looks like them'", ["demo"], ["Open **People**", "Open a person", "Click **It's them**"], ""),
    ("Text read off photos searchable by meaning", ["folder"], ["Search for words in a photo", "Click **Show where**"], ""),
    ("Document nodes: doc.meta", ["folder"], ["Open a document"], "A folder with documents."),
    ("Documents, emails and web pages read like transcripts", ["folder"], ["Open **Docs › Everything**", "Open a document"], "A folder with documents."),
    ("Highlight and comment on PDFs", ["folder"], ["Open a PDF", "Select words", "Pick a colour"], "A folder with a PDF in it."),
    ("Page layout of PDFs on your computer", ["folder"], ["Open **Docs › Everything**", "Open a PDF"], "The layout models (310 MB) download the first time a PDF comes in."),
    ("A language on every file and recording", ["folder"], ["Open **Docs › Everything**", "Click **All files**", "Pick a **Language**"], ""),
    ("Search by meaning over documents, emails and OCR text", ["folder"], ["Search", "Pick **By meaning**"], "EmbeddingGemma 2 (350 MB) downloads on first use."),
    ("What changed since last time", ["demo"], ["Send `GET /api/changes` with your token", "Keep `next`", "Send it as `after` the next time"], "For programs of your own."),
    ("People written several ways in a dataset", ["demo"], ["Open **Teach › Datasets**", "Open one that's being made", "Open **Finish and use**", "Click **Use this name**"], ""),
    ("Watched email accounts over IMAP", ["email"], [], ""),
    ("Sign in to email with Google or Microsoft", ["folder"], ["Register an app at Google or Microsoft (once)", "Open **Capture › Email accounts**", "Open **Sign in with Google or Microsoft**", "Paste the client id", "Type your address", "Click **Sign in**"], "Registering the app is free and takes about ten minutes."),
    ("Make page: write a summary", ["demo"], ["Open **Home › Make**", "Say what it's about, or pick files", "Click **Make it**"], ""),
    ("Read a text aloud", ["demo"], ["Open **Home › Make**", "Click **Read aloud**", "Paste a text", "Click **Make it**"], ""),
    ("Short videos from your pictures", ["demo"], ["Open **Home › Make**", "Click **Video**", "Find pictures and moments", "Click **Make it**"], ""),
    ("Music from words", ["demo"], ["Open **Home › Make**", "Click **Music**", "Say what it should sound like", "Click **Make it**"], "The music model (about 1 GB) downloads the first time."),
    ("Voice studio", ["demo"], ["Open **Home › Make**", "Click **Voice studio**", "Type a line and pick its voice", "Click **Make it**"], "A voice downloads the first time it's used."),
    ("My voice", [], ["Open **Settings › Languages and speech**", "Click **Record my voice**", "Read the sentence", "Read the passage"], "The voice model (1.1 GB) downloads the first time."),
    ("Training gyms", ["demo"], ["Open **Teach › Datasets**", "Open a finished one", "Open **Finish and use**", "Click **Package to license**", "Note who said yes", "Click **Make the package**"], ""),
    ("Share by label", ["demo"], ["Open **Docs › Share**", "Find files and label them", "Click **See what goes in**", "Click **Make the package**"], ""),
    ("Pictures by your own ComfyUI", ["demo"], ["Start ComfyUI", "Open **Home › Make**", "Click **Picture**", "Say what to draw", "Click **Make it**"], "ComfyUI is a separate free program with models of its own."),
    ("Spoken summaries: what a file", ["demo"], ["Open a file", "Click **Listen**", "Click **Hear a summary**"], "Fusion's own chat model and the voice download on first use."),
    ("Listen to any text at once", ["demo"], ["Open a file", "Click **Listen**", "Click **Read it aloud**", "Press a sentence"], "The voice (125 to 160 MB for a language) downloads on first use."),
    ("Talk with the AI hands-free from Home", ["demo"], ["Open **Home**", "Click **Talk**", "Speak", "Allow the microphone (once)"], "Needs a speech model (Settings › Speech to text › Model); Fusion's own chat model answers when no other is set."),
    ("Podcast episodes from your files", ["demo"], ["Open **Home › Make**", "Click **Podcast episode**", "Pick files", "Click **Make it**"], "To follow them in a podcast app: turn on **Your episodes as a podcast** and paste its address there."),
    ("Translate a text or a file", ["demo"], ["Open **Home › Make**", "Click **Translate**", "Paste a text or find a file", "Type the language", "Click **Make it**"], ""),
    ("Email to yourself", ["email"], ["Open **Home › Make**", "Open something you made", "Click **Email it to me**"], ""),
    ("Live progress from rented speech training", ["demo"], ["Add a provider's key in **Automate › Plugins**", "Open **Teach › Training runs**", "Start a speech training there"], "Costs what the provider charges."),
    ("Scores of fine-tuned models on Workflows", ["demo", "ai"], ["Run **Evaluate: fine-tuned vs base model**", "Open **Automate › Workflows › Compare**", "Pick two workflows"], ""),
    ("Kinds of file and flows per watched folder", ["folder"], ["Edit the folder", "Pick kinds and flows", "Save"], ""),
    ("Important email: told of as it comes", ["email"], [], "Works from the first email. Your own senders and words: Settings › Notifications."),
    ("Email as your main mail app", ["email"], ["Open **Mail**", "Open an email", "Click **Reply**", "Type your answer", "Click **Send**"], ""),
    ("Email rules, Mute and Block, templates", ["email"], ["Open **Mail**", "Open an email", "Open **⋯** at the top", "Click **Make a rule for email like this**", "Pick where it goes", "Click **Save the rule**"], "Mute and Block are two clicks: the same menu, then the word."),
    ("Email rules that ask an AI", ["email"], ["Open **Mail**", "Open **Rules and templates**", "Click **Add a rule**", "Pick **What an AI says it is**", "Type what has to be true of it", "Pick where it goes", "Click **Save the rule**"], "The small model on this computer downloads the first time (981 MB). To teach it instead, pick **Email like some I pick** and say yes or no to a few."),
    ("An answer to an email drafted from your own files", ["email"], ["Open **Mail**", "Open an email", "Click **Reply**", "Click **Draft an answer from your files**", "Click **Draft it**", "Click **Put it in the email**"], "The model on this computer downloads the first time."),
    ("Add to documents from an email", ["email"], ["Open **Mail**", "Open an email with a file", "Click **Add to documents**", "Click **File it**"], "The category and the person are filled in when Fusion can tell; both can be left out."),
    ("Email Inbox: only relevant mail comes in", ["email"], ["Open **Mail**"], ""),
    ("Assign a document or an email to one or more people", ["email"], ["Open **Mail**", "Open an email", "Open **⋯**", "Click **Who it's about**", "Type a name", "Click **Assign**"], "A document: open it, then the same two steps."),
    ("Search by type: email, documents", ["email"], ["Open **Docs › Recordings**", "Pick **Type › Email**", "Type words", "Press Return"], ""),
    ("Every email backed up, held back or not", ["email", "remote"], [], "Backups that take recordings take email too."),
    ("Old mail from a mailbox file", [], ["Open **Capture**", "Drop the .mbox file"], "Gmail: Google Takeout makes the file. Apple Mail: Mailbox › Export Mailbox."),
    ("Zip, tar and gz files opened", [], ["Open **Capture**", "Drop the file"], ""),
    ("Follow websites and podcasts", [], ["Open **Capture**", "Click **Follow a website or podcast**", "Paste its address", "Click **Follow**"], ""),
    ("Feeds: a reader for the sites", [], ["Open **Docs › Feeds**", "Click **Follow**", "Paste a site's address", "Click **Follow**"], ""),
    ("Chats exported from WhatsApp and Telegram", [], ["Export the chat in WhatsApp or Telegram", "Open **Capture**", "Drop the file"], ""),
    ("Mattermost: pick channels of a server", ["mattermost"], ["Click **Choose channels**", "Tick the channels", "Click **Read**"], "To talk to Fusion there: paste a bot's token (Mattermost › Integrations › Bot Accounts)."),
    ("Search by meaning stays quick", ["demo"], ["Search", "Pick **By meaning**"], "Nothing to turn on."),
    ("The graph covers every kind of file", ["folder"], ["Open a document", "Pick a name under **Mentioned**"], ""),
    ("Tag many files at once", ["demo"], ["Search", "Click **Tag them**", "Type a tag", "Click **Add**"], ""),
    ("A finished dataset as Parquet", ["demo"], ["Open **Datasets**", "Open a dataset", "Open **Finish and use**", "Click **Parquet**"], "Publishing also needs a Hugging Face write token."),
    ("Examples from a spreadsheet, CSV or JSON", ["folder"], ["Open a dataset", "Open **Make more**", "Find the file under **From a table**", "Press the columns", "Click **Add**"], ""),
    ("New examples written in the style of the ones you kept", ["demo", "ai"], ["Open a dataset", "Open **Make more**", "Pick **More like the ones I kept**", "Click **Make 10 examples**", "Keep the good ones"], ""),
    ("A Refine button on each version", ["demo"], ["Open a dataset", "Turn on **Advanced**", "Open **Finish and use**", "Click **Refine**"], "OpenRefine itself needs the sandbox."),
    ("Search: words, meaning, file names", ["demo"], ["Type in the search box", "Press Return"], ""),
    ("Knowledge graph: WebGL map", ["demo"], ["Open **Graph**"], ""),
    ("Graph views: the map in 2D or 3D", ["demo"], ["Open **Graph**", "Pick a view"], ""),
    ("Refine the graph with AI", ["demo", "ai"], ["Open **Graph**", "Select on the map", "Click **Reprocess**", "Click **Refine with AI**"], ""),
    ("A recording's page: chapters on the left", ["demo"], ["Open a recording"], ""),
    ("Notes pages (BlockSuite), fields on everything", ["demo"], ["Open a recording", "Open **Notes**", "Type"], ""),
    ("Topic and person pages in three panes", ["demo"], ["Open **People**", "Open a person"], ""),
    ("Junk people and places cleaned up", ["demo", "ai"], ["Open **People**", "Open **⋯**", "Click **Clean up names**", "Wait", "Review the decisions"], "The DBpedia stage is off for new installs (needs your own DBpedia)."),
    ("DBpedia through one of your nodes", ["node"], ["Run DBpedia Spotlight on that node" + Q, "Settings › Graph: pick the node"],
     "Running DBpedia Spotlight on the node is its own setup (a Java service and a language model)."),
    ("An Objects tab beside a picture, video or", ["folder"], ["Open a picture or a video", "Open **Objects**"], ""),
    ("Everything captured from pictures, video", ["folder"], ["Open **Home › To review**", "Open **What Fusion found**", "Answer the first question"], "The models it looks and listens with download once, on first use."),
    ("Five games to say what's right", ["folder"], ["Open **Home › Games**", "Name your AI", "Pick a game", "Answer the first question"], "The models that find things download once, on first use."),
    ("Faces and Datasets tabs on each recording's page", ["demo"], ["Open a recording", "Open **Faces** or **Datasets**"], ""),
    ("Tags and metadata as nodes", ["demo"], ["Open **Docs › Tags**"], ""),
    ("search.tags, search.graph, search.content", ["demo"], ["Open **Workflows**", "Copy a workflow", "Drag in a search node", "Save", "Click **Run**"], ""),
    ("Knowledge editor: BlockSuite", ["demo"], ["Open a recording", "Open **Notes**", "Type /"], ""),
    ("Visual whiteboards:", ["demo"], ["Open a notes page", "Switch to the whiteboard"], ""),
    ("Link anything to anything with @", ["demo"], ["Type @ and a name anywhere you write"], ""),
    ("Files inside notes:", ["demo"], ["Open a notes page", "Type / and pick **From Fusion**", "Pick a file"], ""),
    ("Datasets v1: Work and tech Q&A", ["demo", "ai"], ["Open **Teach › Datasets**", "Click **New dataset**", "Type what it teaches", "Click **Make it**", "Click **Make 10 examples**", "Wait", "Click **Keep the good ones**", "Open **Finish and use**", "Click **Finish version 1**", "Click **Finish it** (a finished version never changes)", "Click **Export JSONL**"], "From your own recordings instead: the built-in Work and tech Q&A flow, which now uses every speaker's lines until Fusion knows your voice."),
    ("Screen-text datasets for vision models", ["capture"], ["Open **Teach › Datasets**", "Make one from screen frames", "Click **Run**"], ""),
    ("Action datasets for computer-use models", ["capture", "ai"], ["Open **Teach › Datasets**", "Make one from steps on screen", "Click **Run**"], ""),
    ("Speech dataset: tick lines in Search", ["folder"], ["Search", "Tick lines", "Click **Add to speech dataset**", "Check their words"], ""),
    ("Eval sets and base-vs-tuned compare", ["folder", "ai"], ["Open **Fine-tune › Evals**", "Pick the eval set", "Pick base and tuned", "Click **Compare**"], "Needs a tuned model first (a fine-tuning row)."),
    ("Benchmarks: trusted evaluation data", ["demo", "ai"], ["Open **Teach › Benchmarks**", "Click **New**", "Click **Run**", "Review a failure"], ""),
    ("Better answer? page (hot or not", ["demo", "ai"], ["Open **Teach › Better answer?**", "Pick a topic", "Click **Generate**", "Pick best and worst"], "Several models: add a second one in Ask's Sources and models."),
    ("Refine a dataset in OpenRefine", ["demo", "sandbox", "openrefine"], [], ""),
    ("Make data from documents:", ["folder", "ai"], ["Open **Teach › Make examples**", "Pick documents", "Pick what to make", "Click **Make**"], ""),
    ("Picture questions and answers", ["folder", "ai"], ["Open **Teach › Make examples**", "Pick pictures", "Click **Make**"], "Needs a vision-capable model."),
    ("Eval questions (true/false", ["folder", "ai"], ["Open **Teach › Make examples**", "Pick **Eval questions**", "Click **Make**"], ""),
    ("Genre and audience pairs per document", ["folder", "ai"], ["Open **Teach › Make examples › Prompts**", "Edit a prompt", "Save"], ""),
    ("Topics word cloud and grid per namespace", ["demo", "ai"], ["Open **Teach › Topics**", "Pick topics", "Click **Generate**"], ""),
    ("Ask's own model comes taught", ["demo"], ["Open **Ask**", "Type two things to do in one request", "Press Enter"], "Fusion's own free model, on this computer: no AI key, no graphics card. It downloads once, 1.1 GB."),
    ("Train your own agent: record a task", [], ["Open **Teach › Train your own agent**", "Click **Record**", "Turn Fusion on in **System Settings › Privacy & Security › Accessibility**", "Do the task", "Click **Stop**", "Name it", "Click **Save**", "Click **Do it**"], "Works on a Mac. Teaching the agent is one more press, **Teach it now**, and needs Fusion's own model (downloaded with the first question to it)."),
    ("Your models", ["folder"], ["Open **Teach › Your models**", "Type what it should know about", "Click **Find files**", "Tick the files", "Click **Write the questions**", "Wait", "Read them", "Click **Teach it**", "Wait", "Click **Use it in Ask**"], "Fusion's own free model does all of it: no AI key, no graphics card. The page says how long teaching takes first."),
    ("Fine-tune the embedding model", ["demo"], ["Open **Fine-tune**", "Answer pairs (repeat)", "Click **Train**", "Wait", "Click **Use it**"], "Trained inside Fusion: no sandbox, no GPU."),
    ("Same or not? page: judge face, voice", ["demo"], ["Open **Teach › Same or not?**", "Answer pairs (repeat)", "Click **Train**", "Click **Use it**"], "The demo already has 100 answers."),
    ("Facts and questions on every recording and file", ["demo"], ["Open a document or recording", "Open **Facts** or **Questions**", "Wait (the first time the models download)" + Q], "Other languages download 2.2 GB more, once."),
    ("Which passage answers? (reranking)", ["demo"], ["Open a recording", "Open **Questions**", "Click **Rank passages**", "Press 1 to 5 (repeat)", "Click **Save as dataset**"], "Needs search by meaning built (Settings › Search and chats)" + Q + "."),
    ("Build Q&A:", ["demo"], ["Open **Search**", "Tick recordings", "Click **Build Q&A**", "Wait" + Q], ""),
    ("Similarity sets from Search", ["demo"], ["Open **Search**", "Type words, press Return", "Tick lines", "Click **Build similarity set**", "Answer pairs (repeat)", "Click **Save as dataset**"], "Uses the passages search by meaning has indexed" + Q + "."),
    ("Label Studio labelling (in a VM or your own)", ["demo", "sandbox", "labelstudio"], [], "Publishing to Hugging Face also needs a token (Settings, 3 steps)."),
    ("Open in Label Studio in one click", ["demo", "sandbox", "labelstudio"], [], "Fusion signs you in when it was opened on 127.0.0.1 or localhost."),
    ("Whisper LoRA on your corrected and picked lines", ["folder", "sandbox"], ["Tick lines in Search (speech dataset)", "Open **Fine-tune › Speech**", "Click **Train**", "Wait" + Q, "Click **Switch**"], "Trains in a VM on the CPU here: slow. Or choose a rented GPU (plugins)."),
    ("Train on a rented GPU: RunPod and AWS SageMaker", ["folder", "plugins"], ["Open **Fine-tune › Speech**", "Paste the RunPod API key (asked there, saved when you train)", "Click **Train on RunPod**", "Confirm the price", "Wait"], "No S3 keys: the job goes in and out through the pod's HTTPS proxy. AWS asks for its access key, secret, bucket and role the same way (+3)."),
    ("Lambda Labs and Azure ML GPU training plugins", ["demo", "plugins"], ["Open **Fine-tune › Chat model**", "Paste the API key (asked there, saved when you start)", "Click **Fine-tune**", "Confirm the price", "Wait"], "The demo's frozen chat dataset is picked (the newest frozen one). A server other than OpenAI: set its address in Automate › Plugins (+3). Lambda and Azure take more keys, asked on the same page (see docs/user/remote-training.md)."),
    ("Real-server proofs:", [], [], I),
    ("The learning loop for every model Fusion trains", ["demo"], ["Open **Teach › Models in use**", "Click **Run now**", "Wait", "Click **Use it**"], ""),
    ("Notices on your phone and Apple Watch as they happen", [], [
        "Press Cmd+, (Ctrl+,)", "Open **Sign-in and remote access**", "Turn on **Open Fusion to the internet, with a sign-in**", "Type a username",
        "Click **Make one for me** and keep the password", "Click **Save the sign-in**", "Click **Get an address**",
        "Open **Settings › Notifications**", "Scan the code with your phone's camera", "Sign in", "Tap **Share**" + Q, "Tap **Add to Home Screen**" + Q,
        "Tap **Add**" + Q, "Open Fusion from the Home Screen" + Q, "Sign in" + Q, "Tap **Turn on**" + Q, "Tap **Allow**" + Q],
        "On Android and computers: no Home Screen, so 5 steps fewer. An Apple Watch needs nothing more."),
    ("Telegram bot, notifications, MCP server", ["telegram"], [], "Exports need no setup: open a recording › Export (2 steps)."),
    ("A copy of the databases and settings saved before an update", [], [], "Fusion makes it by itself. To go back: Settings › Backups › Go back to this copy."),
    ("Storage remotes; nodes over Noise", ["remote"], [], ""),
    ("Encrypted backups and restore", [], ["Open **Backups**", "Click **Back up here**", "Keep the recovery key"], "A drive plugged in; a cloud drive needs a storage remote (rclone)."),
    ("Export everything: the whole library in open formats", [], ["Open **Settings › Export everything**", "Press a connected drive", "Click **Export everything**", "Click **Export everything** again, after the warning"], "Any other folder: type it."),
    ("Locked databases:", [], ["Open **Settings › Backups**", "Click **Back up here** and keep the recovery key", "Type the recovery key back", "Click **Check now** once the backup is made", "Press **Lock the databases**"], ""),
    ("Locked default store:", ["remote"], ["Open **Settings › Backups**, click **Back up here** and keep the recovery key", "Open **Settings › Storage** and choose a remote under **Default store**", "Turn on **Lock what goes there** and press **Save**"], ""),
    ("Fusion's folder on another drive", [], ["Open **Settings › Storage**", "Under **Where Fusion keeps everything**, type or pick the folder and press **Check this folder**", "Press **Move it**"], ""),
    ("Storage as a list of features", [], ["Open **Settings › Storage**"], ""),
    ("Features turned off and their downloads removed", [], ["Open **Settings › Storage**", "Open a feature", "Use its switch, or press **Remove downloads** and confirm"], ""),
    ("One limit on everything", [], ["Open **Settings › Storage › Place and size limit**", "Type the most Fusion may take, in GB", "Press **Save limit**"], ""),
    ("The vault's own passphrase:", [], ["Open **Settings › Backups**", "Press **Give it a passphrase** under Vault", "Type a passphrase, twice, and the recovery key", "Press **Lock the vault**"], ""),
    ("Vault:", [], [], "The databases are locked first. Then a file's page › **Move to the vault**."),
    ("Locked files:", [], [], "They're locked with the databases. The ones from before: Settings › Backups › **Delete them**, under Locked databases."),
    ("GPG key or YubiKey:", [], ["Open **Settings › Backups** with backups on", "Click **Add a GPG key or YubiKey**", "Paste what `gpg --armor --export` prints and click **Add it**"], "Needs GnuPG and a key of your own that can encrypt."),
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


def steps_for(entry, os_, B=None):
    """(total, [(block name, steps)]) or None when the feature can't be had on this system. B: the blocks (NEXT)."""
    B = NEXT if B is None else B
    _, blocks, own, _ = entry
    own_os = own.get(os_) if isinstance(own, dict) else own
    if own_os is None:
        return None
    src = os_ == "linux" and any(B[b].get("src") for b in blocks)
    old = B is BLOCKS
    bm, bl = (BASE_MAC_V010, BASE_LINUX_V010) if old else (BASE_MAC, BASE_LINUX)
    base = ("Base (from source)", SRC_LINUX) if src else ("Base", bm if os_ == "mac" else bl)
    parts = [base]
    for b in blocks:
        s = B[b][os_]
        if s is None:
            return None
        parts.append((B[b]["name"], s))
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
    ps = [NEXT[b]["prereq"] for b in entry[1] if NEXT[b]["prereq"]]
    return "; ".join(ps) or "none"


def blocks_label(entry):
    return ", ".join(NEXT[b]["name"] for b in entry[1]) or "none"


def note(entry):
    for k, v in NEXT_NOTES.items():
        if entry[0].startswith(k):
            return v
    return entry[3]


def stats(counted, i):
    xs = sorted(c[i][0] for c in counted if c[i])
    return xs[len(xs) // 2], min(xs), max(xs)


def render():
    rows = load_rows()
    built, errors = match(rows)
    if errors:
        raise SystemExit("setup_steps: " + "\n".join(errors))
    user = [(a, r, e) for a, r, e in built if e[3] != I]
    internal = [(a, r, e) for a, r, e in built if e[3] == I]
    planned = [r for _, r in rows if r["status"] not in ("d", "m", "w")]
    counted = [(a, r, e, steps_for(e, "mac"), steps_for(e, "linux")) for a, r, e in user]
    before = [(a, r, e, steps_for(e, "mac", BLOCKS), steps_for(e, "linux", BLOCKS)) for a, r, e in user]

    L = []
    w = L.append
    w("# Setup steps: from nothing to each feature, on a Mac and on Linux")
    w("")
    w("<!-- written by rust/tools/setup_steps.py from docs/features/features.json; edit the script, not this file -->")
    w("")
    w("How many atomic steps it takes to go from a computer with nothing of Fusion's on it to using each feature end to "
      "end. An **atomic step** is one click, one command, one typed value or one wait. Counting starts at the "
      "install line on the website ([Installing Fusion](install.md)), which installs the newest "
      "[release](https://github.com/adeelahmad/fusion.app/releases) (master as it is now) on a Mac (Apple silicon, "
      "macOS 13.4 or later) or Linux (x86-64, glibc 2.35 or newer). How it was in "
      "[v0.1.0](https://github.com/adeelahmad/fusion.app/releases/tag/v0.1.0) is under **Since v0.1.0**.")
    w("")
    w("- Shared setup is counted once, as **blocks**: the base install, then each block a feature needs, then its own steps.")
    w("- Each cell reads **total (base + extra)**. `?` means at least one step was worked out from the code and docs "
      "but not run on a real machine. `n/a` means the feature can't be had on that system.")
    w("- The fewest steps are counted: the demo when it shows the feature, the install line on the Mac "
      f"(by hand from the DMG without Terminal the Mac base is {BASE_MAC_NO_TERMINAL} steps), Fusion's own small AI "
      "model rather than a provider's key.")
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

    (mm, mn, mx), (lm, ln, lx) = stats(counted, 3), stats(counted, 4)
    (bmm, bmn, bmx), (blm, bln, blx) = stats(before, 3), stats(before, 4)
    srcn = sum(1 for c in before if c[4] and c[4][1][0][0].startswith("Base (from"))
    w("## In short")
    w("")
    w(f"- {len(counted)} built features a person uses ({len(internal)} more rows are build, CI or research work with nothing to set up; "
      f"{len(planned)} are planned and not built yet).")
    w(f"- **Base install:** {len(BASE_MAC)} steps on a Mac, {len(BASE_LINUX)} on Linux.")
    w(f"- **Median from nothing to a feature:** {mm} steps on a Mac, {lm} on Linux (v0.1.0: {bmm} and {blm}). "
      f"Fewest: {mn} and {ln}. Most: {mx} and {lx} (v0.1.0: {bmx} and {blx}).")
    w(f"- **No source build for anything on Linux any more:** the tarball has the sandbox, so the {srcn} features that "
      f"needed Fusion built from source ({len(SRC_LINUX)} steps instead of {len(BASE_LINUX)}, and a long build) now need "
      f"at most {len(NEXT['sandbox']['linux'])} more steps (KVM access, then a first download).")
    w(f"- **Compute plugins and AI need no setup:** the plugins are built into the release ({len(BLOCKS['plugins']['mac'])} "
      f"steps fewer on a Mac), and AI features use Fusion's own small model when nothing is set up "
      f"({len(BLOCKS['ai']['mac'])} steps and a key become one wait for a 1.1 GB download).")
    w("")

    w("## The base install")
    w("")
    w("| # | Mac (install line) | Linux (install line) | Linux from source (v0.1.0's way to the sandbox) |")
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
    for b in NEXT.values():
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
        w(f"| {esc(short(r['feature']))} | {cell(m)} | {cell(l)} | {esc(pre)} | {esc(ownt + note(e))} |")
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

    w("## Since v0.1.0")
    w("")
    w("| Change | Mac | Linux |")
    w("|---|---|---|")
    for k in ("sandbox", "plugins", "ai"):
        o, n = BLOCKS[k], NEXT[k]
        lo = f"{len(o['linux'])} + {len(SRC_LINUX) - len(BASE_LINUX)} for the source base" if o.get("src") else str(len(o["linux"]))
        w(f"| {esc(n['name'])} | {len(o['mac'])} → {len(n['mac'])} | {lo} → {len(n['linux'])} |")
    w(f"| Base install (the install line) | {len(BASE_MAC_V010)} → {len(BASE_MAC)} | {len(BASE_LINUX_V010)} → {len(BASE_LINUX)} |")
    w(f"| Median, every feature | {bmm} → {mm} | {blm} → {lm} |")
    w(f"| Most, any feature | {bmx} → {mx} | {blx} → {lx} |")
    w("")
    for s in DONE:
        w(f"- {s}")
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
    w(f"- {len(planned)} planned or idea rows: not built yet ([the feature list](FEATURES.md)).")
    w("")
    return "\n".join(L)


DONE = [
    "**One install line** (site/install.sh, [Installing Fusion](install.md)): `curl -fsSL "
    "https://fusion.app.adeelahmad.net/install.sh | sh` finds the newest release, checks its SHA-256, installs without "
    "sudo, links `fusion` into ~/.local/bin and opens Fusion; run again, it updates. The Mac base drops from 9 steps to "
    "4 (a curl download isn't quarantined, so no xattr or Open Anyway) and Linux from 7 to 4.",
    "**The Linux tarball has the sandbox** (desktop.yml builds it with `--features sandbox`, as the Mac job does): Label "
    "Studio, OpenRefine, Run a command, the AI agent, Ask's shell and Whisper fine-tuning need no source build. The "
    "microsandbox runtime downloads on first use (`ensure_runtime`).",
    "**The compute plugins are built in**: release builds run `make plugins-wasm` first and fusion carries the .wasm "
    "files, unpacking them into its home's `plugins/.bundled/` on start (your own copy of one wins). Their "
    "`fusion: \">=2.17\"` range, which refused the public 0.1.0, is now `>=0.1`.",
    "**A starter local model**: with nothing set up in Settings › AI (or the provider `fusion` picked), AI calls go to "
    "Fusion's own Qwen2.5-1.5B-Instruct (Apache-2.0, q4_k_m, 1.1 GB) on candle, downloaded on first use and pinned by "
    "revision, size and SHA-256, served on 127.0.0.1 with a random key in the OpenAI chat format. Embeddings stay "
    "the built-in ones.",
    "**Nodes find builds where the releases are**: adeelahmad/fusion.app (public, no sign-in), the newest release "
    "that has the node's build, pre-releases included.",
]

SUGGESTIONS = [
    "**Notarise the DMG** (an Apple Developer ID): removes 2 steps (Terminal and the xattr line), or 5 for people who "
    "use System Settings, and the scariest moment of the install.",
    "**Put `fusion` on PATH from the desktop app** (a menu item, like VS Code's \"Install 'code' command\"): docs say "
    "`fusion sandbox check`, `fusion doctor`, `fusion plugin ...`, but a DMG install has no `fusion` command.",
    "**Telegram in one step**: a Telegram login link that makes the pairing link at once after the token is saved "
    "(Make a link + Open + Start are 3 steps).",
    "**Screen capture on Wayland** (PipeWire portal): today Linux needs an Xorg session, 3 extra steps and a "
    "session most distributions no longer default to.",
]

FOUND = [
    "v0.1.0's Linux release tarball has no sandbox (desktop.yml built it without `--features sandbox`), but docs "
    "(sandbox.md) only say `make FEATURES=sandbox` and don't say the release lacks it (fixed after v0.1.0).",
    "README's Linux line said `./fusion ui` (the web app alone, by the guide); the release notes say `./fusion serve`, "
    "which starts the API and the web app and prints the signed-in link. The README now says `./fusion serve --open`.",
    f"docs/install-macos.md and the README link to github.com/{PRIVATE}/releases (private); the public "
    f"copies are rewritten to fusion.app, but `rust/nodes/src/releases.rs` in v0.1.0 still names {PRIVATE} (fixed after v0.1.0).",
    "The Linux build needed glibc 2.39 (2.43 in v0.4.0, so it started on almost no node); built on Ubuntu 22.04 "
    "after v0.4.0, it needs glibc 2.35 (fixed after v0.4.0).",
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
