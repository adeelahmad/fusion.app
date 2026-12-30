# Build a flow

**A flow is a saved JSON file of nodes and typed connections; you can draw it on the canvas or write it by hand, and both give the same file.**

**What.** How to compose a workflow (a "flow" in the code and the API): on the canvas, and as a saved file in flow format 1. It covers sub-flows, if/else, loops, approvals, triggers and how to test a flow.

**Where.** The canvas is **Workflows › New workflow** (`web/src/pages/FlowEditorPage.tsx`, `web/src/flows/`). Your flows are files at `<home>/flows/<id>.json`, with every earlier version in `<home>/flows/.history/<id>/` (`rust/steps/src/files.rs`). The built-in flows are in `rust/steps/src/builtin.rs`. The format is read and checked by `Flow::from_json` and `Flow::validate` in `rust/flow/src/flow.rs`.

**Why.** Every capability in Fusion is an optional node with a default flow (CLAUDE.md). Flows are how you put nodes together without writing code, and the file format is what agents and plugins write too.

**How.** You pick what the flow takes and when it runs, add nodes from the palette, connect outputs to inputs of a type they take, and save. Saving validates the flow, keeps the old version in the history and gives it the next version number. The engine then runs it per resource, skipping any work it has already done (the memo).

## An example flow

The built-in **Text: key phrases, links, tone, names** flow (`text-analysis`, ADR-087) tidies a document's text once and hands it to four nodes.

```mermaid
flowchart LR
  R(["Document, email or web page"]) --> clean["Tidy text"]
  clean -- text --> keywords["Key phrases"]
  clean -- text --> links["Links and addresses"]
  clean -- text --> tone["Tone of the text"]
  clean -- text --> names["Names in the text"]
  links --> C[("Catalogue")]
  keywords --> C
  tone --> C
  names --> C
```

*The resource enters at the first node; each connection carries a typed value; each node's facts and text go to the catalogue.*

## Compose on the canvas

!!! video "Video coming: Build a workflow on the canvas (2 min)"
    Shows: Workflows › New workflow, finding a step in the palette and dragging it on, a connection of the wrong type being refused, setting a node's settings and For each, ticking Takes and Runs by itself, Save, then Dry run… and Run….

1. Open **Workflows** and press **New workflow**. To change a built-in flow, open it and press **Make a copy**: built-in flows are read-only, and the copy is yours and off until you turn it on.
2. In the side panel, give it a **Name**, tick what it **Takes** (none ticked: everything), and tick how it **Runs by itself** (as files are added, as recordings are added, on a schedule, and the rest; see [Triggers](#triggers)).
3. Add steps from the palette: click one, or drag it onto the canvas. The palette lists steps by role (Sources, Metadata, Derive, Extract, Make, Datasets, Outputs, Control, Search and ask), then by group. Type in **Find a step** to search titles, help, kinds and port types.
4. Connect an output to an input. The canvas refuses a connection whose types don't fit and says why under the pointer. A step with no connection into it starts the flow: each resource the run takes comes in there.
5. Select a step to set its settings (a form made from the step's own schema), its **For each** (run once per element of a list input), and a rule for which resources or input values it takes.
6. Fix anything under **Problems**. A flow with problems isn't run.
7. **Save**. The toast says the version ("Saved as version 2"). **Dry run…** shows how many items each step would get and how many are done already; **Run…** runs it over everything it takes, a collection, a search or files you pick.

The workflow's page, runs and debugging are in [Workflows](../workflows.md).

## The flow file

A flow is one JSON object, flow format 1. This is the built-in `text-analysis` flow as `text_analysis_json()` in `rust/steps/src/builtin.rs` writes it:

```json
{
  "format": 1,
  "id": "text-analysis",
  "version": 1,
  "title": "Text: key phrases, links, tone, names",
  "enabled": true,
  "triggers": ["manual"],
  "takes": {"op": "kind", "any": ["document", "email", "webpage"]},
  "nodes": [
    {"id": "clean", "step": "text.clean", "title": "Tidy text"},
    {"id": "keywords", "step": "text.keywords", "title": "Key phrases"},
    {"id": "links", "step": "text.links", "title": "Links and addresses"},
    {"id": "tone", "step": "text.sentiment", "title": "Tone of the text"},
    {"id": "names", "step": "text.entities", "title": "Names in the text"}
  ],
  "edges": [
    {"from": "clean.text", "to": "keywords.text"},
    {"from": "clean.text", "to": "links.text"},
    {"from": "clean.text", "to": "tone.text"},
    {"from": "clean.text", "to": "names.text"}
  ],
  "layout": {"nodes": {
    "clean": {"x": 0, "y": 160}, "keywords": {"x": 280, "y": 0}, "links": {"x": 280, "y": 110},
    "tone": {"x": 280, "y": 220}, "names": {"x": 280, "y": 330}
  }}
}
```

| Field | What it is | Rule |
|---|---|---|
| `format` | `1` | Added for you by `PUT /api/flows/{id}` when left out |
| `id` | The flow's id | Lower case, digits, `_`, `-`; it becomes the file name. Built-in ids and a few route words (`runs`, `steps`, `types`, `settings`, `validate`, `engine`, `hooks`, `comfyui`) are reserved |
| `version` | Its version | Set by the save: one past the file it replaces |
| `title`, `enabled` | Its name; whether it runs by itself | |
| `triggers` | When it runs by itself | Strings; see [Triggers](#triggers) |
| `takes` | Which resources it takes | A predicate (below) |
| `nodes` | `{id, step, params?, version?, when?, retry?, title?, each?, score?}` | Node ids: letters, digits, `_`, `-`. `step` is a step kind. `version` pins the step's version |
| `edges` | `{from, to, when?}` | Ends written `"node.port"`. `when` makes the edge carry a value only when it holds |
| `layout` | Where the canvas draws each node | Not read by the engine |
| `limits`, `budget` | `max_running`, `priority`; `max_cost` | Optional |
| Flow control | `concurrency`, `throttle`, `rate_limit`, `debounce`, `priority`, `cancel_on`, `retries`, `shadow_of`, `variant` | See [Flow control, events and waits](../flow-control.md) |

Unknown fields are ignored, so a flow a newer build wrote within format 1 still reads. The format is a one-way door (ADR-025).

**Predicates** (`takes`, a node's `when`, an edge's `when`) are `{"op": ...}`: `kind`, `mime` (glob), `ext`, `fact` (with `better_than` a source), `size`, `path` (glob: `*`, `**`, `?`), `collection`, `output` (`{port, test: {path, cmp, value}}`), `all`, `any`, `not`, `always`.

<details markdown="1">
<summary>What validation refuses (1 minute)</summary>

`Flow::validate` (run on save, by `POST /api/flows/validate` and on the canvas) reports, each with where and why:

- an unknown step kind or port;
- an edge whose types don't fit (see [Ports and types](node-reference.md#ports-and-types));
- a second edge into an input that isn't a `List`;
- a cycle, named (`a -> b -> c -> a`);
- a required input nothing feeds (ports bound to the resource are fed by it);
- settings that don't match the step's schema;
- a pinned step version that isn't the registered one;
- bad ids, triggers and predicates.

</details>

**Writing a flow without the canvas.** Agents and scripts use the API (any call needs the token in `<home>/web.token` and the header `X-Fusion: 1`):

| Route | What it does |
|---|---|
| `POST /api/flows/validate` | Body: a flow. Answers `{ok, problems}` |
| `PUT /api/flows/{id}` | Body: the whole flow. Validated, saved, the old file kept in the history; refused with `problems` when it has any |
| `GET /api/flows/{id}?version=N` | A flow, or an earlier version |
| `POST /api/flows/{id}/clone` | An editable copy, off |
| `POST /api/flows/{id}/runs` | `{"scope": {"by": "all"}, "dry_run": true}`; scopes `all`, `collection` (`id`), `search` (`q`), `ids` (`ids`) |
| `GET /api/flows/steps`, `GET /api/flows/types` | Every step's spec; the port-type table |

You can also write `<home>/flows/<id>.json` by hand: the Workflows list reads the folder, and the engine takes the file when Fusion starts (a save through the API or the canvas takes it at once).

## If / else and branches

A branch is a control node whose outputs carry a value on one side only. A node hanging off the side that carried nothing (null) is skipped. To run a node only on one branch without passing it the value, connect the branch to that node's `go` input: every node has one (ADR-061).

From the built-in `transcription-steps` flow: stop at music, go on for speech.

```json
{"id": "is_speech", "step": "control.if", "title": "Not music?",
 "params": {"test": {"op": "output", "port": "value",
                     "test": {"path": "/category", "cmp": "ne", "value": "music_likely"}}}}
```

```json
{"from": "speech_check.facts", "to": "is_speech.value"},
{"from": "is_speech.then", "to": "denoise.go"}
```

| Node | Kind | What it does |
|---|---|---|
| If / else | `control.if` | `test` on its `value`; outputs `then`, `else`, `result` |
| Switch | `control.switch` | Up to 4 `cases`; outputs `case1`..`case4`, `other`, `matched` |
| By kind | `control.by_kind` | The resource out on `audio`, `video`, `image`, `document`, `email`, `webpage` or `other` |
| Merge | `control.merge` | Inputs `a`..`d`; `value` (the first that came), `all` |
| Pick | `control.pick` | A part of a value by JSON pointer |

A node after several branches waits for all of them and gets what came.

## Sub-flows

**Run another flow** (`flow.call`) runs another flow on the same resource and waits for it, so a pipeline made once can be used in many flows. Its setting `flow` is picked from a list on the canvas. It puts out `values` (each of the sub-flow's nodes' outputs, by node id) and `done`. A flow can't call itself, directly or through others.

```json
{"id": "steps", "step": "flow.call", "title": "Transcribe step by step",
 "params": {"flow": "transcription-steps"}}
```

## Loops

Two ways, both built (ADR-061, ADR-086):

- **One step per element.** Set a node's `"each": "<input>"` (on the canvas, **For each** in its panel). It runs once per element of that list input, and its outputs become lists.
- **A loop node that runs a body flow.** **For each (loop)** (`flow.for_each`) runs the body once per element of its `list` input; **Repeat (while / until loop)** (`flow.repeat`) runs it until its `until` test holds, the body says stop, or `max_rounds` (default 100) is reached. The body is an ordinary flow that starts with **Loop input** (`flow.input`) and ends with **Loop result** (`flow.output`).

From the built-in `loop-example` flow:

```json
"nodes": [
  {"id": "start", "step": "flow.input", "title": "Start value", "params": {"value": 0}},
  {"id": "repeat", "step": "flow.repeat", "title": "Repeat until it says stop",
   "params": {"flow": "loop-body-example", "max_rounds": 20}},
  {"id": "list", "step": "flow.input", "title": "The list", "params": {"value": [1, 2, 3]}},
  {"id": "each", "step": "flow.for_each", "title": "For each", "params": {"flow": "loop-body-example"}}
],
"edges": [
  {"from": "start.value", "to": "repeat.value"},
  {"from": "list.value", "to": "each.list"}
]
```

Each round is a run of its own. A flow is never a cycle: loops run the body as a nested run instead. Details, limits and the body example are in [Loops](../nodes/loops.md).

## Approvals

**Ask a person to approve** (`flow.approve`, under Control) stops the run until someone approves or rejects on the Approvals page, in Telegram or through the API. Its outputs `approved` and `rejected` carry the value on one side only, like an if/else. Put it before anything that sends, publishes or spends.

An example you could save (not a built-in flow): find the links in a document, ask before writing them to a file.

```json
{
  "format": 1,
  "id": "links-report",
  "title": "Links, written out after a yes",
  "enabled": false,
  "triggers": ["manual"],
  "takes": {"op": "kind", "any": ["document"]},
  "nodes": [
    {"id": "links", "step": "text.links", "title": "Links and addresses"},
    {"id": "ask", "step": "flow.approve", "title": "Write them out?",
     "params": {"title": "Write the links in {file} to a file?", "timeout_minutes": 1440}},
    {"id": "write", "step": "export.file", "title": "Write a file", "params": {"name": "links"}}
  ],
  "edges": [
    {"from": "links.urls", "to": "ask.value"},
    {"from": "ask.approved", "to": "write.value"}
  ]
}
```

The settings, the record in `approvals.json` and the API are in [Approvals](../approvals.md).

## Triggers

A flow that is on runs by itself as its `triggers` say; any flow can be run by hand.

| Trigger | When it runs |
|---|---|
| `manual` | Only when started by hand or by an agent |
| `resource.added`, `media.added`, `media.transcribed` | As files or recordings are catalogued, or once a recording is transcribed |
| `step.done:<kind>` | After a step of that kind ran on a file in another flow |
| `tag.added:<tag>`, `tag.added` | When a file gets that tag, or any tag |
| `schedule:every <n><s/m/h/d>` | Over everything it takes, at that interval |
| `schedule:at <HH:MM> [on mon,wed,…]` | Over everything it takes, at that time of day where the person is |
| `event:<name>` | The files an event of that name names |

Webhooks that start a run or let a waiting run go on, and the trigger rules in full, are in [Hooks and triggers](../hooks-and-triggers.md). Throttles, debounce, concurrency and waits are in [Flow control, events and waits](../flow-control.md).

## Test it

| How | What it checks | Status |
|---|---|---|
| **Problems** on the canvas, or `POST /api/flows/validate` | Types, cycles, required inputs, settings, ids | ✅ |
| **Dry run…**, or `POST /api/flows/{id}/runs` with `"dry_run": true` | How many items each step would get, and how many are done already; nothing runs | ✅ |
| A run's page: steps, one resource's path, items, timeline | What each step was given and put out, its tries and errors; **Replay from here** | ✅ |
| `rust/steps/src/tests/units.rs` | Every built-in flow compiles against the built-in catalogue | ✅ |
| `rust/tools/flows_e2e.py` | The canvas end to end with the real app in headless Chrome: the built-in flow read-only and copied, a new flow built from the palette with a wrong-type connection refused, saved twice and an old version opened, a dry run, then a run paused, approved, rejected, resumed, cancelled and retried; no page errors | ✅ |
| `rust/tools/loops_e2e.py` | The loop nodes in the palette, the body picked from a list, and the loop example run to its results | ✅ |

Run the end-to-end gates after building the web app and the binary:

```sh
export TMPDIR=$HOME/scratch/tmp
npm --prefix web run build
(cd rust/app && cargo build --release)
python3 rust/tools/flows_e2e.py
python3 rust/tools/loops_e2e.py
```

`flows_e2e.py` runs the real app on a copy of the fixture home (never your own data) in `rust/app/target/flows-e2e` (or `FLOWS_E2E_WORK`), removed at the end unless `KEEP=1`; screenshots go to `FLOWS_E2E_SHOTS`. It tests the canvas and the engine, not your flow: for your own flow, use the dry run and a run on test files.

!!! tip "Adding a built-in flow"
    A built-in flow is a `*_json()` function in `rust/steps/src/builtin.rs`, its id in `RESERVED` and `is_builtin`, and a line in `flows()`. The test in `units.rs` counts the built-in flows and compiles each, so update it too. A new built-in id is a one-way door: it needs an ADR. Refresh `docs/nodes/flows.json` with `rust/tools/nodes_doc.py --save-flows` (see [Build a node](build-a-node.md#step-9-regenerate-the-node-docs)).

## See also

- [Build a node](build-a-node.md) and [Node reference](node-reference.md).
- [Workflows](../workflows.md): the Workflows page, runs and debugging.
- [Hooks and triggers](../hooks-and-triggers.md), [Flow control, events and waits](../flow-control.md), [Approvals](../approvals.md), [Loops](../nodes/loops.md).
- [Every workflow step](../nodes/catalogue.md).
