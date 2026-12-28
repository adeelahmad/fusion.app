# Ask: research, reports and several models

**Ask** (under Find) answers questions about everything you've recorded and, when you allow it, folders on this
computer and the web. Every answer cites what it used; every conversation is kept.

![Ask: quick or deep research](../screenshots/brochure/askmodes.jpg)

You can also ask by voice and hear the answer, on any computer and in any language Fusion hears: see
[Voice chat](voice.md).

## How deep

- **Quick**: a few steps and a short answer.
- **Deep research**: as many steps and minutes as you set (for example 30 steps, 20 minutes). The AI shows each
  step as it goes. Turn on **Also write a report** and the report is saved with the AI notes, listed under
  **Reports** on the Ask page.
- **Build a collection**: the recordings that answer the question, gathered into a collection.

A question can be stopped. One that stopped or failed goes on from its last step with **Continue**, with another
model if you pick one.

## Do things by asking

Say what you want done, in your own words, and Ask does it: "put recording 4 in the Launch collection", "pause
everything", "back up now", "open the people page". Anything the app's pages can do, you can ask for here.

Pick how much it may do on its own, beside the question box:

- **Ask for everything**: it asks before every step.
- **Autopilot** (the usual): looking things up and changes that can be undone go ahead. It asks before it touches your
  files, deletes, sends or spends.
- **Allow everything**: nothing asks. Budgets still stop what goes over them.

It's the same setting as in [the assistant](assistant.md#what-it-may-do-on-its-own). Each step shows in the
conversation, with **Undo** where it can be undone. A page it opened for you is a button under the answer.

When two actions are close, Ask doesn't guess: it offers a few, and you press one or answer with its number. It works
with Fusion's own small model, on this computer and for free. For work of several steps, set a larger model in
**Settings › AI**.

Passwords, keys, budgets, sign-in and the mode itself stay yours to change on their own pages. Ask can't reach them in
any mode.

## Sources and models

**Sources and models** (top right) sets the defaults; each conversation can change its own.

- **Recordings**: by their words, their meaning, or the knowledge graph.
- **Folders**: folders you add are searched and read, and only those (hidden files and anything ignored are skipped).
- **Web search**: your own SearXNG (Fusion can also show its results beside a [search](search.md#web-results)), the Brave Search API, the model's own web search, or DuckDuckGo. Hosts on your
  network can be allowed too.
- **Models**: **Settings › AI** is the main one. Add others (Ollama on this computer, a second provider); each
  question picks one, and the **fallback** model takes over when one can't be reached after its retries.

![Sources and models](../screenshots/brochure/asksources.jpg)

Ask needs a model. With nothing set up it uses Fusion's own small model (it downloads once, 1.1 GB, on the
first question); for better answers set a larger one in **Settings › AI**.

## See and undo what a conversation changed

Ask can correct transcripts and the graph when you ask it to. A conversation that changed something shows
**Changes** with their number, beside **Export**. It lists each change: what was changed, from what to what, and when.

- **Undo** on a line puts back what was there before.
- **Undo all** puts them back one by one, newest first.
- Or say it: **"undo that"** takes back the last change, **"undo everything you did in this chat"** all of them.

A change you (or a later change) already replaced can't be undone from here. Fusion says so and leaves the newer
one alone.

## Export conversations

Any conversation can be saved as a file, to keep, share or train on.

- **One conversation:** open it and click **Export** above the conversation.
- **Several:** in the history, click **Select**, tick the conversations, then **Export**. **Select all** ticks every
  one listed.
- **All of them:** **Export all** at the top of the history.

Pick the format:

| Format | What you get |
|---|---|
| **Markdown** | Each question, its steps (what the AI searched and read, with what came back), the answer, its sources and any report. |
| **JSON (OpenAI messages)** | The standard chat shape: `system`, `user`, `assistant` messages with `tool_calls` (id, name, arguments), and a `tool` message with each result, then the answer. Fusion's own facts (title, times, model, sources, report) are under `metadata`. |
| **JSON Lines (dataset rows)** | One `{"messages": [...]}` row per conversation, nothing else, ready to fine-tune on. |
| **HTML** | A page that opens in any browser, light or dark; the steps fold away. |
| **PDF** | To print or send. |

With several conversations, **Put them all in one file** joins them; turned off, you get a zip with one file each.
**Include the instructions the AI was given** adds them as the first `system` message (off by default). Reports
written with **Also write a report** go into the export as Markdown, under their question.

The steps come from what the model was actually sent. For a question older than its saved steps, the results are
the shortened ones the conversation kept (1,500 characters each).

## Make a collection from what the AI read

The AI opens recordings, documents and pictures while it answers. To keep them together: open the conversation and
click **Make a collection**, or **Select** several in the history and click **Make a collection**. The dialog lists
the files the AI opened through its tools; tick **Also add the recordings the answers cite** for those too. Give it a
name (or keep the one offered) and click **Create**. The collection's members stay as they are: they don't change
when the library does.

## From the command line and AI apps

```sh
fusion chats ls                                  # every conversation, newest first
fusion chats export 12 --format json             # one, as OpenAI chat messages
fusion chats export all --format jsonl --combine # all of them, one dataset row each
fusion chats export 3,7 --format pdf --combine  # two in one PDF (without --combine: a zip)
fusion chats read 12                             # what the AI read
fusion chats collect 3,7 --name "Launch reading" # a collection of it
```

`--no-steps` leaves the steps out of Markdown, HTML and PDF; `--no-system` leaves the instructions out. The app
needn't be running. AI apps connected over MCP have `list_chats` and `export_chat`. The API: `GET /api/ask/export?chats=3,7|all&format=md|json|jsonl|html|pdf&combine=1`, `GET /api/ask/read?chats=…`, `POST /api/ask/collection`
with `{"chats": [3, 7], "name": "…"}`.

