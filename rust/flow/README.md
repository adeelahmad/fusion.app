# fusion-flow (plan P3)

Fusion's flow engine as a library: typed ports, the flow format, validation, routing, memo keys, and
the runner with its lanes and the durable per-(run, resource, node, shard) state machine in its own
SQLite file, flows.db. Plan: research/fusion-plan-2026-12-02.md §6 to §9 and §12, row P3 of §13. P4 wired
it into the app (below: "What P4 plugged in").

It depends on no `pytts-*` or `fusion-*` crate. Everything it needs from the app is a trait here
(below), so P1 and P2 could change rust/catalogue, rust/reads and rust/app at the same time.

## Checking it

```sh
cd rust/flow
export CARGO_TARGET_DIR=../app/target TMPDIR=/home/claude/scratch/tmp
cargo fmt --check
cargo clippy --release --all-targets -- -D warnings
cargo test --release          # 19 unit, 25 against fake steps, 1 of 100k resources
```

The tests' files go under the target's own test folder (`CARGO_TARGET_TMPDIR`), never /tmp.

## The pieces

| Module | What |
|---|---|
| `types` | `PortType` (the plan's 35 names and `List<T>`), `Port`, `accepts`, `element`, `table()` for `GET /api/flows/types` |
| `step` | `StepSpec`, the `Step` trait, `StepCtx`, `StepEnv`, `Inputs`/`Values`, `StepOutputs` and its `New*` parts, `Shard`, `Readiness`, `Checkpoint`, `Host`, `Pause`, `FileState`, `RunId` |
| `contract` | The node contract for executors outside the engine: `Job`, `Reply`, the `Exec` trait, `ExecStep` (any `Exec` as a `Step`), `outputs`, `failure`, `parse_progress` |
| `error` | `FailureClass`, `StepError` (`from_python`, `from_file`), `Problem`, `FlowError` |
| `retry` | `RetryPolicy` (60, 300, 1800 s, ±20%, 2 crashes, re-check blocked every 600 s; `<server>:down` one item at a time, `down_wait`) |
| `predicate` | `Predicate`, `Cmp`, `OutputTest`, `ResourceView`, `Fact`, `FactSource`, `Router`, `glob` |
| `flow` | `Flow`, `Node`, `Edge`, `PortRef`, `Trigger`, `FlowLimits`, `Budget`; `from_json`, `validate`, `compile` into a `Plan` |
| `params` | The JSON Schema subset the params are checked against; defaults in and out |
| `memo` | Canonical JSON, the memo key |
| `store` | The adapters P4 implements: `OutputStore`, `Resources`; `Commit`, `Committed`, `Feed`, `Scope`, `Page` |
| `clock` | `Clock`, `SystemClock`, `ManualClock` (tests) |
| `control` | Flow control (ADR-079): `FlowControl`, `Concurrency`, `Throttle`, `RateLimit`, `Debounce`, `Priority`, `EventMatch`, keys (`key_of`), periods; `Event` |
| `waits` | `flow.sleep` and `flow.wait_event` (ADR-079) |
| `runner` | `Runner`, `RunnerConfig`, `Lanes`, `RunOptions`, `ItemFilter`, `HookEvent`, `ItemState`, `RunPhase`, `RunInfo`, `ItemInfo`, `PlanPreview`; `runner()`/`set_runner()` |
| `sched` (private) | The scheduler thread |
| `db`, `events` (private) | flows.db's schema steps; the event coalescer |

The main signatures:

```rust
pub trait Step: Send + Sync + 'static {
    fn spec(&self) -> &StepSpec;
    fn ready(&self, env: &StepEnv) -> Readiness { Readiness::Ready }                // Blocked("ffmpeg")
    fn lane(&self, params: &Value) -> String { self.spec().lane() }                 // P7: remote:llm:<server>
    fn memo_extra(&self, params: &Value, r: &ResourceView, inputs: &Values, env: &StepEnv) -> Option<Value>; // P7; None
    fn shards(&self, ctx: &StepCtx<'_>, inputs: &Inputs) -> Result<Vec<Shard>, StepError>; // default: whole
    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError>;
    fn merge(&self, parts: Vec<(Shard, Values)>) -> Result<Values, StepError>;      // default: arrays end to end
}
pub trait Host: Send + Sync + 'static {
    fn paused(&self) -> Pause; fn transcribing(&self) -> bool; fn cpu_limit(&self) -> Option<usize>;
    fn publish(&self, event: &serde_json::Value);
    fn transcribe(&self, path: &str) -> Result<(), String>; fn unqueue(&self, path: &str) -> bool;
    fn file_state(&self, path: &Path) -> FileState; fn as_any(&self) -> &dyn Any;
}
pub trait OutputStore: Send + Sync + 'static {
    fn lookup(&self, key: &MemoKey) -> Result<Option<Values>, String>;
    fn commit(&self, batch: &[Commit]) -> Result<Vec<Vec<i64>>, String>;            // child resource ids per commit
}
pub trait Resources: Send + Sync + 'static {
    fn views(&self, ids: &[i64]) -> Result<Vec<ResourceView>, String>;
    fn page(&self, feed: &Feed, takes: &Predicate, cursor: Option<&Value>, limit: usize) -> Result<Page, String>;
    fn head(&self, feed: &Feed) -> Result<Option<Value>, String>;
}
impl Flow { fn from_json(&str) -> Result<Flow, Vec<Problem>>; fn validate(&self, &Catalog) -> Vec<Problem>;
            fn compile(&self, &Catalog) -> Result<Plan, Vec<Problem>>; fn to_json(&self) -> String; }
impl Catalog { fn register(&mut self, Arc<dyn Step>) -> Result<(), Vec<Problem>>; fn describe(&self, &StepEnv) -> Value; }
impl Runner {
    fn start(RunnerConfig, Catalog, Arc<dyn Host>) -> Result<Arc<Runner>, String>;  async fn stop(&self, Duration);
    fn put_flow(&self, Flow) -> Result<(), Vec<Problem>>; fn remove_flow(&self, &str) -> bool;
    fn plan(&self, flow: &str, &Scope, limit: usize) -> Result<PlanPreview, Vec<Problem>>;
    fn start_run(&self, flow: &str, Scope, RunOptions) -> Result<RunId, Vec<Problem>>;
    fn pause / resume / cancel(&self, &RunId) -> Result<(), FlowError>;
    fn retry(&self, &RunId, ItemFilter) -> Result<usize, FlowError>; fn approve(&self, item: i64, ok: bool) -> Result<(), FlowError>;
    fn set_budget(&self, &RunId, Option<Budget>) -> Result<(), FlowError>;
    fn observe(&self, &Value); fn hook(&self, HookEvent); fn wake(&self);
    fn run_info / run_definition / runs / items / events (reads); fn describe_steps / validate;
}
```

## flows.db

`<home>/flows.db`, WAL, `synchronous = NORMAL`, foreign keys on, its own `meta('schema')` (§5's
pattern: numbered idempotent steps, the number bumped last, a newer file left alone). Not backed up.
A lock file beside it (`flows.db.lock`, `File::try_lock`) keeps a second runner off the same home; the
OS lets go of it when a process dies.

```sql
CREATE TABLE runs (id TEXT PRIMARY KEY, flow TEXT NOT NULL, flow_version INTEGER NOT NULL,
  definition TEXT NOT NULL, trigger TEXT NOT NULL, scope TEXT, state TEXT NOT NULL, priority INTEGER NOT NULL DEFAULT 0,
  budget TEXT, spent TEXT, counts TEXT, cursor TEXT, created REAL NOT NULL, started REAL, finished REAL,
  updated REAL NOT NULL, error TEXT);
CREATE TABLE items (id INTEGER PRIMARY KEY, run_id TEXT NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
  resource_id INTEGER NOT NULL, node TEXT NOT NULL, shard TEXT NOT NULL DEFAULT '', parent_item INTEGER,
  state TEXT NOT NULL, class TEXT NOT NULL, attempt INTEGER NOT NULL DEFAULT 0, crashes INTEGER NOT NULL DEFAULT 0,
  next_at REAL, lease TEXT, lease_until REAL, memo TEXT, failure TEXT, error TEXT, progress REAL, checkpoint TEXT,
  inputs TEXT, outputs TEXT,                                            -- added (below)
  replay INTEGER NOT NULL DEFAULT 0,                                    -- schema 2 (replay from a step)
  created REAL NOT NULL, updated REAL NOT NULL, UNIQUE (run_id, resource_id, node, shard));
CREATE INDEX items_ready ON items(state, class, run_id) WHERE state IN ('ready', 'retry', 'blocked');  -- run_id added
CREATE INDEX items_run ON items(run_id, node, state);
CREATE INDEX items_parent ON items(parent_item) WHERE parent_item IS NOT NULL;                         -- added
CREATE TABLE events (run_id TEXT NOT NULL, seq INTEGER NOT NULL, at REAL NOT NULL, data TEXT NOT NULL,
  PRIMARY KEY (run_id, seq));
CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT);   -- schema, clean_shutdown, schedule:<flow>
```

- `runs.state`: running, paused, cancelling, done, cancelled, failed (its flow no longer compiles).
  `runs.cursor`: `{"after": <the feed's cursor>, "done": bool}`. `runs.counts`: `{"archived": {node:
  {state: n}}}`, the rows cleaned away; `run_info` adds the rows there are. `runs.trigger`: the trigger's
  string (`manual`, `resource.added`, `schedule:every 6h`...).
- `items.class` is the lane (`gpu`, `cpu`, `io`, `remote:<server>`). `items.failure` is the
  `FailureClass` as JSON (`{"class": "blocked", "needs": "ffmpeg"}`). `items.inputs` holds what the item
  was given (values its edges carried; ports bound to the resource are filled in when it starts),
  `items.outputs` its values for the nodes after it. `parent_item`: a shard's whole item, or the item that
  found a child resource (that one has no shard key).
- Every query over ready, retry and blocked items starts with the partial index's own condition
  (`state IN ('ready', 'retry', 'blocked')`): SQLite uses a partial index only then. Without it a claim
  scanned the whole run (the 100k test took 60 s; with it, 21 s).

## Replay from a step (ADR-050)

`Runner::replay(run, item)` (`POST /api/flows/runs/{run}/items/{item}/replay`), Rivet's "replay from this step": once
every item of the item's resource is finished, the item and the items of the nodes it reaches (same resource, shards
too) are deleted and the item is made again with its inputs and `replay = 1`. A new id, because the catalogue's commit
ledger is keyed by (run, item). A replayed item doesn't look in the memo (its result is memoized again), and the items
`propagate` makes after it carry `replay` on. A finished run is reopened, as for retry. The run page draws one
resource's path with Rivet's visualizer (`web/src/vendor/rivet-workflow`).

## The state machine

```text
pending ──inputs ready──▶ ready ──claim──▶ running ──▶ done | cached | skipped
                            ▲                 │──transient/rate──▶ retry ──next_at──▶ ready
                            │                 │──blocked──▶ blocked ──capability back / recheck──▶ ready
                            │                 │   (on <server>:down: the server's re-check, one item at a time;
                            │                 │    the first through lets the rest go at once)
                            │                 │──permanent / out of tries / crashes ≥ 2──▶ failed
                            │                 │──review node──▶ waiting ──approve──▶ ready (reject: cancelled)
                            │                 │──shards──▶ sharded ──all shards finished──▶ done | failed
                            └── crash recovery (running at start) ─┘          cancel: any ──▶ cancelled
```

- Items are made lazily. A run's feed pages resources in (at most `feed_window`, 2048, unfinished items
  per run); a resource the flow's `takes` holds for enters at each entry node whose step takes it (its
  `accepts`, and the kind of each port bound to the resource: an `Image` port takes images only) and
  whose `when` holds. A node's item is made once every node before it has finished, with what the open
  edges carried (a `List` input gets an array). A node with a required input left empty is `skipped`. A
  node none of whose nodes before it the resource came to gets no row at all (unreached), so a flow
  that routes many kinds keeps no skipped rows for the branches a resource didn't take. Nodes after a
  failed or cancelled node aren't made; a retry that succeeds makes them.
- Claims: one transaction per batch, `UPDATE ... SET state = 'running', lease, lease_until, attempt =
  attempt + 1 ... WHERE id = ? AND state = 'ready'`. The lease is the runner's own id; leases are renewed
  every 30 s.
- Before running: the step's `ready()` (blocked: no try counted); a remote step over the run's budget
  blocks on `budget`; `source_first` (a fact a better source than a model has) skips; the memo key is
  looked up (a hit is `cached`).
- Done and cached items wait for their catalogue commit (`OutputStore::commit`, batched at 50 items or
  200 ms); only then are they marked done in flows.db and the nodes after them made. A refused commit is
  tried again after 1 s (5 times), then the items go to retry.
- Failures: `Transient` and `RateLimited` go to retry (`waits_s`, or Retry-After), failed once the
  waits run out ("busy (after 3 tries)"); `Blocked` waits (no try counted), looked at again every 600 s
  (`blocked_recheck_s`) and at once on `HookEvent::Capability`; `Permanent` fails; `Crash` (a panic) counts
  a crash and is poisoned at `max_crashes`; `Cancelled` cancels, unless the step stopped for a pause or the
  runner stopping (back to ready, no try counted).
- A server that isn't answering at all (a step blocked on `<server>:down`, ADR-029; the LLM steps when no
  connection can be made) refines that re-check: it's the server's, not each item's. Its items get no
  `next_at`; one of them at a time (the oldest of a running run) goes back to ready after 15 s, then 30, 60,
  120, 240 and 300 s while it's still down (`RunnerConfig::down_first_s`, `down_max_s`,
  `retry::down_wait`), and the first that gets past the step without that need (done, or failed or blocked
  for another reason) lets every other item blocked on it in a running run go at once. Meanwhile items of
  the server's lane (`remote:<server>`) wait with them without trying it. No try is counted for waiting or
  re-checking; paused runs' items are neither re-checks nor let go (a run going on again re-checks at once
  when nothing else waits on that server); the wait is kept in `meta` as `down:<need>` (rebuilt from the
  blocked items if it's missing); `HookEvent::Capability` naming the need lets them go at once, as before.
  Every other need keeps the 600 s re-check.
- Exactly once (ADR-035): at start, the items left running are looked up in the store's commit ledger
  (`OutputStore::landed`); one whose outputs the catalogue took before the app stopped is done with the values it
  kept (no crash counted, not run again). A commit made again for the same run and item writes nothing twice.
- Crash recovery: at start, items left running go back to ready; if `meta('clean_shutdown')` isn't 1,
  each counts a crash, and one at 2 crashes fails with class `crash`. `stop()` lets running items
  finish for its grace, then cancels them (back to ready), commits what's done and marks the shutdown
  clean. A `Runner` dropped without `stop()` ends at once, as a crash would.
- Rows of resources whose items all finished (done, cached, skipped) more than `keep_done_days` (7) ago
  are deleted hourly, their counts kept in `runs.counts`; failed ones stay, so they can be retried.

## Lanes, priority, pause, cancel

- Lanes (flows.json `classes`): `gpu` 1, `cpu` the CPU count capped by `Host::cpu_limit`, `io` 8,
  `remote:<server>` 1 each (or as set). A node's lane is its step's `lane(params)` (P7), worked out when the flow is
  compiled: the spec's by default; a step whose server is a param names it (fusion-steps' LLM steps
  `remote:llm:<endpoint>`, `http.request` `remote:http:<host[:port]>`). GPU is 0 while `Host::transcribing()` unless
  `gpu_with_whisper`. Everything is 0 while the host pause is on or the runner stops. The host is asked
  at most every 500 ms; `wake()` and `watch.*` events ask at once.
- Runs claim by priority (interactive 30, manual 20, live 10, backfill 0; a flow's `limits.priority`
  over it), then by age; `limits.max_running` caps a run.
- The engine's limits (`EngineLimits`, `RunnerConfig::limits`; flows.json, `Runner::set_limits` changes them while it
  runs; none by default here, the app's flows.json gives 4 / 3 / 60, 300, 1800 / 5000): `max_parallel_runs` runs
  start steps at once (a run working keeps its place; the first in claim order with ready items take the places
  left; a nested run, `RunOptions::nested` (`flow.call`'s), takes none, so a caller never waits on a sub-flow held
  back by its own place); `max_retries` caps every step's tries again, and `retry_waits_s` replaces the waits of
  steps that keep the built-in policy (the last repeated up to `max_retries`); `max_steps` caps one resource's
  items in one run (shards and for-each elements counted): past it the next item, or a split that would cross it,
  fails for good with kind `limit` and what to do. `Runner::view()` is what the scheduler last saw (runs working,
  waiting for a place, steps running and ready, each lane's use and width); `GET /api/flows/engine` serves it.
- Run pause: no claims; running items finish; a long step stops at its next checkpoint (`save` answers
  `paused` and the step passes it on), back to ready with its checkpoint, and goes on from there on
  resume. Host pause `Finish`: the same for every run. Host pause `Now`: running items' cancel tokens are
  fired and they go back to ready, not counted.
- Cancel: waiting items are cancelled at once; running ones get their token, and a step that ignores
  it is aborted after `cancel_grace_s` (10 s by default). The test cancels 50 items in well under a
  second.

## Memo keys (a one-way door)

`sha256(step | version | canonical params | input digests | shard)`, written out as
`"{step}|{version}|{params}|{inputs}|{shard}"`:

- canonical JSON: object keys sorted by their bytes, no spaces, serde_json's escapes and number text;
- params: the node's own, without those equal to their schema default (a default written out or left
  out is the same work; a param added later with a default doesn't change old keys); the step gets them
  with the defaults filled in;
- input digests: `{"@resource": "sha256:<file sha256>" | "ck:<content_key>", "<port>":
  "json:<sha256 of the value's canonical JSON>", ...}` for each port edges fed. A resource with neither
  digest isn't memoized. Upstream values should name content by digest, not row ids, so keys match
  across copies;
- shard: its key (`""` for the whole), last;
- `@extra` (P7), among the input digests, only for a step whose `memo_extra` says something (every step before P7
  says nothing, so their keys are as they were): `json:<sha256>` of what its outputs depend on beside its params and
  edges, worked out as the item starts (fusion-steps' LLM steps: the provider, model and settings in force when the
  node leaves them to the app, and the digest of the text they read off the resource).

The golden test in `memo.rs` holds the recipe still (its value was worked out with Python's hashlib). It is
the only recipe: fusion-resources' memo.rs calls this one (P4 dropped its copy), and ADR-025 writes it out.
serde_json has `float_roundtrip` here as in the app, so a number in a flow's params is the same f64 (and key).
A sharded node keeps its whole key too: once its shards are merged, the merged values go under it, with
the shards' keys as `parts`, so a later hit on the whole stands for all of them.

## The flow format (a one-way door)

```json
{"format": 1, "id": "photos", "version": 3, "title": "Photos", "enabled": true,
 "triggers": ["resource.added", "manual", "schedule:every 6h", "step.done:image.meta"],
 "takes": {"op": "kind", "any": ["image"]},
 "nodes": [{"id": "meta", "step": "image.meta"},
           {"id": "ocr", "step": "image.ocr", "version": 2, "params": {"langs": ["en", "ur"]},
            "when": {...}, "retry": {"waits_s": [60], "jitter": 0.2}, "title": "..."}],
 "edges": [{"from": "meta.facts", "to": "ocr.hints", "when": {"op": "output", "port": "facts", "test": {...}}}],
 "limits": {"max_running": 4, "priority": 20}, "budget": {"max_cost": 5.0}, "layout": {...}}
```

- Triggers are strings (the plugin hooks' names): `resource.added`, `media.added`,
  `media.transcribed`, `step.done:<kind>`, `manual`, `schedule:every <n><s|m|h|d>`.
- An edge end is `"node.port"` (`{"node", "port"}` is read too; `"node.port"` is written). Node ids:
  letters, digits, `_`, `-`; flow ids: lower case, digits, `_`, `-` (they become file names).
- Predicates are `{"op": ...}`: kind, mime (glob), ext, fact (with `better_than` a source), size, path
  (glob: `*`, `**`, `?`), collection, output (`{port, test: {path, cmp, value}}`), all, any, not, always.
  On an edge, output tests look at the `from` node's values; on a node's `when`, at its own inputs.
- **For each** (ADR-061): a node's `"each": "<input>"` runs it once per element of that list input (Rivet's
  split): one shard per element, given the element; its outputs are then lists, one value per element in order (an
  empty list skips it). Edges into it are checked against the element type, edges out of it as `List<T>`.
- **`go`** (ADR-061): every node has an input `go` besides its step's own. With edges into `<node>.go`, the node runs
  only when one of them carried a value (not null); what came isn't given to the step. A branch not taken (an
  if/else's other port) puts out null, so the nodes hanging off it are skipped. `go` takes several edges.
- Unknown fields are ignored (a flow from a newer build within format 1 still reads).
- Validation: unknown steps and ports, edge types (`accepts`, or the element type for a `map_over`
  input), a second edge into a non-`List` input, cycles (named: `a -> b -> c -> a`), required inputs
  nothing feeds (resource ports are fed by the resource), params against the step's schema, a pinned
  step version that isn't the registered one, bad ids, triggers and predicates.

## Flow control and events (ADR-079)

`control.rs` and `waits.rs`; user docs in docs/flow-control.md. A flow's top level may hold `concurrency`, `throttle`,
`rate_limit`, `debounce`, `priority`, `cancel_on` (`FlowControl`, flattened into `Flow`) and `retries`; a trigger
`event:<name>`.

- **Concurrency** (`Sched::pick`): items running are counted per counter (`Sched::slots`, held by `Running::slots`);
  an item whose counter is full stays ready. With a key, ready items are taken round-robin by key; flows with
  concurrency or priority rules look at 512 ready items past those to start.
- **Priority rules**: the first rule holding for the resource adds its seconds; ready items are claimed by that, then id.
- **Throttle, rate limit, debounce** (`Sched::gate_start`): once per (run, resource), when an entry node's whole item
  would start (not a replay). flows.db `control` (schema 4) keeps `start` marks, the `rate` and `throttle` starts per
  key, the `debounce` waiting resource per key and `debounced` marks. Held: `retry` with a `pending` failure (kind
  `throttled` or `debounce`); left out: `skipped` with `rate_limited: ...` or `debounced: ...` in `error`. Rows older
  than `keep_done_days` go in the hourly clean-up.
- **Events**: `Runner::send_event` and `Runner::observe` (the app's events, `Event::from_app`) reach `Sched::event`:
  live `event:<name>` runs take the named resources, `flow.wait_event` items whose params match are woken with the event
  in their checkpoint (`wake_waits`), `cancel_on` cancels the resource's open items and fires running ones' tokens
  (`cancel_resource`). Kept in `bus` (last 10,000, the app's own only when taken); `Runner::events_heard`.
- **Waits**: `flow.sleep` and `flow.wait_event` keep `{"until"}` (and the event) in the checkpoint and answer
  `pending` for at most an hour at a time.

## Shards and checkpoints

- A step's `shards()` (a sequence's frame ranges) or, for a `map_over` input that is an array, chunks of
  256 elements (`i=000000-000255`) become items of their own under the whole item, which waits in
  `sharded`. Finished shards stay finished across a stop or a crash. When all are finished the step's
  `merge` makes the node's values (by default arrays end to end). A failed shard fails the whole ("2
  of 40 shards failed; the first: ..."); retrying the whole retries its failed shards.
- `StepCtx::checkpoint`: `load()` is what was saved before (after a pause, a stop, a crash or a retry);
  `save()` keeps state in `items.checkpoint` and, while pausing, answers `paused`.

## Events

Through `Host::publish` (P4: `Api::publish`), coalesced for the 500-slot broadcast:

- `{"type": "flow.run", "run", "flow", "state", "counts", "at"}` on each change of a run's state;
- `{"type": "flow.progress", "run", "flow", "counts", "suppressed", "at"}` at most once a second per run,
  only when its counts changed, and once at its end;
- `{"type": "flow.item", "run", "item", "node", "resource", "state", "failure", "error", "at"}` for
  failed, blocked and waiting items only, at most 20 a second in all; the rest are counted in the next
  `flow.progress` as `suppressed`.

`flow.run` and `flow.item` events are also kept in `events` (the last 10,000 per run),
for a page that comes back (`Runner::events`).

## Cursors and live runs

- Each enabled flow has one live run per live trigger. `resource.added`, `media.added` and
  `media.transcribed` runs page their feed after their cursor (`Resources::page`), every 5 s and at once
  on `observe` (`watch.file`, `watch.done`, `resource.added`) or `hook`: events are lossy, the cursors are
  the truth. A new live run starts at `Resources::head` (or the last run of that flow and trigger's
  cursor), so it sees only what comes after. A new version of the flow ends the old live run (it finishes
  what it has) and the new one carries on from its cursor.
- `step.done:<kind>` runs are fed by the engine itself when a step of that kind ran (not a memo hit) in
  another flow, so flows can't loop on each other.
- A resource fed again to a live run (re-transcribed, changed) whose items have all finished starts over
  (its unchanged steps are memo hits); while any are unfinished it waits.
- `schedule:every 6h` starts a run over everything the flow takes at that interval
  (`meta('schedule:<flow>')`), never two at once. `schedule:at 08:00 on mon,fri` starts one at that time of day by
  `Host::utc_offset` (`meta('schedule:<flow>:<spec>')`), up to twelve hours late, and though yesterday's is still waiting for
  an answer (ADR-205). Before any scheduled run, `Host::worth_starting` may say there's nothing to do.
- `tag.added:<tag>` (and `tag.added`, any tag) runs are fed by `observe` of the app's
  `{"type": "tag.added", "resource", "tag"}` events (or `hook(HookEvent::TagAdded)`); tags are compared in lower
  case. A run takes a resource once, so a flow that tags what it runs over doesn't loop (ADR-062).
- A webhook's run (ADR-062) is a run by hand with `RunOptions::hook`: its trigger is `hook:<id>` (never written in a
  flow; validation refuses it there). `Runner::wake_item` lets an item waiting for its next try (a step that answered
  `pending`, as `hook.wait` does until its webhook is called; a retry; a blocked re-check) go now.
- Items record when their last try started (`items.started`, schema 3); `Runner::step_stats` gives each node's items
  by state, tries, retried items, crashes, mean and longest times and latest error (`GET /api/flows/runs/{run}/steps`).
- Child resources a step finds (`StepOutputs::children`) are catalogued by the output store and enter
  the same run at its entry nodes.

## The node contract (for P6's plugins)

`contract::ExecStep` makes any `Exec` (P6: `run`, a program per call; `serve`, one long-lived program) a
`Step`, so plugin nodes schedule, retry, memoize and cancel like built-in steps.

- stdin is a `Job`: `{node, kind, run, item, attempt, resource, inputs, params, settings, dir, work,
  shard, checkpoint, server}`.
- stdout is a `Reply`: `{"outputs": {...}, "facts": {...}, "facts_source": "sidecar", "files": [{"path":
  "<in work>", "kind": "thumb", "key", "t0", "page", "mime"}], "resources": [...], "texts": [...], "cost"}`,
  or `{"error": "...", "retry": true}`. `"metadata": {"set", "remove", "tag", "untag"}` (a `MetaChange`) changes
  the resource's own metadata and tags when the outputs are kept (ADR-066); a role that may write facts only.
- A non-zero exit fails for good unless the reply says `retry`; a timeout is transient; a missing
  program blocks the node on it; output on an undeclared port, or a file outside `work`, fails it.
- stderr is the log; `progress <0..1>` moves the bar (`parse_progress`).

## What P4 plugged in

As built (2026-12-02): `OutputStore` and `Resources` are fusion-resources' `engine::CatalogueOutputs` and
`engine::CatalogueResources` (on a catalogue connection of their own); `Host` is rust/app/src/flows.rs's `AppHost`,
whose `as_any` is a `fusion_steps::App` (the API, the watcher's word on a recording, its numbers, pokes);
`StepError::from_python(e.kind, &e.message, fusion_reads::jobs::passing(&e))` in the steps; the bus's events through
`fusion_reads::api::add_observer` (`pycompat::to_json`, only `watch.*`, `media.*`, `resource.added`,
`node.received`); the routes, the flow files with their history, flows.json and the built-in flow are fusion-steps'.
What the list below asked for:

1. **`OutputStore`** over fusion-resources, on the engine's own writer `Store`: `lookup` reads
   `flow_memo`; `commit` writes, per commit in order, in one transaction: for `Committed::Ran` the
   outputs (`commit_outputs`: derivatives with their files moved out of `work_dir` into the derived
   store, facts with the producer `<step>@<version>`, texts, children, made things) then the memo row
   (`key`, `step`, `version`, `inputs`, `shard`, `outputs` with `parts`); for `Committed::Cached` the
   derivative rows cloned onto this resource from the memo's own (and its `parts`'). It returns each
   commit's new child resource ids.
2. **`Resources`** over the catalogue: `views` from `resources_all` with the canonical facts and their
   sources and collection membership (`for_media` makes a recording's link row when needed); `page`
   for `Scope::All`, `Collection` and `Search` (keyset on resource id; `takes` may be pushed down), and
   the live feeds' cursors (`resources.id > c`; `media.id > c`; `results.updated > c AND kind = 'ok'`,
   with `for_media`); `head` for each live feed.
3. **`Host`** (`AppHost` in rust/app/src/flows.rs): `paused` (`runtime::pause_state`), `transcribing`
   (`watcher.run_going()`), `cpu_limit` (`limit::effective`), `publish` (`Api::publish`), `transcribe`
   (as `POST /api/watch/add`), `unqueue` (`watcher.skip`), `file_state` (`triage::inspect::look`), and
   `as_any` so fusion-steps can reach the `Api` (`env.host.as_any().downcast_ref::<AppHost>()`).
4. `StepError::from_python(e.kind, &e.to_string(), fusion_reads::jobs::passing(&e))` once `passing` is
   extracted (§6); a `PyError` → `Value` conversion for `Runner::observe` (`add_observer`).
5. Wiring: `RunnerConfig` from flows.json (lanes, `gpu_with_whisper`) and the home (`flows.db`,
   `cache/flows` for work folders), `Runner::start` in `start_services` with `fusion_steps::builtin()` and
   the plugins' steps, `set_runner`, `put_flow` for each `<home>/flows/<id>.json` (the files, their
   `.history/` and the read-only plugin and built-in flows are P4's), `stop` in `serve`.
6. The flows API (§10) over the runner: `describe_steps`, `PortType::table()`, `validate`, `plan`,
   `start_run`, `pause`/`resume`/`cancel`/`retry`/`approve`, `run_info`/`runs`/`items` (keyset paging by
   id)/`events`.

## Changes from the plan, and why

- **No `fusion-resources` or `fusion-reads` dependency** (§6's table had both): those crates were being
  changed (or made) at the same time, so what the engine needs is the `OutputStore`, `Resources` and
  `Host` traits. `Host` has no `api()`; steps that need the app's `Api` downcast through `as_any`. It
  gains `cpu_limit` and `publish` (the engine's own needs from `limit::effective` and `Api::publish`).
  `observe` takes a `serde_json::Value`, not a `pycompat::Py`. `StepError::from_py` is
  `from_python(kind, message, passing)`.
- **`StepSpec`'s fields are owned** (`String`, `Vec<Port>`), not `&'static`: a plugin node's spec comes
  from its manifest at run time. `Catalog::register` returns the spec's problems.
- **Added to `StepSpec`**: `memo` (off for steps that look at the file system or act, such as sending)
  and `gate` (a review node: its items wait for `approve`; `data.review` needs it too). **Added to
  `StepCtx`**: `item` and `attempt`. **Added to `Step`**: `merge` (with a default); in P7 `lane` (a lane named by
  the node's params, so each server is a lane of its own) and `memo_extra` (what else its outputs depend on, as
  `@extra` in the memo key; `PlanNode::memo_key` takes the `StepEnv` for it). **Added to `StepOutputs`**: `cost`
  (the budget).
- **`Router::matches` and `edge_open` take the values** (`&Values`), not `&StepOutputs`: outputs are
  kept as values once committed. `Runner::plan` takes a `limit` (a dry run over 82 TB looks at a sample).
- **flows.db**: `items.inputs` and `items.outputs` (an item carries what it was given, so a retry or a
  restart runs on the same values, and what it gave, for the nodes after it, without reading the
  catalogue's memo back); `items_ready` with `run_id` as its third column (claims go by run, in
  priority order); `items_parent`; the state `sharded`. `pending` is in `ItemState` (the plan's machine)
  but no item is made before its inputs are complete.
- **The memo key** always has the resource's content (`@resource`), as the plan's "input digests are the
  file sha256, or content_key, plus the upstream outputs' digests" reads; params without their defaults.
- **Unreached nodes get no rows** (above); the plan's "a node whose required inputs are all empty is
  skipped" holds where the resource did come.
- **A permanent failure isn't remembered by memo key**: it isn't tried again by itself, and is tried
  again when asked or when the resource is fed again (which is when its inputs change).
- **Schedules** take `every <n><s|m|h|d>` only (no cron parser in the repo's crates).
- **Budgets**: steps report `cost`; once a run has spent its `max_cost`, its remote-lane items block on
  `budget` until `set_budget`.
- **Not here**: the flows API's routes, the flow files on disk with their history, the built-in default
  flow (P4 put them in fusion-steps and the app). `Runner::run_definition` (P4) reads a run's snapshot of
  its flow, for the run's page.
- `prepare_cached` needs rusqlite's `cache` feature, whose `hashlink` isn't in any of the repo's
  lockfiles, so statements are prepared each time; the 100k run (200,000 items) takes 21 s on this
  2-core machine.

## Tests

- Unit (20): port types and their table, names, triggers, edge ends, cycles, params and defaults, the
  memo recipe (golden), canonical JSON, globs and comparisons, retry waits and a down server's re-check
  waits, the coalescer, contract replies and failures, error classes, schema steps run twice and a newer
  file left alone.
- Against fake steps (tests/flow, 31): `types_are_checked_on_edges`, `cycles_are_found`,
  `inputs_params_triggers_and_names`, `the_format_reads_and_writes`, `the_plan`, `port_types`;
  `router_predicates`, `routing`; `backoff_on_a_fake_clock`; `blocked_re_arm`; `crash_poison`,
  `a_panic_is_a_crash`; `memo_hits`, `a_refused_commit_is_tried_again`; `cancel_under_a_second`;
  `pause_finish_and_now`, `the_gpu_waits_for_whisper`; `shards_resume`, `map_over_in_shards`;
  `events_coalesced`; `cursors_feed_live_runs`, `found_resources_enter_the_run`;
  `review_gates_and_retry`; `dry_run_and_steps`; `lanes_from_params_and_memo_extras` (P7); servers that
  aren't answering (P7.1, tests/flow/down.rs): `one_try_at_a_time_after_a_doubling_wait`,
  `one_probe_per_server_and_the_rest_wait_without_trying`,
  `the_first_through_lets_the_rest_go_but_paused_runs_wait`, `a_capability_event_still_lets_them_go_at_once`,
  `the_wait_survives_a_restart`, `ten_thousand_waiting_go_in_one_go`.
- tests/scale.rs: `a_hundred_thousand_items` (100,000 resources through two nodes: 200,000 items, every
  one through flows.db, the memo and the output store) under 60 s; 21 s here.
