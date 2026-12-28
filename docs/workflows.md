# Workflows

A workflow (a "flow" in the code and the API) is what Fusion does with what it takes in, step by step: transcribe a
recording, read the text on a picture, build a dataset, send something somewhere. Workflows have their own menu,
**Workflows**, in the main navigation.

Built: everything on this page is on master. Planned items are marked as planned.

## The Workflows page

`/workflows` has three tabs:

| Tab | What it shows |
|---|---|
| **Workflows** | The built-in workflows (read-only; make a copy to change one) and your own, each with whether it is on, how it starts, what it takes and its last run. **New workflow** starts one on the canvas; **Engine settings** sets how many runs go at once, retries and the most steps a file may take. |
| **Runs** | Every run, newest first, filtered by workflow and state, live as runs move on. |
| **Webhooks** | Every webhook, whichever workflow it belongs to (see [Hooks and triggers](hooks-and-triggers.md)). |

The old `/flows…` addresses still open the same pages.

## A workflow's page

Open a workflow from the list to reach `/workflows/<id>`. It shows, top to bottom:

- **The header**: name, on or off, id, version, what it takes, how many steps. Buttons: **Run…** (by hand, see
  below), **Edit on the canvas** (`/workflows/<id>/edit`), **Make a copy**, **Turn on / Turn off**.
- **Problems**, when it has any. It doesn't run until they're fixed on the canvas.
- **How it starts**: its triggers in words (by hand, as files or recordings arrive, after a step in another workflow,
  when a file gets a tag, on a schedule). Change them on the canvas.
- **Webhooks**: this workflow's webhooks, with their address, a test call, the token and a ready curl line, and the
  last 20 calls with what came of each.
- **Its steps**, drawn as saved. Select a step to open the canvas.
- **Its runs**, newest first.
- **Earlier versions**: every saved version is kept; open one on the canvas to look at it or bring it back.

## Loops

**For each (loop)** goes over a list and **Repeat (while / until loop)** goes round until a test holds, the body says
stop or a safety cap is reached; each runs a body workflow per element or round. See [Loops](nodes/loops.md).

## Running a workflow by hand

**Run…** asks what to run over: everything the workflow takes, a collection, a search, or files you pick. A **dry
run** first shows how many items each step would get and how many are done already (a step never does the same work
twice for the same bytes). Each step can be switched off for this run only. Agents do the same with
`POST /api/flows/{id}/runs` (`{"scope": {...}, "dry_run": true}`).

## A run's page: debugging

Open a run from any list (`/workflows/runs/<run>`). It shows:

- **Progress**, live: the workflow as the run started it, each step with its counts, and the items by state. Pause,
  resume, cancel and retry the run from the header.
- **Steps**: each step's items taken together: how many, done, failed, waiting or to try again, the tries (and how
  many items took more than one), how long each item took on average and the longest, and the latest error. Select a
  row to list that step's items; select an error to inspect the item it came from.
- **One resource's path**: one file through every step. Select a step to see what it was given and put out, and
  **replay from it**: that step and the ones after it run again for this file, past the memo.
- **Items**: one per step and file, filtered by state and step, with why each stopped, its tries and how long it took.
  **Inspect** opens an item: the file, its state and why, when its last try started, how long it took, its tries and
  crashes, its lane, its error in full, and its inputs and outputs as JSON. From there, **Retry it** (a failed,
  cancelled or waiting item) or **Replay from here** (a finished one). Items a review step holds wait for **Approve**
  or **Reject**.
- **What happened**: the run's events, newest first.

The same data for agents:

| What | Route |
|---|---|
| A run, with the workflow as it started | `GET /api/flows/runs/{run}` |
| Its items (`node`, `state`, `resource`, keyset `after`) | `GET /api/flows/runs/{run}/items` |
| One item's inputs and outputs | `GET /api/flows/runs/{run}/items/{item}` |
| Each step's counts, tries, times and latest error | `GET /api/flows/runs/{run}/steps` |
| Its events | `GET /api/flows/runs/{run}/events` |
| Pause, resume, cancel, retry | `POST /api/flows/runs/{run}/pause` (`resume`, `cancel`, `retry`) |
| Replay from a step | `POST /api/flows/runs/{run}/items/{item}/replay` |

Item times: each item records when its last try started (`started`); for a finished item, it took `updated - started`
seconds. Runs made before this version have no start times, so their steps show "—".

How many steps run at once per folder or collection, throttles, rate limits, debounce, priority rules, stopping a
file's run on an event, events themselves and the steps that sleep or wait for an event are in
[Flow control, events and waits](flow-control.md).

A step that waits for a person (**Ask a person to approve**, answered on the Approvals page or in Telegram) is in
[approvals.md](approvals.md).

## Planned

- AI spend per workflow and per run, against budgets (in progress in another thread).
- Per-workflow overrides of the engine's limits.

## Conditions, tools and code on the canvas

**Conditions** are picked from lists. Select a step or a connection and open **Only when…** to let through only some
files or values: a kind of file, its ending, size, folder, collection, date, language, tags, another detail by name, or
a value the step before gave (`result.score` is at least 0.8). Add several, and choose whether all or any must hold.
**If / else**, each case of a **Switch** and the **Repeat** loop's *Until* use the same list. **Show as JSON** has the
condition as it's saved; one with groups inside groups can only be edited there.

**The AI agent's tools** are a list too: tick a whole group (Recordings, Web, Corrections, …) or open it and tick single
tools.

**The Python node** has a code editor: line numbers, coloured words, Tab to indent (Esc, then Tab, leaves the box), and
**Try it**, which runs the code once on an input you type, outside any workflow. It also has:

- **Its own inputs and outputs.** Add them by name and type, and the node gets a dot for each, checked like any other
  step's. The code reads `job["inputs"]["name"]` and returns a dict with its outputs.
- **Sites it may call.** Name them (`api.example.org`, or `*.example.org`) and the code calls them:

  ```python
  import fusion

  def run(job):
      answer = fusion.http("https://api.example.org/words", json={"text": job["inputs"]["input"]})
      return answer.json()
  ```

  Fusion makes the call: HTTPS only, to those sites only, and redirects are not followed. The sites are part of what
  you approve, so approved code can't be pointed somewhere else. The code gets no keys.
- **Packages.** Add them in Automate › Plugins › Python, or with `fusion python add python-dateutil`. They come from
  PyPI with what they need, checked by their SHA-256. Compiled packages, such as numpy, can't run in the sandbox.
