# Node reference

**Everything a node declares, and everything the engine does with it: ports, roles, settings, memo keys, retries, leases, and the rules a node must keep.**

**What.** The contract between a node (a "step" in the code) and Fusion's flow engine, as built. Use it beside the tutorial, [Build a node](build-a-node.md).

**Where.** The contract is fusion-flow: `rust/flow/src/step.rs` (`Step`, `StepSpec`, `Role`, `StepCtx`, `StepOutputs`), `rust/flow/src/types.rs` (`PortType`, `Port`), `rust/flow/src/error.rs` (`StepError`, `FailureClass`), `rust/flow/src/retry.rs`, `rust/flow/src/memo.rs` and `rust/flow/src/params.rs`. Built-in nodes are in `rust/steps/src/`; plugin nodes reach the same contract through `rust/flow/src/contract.rs`.

**Why.** A node declares what it is; the core does the rest the same way for every node, built-in or plugin (ADR-033). That is what lets a new node need no core change.

**How.** The engine reads the `StepSpec` when the node is registered and when a flow is compiled, then calls `Step::run` per resource (or per shard) and checks what comes back before the catalogue keeps it.

## An item's life

One node working on one resource (or one shard of it) is an **item**, a row in `<home>/flows.db`.

```mermaid
stateDiagram-v2
  [*] --> ready: inputs complete
  ready --> running: claimed with a lease
  running --> done: committed
  running --> cached: memo hit
  running --> skipped: required input empty
  running --> retry: transient or rate limited
  retry --> ready: wait over
  running --> blocked: needs a tool or server
  blocked --> ready: re-check or capability back
  running --> waiting: review or approval
  waiting --> ready: approved
  running --> sharded: split into shards
  sharded --> done: all shards finished
  running --> failed: permanent, out of tries, 2 crashes
  done --> [*]
  cached --> [*]
  failed --> [*]
```

*Each item moves through these states; the class of a `StepError` decides which arrow a failure takes.*

## The `Step` trait

| Method | Default | Override it to |
|---|---|---|
| `spec(&self) -> &StepSpec` | none (required) | Return the spec built in `new()` |
| `run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError>` | none (required, async) | Do the work |
| `ready(&self, env: &StepEnv) -> Readiness` | `Ready` | Say `Readiness::Blocked("ffprobe".into())` when a tool or model is missing (looked at before each item; the palette shows "Needs ffprobe") |
| `lane(&self, params: &Value) -> String` | the spec's lane | Give each server its own lane (`remote:<server>`), as the LLM steps and `http.request` do |
| `memo_extra(&self, params, resource, inputs, env) -> Option<Value>` | `None` | Add what the outputs depend on beside settings and edges to the memo key, as `@extra` |
| `memory_mb(&self, params: &Value) -> Option<u64>` | the spec's `memory_mb` | Size memory from a setting (ADR-053) |
| `shards(&self, ctx, inputs) -> Result<Vec<Shard>, StepError>` | one, the whole | Cut one resource's work into items of their own (a sequence's frame ranges) |
| `merge(&self, parts: Vec<(Shard, Values)>) -> Result<Values, StepError>` | arrays put end to end (`merge_values`) | Join shard values another way |

## `StepSpec` fields

| Field | Builder | What it means |
|---|---|---|
| `kind` | `StepSpec::new(kind, ..)` | The node's name; saved flows carry it. Never changes |
| `version` | `StepSpec::new(.., version, ..)` | Bumped when outputs change for the same inputs and settings; part of the memo key. Starts at 1 |
| `class` | `StepSpec::new(.., .., class)` | The lane: `Class::Gpu`, `Cpu`, `Io`, `Remote` |
| `title`, `doc` | `.title()`, `.doc()` | The palette's name and help text, in plain English |
| `group` | `.group("take-in/text")` | Where the palette lists it within its role |
| `role` | `.role(Role::Extract)` | What the core keeps from it (below). Default `Derive` |
| `inputs`, `outputs` | `.input(Port)`, `.output(Port)` | Typed ports (below) |
| `params` | `.params(json!({...}))` | Settings, as a JSON Schema object (below) |
| `remote` | `.remote("comfyui:main")` | For `Class::Remote`: the server, which names the lane |
| `accepts` | `.accepts(Predicate)` | Which resources it takes (kinds, mimes); others skip it. Looks at the resource only |
| `map_over` | `.map_over("frames")` | An input it fans out over in shards of 256 elements (`MAP_CHUNK`) |
| `batch` | `.batch(n)` | Items per call on the GPU (at least 1) |
| `source_first` | `.source_first("gps")` | Skip when a source better than a model already has this fact |
| `retry` | `.retry(RetryPolicy)` | Its own waits and caps (below) |
| `memo` | `.memo(false)` | Default on. Off for nodes that look elsewhere (file system, clock) or act |
| `gate` | `.gate(true)` | A review node: its items wait for an approval |
| `memory_mb` | `.memory_mb(mb)` | What an item holds in memory; it starts only when the memory budget has room |

`StepSpec::check` runs when the node is registered and refuses: a bad kind, version 0, a bad or repeated port name, a `map_over` that names no input, `batch` 0, `params` that isn't a JSON Schema object, an `Output` node with the memo on, and an `accepts` that tests outputs.

## Ports and types

A port is `Port::new(name, PortType)`, optionally `.optional()` (an input that may be empty) and `.doc("...")`. The canvas refuses a connection whose types don't fit, using the table `GET /api/flows/types` serves (`PortType::table()`); the engine checks the same when a flow is saved.

<details markdown="1">
<summary>All 35 port types, and List (1 minute)</summary>

| Family | Types | Notes |
|---|---|---|
| Resources | `Resource`, `File`, `Audio`, `Video`, `Image`, `Sequence`, `Document`, `Email`, `Mailbox`, `WebPage` | A port bound to the resource itself; a resource of kind `audio` arrives as `Audio`, and so on (`PortType::for_kind`) |
| Media in between | `Pcm`, `Spans`, `Scenes`, `FrameSet`, `Pages` | `Pcm` is `{"pcm": key, "seconds", "sr", "map"}` (ADR-061); `Spans` is `{"spans": [[start, end], ...]}` |
| Speech and people | `Transcript`, `Speakers`, `Voiceprints` | |
| Meaning | `Tags`, `Facts`, `Text`, `TextBlocks`, `Detections`, `Embedding`, `Entities` | |
| Datasets | `Selection`, `Passages`, `Examples`, `DatasetVersion`, `Collection` | |
| Models | `Answer`, `Prompt` | |
| Generic | `Json`, `Signal`, `Any` | `Signal` is a pulse; `Any` is checked when it runs |
| Lists | `List<T>` | `PortType::Image.list()`; several edges may end at a `List` input |

</details>

**What an input takes** (`PortType::accepts`):

| Input | Takes |
|---|---|
| Any type | The same type; `Any` either way |
| `Signal`, `Json` | Anything |
| `Resource` | A resource of any kind; a port of one kind (`Image`) takes `Resource` too, checked when it runs |
| `File` | Any resource (its file) |
| `Audio` | `Video` too (its sound) |
| `Text` | `Transcript`, `Answer`, `Prompt`, `TextBlocks` |
| `Prompt` | `Text` |
| `List<T>` | `List<U>`, or a single `U`, when `T` takes `U` |
| A `map_over` input | Also a type whose element it takes (`FrameSet`, `Sequence` and `Pages` hold `Image`; `Mailbox` holds `Email`) |

**Inputs every node has.** Besides its own ports, every node has an input `go` (ADR-061): with edges into `<node>.go`, the node runs only when one of them carried a value, and what came is not given to the step. A flow node may also set `"each": "<input>"` to run once per element of a list input; its outputs are then lists. Neither needs anything from the node's code.

**Values a node is given.** `Inputs` is a map by port name. An edge fills the port it ends at; a `List` port gets an array; a resource port nothing feeds gets the resource as JSON. A node with a required input left empty is `skipped`.

## Roles

What a node is for. The core keeps each role's outputs the same way for built-in and plugin nodes (ADR-033, `Role::writes`). Only the palette and the API name a role; saved flows name a node's kind, never its role.

| Role | Palette heading | May keep, besides values | Example |
|---|---|---|---|
| `source` | Sources | facts, derived files, text, found resources | `source.watched_folders` |
| `meta` | Metadata | facts | `meta.probe`, `image.phash` |
| `derive` | Derive | facts, derived files, found resources | `text.clean`, `video.frames` |
| `extract` | Extract | facts, derived files, text | `text.links`, `image.ocr` |
| `make` | Make | facts, derived files, made things | `llm.prompt`, `frames.pdf` |
| `dataset` | Datasets | facts, derived files | `data.split`, `export.boxes` |
| `output` | Outputs | values only; memo must be off | `http.request`, `export.file` |
| `control` | Control | values only | `control.if`, `flow.approve` |
| `query` | Search and ask | values only | `llm.ask`, `search.images` |

- A node that writes more than its role allows fails its item for good, kind `role`, with a message naming what it wrote.
- "Derive changes the form; extract reads the meaning."
- An output node gets `ctx.idempotency_key()`, the same on every try of its item, to send with what it sends.
- Metadata and tag changes (`StepOutputs::meta`) count as facts.
- A plugin node's memo default follows its role: off for source, output, control and query.
- `step` and `sink`, the names before ADR-033, are still read, as `derive` and `output`.

## Outputs

`StepOutputs` is what `run` gives back. The engine checks it, then the output store writes it and the memo row in one catalogue transaction.

| Field | Type | What the catalogue keeps |
|---|---|---|
| `values` | port name to JSON | Values for the nodes after it. Only declared output ports; another fails the item |
| `facts` | `Vec<NewFacts>` | Facts with their source (`FactSource::Derived`, ...) and producer `<kind>@<version>` |
| `texts` | `Vec<NewText>` | Text to index, with a kind (`link`, `keyword`, `ocr`, ...) and optional time or page |
| `derivatives` | `Vec<NewDerivative>` | Files and inline data (frames, OCR blocks), moved from the work folder into the derived store |
| `children` | `Vec<NewResource>` | Resources found inside this one; they enter the same run |
| `made` | `Vec<NewMade>` | Things made, with executor, model, prompt and settings |
| `cost` | `Option<f64>` | What paid calls cost, counted against the run's budget |
| `meta` | `Option<MetaChange>` | Changes to the resource's own metadata and tags (ADR-066) |

Write files only in `ctx.work_dir` (make it when you need it); the output store moves those it is told about and the folder goes when the item finishes.

## Settings (params)

A node's settings are a JSON Schema object in `params`. The engine checks a flow's node settings against it (`rust/flow/src/params.rs`) and the canvas builds the node's form from it (`web/src/flows/ParamsForm.tsx`).

| Keyword | Checked by the engine | Shown on the canvas as |
|---|---|---|
| `type` (`string`, `number`, `integer`, `boolean`, `object`, `array`, `null`) | ✅ | Text field, number field, switch |
| `enum` | ✅ | A picker |
| `minimum`, `maximum`, `exclusiveMinimum`, `exclusiveMaximum` | ✅ | Number field limits |
| `minLength`, `maxLength`, `minItems`, `maxItems` | ✅ | A text area when `maxLength` is over 160 |
| `properties`, `required`, `additionalProperties`, `items`, `const` | ✅ | |
| `default` | Filled in before `run` | "Default: ..." and a **Use the default** button |
| `title`, `description` | | The field's label and help |
| `format: "textarea"` | | A text area |
| `"x-pick": "flow"` | | A picker of the workflows (used by `flow.call` and the loops) |
| `"x-choices": [...]` on an array | | A row of checkboxes |
| `"x-names": {"value": "Name"}` on an `enum` | | Each choice shown by its name |

Unknown keywords are left alone. A setting left at its default is not written to the flow, and is left out of the memo key.

## Memo keys

The memo key is a one-way door (ADR-025): changing the recipe would run every cached step again. It is `fusion_flow::memo::key`, the lower-case hex SHA-256 of:

```text
<kind>|<version>|<params>|<inputs>|<shard>
```

| Part | What goes in |
|---|---|
| `kind`, `version` | The spec's |
| `params` | The node's settings **without those equal to their default**, as canonical JSON (keys sorted, no spaces) |
| `inputs` | A canonical JSON object that always has `@resource` (`sha256:<file hash>`, or `ck:<content key>`), and `json:<sha256>` for each input an edge fed. With `memo_extra`, also `@extra` |
| `shard` | The shard's key, `""` for the whole resource |

- A resource with neither a file hash nor a content key isn't memoized.
- Upstream values should name content by digest, not by row ids, so keys match across copies of a file.
- A sharded node keeps its whole key too, its merged values under it with the shards' keys as `parts`.
- A permanent failure is not remembered by key: it is tried again when asked, or when the resource is fed again.
- **When to bump the version:** whenever the outputs change for the same inputs and settings. When to use `memo_extra`: whenever they depend on something else (a model picked in Settings › AI, text read off the resource that can change while the file doesn't).
- **When to turn the memo off:** the node reads the file system or the clock, or acts on the world. `text.embed` turns it off: it writes to the search-by-meaning index itself, outside its outputs.

## Retries, failures and leases

**Failure classes** (`StepError` constructors in `rust/flow/src/error.rs`):

| Class | Constructor | What the engine does |
|---|---|---|
| Transient | `StepError::transient(msg)` | Tries again after the policy's waits, then fails ("busy (after 3 tries)") |
| Rate limited | `StepError::rate_limited(secs, msg)` | Tries again after Retry-After |
| Pending | `StepError::pending(secs, msg)` | Calls again after `secs` with its checkpoint; no try counted |
| Permanent | `StepError::permanent(msg)` | Fails |
| Blocked | `StepError::blocked(needs, msg)` | Waits without counting a try; re-checked every 600 s and at once on a capability event. `<server>:down` is re-checked one item at a time (15 s doubling to 300 s, ADR-029) |
| Crash | `StepError::crash(msg)`, or a panic | Counted; at `max_crashes` the item fails for good |
| Cancelled | `StepError::cancelled()`, `StepError::paused()` | Cancelled, or back to ready on a pause or a stop |

Add `.with_kind("timeout")` for a short kind and `.with_detail(...)` for a stderr tail.

**The retry policy** (`RetryPolicy`, default in `rust/flow/src/retry.rs`):

| Field | Default | Meaning |
|---|---|---|
| `waits_s` | `[60, 300, 1800]` | The wait before each try after the first |
| `jitter` | `0.2` | Each wait moves by up to 20% either way |
| `max_crashes` | `2` | Crashes before the item fails for good |
| `blocked_recheck_s` | `600` | How often a blocked item looks again |

A node sets its own with `.retry(...)`, and a flow node can set one too (`"retry": {"waits_s": [60], "jitter": 0.2}`). A flow's top-level `retries` applies to every step that sets none of its own. The engine's limits (Engine settings, flows.json) cap every step's tries with `max_retries`, and `retry_waits_s` replaces the waits of steps that keep the built-in policy.

**Leases.** A claim marks an item `running` with the runner's id as its lease for 90 s (`lease_s`), renewed every 30 s (`heartbeat_s`). At start, items left running go back to ready; if the last shutdown wasn't clean each counts a crash. An item whose outputs the catalogue already took before a stop is finished from the commit ledger, not run again (ADR-035).

**Cancel and pause.** Check `ctx.cancel` in long work (or use `crate::meta::blocking`, which does). A step that ignores a cancel is aborted after 10 s (`cancel_grace_s`). On a pause, `ctx.checkpoint.save(...)` answers `paused`; return that error and the item goes back to ready with its checkpoint, to go on from there.

**Logs and progress.** `(ctx.progress)(0.5)` moves the item's bar; `ctx.log("info", "msg", json!({...}))` adds a line to the run's trace.

## What a node may and may not do

| Rule | Why | Source |
|---|---|---|
| No new node infers emotion, age, gender or other personal traits from faces or voices | People are the hub, and their traits are not Fusion's to guess. The existing SenseVoice line tags stay as they are | CLAUDE.md non-negotiable 6; ADR-061, ADR-087 |
| Face recognition is opt-in and local | The face flows run by themselves only while recognition is on (`builtin::runs_by_itself`) | CLAUDE.md; ADR-049 |
| Built-in nodes run local models; cloud AI services come only as plugins | Local first. Model endpoints in Settings › AI stay switchable | CLAUDE.md non-negotiable 2 |
| No Python, Java or other runtime at run time; models download on first use, pinned by checksum | One binary | CLAUDE.md non-negotiable 1 |
| Keep only what the role allows | The core handles each role's output the same way | ADR-033 |
| Write files only in the work folder, or under `<home>/exports/<resource id>/` for an export node | The derived store is laid out by memo key | ADR-025, ADR-087 |
| No `unwrap`, `expect` or `panic!` on fallible paths; no `unsafe` without `// SAFETY:` | fusion-steps denies them outside tests (`#![forbid(unsafe_code)]` there) | CLAUDE.md; `rust/steps/src/lib.rs` |
| No new service, queue or database; a capability is an optional node with a default flow | Keep it simple | CLAUDE.md non-negotiable 4 |
| Never use the owner's real data in tests; copy a fixture before opening it | Never break the owner's data | CLAUDE.md |

`text.sentiment` shows the line in practice: it accepts only documents, emails and web pages and reads words, never a face or a voice.

## Naming rules and one-way doors

| Name | Rule | Checked by |
|---|---|---|
| Step kind | Lower-case words of letters, digits, `_` and `-`, joined by dots: `text.links`. Plugins: `plugin.<id>.<node>` | `kind_ok` |
| Port name | One lower-case word of letters, digits and `_` (no `-`, no dots) | `port_name_ok` |
| Node id in a flow | Letters, digits, `_`, `-` | flow validation |
| Flow id | Lower case, digits, `_`, `-` (it becomes a file name) | flow validation |
| Group | `top/sub`, lower case | none; shown through `groupWords` |

**One-way doors.** Saved flows and plugin manifests carry these names, so once released they never change without the owner's OK and an ADR in `rust/DECISIONS.md`:

- the step kind, its port names and its setting names;
- the role names and what each may keep;
- the memo key recipe and the flow format;
- derivative kinds, text kinds and fact keys a node writes (ADR-087 lists those it added).

To change behaviour behind a name, bump the version. To replace a node, add a new kind and keep the old one working, as ADR-087 did when it split `video.keyframes` into `video.frames`, `video.cuts` and `frames.dedupe` and left `video.keyframes` as it was.

## See also

- [Build a node](build-a-node.md): the tutorial.
- [Build a flow](build-a-flow.md): flows, sub-flows, branches, loops and approvals.
- [Build a plugin](build-a-plugin.md) and [Plugin reference](plugin-reference.md): nodes from a manifest.
- [Flow control, events and waits](../flow-control.md).
- `rust/flow/README.md`: the engine's own notes, flows.db and the state machine in full.
