# Fusion: Knowledge Transfer from Humans to AI

**Turn your knowledge into AI models you own.**

Most AI apps help you use what AI already knows. Fusion works the other way: it helps AI learn what you know, on
machines you own. It takes in your recordings, videos, pictures, documents and email, understands them with models
that run on your computer, connects them around the people in them, and turns your corrections into datasets and
small models that stay yours. Where it's going, and how far it has got: [the vision](VISION.md).

**One application. Multiple machines. One private, self-managed AI infrastructure.**

!!! warning "Public alpha (0.6.0)"
    Fusion runs every day for its maintainer, but it is early. It runs on Mac (Apple Silicon), Linux and
    Windows (x86-64); the Windows build is new, and nobody has used it on their own PC yet. Check
    [the feature list](FEATURES.md) before you rely on a feature, and keep backups of anything that matters.

**What.** One program, `fusion`: the command line, the server and the web app in a single binary, with a desktop
app around it on the Mac. Nothing else to install; models download on first use, checked against a checksum.

**Where.** On your own computer, and on other machines of yours if you add them. Your files, the catalogue, the
graph, voiceprints, faces and datasets stay in Fusion's folder. Nothing leaves unless you pick a service that sends it.

**Why.** What you know lives in your meetings, calls, notes and mail. Fusion makes that searchable, then lets you
teach small models from it, so the models learn your words, your people and your way of working.

**How.** A loop you go round again and again:

```mermaid
flowchart LR
  cap[Capture] --> und[Understand]
  und --> hub((People at the hub))
  hub --> org[Organise]
  org --> ds[Make datasets]
  ds --> train[Train models you own]
  train --> use[Use them in Fusion]
  use --> cap
```

*Files come in, local models read them, everything links to the people in it, and your corrections become the
datasets that train the next, better model.*

| Stage | What happens | Read more |
|---|---|---|
| Capture | Watched folders, email accounts and screen capture bring files in | [Resources](concepts/resources.md) |
| Understand | Transcripts, speakers, faces, text in pictures and documents, scenes, sounds | [Models](models.md) |
| People at the hub | Voices, faces, names and mentions point to one person | [People](concepts/people.md) |
| Organise | Namespaces, homes, kinds, tags and topics | [Organising](concepts/organising.md) |
| Make datasets | Corrections and examples become versioned, masked datasets | [Datasets and learning](concepts/datasets-and-learning.md) |
| Train and use | Small adapters trained and checked on held-out data, switched in only when better | [Datasets and learning](concepts/datasets-and-learning.md) |

!!! video "Video coming: Fusion in two minutes (2 min)"
    Shows: Explore the demo on the first screen, a search that plays a recording from the matching word, a person's
    page with their voice and faces, a workflow on the canvas, and a correction landing in a dataset.

## Start here

| I want to... | Start with | Then |
|---|---|---|
| **Use it** | [Quick start](get-started/index.md) | [Getting around](user/getting-around.md), [the full guide](user/guide.md), [install on a Mac](install-macos.md) |
| **Understand how it works** | [Concepts](concepts/index.md) | [Architecture](architecture.md), [the glossary](concepts/glossary.md) |
| **Extend it** | [Extend Fusion](extend/index.md) | [Build a node](extend/build-a-node.md), [build a plugin](extend/build-a-plugin.md), [API and MCP](extend/api-and-mcp.md) |
| **Know it is safe** | [Security](security/index.md) | [Threat model](threat-model.md), [every network connection](network.md) |

## Status

Honest labels, from [the feature list](FEATURES.md): ✅ built and used for real on a real device, ⚙️ built and
tested automatically but not yet used for real (or limited, as noted), 💡 planned only.

| Area | Status | Notes |
|---|---|---|
| Transcription, speakers and voice search | ✅ | whisper.cpp on your computer; in daily use on the maintainer's Mac |
| Search by words, meaning and spelling variants | ✅ | Search by meaning over documents, email and text in pictures is ⚙️ |
| Knowledge graph, people, merge and unmerge | ✅ | |
| Workflows on a canvas (nodes, triggers, runs, control flow) | ✅ | Loop nodes and flow control are ⚙️ |
| WebAssembly plugins | ✅ | The compute plugins (rented GPUs) are not in the release: build them with `make plugins` |
| Datasets: masking, review, frozen versions, JSON Lines export | ✅ | |
| Fine-tune the embedding model (search by meaning) | ✅ | Trained inside Fusion, no GPU needed |
| Pictures, faces, video keyframes, documents, email | ⚙️ | Tested on a Mac with invented files; not yet used for real |
| Namespaces, homes and kinds | ⚙️ | Merged 8 to 13 Dec 2026 |
| The Learning page: faces, voices, pictures, search, speech and answers | ⚙️ | Works in our tests |
| Whisper fine-tuning, chat-model fine-tuning, rented GPUs | ⚙️ | Experimental: built, never run for real |
| Other machines of yours as nodes, and the mesh | ⚙️ | Built, not yet verified on real devices |
| MCP server for ChatGPT, Claude and other assistants | ✅ | Read-only tools; OAuth 2.1 sign-in for remote apps is ⚙️ |
| The whole learning loop running by itself | ⚙️ | Built; training a speech or chat model through it hasn't been run for real yet |
| Auto-scaling over your machines and the cloud | ⚙️ | For transcription steps in workflows; tested with pretend machines |
| Windows release | ⚙️ | New in 0.6.0: opens in the browser, no sandbox yet; an installer with its own window comes with the next release |

Every model Fusion runs, with its size and licence, is on [the models page](models.md). How many steps each feature
takes from nothing is on [the setup steps page](setup-steps.md).

## Next

- [Quick start](get-started/index.md): from download to your first searchable recording.
- [Concepts](concepts/index.md): the handful of ideas everything else is built on.
- [Planned videos](videos.md): the screen recordings this site will get.
- Source code: [adeelahmad/fusion.app](https://github.com/adeelahmad/fusion.app/blob/master/README.md) (MIT licence).
