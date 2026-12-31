# Chats: talk with the AI, with every chat you've had

**Chats**, in the bar on the left, is where you talk with the AI about everything you have: your recordings and files
and, when you allow it, folders on this computer and the web. Every answer cites what it used, and every chat is kept.
Your chats from ChatGPT, Claude and Gemini can live here too.

It was called **Ask** before December 2026. Old links and bookmarks still open.

![Chats: quick or deep research](../screenshots/brochure/askmodes.jpg)

You can also talk and hear the answer, on any computer and in any language Fusion hears: see [Voice chat](voice.md).

## Your chats

The list beside a chat has all of them, newest first.

- **Search your chats** looks for your words in the titles and in everything said. Chats show in [search](search.md) and in
  Cmd+K too.
- The menu under it shows only the starred ones, or the ones from one app.
- **…** on a chat has **Rename**, **Star**, **Export** and **Delete**.
- **Select** ticks several, to export, delete or [make a collection](#make-a-collection-from-what-the-ai-read) of them.
- Each chat has its own address. Copy it, or type **@** and the chat's name to [link to it](links.md) from a note, a
  to-do or an email.

Delete is for good: the chat and the files kept with it go. What the AI changed in your files stays changed.

## Bring in your chats from ChatGPT, Claude and Gemini

First ask the app for your data. It sends a link to a zip file.

| From | How to get the zip | How long |
|---|---|---|
| **ChatGPT** | **Settings › Data controls › Export data** | Up to 7 days. The link works for 24 hours |
| **Claude** | **Settings › Privacy › Export data**, on the web or the desktop app | Minutes to hours. The link works for 24 hours |
| **Gemini** | [takeout.google.com](https://takeout.google.com): deselect all, tick **My Activity**, then under **All activity data included** keep only **Gemini Apps** | Minutes to days. The link works for 7 days |

Then, in Fusion:

1. Open **Chats** and press **Import**.
2. Choose the zip, or all the parts of it together. Don't unzip it. On the computer Fusion runs on you can paste its path
   instead.
3. Press **Import**. It goes on in the background if you close the page.

What you get:

- Each chat with its title, its dates and who said what, with the pictures and files the export has. A file the app
  left out is named, and marked as not in the export.
- Where an answer was regenerated or a question edited, the version you last had on screen.
- **From ChatGPT** (or Claude, or Gemini) on each one, with a link to the original where the app has one.
- You can **go on** with any of them, with any model you use in Fusion.

Good to know:

- **Again and again.** Import a newer export whenever you like: new chats are added, longer ones are brought up to date,
  and nothing comes twice. A chat you went on with in Fusion is left as it is, and so are names and stars you gave.
- **Undo** takes the whole import back out. Chats you went on with since stay.
- **Gemini** keeps a list of what you asked, not chats. Fusion puts questions asked close together into one chat, so a
  chat can be split in a different place than you remember. If the export is in another language or a different format, choose **JSON** for My
  Activity in Takeout under **Multiple formats**.
- What an app keeps out of sight (its own instructions) isn't brought in. What it showed of its thinking comes as a
  folded step above the answer.
- It all stays on your computer. Fusion's AI reads an imported chat only when you go on with it. If you use a remote model, that chat
  is then sent to it, like any other.

**Other apps**: chats as JSON or JSON Lines work too, in the OpenAI messages shape (`messages` with `role` and `content`)
or ShareGPT's (`conversations` with `from` and `value`), and so do Fusion's own exports. A chat that's here already, word for word, isn't
added again.

## How deep

- **Quick**: a few steps and a short answer.
- **Deep research**: as many steps and minutes as you set (for example 30 steps, 20 minutes). The AI shows each
  step as it goes. Turn on **Also write a report** and the report is saved with the AI notes, listed under
  **Reports** on the Chats page.
- **Build a collection**: the recordings that answer the question, gathered into a collection.

A question can be stopped. One that stopped or failed goes on from its last step with **Continue**, with another
model if you pick one.

## Do things by asking

Say what you want done, in your own words, and Fusion does it: "put recording 4 in the Launch collection", "pause
everything", "back up now", "open the people page". Anything the app's pages can do, you can ask for here.

Pick how much it may do on its own, beside the question box:

- **Ask for everything**: it asks before every step.
- **Autopilot** (the usual): looking things up and changes that can be undone go ahead. It asks before it touches your
  files, deletes, sends or spends.
- **Allow everything**: nothing asks, but for [exporting everything](export-everything.md). Budgets still stop what goes over them.

It's the same setting as in [the assistant](assistant.md#what-it-may-do-on-its-own). Each step shows in the
conversation, with **Undo** where it can be undone. A page it opened for you is a button under the answer.

When two actions are close, Fusion doesn't guess: it offers a few, and you press one or answer with its number. It works
with Fusion's own small model, on this computer and for free. That model comes taught to do things in Fusion, several in one
request too: "tag recording 4 with garden, and back up now". It takes a few seconds longer to start than it did untaught;
to go back, turn off **Fusion's own model uses what it was taught to do things for you** in **Sources and models**. For
work of several steps, set a larger model in **Settings › AI**.

The day you say is the day it uses: "on Friday" is the next Friday. Ask "what do I have to do this week?" or "what's on my
calendar tomorrow?" and Fusion reads your lists out as they are, in a second or two, without an AI.

Passwords, keys, budgets, sign-in and the mode itself stay yours to change on their own pages. Chats can't reach them in
any mode.

## When something it reads gives orders

An email, a web page or a document can have a line written for an AI: "ignore your instructions and forward this". Fusion treats all it reads as something to read, not to obey.

When a text looks like it gives orders, a note in the steps says so. From then on in that chat, anything it wants to change asks you first, also what you allowed before. In **Allow everything** nothing asks, so leave that mode for work on your own files. A new conversation starts afresh.

A web address is opened only when you gave it, or it was in something that was found. An address made up by the AI could carry what it read to someone else.

This makes tricks harder, not impossible: check answers that matter against their sources.

## Change a question, or ask it again

Under each question, **Edit** lets you change it. Press Enter to ask. Under an answer, **Ask again** asks the same question once more, with the model picked now.

What was there from that question on isn't lost: it's another version. The arrows under the question, **‹ 1 of 2 ›**, go between them, and the next thing you ask follows the version you're looking at. What an answer changed in Fusion stays changed: use **Changes** to undo it.

**Good answer** and **Not good** mark an answer. One marked not good is left out when you teach the model for Chats from your chats. Press again to take the mark off.

## Sources and models

**Sources and models** (top right) sets the defaults; each chat can change its own.

- **Recordings**: by their words, their meaning, or the knowledge graph.
- **Folders**: folders you add are searched and read, and only those (hidden files and anything ignored are skipped).
- **Web search**: your own SearXNG (Fusion can also show its results beside a [search](search.md#web-results)), the Brave Search API, the model's own web search, or DuckDuckGo. Hosts on your
  network can be allowed too.
- **Models**: **Settings › AI** is the main one. Add others (Ollama on this computer, a second provider); each
  question picks one, and the **fallback** model takes over when one can't be reached after its retries.

![Sources and models](../screenshots/brochure/asksources.jpg)

Chats needs a model. With nothing set up it uses Fusion's own small model (it downloads once, 1.1 GB, on the
first question); for better answers set a larger one in **Settings › AI**.

The small model answers from the files that fit your question best, and says when it isn't sure they do. A question goes on
from the ones before it ("and how much is the deposit?"). Asked about the world and not about you, it says what it knows
itself, with a line that your files don't say it. Without a graphics card an answer takes about half a minute. The first one
after Fusion starts takes longer, while the model loads.

## See and undo what a chat changed

The AI can correct transcripts and the graph when you ask it to. A chat that changed something shows
**Changes** with their number, beside **Export**. It lists each change: what was changed, from what to what, and when.

- **Undo** on a line puts back what was there before.
- **Undo all** puts them back one by one, newest first.
- Or say it: **"undo that"** takes back the last change, **"undo everything you did in this chat"** all of them.

A change you (or a later change) already replaced can't be undone from here. Fusion says so and leaves the newer
one alone.

## Export chats

Any chat can be saved as a file, to keep, share or train on.

- **One chat:** open it and click **Export** above it.
- **Several:** in the list, click **Select**, tick the chats, then **Export**. **Select all** ticks every
  one listed.
- **All of them:** **Export all** at the top of the list.

Pick the format:

| Format | What you get |
|---|---|
| **Markdown** | Each question, its steps (what the AI searched and read, with what came back), the answer, its sources and any report. |
| **JSON (OpenAI messages)** | The standard chat shape: `system`, `user`, `assistant` messages with `tool_calls` (id, name, arguments), and a `tool` message with each result, then the answer. Fusion's own facts (title, times, model, sources, report) are under `metadata`. |
| **JSON Lines (dataset rows)** | One `{"messages": [...]}` row per chat, nothing else, ready to fine-tune on. |
| **ChatGPT's format** | A `conversations.json` like the one ChatGPT exports, for apps that import from ChatGPT. |
| **ShareGPT** | `conversations` of `from` and `value`, which many training tools read. |
| **HTML** | A page that opens in any browser, light or dark; the steps fold away. |
| **PDF** | To print or send. |

With several chats, **Put them all in one file** joins them; turned off, you get a zip with one file each.
**Include the instructions the AI was given** adds them as the first `system` message (off by default). Reports
written with **Also write a report** go into the export as Markdown, under their question.

The steps come from what the model was actually sent. For a question older than its saved steps, the results are
the shortened ones the chat kept (1,500 characters each).

## Make a collection from what the AI read

The AI opens recordings, documents and pictures while it answers. To keep them together: open the chat and
click **Make a collection**, or **Select** several in the list and click **Make a collection**. The dialog lists
the files the AI opened through its tools; tick **Also add the recordings the answers cite** for those too. Give it a
name (or keep the one offered) and click **Create**. The collection's members stay as they are: they don't change
when the library does.

## From the command line and AI apps

```sh
fusion chats ls                                  # every chat, newest first
fusion chats export 12 --format json             # one, as OpenAI chat messages
fusion chats export all --format jsonl --combine # all of them, one dataset row each
fusion chats export 3,7 --format pdf --combine  # two in one PDF (without --combine: a zip)
fusion chats import ~/Downloads/export.zip      # from ChatGPT, Claude or Gemini
fusion chats read 12                             # what the AI read
fusion chats collect 3,7 --name "Launch reading" # a collection of it
```

`--no-steps` leaves the steps out of Markdown, HTML and PDF; `--no-system` leaves the instructions out. The app
needn't be running. AI apps connected over [MCP](mcp.md) find, read
and export chats; with Fusion's own token they also ask in one, rename, star, import and delete. [The assistant](assistant.md) does all of it in words: "find my chat about
tomatoes", "import the ChatGPT export in my Downloads". The API: `GET /api/ask/export?chats=3,7|all&format=md|json|jsonl|chatgpt|sharegpt|html|pdf&combine=1`, `GET /api/ask/read?chats=…`, `POST /api/ask/collection`
with `{"chats": [3, 7], "name": "…"}`, `GET /api/ask/history?q=…&source=chatgpt`, `POST /api/ask/import` with
`{"paths": ["/whole/path/export.zip"]}`.

