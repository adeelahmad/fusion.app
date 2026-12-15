# Transcribe the rest

Some settings transcribe only part of a recording:

- **Known voices only** (a watched folder's or Settings' `only_known_voices`) transcribes only the parts of voices you
  have named;
- a collection's voice rule can transcribe only some voices, or leave some voices out.

The other speakers' parts are left out of the transcript. Those recordings show a **Transcribed in part** badge, with
whose parts were kept and how many lines were left out.

**Transcribe the rest** transcribes only the parts that no line covers yet, whoever speaks in them, and merges the new
lines in by time. The lines already there stay as they are, with your corrections, notes, highlights and tags. Before
anything changes, the transcript's history keeps a version called "Before transcribing the rest", so you can restore
it from the recording's History. It runs in the background: follow it, or stop it, under Jobs, top right.

## Where

| Where | How |
|---|---|
| A recording | **Transcribe the rest** beside its badge, or **Reprocess › Transcribe the rest** |
| Some recordings, or a whole search | Pick rows in a list (or pick all), then **Transcribe the rest** in the bar |
| All of them | Search shows a notice when some are transcribed in part: **Transcribe the rest of all**. Search `is:partial` lists them |
| Command line | `fusion run --fill-gaps FILE…`, or `fusion run --partial` for every partly transcribed recording |
| MCP | `partial_recordings` lists them; `transcribe_rest` (ids, or `all: true`) starts it. Only Fusion's own MCP token may start it, not an app signed in with OAuth |
| The assistant | "Transcribe the rest of my partly transcribed recordings" |

## Good to know

- A recording that is filled in loses its badge, also when nothing new was said in the parts left out.
- New lines have no translation until the recording is translated again.
- If it fails, nothing of the recording changes: the run's log (System › Logs › runs) says why.
- **Transcribe again** (Reprocess) is different: it transcribes the whole recording under the current settings and
  replaces the lines (the old ones stay in History).
