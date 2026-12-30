<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="brand/social/readme-banner-dark.png">
    <source media="(prefers-color-scheme: light)" srcset="brand/social/readme-banner-light.png">
    <img alt="Fusion: Capture. Understand. Connect. Learn. Repeat." src="brand/social/readme-banner-light.png" width="640">
  </picture>
</p>

# Fusion

**The Agentic AI Factory: your own AI engineers and ML team, with no ML knowledge needed.** Tell Fusion's assistant
what you want ("clean my data, remove personal details, then fine-tune a reranking model") and its agents do the
work with Fusion's own tools and a sandboxed shell: they find and curate the data, mask what's private, train and
check the model, and ask you before anything that touches your files, deletes or costs money.

**Knowledge transfer from humans to AI. Turn your knowledge into AI models you own.** Most AI apps help people use
what AI knows. Fusion works the other way: it helps AI learn what you know, on machines you own.

> **Public alpha (0.6.0).** Mac, Linux and Windows. The learning loop is built in. Fusion works
> every day for its maintainer, but it is early: expect rough edges, read [what is verified](docs/FEATURES.md)
> before relying on a feature, and keep backups of anything that matters.

**Fusion is a platform for building AI that learns from your life, on infrastructure you control.** It takes in
your recordings, videos, pictures, documents and email; understands them with models that run on your computer;
connects them around the people in them (voices, faces, names); and turns your corrections into datasets and
models you own. It is one open-source program, with nothing else to install, and nothing leaves your computer
unless you choose a service that sends it. Where it's going: [the vision](docs/VISION.md).

**Capture. Understand. Connect. Learn. Repeat.**

**One application. Multiple machines. One private, self-managed AI infrastructure.** Spread the work over machines
you own (works today), joined by a Nebula network Fusion runs itself (works today), which share
transcription queues and start a rented one when they are all busy (built, tested with pretend machines). A built-in Cloudflare tunnel and [MCP server](docs/user/mcp.md) (49 tools that read, OAuth
2.1) let ChatGPT, Claude and other assistants use your knowledge, and let you [open Fusion from any
browser](docs/user/remote-access.md) behind a sign-in (Google, GitHub, or a username and password).

**Used every day by its builder:** 36,116 recordings, 2,016 hours of audio (1,387 transcribed), 111,999 transcript
lines and 268 AI notes, summaries and reports, as of December 2026. Totals only; use by other people is still to be
proven.

| | What it gives you |
|---|---|
| **Your own AI engineers** | An assistant on every page that can do anything Fusion can, step by step with Undo, under the permission mode you pick: ask for everything, autopilot or allow everything. AI apps can do the same over MCP. |
| **Personal memory** | Everything you recorded, filmed, photographed, read or were sent, transcribed and searchable by words, meaning, faces, scenes and sounds. |
| **Personal knowledge** | A graph of the people, places and topics in it, with the quotes that connect them and people at the hub. |
| **Personal automation** | Workflows you compose on a canvas from atomic nodes (if/else, loops, approvals, webhooks), run on your computer or another of yours. |
| **Personal intelligence** | Ask questions with cited answers, summaries and reports, using local models by default or a provider you choose. |
| **Personal learning** | Your corrections become versioned datasets that fine-tune small models (Whisper, embeddings, vision, chat) you own, checked on held-out data. |

**Try it in a minute:** start Fusion and press **Explore the demo** on the first screen (or run
`fusion demo load --use`). It opens six invented, transcribed meetings with named speakers in a namespace of their
own, so your own data is never mixed in.

<p align="center">
  <img alt="A person's page in Fusion: who they talk with, places, quotes and the transcript beside it" src="docs/screenshots/person.png" width="860">
</p>

<!-- demo: the 90-second video (script in docs/demo-video.md) goes here once recorded -->

## Download and install

**Mac (Apple Silicon) or Linux (x86-64)**: open Terminal and paste

```sh
curl -fsSL https://fusion.app.adeelahmad.net/install.sh | sh
```

It finds the newest release, checks its SHA-256, installs Fusion without sudo and opens it; paste it again to update.
Add a folder's path (`| sh -s -- ~/Recordings`) to watch it straight away. What it does: [docs/install.md](docs/install.md).
With Homebrew: `brew tap adeelahmad/fusion https://github.com/adeelahmad/fusion.app && brew install --cask adeelahmad/fusion/fusion`
(or `brew install adeelahmad/fusion/fusion` for the command line alone, Mac or Linux).

Or by hand:

**Mac (Apple Silicon)**: download the DMG from [Releases](https://github.com/adeelahmad/fusion.app/releases), open it
and drag Fusion to Applications. This alpha is not notarised by Apple, so the first time macOS says it can't check
the app: open **System Settings › Privacy & Security** and press **Open Anyway** (or run
`xattr -dr com.apple.quarantine /Applications/Fusion.app`). The DMG's *READ ME FIRST* says the same, and
[docs/install-macos.md](docs/install-macos.md) explains why.

**Linux (x86-64)**: download `fusion-Linux-X64.tar.gz` from [Releases](https://github.com/adeelahmad/fusion.app/releases),
check it against its `.sha256`, unpack it and run `./fusion serve --open` (it opens the app in your browser, signed in). How many steps each
feature takes from nothing, on a Mac and on Linux: [docs/setup-steps.md](docs/setup-steps.md).

**From source** (Mac or Linux):

```sh
git clone https://github.com/adeelahmad/fusion.app.git fusion && cd fusion
make            # installs what building needs (Homebrew on a Mac), builds the web app, the fusion program and Fusion.app
make install    # puts `fusion` on your PATH, in ~/.local/bin
make run        # starts Fusion: the server and the web app on http://127.0.0.1:8765
```

`fusion` is one program: the command line, the server and the web app, with whisper.cpp built in. It runs no Python
and needs nothing else installed; models and pinned tools (a static ffmpeg among them) download on first use,
checked against their checksums. `fusion doctor` shows what's ready.

**Windows (64-bit, Windows 10 or 11)**: paste
`irm https://fusion.app.adeelahmad.net/install.ps1 | iex` in PowerShell ([docs/install.md](docs/install.md#windows)).

**What it needs**: 8 GB of memory is enough, with no graphics card, account, key or payment.

## Three things to try first

1. **Find anything anyone said.** Add a folder of recordings (**Watched folders**). Fusion transcribes them on your
   computer, names the speakers by their voices once you name them once, and makes every word searchable. Search
   for a phrase, click a result, and the recording plays from that moment.
2. **See who and what connects.** Open **People** or a topic: Fusion has built a graph of the people, places and
   things in your recordings, documents and email, with the quotes that link them. Open a person to see who they
   talk with, where they come up and their faces and voice (face recognition is off until you turn it on).
3. **Teach a model your way.** Correct a transcript line or a face match, or keep and throw out examples on the
   **Datasets** page. Your corrections become a versioned dataset you can export or use to fine-tune a small model
   (Whisper for your accent, embeddings for your search) on your own machine or a GPU you rent.

<p align="center">
  <img alt="The Datasets page: examples to keep, fix or throw out" src="docs/screenshots/datasets.png" width="420">
  <img alt="A topic page: the people and quotes around a subject" src="docs/screenshots/topic.png" width="420">
</p>

More journeys, one per feature: [docs/FEATURES.md](docs/FEATURES.md). Every model Fusion runs, with its purpose,
size and licence: [docs/models.md](docs/models.md). The full guide: [docs/user/guide.md](docs/user/guide.md).

## A closer look

All screens are from the demo, with invented data.

| | |
|---|---|
| <img alt="The knowledge graph in 3D" src="docs/screenshots/brochure/graph3d.jpg" width="420"><br>**[The graph in 3D, as a tree, as groups](docs/user/graph.md)**, and refined with AI from a selection. | <img alt="A recording's page" src="docs/screenshots/brochure/filetall.jpg" width="420"><br>**[A recording's page](docs/user/recording-page.md)**: chapters, player and transcript, and every tool on the right. |
| <img alt="Ask: quick or deep research" src="docs/screenshots/brochure/askmodes.jpg" width="420"><br>**[Ask](docs/user/ask.md)**: quick answers or deep research with a report, several models, folders and the web. | <img alt="Same or not? with two voices" src="docs/screenshots/brochure/samevoice.jpg" width="420"><br>**[Same or not?](docs/user/same-or-not.md)**: judge two voices, faces or pictures blind; your answers are training data. |
| <img alt="The Learning page" src="docs/screenshots/brochure/learning.jpg" width="420"><br>**[Learning](docs/user/learning.md)**: in the demo, 100 answers trained a faces model that scored 1.000 on held-out answers against 0.889. | <img alt="Open in Label Studio" src="docs/screenshots/brochure/labelstudio.jpg" width="420"><br>**[OpenRefine and Label Studio](docs/user/datasets.md#finish-and-use)**, started for you in a sandbox, changes back as a new draft. |
| <img alt="The Playground" src="docs/screenshots/brochure/playground.jpg" width="420"><br>**[The arena](docs/user/arena.md)**: ask up to three models at once, judge them blind on Better answer?, and see them ranked. | <img alt="The arena leaderboard" src="docs/screenshots/brochure/leaderboard.jpg" width="420"><br>**[Leaderboard](docs/user/arena.md#leaderboard-your-picks-rank-them)**: your picks rank the models by Elo and become fine-tuning rows (demo picks are invented). |
| <img alt="The knowledge editor" src="docs/screenshots/brochure/notes.jpg" width="420"><br>**[Knowledge workspace](docs/user/notes.md)**: a BlockSuite editor on every recording, person and topic, whiteboards, and @ / # links with backlinks. | <img alt="Mood and sounds" src="docs/screenshots/brochure/mood.jpg" width="420"><br>**[Emotion and sentiment](docs/user/mood.md)**: the tone of each line from its words, and SenseVoice's emotion estimate from the voice. |
| <img alt="The Sandboxes page" src="docs/screenshots/brochure/sandboxes.jpg" width="420"><br>**[Sandboxes](docs/user/sandbox.md)**: the microVMs tools run in, on this computer or another of yours. | <img alt="MCP and remote access" src="docs/screenshots/brochure/remote.jpg" width="420"><br>**[Remote access](docs/user/remote-access.md)**: a Cloudflare tunnel for AI apps and for opening Fusion behind a sign-in, and a private mesh for your devices. |

OpenRefine and Label Studio are separate open-source projects (Label Studio is a trademark of HumanSignal, Inc.);
Fusion works with them and is not endorsed by either. Their logos are in [docs/logos](docs/logos/README.md).

## Privacy and architecture

- **Local first.** Your files, the catalogue, the graph, transcripts, faces, voiceprints and datasets stay in
  Fusion's folder on your computer. Built-in nodes run local models; cloud AI is optional and only used when you
  add a provider or a plugin. Every network connection Fusion can make is listed in
  [docs/network.md](docs/network.md).
- **You decide.** Face recognition, screen and microphone capture, the Telegram bot, the tunnel and cloud
  training are all off until you turn them on. Secrets go in the OS keychain, not in files. The web app listens on
  127.0.0.1 and every request needs a token.
- **What we promise and how it's checked:** [PRIVACY.md](PRIVACY.md), the [threat model](docs/threat-model.md) and
  the [latest security scan](docs/security/scan.md).
- **How it's built.** One Rust binary (axum server, SQLite catalogue, whisper.cpp, ONNX and candle models), a React
  web app embedded in it, and a Tauri desktop shell. Workflows are flows of typed nodes you compose on a canvas;
  plugins run as WebAssembly, and anything that needs a full Linux runs in a microVM sandbox. Design decisions are
  recorded as ADRs.

## Feature catalogue and roadmap

Fusion has a lot built. The catalogue in [docs/FEATURES.md](docs/FEATURES.md) lists every feature by area, with user
journeys, and says how far each one has been tested: used for real, tested on a Mac with invented files, or tested
automatically only. The same list with search and filters is on the
[project site](https://fusion.app.adeelahmad.net/).

The **learning loop** runs by itself: your corrections become a versioned dataset, a model trains on it, and when it
does better on examples it never saw, Fusion offers to switch to it. It works in our tests; what's ahead is using it
for real, for speech and chat models most of all.

Who it's for right now: AI engineers, researchers, local-AI enthusiasts and privacy-minded power users who are happy
with an alpha and might want to help.

## Where it started

Fusion grew out of a batch transcriber for Roman Urdu and English recordings, then called pytts. The old name still
works where it was stored: the `pytts` command (a link to `fusion`), `PYTTS_` variables (`FUSION_` ones win), an
existing `~/.config/pytts` home, `pytts://` links and the macOS bundle id `local.pytts.desktop` (kept so existing
installs keep their settings, keychain access and permissions; see [docs/install-macos.md](docs/install-macos.md)).
The original Python app is kept in `pytts/` only as the reference the parity tests are recorded with; Fusion never
runs it.

Build details: brand and design rules in [docs/STYLE_GUIDE.md](docs/STYLE_GUIDE.md); commits, versions and releases
in [docs/releases.md](docs/releases.md).

## Contributing, security and licence

Fusion is [MIT licensed](LICENSE). To help, read [CONTRIBUTING.md](CONTRIBUTING.md); report security problems
privately as [SECURITY.md](SECURITY.md) says; everyone here follows the [code of conduct](CODE_OF_CONDUCT.md).
