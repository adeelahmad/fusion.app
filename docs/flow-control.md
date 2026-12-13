# Flow control, events and waits

How many of a workflow's steps run at once, how fast files start it, which of a burst start it at all, which go
first, what stops a file's run, and steps that wait. Built: everything on this page is on master (ADR-079) unless marked
planned. The ideas and names follow what workflow engines such as Inngest call them, so they read familiar; it all runs
inside Fusion's own engine, with no extra server.

In Fusion, one file going through a workflow is what other engines call one "run" of a function. Throttle, rate limit
and debounce look at files **starting** the workflow (their first step); concurrency looks at **steps running**;
priority at which ready step goes first; `cancel_on` at a file's unfinished steps.

## Setting it

On the canvas, open the side panel's **Flow control** section (your own workflows; copy a built-in one first). Each
setting is also a field at the top of the workflow's JSON, so agents set it with `PUT /api/flows/{id}`:

```json
{
  "concurrency": [{"limit": 2, "key": "folder"}],
  "throttle": {"limit": 10, "period": "1m", "burst": 2, "key": "collection"},
  "rate_limit": {"limit": 1, "period": "1h", "key": "resource"},
  "debounce": {"period": "30s", "key": "folder", "timeout": "10m"},
  "priority": {"run": [{"when": {"op": "kind", "any": ["audio"]}, "add": 300}]},
  "cancel_on": [{"event": "tag.added", "match": "resource", "if": {"path": "/tag", "cmp": "eq", "value": "skip"}}],
  "retries": 3,
  "triggers": ["event:invoice.paid"]
}
```

Times are written `30s`, `5m`, `1h`, `2d`, `1w`, or as a number of seconds.

### Keys

A key splits the files into groups that each get their own limit, so one busy group can't use up everyone's share:

| Key | Groups files by |
|---|---|
| none | the whole workflow (one limit for all) |
| `resource` | each file on its own |
| `folder` | the folder the file is in |
| `collection` | its first collection (`none` when it's in none) |
| `kind`, `ext`, `mime`, `origin` | that field of the file |
| `parent` | the file it was found in (an email's attachments together) |
| `fact:<name>` | the value of one of its facts, as `fact:speaker` |

## The settings

| Setting | What it does |
|---|---|
| `concurrency` | At most `limit` of the workflow's steps run at once, across all its runs, per key. With a key, the keys take turns, so a quiet folder isn't stuck behind a busy one. Up to two limits (say one per folder and one for the whole workflow). `"scope": "all"` shares the limit with every workflow that names the same key. This sits beside each lane's width and the engine's own limits. |
| `throttle` | At most `limit` files start the workflow per `period`, per key (`burst` more at once). The rest wait their turn; none is dropped. |
| `rate_limit` | At most `limit` files start it per `period`, per key. The rest are **skipped** (the run shows them as skipped, "rate_limited"). |
| `debounce` | A file waits until its key has had nothing new for `period`; only the last file that came for the key runs, the earlier ones are skipped ("debounced"). `timeout` runs it anyway that long after the first one came. |
| `priority` | Rules, first match wins: files a rule's `when` holds for go `add` seconds ahead (up to 600), or behind when negative. A rule looks at the file only (kind, folder, facts...). |
| `cancel_on` | When an event of that name comes about a file (`"match": "resource"`, the default) and passes the `if` test, that file's unfinished steps in this workflow's runs are cancelled (running ones are stopped). `"match": "any"` cancels every unfinished file of the workflow's runs. |
| `retries` | Tries again after a failure for every step that sets none of its own (0: never). |

Waiting items show on the run's page as **retry**, with why ("throttle: ...", "debounce: ..."); they take no place in
any lane while they wait, and a restart keeps them waiting.

## Events

An event has a name, the files it is about, and data:

```json
{"name": "invoice.paid", "resources": ["x12"], "data": {"amount": 40}}
```

They come from:

- **The app itself**: `tag.added` (data: `tag`, `by`), `resource.added`, `media.added`, `media.transcribed`.
- **`POST /api/events`**, from you, a script or an agent (signed in as any API call).
- **A webhook** whose action is **Sends an event**: a call's body names the event (`name`, else `hook.<hook id>`), its
  files and data, so programs outside Fusion can send events without signing in (the hook's token is the check). See
  [Hooks and triggers](hooks-and-triggers.md).

Three things listen:

1. **`event:<name>` triggers**: a workflow that is on takes the files an event names.
2. **Wait for an event** steps (below).
3. **`cancel_on`** (above).

`GET /api/events/heard` (`name`, `limit`) lists the last events heard, newest first, with what took each (`run:<run>`,
`wait:<item>`, `cancel:<run>:<file>`). The app's own events are kept only when something took them.

## Steps that wait

| Step | What it does |
|---|---|
| **Sleep** (`flow.sleep`) | Waits `for` a while (`30s`, `2h`, `1d`) or `until` a time (`2026-12-08T09:00:00Z`, or its `until` input), then passes its `value` on. |
| **Wait for an event** (`flow.wait_event`) | Waits for an `event` about this file (`match: resource`) or any of that name (`match: any`) whose data passes the `if` test, for up to `timeout` (7 days by default). Puts out the `event`, or null with `timed_out` true. Only events after it starts waiting count. |

Both hold their item without a lane or a try, keep their deadline across restarts, and show as waiting on the run's
page. Connect their `value` (or `event`) output to the next step's `go` input to make it wait.

## Traces, logs and the dashboard

Every try of every step is kept for 30 days, from the moment it was ready to the moment it ended, with how it ended
(done, already done, failed, to try again, waiting, blocked, skipped, cancelled) and its error. Steps can add log lines
of their own (`ctx.log(level, message, fields)` in a step's code), and the engine adds one each time a try fails.

- **A run's page** shows a **Timeline**: each step of each file as bars on one time line, hatched while it waited for a
  place, coloured by how each try ended, with the log lines under it. Pick a file to see only its path.
- **Workflows › Dashboard** shows, over the last hour, day, week or month, for every workflow or one: tries started,
  done and failed, how long steps take and wait, how many wait in the queue (sampled each minute), the steps that fail
  most with their last error, and the latest failures. Its buttons act on many runs at once: **Try failed items
  again**, **Cancel runs going**, and **Run failed files again in new runs** (what they had already done
  comes from the memo, so only what failed runs again).
- **Workflows › Events** lists the last events heard and what took each.

Agents read the same:

| Route | What |
|---|---|
| `GET /api/flows/runs/{run}/trace?resource=x12&limit=5000` | `spans` (item, resource, node, step, attempt, queued, started, ended, state, kind, error) and `logs` (at, item, resource, node, level, msg, fields), oldest first |
| `GET /api/flows/metrics?hours=24&bucket=3600&flow=<id>` | `series` (per bucket: started, done, failed, retried, ms_avg, ms_max, wait_ms_avg, ready, running, waiting), `totals`, `now` (the queue now), `steps` (by failures), `errors` (latest) |
| `POST /api/flows/bulk` | `{"action": "retry" \| "cancel" \| "rerun", "flow": "<id>", "since": <unix time>, "states": ["failed"]}`: what it did, with `count`, `runs` and a `message` |

The queue's depth over time is kept for all workflows together, not one by one.

## Shadows, A/B variants and scores

Try a change on real work without changing anything, then compare.

- **Shadow.** Copy a workflow, change what you want to try (another model, prompt or step), and set **Shadow of** to the
  first workflow's id (side panel, **Flow control › Experiments**, or `"shadow_of": "<id>"` in the JSON). From then on,
  every file the first workflow takes, by its triggers or by hand, goes through the shadow too, at the same time. The
  shadow writes nothing to your library and sends nothing out: its output, dataset and source steps are skipped. Its
  results, traces and scores are kept, to compare. Its own triggers are left aside.
- **Variants.** Give two or more workflows the same **Variant group** (`"variant": {"group": "summary", "weight": 3}`).
  Each file their triggers bring goes to one of them only, by weight (3 to 1 sends about three in four to the first),
  and always the same one while the group doesn't change. A run you start by hand takes every file you give it.
- **Scores.** Give a node a score as you give it a retry: `"score": {"name": "wer", "from": "wer"}` keeps the number
  (or true/false as 1/0) on its `wer` output each time it's done. People and agents add scores of their own with
  `POST /api/flows/scores` (`{"run", "resource", "name", "value", "note"}`), say after reviewing a result.
- **Compare.** **Workflows › Compare** puts two workflows side by side: each score's mean, count, lowest and highest,
  and over the files both scored, how often B was higher, lower or the same; and for nodes both have, how often their
  outputs for the same file were the same. `GET /api/flows/compare?a=<id>&b=<id>&hours=168` gives agents the same.
- **Eval sets.** `GET /api/flows/scores?flow=<id>&name=<score>&since=<unix time>&format=jsonl` downloads the scores as
  rows, one JSON object per line: `at`, `flow`, `shadow_of`, `variant`, `run`, `resource`, `node`, `name`, `value`,
  `source` (`node` or `api`), `note`.

## Planned

- Batching (several events in one step).
- Throttle and debounce keys over an event's data, not only the file.
