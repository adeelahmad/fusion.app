# Setup steps: from nothing to each feature, on a Mac and on Linux

<!-- written by rust/tools/setup_steps.py from docs/features/features.json; edit the script, not this file -->

How many atomic steps it takes to go from a computer with nothing of Fusion's on it to using each feature end to end. An **atomic step** is one click, one command, one typed value or one wait. Counting starts at the install line on the website ([Installing Fusion](install.md)), which installs the newest [release](https://github.com/adeelahmad/fusion.app/releases) (master as it is now) on a Mac (Apple silicon, macOS 13.4 or later) or Linux (x86-64, glibc 2.35 or newer). How it was in [v0.1.0](https://github.com/adeelahmad/fusion.app/releases/tag/v0.1.0) is under **Since v0.1.0**.

- Shared setup is counted once, as **blocks**: the base install, then each block a feature needs, then its own steps.
- Each cell reads **total (base + extra)**. `?` means at least one step was worked out from the code and docs but not run on a real machine. `n/a` means the feature can't be had on that system.
- The fewest steps are counted: the demo when it shows the feature, the install line on the Mac (by hand from the DMG without Terminal the Mac base is 12 steps), Fusion's own small AI model rather than a provider's key.
- Not counted: making accounts and keys at other services (listed under prerequisites), and labelling or answering, which you repeat as often as you like (counted once).
- The base and the blocks were worked out from the code (the release workflow, the desktop shell, the server's routes, the Makefile) and the docs. A feature's own steps follow its journey in the feature list and its user page; button names are as the docs give them. Nothing here was timed on a clean machine yet.

## In short

- 346 built features a person uses (7 more rows are build, CI or research work with nothing to set up; 4 are planned and not built yet).
- **Base install:** 4 steps on a Mac, 4 on Linux.
- **Median from nothing to a feature:** 10 steps on a Mac, 10 on Linux (v0.1.0: 15 and 13). Fewest: 4 and 4. Most: 26 and 26 (v0.1.0: 43 and 39).
- **No source build for anything on Linux any more:** the tarball has the sandbox, so the 20 features that needed Fusion built from source (15 steps instead of 4, and a long build) now need at most 3 more steps (KVM access, then a first download).
- **Compute plugins and AI need no setup:** the plugins are built into the release (14 steps fewer on a Mac), and AI features use Fusion's own small model when nothing is set up (6 steps and a key become one wait for a 1.1 GB download).

## The base install

| # | Mac (install line) | Linux (install line) | Linux from source (v0.1.0's way to the sandbox) |
|---|---|---|---|
| 1 | Open fusion.app.adeelahmad.net and copy the install line | Open fusion.app.adeelahmad.net and copy the install line | Open a terminal |
| 2 | Open Terminal (Cmd+Space, Terminal) | Open a terminal | `sudo apt-get install -y git curl build-essential cmake clang libclang-dev ffmpeg` |
| 3 | Paste `curl -fsSL https://fusion.app.adeelahmad.net/install.sh \| sh`, press Return | Paste `curl -fsSL https://fusion.app.adeelahmad.net/install.sh \| sh` (or `wget -qO- … \| sh`), press Return | Type your password |
| 4 | Wait while it downloads, checks and opens Fusion (the small starting window, then the app) (?) | Wait while it downloads, checks and opens the browser tab (the link's token signs it in) (?) | Install nvm (`curl -fsSL https://raw.githubusercontent.com/nvm-sh/nvm/master/install.sh \| bash`): the web app needs Node 20-22 and Ubuntu's is 18 |
| 5 |  |  | Open a new terminal |
| 6 |  |  | `nvm install 22` |
| 7 |  |  | `curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs \| sh -s -- -y` |
| 8 |  |  | `. ~/.cargo/env` |
| 9 |  |  | `git clone https://github.com/adeelahmad/fusion.app.git fusion && cd fusion` |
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
| A watched folder | 4 | 4 | Click **Add a folder** (Welcome screen or Capture › Watched folders); Type the folder's path; Click **Add** (watching starts by itself; a Mac may ask once to allow Documents, Desktop or Downloads); Wait: ffmpeg, the Whisper model (large-v3, 3.1 GB) and each step's models download, then the first files run | files of your own; about 4 GB free for models |
| An AI model (Fusion's own, or Settings › AI) | 1 | 1 | Wait for the first answer: Fusion's own model (Qwen2.5-1.5B, 1.1 GB) downloads once (?) | none for Fusion's own small model; a larger one is Settings › AI (6 steps and a provider's key, or Ollama) |
| An AI model, from the Set up AI button | 4 | 4 | Click **Set up AI** (shown wherever AI is needed); Pick the provider (a model is picked for you); Paste the API key; Click **Save** | a provider account and key (or Ollama on this computer: about 5 more steps to install it and pull a model) |
| Face recognition on | 4 | 4 | Open **People**; Open **Faces**; Turn **Face recognition** on; Wait for the backfill | none |
| The sandbox (microVM) | 1 | 3 | Wait, the first time, for the sandbox runtime and the tool's image to download (?)<br>Linux: `sudo usermod -aG kvm $USER` (where /dev/kvm is not already yours) (?); Log out and back in (?); Wait, the first time, for the sandbox runtime and the tool's image to download (?) | Mac: Apple silicon. Linux: KVM (most PCs have it; most cloud VMs don't) |
| Compute plugins (built in) | 0 | 0 |  | none: they come built into the release and show in Automate › Plugins |
| The Telegram bot | 12 | 12 | Open @BotFather in Telegram; Send `/newbot`; Type the bot's name; Type its username (ends in bot); Copy the token; Press Cmd+, (Ctrl+,); Find **Telegram**; Paste the token; Click **Save the token**; Click **Make a link**; Click **Open your bot and press Start**; Press **Start** in Telegram | a Telegram account |
| An email account (IMAP) | 7 | 7 | Press Cmd+, (Ctrl+,); Open **Email accounts**; Type the server; Type your address; Paste the app password; Click **Watch this inbox**; Wait for the first mail | an app password (Gmail, iCloud, Fastmail: about 5 steps at the provider). Microsoft 365 needs an OAuth2 token, which Fusion can't get for you yet |
| The MCP server, for an AI app on this computer | 7 | 7 | Press Cmd+, (Ctrl+,); Open **MCP and remote access**; Turn the MCP server on; Copy the token; In the AI app, open its MCP settings (?); Paste Fusion's address and token (?); Restart the AI app (?) | an MCP-capable AI app (Claude, Cursor, VS Code...) |
| Remote access (Cloudflare quick tunnel) and OAuth | 10 | 10 | Press Cmd+, (Ctrl+,); Open **MCP and remote access**; Turn the MCP server on; Click **Start** a quick tunnel; Copy the https address; In ChatGPT (or another app), add a connector (?); Paste the address (?); Click Create (?); Sign in when it asks (?); In Fusion, Settings › MCP: allow the app | an account at the remote AI app |
| The mesh, with one phone | 14 | 14 | Press Cmd+, (Ctrl+,); Open **Mesh**; Click **Add a phone** (turns the mesh on, shows one QR); Scan the QR with the phone's camera; Tap **Get Mobile Nebula**; Install it (0.8.1 or newer) (?); Tap **Download Fusion site** (iOS asks Download once) (?); Open Mobile Nebula, tap + (?); Tap **From file** (?); Pick fusion.yml (?); Type a name (Fusion); the import leaves it empty (?); Save (?); Turn the site on (?); Allow the VPN (?) | a phone; for use away from home, a forwarded UDP port (4242) |
| A second machine as a node | 9 | 9 | On this computer: `ssh-copy-id you@other-machine`; Type that machine's password; Press Cmd+, (Ctrl+,); Open **Nodes**; Click **Add a node**; Type its address; Type the SSH user; Click **Set it up**; Wait (copy or build, trust, first sync) | SSH to the other machine. The release build is copied (Linux needs glibc 2.35, Ubuntu 22.04+); otherwise Fusion builds there, which needs passwordless sudo |
| Label Studio | 5 | 5 | Open **Teach › Datasets**; Open a dataset; Click **Open in Label Studio** (top of the dataset); Wait (the first time: 355 MB image, about 1.5 GB unpacked); Label, then close the tab (Fusion signed you in, and brings the answers back) | about 2 GB free; the demo ships a dataset to open |
| OpenRefine | 6 | 6 | Open **Teach › Datasets**; Open a dataset; Open **Finish and use**; Click **Open in OpenRefine**; Wait (a Java image); Edit, then bring it back as a new draft | none |
| Screen capture | 6 | 6 | Press Cmd+,; Open **Screen capture**; Turn it on; Click Open System Settings when macOS asks (?); Turn Fusion on under Screen & System Audio Recording (?); Quit and reopen Fusion (?)<br>Linux: Log out (?); Pick an Xorg session at the login screen (capture uses x11grab, not Wayland) (?); Log in (?); Press Ctrl+,; Open **Screen capture**; Turn it on | Linux: an X11 session |
| A storage remote (rclone) | 7 | 7 | Press Cmd+, (Ctrl+,); Open **Storage**; Click **Set up a new remote**; Pick its kind; Type its account or key (?); Type its secret (?); Save | an account at a storage service (S3, Drive, B2, SFTP...) |

## Every feature

### Platform and core

| Feature | Mac steps | Linux steps | Prerequisites | Notes |
|---|---|---|---|---|
| Renamed pytts to Fusion, first step | 4 (4+0) ? | 4 (4+0) ? | None. | Nothing to do: it is how Fusion is named. |
| Rename, second step | 5 (4+1) ? | 5 (4+1) ? | None. | Own steps: Press Cmd+, (Ctrl+,) to see Settings.  |
| One binary | 4 (4+0) ? | 4 (4+0) ? | None. | Nothing to do: ffmpeg and models download by themselves on first use. |
| Sound read inside Fusion before ffmpeg is there | 4 (4+0) ? | 4 (4+0) ? | None. | Works as soon as a file is added. |
| Resources and catalogue extensions | 7 (4+3) ? | 7 (4+3) ? | Blocks: Demo data. | Own steps: Open a recording.  |
| Node roles | 8 (4+4) ? | 8 (4+4) ? | Blocks: Demo data. | Own steps: Open **Workflows**; Open a workflow (its nodes show their role).  |
| Exactly-once commits | 4 (4+0) ? | 4 (4+0) ? | None. | Nothing to do: always on. |
| Resource pages | 8 (4+4) ? | 8 (4+4) ? | Blocks: Demo data. | Own steps: Search; Click a result.  |
| Secrets in the OS store (Keychain, Credential Manager, Secret Service) | 5 (4+1) ? | 5 (4+1) ? | Blocks: An AI model (Fusion's own, or Settings › AI). none for Fusion's own small model; a larger one is Settings › AI (6 steps and a provider's key, or Ollama). | Happens when any key is saved. Linux needs a Secret Service (GNOME Keyring or KWallet) running (?); on a server without one secrets go to a file only you can read. |
| Settings in the native place | 4 (4+0) ? | 4 (4+0) ? | None. | Nothing to do. |
| rclone config encrypted, its password in the OS secret store | 11 (4+7) ? | 11 (4+7) ? | Blocks: A storage remote (rclone). an account at a storage service (S3, Drive, B2, SFTP...). |  |
| Memory limit | 4 (4+0) ? | 4 (4+0) ? | None. | On by default; change it in Settings › Memory (3 steps). |
| Fusion's metadata written into archived copies | 14 (4+10) ? | 14 (4+10) ? | Blocks: A storage remote (rclone). an account at a storage service (S3, Drive, B2, SFTP...). | Own steps: Open **Settings › Storage**; Pick the default store's remote; Click **Save**. Then nothing more: every copy gets the metadata. |
| Local storage limit | 17 (4+13) ? | 17 (4+13) ? | Blocks: A watched folder, A storage remote (rclone). files of your own; about 4 GB free for models; an account at a storage service (S3, Drive, B2, SFTP...). | Own steps: Set the storage limit; Save.  |
| Pins, streaming cache, datasets and fine-tuning files counted inside the storage limit | 16 (4+12) ? | 16 (4+12) ? | Blocks: A watched folder, A storage remote (rclone). files of your own; about 4 GB free for models; an account at a storage service (S3, Drive, B2, SFTP...). | Own steps: Open **Settings › Storage**.  |
| Streaming through rclone's VFS cache | 14 (4+10) ? | 14 (4+10) ? | Blocks: A storage remote (rclone). an account at a storage service (S3, Drive, B2, SFTP...). | Own steps: Add a folder on the remote (remote:path); Click Add; Play a recording.  |
| Watched folders | 8 (4+4) ? | 8 (4+4) ? | Blocks: A watched folder. files of your own; about 4 GB free for models. | Nothing more to do. |
| Sandbox (microsandbox VMs) on by default in the Mac build | 6 (4+2) ? | 8 (4+4) ? | Blocks: The sandbox (microVM). Mac: Apple silicon. Linux: KVM (most PCs have it; most cloud VMs don't). | Own steps: Open **Settings › Sandboxes**. The DMG's `fusion` is not on PATH, so `fusion sandbox check` needs the full path (/Applications/Fusion.app/Contents/MacOS/fusion) or the separate Mac tarball. |
| Sandboxes page | 6 (4+2) ? | 8 (4+4) ? | Blocks: The sandbox (microVM). Mac: Apple silicon. Linux: KVM (most PCs have it; most cloud VMs don't). | Own steps: Open **Settings › Sandboxes**.  |
| Mesh part 1 | 18 (4+14) ? | 18 (4+14) ? | Blocks: The mesh, with one phone. a phone; for use away from home, a forwarded UDP port (4242). | Not yet verified on real devices (docs/user/mesh.md). |
| Remote access | 14 (4+10) ? | 14 (4+10) ? | Blocks: Remote access (Cloudflare quick tunnel) and OAuth. an account at the remote AI app. | Quick tunnel needs no Cloudflare account; your own domain needs a Cloudflare tunnel token (more steps). |
| Open Fusion from anywhere | 13 (4+9) ? | 13 (4+9) ? | None. | Own steps: Press Cmd+, (Ctrl+,); Open **MCP and remote access**; Turn on **Open Fusion to the internet, with a sign-in**; Type a username; Click **Make one for me** and keep the password; Click **Save the sign-in**; Click **Get an address**; Open the address on the other device (?); Sign in (?). A quick tunnel needs no Cloudflare account. Google, GitHub or another provider needs your own domain and an OAuth client there (about 8 more steps). |
| Mesh part 2 | 18 (4+14) ? | 18 (4+14) ? | Blocks: The mesh, with one phone. a phone; for use away from home, a forwarded UDP port (4242). |  |
| Mesh part 3 (PR 132, 141) | 16 (4+12) ? | 16 (4+12) ? | Blocks: A second machine as a node. SSH to the other machine. The release build is copied (Linux needs glibc 2.35, Ubuntu 22.04+); otherwise Fusion builds there, which needs passwordless sudo. | Own steps: Press Cmd+, (Ctrl+,); Open **Mesh**; Turn on **Take part in the mesh**. Other Fusion machines join by themselves over the node link; no phone needed. |
| iPhone and iPad app with a keyboard, in Rust | 26 (4+22) ? | 26 (4+22) ? | Blocks: Remote access (Cloudflare quick tunnel) and OAuth. an account at the remote AI app. | Own steps: Add your Apple account in Xcode › Settings › Accounts (?); Connect the device and tap **Trust** (?); Turn on **Developer Mode** on it (?); Run `make iphone` (?); Wait for the build (?); Allow the app in Settings › General › VPN & Device Management (?); Open **Capture › Phone**; Click **Pair a device**; Scan the code with the device's camera (?); Tap the link (?); Add the Fusion keyboard in the device's Settings (?); Turn on **Allow Full Access** (?). Needs a Mac with Xcode and Fusion's source; a free Apple account is enough, renewed every 7 days with `make iphone`. |
| Your library on iPhone and iPad | 16 (4+12) ? | 16 (4+12) ? | Blocks: Remote access (Cloudflare quick tunnel) and OAuth. an account at the remote AI app. | Own steps: Open the app on the device; Tap **Library** (?). Once the app is on the device and paired (the row above). |
| On iPhone and iPad, a recording as on the computer | 16 (4+12) ? | 16 (4+12) ? | Blocks: Remote access (Cloudflare quick tunnel) and OAuth. an account at the remote AI app. | Own steps: Open a recording; Tap a line (?). Once the app is paired. |
| On iPhone and iPad, everything that waits for you | 15 (4+11) ? | 15 (4+11) ? | Blocks: Remote access (Cloudflare quick tunnel) and OAuth. an account at the remote AI app. | Own steps: Open **More › To review** (?). Once the app is paired. |
| On iPhone and iPad, people and library as on the computer | 16 (4+12) ? | 16 (4+12) ? | Blocks: Remote access (Cloudflare quick tunnel) and OAuth. an account at the remote AI app. | Own steps: Open **Library**; Tap **Collections**, **Homes** or **Tags** (?). Once the app is paired. |
| On iPhone and iPad, adding from anywhere | 16 (4+12) ? | 16 (4+12) ? | Blocks: Remote access (Cloudflare quick tunnel) and OAuth. an account at the remote AI app. | Own steps: In any app, tap **Share** (?); Pick **Fusion** (?). Once the app is paired. |
| On iPhone and iPad, your photos | 18 (4+14) ? | 18 (4+14) ? | Blocks: Remote access (Cloudflare quick tunnel) and OAuth. an account at the remote AI app. | Own steps: Open **More › Set up**; Tap **Send new photos by itself** (?); Allow your photos (?); Pick **All of them** or **Only new ones** (?). Once the app is paired. |
| Record on iPhone and iPad with or without a connection | 17 (4+13) ? | 17 (4+13) ? | Blocks: Remote access (Cloudflare quick tunnel) and OAuth. an account at the remote AI app. | Own steps: Open **Capture**; Tap **Record** (?); Tap **Stop and add** (?). Once the app is paired. |
| A page kept from Safari as you see it, also one only for you when you're signed in, and… | 16 (4+12) ? | 16 (4+12) ? | Blocks: Remote access (Cloudflare quick tunnel) and OAuth. an account at the remote AI app. | Own steps: On a page in Safari, tap **Share** (?); Pick **Fusion** (?). Once the app is paired. |
| On iPhone and iPad, everything you opened before while your computer is away | 14 (4+10) ? | 14 (4+10) ? | Blocks: Remote access (Cloudflare quick tunnel) and OAuth. an account at the remote AI app. | Nothing more to do once the app is paired. |
| On iPhone and iPad, Fusion from any other app | 16 (4+12) ? | 16 (4+12) ? | Blocks: Remote access (Cloudflare quick tunnel) and OAuth. an account at the remote AI app. | Own steps: Select words and tap **Share** (?); Pick **Search in Fusion** (?). Once the app is paired. |
| On iPhone and iPad, every other page of Fusion inside the app | 17 (4+13) ? | 17 (4+13) ? | Blocks: Remote access (Cloudflare quick tunnel) and OAuth. an account at the remote AI app. | Own steps: Open **More**; Tap a place, then a page (?); Sign in (once) (?). Once the app is paired, and the whole app is open through the tunnel (Open Fusion from anywhere). |
| Rewrite what you type with AI on the iPhone and iPad keyboard | 16 (4+12) ? | 16 (4+12) ? | Blocks: Remote access (Cloudflare quick tunnel) and OAuth. an account at the remote AI app. | Own steps: Tap the pencil on the Fusion keyboard (?); Tap **Use it** (?). Once the keyboard is on and paired. Needs a model for Ask: Fusion's own is enough. |
| Dictate with the iPhone and iPad keyboard | 7 (4+3) ? | 7 (4+3) ? | None. | Own steps: Tap the microphone on the Fusion keyboard (?); Swipe back to your app and talk (?); Tap **Done** (?). Once the keyboard is on. iOS asks once if Fusion may use the microphone. Languages the device doesn't hear need the pairing. |
| Smart suggestions on the iPhone and iPad keyboard, worked out on the device | 6 (4+2) ? | 6 (4+2) ? | None. | Own steps: Type a sum on the Fusion keyboard (?); Tap the result (?). Once the keyboard is on. |
| On iPhone and iPad, words your archive suggests for the dictionary, what you copied on… | 16 (4+12) ? | 16 (4+12) ? | Blocks: Remote access (Cloudflare quick tunnel) and OAuth. an account at the remote AI app. | Own steps: Open **More › Suggested words** (?); Tap **Add** (?). Once the app is paired. |
| Talk with Fusion on iPhone and iPad | 17 (4+13) ? | 17 (4+13) ? | Blocks: Remote access (Cloudflare quick tunnel) and OAuth. an account at the remote AI app. | Own steps: Tap the microphone at the top (?); Allow the microphone and speech recognition (?); Ask your question (?). Once the app is paired. |
| Siri, Shortcuts and links on iPhone and iPad | 16 (4+12) ? | 16 (4+12) ? | Blocks: Remote access (Cloudflare quick tunnel) and OAuth. an account at the remote AI app. | Own steps: Say "Ask Fusion" (?); Say your question (?). Once the app is on the device and paired; Siri knows the phrases with no setting up. |
| Fusion outside its app on iPhone, iPad and Watch | 18 (4+14) ? | 18 (4+14) ? | Blocks: Remote access (Cloudflare quick tunnel) and OAuth. an account at the remote AI app. | Own steps: Open **More › Set up › On this device** (?); Turn on **Tell me what waits and what's due** (?); Allow notices (?); Add the To-dos widget to the Home Screen (?). Once the app is on the device and paired. Search, Control Center choices and Handoff need nothing more. |
| Apple Watch app | 17 (4+13) ? | 17 (4+13) ? | Blocks: Remote access (Cloudflare quick tunnel) and OAuth. an account at the remote AI app. | Own steps: Open the Watch app on the iPhone (?); Press **Install** beside Fusion (?); Open Fusion on the Watch (?). Once the app is on the iPhone and paired. The Watch app is put on only by `make iphone WATCH=1`. |
| Rented machine pools | 17 (4+13) ? | 17 (4+13) ? | Blocks: Compute plugins (built in). none: they come built into the release and show in Automate › Plugins. | Own steps: Press Cmd+, (Ctrl+,); Open **Plugins › AWS**; Paste the access key id; Paste the secret; Type the image (AMI id) (?); Type the security group (?); Type the price an hour (?); Save; Open **Sandboxes › Rented machines**; Click **Add a pool**; Click **Save**; Run a sandbox on the pool (?); Approve the start (?). Making the security group and picking the image happen in AWS's console (about 8 more steps there). Tried with a pretend provider only. |
| Whisper on another machine's GPU | 24 (4+20) ? | 24 (4+20) ? | Blocks: A watched folder, Compute plugins (built in). files of your own; about 4 GB free for models; none: they come built into the release and show in Automate › Plugins. | Own steps: Press Cmd+, (Ctrl+,); Open **Plugins › Lambda**; Paste the API key; Type the SSH key name; Turn on **Let the instance end itself**; Type the firewall ruleset id (?); Save; Open **Sandboxes › Rented machines**; Click **Add a pool**; Pick **lambda** as the plugin; Paste the build address and its SHA-256 (?); Click **Save**; Open a flow and its **Transcribe (whisper)** node; Set **Run on** to the pool; Click **Run**; Approve the start (?). With a GPU node of your own: only the last four, without the approval. Making the CUDA build (make linux-gpu), putting it online and the firewall ruleset are more steps. Tried with pretend machines only. |
| Namespaces (Work, Home and more) | 8 (4+4) ? | 8 (4+4) ? | None. | Own steps: Open the namespace switcher; Click **New**; Type a name; Click **Create**.  |
| Homes, the PARA way | 9 (4+5) ? | 9 (4+5) ? | Blocks: Demo data. | Own steps: Open **Library › Homes**; Open **Needs a home**; Pick a home for one.  |
| Files | 6 (4+2) ? | 6 (4+2) ? | None. | Own steps: Open **Library › Files**; Drop a file or a folder on the page.  |
| Share a file or folder with a link | 8 (4+4) ? | 8 (4+4) ? | None. | Own steps: Open **Library › Files**; Press **⋯** beside a file; Click **Share with a link…**; Click **Make a link**. With no way in from outside yet, it offers a Cloudflare address, which needs no account. |
| Keep files on your iPhone or iPad and open them with your computer off or no signal | 17 (4+13) ? | 17 (4+13) ? | Blocks: Remote access (Cloudflare quick tunnel) and OAuth. an account at the remote AI app. | Own steps: Open **Files** (?); Tap **⋯** beside a file (?); Tap **Keep on this device** (?). Once the app is paired. |
| Collections of anything | 10 (4+6) ? | 10 (4+6) ? | Blocks: Demo data. | Own steps: Open **Library › Collections**; Open a collection; Click **Add**; Pick a file.  |
| Everything there is to do, collected for the open namespace and shown on Home and To-dos | 8 (4+4) ? | 8 (4+4) ? | Blocks: Demo data. | Own steps: Open **Home**; Press **Add** beside a suggestion under **To do**. Checkboxes in your notes are there by themselves. Calls and email need Catch up to know which voice is yours. |
| To-dos in your projects and areas | 7 (4+3) ? | 7 (4+3) ? | None. | Own steps: Open **Library › To-dos**; Type what there is to do; Press Enter.  |
| Kinds of things (the ontology) | 9 (4+5) ? | 9 (4+5) ? | Blocks: Demo data. | Own steps: Open **Library › Kinds**; Open **Needs a kind**; Pick a kind for one.  |
| AI guesses for homes and kinds (Ask AI to guess, and once a day by itself; nothing filed… | 11 (4+7) ? | 11 (4+7) ? | Blocks: Demo data, An AI model (Fusion's own, or Settings › AI). none for Fusion's own small model; a larger one is Settings › AI (6 steps and a provider's key, or Ollama). | Own steps: Open **Library › Homes**; Click **Ask AI to guess**; Wait; Press **File** on a guess.  |
| Accessible app, website and docs (WCAG 2.2 AA) | 4 (4+0) ? | 4 (4+0) ? | None. | Nothing to do. Text size: Appearance › Text size. |
| A stopping server waits at most 10 s for open connections | 4 (4+0) ? | 4 (4+0) ? | None. | Nothing to do. |
| Stable Mac signing (the Keychain asks once, not every build) and the web app built with a… | 4 (4+0) ? | 4 (4+0) ? | None. | Only for builds made on the Mac (`make signing` once); the DMG is ad-hoc signed. |
| One box for everything (Cmd+K, a button on every page, Quick Search on the Mac) | 7 (4+3) ? | 7 (4+3) ? | None. | Own steps: Press **Cmd+K**; Type what you want; Press Enter.  |
| Places by what you do | 4 (4+0) ? | 4 (4+0) ? | None. | Nothing to do. |
| Pages that showed errors for nothing fixed, after a sweep of every page | 4 (4+0) ? | 4 (4+0) ? | None. | Nothing to do. |
| Add a Linux GPU machine from the Mac | 15 (4+11) ? | 15 (4+11) ? | Blocks: A second machine as a node. SSH to the other machine. The release build is copied (Linux needs glibc 2.35, Ubuntu 22.04+); otherwise Fusion builds there, which needs passwordless sudo. | Own steps: Set **Device** to CUDA (NVIDIA); Wait for the build on the node (about 15 min) (?). With CUDA Fusion builds on the node. Without it, the newest release at adeelahmad/fusion.app (pre-releases included) is copied instead: no build, no sudo; it needs glibc 2.35 (Ubuntu 22.04+). |
| Datasets page redesign | 8 (4+4) ? | 8 (4+4) ? | Blocks: Demo data. | Own steps: Open **Teach › Datasets**; Open a dataset.  |
| Topic passages show their real text and source (not the topic's name) | 8 (4+4) ? | 8 (4+4) ? | Blocks: Demo data. | Own steps: Open **Teach › Topics**; Open a topic.  |
| Long actions run in the background | 4 (4+0) ? | 4 (4+0) ? | None. | Nothing to do: any long action shows in **Jobs**. |
| Change what Fusion found about a file as properties, and add your own, as in Logseq | 10 (4+6) ? | 10 (4+6) ? | Blocks: Demo data. | Own steps: Open a file's page; Press a value under **About it**; Type yours; Press Return.  |
| Leftover copies in your storage found and deleted when you say so | 18 (4+14) ? | 18 (4+14) ? | Blocks: A watched folder, A storage remote (rclone). files of your own; about 4 GB free for models; an account at a storage service (S3, Drive, B2, SFTP...). | Own steps: Press **Find leftover copies**; Press **Delete**; Confirm.  |
| Built-in demo | 6 (4+2) ? | 6 (4+2) ? | Blocks: Demo data. |  |
| Mac DMG with the fusion program inside Fusion.app, built and attached to a GitHub release… | 4 (4+0) ? | n/a | None. | This is the Mac base install. |
| One-line install and update for Mac and Linux (site/install.sh) | 4 (4+0) ? | 4 (4+0) ? | None. | This is the base install (docs/install.md). |
| Homebrew tap in the fusion.app repository | 4 (4+0) ? | 4 (4+0) ? | None. | Another way to the base install, for people who have Homebrew (2 commands then a wait). |
| Models page (docs/models.md) | 4 (4+0) ? | 4 (4+0) ? | None. | A docs page; `fusion doctor` lists the same (needs the full path on a DMG install). |
| Work spread over nodes | 17 (4+13) ? | 17 (4+13) ? | Blocks: A watched folder, A second machine as a node. files of your own; about 4 GB free for models; SSH to the other machine. The release build is copied (Linux needs glibc 2.35, Ubuntu 22.04+); otherwise Fusion builds there, which needs passwordless sudo. |  |
| Nodes carry on while your Mac is away | 17 (4+13) ? | 17 (4+13) ? | Blocks: A watched folder, A second machine as a node. files of your own; about 4 GB free for models; SSH to the other machine. The release build is copied (Linux needs glibc 2.35, Ubuntu 22.04+); otherwise Fusion builds there, which needs passwordless sudo. | Nothing more to do once the node is added. |
| Work shared over your own machines, and a pool's as the queue grows | 6 (4+2) ? | 6 (4+2) ? | None. | Own steps: Open a workflow with a **Transcribe (whisper)** node; Set **Run on** to **This computer and my other machines** (?). Needs a second machine added in **Settings › Your machines**. |
| IPv6 addresses inside the mesh | 7 (4+3) ? | 7 (4+3) ? | None. | Own steps: Open **Settings › Mesh**; Turn the mesh on (?); Turn on **IPv6 addresses inside the mesh too**. Each phone or laptop then needs its certificate renewed. |
| Anonymous usage statistics, only if you say yes | 5 (4+1) ? | 5 (4+1) ? | None. | Own steps: Click **Send anonymous statistics** on the first-run banner. Off by default; Settings › Privacy or `fusion usage-stats on\|off` changes it. |
| What you use | 5 (4+1) ? | 5 (4+1) ? | None. | Own steps: Open **Settings › What you use**. Nothing to set up; it counts by itself, on your computer only. |
| Docs site on MkDocs Material at /docs | 5 (4+1) ? | 5 (4+1) ? | None. | Own steps: Open fusion.app.adeelahmad.net/docs. Nothing to install: the docs are on the website. |
| Suits the computer it starts on, for free | 8 (4+4) ? | 8 (4+4) ? | Blocks: A watched folder. files of your own; about 4 GB free for models. | Nothing to set: Fusion picks it on its first start. |
| Windows download | n/a | n/a | None. | Windows only: open PowerShell, paste the line, press Return (3 steps). |
| Live monitoring | 5 (4+1) ? | 5 (4+1) ? | None. | Own steps: Open **Settings › Monitor** (or click the bars top right). Another machine's charts need it added as a node first. |
| To review | 5 (4+1) ? | 5 (4+1) ? | None. | Own steps: Open **Home › To review**. Nothing to set up. |
| Capture | 6 (4+2) ? | 6 (4+2) ? | None. | Own steps: Open **Capture**; Press **Record**. The browser asks once for the microphone. |
| All features on one page | 5 (4+1) ? | 5 (4+1) ? | None. | Own steps: Click **All** at the foot of the bar.  |

### Workflows and canvas

| Feature | Mac steps | Linux steps | Prerequisites | Notes |
|---|---|---|---|---|
| Flow engine in the app | 8 (4+4) ? | 8 (4+4) ? | Blocks: A watched folder. files of your own; about 4 GB free for models. | Nothing more to do: every run uses it. |
| Transcription shown as the built-in default flow | 8 (4+4) ? | 8 (4+4) ? | Blocks: A watched folder. files of your own; about 4 GB free for models. |  |
| Canvas | 9 (4+5) ? | 9 (4+5) ? | Blocks: Demo data. | Own steps: Open **Workflows**; Open a workflow; Click **Dry run**.  |
| Pause and resume | 6 (4+2) ? | 6 (4+2) ? | None. | Own steps: Click **Pause** beside the search box; Choose to stop now or finish first. Click **Resume** to carry on. |
| Slows down and waits by itself when the computer is busy | 4 (4+0) ? | 4 (4+0) ? | None. | Nothing to do: it's on. The switch is in **Settings › Speed and memory**. |
| Model and web steps | 14 (4+10) ? | 14 (4+10) ? | Blocks: Demo data, An AI model (Fusion's own, or Settings › AI). none for Fusion's own small model; a larger one is Settings › AI (6 steps and a provider's key, or Ollama). | Own steps: Open **Workflows**; Copy a workflow; Drag in a Prompt node; Connect it; Type the prompt; Save; Click **Run**.  |
| Rivet-style run visualizer | 9 (4+5) ? | 9 (4+5) ? | Blocks: Demo data. | Own steps: Open **Workflows**; Open a run; Click a file.  |
| Workflow engine status and limits on the System page | 5 (4+1) ? | 5 (4+1) ? | None. | Own steps: Open **Settings › Queue and logs**.  |
| Atomic audio nodes | 11 (4+7) ? | 11 (4+7) ? | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Open **Workflows**; Open `transcription-steps`; Click **Run**.  |
| Control flow | 12 (4+8) ? | 12 (4+8) ? | Blocks: Demo data. | Own steps: Open **Workflows**; Copy a workflow; Drag in an If node; Connect it; Save; Click **Run**.  |
| Run a program (exec.cli) | 14 (4+10) ? | 16 (4+12) ? | Blocks: Demo data, The sandbox (microVM). Mac: Apple silicon. Linux: KVM (most PCs have it; most cloud VMs don't). | Own steps: Open **Workflows**; Copy a workflow; Drag in **Run a command**; Type the command; Connect it; Save; Click **Run**.  |
| More small nodes (PR 88) | 12 (4+8) ? | 12 (4+8) ? | Blocks: Demo data. | Own steps: Open **Workflows**; Copy a workflow; Drag in the node; Connect it; Save; Click **Run**.  |
| Body pose (ViTPose), where people look (MobileGaze), Segment Anything cut-outs (SlimSAM) | 11 (4+7) ? | 11 (4+7) ? | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Open **Workflows**; Open `bodies-and-gaze`; Click **Run**. Folder of pictures; models (vitpose, gaze, slimsam) download in the wait. |
| Live | 7 (4+3) ? | 7 (4+3) ? | None. | Own steps: Open **Capture › Live**; Pick what to look for; Click **Turn on the camera**. The browser asks for the camera once; each model (4 to 40 MB) downloads the first time. |
| Check | 6 (4+2) ? | 6 (4+2) ? | None. | Own steps: Open **Check**; Paste a text. The model for texts (678 MB) downloads the first time, and EmbeddingGemma for pictures and sounds. |
| Gemma 4 on this computer | 7 (4+3) ? | 7 (4+3) ? | None. | Own steps: Open **Settings › AI**; Click **Use Gemma 4**; Save. 3.4 GB, downloaded once with the first answer; about 5 GB of free memory. |
| Hands, face mesh, 3D bodies and 521 sounds (MediaPipe) on this computer | 11 (4+7) ? | 11 (4+7) ? | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Open **Workflows**; Open `picture-detail`; Click **Run**. Folder of pictures; Google's small models download in the wait. |
| Cut-outs | 12 (4+8) ? | 12 (4+8) ? | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Open a picture; Click **Cut out**; Draw over the thing; Click **Save as PNG**. Its model (31 MB) downloads the first time. |
| Proofread and Summarise with no AI set up (Google's 200M models, English), word by word… | 7 (4+3) ? | 7 (4+3) ? | None. | Own steps: Open **Make › Proofread or shorten**; Paste a text; Click **Proofread it**. English; 118 MB each, downloaded on first use. Other languages use the model in Settings › AI. The same steps are on the canvas. |
| Search everything by meaning at once | 12 (4+8) ? | 12 (4+8) ? | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Open **Library › Recordings**; Pick **Everything, by meaning**; Click **Read my pictures, videos and sounds**; Type a sentence. The parts of EmbeddingGemma 2 that see and hear download the first time. |
| Decisions without a chat model | 15 (4+11) ? | 15 (4+11) ? | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Open **Workflows**; Copy a workflow; Drag in **Yes or no**; Write the statement; Connect it; Save; Click **Run**. Laya (678 MB) downloads on first use. |
| Read aloud | 14 (4+10) ? | 14 (4+10) ? | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Open **Workflows**; Copy a workflow; Drag in **Read aloud**; Connect it; Save; Click **Run**. The voice (125 to 160 MB for a language) downloads on first use. |
| Transcribe with Parakeet | 14 (4+10) ? | 14 (4+10) ? | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Open **Workflows**; Copy a workflow; Drag in **Transcribe (Parakeet)**; Connect it to **Decode**; Save; Click **Run**. Parakeet (670 MB) downloads on first use. |
| Sound search (CLAP) | 11 (4+7) ? | 11 (4+7) ? | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Open **Library › Recordings**; Pick **Moments**; Type a sound (applause). CLAP (160 MB) downloads on first use. |
| Loop nodes | 13 (4+9) ? | 13 (4+9) ? | Blocks: Demo data. | Own steps: Open **Workflows**; Copy a workflow; Drag in **For each**; Pick its body flow; Connect it; Save; Click **Run**.  |
| State machines | 12 (4+8) ? | 12 (4+8) ? | Blocks: Demo data. | Own steps: Open **Workflows**; Copy a workflow; Drag in **State machine**; Paste the definition; Save; Click **Run**.  |
| Workflows page | 7 (4+3) ? | 7 (4+3) ? | Blocks: Demo data. | Own steps: Open **Workflows**.  |
| Webhooks | 11 (4+7) ? | 11 (4+7) ? | Blocks: Demo data. | Own steps: Open **Workflows › Webhooks**; Click **New webhook**; Pick the workflow; Copy its URL; Call it (curl). From outside this computer: add the tunnel block. |
| Inngest-style flow control | 10 (4+6) ? | 10 (4+6) ? | Blocks: Demo data. | Own steps: Open **Workflows**; Open a workflow's settings; Set concurrency or a trigger; Save.  |
| Traces, step logs, Dashboard, Events and a run timeline | 8 (4+4) ? | 8 (4+4) ? | Blocks: Demo data. | Own steps: Open **Workflows**; Open a run.  |
| Shadow runs, A/B variants, scores and the Compare tab | 11 (4+7) ? | 11 (4+7) ? | Blocks: Demo data. | Own steps: Open **Workflows**; Open a workflow; Add a variant; Save; Open **Compare**.  |
| Heard events at GET /api/events/heard | 5 (4+1) ? | 5 (4+1) ? | None. | Own steps: `curl` the route with the token. For agents. |
| Human approval node (flow.approve) | 14 (4+10) ? | 14 (4+10) ? | Blocks: Demo data. | Own steps: Open **Workflows**; Copy a workflow; Drag in **Approve**; Connect it; Save; Click **Run**; Open **Automate › Waiting for you**; Click **Approve**. Telegram buttons: add the Telegram block. |
| AI agent node (agent.run) | 14 (4+10) ? | 16 (4+12) ? | Blocks: Demo data, An AI model, from the Set up AI button, The sandbox (microVM). a provider account and key (or Ollama on this computer: about 5 more steps to install it and pull a model); Mac: Apple silicon. Linux: KVM (most PCs have it; most cloud VMs don't). | Own steps: Open **Workflows**; Click **Run…** on **Ask an AI agent**; Click **Run**. Without the sandbox (or KVM on Linux) the agent still runs, without its shell tool. Your own workflow around the node: copy one, drag in **AI agent**, type its objective, save (4 more). |
| Ask an AI agent | 14 (4+10) ? | 16 (4+12) ? | Blocks: Demo data, An AI model, from the Set up AI button, The sandbox (microVM). a provider account and key (or Ollama on this computer: about 5 more steps to install it and pull a model); Mac: Apple silicon. Linux: KVM (most PCs have it; most cloud VMs don't). | Own steps: Open **Workflows**; Click **Run…** on **Ask an AI agent**; Click **Run**. Without the sandbox the agent runs without its shell tool. |
| Model as judge (llm.judge) and the 'Entities, judged, doubtful ones to an agent' flow | 10 (4+6) ? | 10 (4+6) ? | Blocks: Demo data, An AI model (Fusion's own, or Settings › AI). none for Fusion's own small model; a larger one is Settings › AI (6 steps and a provider's key, or Ollama). | Own steps: Open **Workflows**; Open 'Entities, judged'; Click **Run**.  |
| AI spend ledger and budgets | 11 (4+7) ? | 11 (4+7) ? | Blocks: Demo data, An AI model (Fusion's own, or Settings › AI). none for Fusion's own small model; a larger one is Settings › AI (6 steps and a provider's key, or Ollama). | Own steps: Press Cmd+, (Ctrl+,); Open **AI budgets**; Set a monthly budget; Save.  |
| Webhooks | 11 (4+7) ? | 11 (4+7) ? | Blocks: Demo data. | Own steps: Open **Workflows**; Open a workflow with a webhook; Click its **Webhook** trigger; Type how many a minute; Save.  |
| Approvals that need several people, and answering from a desktop notification | 13 (4+9) ? | 13 (4+9) ? | Blocks: Demo data. | Own steps: Open **Workflows**; Copy a workflow; Drag in **Approve**; Type how many must approve; Save; Click **Run**; Press **Approve** on the notification (?). The notification's buttons need the desktop app. |
| Conditions and an agent's tools picked from lists on the canvas | 11 (4+7) ? | 11 (4+7) ? | Blocks: Demo data. | Own steps: Open **Workflows**; Copy a workflow; Click an **If / else** or an agent node; Pick from the lists; Save.  |
| Costs as one layer | 9 (4+5) ? | 9 (4+5) ? | Blocks: Demo data. | Own steps: Press Cmd+, (Ctrl+,); Open **Costs**; Click **Yes** on what waits. Something must ask first: a training run or a rented machine (their own blocks). |
| Cheap model for bulk work | 11 (4+7) ? | 11 (4+7) ? | Blocks: Demo data. | Own steps: Press Cmd+, (Ctrl+,); Open **AI**; Turn on **Use a cheap model for bulk work**; Paste the DeepSeek API key; Click **Save**. Local instead: pick Ollama and type a model you pulled (Ollama install + pull are 2 more, no key). |

### Plugins and sandbox

| Feature | Mac steps | Linux steps | Prerequisites | Notes |
|---|---|---|---|---|
| WebAssembly plugins in the binary (wasmtime), opt-in programs, plugin secrets, fusion… | 5 (4+1) ? | 5 (4+1) ? | None. | Own steps: `fusion plugin list`. The DMG's `fusion` needs its full path. |
| Plugins call out through the host, hooks as flows, install from an index with approval,… | 8 (4+4) ? | 8 (4+4) ? | None. | Own steps: Press Cmd+, (Ctrl+,); Open **Plugins**; Pick one from the index; Approve it.  |
| Nodes that wrap any API, program or MCP tool with no code | 7 (4+3) ? | 7 (4+3) ? | None. | Own steps: Write a plugin.yml with an http, cli or mcp node; `fusion plugin link <folder>`; Quit Fusion and open it again. A cli node, or an mcp node that starts a program, also needs **Automate › Plugins › Allow programs** (1 more). |
| Marketplace | 8 (4+4) ? | 8 (4+4) ? | None. | Own steps: Open **Automate › Marketplace**; Click **Install**; Click **Install** again to approve (?); Quit Fusion and open it again (?). Publishing needs a GitHub sign-in once: `gh auth login`, or paste a token on the Marketplace page (1 more). |
| AWS steps for workflows | 18 (4+14) ? | 18 (4+14) ? | Blocks: A watched folder, Compute plugins (built in). files of your own; about 4 GB free for models; none: they come built into the release and show in Automate › Plugins. | Own steps: Press Cmd+, (Ctrl+,); Open **Plugins › AWS**; Paste the access key id; Paste the secret; Save; Open **Workflows**; Click **New** (?); Add **Put in S3** (?); Type the bucket (?); Run it on a file (?). Tried against an AWS emulator only. A role to assume or a region other than us-east-1 is one more step each. |
| Python node | 13 (4+9) ? | 13 (4+9) ? | Blocks: Demo data. | Own steps: Open **Workflows**; Copy a workflow; Drag in **Python**; Type the code; Approve the code; Save; Click **Run**. CPython for WASI downloads once, pinned. |
| microsandbox VMs for tools (Label Studio, OpenRefine, Run a program, chat shell, agent… | 6 (4+2) ? | 8 (4+4) ? | Blocks: The sandbox (microVM). Mac: Apple silicon. Linux: KVM (most PCs have it; most cloud VMs don't). | Own steps: Open **Settings › Sandboxes**.  |
| Functions | 12 (4+8) ? | 14 (4+10) ? | Blocks: The sandbox (microVM). Mac: Apple silicon. Linux: KVM (most PCs have it; most cloud VMs don't). | Own steps: Open **Automate › Functions**; Click **New function**; Type a name; Pick a runtime; Click **Make it**; Click **Run**; Wait, the first time, for the runtime's image (a few hundred MB) (?).  |
| Function layers | 12 (4+8) ? | 14 (4+10) ? | Blocks: The sandbox (microVM). Mac: Apple silicon. Linux: KVM (most PCs have it; most cloud VMs don't). | Own steps: Open **Automate › Functions**; Click **New layer**; Type a name; Pick its .zip; Click **Make it**; Type the layer's name under **Layers** of a function; Click **Save**. After a function exists (the row above). |
| Function invoke address | 10 (4+6) ? | 12 (4+8) ? | Blocks: The sandbox (microVM). Mac: Apple silicon. Linux: KVM (most PCs have it; most cloud VMs don't). | Own steps: Open **Automate › Functions**; Click **New invoke key**; Click **Make it**; Copy the secret; Run `aws lambda invoke --endpoint-url ...` on the calling machine. After a function exists; a machine on another network needs the mesh or Fusion's API listening there. |
| Plugin screens and themes in sandboxed frames, scoped API tokens, OS sandbox for… | 10 (4+6) ? | 10 (4+6) ? | Blocks: Demo data. | Own steps: Open **Automate › Plugins**; Install a plugin; Allow it (?); Open its page.  |
| Python node | 14 (4+10) ? | 14 (4+10) ? | Blocks: Demo data. | Own steps: Open **Workflows**; Copy a workflow; Drag in **Python**; Type the sites and packages (?); Type the code; Approve the code; Save; Click **Run**.  |

### Chat (Ask)

| Feature | Mac steps | Linux steps | Prerequisites | Notes |
|---|---|---|---|---|
| Whole answers, continue where it stopped, auto-compaction, attachments, per-chat folders | 10 (4+6) ? | 10 (4+6) ? | Blocks: Demo data, An AI model (Fusion's own, or Settings › AI). none for Fusion's own small model; a larger one is Settings › AI (6 steps and a provider's key, or Ollama). | Own steps: Open **Home › Ask**; Type a question; Press Return.  |
| Ask with Quick or Deep research (steps and minutes you set), Build a collection, and Also… | 12 (4+8) ? | 12 (4+8) ? | Blocks: Demo data, An AI model (Fusion's own, or Settings › AI). none for Fusion's own small model; a larger one is Settings › AI (6 steps and a provider's key, or Ollama). | Own steps: Open **Home › Ask**; Pick **Deep research**; Type a question; Press Return; Wait.  |
| Several models in Ask | 11 (4+7) ? | 11 (4+7) ? | Blocks: Demo data, An AI model (Fusion's own, or Settings › AI). none for Fusion's own small model; a larger one is Settings › AI (6 steps and a provider's key, or Ollama). | Own steps: Open **Home › Ask**; Open **Sources and models**; Add a second model; Save. A local second model needs Ollama (install + pull). |
| A shell per conversation in a microVM, Fusion's tools as commands | 11 (4+7) ? | 13 (4+9) ? | Blocks: Demo data, An AI model (Fusion's own, or Settings › AI), The sandbox (microVM). none for Fusion's own small model; a larger one is Settings › AI (6 steps and a provider's key, or Ollama); Mac: Apple silicon. Linux: KVM (most PCs have it; most cloud VMs don't). | Own steps: Open **Home › Ask**; Turn the shell on for the chat (?); Ask for something that needs it.  |
| Ask searches documents, emails and on-screen text by meaning too, citing pages | 12 (4+8) ? | 12 (4+8) ? | Blocks: A watched folder, An AI model (Fusion's own, or Settings › AI). files of your own; about 4 GB free for models; none for Fusion's own small model; a larger one is Settings › AI (6 steps and a provider's key, or Ollama). | Own steps: Open **Home › Ask**; Type a question; Press Return. A folder with documents. |
| Search by meaning on Google's EmbeddingGemma 2 (local, the default), an index per… | 8 (4+4) ? | 8 (4+4) ? | Blocks: A watched folder. files of your own; about 4 GB free for models. | Nothing to do: it downloads once (350 MB) and indexes in the background. Another index: **Settings › Ask › Search by meaning › Use for search** (2 steps). |
| Everything a chat changed in one list, with Undo on each and Undo all | 11 (4+7) ? | 11 (4+7) ? | Blocks: Demo data, An AI model (Fusion's own, or Settings › AI). none for Fusion's own small model; a larger one is Settings › AI (6 steps and a provider's key, or Ollama). | Own steps: Open **Home › Ask**; Ask it to change something; Click **Changes**; Click **Undo**.  |
| Export Ask conversations | 12 (4+8) ? | 12 (4+8) ? | Blocks: Demo data, An AI model (Fusion's own, or Settings › AI). none for Fusion's own small model; a larger one is Settings › AI (6 steps and a provider's key, or Ollama). | Own steps: Open **Home › Ask**; Ask a question; Click **Export**; Pick a format; Click **Export**. Several at once: **Select** in the history, tick them (2 more). |
| Make a collection from conversations | 11 (4+7) ? | 11 (4+7) ? | Blocks: Demo data, An AI model (Fusion's own, or Settings › AI). none for Fusion's own small model; a larger one is Settings › AI (6 steps and a provider's key, or Ollama). | Own steps: Open **Home › Ask**; Ask a question; Click **Make a collection**; Click **Create**.  |
| Voice chat | 8 (4+4) ? | 8 (4+4) ? | None. | Own steps: Open **Ask**; Hold **Talk** and speak; Let go; Allow the microphone (once). Needs a speech model (Settings › Speech to text › Model) and an AI model for the answer. |
| Assistant on every page | 10 (4+6) ? | 10 (4+6) ? | Blocks: Demo data, An AI model (Fusion's own, or Settings › AI). none for Fusion's own small model; a larger one is Settings › AI (6 steps and a provider's key, or Ollama). | Own steps: Press **✦ Assistant** (⌘I); Type what you want; Press Return. It asks before steps your mode doesn't allow: Settings › Assistant. |
| Do anything in the app by asking in the Ask chat | 7 (4+3) ? | 7 (4+3) ? | None. | Own steps: Open **Ask**; Type what you want done; Press Return. With no AI set up, Fusion's own small model downloads once on the first question. |
| Assistant permission modes | 6 (4+2) ? | 6 (4+2) ? | None. | Own steps: Open **Settings › Assistant**; Pick a mode.  |

### Audio (the original app, kept)

| Feature | Mac steps | Linux steps | Prerequisites | Notes |
|---|---|---|---|---|
| Transcription with whisper.cpp | 8 (4+4) ? | 8 (4+4) ? | Blocks: A watched folder. files of your own; about 4 GB free for models. | The default model is 3.1 GB; `turbo` (1.6 GB) is faster. Without a graphics card a new install picks `light` (0.7 GB) by itself. |
| Same-named speakers become one person, plus Merge and Unmerge people | 9 (4+5) ? | 9 (4+5) ? | Blocks: Demo data. | Own steps: Open **People**; Pick two; Click **Merge**.  |
| No more '0 transcribed' notifications | 4 (4+0) ? | 4 (4+0) ? | None. | Nothing to do. |
| Sound repair before transcribing | 11 (4+7) ? | 11 (4+7) ? | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Open the folder's settings (Edit); Pick the repair steps; Save.  |
| Speakers | 10 (4+6) ? | 10 (4+6) ? | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Open a recording; Name a speaker.  |
| Music or talk, reuse parts heard before, garbled-line repair, translation, sentiment and… | 8 (4+4) ? | 8 (4+4) ? | Blocks: A watched folder. files of your own; about 4 GB free for models. | Translation and garbled-line repair with AI need the AI block. |
| Restore the sound of a whole file (audio.restore_file) to a 48 kHz FLAC | 11 (4+7) ? | 11 (4+7) ? | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Open a recording; Open **⋯**; Click **Restore the sound**.  |
| Waveform player with people at their timecodes (their face, else a letter), under the… | 8 (4+4) ? | 8 (4+4) ? | Blocks: Demo data. | Own steps: Open a recording; Press Play.  |
| A floating player | 9 (4+5) ? | 9 (4+5) ? | Blocks: Demo data. | Own steps: Open a recording; Press **Play**; Open **Home**.  |
| Media keys and Now Playing | 9 (4+5) ? | 9 (4+5) ? | Blocks: Demo data. | Own steps: Open **Library**; Press **Play** on a recording; Press the keyboard's play key.  |
| A two-channel call as text with who said what, taken from the channel, not guessed from… | 10 (4+6) ? | 10 (4+6) ? | Blocks: Demo data. | Own steps: Open a call; Click **Make a copy**; Click **As text, by the two sides of a call**; Click **Create**. Shown for recordings with two channels. |
| Loudness as broadcasters measure it, with the stretches much louder than the rest | 10 (4+6) ? | 10 (4+6) ? | Blocks: Demo data. | Own steps: Open **Automate**; Open **Recording: how loud it is**; Click **Run**; Pick a recording.  |
| Emotion analysis | 11 (4+7) ? | 11 (4+7) ? | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Open a recording; Open **Mood**; Click to run SenseVoice. SenseVoice (240 MB) downloads on first use. |
| Sentiment analysis | 8 (4+4) ? | 8 (4+4) ? | Blocks: Demo data. | Own steps: Open a recording; Open **Mood**.  |
| Transcribe the rest | 10 (4+6) ? | 10 (4+6) ? | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Open a recording marked **Transcribed in part**; Click **Transcribe the rest**. Only recordings transcribed where a known voice spoke. For all of them: Search, then **Transcribe the rest of all**. |

### Screen, meetings and video

| Feature | Mac steps | Linux steps | Prerequisites | Notes |
|---|---|---|---|---|
| Screen and meeting capture (source.screen) | 11 (4+7) ? | 11 (4+7) ? | Blocks: Screen capture. Linux: an X11 session. | Own steps: Wait for the first piece.  |
| Cameras and screens | 10 (4+6) ? | 7 (4+3) ? | None. | Own steps: Open **Capture › Cameras and screens**; Click **Allow…** beside the cameras, microphones and screen; Say yes to each when macOS asks; Quit and reopen Fusion, for screens (?); Tick what to record; Press **Record**. One window alone and the computer's sound: Macs (Linux records its sound too). |
| Mac screen capture through ScreenCaptureKit | 11 (4+7) ? | n/a | Blocks: Screen capture. Linux: an X11 session. | Own steps: Turn on **Record the computer's sound too**. macOS 15 or later (older Macs pause instead). |
| Every video node runs by itself on keyframes (video-frames v5) | 9 (4+5) ? | 9 (4+5) ? | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Open a video. A folder with videos. |
| OCR on keyframes and pictures (image.ocr), searchable at its time, MCP on_screen | 9 (4+5) ? | 9 (4+5) ? | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Search for words seen on screen.  |
| Picture search finds moments in videos (CLIP on keyframes) | 11 (4+7) ? | 11 (4+7) ? | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Open **Library › Recordings**; Pick **Pictures**; Type what you see.  |
| Faces in videos found and recognised by themselves (flow video-faces, while recognition… | 13 (4+9) ? | 13 (4+9) ? | Blocks: A watched folder, Face recognition on. files of your own; about 4 GB free for models. | Own steps: Name a face.  |
| Lookalikes, nearby and Find duplicates (Duplicates page, System card, MCP) | 10 (4+6) ? | 10 (4+6) ? | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Open **Library › Duplicates**; Click **Find duplicates**.  |
| Duplicates only when truly the same | 9 (4+5) ? | 9 (4+5) ? | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Open **Library › Duplicates**.  |
| Existing videos in watched folders get the same treatment as screen recordings | 8 (4+4) ? | 8 (4+4) ? | Blocks: A watched folder. files of your own; about 4 GB free for models. |  |
| Actions on screen inferred by a vision model from keyframe pairs (clicks, typing, keys,… | 13 (4+9) ? | 13 (4+9) ? | Blocks: Screen capture, An AI model (Fusion's own, or Settings › AI). Linux: an X11 session; none for Fusion's own small model; a larger one is Settings › AI (6 steps and a provider's key, or Ollama). | Own steps: Open a screen recording; Open **Steps on screen**. Needs a vision-capable model in Settings › AI. |
| Task label by the person, review and correction of each step ('Steps on screen'), action… | 15 (4+11) ? | 15 (4+11) ? | Blocks: Screen capture, An AI model (Fusion's own, or Settings › AI). Linux: an X11 session; none for Fusion's own small model; a larger one is Settings › AI (6 steps and a provider's key, or Ollama). | Own steps: Open **Steps on screen**; Type the task; Fix a step; Save.  |
| Video playback on its page, watching copy, poster, WebVTT captions | 10 (4+6) ? | 10 (4+6) ? | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Open a video; Press Play.  |
| Small video nodes from the owner's scripts | 13 (4+9) ? | 13 (4+9) ? | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Open **Workflows**; Copy a video workflow; Drag in the node; Save; Click **Run**.  |
| Video workflows by frames and by shots | 10 (4+6) ? | 10 (4+6) ? | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Open **Home › Scenes**; Type words.  |
| Video training set (video-dataset) | 12 (4+8) ? | 12 (4+8) ? | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Open **Workflows**; Open `video-dataset`; Click **Run**; Wait.  |
| Subtitles on a video | 10 (4+6) ? | 10 (4+6) ? | Blocks: Demo data. | Own steps: Open a video; Click **Make a copy**; Click **With subtitles**; Click **Create**.  |
| Blur every face, private text and private words along a video, to share it | 10 (4+6) ? | 10 (4+6) ? | Blocks: Demo data. | Own steps: Open a video; Click **Make a copy**; Click **With faces and private text blurred**; Click **Create**. The models that find faces and read text download on first use. |
| Press on something in a video and it is followed through it | 11 (4+7) ? | 11 (4+7) ? | Blocks: Demo data. | Own steps: Open a video; Click **Make a copy**; Click **With something blurred, or on its own**; Press on the thing; Click **Create**. The model (40 MB) downloads the first time. |
| Convert a recording | 10 (4+6) ? | 10 (4+6) ? | Blocks: Demo data. | Own steps: Open a video; Click **Make a copy**; Click **Smaller, or another format**; Click **Create**.  |
| Find the black, frozen and silent parts of a video, and the subtitles it came with | 10 (4+6) ? | 10 (4+6) ? | Blocks: Demo data. | Own steps: Open **Automate**; Open **Video: quiet parts and its own subtitles**; Click **Run**; Pick a video.  |
| Enlarge a whole video 2 or 4 times, with a before and after view | 10 (4+6) ? | 10 (4+6) ? | Blocks: Demo data. | Own steps: Open a video; Click **Make a copy**; Click **Larger and sharper**; Click **Create**. Detail downloads a model (70 MB) on first use. |
| Cut a recording by its words | 11 (4+7) ? | 11 (4+7) ? | Blocks: Demo data. | Own steps: Open a recording; Click **Make a copy**; Click **Without some of its words**; Pick the lines; Click **Create**.  |
| Split a long meeting into named parts where nobody is cut off | 10 (4+6) ? | 10 (4+6) ? | Blocks: Demo data. | Own steps: Open a recording; Click **Make a copy**; Click **Split into parts**; Click **Create**.  |

### Pictures

| Feature | Mac steps | Linux steps | Prerequisites | Notes |
|---|---|---|---|---|
| Every new picture goes through the pictures flow by itself (facts, place, sidecars,… | 8 (4+4) ? | 8 (4+4) ? | Blocks: A watched folder. files of your own; about 4 GB free for models. | A folder of pictures. |
| Pictures with no model | 9 (4+5) ? | 9 (4+5) ? | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Open a picture.  |
| HEIC / HEIF (iPhone photos) on every computer | 8 (4+4) ? | 8 (4+4) ? | Blocks: A watched folder. files of your own; about 4 GB free for models. |  |
| Faces found on this computer (YuNet) | 9 (4+5) ? | 9 (4+5) ? | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Open a picture.  |
| Face recognition for people you name (SFace), off until turned on, local only | 13 (4+9) ? | 13 (4+9) ? | Blocks: A watched folder, Face recognition on. files of your own; about 4 GB free for models. | Own steps: Name a face.  |
| Faces page | 12 (4+8) ? | 12 (4+8) ? | Blocks: A watched folder, Face recognition on. files of your own; about 4 GB free for models. |  |
| Right face matches | 16 (4+12) ? | 16 (4+12) ? | Blocks: A watched folder, Face recognition on. files of your own; about 4 GB free for models. | Own steps: Open a person; Open **Faces**; Select the wrong ones; Click **Not them**.  |
| Find pictures by what they show | 11 (4+7) ? | 11 (4+7) ? | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Open **Library › Recordings**; Pick **Pictures**; Type words.  |
| Objects (YOLOX), find in picture by words (OWLv2), captions | 10 (4+6) ? | 10 (4+6) ? | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Open a picture; Type what to find.  |
| Built-in captioners | 9 (4+5) ? | 9 (4+5) ? | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Open a picture. Florence-2 (about 280 MB) downloads on first use. |
| XMP / IPTC metadata and sidecars, Google Takeout JSON (meta.sidecar) | 8 (4+4) ? | 8 (4+4) ? | Blocks: A watched folder. files of your own; about 4 GB free for models. | Sidecars beside the pictures. |
| image.moderate | 8 (4+4) ? | 8 (4+4) ? | Blocks: A watched folder. files of your own; about 4 GB free for models. |  |
| Restore faces (GFPGAN; CodeFormer opt-in, non-commercial) and upscale (Real-ESRGAN x2/x4,… | 11 (4+7) ? | 11 (4+7) ? | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Open a picture; Open **⋯**; Click **Restore faces** or **Upscale**.  |
| People in this picture | 15 (4+11) ? | 15 (4+11) ? | Blocks: A watched folder, Face recognition on. files of your own; about 4 GB free for models. | Own steps: Open a picture; Click a face; Type the name.  |
| A person's page suggests 'Looks like them' faces and 'Sounds like them' voices (from… | 9 (4+5) ? | 9 (4+5) ? | Blocks: Demo data. | Own steps: Open **People**; Open a person; Click **It's them**.  |
| Text read off photos searchable by meaning | 10 (4+6) ? | 10 (4+6) ? | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Search for words in a photo; Click **Show where**.  |
| Every kind of file in a watched folder becomes a resource | 8 (4+4) ? | 8 (4+4) ? | Blocks: A watched folder. files of your own; about 4 GB free for models. |  |
| OCR in Urdu and other scripts | 9 (4+5) ? | 9 (4+5) ? | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Search for words seen on a picture or a scan. Arabic script (Urdu) and the file's own language are read by default; the canvas node's Scripts picks others. |
| On a Mac, Apple's own text recognition as a second reader of pictures and scans | 12 (4+8) ? | n/a | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Open **Automate**; Open a workflow that reads text in pictures; Click the reading node; Pick **Apple's**. macOS only (Apple's Vision). |
| AI apps ask who else may be a person, by voice and face, and pass on your yes or no | 8 (4+4) ? | 8 (4+4) ? | Blocks: Demo data. | Own steps: Connect an AI app; Ask who else may be someone.  |

### Documents, email and web

| Feature | Mac steps | Linux steps | Prerequisites | Notes |
|---|---|---|---|---|
| Document nodes | 9 (4+5) ? | 9 (4+5) ? | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Open a document. A folder with documents. |
| Search by meaning over documents, emails and OCR text (text.embed in the document, email… | 10 (4+6) ? | 10 (4+6) ? | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Search; Pick **By meaning**. EmbeddingGemma 2 (350 MB) downloads on first use. |
| Documents, emails and web pages read like transcripts | 10 (4+6) ? | 10 (4+6) ? | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Open **Library › Everything**; Open a document. A folder with documents. |
| Highlight and comment on PDFs, as in Logseq | 11 (4+7) ? | 11 (4+7) ? | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Open a PDF; Select words; Pick a colour. A folder with a PDF in it. |
| Page layout of PDFs on your computer (docling.rs: heron layout model, TableFormer,… | 10 (4+6) ? | 10 (4+6) ? | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Open **Library › Everything**; Open a PDF. The layout models (310 MB) download the first time a PDF comes in. |
| A language on every file and recording (BCP-47: en, ur, ur-Latn for Roman Urdu,… | 11 (4+7) ? | 11 (4+7) ? | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Open **Library › Everything**; Click **All files**; Pick a **Language**.  |
| Watched email accounts over IMAP | 11 (4+7) ? | 11 (4+7) ? | Blocks: An email account (IMAP). an app password (Gmail, iCloud, Fastmail: about 5 steps at the provider). Microsoft 365 needs an OAuth2 token, which Fusion can't get for you yet. |  |
| Kinds of file and flows per watched folder (and per mailbox) | 11 (4+7) ? | 11 (4+7) ? | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Edit the folder; Pick kinds and flows; Save.  |
| Email as your main mail app | 16 (4+12) ? | 16 (4+12) ? | Blocks: An email account (IMAP). an app password (Gmail, iCloud, Fastmail: about 5 steps at the provider). Microsoft 365 needs an OAuth2 token, which Fusion can't get for you yet. | Own steps: Open **Email**; Open an email; Click **Reply**; Type your answer; Click **Send**.  |
| Add to documents from an email | 15 (4+11) ? | 15 (4+11) ? | Blocks: An email account (IMAP). an app password (Gmail, iCloud, Fastmail: about 5 steps at the provider). Microsoft 365 needs an OAuth2 token, which Fusion can't get for you yet. | Own steps: Open **Email**; Open an email with a file; Click **Add to documents**; Click **File it**. The category and the person are filled in when Fusion can tell; both can be left out. |
| Email Inbox | 12 (4+8) ? | 12 (4+8) ? | Blocks: An email account (IMAP). an app password (Gmail, iCloud, Fastmail: about 5 steps at the provider). Microsoft 365 needs an OAuth2 token, which Fusion can't get for you yet. | Own steps: Open **Email**.  |
| Important email | 11 (4+7) ? | 11 (4+7) ? | Blocks: An email account (IMAP). an app password (Gmail, iCloud, Fastmail: about 5 steps at the provider). Microsoft 365 needs an OAuth2 token, which Fusion can't get for you yet. | Works from the first email. Your own senders and words: Settings › Notifications. |
| Assign a document or an email to one or more people | 17 (4+13) ? | 17 (4+13) ? | Blocks: An email account (IMAP). an app password (Gmail, iCloud, Fastmail: about 5 steps at the provider). Microsoft 365 needs an OAuth2 token, which Fusion can't get for you yet. | Own steps: Open **Email**; Open an email; Open **⋯**; Click **Who it's about**; Type a name; Click **Assign**. A document: open it, then the same two steps. |
| Search by type | 15 (4+11) ? | 15 (4+11) ? | Blocks: An email account (IMAP). an app password (Gmail, iCloud, Fastmail: about 5 steps at the provider). Microsoft 365 needs an OAuth2 token, which Fusion can't get for you yet. | Own steps: Open **Library › Recordings**; Pick **Type › Email**; Type words; Press Return.  |
| Every email backed up, held back or not, its archived copy carrying Fusion's details as… | 18 (4+14) ? | 18 (4+14) ? | Blocks: An email account (IMAP), A storage remote (rclone). an app password (Gmail, iCloud, Fastmail: about 5 steps at the provider). Microsoft 365 needs an OAuth2 token, which Fusion can't get for you yet; an account at a storage service (S3, Drive, B2, SFTP...). | Backups that take recordings take email too. |
| Old mail from a mailbox file (.mbox: Gmail's Takeout, Apple Mail, Thunderbird), each… | 6 (4+2) ? | 6 (4+2) ? | None. | Own steps: Open **Capture**; Drop the .mbox file. Gmail: Google Takeout makes the file. Apple Mail: Mailbox › Export Mailbox. |
| Sign in to email with Google or Microsoft, without an app password, with an app you… | 14 (4+10) ? | 14 (4+10) ? | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Register an app at Google or Microsoft (once); Open **Capture › Email accounts**; Open **Sign in with Google or Microsoft**; Paste the client id; Type your address; Click **Sign in**. Registering the app is free and takes about ten minutes. |
| Zip, tar and gz files opened (each file inside comes in on its own), and older or rarer… | 6 (4+2) ? | 6 (4+2) ? | None. | Own steps: Open **Capture**; Drop the file.  |
| Follow websites and podcasts | 8 (4+4) ? | 8 (4+4) ? | None. | Own steps: Open **Capture**; Click **Follow a website or podcast**; Paste its address; Click **Follow**.  |
| Chats exported from WhatsApp and Telegram come in as conversations, a part for each day,… | 7 (4+3) ? | 7 (4+3) ? | None. | Own steps: Export the chat in WhatsApp or Telegram; Open **Capture**; Drop the file.  |
| Your library, spreadsheets, SQLite files as tables | 8 (4+4) ? | 8 (4+4) ? | Blocks: Demo data. | Own steps: Open **Library › Data**; Press a table.  |
| Ask the graph in Cypher | 10 (4+6) ? | 10 (4+6) ? | Blocks: Demo data. | Own steps: Open **Library › Data**; Press **Ask the graph**; Pick a question under **Start from**; Press **Run**. Recordings with named voices, or anything Fusion found people and topics in. |
| GitHub repositories, a person's or an organisation's, and starred ones | 7 (4+3) ? | 7 (4+3) ? | None. | Own steps: Open **Library › Data**; Under **GitHub**, type owner/name; Press **Bring in**. Private repositories need a token, saved under Marketplace. |

### Search, tags and graph

| Feature | Mac steps | Linux steps | Prerequisites | Notes |
|---|---|---|---|---|
| Search | 8 (4+4) ? | 8 (4+4) ? | Blocks: Demo data. | Own steps: Type in the search box; Press Return.  |
| Knowledge graph | 7 (4+3) ? | 7 (4+3) ? | Blocks: Demo data. | Own steps: Open **Graph**.  |
| Graph views | 8 (4+4) ? | 8 (4+4) ? | Blocks: Demo data. | Own steps: Open **Graph**; Pick a view.  |
| Refine the graph with AI | 11 (4+7) ? | 11 (4+7) ? | Blocks: Demo data, An AI model (Fusion's own, or Settings › AI). none for Fusion's own small model; a larger one is Settings › AI (6 steps and a provider's key, or Ollama). | Own steps: Open **Graph**; Select on the map; Click **Reprocess**; Click **Refine with AI**.  |
| A recording's page | 7 (4+3) ? | 7 (4+3) ? | Blocks: Demo data. | Own steps: Open a recording.  |
| Notes pages (BlockSuite), fields on everything, links with fields, highlights and… | 9 (4+5) ? | 9 (4+5) ? | Blocks: Demo data. | Own steps: Open a recording; Open **Notes**; Type.  |
| Topic and person pages in three panes, like your knowledge-graph explorer | 8 (4+4) ? | 8 (4+4) ? | Blocks: Demo data. | Own steps: Open **People**; Open a person.  |
| Junk people and places cleaned up | 12 (4+8) ? | 12 (4+8) ? | Blocks: Demo data, An AI model (Fusion's own, or Settings › AI). none for Fusion's own small model; a larger one is Settings › AI (6 steps and a provider's key, or Ollama). | Own steps: Open **People**; Open **⋯**; Click **Clean up names**; Wait; Review the decisions. The DBpedia stage is off for new installs (needs your own DBpedia). |
| DBpedia through one of your nodes | 15 (4+11) ? | 15 (4+11) ? | Blocks: A second machine as a node. SSH to the other machine. The release build is copied (Linux needs glibc 2.35, Ubuntu 22.04+); otherwise Fusion builds there, which needs passwordless sudo. | Own steps: Run DBpedia Spotlight on that node (?); Settings › Graph: pick the node. Running DBpedia Spotlight on the node is its own setup (a Java service and a language model). |
| Faces and Datasets tabs on each recording's page | 8 (4+4) ? | 8 (4+4) ? | Blocks: Demo data. | Own steps: Open a recording; Open **Faces** or **Datasets**.  |
| Tags and metadata as nodes | 7 (4+3) ? | 7 (4+3) ? | Blocks: Demo data. | Own steps: Open **Library › Tags**.  |
| search.tags, search.graph, search.content | 11 (4+7) ? | 11 (4+7) ? | Blocks: Demo data. | Own steps: Open **Workflows**; Copy a workflow; Drag in a search node; Save; Click **Run**.  |
| Search by meaning stays quick in very large archives | 8 (4+4) ? | 8 (4+4) ? | Blocks: Demo data. | Own steps: Search; Pick **By meaning**. Nothing to turn on. |
| The graph covers every kind of file | 10 (4+6) ? | 10 (4+6) ? | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Open a document; Pick a name under **Mentioned**.  |
| Tag many files at once from a search or the library | 10 (4+6) ? | 10 (4+6) ? | Blocks: Demo data. | Own steps: Search; Click **Tag them**; Type a tag; Click **Add**.  |
| Notes of your own | 7 (4+3) ? | 7 (4+3) ? | None. | Own steps: Open **Notes**; Click **New note**; Type.  |
| Knowledge editor | 9 (4+5) ? | 9 (4+5) ? | Blocks: Demo data. | Own steps: Open a recording; Open **Notes**; Type /.  |
| Visual whiteboards | 8 (4+4) ? | 8 (4+4) ? | Blocks: Demo data. | Own steps: Open a notes page; Switch to the whiteboard.  |
| Link anything to anything with @ | 7 (4+3) ? | 7 (4+3) ? | Blocks: Demo data. | Own steps: Type @ and a name anywhere you write.  |
| Files inside notes | 9 (4+5) ? | 9 (4+5) ? | Blocks: Demo data. | Own steps: Open a notes page; Type / and pick **From Fusion**; Pick a file.  |
| People graph | 8 (4+4) ? | 8 (4+4) ? | Blocks: Demo data. | Own steps: Open **People**; Click the **Rank** column.  |
| Photos from Apple | 8 (4+4) ? | 8 (4+4) ? | None. | Own steps: Ask for **iCloud Photos** at privacy.apple.com, and download the files (?); Open **Capture › Photos from Apple**; Click **Find it in Downloads**; Click **Bring them over**. On a Mac with the library in Photos: choose **From the Photos app on this Mac** instead, and **Allow Full Access**. |
| Photos from Google | 8 (4+4) ? | 8 (4+4) ? | None. | Own steps: Ask for **Google Photos** at takeout.google.com, and download the zip files (?); Open **Capture › Photos from Google**; Click **Find it in Downloads**; Click **Bring them over**.  |
| Photos | 7 (4+3) ? | 7 (4+3) ? | Blocks: Demo data. | Own steps: Open **Library › Photos**. Photos from watched folders, email and imports are there by themselves. |
| Change a photo | 11 (4+7) ? | 11 (4+7) ? | Blocks: Demo data. | Own steps: Open **Library › Photos**; Click a photo; Click **Edit**; Click **Auto**; Click **Save**.  |
| Notes from other apps | 8 (4+4) ? | 8 (4+4) ? | None. | Own steps: Export your notes there, as zip files; Open **Capture › Notes from other apps**; Click **Choose the zip files**; Click **Bring them over**. On a Mac, Apple Notes can come straight from the Notes app: **Bring them from the Notes app**, and allow it. |
| Catch up before you see or call someone | 8 (4+4) ? | 8 (4+4) ? | Blocks: Demo data. | Own steps: Open **People › Catch up**; Pick your name (once). Recordings with named voices, yours among them. |
| Worth knowing | 7 (4+3) ? | 7 (4+3) ? | Blocks: Demo data. | Own steps: Open **Home › Worth knowing**. Recordings, email, pictures or papers that Fusion has read. |
| Try everything | 6 (4+2) ? | 6 (4+2) ? | None. | Own steps: Open **Home › Try everything**; Press **Start**. It downloads the models each step needs, once. Asking and teaching a model need the chat model (1.1 GB). |
| Documents under the people they belong to | 7 (4+3) ? | 7 (4+3) ? | None. | Own steps: Open **People › Documents**; Drop a file or a folder; Press **File it**. Reading a photo of a paper downloads the text reader once. |
| Birthdays | 7 (4+3) ? | 7 (4+3) ? | None. | Own steps: Open **People › Birthdays**; Press **Add a birthday**; Say who and when, and press **Add**.  |
| Morning and evening briefings | 5 (4+1) ? | 5 (4+1) ? | None. | Own steps: Press **Listen** on the briefing on Home. Having it made every day by itself is one switch more, on Home › Briefing. |
| Your calendars in Fusion | 7 (4+3) ? | 7 (4+3) ? | None. | Own steps: Open **Home › Calendar** and press **Add a calendar**; Pick where it is, and copy its address as the steps say; Paste it and press **Add**. Events you write yourself, and invitations in email Fusion reads, need nothing. |
| Family | 6 (4+2) ? | 6 (4+2) ? | None. | Own steps: Open **People › Family**; Say who someone is and press **Add**.  |
| Search like Google | 6 (4+2) ? | 6 (4+2) ? | None. | Own steps: Open **Home**; Type a search with operators. Web results also need the address of a SearXNG server. |
| Search in plain words | 6 (4+2) ? | 6 (4+2) ? | None. | Own steps: Open **Home**; Type what you're looking for, like "big videos from last month".  |
| Search a folder where it is | 8 (4+4) ? | 8 (4+4) ? | None. | Own steps: Open **Settings › Ask**; Add a folder and **Save**; Open **Search a folder**; Type what you're looking for. Or in a terminal: `fusion grep "what to look for" folder`. Reading by meaning goes on in the background the first time. |

### Datasets and evals

| Feature | Mac steps | Linux steps | Prerequisites | Notes |
|---|---|---|---|---|
| Datasets v1 | 18 (4+14) ? | 18 (4+14) ? | Blocks: Demo data, An AI model (Fusion's own, or Settings › AI). none for Fusion's own small model; a larger one is Settings › AI (6 steps and a provider's key, or Ollama). | Own steps: Open **Teach › Datasets**; Click **New dataset**; Type what it teaches; Click **Make it**; Click **Make 10 examples**; Wait; Click **Keep the good ones**; Open **Finish and use**; Click **Finish version 1**; Click **Finish it** (a finished version never changes); Click **Export JSONL**. From your own recordings instead: the built-in Work and tech Q&A flow, which now uses every speaker's lines until Fusion knows your voice. |
| Screen-text datasets for vision models (data.frames) | 13 (4+9) ? | 13 (4+9) ? | Blocks: Screen capture. Linux: an X11 session. | Own steps: Open **Teach › Datasets**; Make one from screen frames; Click **Run**.  |
| Action datasets for computer-use models (data.actions) | 14 (4+10) ? | 14 (4+10) ? | Blocks: Screen capture, An AI model (Fusion's own, or Settings › AI). Linux: an X11 session; none for Fusion's own small model; a larger one is Settings › AI (6 steps and a provider's key, or Ollama). | Own steps: Open **Teach › Datasets**; Make one from steps on screen; Click **Run**.  |
| Speech dataset | 12 (4+8) ? | 12 (4+8) ? | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Search; Tick lines; Click **Add to speech dataset**; Check their words.  |
| Eval sets and base-vs-tuned compare (eval.set, eval.compare, flow dataset-eval) | 13 (4+9) ? | 13 (4+9) ? | Blocks: A watched folder, An AI model (Fusion's own, or Settings › AI). files of your own; about 4 GB free for models; none for Fusion's own small model; a larger one is Settings › AI (6 steps and a provider's key, or Ollama). | Own steps: Open **Fine-tune › Evals**; Pick the eval set; Pick base and tuned; Click **Compare**. Needs a tuned model first (a fine-tuning row). |
| Benchmarks | 11 (4+7) ? | 11 (4+7) ? | Blocks: Demo data, An AI model (Fusion's own, or Settings › AI). none for Fusion's own small model; a larger one is Settings › AI (6 steps and a provider's key, or Ollama). | Own steps: Open **Teach › Benchmarks**; Click **New**; Click **Run**; Review a failure.  |
| Better answer? page (hot or not for answers) | 11 (4+7) ? | 11 (4+7) ? | Blocks: Demo data, An AI model (Fusion's own, or Settings › AI). none for Fusion's own small model; a larger one is Settings › AI (6 steps and a provider's key, or Ollama). | Own steps: Open **Teach › Better answer?**; Pick a topic; Click **Generate**; Pick best and worst. Several models: add a second one in Ask's Sources and models. |
| Refine a dataset in OpenRefine (in a VM) or with Python, back as a new draft, re-masked | 13 (4+9) ? | 15 (4+11) ? | Blocks: Demo data, The sandbox (microVM), OpenRefine. Mac: Apple silicon. Linux: KVM (most PCs have it; most cloud VMs don't). |  |
| Make data from documents | 13 (4+9) ? | 13 (4+9) ? | Blocks: A watched folder, An AI model (Fusion's own, or Settings › AI). files of your own; about 4 GB free for models; none for Fusion's own small model; a larger one is Settings › AI (6 steps and a provider's key, or Ollama). | Own steps: Open **Teach › Make examples**; Pick documents; Pick what to make; Click **Make**.  |
| Picture questions and answers (pictures, or a PDF's pages as pictures) and distilling a… | 12 (4+8) ? | 12 (4+8) ? | Blocks: A watched folder, An AI model (Fusion's own, or Settings › AI). files of your own; about 4 GB free for models; none for Fusion's own small model; a larger one is Settings › AI (6 steps and a provider's key, or Ollama). | Own steps: Open **Teach › Make examples**; Pick pictures; Click **Make**. Needs a vision-capable model. |
| Eval questions (true/false, single choice, multiple choice, short answer, open) from… | 12 (4+8) ? | 12 (4+8) ? | Blocks: A watched folder, An AI model (Fusion's own, or Settings › AI). files of your own; about 4 GB free for models; none for Fusion's own small model; a larger one is Settings › AI (6 steps and a provider's key, or Ollama). | Own steps: Open **Teach › Make examples**; Pick **Eval questions**; Click **Make**.  |
| Genre and audience pairs per document, and every dataset prompt editable for the home… | 12 (4+8) ? | 12 (4+8) ? | Blocks: A watched folder, An AI model (Fusion's own, or Settings › AI). files of your own; about 4 GB free for models; none for Fusion's own small model; a larger one is Settings › AI (6 steps and a provider's key, or Ollama). | Own steps: Open **Teach › Make examples › Prompts**; Edit a prompt; Save.  |
| Topics word cloud and grid per namespace, a page per topic, and datasets generated from… | 10 (4+6) ? | 10 (4+6) ? | Blocks: Demo data, An AI model (Fusion's own, or Settings › AI). none for Fusion's own small model; a larger one is Settings › AI (6 steps and a provider's key, or Ollama). | Own steps: Open **Teach › Topics**; Pick topics; Click **Generate**.  |
| A finished dataset as Parquet, or published to Hugging Face with a card, private unless… | 10 (4+6) ? | 10 (4+6) ? | Blocks: Demo data. | Own steps: Open **Datasets**; Open a dataset; Open **Finish and use**; Click **Parquet**. Publishing also needs a Hugging Face write token. |
| Examples from a spreadsheet, CSV or JSON file | 13 (4+9) ? | 13 (4+9) ? | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Open a dataset; Open **Make more**; Find the file under **From a table**; Press the columns; Click **Add**.  |
| New examples written in the style of the ones you kept, each one yours to keep or throw… | 12 (4+8) ? | 12 (4+8) ? | Blocks: Demo data, An AI model (Fusion's own, or Settings › AI). none for Fusion's own small model; a larger one is Settings › AI (6 steps and a provider's key, or Ollama). | Own steps: Open a dataset; Open **Make more**; Pick **More like the ones I kept**; Click **Make 10 examples**; Keep the good ones.  |
| A Refine button on each version | 10 (4+6) ? | 10 (4+6) ? | Blocks: Demo data. | Own steps: Open a dataset; Turn on **Advanced**; Open **Finish and use**; Click **Refine**. OpenRefine itself needs the sandbox. |
| People written several ways in a dataset become one name, matched to the people you know | 10 (4+6) ? | 10 (4+6) ? | Blocks: Demo data. | Own steps: Open **Teach › Datasets**; Open one that's being made; Open **Finish and use**; Click **Use this name**.  |
| Similarity sets from Search | 12 (4+8) ? | 12 (4+8) ? | Blocks: Demo data. | Own steps: Open **Search**; Type words, press Return; Tick lines; Click **Build similarity set**; Answer pairs (repeat); Click **Save as dataset**. Uses the passages search by meaning has indexed (?). |
| Facts and questions on every recording and file | 9 (4+5) ? | 9 (4+5) ? | Blocks: Demo data. | Own steps: Open a document or recording; Open **Facts** or **Questions**; Wait (the first time the models download) (?). Other languages download 2.2 GB more, once. |
| Which passage answers? (reranking) | 11 (4+7) ? | 11 (4+7) ? | Blocks: Demo data. | Own steps: Open a recording; Open **Questions**; Click **Rank passages**; Press 1 to 5 (repeat); Click **Save as dataset**. Needs search by meaning built (Settings › Ask) (?). |
| Build Q&A | 10 (4+6) ? | 10 (4+6) ? | Blocks: Demo data. | Own steps: Open **Search**; Tick recordings; Click **Build Q&A**; Wait (?).  |
| AI apps make datasets over MCP | 14 (4+10) ? | 14 (4+10) ? | Blocks: The MCP server, for an AI app on this computer. an MCP-capable AI app (Claude, Cursor, VS Code...). | Own steps: Ask the AI app to make a dataset; Open **Teach › Datasets › Review**; Keep or drop what it wrote. An app on the web (ChatGPT) connects with OAuth instead and asks to make datasets: allow it in Settings › MCP. |
| Find and remove personal details and secrets | 9 (4+5) ? | 9 (4+5) ? | Blocks: Demo data. | Own steps: Open **Workflows**; Add **Remove personal details** after a text step; Click **Run**. Or ask the assistant to find personal details. |

### Fine-tuning and training

| Feature | Mac steps | Linux steps | Prerequisites | Notes |
|---|---|---|---|---|
| Fine-tune the embedding model | 11 (4+7) ? | 11 (4+7) ? | Blocks: Demo data. | Own steps: Open **Fine-tune**; Answer pairs (repeat); Click **Train**; Wait; Click **Use it**. Trained inside Fusion: no sandbox, no GPU. |
| Same or not? page | 10 (4+6) ? | 10 (4+6) ? | Blocks: Demo data. | Own steps: Open **Teach › Same or not?**; Answer pairs (repeat); Click **Train**; Click **Use it**. The demo already has 100 answers. |
| Label Studio labelling (in a VM or your own), Fine-tune page, publish adapters to Hugging… | 12 (4+8) ? | 14 (4+10) ? | Blocks: Demo data, The sandbox (microVM), Label Studio. Mac: Apple silicon. Linux: KVM (most PCs have it; most cloud VMs don't); about 2 GB free; the demo ships a dataset to open. | Publishing to Hugging Face also needs a token (Settings, 3 steps). |
| Open in Label Studio in one click | 12 (4+8) ? | 14 (4+10) ? | Blocks: Demo data, The sandbox (microVM), Label Studio. Mac: Apple silicon. Linux: KVM (most PCs have it; most cloud VMs don't); about 2 GB free; the demo ships a dataset to open. | Fusion signs you in when it was opened on 127.0.0.1 or localhost. |
| Whisper LoRA on your corrected and picked lines, WER before / after, switch and back | 14 (4+10) ? | 16 (4+12) ? | Blocks: A watched folder, The sandbox (microVM). files of your own; about 4 GB free for models; Mac: Apple silicon. Linux: KVM (most PCs have it; most cloud VMs don't). | Own steps: Tick lines in Search (speech dataset); Open **Fine-tune › Speech**; Click **Train**; Wait (?); Click **Switch**. Trains in a VM on the CPU here: slow. Or choose a rented GPU (plugins). |
| Train on a rented GPU | 13 (4+9) ? | 13 (4+9) ? | Blocks: A watched folder, Compute plugins (built in). files of your own; about 4 GB free for models; none: they come built into the release and show in Automate › Plugins. | Own steps: Open **Fine-tune › Speech**; Paste the RunPod API key (asked there, saved when you train); Click **Train on RunPod**; Confirm the price; Wait. The compute plugins come built into the release. |
| Spot GPUs for training on RunPod | 19 (4+15) ? | 19 (4+15) ? | Blocks: A watched folder, Compute plugins (built in). files of your own; about 4 GB free for models; none: they come built into the release and show in Automate › Plugins. | Own steps: Press Cmd+, (Ctrl+,); Open **Plugins › RunPod**; Paste the API key; Paste the S3 key; Paste the S3 secret; Turn **spot** on; Save; Open **Fine-tune › Speech**; Click **Train on RunPod**; Confirm the price; Wait. Tried against a stand-in RunPod only. |
| Lambda Labs and Azure ML GPU training plugins | 11 (4+7) ? | 11 (4+7) ? | Blocks: Demo data, Compute plugins (built in). none: they come built into the release and show in Automate › Plugins. | Own steps: Open **Fine-tune › Chat model**; Paste the API key (asked there, saved when you start); Click **Fine-tune**; Confirm the price; Wait. The demo's frozen chat dataset is picked (the newest frozen one). A server other than OpenAI: set its address in Automate › Plugins (+3). Lambda and Azure take more keys, asked on the same page (see docs/user/remote-training.md). |
| Live progress from rented speech training | 9 (4+5) ? | 9 (4+5) ? | Blocks: Demo data. | Own steps: Add a provider's key in **Automate › Plugins**; Open **Teach › Training runs**; Start a speech training there. Costs what the provider charges. |
| Scores of fine-tuned models on Workflows › Compare | 10 (4+6) ? | 10 (4+6) ? | Blocks: Demo data, An AI model (Fusion's own, or Settings › AI). none for Fusion's own small model; a larger one is Settings › AI (6 steps and a provider's key, or Ollama). | Own steps: Run **Evaluate: fine-tuned vs base model**; Open **Automate › Workflows › Compare**; Pick two workflows.  |
| The learning loop for every model Fusion trains, running by itself | 10 (4+6) ? | 10 (4+6) ? | Blocks: Demo data. | Own steps: Open **Teach › Models in use**; Click **Run now**; Wait; Click **Use it**.  |

### Make

| Feature | Mac steps | Linux steps | Prerequisites | Notes |
|---|---|---|---|---|
| Make page | 9 (4+5) ? | 9 (4+5) ? | Blocks: Demo data. | Own steps: Open **Home › Make**; Say what it's about, or pick files; Click **Make it**.  |
| Read a text aloud in one voice or two, made on this computer | 10 (4+6) ? | 10 (4+6) ? | Blocks: Demo data. | Own steps: Open **Home › Make**; Click **Read aloud**; Paste a text; Click **Make it**.  |
| Pictures by your own ComfyUI, with its plain workflow or yours | 11 (4+7) ? | 11 (4+7) ? | Blocks: Demo data. | Own steps: Start ComfyUI; Open **Home › Make**; Click **Picture**; Say what to draw; Click **Make it**. ComfyUI is a separate free program with models of its own. |
| Music from words, made on your computer by Google's Magenta RealTime 2, and laid quietly… | 10 (4+6) ? | 10 (4+6) ? | Blocks: Demo data. | Own steps: Open **Home › Make**; Click **Music**; Say what it should sound like; Click **Make it**. The music model (about 1 GB) downloads the first time. |
| Short videos from your pictures, moments of your videos and words read aloud | 10 (4+6) ? | 10 (4+6) ? | Blocks: Demo data. | Own steps: Open **Home › Make**; Click **Video**; Find pictures and moments; Click **Make it**.  |
| Spoken summaries | 9 (4+5) ? | 9 (4+5) ? | Blocks: Demo data. | Own steps: Open a file; Click **Listen**; Click **Hear a summary**. Fusion's own chat model and the voice download on first use. |
| Listen to any text at once | 10 (4+6) ? | 10 (4+6) ? | Blocks: Demo data. | Own steps: Open a file; Click **Listen**; Click **Read it aloud**; Press a sentence. The voice (125 to 160 MB for a language) downloads on first use. |
| Talk with the AI hands-free from Home, or about one file, collection, person, topic or… | 10 (4+6) ? | 10 (4+6) ? | Blocks: Demo data. | Own steps: Open **Home**; Click **Talk**; Speak; Allow the microphone (once). Needs a speech model (Settings › Speech to text › Model); Fusion's own chat model answers when no other is set. |
| Podcast episodes from your files, a collection, a person, a topic or just an idea | 10 (4+6) ? | 10 (4+6) ? | Blocks: Demo data. | Own steps: Open **Home › Make**; Click **Podcast episode**; Pick files; Click **Make it**. To follow them in a podcast app: turn on **Your episodes as a podcast** and paste its address there. |
| Translate a text or a file into another language with your own model | 11 (4+7) ? | 11 (4+7) ? | Blocks: Demo data. | Own steps: Open **Home › Make**; Click **Translate**; Paste a text or find a file; Type the language; Click **Make it**.  |
| What changed since last time, for other programs | 9 (4+5) ? | 9 (4+5) ? | Blocks: Demo data. | Own steps: Send `GET /api/changes` with your token; Keep `next`; Send it as `after` the next time. For programs of your own. |
| Voice studio | 10 (4+6) ? | 10 (4+6) ? | Blocks: Demo data. | Own steps: Open **Home › Make**; Click **Voice studio**; Type a line and pick its voice; Click **Make it**. A voice downloads the first time it's used. |
| My voice | 8 (4+4) ? | 8 (4+4) ? | None. | Own steps: Open **Settings › Languages and speech**; Click **Record my voice**; Read the sentence; Read the passage. The voice model (1.1 GB) downloads the first time. |

### Outputs and integrations

| Feature | Mac steps | Linux steps | Prerequisites | Notes |
|---|---|---|---|---|
| Telegram bot, notifications, MCP server through the Cloudflare tunnel, transcript exports… | 16 (4+12) ? | 16 (4+12) ? | Blocks: The Telegram bot. a Telegram account. | Exports need no setup: open a recording › Export (2 steps). |
| Notices on your phone and Apple Watch as they happen, with Fusion closed | 21 (4+17) ? | 21 (4+17) ? | None. | Own steps: Press Cmd+, (Ctrl+,); Open **Sign-in and remote access**; Turn on **Open Fusion to the internet, with a sign-in**; Type a username; Click **Make one for me** and keep the password; Click **Save the sign-in**; Click **Get an address**; Open **Settings › Notifications**; Scan the code with your phone's camera; Sign in; Tap **Share** (?); Tap **Add to Home Screen** (?); Tap **Add** (?); Open Fusion from the Home Screen (?); Sign in (?); Tap **Turn on** (?); Tap **Allow** (?). On Android and computers: no Home Screen, so 5 steps fewer. An Apple Watch needs nothing more. |
| Locked databases | 9 (4+5) ? | 9 (4+5) ? | None. | Own steps: Open **Settings › Backups**; Click **Back up here** and keep the recovery key; Type the recovery key back; Click **Check now** once the backup is made; Press **Lock the databases**.  |
| Vault | 4 (4+0) ? | 4 (4+0) ? | None. | The databases are locked first. Then a file's page › **Move to the vault**. |
| Locked files | 4 (4+0) ? | 4 (4+0) ? | None. | They're locked with the databases. The ones from before: Settings › Backups › **Delete them**, under Locked databases. |
| Locked default store | 14 (4+10) ? | 14 (4+10) ? | Blocks: A storage remote (rclone). an account at a storage service (S3, Drive, B2, SFTP...). | Own steps: Open **Settings › Backups**, click **Back up here** and keep the recovery key; Open **Settings › Storage** and choose a remote under **Default store**; Turn on **Lock what goes there** and press **Save**.  |
| A copy of the databases and settings saved before an update changes anything (the last… | 4 (4+0) ? | 4 (4+0) ? | None. | Fusion makes it by itself. To go back: Settings › Backups › Go back to this copy. |
| Fusion's folder on another drive | 7 (4+3) ? | 7 (4+3) ? | None. | Own steps: Open **Settings › Storage**; Under **Where Fusion keeps everything**, type or pick the folder and press **Check this folder**; Press **Move it**.  |
| One limit on everything Fusion takes on this computer, with what uses what | 7 (4+3) ? | 7 (4+3) ? | None. | Own steps: Open **Settings › Storage**; Type the most Fusion may take, in GB; Press **Save limit**.  |
| Storage remotes | 11 (4+7) ? | 11 (4+7) ? | Blocks: A storage remote (rclone). an account at a storage service (S3, Drive, B2, SFTP...). |  |
| Encrypted backups and restore to your own storage | 7 (4+3) ? | 7 (4+3) ? | None. | Own steps: Open **Backups**; Click **Back up here**; Keep the recovery key. A drive plugged in; a cloud drive needs a storage remote (rclone). |
| GPG key or YubiKey | 7 (4+3) ? | 7 (4+3) ? | None. | Own steps: Open **Settings › Backups** with backups on; Click **Add a GPG key or YubiKey**; Paste what `gpg --armor --export` prints and click **Add it**. Needs GnuPG and a key of your own that can encrypt. |
| MCP tools added | 12 (4+8) ? | 12 (4+8) ? | Blocks: The MCP server, for an AI app on this computer. an MCP-capable AI app (Claude, Cursor, VS Code...). | Own steps: Ask the AI app about your archive.  |
| MCP sign-in with OAuth 2.1 so ChatGPT and other remote apps can connect | 14 (4+10) ? | 14 (4+10) ? | Blocks: Remote access (Cloudflare quick tunnel) and OAuth. an account at the remote AI app. |  |
| Real Telegram buttons for approvals (bot linked) | 20 (4+16) ? | 20 (4+16) ? | Blocks: The Telegram bot, Demo data. a Telegram account. | Own steps: Make and run a workflow with **Approve** (6 steps); Press **Approve** in Telegram.  |
| Email to yourself | 14 (4+10) ? | 14 (4+10) ? | Blocks: An email account (IMAP). an app password (Gmail, iCloud, Fastmail: about 5 steps at the provider). Microsoft 365 needs an OAuth2 token, which Fusion can't get for you yet. | Own steps: Open **Home › Make**; Open something you made; Click **Email it to me**.  |
| Share by label | 10 (4+6) ? | 10 (4+6) ? | Blocks: Demo data. | Own steps: Open **Library › Share**; Find files and label them; Click **See what goes in**; Click **Make the package**.  |
| Your own dictionary and snippets | 8 (4+4) ? | 8 (4+4) ? | None. | Own steps: Open **Capture › Dictionary**; Click **New entry**; Type the word; Click **Create**.  |
| Clipboard history on the Mac, like Paste | 7 (4+3) ? | 7 (4+3) ? | None. | Own steps: Open **Capture › Clipboard**; Turn on **Keep a history of what you copy**; Copy something. A Mac with Fusion.app open. |
| Quick Search inserts what it finds into the app you're in | 8 (4+4) ? | 8 (4+4) ? | None. | Own steps: Press **Option+Space**; Type a word; Press Return; Allow Fusion in **Accessibility** (once). A Mac, and something in the dictionary, the clipboard history or the archive. Elsewhere Return copies it. |
| Fusion's keyboard for the Mac, an input method | 6 (4+2) ? | 6 (4+2) ? | None. | Own steps: Menu bar: **Set Up Keyboard…**; Choose **Fusion Keyboard** in the input menu. A Mac, and something in the dictionary. |
| Send to Fusion from any app | 6 (4+2) ? | 6 (4+2) ? | None. | Own steps: Right-click a file; Click **Send to Fusion**. On a Mac, open Fusion.app once first; the Share menu and Finder's marks are turned on in System Settings › Extensions. |
| Sync between devices through iCloud Drive or any synced folder | 10 (4+6) ? | 10 (4+6) ? | None. | Own steps: Open **Settings › Sync between devices**; Click **Make one**; Click **Save**; Turn on **Sync with your other devices**; Turn on what to sync; Do the same on the other computer with that passphrase. Two computers with iCloud Drive on, or another folder they share. |
| Ask's own model taught to do what you say | 13 (4+9) ? | 13 (4+9) ? | Blocks: Demo data. | Own steps: Open **Teach › Models in use**; Under Ask, click **Pick requests**; Tick the ones that were right; Click **Teach with them**; Click **Run now**; Wait; Click **Use it**. Fusion's own free model, on this computer: no AI key, no graphics card. |
| Your models | 18 (4+14) ? | 18 (4+14) ? | Blocks: A watched folder. files of your own; about 4 GB free for models. | Own steps: Open **Teach › Your models**; Type what it should know about; Click **Find files**; Tick the files; Click **Write the questions**; Wait; Read them; Click **Teach it**; Wait; Click **Use it in Ask**. Fusion's own free model does all of it: no AI key, no graphics card. The page says how long teaching takes first. |

### Vision and business

| Feature | Mac steps | Linux steps | Prerequisites | Notes |
|---|---|---|---|---|
| Training gyms | 12 (4+8) ? | 12 (4+8) ? | Blocks: Demo data. | Own steps: Open **Teach › Datasets**; Open a finished one; Open **Finish and use**; Click **Package to license**; Note who said yes; Click **Make the package**.  |

## Highest friction

| Feature | Mac | Linux | Why |
|---|---|---|---|
| iPhone and iPad app with a keyboard, in Rust | 26 (4+22) ? | 26 (4+22) ? | Remote access (Cloudflare quick tunnel) and OAuth |
| Whisper on another machine's GPU | 24 (4+20) ? | 24 (4+20) ? | A watched folder, Compute plugins (built in) |
| Notices on your phone and Apple Watch as they happen, with Fusion closed | 21 (4+17) ? | 21 (4+17) ? | none |
| Real Telegram buttons for approvals (bot linked) | 20 (4+16) ? | 20 (4+16) ? | The Telegram bot, Demo data |
| Spot GPUs for training on RunPod | 19 (4+15) ? | 19 (4+15) ? | A watched folder, Compute plugins (built in) |
| Mesh part 1 | 18 (4+14) ? | 18 (4+14) ? | The mesh, with one phone |
| Mesh part 2 | 18 (4+14) ? | 18 (4+14) ? | The mesh, with one phone |
| On iPhone and iPad, your photos | 18 (4+14) ? | 18 (4+14) ? | Remote access (Cloudflare quick tunnel) and OAuth |

## Since v0.1.0

| Change | Mac | Linux |
|---|---|---|
| The sandbox (microVM) | 1 → 1 | 0 + 11 for the source base → 3 |
| Compute plugins (built in) | 14 → 0 | 4 + 11 for the source base → 0 |
| An AI model (Fusion's own, or Settings › AI) | 6 → 1 | 6 → 1 |
| Base install (the install line) | 9 → 4 | 7 → 4 |
| Median, every feature | 15 → 10 | 13 → 10 |
| Most, any feature | 43 → 26 | 39 → 26 |

- **One install line** (site/install.sh, [Installing Fusion](install.md)): `curl -fsSL https://fusion.app.adeelahmad.net/install.sh | sh` finds the newest release, checks its SHA-256, installs without sudo, links `fusion` into ~/.local/bin and opens Fusion; run again, it updates. The Mac base drops from 9 steps to 4 (a curl download isn't quarantined, so no xattr or Open Anyway) and Linux from 7 to 4.
- **The Linux tarball has the sandbox** (desktop.yml builds it with `--features sandbox`, as the Mac job does): Label Studio, OpenRefine, Run a command, the AI agent, Ask's shell and Whisper fine-tuning need no source build. The microsandbox runtime downloads on first use (`ensure_runtime`).
- **The compute plugins are built in**: release builds run `make plugins-wasm` first and fusion carries the .wasm files, unpacking them into its home's `plugins/.bundled/` on start (your own copy of one wins). Their `fusion: ">=2.17"` range, which refused the public 0.1.0, is now `>=0.1`.
- **A starter local model**: with nothing set up in Settings › AI (or the provider `fusion` picked), AI calls go to Fusion's own Qwen2.5-1.5B-Instruct (Apache-2.0, q4_k_m, 1.1 GB) on candle, downloaded on first use and pinned by revision, size and SHA-256, served on 127.0.0.1 with a random key in the OpenAI chat format. Embeddings stay the built-in ones.
- **Nodes find builds where the releases are**: adeelahmad/fusion.app (public, no sign-in), the newest release that has the node's build, pre-releases included.

## Steps that could go

- **Notarise the DMG** (an Apple Developer ID): removes 2 steps (Terminal and the xattr line), or 5 for people who use System Settings, and the scariest moment of the install.
- **Put `fusion` on PATH from the desktop app** (a menu item, like VS Code's "Install 'code' command"): docs say `fusion sandbox check`, `fusion doctor`, `fusion plugin ...`, but a DMG install has no `fusion` command.
- **Telegram in one step**: a Telegram login link that makes the pairing link at once after the token is saved (Make a link + Open + Start are 3 steps).
- **Screen capture on Wayland** (PipeWire portal): today Linux needs an Xorg session, 3 extra steps and a session most distributions no longer default to.

## Found while counting

- v0.1.0's Linux release tarball has no sandbox (desktop.yml built it without `--features sandbox`), but docs (sandbox.md) only say `make FEATURES=sandbox` and don't say the release lacks it (fixed after v0.1.0).
- README's Linux line said `./fusion ui` (the web app alone, by the guide); the release notes say `./fusion serve`, which starts the API and the web app and prints the signed-in link. The README now says `./fusion serve --open`.
- docs/install-macos.md and the README link to github.com/adeelahmad/Fusion/releases (private); the public copies are rewritten to fusion.app, but `rust/nodes/src/releases.rs` in v0.1.0 still names adeelahmad/Fusion (fixed after v0.1.0).
- The Linux build needed glibc 2.39 (2.43 in v0.4.0, so it started on almost no node); built on Ubuntu 22.04 after v0.4.0, it needs glibc 2.35 (fixed after v0.4.0).
- Ubuntu's own Node.js (18) is older than the web build allows (20-22), so a Linux source build needs nvm or NodeSource.
- The desktop app starts `fusion serve` without `--watch`, but adding a folder starts watching by itself (`POST /api/watch` with start defaulting to true), so no extra step is needed.

## Not counted

- 7 rows with nothing for a user to set up: Branding kit; Releases; Security updates; CI; Real-server proofs; North star; Competitor scan.
- 4 planned or idea rows: not built yet ([the feature list](FEATURES.md)).

