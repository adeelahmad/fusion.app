# Glossary

**Every word Fusion's pages and docs use for you, A to Z.**

**What.** The user-facing terms, with what each means and where you meet it. **Where.** Built from
`rust/GLOSSARY.md` (which also gives each term's name in the Rust code) and the user docs. **Why.** Some words have
two meanings in Fusion (node, kind, source); this page says both. **How.** Find the word; follow the link for more.

```mermaid
flowchart LR
  res[Resource] --> wf[Workflow]
  wf --> per((Person))
  wf --> ent[Entity]
  per --> ds[Dataset]
  ent --> ds
  ds --> ad[Adapter]
```

*The main nouns, in the order a file meets them.*

| Term | Meaning | Where you see it |
|---|---|---|
| Adapter | A small trained add-on that changes how a model behaves (faces, voices, pictures, embeddings, Whisper LoRA). Switched in only when it scores better | [Learning](datasets-and-learning.md) |
| AI model (Settings › AI) | The chat model used for Ask, summaries, guesses and making data: local by default, or a provider you choose | [Models](../models.md) |
| Approval | A step that waits for you to press Approve or Reject, on the Approvals page or in Telegram | [Approvals](../approvals.md) |
| Area | A home for a part of your life you keep up, with no end (Family, Work) | [Organising](organising.md) |
| Ask | The page where you ask questions and get answers that cite your recordings and files | [Ask](../user/ask.md) |
| Ask run | One question on the Ask page, with its steps; Stop keeps its checkpoint, Continue goes on from it. Not a workflow run | [Ask](../user/ask.md) |
| Catalogue | The SQLite database of everything Fusion knows (`pytts.db` in Fusion's home folder) | [Architecture](../architecture.md) |
| Chapter | A titled stretch of a recording | [A recording's page](../user/recording-page.md) |
| Collection | A named set of recordings, picked by hand or by a rule; shown as `#name` | [The full guide](../user/guide.md) |
| Dataset | A set of examples that teach a model, in versions | [Datasets](../user/datasets.md) |
| Derivative | Something a step made from a resource and kept: a keyframe, OCR text, a caption, faces | [Resources](resources.md) |
| Draft | A dataset's newest version while you are still keeping and throwing out examples | [Datasets and learning](datasets-and-learning.md) |
| Entity | A thing in the knowledge graph: a person, place, organisation, event or idea | [The graph](../user/graph.md) |
| Eval set | Held-out examples carved from a finished version, used to compare a base and a tuned model | [Fine-tuning and evals](../user/fine-tuning-and-evals.md) |
| Evidence | The transcript lines or passages that show a link in the graph | [The graph](../user/graph.md) |
| Example (row) | One item in a dataset: something someone asks and a good answer | [Datasets](../user/datasets.md) |
| Face print | A face recognition embedding (SFace) of one face, used to match it to a person | [Faces](../user/faces.md) |
| Fact | Something known about a resource (date, place, title), with the source it came from | [Resources](resources.md) |
| Field | A field of your own on a recording, collection, person, thing or link | [The full guide](../user/guide.md#fields) |
| Finish (freeze) | Fixing a dataset version so it never changes; its digest names exactly its kept examples | [Datasets](../user/datasets.md) |
| Fusion's metadata | What Fusion writes into each copy in the default store (ids, lineage, tags, people, homes, the original's checksum), as XMP | [Metadata in your archive](../user/archive-metadata.md) |
| Graph | The knowledge graph: the people and things in your data and the links between them | [The graph](../user/graph.md) |
| Group | A cluster of closely linked things in the graph; also a set of lookalike faces on the Faces page | [The graph](../user/graph.md), [Faces](../user/faces.md) |
| Highlight | A marked passage in a transcript | [The full guide](../user/guide.md#highlights-and-comments) |
| Home | Where a thing belongs for you: a project, area or resource | [Homes](../user/homes.md) |
| Item | One node working on one file within a run | [Workflows](flows.md) |
| Job | A long action running in the background, shown under Jobs at the top right | [Background jobs](../user/background-jobs.md) |
| Kind (of resource) | What sort of file a resource is: audio, video, image, document, email and so on | [Resources](resources.md) |
| Kind (of thing) | What a thing in the graph is: Person, Place, Event, or a kind of your own | [Kinds](../user/kinds.md) |
| Learning loop | Corrections, a dataset version, training, scoring on held-out answers, switching only when better | [Learning](../user/learning.md) |
| Line (segment) | One line of a transcript, with its time and speaker | [A recording's page](../user/recording-page.md) |
| Masking | Replacing names, email addresses, numbers and other personal details in a dataset with pseudonyms | [Datasets and learning](datasets-and-learning.md) |
| MCP server | Fusion's read-only tools for AI apps such as ChatGPT and Claude | [MCP](../user/mcp.md) |
| Memo | Fusion's record of work already done, so the same step never runs twice on the same bytes | [Workflows](flows.md) |
| Merge | Making two people (or two graph things) one, with everything that was theirs; can be undone | [People](people.md) |
| Mesh | A private network between your Fusion machines and devices, run by Fusion itself | [Mesh](../user/mesh.md) |
| Namespace | A separate space inside Fusion (Work, Home, Demo) with its own data and settings | [Namespaces](../user/namespaces.md) |
| Node (machine) | Another computer running Fusion that shares the work, linked over an encrypted connection | [Nodes](../user/nodes.md) |
| Node (step) | One step on the workflow canvas, with typed inputs and outputs and a role | [Workflows](flows.md) |
| Note | A page you write under **Notes**, with pages inside it; a Markdown file in Fusion's folder. Also your own notes on a recording, person, topic or home, in the knowledge editor | [Notes](../user/notes.md) |
| Person (voice) | One record for someone across every recording, picture and message: voices, faces, names, mentions | [People](people.md) |
| Plugin | An add-on that brings nodes or settings, run as WebAssembly inside Fusion by default (an outside program only if you allow it) | [Extend Fusion](../extend/index.md) |
| Project | A home for something you finish, with a status and a regular review | [Homes](../user/homes.md) |
| Remote | A storage account reached through rclone (S3, Drive, SFTP...), usable as a watched folder or for backups | [The full guide](../user/guide.md#storage-remotes-a-secure-store-caches) |
| Resource | Any file Fusion takes in or makes, or a part of one | [Resources](resources.md) |
| Resource (home) | A home for a subject you collect things about | [Homes](../user/homes.md) |
| Role | What sort of job a node does (source, meta, derive, extract, make, dataset, output, control, query) | [Workflows](flows.md) |
| Rule | A collection's search text, such as `said contains budget` | [The full guide](../user/guide.md) |
| Run | One time a workflow ran, over the files its trigger or you gave it | [Workflows](flows.md) |
| Sandbox | A small virtual machine that tools needing a full Linux run in | [Sandboxes](../user/sandbox.md) |
| Source (of facts) | Where a fact came from: you, the file, a sidecar, the file system, a step, a model; the first wins | [Resources](resources.md) |
| Source (of files) | Where files come in: a watched folder, an email account, screen capture | [Resources](resources.md) |
| Speaker | A voice within one recording (S1, S2), named or not | [People](people.md) |
| Split | The train, validation or test part of a dataset | [Datasets](../user/datasets.md) |
| Tag | A short lower-case label on a file, such as `invoice` | [Organising](organising.md) |
| Topic | A people-free thing the graph found (a place, event, project or idea), or one you added | [Topics](../user/topics.md) |
| Trigger | What starts a workflow by itself: new files, a schedule, a tag, an event, a webhook | [Hooks and triggers](../hooks-and-triggers.md) |
| Turn | A stretch of one speaker talking in a recording | [The full guide](../user/guide.md) |
| Version (transcript) | A saved state of a transcript; a batch of edits can be undone | [A recording's page](../user/recording-page.md) |
| Voiceprint | A CAM++ embedding of a speaker's voice, used to find the same person elsewhere | [People](people.md) |
| Watched folder | A folder (local, or an rclone `remote:path`) Fusion watches for new files | [Quick start](../get-started/index.md) |
| Webhook | An address another program calls to start a workflow, or to let a waiting run go on | [Hooks and triggers](../hooks-and-triggers.md) |
| Workflow (flow) | Nodes joined on a canvas that say what Fusion does with what it takes in | [Workflows](../workflows.md) |

## See also

- [Concepts](index.md)
- [`rust/GLOSSARY.md`](https://github.com/adeelahmad/fusion.app/blob/master/rust/GLOSSARY.md): the same words with
  their names in the code.
