# AI agent and model judge nodes

Two nodes for the canvas let a flow use a model only where it adds something: **Judge with a model**
(`llm.judge`) scores what earlier nodes found, and **AI agent** (`agent.run`) works on a file with tools until
it has a structured answer. Put the agent behind an *If / else* so it runs only when the local models failed
or weren't sure. Both are built (ADR-064).

## Try it in three clicks: "Ask an AI agent"

1. If no model is set up yet, click **Set up AI** (shown wherever something needs one; it opens Settings › AI
   with a model already picked for the provider), paste your API key and click **Save**.
2. Open **Workflows** and click **Run…** on **Ask an AI agent**.
3. Click **Run**.

![The built-in Ask an AI agent workflow: one AI agent node, read-only, with Run… and Make a copy](../screenshots/brochure/askagent.jpg)

The built-in flow `ask-agent` is one *AI agent* node with a ready objective: for each recording, video,
document, email or web page it runs over, the agent says who takes part, the main topics and any decisions or
things to follow up, checks names against the archive and the knowledge graph, and answers with tags and items
(people, places, things), each with a confidence. The items show up in search and on the file's page. Its tools
are the node's default (`recordings`, `meaning`, `graph`, `files`, `shell`); where the sandbox can't start (no
KVM on Linux, an Intel Mac), the shell drops out by itself and the agent runs with the rest. It runs only by hand:
copy it to change the objective or the tools.

## AI agent (`agent.run`)

You give it an **objective**, and it works on the current file the way the chat does: it searches, reads and
runs commands with the tools you allow, then replies with a JSON answer of the shape you asked for.

**Objective.** A prompt filled like *Prompt a model*'s: `{text}` (the text input, else the file's transcript
or text), `{data}` (what the `data` input brought, for example the entities a judge doubted), each field of
it as `{data_<field>}`, and `{title}`, `{name}`, `{kind}`, `{path}`, `{ref}`, `{date}`. The agent is also
told the file's name, kind and path, what Fusion knows about it (its facts) and the start of its text.

**Tools.** Pick `all`, one group, or several, or single tools by name:

| Group | Tools | Notes |
|---|---|---|
| `recordings` | `search_words`, `read_recording`, `recording_info`, `list_recordings`, `list_speakers` | |
| `meaning` | `search_meaning` | when the archive is indexed |
| `graph` | `graph_find`, `graph_walk` | the knowledge graph |
| `files` | `search_files`, `read_file`, `list_folder`, `run_command` | the file's folder, read-only |
| `shell` | `bash` | a microVM with the file's folder read-only at `/work/in`, no network; Fusion's tools are commands in it |
| `web` | `web_search`, `read_web_page` | sends searches out: off by default |
| `conversations` | `search_conversations`, `read_conversation` | off by default |
| `fixes` | `fix_line`, `fix_words`, `graph_fix`, ... | changes transcripts and the graph: off by default |

The default is `recordings`, `meaning`, `graph`, `files`, `shell`. A tool the agent wasn't given is refused
if it asks for it. The shell runs in the sandbox's microVM, which `make` builds in on an Apple silicon Mac (elsewhere
`make FEATURES=sandbox`; `fusion sandbox check` boots it once to prove it). Without it the run says the shell isn't
available and goes on with the rest. *Archive tools see* (`scope`) keeps a recording's agent to its own
transcript (`resource`, the default) or lets it search every recording (`archive`).

**Model.** *Model endpoint* empty or `main` uses Settings › AI (local by default). Name one of Settings › Search and chats
› Models' endpoints to use another, such as a frontier model; its key stays there. *Use the fallback model*
hands over to Settings › Search and chats's fallback when the first can't be reached.

**Limits.** Every one has a default and can be changed on the node:

| Setting | Default | What it does |
|---|---|---|
| Most turns (`max_turns`) | 12 | tool calls before it must answer |
| Most minutes (`minutes`) | 10 | time before it must answer |
| Most tokens (`max_tokens`) | 200000 | prompt and answer tokens over the whole run (0: no limit); the answer is written after, so a run can end a little over |
| Context size (`context_tokens`) | 0 | the model's context in tokens (0: Settings › AI's) |
| Answer tokens (`answer_tokens`) | 0 | the most one reply may take (0: Settings › AI's) |
| Compact at (`compact_at`) | 85 % | summarise the older part of the conversation when it fills this much of the context (0: never) |
| Keep after compacting (`compact_keep`) | 35 % | how much of the context the recent part may take beside the summary |
| Carry on cut replies (`continuations`) | 8 | times a reply cut by the output limit is carried on |
| Web pages (`pages`) | 5 | pages it may read |
| Text given up front (`text_chars`) | 6000 | characters of the file's text in the first message |

When a limit runs out it is asked for its answer from what it found, with lower confidences for what it
couldn't check. The workflow engine's own limits (steps per file, retries, runs at once) and Fusion's memory
limit (the shell's VM takes 512 MB from it while a command runs) apply as for any node.

**Answer.** By default a JSON object: `summary`, `tags` (words), `items` (each a `label` with `type`,
`confidence` 0 to 1 and `note`), `metadata` (an object) and `confidence`. Give your own JSON Schema to change
it, or pick *Answer: text*. An answer that isn't the shape asked for gets one more turn to mend it, then the
step fails with what was wrong.

**Outputs.** `json` (the answer), `text`, `tags`, `items` (its tags as items when it gave none), `confidence`
and `run` (endpoint, model, turns, tokens, compactions, what ran out, the tools it had, what wasn't available,
its steps). With *Keep its items as results* on (the default) its items show in search (`node:agent.run`,
`label:`, `confidence:>0.8`) and on the file's page; with *Keep its metadata as facts* on, `metadata` becomes
the file's facts, as a model's (below anything you set yourself). Its tokens count as the run's cost.

A stopped or retried agent goes on from its last step.

## Judge with a model (`llm.judge`)

Give it `items`: a list, or an object holding one under `items`, `entities`, `tags`, `labels` or
`predictions` (so *Prompt a model*'s JSON connects directly). A model (Settings › AI's, or the endpoint you
name) scores each against the text, 0 to 1, with a reason, 40 items a call.

| Output | What it carries |
|---|---|
| `items` | every item with `confidence` and `reason` |
| `low` | the items under the threshold, or nothing when there are none |
| `high` | the items at or over it |
| `verdict` | `low_count`, `high_count`, `min_confidence`, `mean_confidence`, `threshold`, `low`: for an If |

Settings: *Threshold* (0.7), *Criteria* (what a score means), *Evidence given* (`text_chars`, 24000).

## The example flow: "Entities, judged, doubtful ones to an agent"

The built-in flow `entities-check` (run by hand, on recordings, videos, documents, emails and web pages)
shows the pattern:

1. **Find entities** (*Prompt a model*, Settings › AI): the people, places, organisations and things named in
   the text, as JSON.
2. **Judge them** (*Judge with a model*): each scored; threshold 0.7.
3. **Any doubtful?** (*If / else* on the judge's `verdict`: `low_count > 0`).
4. **Check them (AI agent)**: runs only on the *then* branch (its `go` input), given the doubtful entities as
   `{data_low}`, with the archive, the graph and the file's folder as tools. Set its *Model endpoint* to a
   frontier model to pay for one only here.
5. **Entities** (*Merge*): the agent's items when it ran, else the judge's.

Clone it to change it: a stricter threshold, other tools, a different objective, or a *Switch* on the
confidence to send the worst ones to a bigger model.

## For agents and scripts

Both nodes are steps like any other: add them to a flow with `PUT /api/flows/{id}`, run with
`POST /api/flows/{id}/runs` or `fusion flow run entities-check <file>`, and read each item's outputs from the
run's items. `GET /api/flows/steps` lists their params with defaults.
