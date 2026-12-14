# Workflows, nodes, triggers and runs

**A workflow is what Fusion does with what it takes in, drawn as nodes on a canvas and recorded as runs.**

**What.** A **workflow** ("flow" in the code and API) is a set of **nodes** joined by typed connections. **Triggers**
say when it runs by itself. Each time it runs is a **run**, made of **items**: one node working on one file.

**Where.** **Workflows** in the top bar: the list, **Runs**, **Webhooks**, **Approvals**, **Sandboxes** and
**System**. The engine is `rust/flow` (fusion-flow); its state is kept in `<home>/flows.db`.

**Why.** Every capability is an optional node with a default workflow, never a separate subsystem. You can see each
step, change it, and add your own without new machinery.

**How.** A trigger (a new file, a schedule, a tag, a webhook, or your click) starts a run. The engine sends each file
through the nodes, skips work already done for the same bytes, retries what failed, and records every step.

```mermaid
flowchart LR
  trig[Trigger] --> run[Run]
  run --> n1[Node]
  n1 --> n2[Node]
  n2 --> out[Facts, text, files]
  run --> log[Items and events]
```

*A trigger starts a run; each file goes through the nodes, and every step is recorded.*

## Nodes

A node does one job: transcribe, find faces, read the text on a picture, ask a model, branch on a fact, tag a file,
send a notification. Its inputs and outputs are typed, so the canvas refuses a connection that can't work. Each node
has one of nine **roles**, which decide where its results land:

| Role | What it does | Example |
|---|---|---|
| Source | Brings resources in | Watched folders |
| Meta | Reads what a file says about itself | Picture metadata, sidecars |
| Derive | Changes the form | Keyframes, thumbnails, mailbox parts |
| Extract | Reads the meaning | Speech, OCR, captions, embeddings |
| Make | Makes something new | An answer from a model |
| Dataset | Builds a dataset | Select, mask, pairs, split, freeze, export |
| Output | Sends something out of Fusion | A notification, a copy, a request |
| Control | Steers the run | If / else, switch, for each, approve |
| Query | Searches and asks; writes nothing | Search by tags, the graph, content |

The roles are in `rust/flow/src/step.rs` (ADR-033). Every node, with its settings: [Nodes and flows](../nodes/catalogue.md).

## Built-in workflows

Fusion ships workflows for what it does by default: `transcription` (today's audio pipeline, shown as a workflow),
`pictures`, `picture-faces` and `video-faces` (while face recognition is on), the learning loops and more. Built-in
workflows are read-only: **Make a copy** to change one. A watched folder's settings can keep a workflow off its files.

## Triggers

| Trigger | When it runs |
|---|---|
| By hand | Only when you (or an agent) start it |
| Files added | Each file catalogued |
| Recordings added | Each recording catalogued |
| Recordings transcribed | Each recording once it is transcribed |
| After a step elsewhere | Each file a step of that kind ran on in another workflow |
| A tag is added | Each file that gets that tag (or any tag) |
| On a schedule | Over everything it takes, every so often (`every 6h`) |
| On an event | The files an event of that name names |
| A webhook | Another program calls its address |

The list is `Trigger` in `rust/flow/src/flow.rs`. Details: [Hooks and triggers](../hooks-and-triggers.md).

## Runs and items

A run moves through running, paused, done, cancelled or failed. Each item (one node on one file) is ready, running,
waiting, set to retry, blocked (it needs something, such as ffmpeg), done, skipped, failed or cancelled. On a run's page you can pause, resume, cancel and retry it, follow one file
through every step, see what each step was given and put out, and **replay from** a step.

```mermaid
stateDiagram-v2
  [*] --> Ready
  Ready --> Running
  Running --> Done
  Running --> Retry: failed, tries left
  Retry --> Ready
  Running --> Failed: no tries left
  Running --> Waiting: needs a person
  Waiting --> Ready: Approve
```

*An item that fails is tried again later; one that needs a person waits for Approve or Reject.*

- **Dry run** shows how many items each step would get, and how many are already done.
- **Never twice:** each step's work is remembered by a memo key (the step, its version, its settings and the bytes it
  read), so the same work is never repeated, and a crash never writes anything twice.
- **Lanes:** work goes to a GPU, CPU, I/O or remote lane, so transcription keeps the GPU busy while other steps run.
- **People in the loop:** an **Approve** node holds an item until you answer on the Approvals page or in Telegram.

!!! video "Video coming: Build a flow on the canvas (2 min)"
    Shows: copying a built-in workflow, dragging in a node, a refused connection, a dry run, a run's page, and
    replaying one file from a step.

## See also

- [Workflows](../workflows.md): the pages, step by step.
- [Flow control, events and waits](../flow-control.md) and [Approvals](../approvals.md).
- [Build a flow](../extend/build-a-flow.md) and [Build a node](../extend/build-a-node.md).
- [Flow engine](../architecture/flow-engine.md): how it is built.
