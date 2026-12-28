# Quick start

**From download to your first searchable recording, on a Mac or on Linux.**

**What.** Install Fusion, then either load the built-in demo (six invented meetings) or point Fusion at a folder of
your own recordings, and search what was said.

**Where.** Everything runs on your computer. Nothing needs an account, a key or a payment. The first
transcription downloads ffmpeg and speech models that suit your computer: about 0.7 GB without a graphics card (more
for languages outside Europe), about 3.1 GB with one. Fusion's own AI model for summaries and Ask is another 1.1 GB.
Plan for about 3 GB free, or 5 GB with a graphics card.

**Why.** The demo shows every page with something in it in under a minute, and nothing of yours is mixed in. Your own
folder shows what Fusion does with your data.

**How.** Install (9 steps on a Mac, 7 on Linux), then two clicks for the demo or four for a folder. The counts come
from [the setup steps page](../setup-steps.md); nothing there was timed on a clean machine yet.

```mermaid
flowchart LR
  dl[Download] --> inst[Install and open]
  inst --> welcome{Welcome screen}
  welcome -->|Explore the demo| demo[Demo namespace]
  welcome -->|Add a folder| folder[Your watched folder]
  folder --> wait[Models download, files transcribed]
  demo --> search[Search]
  wait --> search
```

*The Welcome screen offers both paths; you can take the other one later.*

## 1. Install

### Mac (Apple Silicon)

Needs an M1 or newer and macOS 13.4 or later.

1. Open the [v0.6.0 release](https://github.com/adeelahmad/fusion.app/releases/tag/v0.6.0) and download
   `Fusion-0.6.0-macOS-ARM64.dmg`.
2. Double-click the DMG and drag Fusion onto Applications.
3. The alpha is not notarised by Apple, so macOS refuses it the first time. Open Terminal and run:

    ```sh
    xattr -dr com.apple.quarantine /Applications/Fusion.app
    ```

    Or, without Terminal: double-click Fusion, click **Done**, then open **System Settings › Privacy & Security**
    and click **Open Anyway** (twice).
4. Double-click Fusion in Applications and wait for the small starting window, then the app.

Why macOS asks, and how to check the download's SHA-256: [Installing on a Mac](../install-macos.md).

### Linux (x86-64)

Needs glibc 2.35 or newer (Ubuntu 22.04, Debian 12 or newer). Older systems must build from source (below).

1. Open the [v0.6.0 release](https://github.com/adeelahmad/fusion.app/releases/tag/v0.6.0) and download
   `fusion-Linux-X64.tar.gz` and `fusion-Linux-X64.tar.gz.sha256`.
2. Check it, unpack it and start it:

    ```sh
    cd ~/Downloads
    sha256sum -c fusion-Linux-X64.tar.gz.sha256
    tar xzf fusion-Linux-X64.tar.gz
    ./fusion serve --open
    ```

3. Wait for the browser tab. The link Fusion opens carries a token that signs you in.

The Linux tarball is built without the sandbox, so the tools that run in a microVM (Label Studio, OpenRefine,
Run a command, Whisper fine-tuning) need a build from source with `make FEATURES=sandbox`.

### Windows (x86-64)

Needs Windows 10 or 11 (64-bit Intel or AMD). The Windows build is new in 0.6.0 and has no sandbox yet. Open
PowerShell from the Start menu and paste the line on [the install page](../install.md#windows). Fusion opens in your
browser.

### From source

```sh
git clone https://github.com/adeelahmad/fusion.app.git fusion && cd fusion
make            # installs what building needs (Homebrew on a Mac), builds the web app, fusion and Fusion.app
make install    # puts `fusion` on your PATH, in ~/.local/bin
make run        # starts Fusion: the server and the web app on http://127.0.0.1:8765
```

On Linux, the web build needs Node 20 to 22 (Ubuntu's own is 18; use nvm), and the Rust toolchain. The full
list of steps is in [the setup steps page](../setup-steps.md#the-base-install).

## 2. Pick a path on the Welcome screen

An empty Fusion opens on **Welcome to Fusion** with two choices.

### Option A: Explore the demo

Click **Explore the demo** and wait a few seconds. Fusion makes a namespace called **Demo**, fills it with six short
invented meetings (already transcribed, speakers named), and restarts on it. Your own data is never mixed in. Switch
back with the namespace menu at the top left, or delete the Demo namespace later (Settings › Namespaces).

The same from the command line:

```sh
fusion demo load --use      # make the Demo namespace and open it
fusion ns delete demo       # remove it again
```

The command prints how many recordings the demo holds. If Fusion was already running and stays where it was, run
`fusion ns use demo` to switch. (`rust/app/src/demo.rs`)

!!! note "The command line after a DMG install"
    The DMG puts no `fusion` command on your PATH. Use the full path,
    `/Applications/Fusion.app/Contents/MacOS/fusion`, or build from source and run `make install`.

### Option B: Add a folder of your own

1. Click **Add a folder** (on the Welcome screen, or later under **Capture › Watched folders**).
2. Type the folder's path and click **Add**. Watching starts by itself. A Mac may ask once to let Fusion read
   Documents, Desktop or Downloads.
3. Wait. The first time, ffmpeg, the speech models (about 0.7 GB, or 3.1 GB with a graphics card) and each step's models download, checked by
   hash. Then the first files are transcribed on your computer. The Watched folders page shows progress.

A folder can also be an rclone remote (`remote:path`); see [the full guide](../user/guide.md#watching-folders).

!!! video "Video coming: Install on a Mac (90 s)"
    Shows: the DMG, dragging Fusion to Applications, getting past Gatekeeper, the Welcome screen, and Explore the
    demo filling the Dashboard.

## 3. Search what was said

1. Open **Library › Recordings**.
2. Type a phrase someone said and press Return.
3. Click a result. The recording opens and plays from that moment.

From the command line: `fusion search "budget"`.

That is your first searchable recording. From here:

| Try next | Where | Page |
|---|---|---|
| Name a speaker once; Fusion names their voice in other recordings | Open a recording, name a speaker | [A person's voices and faces](../user/people.md) |
| See who talks with whom | **Library › Map**, or **People** | [The graph](../user/graph.md) |
| Ask a question with cited answers | **Home › Ask** (needs a model in Settings › AI) | [Ask](../user/ask.md) |
| Turn on face recognition | **People › Faces** | [Faces](../user/faces.md) |
| Keep good examples for a model | **Teach › Datasets** | [Datasets](../user/datasets.md) |

## If something is not ready

- `fusion doctor` lists what is ready and every model with its licence.
- AI features (Ask, summaries, making data) need a model in **Settings › AI** (Cmd+, on a Mac, Ctrl+, on Linux):
  a local server such as Ollama, or a provider and key you choose.
- The web app listens on 127.0.0.1 and every request needs a token, so open it from the link Fusion gives you.

## Next

- [Getting around](../user/getting-around.md): the menus and where each page is.
- [Concepts](../concepts/index.md): resources, people, workflows, datasets and how things are organised.
- [The models](../models.md): what downloads, when, and its licence.
- [Setup steps](../setup-steps.md): how many steps each feature takes from nothing.
