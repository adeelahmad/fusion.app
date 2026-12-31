# Fusion: the full guide

Everything that used to be in the README below the install steps: the command line, the catalogue, the web app, the graph, AI, watched folders, nodes, settings and tests. The feature list with every status and user journey is in the [README](../../README.md).

## Use

```sh
fusion                              # everything under the current folder
fusion ~/Recordings call.m4a        # folders and files
fusion --only-urdu                  # Roman Urdu only; English files are probed and left for later
fusion --enhance auto               # measure each recording, repair what's wrong before transcribing
fusion -o txt,srt,dialog,json       # outputs (default txt,srt,dialog)
fusion --json                       # JSON lines on stdout (file / progress / vitals / summary)
fusion --dry-run                    # what would happen to each file
```

Ctrl-C once: what's on the GPU finishes (for a long file, the piece being transcribed), nothing new
starts. Twice: everything stops at once (children killed, temp files removed; finished outputs are
never half-written).

### Choosing files

```sh
fusion ~/Recordings --ignore '*.tmp' --ignore 'Backups.backupdb' --ignore '2019/**'
fusion --within 30d                 # created in the last 30 days (36h, 2w, 6mo, 1y)
fusion --after 2024-01-01 --before 2024-07-01 --date-field recorded
fusion --min-size 100k --max-size 2G --min-duration 30s --max-duration 3h
```

Ignore globs are case-insensitive and gitignore-like: a name pattern (`*.tmp`, `Backups.backupdb`)
matches at any depth, a path pattern (`2019/**`, `**/WhatsApp Audio/*.opus`) matches under the input
folder, a trailing `/` means folders only, `!pattern` brings a file back, and an ignored folder is
not walked. `ignore:` in the config and `--ignore` add up; a `.pyttsignore` file in any folder adds
patterns for that folder's subtree. A file named on the command line is never ignored by a glob.

Dates: `--date-field created` (default: the file's birth time on macOS/Windows, its modified time
elsewhere), `modified`, or `recorded` (the recording's own date tag, such as QuickTime creationdate; the
created date when it has none). `--after` is on or after, `--before` strictly before; both also take
an age (`--after 90d`). Duration and recorded-date limits need each file's media info: it comes from
the catalogue when the file is known at its current size, else from ffprobe (8 at a time). The run
and `--dry-run` say how many files each filter left out.

### Long files: progress is saved

A long recording is transcribed in pieces of about `checkpoint_minutes` (default 15) of audio, cut
at pauses. Each finished piece is saved next to the file (`x.transcription.partial`), so after Ctrl-C,
a crash or a reboot the next run resumes where it stopped and transcribes only what's left (the
transcript is the same as an uninterrupted run's). Pieces of one file use every GPU slot, so a single
long file no longer leaves the second slot idle at the end of a batch. The checkpoint is removed once
the file is done, and ignored when the file or the settings that shape its transcript change (or with
`--overwrite`). `--checkpoint-minutes 0` transcribes in one go.

Worker processes give cached GPU memory back after every call, are replaced every ~50 files, and a
worker that grows past `worker_memory_gb` (default the larger of 8 GB and 15 % of RAM, measured like
Activity Monitor's Memory column) gets its pool restarted. `classify_device: cpu` keeps the
music/speech check off the GPU entirely.

### Speed

The GPU (whisper.cpp) is the expensive part, so everything else is arranged to keep it fed:

- **Worker priority.** CPU workers serve the work that leads to the GPU first (measuring, VAD, the
  music check, cutting audio), then voiceprints, then background cataloguing.
- **Background lane.** Files transcribed before that still need cataloguing, voice indexing or
  translation are done by a separate lane, so they never hold up new files.
- **Batched VAD.** Silero runs as up to 32 streams side by side, ~3x faster on a 30-minute file (more on
  longer ones), with the
  same speech spans as a single pass (each stream warms up for 51 s and discards it).
- **Sampled music check.** On files longer than `classify_sample_minutes` (default 10), inaVAMOS hears
  that much in 30 s excerpts spread over the file (and wherever Silero heard speech before calling a
  file music) instead of all of it. On a 30-minute recording: a third of the work, the same verdict, its
  speech estimate within 2 %. `0` = all of it.
- **Long files in pieces** across both GPU slots (above).

At the end of a run the summary shows how busy the GPU was and the minutes each stage took per hour
of audio; `fusion stats --timings` shows the same over everything in the catalogue plus recent runs.
A GPU much below ~90 % busy means the CPU side is the bottleneck: raise `cpu_workers`, keep
`classify_device` on the GPU, or lower `classify_sample_minutes`.

The live view shows progress in hours of audio with x-realtime and ETA, each lane's stage with
whisper.cpp's own percentage, the translation queue, and system vitals. On Apple Silicon (via actop,
no sudo): P/E-cluster and GPU clocks against their maximum, utilisation, die temperatures, power,
DRAM bandwidth (GB/s and % of the chip's peak), fans, macOS thermal pressure, and `THROTTLING CPU/GPU`
when a busy domain is held below 90 % of its top clock while hot (the line turns red). A hot die alone
isn't throttling: Apple Silicon runs near 100 °C under sustained load by design. On NVIDIA: nvidia-smi.
Without a terminal it prints a status line every 30 s; `--json` emits the same as events.

### Very large archives

Hundreds of thousands of files go through the same steps, each one costing as little as it can:

- **Finding them**: folders are walked with `scandir` (one stat a file, no per-file path resolving), so a
  re-run over a big tree on a network share starts quickly.
- **Knowing them**: a file whose path, size and time are in the catalogue as done is skipped at once; the
  live view's totals ask the catalogue about 500 files at a time, and only a sample of new files (400, spread
  through the list) is opened to measure its length - the rest are estimated from their size, at the bytes a
  second the sampled ones of their kind came to.
- **Filtering copies, cheapest first**: the same bytes (size and the first and last 64 KB) - the same sound
  in other bytes (a hash of the decoded samples) - the same sound in part (the landmark index above, its
  Bloom filters turning new sound away in memory). Only what's left goes to whisper.

### Next to each file

| file | what |
|---|---|
| `x.transcription.txt` | transcript (the commit point: written last) |
| `x.transcription.srt` | subtitles timed to the original media |
| `x.transcription.dialog.txt` | `[00:01:23] S1: ...` with speakers |
| `x.transcription.json` | segments, times, speakers, languages, translations, media info, quality, restore steps |
| `x.transcription.translated.eng.txt/.srt` | English translation |
| `x.transcription.skipped` | why there was nothing to transcribe |
| `x.transcription.deferred` | English probe kept for a later run (`--only-urdu`, or interrupted) |
| `x.transcription.partial` | pieces of a long file finished so far (removed when it's done) |
| `x.restored.flac` | the repaired audio, with `--save-restored` |

### Re-runs

| `--existing` | |
|---|---|
| `skip` (default) | skip files whose transcript is at least `--skip-min-bytes` (default 1), or that the catalogue has done (same path, size and mtime). A copy of a recording done before takes its transcript (below). Smaller transcripts are backed up and redone. |
| `backup` | rename old outputs to `*.bak-YYYYmmdd-HHMMSS`, then redo |
| `overwrite` | redo in place |

Files transcribed before (by Fusion with speakers off, or by anything else that left these outputs)
get catalogued and their voices indexed on the next run, without re-transcribing
(`--no-backfill-voices` to skip that).

### The same recording twice

A copy of a recording done before - the same file in another folder, or the same sound in another file
(re-tagged, re-wrapped, in another container) - isn't transcribed again: it gets its own entry in the
catalogue with the transcript of the one done before as its own - every line with its speaker and
translation, the speakers (and their names), turns, mood tags, AI notes, and the title, description, notes,
chapters and fields you gave it - and its files are written next to it. Nothing is transcribed or translated.
From then on it's a recording of its own: changing one leaves the other as it is. Copies in one run wait for
the first of them, then take its transcript. `same_recording` (`--same-recording`): `reuse` (default),
`skip` (leave copies out, as before 2.10) or `transcribe`; `--existing backup` / `overwrite` transcribe
everything anyway.

A recording that holds part of one done before - a clip of it, several joined, the same talk inside a longer
recording, even through another codec - takes the lines of that part from it, and only the rest goes to
whisper (`reuse_parts`, on; `--no-reuse-parts`). For this every transcribed recording's sound is printed the
way Shazam finds songs: the strongest points of its spectrogram (peaks standing out from their moment and
their neighbours), taken in threes - a peak and the next two near it - and hashed by their frequencies and the
time between them. A copy through MP3, AAC or Opus, cut anywhere, has the same peaks, so the same hashes at the
same distances in time: on speech about a third of a recording's hashes come back in a copy of it (one in ten
through 16 kbps Opus), with about one stray match in a thousand. A recording being transcribed looks its hashes
up; hits that agree on one offset in one recording, close together, are a stretch of the same sound, and the
lines there (from the pause before the first) are moved to its times. Only one hash in 16 is kept (both sides
keep the same ones): about six a second of audio, 12 bytes each - 260 KB an hour.

The index is built for very large archives (`pytts.prints/` next to the catalogue). New entries go to a log;
every million become an immutable run - hashes sorted, beside them which recording and when, and a Bloom filter
(10 bits a hash, one memory line a lookup) - and runs of a size are merged four at a time in the background, a
slice of the hash space at a time so memory stays small however big they get. A new recording checks its
hashes against each run's filter first: new sound, which is most of it, is turned away there, and only what
passes is searched (binary searches on memory-mapped arrays). A million hours is a few hundred GB of index and
a few dozen runs. Deleting the folder only means parts aren't found until recordings are printed again;
recordings transcribed before are printed in the background lane of the next run that sees them. A recording's
page says where its transcript, or which part of it, came from.

To other nodes, copies of one file (the same bytes) are one recording - the first one catalogued here - and
the default store keeps one copy of the file; prints stay on each node.

## The catalogue (`~/.config/pytts/pytts.db`)

SQLite (WAL, async): every file's metadata (ffprobe, creation date, tags, .whisper archive info,
content key), quality measurements, result, timings, timed segments with speaker and language,
translations (full-text indexed), speakers with voiceprints, run history and vitals.

```sh
fusion search "kal baat"                 # full text (transcripts + translations); --lang ur|en, --speaker, --path
fusion show call.m4a --translation       # media facts, quality, transcript with speakers
fusion speakers [FILE] [--unnamed]       # speakers found, with ids
fusion voice clip.m4a [--from 1:10 --to 1:40]   # where else does this voice speak? (files + moments)
fusion voice --like call.m4a:S2          # ... like an indexed speaker
fusion name Adeel call.m4a:S1            # name a speaker; then:
fusion name Adeel --auto                 #   name every matching unnamed speaker
fusion voice --name Adeel                # everything Adeel says, everywhere
fusion extract call.m4a [--speaker S1]   # each speaker's turns as its own audio file
fusion listen Adeel [-n 2] [--each]      # hear a voice: sample 1, 2, ... (or every one in turn)
fusion name Adeel --rename "Adeel Ahmad" # rename; renaming onto an existing name merges
fusion name Adeel --remove               # forget a name (speakers stay, unnamed)
fusion name --unassign 12 call.m4a:S2    # unname speakers
fusion stats
```

`fusion voices` opens a terminal UI over the same data: named voices on the left ((unnamed) and (all)
too), their speakers on the right with a similarity column and name suggestions, and the highlighted
speaker's lines below. Keys: `p` play (again, or `]`: next sample; `[`: previous) · `s` stop · `n` name (the highlighted speaker, or those marked
with `space`) · `e` rename / merge · `x` unname a speaker, or forget a voice · `f` speakers that sound
like this one · `a` name every unnamed speaker that matches the voice · `/` filter by file · `q` quit.
Playback uses `afplay` on macOS (`PYTTS_PLAYER` to change it).

Voiceprints: CAM++ (WeSpeaker, ONNX; EER 1.2 % on LibriSpeech at 3 s windows), computed on the same
prepared audio as the transcript; speakers are clustered per file into turns (`--diarize pyannote`
uses pyannote's turns instead, with `HF_TOKEN`). Queries go through the same audio chain.

The same person across files becomes one voice automatically: each new speaker joins the voice it
matches (similarity ≥ `group_sim`, default 0.70, to the voice and to one of its speakers; on
LibriSpeech the same person scores ~0.95, different people under 0.35), or starts "Unknown N". Name a
voice once (`e` in `fusion voices`, or `fusion name "Unknown 3" --rename Adeel`) and later recordings of
that person join "Adeel" by themselves. Two speakers of one file never join the same voice; speakers
with under 8 s of speech stay unnamed; anything you name or unname yourself is never regrouped.
`fusion voices --regroup` redoes the Unknowns (for example after changing `group_sim`); `--no-group-voices`
turns it off.

## Web app

```sh
fusion serve                    # prints http://127.0.0.1:8765/?token=...: that link signs the browser in
fusion serve --watch --open     # also transcribe new recordings in watched folders; open the browser
fusion serve --host 0.0.0.0     # the app reachable from other machines (same token; the API stays local)
```

Two services, started and kept running together by `fusion serve` (restarted if one stops):

- **`fusion api`** (127.0.0.1:8767, `api_port`): the JSON API, event streams, media, jobs. Everything
  checks the access token here: a Bearer header, or the cookie `POST /api/login` sets.
- **`fusion ui`** (8765, `web_port`): the web app, built with React Spectrum 2 and its AI components,
  served from `web/dist`; it forwards `/api` and `/media` to the API (streams, ranges and
  cookies pass through). `fusion serve --api-only` / `--ui-only` run one of them; `fusion ui --api URL`
  points the app at an API elsewhere. The app's source is `web/` (Vite + TypeScript): `fusion ui --build`
  rebuilds it (Node.js 20+); copies from a release or pip come with it built. Pages of notes load AFFiNE's
  editor the first time one opens.
- **A file socket** (`api_socket`): `auto` has the API also listen on `api.sock` beside the catalogue (on Windows,
  a named pipe), which only your user can open; `fusion serve`'s web app then talks to the API through it (`Fusion
  ui --api unix:/path/api.sock` does too). Or give a path; empty is off.

**How it looks (Fusion Attention)**: the places down the left (Home, People, Mail, Docs, Calendar, To-dos,
Photos & videos, Collections, Capture, Automate & agents, Teach, Settings; yours to change, and tabs at the bottom on a phone), a row on top with the search box and what Fusion is doing, and the place's
sections beside the page (see [getting-around.md](getting-around.md)). The page scrolls; the rest stays, and the player
sits at the foot. On **Collections**, yours are beside the page: starred first, bold with a count when
recordings came in since you last opened one; + makes one, and Alt+↑/↓ moves between them. Graph maps in a page zoom
with Ctrl/⌘ + wheel or a pinch, so the wheel scrolls the page over them. Each page is one column, its parts 40 px apart, and
asks for your attention in three degrees: the one main thing on it is a lifted white card (the search box, the
transcript, the folders, the archive's numbers), what supports it an outlined card, the rest sits on the page.
**Appearance** (the account menu): light, dark or as the system; an accent colour - nine to pick or your own -
that every button, switch, checkbox, link, selection and focus ring takes (darkened when white text on it
wouldn't read 4.5:1, which it says); text size (small to largest, 150%: everything scales; see [Accessibility](../ACCESSIBILITY.md)); comfortable or compact
spacing; and the **attention map**, which outlines each part by the attention it asks (solid, dashed, dotted)
with a key. It's kept in this browser.

The services stop when `fusion serve` does, even when it's killed outright, so none is left holding its port.
If a port is taken anyway: a Fusion web app left from an earlier run is stopped and replaced; this same
version already running is simply opened (`--open`); an older pytts still running, or another program, is
named with its pid and what to do (stop it, or `--port` / `--api-port`).

What's in it:

- **Search** every transcript and translation line, and everything else about a recording: its title,
  description, notes, your fields, notes on lines, AI notes, chapters, its archival description,
  earlier versions and replaced wordings. The search box takes expressions (see *Searching* below).
  Facets beside the results (status - completed, in progress (queued or being transcribed now), failed,
  no speech... - views (not viewed yet, once, 2-5, 6-20, more), language, speakers - all you tick - year,
  month, length, folder, format, edited, AI notes, collections, files out of date), dates, sorting by any
  column. Each match
  plays from its own moment; a small waveform marks where the matches are. Select recordings for batch
  actions - export, add to a collection, set details (language, date, description, notes or any field),
  re-process, graph, forget - and the selection holds across the pages (the bar says how many, and how many on
  other pages); with a whole page picked, **Select all N** takes every match, and unticking some then leaves
  those out (the action says how many it's for: "Export 1,239 recordings"). Words shows the cloud of
  the results' words. Save a search as a collection.
- **A recording**, in three columns: **chapters** (yours, the AI's, or worked out from the transcript:
  cut at the longest pauses near even times, titled by the words that set each part apart); the
  **player** (back / forward 10 s, speed, skip silence, the chapter you're in) over **who speaks when**
  (a row for each of the five who talk most, then the others, the chapters numbered on top) and the
  **transcript to read**: each speaker's paragraphs, the line being heard highlighted (follow playback),
  how sure the speaker's name is ("Unsure · 0.42 · may be Foo", from how close the voice is to each
  named voice: name them from there), sounds and moods as chips, names, places, amounts and dates
  underlined, notes on lines, Find (`/`, with next / previous); and beside it **Summary** (TL;DR and key
  points that play from their moment; Regenerate), **Speakers** (share of the talking, likeness, "It's
  …" for the closest other voices, name / not them), **Entities**, **Similar** recordings (the same
  people, the same distinctive words), **Chat**, **Notes**, and under ⋯ History, Files, Metadata (the
  archival description, below), IIIF, Details, all AI notes, mood, words, activity. **Page** is a
  reading page to print or save as PDF; **Share / Embed** gives links (at the current moment), an
  iframe player and the IIIF manifests. Edit switches the transcript to line-by-line editing: edit a line in place, change its
  speaker, delete lines, add a note; select lines (or none, for all) and **Fix with AI**: misheard words
  corrected in each line's language (or Roman Urdu, Urdu script or English), every change shown word by
  word for you to keep or not. **Details**: title, recorded date, language, description, notes, and
  your fields - add fields of any type (text, number, date, yes/no, one of a list, tags, link, person,
  JSON). **Mood and mentions**: tone through the conversation and by speaker, emotions and sounds
  (SenseVoice, on demand), people, family, places, money, dates and times, occasions, contacts.
  **Speakers** (name them here), **AI notes** (workflows, with their history), **Chats** (chats about it,
  kept), **History** (every change - by hand, AI, reverts - with revert; versions to compare and
  restore), **Words**, **Activity**. Export as text, dialogue, subtitles, Markdown, PDF, JSON, a IIIF
  manifest, AI notes, WAV or the original.
- **Collections**: picked by hand, by rules, or both. Rules are built condition by condition or written
  (`transcript has budget or invoice`, `transcript ~ /deposit|invoice/`, `voice = John and duration > 10m`,
  `field.venue contains London`, `notes contains visa`, `anything has marina`,
  `line(speaker = John and transcript has payment)`), previewed live; new recordings that match join by
  themselves. Each has its recordings grid (take out / leave out), summaries by AI with their history,
  questions answered from what's in it only, words, and a IIIF Collection.
- **People**: every voice Fusion tells apart, named or "Unknown N"; a profile with the feed of where
  they speak (lines with timecodes, each playable), their words and the words that stand out for
  them, sentiment by month with their warmest and hardest lines, who they talk with, and an AI profile.
  Naming a voice with a name someone already has merges the two, and a merge can be undone: right
  away (Undo), or later from **Voices and recordings** on their page (Take out), where you can also
  move recordings to someone else or say a voice isn't them.
- **Chats**: a question across the archive; the steps the AI takes show as it works, the answer cites
  recordings and moments, deep search and reports; every conversation is kept with its steps.
- **Dashboard**: the archive and how it's used (viewed, played, exported, added, transcribed, edited
  over 7 / 30 / 90 / 365 days), most viewed, what people search for, who speaks most, runs; every
  chart has a table view. **Watched folders** (per folder: everything, or only recordings where a known
  voice speaks) and **Settings** (AI, transcription, watching, IIIF, your fields).

Recordings play from the catalogue by id (never by a path from the browser); formats a browser can't
play, and .whisper archives, are converted once to AAC in the cache. Access needs the token (kept in
`~/.config/pytts/web.token`, readable by you only; `--new-token` signs every browser out). On localhost
both services only answer requests addressed to localhost, and every change must carry a header other
sites can't send. Opened to other machines it is plain HTTP: do that on a network you trust, or put it
behind your own HTTPS proxy.

### Searching

Words match their beginnings (`budg` finds budget) and, when there are several, all of them must be
somewhere in the recording - its lines, translation, title, notes, fields, AI notes, chapters,
description. The best matches come first and their lines are shown with the words marked.

| You write | It finds |
|---|---|
| `budget london` | both words, anywhere in a recording |
| `"twelve lakh"` | the phrase |
| `budget OR invoice` (or `\|`) | either |
| `budget -draft` (or `NOT`, `!`) | without the word |
| `budget (kitchen OR bathroom)` | groups |
| `speaker:John said:budget translation:deadline` | who is in it; what was said in its lines |
| `title:launch notes:card folder:2024 file:dinner` | your title, notes, the folder, the file name |
| `lang:english status:failed in:Launch` | language, status (`completed`, `"in progress"`, `failed`, `"no speech"`...), a collection (`in:"two words"`) |
| `views>5 views:0 viewed>2026-01` | how often its page was opened, and when last |
| `year:2024 after:2024-03 before:2024-06` | when it was recorded |
| `duration>10m size<50MB words>500 speakers>=3` | numbers (`!=` too) |
| `is:edited has:notes is:video has:summary` | yes/no facts |
| `venue:London budget>1000` | your own fields (a field that doesn't exist: its value is searched as words, and it says so) |

AND, OR and NOT work in any case where they sit between words; anywhere else they are words. Nothing
in the box is an error: an unclosed bracket is closed for you, a stray one skipped. The same language
works in `fusion search` (with operators or `--files` it lists recordings with their lines; plain words
list matching lines as before), for "all results" in batch actions, and when a search is saved as a
collection (its rule is the expression).

#### Words spelled otherwise (Sonic)

Roman Urdu is written many ways (thik, theek, theekh). With [Sonic](https://github.com/valeriansaliou/sonic)
installed, a search also finds the words spelled otherwise: Sonic indexes every line (and its translation) and
every recording's details, and answers a word with the ones it was written as - exact first, then words it
begins, then words a letter or two off (one typo from 4 letters, two from 7, three from 10). Those recordings
join the results, their lines marked, and the page says what else it found ("Also found spelled theek");
**Similar spellings** off (or `exact=1`) searches the catalogue's own index only. As you type, words in the
archive that begin the same come up as suggestions.

Sonic is embedded: the web app starts it (on 127.0.0.1 only, a fresh password each start, its index in
`pytts.sonic/` beside the catalogue), keeps it in step with the catalogue (what changed, within seconds of an
edit or a run), restarts it if it stops, and stops it with the app. Install it from System > Search engine
(Homebrew on a Mac; on Linux x86-64 the official build, checked against its SHA-256; elsewhere `cargo
install`) or `fusion setup sonic`. `search_engine`: `auto` (Sonic when it's installed, the default) | `sonic` |
`sqlite`; `sonic_bin`, `sonic_port`. System > Search engine shows its state, what it's indexing, its log, and
Look now / Index again / Restart / Stop.

### IIIF

Every recording is a IIIF Presentation 3 Manifest (`/api/files/ID/iiif`, or Export > IIIF manifest): a
Canvas with the recording's duration painted by the audio (or video); the transcript lines and the
translation as supplementing annotations on their time fragments (`#t=start,end`, language-tagged),
captions as WebVTT, your notes as commenting annotations, the speakers as Ranges, the metadata - date,
length, language, speakers, collections, title, description and every field you added - as label/value
pairs, and the downloads as renderings. A collection is a IIIF Collection of its manifests
(`/api/collections/ID/iiif`), and exports can carry both. Ids start at `iiif_base` (default: the address
the app is opened at); the media stays behind the token.

The chapters become a "Chapters" range of ranges. **Metadata** on a recording is its archival
description, what viewers show: title and summary in more languages (`label`, `summary`), the date for
timelines (`navDate`), languages, creators and contributors (`dc:creator`, `dc:contributor`, linked to
voices; "Add who speaks"), subjects (suggested from what the lines mention), rights (Creative Commons or
RightsStatements.org), the required attribution (`requiredStatement`), the provider with homepage and
logo, a homepage, identifiers (`dc:identifier`), related links (`seeAlso`), label/value pairs in your
order, and more Dublin Core terms (`dcterms:spatial`, `temporal`, `source`, `alternative`...). All of
it is searchable.

**Access**: private (the default: only signed in), restricted (listed with a lock, nothing opened), or
public - then `/iiif/ID/manifest` answers without sign-in, with CORS for any viewer, its audio at
`/public/media/ID`, and only the parts you open: the media, the words (transcript, captions, notes),
the chapters. Published manifests leave out links into the app and its exports. The app and every
other recording still need the token; Fusion answers only on this computer unless you start it for your
network or put it behind a web server, and `iiif_base` should be the address others use.

### Highlights and comments

Select any words in the transcript - part of a line or across lines - and a small bar offers five colours and
**Comment**. A highlight keeps its words: an edit that moves them moves it, one that removes them leaves it with
the words it had (marked "its words changed"). Click one to read its comments, add one, change its colour or
take it away; the **Notes** tab lists them all. Comments are found by search like notes. In the IIIF manifest
they're a "Highlights" annotation page: each is `motivation: highlighting` (and `commenting` when it has
comments, each comment a `TextualBody` with `purpose: commenting`), aimed at the canvas over its time (a media
fragment) and at the exact words of each line (`TextQuoteSelector` + `TextPositionSelector` on the line's
text body), coloured by a CSS class from its `stylesheet`. They go to other nodes with the recording.

## The knowledge graph

**Graph** (and a Graph tab on every recording, collection and person) shows who talks with whom and what they
talk about. People are the voices - named, or not named yet (a dashed ring: an "Unknown" voice, or a speaker no
voice was found for) - connected when they speak in the same recording; what they mention links to them:
people (one of the voices when it's their name), places, organisations, occasions, dates (pinned down against
the recording's own date: "Friday", "pandrah tareekh", "agle mahine"), products and ideas. Each recording's
date, place (a field named venue / place / location..., `dcterms:spatial`), subjects and tags, and the people of
its description are in it too. Every link keeps where it was said: open a node to see each line, who said it,
and play it.

It's built as transcripts are done (`graph_auto`), with words and rules - Fusion's own mentions (names with
sahab / ji / Mr, family words, places, occasions, dates), capitalised names, your named voices, names the graph
already knows - and **DBpedia** (`graph_dbpedia`): `names` sends only a name, to DBpedia Lookup,
to say what it is and link it (a single first name of a person is someone you know, and isn't sent); `text`
sends lines to DBpedia Spotlight to find more names (best pointed at your own Spotlight, `dbpedia_spotlight_url`);
`off` sends nothing (a new home starts with `off`; a home from before 0.1.0 keeps what it had, `names` unless
changed). Every answer is kept in `pytts.dbpedia.db` beside the catalogue, so a name is asked about
once; `fusion graph dbpedia-import labels.ttl.bz2 [instance-types.ttl.bz2]` loads DBpedia's own label dump so
lookups answer with nothing sent. **DBpedia through one of your nodes** (Settings › Knowledge graph, under the DBpedia
settings): pick a node and every lookup, Spotlight and SPARQL question goes over the node link to it instead of to
DBpedia's servers. **Start Spotlight on** *node* runs DBpedia Spotlight in a sandbox VM there (an x86-64 node with
about 16 GB of memory; the first start downloads the English model, about 2 GB, and later starts have no network);
the node answers names from its own label copy first, then a DBpedia Lookup on its network if you set one, then
Spotlight, and refuses to use a public address. **Look it up** tries a name the way the graph would. A node with no
SPARQL of its own answers without abstracts and pictures. A transcript, its speakers or its details changing builds that recording again;
naming a voice builds the recordings that say the name.

**Refine with AI** (on a recording's Graph tab, a collection's, or any selection of recordings: **Graph** in the
grid's actions) sends the transcripts, a piece at a time, to the AI model for what words and rules can't tell:
what kind of thing each name is, a line about it, and typed connections - "works at", "is the parent of",
"will travel to" - each with the words that say so. Only what's grounded stays: a quote that isn't in the lines
drops its name or connection. Refining again replaces what AI found in that recording before.

### The map

The map is drawn with WebGL (three.js), so it stays smooth with very large graphs - tens of thousands of nodes
and hundreds of thousands of links (one draw for every node, one for every link; the layout runs in a worker,
off the page; while a huge map moves on a slow graphics card it draws an even sample of the links, all of them
when it stops). It looks as Fusion's Graph place does: each type an outlined shape in its own colour round a pale
tint of it (people circles, organisations squares, places triangles, recordings hexagons, occasions diamonds,
dates pages, other things a plus), and each kind of link its own line - **said to be linked** (a link the
recordings state) solid, **mentioned in** thin, **mentioned together** dotted, **part of** (from a recording's
details) two lines, **maybe the same** (a possible duplicate) dashed orange. Names take the first free side of
their shape, over the shapes.

- **The top row**: **Map**, **List** (cards, most linked first) or **Table**; **Force**, **Groups** or
  **Tree**; **Walk through**; the select tools (**click**, **add to the selection**, **box**, **lasso**); and
  **Export** (PNG, SVG, the data as JSON, GraphML, CSV or Mermaid). **Of** (by the title) picks everything, a
  collection or a person.
- **What's on it**: **Show items seen in** N recordings or more (named people always show); **Rules**: show
  recordings as items, hide your own names (Settings > Knowledge graph > Your names), type words used as
  names, names of one or two letters, day and month names, and the **frequent items** you tick there (those in
  more than `graph_frequent_share` of the recordings; "Hide N ticked items"), and how many to draw (up to
  2,000 / 10,000 / 50,000 / 200,000 or everything, the most connected first); **Recordings: All** lights up
  what one recording added; **Find on the map** dims everything else; **Labels**, **3D** (turn it with the
  mouse), **Saved groups** (colour by the stored groups, at any level).
- **The legend** under it: the types (tick to show or hide, with how many), the kinds of line, the size (number
  of links), and **Hidden**: what the rules left out, with **Show them**.
- **Groups**: grey halos round what hangs together (Louvain in the page), each with a numbered plate named after
  its top items that aren't people; the **Groups** panel beside the map lists them (its top items and people
  when picked); small ones join a neighbour or Loose ends.
- **Tree**: **Start from** any item (or the selected one), **Top-down**, **Left-right** or **Radial**,
  **Nearest first** (breadth first) or **Deepest first** (depth first), **Depth** − n +, **Links** any
  direction, outgoing or incoming, **Other links**, and how many it reached; a note says how many more the next
  depth would show (**Show depth n**).
- **Walk through**: **Explore** steps from item to item beside the map - the trail as chips, the next steps
  numbered, most related first, each with the line that links them (keys 1-7, ← to go back, More for the busy
  ones) - and **Auto tour** plays the walk (nearest or deepest first) step by step over the map, at the speed
  you set; Follow keeps the view on it.
- **Reading in progress** (shown in the filter row while recordings are being read into the graph, wait to be,
  or failed): what's being read (Cancel reading), what's waiting - new, or changed since (Read now) - what
  failed and why (Try again, Details), and what the last ones read added.
- **Selection** (beside the map): the items picked, **Rename**, **Reprocess** (read their recordings again, or
  refine them with AI), **Export** (a zip: the names and their links as JSON, the lines behind them as CSV, a
  Markdown summary and a manifest), **Path** between two, **Merge** (into the one said most; when it's off,
  why).
- Right click an item: Walk from here, Use as tree root, **Start from here** (only what it reaches), Path from
  the selected one, Open its page, Ask about it, Unpin. Drag an item to pin it. Hovering an item gives its type,
  links, recordings and dates; a link, its kind, which way it goes, when it held and how sure it is. Zoom, fit
  (double-click: full view, Esc leaves it), hold it still.

### One person or thing in full

**Open in full** (beside the map, or Cmd/Ctrl-K) gives each node a page: every place it's said, stepped through
in its place in the conversation (the words that name it marked; ← and →), a **profile** written by AI from
those lines, its connections and the claims about it - each statement cites its line, and a citation that points
at no line is taken out - the claims about it, and the node panel (names, type, DBpedia, notes, rename, merge,
connect, remove). **Ask about it** starts a question in Chats; the chat's AI has graph tools too (find a name, a
node in full, its neighbours, the path between two).

### Same thing?, groups, claims, snapshots

**Same thing?** lists names that may be one, in tiers - A (almost surely: the same letters, or plainly a short
form), B (a rule matched: the same uncommon first or last word, initials, alike beginnings or endings, one's
other name is the other's) and C (close names that share recordings or connections) - people apart from the
rest, with the rules that matched, how alike they are and what they share; **Same** merges (keeping the one you
pick), **Not the same** isn't asked again, **Take back the last** undoes either. **Groups** finds what hangs
together with Leiden, level by level (a big group is split again; **How…** sets the sizes, levels, resolution
and seed), with the fit (modularity), each level's sizes, each group's recordings and period, **Show on the
map**, and a description by AI. **Claims** are what the recordings say is (or isn't, or might be) so, read by
AI with the words that say it (a claim whose words aren't in the lines is dropped), its subject and object
matched to the graph, who said it and when; mark one stated, denied or uncertain (kept when it's read again).
**History** keeps **snapshots** of the whole graph to go back to (the graph as it is is kept first), the merges
(each undoable) and the names removed.

Editing: rename (the old name stays as another name), change the type, say a person is one of the voices,
merge two into one (**History** undoes any merge), connect two, hide, or remove - a removed name isn't picked
out again (History lists them). **Chats** answers from the recordings with their lines as sources, each citation a
line you can play: the best matching lines (BM25, fused with a collection's own index when it has one), the
people and things the question names and their connections, an overview from the groups, or an overview then
follow-up questions. `fusion graph status | build [--all] | refine IDS | link | groups | pairs | ask QUESTION |
show NAME | export`. What came over from KnowledgeEngine, feature by feature: `docs/graph-parity.md`.

**Find anything**: Cmd-K (Ctrl-K) anywhere finds pages, settings, people, topics, files and what's in them, claims,
pages of notes, your dictionary, what you copied and things to do, as you type
([getting-around.md](getting-around.md#one-box-for-everything-cmdk)). **SQL** (System, when `sql_console` is on): read-only queries over the catalogue - one
SELECT at a time, at most 1000 rows and five seconds; the file is opened read-only and anything but reading is
refused.

### Stop words

Settings > Search > **Stop words**: the little words left out of the words a search must find ("what did sara
say about the budget" looks for sara and budget), of word clouds and of the names the graph picks out. English
and Roman Urdu are built in; add your own, press a built-in one to count it after all, and choose where they
apply. In a word cloud, pick a word and **Leave it out of clouds**.


## Pages of notes

Every recording, collection, person and name in the graph has a **Page**: AFFiNE's editor (BlockSuite) on a tab
of its own, as a page or as an endless **Canvas** (shapes, notes, connectors, a pen, frames). Type `/` for
blocks (headings, lists, to-dos, quotes, code, tables, dividers), `@` to link to anything Fusion
knows or to show a file in the page, and `#` for files and collections. What you link to lists the page under
**Links**. More: [notes](notes.md) and [linking with @](links.md).
Drop files or pictures in to attach them (kept in the catalogue, up to 64 MB each). A page is kept as you type;
**Open full size** (or `/notes/m12`, `c3`, `v5`, `e7`) gives it the whole window, and Cmd-K finds pages by what
they say. A checkbox (`[]` and a space) is also in your [to-dos](todos.md) and on Home; ticking it in one ticks it in the other.

## Fields

Your own fields, on every kind of thing: **Settings › Fields** has a set for recordings, collections, people,
names in the graph (all of them, or one type: a place's country, say) and links (all of them, or one kind). A
field is text, long text, a number, a date, yes or no, a web link, **one of a list**, **several of a list**,
tags, **links to recordings, people, names or collections** (picked by name; one or several), a person or
JSON, with a default and a help line. A collection can give fields to the recordings in it (its **Fields** tab:
"Fields its recordings get"); a recording shows them with the collection's name, its default marked
*inherited* until it has a value of its own. Values are set on each thing's **Fields** tab (a recording's is
under More), and `GET/PUT /api/field-values?target=m12|c3|v5|e7|r9` reads and sets them.

**Links** in the graph have more: **from** and **to** (when it held: 2019, 2019-05 or 2019-05-14), **how sure**
(0-100%) and their own fields - open a connection in an item's panel. Under **Settings › Fields › Links**,
**Kinds of link** makes a kind **two-way** ("is married to": no direction) or gives it a **reverse** ("is the
parent of" and "is the child of"): a link said either way is kept once, read the right way from either side,
and the links already kept are brought in line.

## Checking and mending the catalogue

SQLite reports "database disk image is malformed" for two things. Usually a search index has fallen out of step
with what it indexes (the file is fine): Fusion notices the first time a request meets it, rebuilds that index
from the transcripts, details and notes in the background, loses nothing, and says so. Rarely the file itself is
damaged - by a crash or power cut mid-write, or because it's kept in a synced or network folder (iCloud,
Dropbox, Google Drive, Synology Drive, Qsync, SMB, NFS, JuiceFS or another FUSE mount), where SQLite's locking
doesn't hold; Fusion warns at start when it's in one.

```sh
fusion db check [--thorough]     # the file read through, each search index checked; the side databases too
fusion db repair                 # rebuild the search indexes (fusion may be running)
fusion db repair --salvage       # (fusion stopped) copy everything readable into a new catalogue; the damaged one
                                # is kept as pytts.db.damaged-<time>
```

**System › Catalogue** does the same from the web app (check, check thoroughly, rebuild the search indexes) and
shows what Fusion mended by itself. The DBpedia cache, the fingerprints' index and Sonic's state are checked too:
each is made again when deleted.

## AI

Summaries, minutes, action items, chapters, translation, your own prompts, and questions across the
whole archive, with any OpenAI-compatible chat-completions API (OpenAI, Azure OpenAI, OpenRouter,
Ollama, LM Studio, vLLM, ...) or Anthropic's.

```sh
fusion ai setup --provider openai --model gpt-4.1-mini --key   # the key is asked for, kept in the system's secret store (or secrets.yml, 0600)
fusion ai setup --provider ollama --base-url https://ollama.example.com --model qwen3.5:4b   # your own server, no key
fusion ai status;  fusion ai test
fusion ai summary call.m4a                     # or #id; streamed, kept in the catalogue (--out notes.md too)
fusion ai run minutes call.m4a                 # a workflow: summary minutes action_items chapters english qa
fusion ai run "List every amount of money mentioned, with who said it" call.m4a
fusion ai chat call.m4a                        # questions about one recording (-m "..." to ask without a prompt)
fusion ai ask "When did we last talk about the car payment?"           # the AI searches the archive
fusion ai ask "Everything about the house renovation" --deep --report renovation.md
fusion ai docs [FILE];  fusion ai doc ID        # notes and reports kept in the catalogue
```

Long recordings are split to fit the model (`ai_context_tokens`, default 32000): each part is
summarised, then the notes are merged (in rounds, when even the notes don't fit); one that fits
takes a single call. Chat on a long recording answers from the passages that match the question,
plus the summary if there is one.

On your own server (Ollama, LM Studio): a bare address gets `/v1`; fusion asks an Ollama server the
context it runs the model with (its `num_ctx`) and keeps every call inside it, since Ollama cuts a
longer prompt without an error (`fusion ai status` shows it). Thinking is off there by default:
a small model thinking on a modest machine takes minutes per reply (`ai_reasoning: low | medium |
high` turns it on; elsewhere `auto` leaves the provider's default). Replies stream, so a slow server
is fine: `ai_timeout` (180 s) only counts pauses, and the CLI and web UI show how far a reply has got.

**AI calls wait their turn.** Every chat and embeddings call goes through one gate per Fusion process:
`ai_concurrent` at once (2; 0 = no limit) and `ai_per_minute` started a minute (0 = no limit, for a provider's
rate limit). The rest queue - a chat someone's waiting on first, then work started from a page (summaries,
fixes, profiles), then work running on its own (indexing). A call that fails in a way trying again can mend -
the server busy or rate-limiting (429, 5xx), not reachable, the answer cut off, or no complete answer in
`ai_call_timeout` (900 s: it's given up) - waits and is tried again, longer each time (2 s, 4 s, 8 s ... up to
`ai_backoff_max`, 300 s, or as long as the server's `Retry-After` asks), `ai_retries` times (5), or until it
goes through with `ai_retry_forever: true`. One the server refuses outright (a bad key, an unknown model, a
request it won't take) fails at once. A job hears it all ("Waiting for the AI: 2 ahead", "trying again in 30 s,
try 3"); one cut off mid-answer writes its text again from the start; cancelling a job stops its waiting calls.
**System > AI calls** shows what's going, waiting and trying again (cancel one, cut a wait short with Try now,
Pause / Resume them) and its settings; a paused node holds them too, except a chat's.

**Chats** gives the model tools over the catalogue: full-text search and listing recordings (filtered by
voice, language, dates, folder, length), counting them by year / month / language / speaker / folder,
reading a transcript from any moment, and the named voices.
It calls them until it can answer, at most `ai_tool_calls` times (8; `--max-tools`), then must answer
from what it found; `--deep` searches with many phrasings and reads more (`ai_deep_tool_calls`, 30).
Answers cite `[#id @ hh:mm:ss]`, which open the recording at that moment in the web UI. `--report`
writes a structured report from everything it found. Models without tool calling still work (it
falls back to JSON replies). When a search finds nothing only because of a filter the model added (a
habit of small models), the result says so and shows what the words alone find.

**Workflows** are YAML files: the built-ins in `pytts/prompts/`, yours in `~/.config/pytts/prompts/`
(same name = yours wins). Steps run in one conversation:

```yaml
title: Decisions and follow-ups
description: What was decided, then what's still open.
output: all                 # every step's result (default: the last step's; or a step's id)
steps:
  - id: notes
    skip_single: true       # when it all fits in one part, the next step reads the transcript itself
    map: |                  # once per part of the recording ({chunk}, {part}, {parts})
      Part {part} of {parts} of "{title}" ({date}). Every decision, with who and when. {chunk}
  - id: decisions
    reduce: |               # once, over every part's result: {notes} is the map step's (by its id)
      Merge into one list of decisions with [hh:mm:ss] timestamps. {notes}
  - ask: Which of these still need someone to act? Who?   # a follow-up turn
```

`prompt:` sends the whole transcript at once (`{transcript}`; done part by part and merged when it's
too long). Also: `{title}`, `{date}`, `{duration}`, `{speakers}`, `{language}`, `{output_language}`,
`{previous}` (the step before's result) and any earlier step's result by its id. `system:` adds to
the system prompt. Answers are written in `ai_output_language` (English).

What's sent to the provider you configured: the transcript lines (with times and speaker names) of the
recordings involved, with their names and dates; for Chats, also what its searches return. Nothing goes
anywhere else, and with Ollama or LM Studio nothing leaves the machine.

### Search by meaning over files

Documents, emails and the text read from pictures and video frames are indexed by meaning as they come in (the
**Index text by meaning** node, with the built-in local model), and Chats' and MCP's `search_meaning` finds them beside
the recordings. See [docs/search-by-meaning.md](../search-by-meaning.md).

### Collection indexes (RAG)

A collection's **Index** tab builds a semantic index of its recordings (LanceDB in
`~/.config/pytts/lancedb`): passages of about `rag_chunk_seconds` (45 s) of conversation with their
times and speakers, embedded by the AI provider (`embed_provider: auto` uses its embeddings: OpenAI,
Ollama, LM Studio, OpenRouter...) or on this computer (fastembed, multilingual). Bring it up to date after
changes (only recordings whose lines changed are embedded again), search it by meaning, and switch Chats to
**Answer from the index**: the closest `rag_passages` (12) passages, one call, every claim cited.

```sh
fusion rag build Launch         # index the collection (number or name)
fusion rag search Launch "who approved the budget"
fusion rag ask Launch "what did they decide about the date?"
```

## Watching folders

```sh
fusion watch --add ~/Recordings/Inbox     # remember a folder (or watch_dirs: in config, or the web UI)
fusion watch --add gdrive:Recordings      # a folder on a storage remote (set up in Storage)
fusion watch                              # watch them: new recordings are transcribed as they arrive
fusion watch --once                       # one pass (for cron / Task Scheduler)
fusion watch ~/Dropbox/Calls              # just this folder, not saved
fusion watch --list;  fusion watch --remove ~/Recordings/Inbox
```

**Add a folder** (Watched folders) asks where it is: **this computer** (or a share mounted here), **a storage
remote** - pick the remote and browse to the folder (it says how many recordings are right in each one, and which
folders the rules leave out); a remote not set up yet is set up there and then, from the full list of rclone's
backends - or **another node**. Each folder card says what it takes, how many recordings it has, when it was
looked at (a remote one: listed, and when it will be again) and what its rules left out; the pencil changes it.

**What a folder takes.** Every watched folder, here or on a remote, goes by the same rules (**What every folder
leaves out**, at the foot of the page): the file types (`extensions`; until you change that list, older videos such as `wmv`, `flv`, `mpg` and `mts` come in too), the size limits (`min_size`, `max_size`),
hidden files or not (`include_hidden`), your own patterns (`ignore`, which runs go by too), the folders never
looked in (`watch_skip`), and ready-made lists, all on by default (`watch_ignore_presets`): **system** files
(`.DS_Store`, `Thumbs.db`, `._*`, `$RECYCLE.BIN/`...), **NAS** and snapshot folders (`@eaDir/`, `#recycle/`,
`.snapshot/`, `.zfs/`...), files **still arriving** (`*.part`, `*.crdownload`, `~$*`, `*.icloud`...) and **sync**
tools' folders (`.git/`, `.stfolder/`, `.dropbox.cache/`, `Backups.backupdb/`...). A folder can add its own: **take
only** (`Calls/**`, `*.m4a`), **also leave out**, its own smallest and largest, or its own rules alone (no global
ones). Patterns are `.pyttsignore`'s: without a slash a name anywhere, with one a path in the folder, a trailing
slash folders only, `!` takes back, `\#` for a name starting with `#`; letter case doesn't matter. **Try a path**
says whether a file would be taken and, if not, which rule leaves it out. As options (`fusion watch --add` keeps
none; the API takes them): `only`, `ignore`, `min_size`, `max_size`, `global_ignore: false`.

A folder takes recordings unless you name other kinds. When it also holds pictures, documents, emails or web pages, its
card says so ("Not taken in: 16 pictures, 4 documents"): press **Take them in too**, or pick the kinds under the pencil
(**Files it takes**). This count is for folders on this computer.

**Documents on Google Drive and other remotes.** A folder on a storage remote takes documents, web pages and email files
too when you pick those kinds. Each is copied to `added/<remote>/` in Fusion's folder, and read and searched like any
other file. Google's own Docs, Sheets and Slides come as Word, Excel and PowerPoint files. One that changes there is
copied again. One you delete there stays here, and one you delete here isn't copied again. Copying stops while less than
2 GB is free. Pictures and archives aren't taken from a remote yet.

**A folder on a storage remote** (Google Drive, S3 and compatibles, OneDrive, Dropbox, SFTP, SMB, WebDAV, B2...: any
remote set up in Storage) is listed every `remote_poll_minutes` (5; each folder can say otherwise), not every
minute: listing a big one costs requests. The folders the rules leave out aren't even listed (rclone skips them),
and the first listing waits for nothing else: later ones go on in the background while the other folders are
looked at. A new recording there is taken once two listings agree it's unchanged (`watch_settle`), and it isn't
fetched then: it's queued as `remote:path`, and fetched to the mirror only as its run starts, within the mirror's
size (`remote_cache_gb`: what doesn't fit waits for the next run) and with room on the disk; the run's log and the
Watch page show each download. Then it's transcribed like any other, catalogued by its remote path, its transcripts
copied back next to it (`upload_outputs`, on by default), and the copy in the mirror goes when the mirror needs the
room. A download that fails is tried again later (after 5, 10, 20, 40 minutes; after 5 tries it's left until
**Try now**).

**With nodes, a node with room takes it.** Every node that has the remote set up lists the folder (a node set up
from here gets this one's remotes; **Share with nodes** in Storage sets a remote added later up on every node, over
their encrypted link, with the remotes it's built on; a node without it says so on the folder). A node claims a new
recording only while it has room - no run going, its queue short of a run - so a busy node leaves it to one that's
free, and the claim keeps the others off it (another node's claim shows as "Claimed by"). `node_defer_minutes`
still gives a faster node the first go, unless that node says it's busy. "Watched by: one node" keeps a remote
folder to that node.

Folders are scanned every `watch_interval` seconds (60): polling works on SMB / NFS shares, where file
events don't arrive. A file is taken once it has been unchanged for `watch_settle` seconds (120), so a
recording still being copied or made is left alone. New files go to an ordinary fusion run in its own
process (`watch_args` adds flags to it, for example `--only-urdu -o txt,srt,dialog,json`), so everything above
applies: filters and `.pyttsignore`, saved progress, the catalogue. Files done before are left alone.
Stopping (Ctrl-C, or stopping the server) stops the run as one Ctrl-C would: long files keep their
saved pieces.

**Known voices only.** A folder can transcribe only recordings where someone you've named speaks
(`fusion watch --add DIR --only-known-voices`, the folder's setting on the Watch page, or
`watch_only_known_voices: true` for every folder; off by default). Each new recording is listened to
first: its voices are worked out and compared with the people you've named. If one of them speaks it's
transcribed as usual; if not, it's catalogued with its voices indexed (status "voices only") and nothing
else is done. Name one of its voices later (People, or `fusion voices`) and it's transcribed on the next
look. `only_known_voices: true` (or `--only-known-voices`) does the same for ordinary runs.

Who's known: by default everyone you've named, plus the voices of collections whose voice rule is
Transcribe; `known_voices: collections` (Settings) makes it only those collections' voices.

**Voice rules, per collection** (a collection's Voices tab). Its voices are the people you pick (named, or
an Unknown N), or everyone who speaks in its recordings (only the ones you've named, if you like). When one of
them speaks in a recording:

- **Transcribe it** - the whole recording, or just their parts. Their voices count as known, so this is what
  decides what's transcribed where only recordings with a known voice are (elsewhere everything is anyway).
  With just their parts, a recording where no one else known speaks has only their stretches transcribed.
- **Don't transcribe it** - the whole recording is catalogued with its voices only, or their parts are left
  out: silenced before whisper hears them, and any line still theirs dropped (no partial transcript is kept
  on disk for such a recording). This always applies, on every run, watched folder and node, and wins over
  transcribe rules.

Runs read the rules when they start; a recording waiting with its voices only is taken again once a rule (or a
name) means it would be transcribed. What's already transcribed stays as it is: reprocess a recording to apply
a rule there. People shows which rules cover whom. Rules travel to your nodes with the collection.

**While a run goes** the watcher keeps looking: new files queue for the next run. A run takes
`watch_batch_files` (20) files at a time; the rest wait in the **queue**, which you can reorder by dragging
(Watched folders, or System), move to the top, or skip. The Watch page says what's happening: when it last
looked, how many files are still changing (and when each will be taken), what's queued, what another node has
claimed, what the run is doing with each of its workers, and any error. Each run writes its own log
(`~/.config/pytts/logs/runs/watch-*.log`: the run's errors and what it did with each file).

**Failed recordings** are listed on Watched folders, System and their own page: **Why** shows the whole error
(the traceback, and what ffmpeg or whisper said) and the lines of the run's log about it; **Try again** (one,
or all) puts them first in the queue, or runs them straight away when nothing is watching.

**Invalid source files** are recordings whose own file is broken: it can't be decoded (damaged, cut short, a bad
container, no codec parameters) or it holds 0 bytes. They are kept apart from real failures, which are runs that
went wrong on a good file. The Dashboard shows them in grey with their own count, leaves them out of the
Transcribed share ("N invalid source files left out") and never counts them as failed; a run's line says "N invalid
source files". Watched folders › **Failed and invalid files** lists them (Show: Failed in processing, Invalid source
files, or Both; the Dashboard's grey part opens it on the invalid ones) with the same actions: **Check their sound**
looks at each file again and moves a failed recording whose file turns out to be broken to invalid, **Try again**
runs them again (a run of a repaired file puts it right), **Archive** packs them to a remote, and **Delete** removes
them from their folders after two confirmations. In Search they are Status: Invalid source file (`f.kind=invalid`),
left out of lists unless asked for, like failed ones. Recordings that failed before this came in are sorted the
same way the first time the catalogue opens: a failed one whose error says the file can't be decoded, or whose file
held 0 bytes, becomes invalid. One that failed because of this computer (no permission, a disk error) stays failed.

A folder inside another watched folder is looked at once, with its own settings. `watch_skip` folders
(`~/Library`, `~/.Trash`, `node_modules/` by default) and Fusion's own folders are never looked in. A file whose
name is too long for its outputs' names (a whole sentence as a name) gets shortened output names. The API
watches its folders as it starts (`watch_on_start`).

**With nodes**, each folder can be **watched on** one node only (its path is then the path on that node; it's
checked when you add it), and its recordings can be **sent to** another node to be transcribed there: each is
copied over the nodes' encrypted link in pieces (resumed if the link drops), checked by size and SHA-256, and
put in that node's inbox (`node_inbox`, default `~/pytts-inbox/<this node>/<folder>/`), which it watches by
itself with the folder's settings. Nothing is moved or deleted here: the transcript comes back with the next
sync and joins the recording here. New recordings are sent as they arrive; **Send what's there** sends the
ones already in the folder (those sent before and unchanged aren't sent again).

## Pausing a node, or every node

**Pause** at the bottom of the side panel pauses everything this node does in the background, another node's work,
or every node's at once: transcription, workflows, indexing for search, photos and video, reading names, learning
from corrections, teaching your own model, mail, syncing, scheduled backups, snapshots of the catalogue, sending
recordings and copies to the default store.

- **Pause now**: it all stops within seconds and its memory goes back to your computer. What was done is kept: a
  long recording carries on from the last piece it saved, a workflow's step runs again (or carries on, where it
  keeps its place), a send carries on from what the other node has of it, a copy is made again.
- **Pause after current work**: the pieces and steps in progress finish first; nothing new starts.
- **Resume** starts it all again where it was; a pause to finish can still be made a pause now.

While it's paused, Fusion lets go of every model it had loaded, graphics memory included. Search, your chats and
Chats still work: a model one of them needs is loaded for it, and let go again half a minute later. A backup, an
install or an update you start yourself goes ahead too.

**Workers**: **Limit to one at a time** (in the same menu, or the desktop app's menu bar icon) has Fusion work
on one file at a time - on the GPU, the CPU and translating - until **Back to as configured**: a run going
narrows as it goes (what's under way finishes) and widens again, and the runs after start that way (it's kept in
`workers.json` beside the catalogue).

While this node is paused a strip across the top of every page says so: what's still stopping or finishing, then
that the memory was freed and how much Fusion still uses, with **Resume**. A pause outlasts a restart: fusion starts paused (it's kept in `paused.json` beside the catalogue).
Syncing with other nodes goes on while paused, so a paused node can be resumed from another. On **Nodes** each
node has its own **Pause**; a node on an older Fusion can't be paused from here until it's updated.

**By itself.** When other programs need the computer, or it's hot or on battery, Fusion slows its background work down, then
waits, and goes on once things are calm: [When this computer is busy](busy-computer.md).

## System: workers and logs

**Workers on a node** (Nodes > Workers on this node; another node's under its **Workers**): how many recordings
the node transcribes at once, by day and hour. Each row - days, from, to, workers, CPU helpers - replaces the
settings while it lasts, the first that matches winning: *weekends all day: 10*, *weeknights 22:00-07:00: 6*,
*office hours: 1*. A run going narrows or widens to the row in force within seconds (it's sized at its start for
the most any row allows); **Limit workers to 1** (menu bar, Pause) still caps it. A node never runs more workers
than it has CPUs: `workers`, `cpu_workers` and the files in flight are capped there, whatever the settings or
the schedule say, and the page says when they ask for more. Kept in `workers.json` beside the catalogue (each
node its own).

**Background actions** (System): reading the graph, indexes, AI notes, copies to the default store. One that
fails for a reason that can pass (the network, a busy AI or catalogue, a timeout) waits and tries again by itself
after 1, 5 and 30 minutes (`retry_failed`, Settings: Try failed actions again); **Try now** ends the wait, **Try
again** runs a failed one once more. Questions, chats, installs and transcriptions aren't retried this way (a
watched folder's next look takes failed recordings again), nor anything that failed because something must be
set or fixed first. A recording whose graph read failed is read again after 10 minutes, an hour and 6 hours,
then when it changes.

**System** in the app shows each part of Fusion at work - the folder watcher, the transcription run (each of its
workers' file and stage), the node service, sending to nodes, copies to the default store, the API and the web
app - with what each is doing and its controls. Open one for its details, its settings (changed in place), its
log, and for runs the queue and charts.

- The watcher: **Pause** (no looks, no new runs), **Drain** (the run going finishes, then it pauses),
  **Resume**, **Look now**, **Restart**, **Stop**.
- A run: **Pause** stops it within seconds and frees its memory; it carries on from what it saved after
  **Resume**. **Drain** lets the
  files being transcribed finish and puts the rest back at the front of the queue, then pauses; **Restart** does
  the same and starts again at once, with any new settings (Whisper jobs at once...); **Stop now** ends it at
  once (long files keep the pieces saved so far).
- Charts: hours transcribed per day, how fast the last recordings went (× real time), the share of each stage
  of the pipeline (reading, preparing, finding speech, whisper, voiceprints...), and the run going now over
  time: files done, speed, processor and graphics use, memory.
- Restarting the API or the web app from here: under `fusion serve` the service is started again straight away;
  started on its own, it starts itself again the same way.

**Logs** are kept in `~/.config/pytts/logs` (`log_dir`): one per service (`api.log`, `ui.log`, `serve.log`,
`watch.log`, `run.log`, `cli.log`), rotated at 5 MB, plus one per watched run (`runs/`) and `crash.log` (every
thread's stack if Fusion crashes or hangs; on Mac and Linux `kill -USR1 <pid>` writes them without stopping
it). Errors keep their traceback, and an API error answers with what went wrong instead of a bare 500. Errors
in the web app (the browser) are written to `api.log` too. Read them in System (filter, search, follow), or:

```sh
fusion logs                     # where they are, and which there are
fusion logs api -n 200 --level warning
fusion logs all -f              # follow every log
fusion logs --zip pytts-logs.zip   # everything to send when asking for help (keys and tokens left out)
fusion serve --debug            # debug logging (any command): every request, command run and slow statement
```

`log_level` (Settings, or System > Log level, which changes it live): info, debug, warning, error.

## Running in the background; updating

```sh
fusion service install          # `fusion serve --watch` (both services) at login: launchd / systemd --user
fusion service status;  fusion service uninstall
fusion update --from pytts.zip  # or a folder, or an https:// link to a zip; in a git checkout: fusion update
fusion update --check
```

On Linux, `loginctl enable-linger $USER` keeps the service running while you're logged out. On
Windows, run `fusion serve --watch` from Task Scheduler. Folders under Desktop / Documents / Downloads or
on removable drives may need Full Disk Access for the Python it runs (macOS: System Settings > Privacy
& Security).

`update` replaces this copy's code (`pytts/`, `bin/`, `tests/`, `web/`, docs) and leaves the rest (whisper.cpp,
models, your settings and catalogue) alone. The new files are put next to the old ones first and
swapped in, so a failure part-way leaves the old copy as it was; the old copy is also kept as a zip in
`~/.config/pytts/backups` (`fusion update --from` that zip goes back). Packages the new version needs
are installed after. Installed as a package, it updates through pip / uv instead.

## The desktop app

`desktop/` is Fusion in its own window: a native app (macOS first; Windows and Linux build too) made with
[Kitchen](https://github.com/adeelahmad/tauri-desktop-template) (Rust, Tauri 3) whose window is Fusion's web app
on this computer. If Fusion is already running (the service above, or `fusion serve`) it opens on it; if not,
it starts `fusion serve` with your login shell's environment, shows a small window while it starts, and stops
it when you quit. It's signed in with Fusion's own token (sent by its loopback proxy, never off the computer),
so there's no sign-in page. Its window doesn't save downloads itself, so Fusion does: exports, downloads and the
graph's pictures go to your Downloads folder (`downloads_dir`), a note says where with **Show in Finder**; `pytts://` links open in it, a second launch brings it forward, and Preferences
(Cmd+,) has the Dock and menu bar icons and opening at login. When Fusion isn't installed, the small window
says how to install it.

**The menu bar icon**: a click shows the window; a right click (or Control-click) has **Pause Workers**,
**Resume Workers**, **Limit Workers to 1**, **Limit to Configured** (each offered as Fusion's state allows, the
icon's tooltip saying when it's paused or limited), **Add File…** (the system's file dialog; they go first in
the queue), **Pause Clipboard…** while the [clipboard history](clipboard.md#pause-it) is on, **Search…** and **Quit**. Minimizing or closing the window keeps Fusion in the menu bar (the Dock icon
goes until it's shown again; Preferences: "Minimizing or closing the window keeps Fusion in the menu bar").

**Quick Search** (Option+Space anywhere, or Search… in the menu bar): a small window like Spotlight that finds all
that Cmd-K does: your [snippets](dictionary.md), [what you copied](clipboard.md), lines of the archive, files, people,
pages and things to do. Return inserts a text into the app you were in, or opens what isn't a text in Fusion. **Change** in its
footer, or **Search Shortcut…** in the Fusion menu, picks other keys, also
[Cmd+Space in place of Spotlight](dictionary.md#choose-its-shortcut-or-replace-spotlight). **Set Up Keyboard…** in the menu bar adds
[Fusion's keyboard](dictionary.md#fusions-keyboard-for-the-mac).

Build it on a Mac (once: Xcode's command line tools, Rust, Node, the Tauri 3 CLI):

```sh
xcode-select --install 2>/dev/null; command -v cargo >/dev/null || curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y
. "$HOME/.cargo/env"; command -v npm >/dev/null || brew install node
cargo install tauri-cli --version '=3.0.0-alpha.6' --locked
cd desktop && make build && open target/release/bundle/macos/Fusion.app
```

`desktop/README.md` has the rest (where each part is, changing the port, the icon, features).

## Repairing recordings

**Files ffmpeg won't open** ("Invalid data found when processing input"): Fusion looks at the file's bytes and
says what it is. An MPEG stream behind a header or under the wrong name (Hikvision `IMKH` files, `.mp4`s
that are really program or transport streams, raw AAC) is read the right way. An MP4 that was cut off
before its index was written (a camera's battery or card gone mid-recording) is rebuilt with
[untrunc](https://github.com/anthwlock/untrunc) from a good recording of the same device in the same or a
neighbouring folder, when untrunc is installed (on PATH, or `PYTTS_UNTRUNC`); the original is left as it
is. A file of only zeros is an empty recording or a copy that went wrong: copy it from the device again.

`--enhance auto` measures each file (clipping, clicks, mains hum, SNR, bandwidth) and applies only
what it finds: `declip`, `declick`, `dehum` (ffmpeg), `gtcrn` (GTCRN denoiser, ONNX, ~15x realtime on one
core), `lavasr` (LavaSR bandwidth extension to 48 kHz for phone-band audio). Or list steps:
`--enhance declip,gtcrn`, `vocals` (Demucs: speech out of music/TV), `audiosep:a man speaking`
(AudioSep: keep what the text describes), `isolate` (Inworld Voice Isolator: keeps the voice, removes
noise, music and room sound, 48 kHz out). Every step keeps the audio sample-aligned, so transcript
times still match the original.

`isolate` is a 64M-parameter model meant for a GPU: CUDA, or the Apple GPU with torch >= 2.6 (on a
CPU it takes many times longer than the audio; `fusion doctor` says where it will run). `isolate:4`
uses 4 s windows instead of 8 s for less memory. `--denoiser isolate` (`denoiser: isolate`) makes
`--enhance auto` use it instead of GTCRN on noisy files.

```sh
fusion restore old_tape.mp3 [--steps auto|...] [--out DIR]   # repaired copy for listening
fusion restore call.m4a --steps isolate                      # just the voice
fusion setup isolate lavasr vocals audiosep                  # fetch the bigger extras ahead of time
```

### Garbled lines

A line reads garbled when most of its words are neither common Roman Urdu / English nor heard elsewhere in
your catalogue, its spelling is odd, it breaks into fragments, repeats itself, or is a phrase whisper
makes up. The recording page marks them (⚠ unclear) and offers to repair them; `repair_garbled: auto`
(or "from now on" in the dialog) repairs them after each watched run, `off` stops asking. A repair cuts
each line's clip, runs the steps in `repair_steps` - denoise, dehum, declip, declick, dereverb, isolate,
restore, upscale, level, slow - hears it again with the same model, and keeps the new words only when they
read clearly better (a History batch: undo or revert).

Each step uses the best tool here: [cathar](https://crates.io/crates/cathar) (pure Rust: `cargo install
cathar-cli`, or Install in the dialog), AudiomAIster (VoiceFixer-based, AGPL: `pip install
git+https://github.com/peterwilli/audio-maister.git`, or Install), Fusion' own LavaSR and voice isolation,
and ffmpeg's filters otherwise. Others plug in as command templates:

```yaml
repair_tools:
  - {name: quark, step: restore, command: "python /opt/unified-audio/QuarkAudio-UniSE/infer.py --input {in} --output {out}"}
  - {name: upscale, step: upscale, command: "/opt/upscalemp3/run.sh {in} {out}"}
```

(QuarkAudio's speech restoration from alibaba/unified-audio and upscalemp3_v2 have no fixed command line:
point a template at their inference script.) With another microphone's recording of the same moment,
`fusion repair REC --fix --backup lapel.wav` lets CleanTake mend the main track from it first.

```sh
fusion repair 12                 # the garbled lines of recording 12 (or a path), and why
fusion repair 12 --fix           # repair them; --lines 3,7  --steps denoise,isolate,level
fusion repair 12 --tools         # which tool does each step here
```

## Storage: remotes, a secure store, caches

**Settings › Storage** lists what each feature takes, and removes downloads or turns features off: [Free up
space](storage.md). **Drives and cloud stores**, at the end of that page, has everything below.

**Drives and cloud stores** (or `rclone` yourself) sets up rclone remotes - Google Drive, S3, B2, OneDrive,
Dropbox, SFTP, SMB, WebDAV and the rest - with a form built from each backend's own options; questions it
asks on the way (an OAuth sign-in in your browser, a choice) come up one at a time. Fusion uses the rclone
on your PATH (`rclone_path`) or fetches the official build into `~/.config/pytts/bin` (checked against the
release's checksums), and keeps its own config (`rclone_config`, default `~/.config/pytts/rclone.conf`).

- **Setting a remote up**: **Add a remote** lists rclone's backends (the most used first, then cloud drives,
  object storage, servers and NAS, and those built on another remote; search by name), then asks what that
  backend needs, with what's usually set apart from the advanced options (searchable). Options only some
  providers have follow the provider you pick (S3's AWS, Cloudflare R2, MinIO, Wasabi... each with its own
  endpoints and regions). It's tested as soon as it's set up (reached? how much room?), and **Watch a folder on
  it** goes straight to Watched folders. The pencil changes a remote: its secrets aren't shown, and stay as they
  are unless you type new ones. Without a browser on the machine fusion runs on, a sign-in asks for the token
  `rclone authorize "drive"` prints on one that has. **Share with nodes** sets it up on your other nodes too
  (a remote of the same name there is kept unless you say to replace it; a folder on this computer isn't shared).
- **Watch a remote folder**: Watched folders > Add a folder > A storage remote, or `gdrive:Recordings` anywhere a
  folder goes. New recordings (once unchanged) are fetched to a mirror as their run starts, transcribed there,
  catalogued by their remote path, and their outputs copied back next to them (`upload_outputs: false` in the
  folder's options keeps them local) - see Watching folders.
- **A secure store**: NAME (rclone crypt: names and contents encrypted) over NAME-chunks (chunker: files
  in 64M pieces) over any remote and folder. Its two passwords are generated, kept in
  `~/.config/pytts/storage-keys.json` (readable by you only) and offered for download: without them
  nothing in it can be read.
- **The default store**: a remote (or a folder in one, such as `vault:pytts`) every transcribed recording is
  copied to with its transcripts (`archive_store`; Drives and cloud stores > Default store), laid out by `archive_layout`
  (`{year}/{month}/{name}`); never moved, the original stays. Copies happen every few minutes and after each
  watched run (`fusion store status|copy`); the app and other nodes play a recording from there when its
  original can't be reached.
- **Where Fusion keeps everything**, moving it to another drive, and one limit on all of it: [Where Fusion keeps everything](home-folder.md).
- **Leftover copies** (Drives and cloud stores > Local storage): when you delete something Fusion had moved to the default store to
  make room, its copy stays there. **Find leftover copies** lists them and **Delete** removes them once you confirm.
  Copies this computer has no record of making are counted and left alone, since another computer may use them.
- **Explore**: the default store first, or any remote - folders and files; download a file, upload
  files into a folder (choose them, or drop them on the list), copy files and folders to another place in any
  remote (copied, not moved), make a folder.
- **Snapshots of the catalogue and its indexes**: everything Fusion knows - the catalogue (transcripts, voices,
  notes, fields, the changes other nodes pull), the index of what recordings sound like, the search engine's
  index (Sonic's own backup, with what it says it holds) and the collections' passages - kept in the store
  too, in `.pytts` inside the default store (`snapshot_store` for elsewhere). Files are cut in 1 MiB chunks
  kept once each under their SHA-256, compressed; SQLite changes a catalogue in place a page at a time, so a
  snapshot sends only the chunks that changed (the index's runs, which never change, once). The web app takes
  one every `snapshot_minutes` (60) when something changed and keeps the newest `snapshot_keep` (14). One that takes
  long rests longer, up to a day, and isn't taken while your backups send the catalogue to a remote anyway. The
  chunks no kept snapshot uses go. Drives and cloud stores > Catalogue snapshots shows the last one (Take one now);
  `fusion store snapshot` takes one, `fusion store snapshots [--all]` lists them, and on a new machine (or after a
  disk died) `fusion store restore [NAME] [--from MACHINE] [--force]` puts the newest (or the one named) in
  place - what was there is moved aside - and Sonic takes its index in when it next starts. The recordings
  themselves are in the default store already and play from there, through the caches, until they're here.
- **Locked snapshots**: once [backups](backups.md) are set up (Settings > Backups, or `fusion backup add`), every new
  snapshot is locked on this computer before it is sent, and the service that keeps it sees only scrambled pieces.
  `fusion store restore` on another computer asks for the passphrase, or for the recovery key with `--recovery-key`.
  Without that, a place that has no snapshots yet gets none unless the remote itself encrypts (a secure
  store). Snapshots sent before that stay readable where they are until you run `fusion store forget-readable`:
  it checks that the newest locked snapshot is whole and opens, then deletes the readable ones for good.
- **Your rclone config**: when rclone's own config (`~/.config/rclone/rclone.conf`) has remotes, Drives and cloud stores offers
  to use it, so remotes, their caches and their settings set up with rclone work here as they are.
- **Caches**: the mirror keeps recently used recordings within `remote_cache_gb` (20) and drops those
  unused for `remote_cache_days` (30), transcripts staying; playing one that isn't in it streams through
  `rclone serve http` with the VFS cache (`vfs_cache_gb` 10, `vfs_cache_hours` 72). Tidy or clear both
  there.

## Nodes: other machines, in step

A node is another machine running Fusion - a home server with a GPU, say - and each node is a full one: its
own catalogue, web app, watched folders and transcription. They keep in step whenever they can reach each
other (active-active, the way CouchDB replicates): transcripts, edits, speaker names and merges, notes,
your fields, titles, chapters and descriptions, AI notes, collections, watched folders. Set it up from
**Nodes > Add a node** with its SSH details (your `ssh`, so your keys, agent and `~/.ssh/config` work; a
password only for the set-up, never kept):

- Fusion copies itself there (with your Storage remotes and store keys, so `remote:path` folders work
  there too), sets the machine up (its own Python, CUDA builds on NVIDIA), applies the **device** you
  choose (auto, cuda, mps, cpu), your **environment overrides** (`CUDA_VISIBLE_DEVICES=0`...: kept in its
  `node.env`, read by its service) and **path mappings** (`/Volumes/NAS` here is `/mnt/nas` there), gives
  both nodes each other's keys and installs it as a service (`fusion serve --watch`; "transcribe there"
  off: it keeps a copy and transcribes nothing).
- Close the laptop: the node keeps watching the same folders (mapped, or remotes) and transcribing. Open
  it again: within `node_sync_seconds` (30) both catch up.
- A file both can see is transcribed once: the first node to start claims it, and the claim travels.
  `node_defer_minutes` leaves new files to a faster node seen in the last 15 minutes for that long.
- Every change is a revision of a document (a recording, a voice, a field, a collection, a watched folder);
  each node keeps a changes feed and pulls the others' from where it stopped. When both changed the same
  recording while apart, both settle on the same version and the other one is kept in its History.
- Nodes talk over TCP on `node_port` (8790) inside the Noise protocol (Noise_XX_25519_ChaChaPoly_BLAKE2s:
  both ends prove their keys, everything is encrypted); a node only talks to keys it was given. A node's
  ID (ABCDEFG-...) comes from its key, as in Syncthing. Open the port between them (on a VPN or LAN);
  recordings that exist only on another node show and search like any other, and play once their file is
  reachable here (a mapping or a remote) - or through `peer_remotes` (Settings > Nodes): an rclone remote
  rooted where that node keeps its files, for each node (`[{node: <its ID>, remote: <name>}]`). Noise needs `noiseprotocol` and `cryptography` in Fusion's Python:
  they're installed with the first node (or **Install now** on the Nodes page).

```sh
fusion node id                  # this node's ID and key
fusion node peers               # the nodes it syncs with, and how they are
fusion node sync                # sync with all of them now
fusion node trust --trust-pubkey KEY --trust-address host:8790 --trust-name pve   # by hand
```

**Update** (Nodes) brings a node set up from here to this node's Fusion: copied over SSH again and its service
restarted. Nodes should run the same version: a node shows the version it runs, and a sync error from a node
running another one says so.

## Settings

`fusion config --init` writes a commented `~/.config/pytts/config.yml`. Precedence: defaults < that
file < `--config FILE` < `~/.config/pytts/secrets.yml` (the AI key) < `PYTTS_<KEY>` env vars < flags. `fusion config` prints the effective
settings. Relative paths (`model: large-v3`, `whisper_bin`, `translator_dir`) resolve under the
folder holding `runs/` or `whisper.cpp/` (or `PYTTS_ROOT`); `model: hf:user/repo/file.bin` downloads.
`PYTTS_HOME` moves everything (config, catalogue, caches, environment).

**Secrets** (the AI key, Ask's keys, the MCP server's and Telegram bot's tokens, the Hugging Face and Label
Studio tokens, and Fusion's own dataset, backup, storage and node keys) are kept in the system's own secret
store: the Keychain on macOS, Credential Manager on Windows, the Secret Service (GNOME Keyring, KWallet) on
Linux. The server moves them there from their files the first time it starts with the usual home; where there's
no store (a headless Linux box) they stay in files only you can read. `fusion secrets` says where they are,
`fusion secrets os` moves them in, `fusion secrets file` moves them back (or Settings › Secrets, or
`FUSION_SECRET_STORE=file` when the server starts). A secrets file put back on disk (a restore, a hand edit) is
read from disk and moved in at the next start. (ADR-042)

**Where settings are kept:** on macOS the settings live in `~/Library/Preferences/local.fusion.plist` (`defaults
read local.fusion`), on Windows in `HKEY_CURRENT_USER\Software\Fusion\Settings`, one value a setting; on Linux in
config.yml. The server moves config.yml's values there the first time it starts with the usual home (the file is kept
as config.yml.moved); a config.yml put back wins and is moved in at the next start. `fusion prefs` says where they
are, `fusion prefs native|file` moves them (or Settings › Where settings are kept, or `FUSION_SETTINGS_STORE=file`).
(ADR-043)

**Settings** in the web app has every setting, in the sections the config file groups them in, each with
what it does, its key and its default, and what Fusion makes of it when that differs (`device: auto` uses
mps, `threads: 0` uses 4). Find one by name or what it does, show only the ones you've changed, and reset
any to its default; a setting set in the environment (`PYTTS_WORKERS`) is shown as such, since that wins.
Saves are checked before anything is written (a value Fusion wouldn't load is refused, saying why) and edit
`config.yml` in place: your comments and the other keys stay. Ports and hosts apply when Fusion restarts.

The catalogue is one SQLite file that several processes write (the web app, watched runs, the command
line); SQLite lets one write at a time. Writes are kept short, opening the catalogue never waits for one,
and what a page only does on the side (collections brought up to date, the search index, the activity log)
waits on a second connection, briefly: a busy catalogue never stalls the web app. A write held longer than
20 s is reported (`Fusion: a write held the catalogue ... for 75 s, from ...`; `PYTTS_LONG_WRITE` sets the
threshold), so whatever holds others up shows itself. A write waits up to a minute for another
(`PYTTS_BUSY_MS`); past that SQLite says "database is locked". Syncing with nodes takes that in its stride:
the node shows as busy (not offline) with why, what came over stays, and the rest comes with the next sync.

## Tests

```sh
python -m pytest tests            # unit, end-to-end (fake whisper.cpp), real voices, launcher, web + AI, watch, update
PYTTS_TEST_BOOTSTRAP=1 python -m pytest tests/test_launcher.py   # + the full first-run install
python tests/demo_catalog.py /tmp/demo && PYTTS_HOME=/tmp/demo/home fusion serve   # a demo catalogue to click around
cd web && npm ci && npm run typecheck && npm run build   # the web app (PYTTS_API=... npm run dev for live reload)
cd desktop && cargo test -p desktop-core fusion   # the desktop app's fusion part (make test: all of it)
```

Storage, snapshots and search run against stand-ins too: a fake rclone over the local disk (`tests/bin/rclone`)
and a fake Sonic speaking its protocol (`tests/bin/sonic`).

The AI tests run against a stand-in chat-completions server (`tests/fake_llm.py`): no key, no network.
