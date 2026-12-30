# The flow engine

**Every piece of work in Fusion past transcription is a step in a flow, and one engine runs them all: typed, remembered, retried, and committed exactly once.**

**What.** `fusion-flow` is a library that reads flows (nodes and edges between typed ports), checks them, and runs them over resources. It keeps the state of each step for each resource in its own SQLite file, `flows.db`.

**Where.** `rust/flow` (the engine; its `README.md` is the reference), `rust/steps` (built-in steps and flows, `/api/flows`), `rust/app/src/flows.rs` (the engine started inside the API's process), `web/src/flows` (the canvas and run pages).

**Why.** One engine means a new capability is a step and a default flow, never a new subsystem. The engine depends on no other Fusion crate: the app plugs in its catalogue and host through three traits, so the engine can be tested alone (100,000 resources through two nodes in its scale test).

**How.** A run pages resources in from a feed. For each resource, each node gets an item once the nodes before it are done. An item is claimed under a lease, its memo key is looked up, and if there is no hit the step runs. Outputs are committed to the catalogue in batches, and only then do the next items start.

```mermaid
stateDiagram-v2
  [*] --> ready: inputs complete
  ready --> running: claimed with a lease
  running --> done
  running --> cached: memo hit
  running --> skipped: input empty
  running --> retry: transient or rate limited
  retry --> ready: wait over
  running --> blocked: needs something
  blocked --> ready: it is back
  running --> waiting: review or approval
  waiting --> ready: approved
  running --> sharded: split into shards
  sharded --> done: all shards done
  running --> failed: permanent or out of tries
  done --> [*]
  cached --> [*]
  failed --> ready: retry by hand
```

*One item is one node working on one resource; it moves through these states in `flows.db`, and survives a crash or a restart.*

| Piece | What it does | Code | Status |
|---|---|---|---|
| Typed ports | Every input and output has a type (35 names plus `List<T>`); a wrong edge is refused before the flow runs | `rust/flow/src/types.rs` | ✅ |
| Flow format | `format: 1` JSON: nodes, edges, triggers, `takes`, limits, budget; unknown fields ignored | `rust/flow/src/flow.rs` | ✅ |
| Memo keys | SHA-256 of the step, its version, its params, its input digests and the shard; a hit skips the work | `rust/flow/src/memo.rs` | ✅ |
| Scheduler and lanes | `gpu`, `cpu`, `io` and one lane per remote server; priority by run kind; GPU waits while whisper runs | `rust/flow/src/sched.rs` | ✅ |
| Retries | Waits of 60, 300, 1800 s with ±20%; blocked items re-checked; a down server tried one item at a time | `rust/flow/src/retry.rs` | ✅ |
| Leases | A claimed item carries the runner's lease, renewed every 30 s; a lock file keeps a second runner off the home | `rust/flow/src/runner.rs`, `rust/flow/src/db.rs` | ✅ |
| Exactly-once commits | Outputs and the memo row in one catalogue transaction, with a ledger row per item (ADR-035) | `rust/resources/src/engine.rs` | ✅ |
| Flow control | Concurrency per key, throttle, rate limit, debounce, priority rules, cancel on an event (ADR-079) | `rust/flow/src/control.rs` | ✅ |
| Events and waits | `event:<name>` triggers, `flow.sleep`, `flow.wait_event`, webhooks that start or resume runs | `rust/flow/src/waits.rs`, `rust/steps/src/hooks.rs` | ✅ |
| Traces | One span per try, step logs, per-minute gauges, bulk retry and re-run | `rust/flow/src/runner.rs` | ✅ |
| Shadows, variants, scores | A shadow flow that writes nothing, A/B variants, scores for comparing | `rust/flow/src/sched.rs` | ⚙️ built, not yet verified in use |
| Loops | `flow.for_each` and `flow.repeat` run a body flow per element or round (ADR-086) | `rust/steps/src/loops.rs` | ⚙️ built, not yet verified in use |
| Approvals | `flow.approve` waits for a person on the Approvals page or Telegram (ADR-063) | `rust/steps/src/approve.rs` | ✅ |
| Replay from a step | Run one item again with its inputs, and the items after it (ADR-050) | `rust/flow/src/runner.rs` | ✅ |

## How the engine plugs into the app

The engine knows the rest of Fusion only through traits in `rust/flow/src/step.rs` and `rust/flow/src/store.rs`:

| Trait | What the app gives it | Implemented in |
|---|---|---|
| `Step` | A unit of work: its spec, `run`, and optional `shards`, `merge`, `lane`, `memo_extra` | `rust/steps`, `rust/documents`, `rust/mail`, `rust/refine`, `rust/plugins` (via `ExecStep`) |
| `OutputStore` | Memo lookup and the batched commit | `CatalogueOutputs` in `rust/resources/src/engine.rs` |
| `Resources` | Resource views and pages behind a cursor for each feed | `CatalogueResources` in `rust/resources/src/engine.rs` |
| `Host` | Pause state, whether whisper is running, the CPU limit, the event bus, the watcher's queue | `AppHost` in `rust/app/src/flows.rs` |

At start the app registers the built-in steps, the plugin steps and the Python node, then puts the built-in flows (from `rust/steps`, `rust/refine`, `rust/mail`, `rust/documents` and the learning loop) and each `<home>/flows/<id>.json` into the runner.

<details markdown="1">
<summary>Triggers and live runs (1 minute)</summary>

- **Triggers** are strings: `resource.added`, `media.added`, `media.transcribed`, `step.done:<kind>`, `tag.added[:<tag>]`, `event:<name>`, `manual`, `schedule:every <n><s|m|h|d>`, `schedule:at <HH:MM> [on mon,…]`.
- **Live runs.** Each enabled flow has one live run per live trigger. It pages its feed after a cursor every 5 seconds and at once when the app's events say something changed. Events are lossy; the cursors are the truth.
- **Re-fed resources.** A resource fed again (re-transcribed, changed) starts over once its items have finished; unchanged steps are memo hits.
- **`step.done` runs** are fed only when a step really ran (not a memo hit) in another flow, so flows can't loop on each other.
- **Webhook runs** are runs by hand with trigger `hook:<id>`; `Runner::wake_item` lets a waiting item go at once.

</details>

<details markdown="1">
<summary>Failures, retries and a server that is down (1 minute)</summary>

| Failure class | What happens |
|---|---|
| `Transient`, `RateLimited` | Back to `retry` after the wait (or Retry-After); failed once the waits run out |
| `Blocked` | Waits without counting a try (for example on `ffmpeg` or a plugin's programs); re-checked every 600 s, or at once when the capability comes back |
| `<server>:down` | One item at a time goes back after 15 s, then 30, 60, 120, 240, 300 s; the first that gets through lets the rest go |
| `Permanent` | Fails; not tried again until you ask or the resource changes |
| `Crash` (a panic) | Counts a crash; at 2 crashes the item fails with class `crash` |
| `Cancelled` | Cancelled, unless the step stopped for a pause or shutdown (then back to `ready`, no try counted) |

At start, items left `running` are looked up in the commit ledger. One whose outputs the catalogue already took is marked done with the values it kept. The rest go back to `ready`; if the last shutdown wasn't clean, each counts a crash.

</details>

<details markdown="1">
<summary>Loops, sub-flows and approvals (1 minute)</summary>

- **For each and Repeat** (ADR-086). The engine runs no cycles: a flow is a graph without loops. `flow.for_each` and `flow.repeat` run a *body* flow as a nested run per element or round, on the same resource, as `flow.call` runs a sub-flow. The body starts with `flow.input` (Loop input) and ends with `flow.output` (Loop result; anything on its `stop` port ends a Repeat). Both caps are clamped to 10,000; cancel stops a loop between rounds or inside one. Examples: built-in flows `loop-example` and `loop-body-example`.
- **For each element of a list input** (ADR-061): a node's `"each": "<input>"` runs it once per element as shards.
- **Branches** (ADR-061): every node has a `go` input; a branch not taken puts out null and the nodes after it are skipped. `control.if` and `control.switch` steer.
- **Approvals** (ADR-063). `flow.approve` records a request in `<home>/approvals.json`, shows a notification and, when the bot is linked, sends Telegram buttons. It answers the engine `pending`, so the item waits without holding a worker. The answer sends the run down `approved` or `rejected`; an optional timeout picks a default.
- **Review gates.** A step whose spec has `gate` (such as `data.review`) holds its items in `waiting` until approved.

</details>

<details markdown="1">
<summary>Shards, checkpoints, pause and cancel (30 seconds)</summary>

- A step can split work into shards (a sequence's frame ranges, or 256-element chunks of a list input). Finished shards stay finished across a stop; the whole item fails if any shard fails.
- A long step saves a checkpoint; after a pause, stop, crash or retry it goes on from there.
- Pause a run: no new claims, running items stop at their next checkpoint. Cancel: waiting items cancel at once, running ones get a token and are aborted after 10 s if they ignore it.

</details>

## See also

- [Flows, the concept](../concepts/flows.md)
- [Flow control](../flow-control.md), [Hooks and triggers](../hooks-and-triggers.md), [Approvals](../approvals.md), [Loops](../nodes/loops.md)
- [Build a flow](../extend/build-a-flow.md) and [Build a node](../extend/build-a-node.md)
- [Data and storage](data-and-storage.md): the memo store and commit ledger
