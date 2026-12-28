# One recording, start to finish

**A recording dropped in a watched folder becomes a searchable transcript with its speakers, its faces and the people behind them, without you pressing anything.**

**What.** The path of one audio or video file, "Team meeting 2026-03-02.mp4", from the moment it lands in a watched folder to the moment you find John's words in search and see them on their person page.

**Where.** The watcher (`rust/watch`), the transcription batch (`rust/pipeline`), the catalogue (`rust/catalogue`, `rust/resources`), the flow engine (`rust/flow`, `rust/app/src/flows.rs`) and the built-in flows (`rust/steps/src/builtin.rs`).

**Why.** Transcription is the work Fusion was built on and is used every day, so it keeps its own fast batch. Everything after it (faces, sounds, keyframes) runs on the flow engine, which you can see, change and extend on the canvas.

**How.** The watcher hands the file to a transcription batch. The batch writes lines, speakers and voiceprints to the catalogue and groups voices into people. Background keepers then index it, build the graph, copy it and tell you. The flow engine's live runs notice the new recording and run the automatic flows on it, such as sounds, keyframes and faces.

```mermaid
sequenceDiagram
  participant F as Watched folder
  participant W as Watcher
  participant B as Transcription batch
  participant C as Catalogue
  participant K as Keepers
  participant E as Flow engine
  F->>W: new file, unchanged for watch_settle
  W->>B: fusion --json --files-from LIST
  B->>B: prepare, speech check
  B->>B: whisper.cpp and voiceprints
  B->>C: media, results, segments, speakers
  B->>C: group voices into people
  B-->>W: run done
  W->>K: copier, graph keeper, notifier
  K->>C: graph entities, search indexes
  C-->>E: media.added feed moves
  E->>E: sounds, video-frames, video-faces
  E->>C: derivatives, faces, commits
  Note over C: Search and person pages read here
```

*The batch does the transcription; keepers and the flow engine add everything else, all landing in the one catalogue.*

!!! video "Video coming: A recording from folder to people (90 s)"
    Shows: a file copied into a watched folder, it appearing on the Watch page, the transcript opening with speakers, a speaker named, and the person page listing the recording and their faces.

## Step by step

| # | Step | What happens | Code | Status |
|---|---|---|---|---|
| 1 | Found | The watcher polls each watched folder. A file is taken once it stays unchanged for `watch_settle` seconds (120 by default). `.fusionignore` and the folder's `kinds` decide what it takes | `rust/watch/src/lib.rs`, `rust/reads/src/sources.rs` | ✅ |
| 2 | Handed to a batch | The watcher writes a list and starts its own program as a child: `fusion --json --files-from LIST`, one run at a time, with a log in `logs/runs/` | `rust/watch/src/lib.rs` | ✅ |
| 3 | Decided | The batch skips files already done, backs up or redoes them per `existing`, and reuses a copy of a recording done before | `rust/pipeline/src/batch/mod.rs` | ✅ |
| 4 | Prepared | Decode, measure, restore, denoise, cut long pauses, lift quiet voices | `rust/pipeline/src/batch/stages.rs`, `rust/audio` | ✅ |
| 5 | Speech or music | One pass of the inaVAMOS music check and Silero VAD; a file that is music only is skipped | `rust/candle-models/src/inavamos/`, `rust/ml/src/silero.rs` | ✅ |
| 6 | Transcribed | whisper.cpp through whisper-rs (Metal on a Mac, CUDA on a GPU node), a language probe first; CAM++ voiceprints in parallel; long files save progress and resume | `rust/pipeline/src/whisper.rs`, `rust/ml/src/campplus.rs` | ✅ |
| 7 | Written | Lines into `segments`, speakers and turns into `speakers` and `turns`, the outcome into `results`; `txt`, `srt` and `dialog` files beside the recording (`json` when asked) | `rust/pipeline/src/outputs.rs`, `rust/catalogue` | ✅ |
| 8 | People | With `group_voices` on (the default), the same voice across files becomes one `voices` row: an existing person, or a new "Unknown N" until you name it | `rust/pipeline/src/batch/voices.rs` | ✅ |
| 9 | Kept up | The copier copies the recording and transcripts to the default store; the graph keeper reads people, places and things (with DBpedia links unless off); the notifier tells you, and Telegram when linked | `rust/stores/src/copies.rs`, `rust/reads/src/graph_build.rs`, `rust/reads/src/notify.rs` | ✅ |
| 10 | Flows | New `media` rows move the `media.added` feed. Live runs of `sounds` (sound search), and for videos `video-frames`, `video-scenes` and `video-faces`, take the recording | `rust/flow/src/sched.rs`, `rust/steps/src/builtin.rs` | ⚙️ the video flows are built, not yet verified in daily use |
| 11 | Faces | `video.keyframes`, then `image.faces`, then `faces.match` names each face after a person you named; the print goes into `face_prints` with that person's `voice_id`. Runs only while face recognition is on | `rust/steps/src/faces.rs` | ✅ off by default |
| 12 | Found again | Lines are in the full-text index, near spellings through an fst, text found in frames in `resource_fts`; the person page lists recordings, voices and faces | `rust/catalogue/src/schema.rs`, `rust/reads/src/near.rs`, `rust/resources` | ✅ |

A file Fusion can't open (zero bytes, a decode error) is stored as an **invalid source file**, apart from real failures (ADR-104). Files no run transcribes, such as other kinds or no speech model yet, are catalogued at once as resources (`resource.added`).

<details markdown="1">
<summary>Why transcription isn't split into engine steps (1 minute)</summary>

The built-in flow `transcription` shows the batch on the canvas as seven nodes: `source.watched_folders`, `pipeline.transcribe`, `out.archive_store`, `index.extra`, `index.spelling`, `graph.build`, `out.notify`. Its only trigger is `manual`. The engine never runs it by itself and writes nothing for what the watcher does (`rust/steps/src/pipeline.rs`).

The batch stays whole because its single-threaded runtime, GPU lanes, deferral and checkpoints are where its speed comes from. Run by hand over a scope, `pipeline.transcribe` hands each recording to the watcher's queue and waits.

If you want the parts on the canvas, the built-in flow `transcription-steps` is transcription from atomic nodes: `audio.decode`, `audio.measure`, `audio.print`, `audio.speech_check`, a `control.if` that stops at music, `audio.denoise`, `audio.silence`, `audio.cut`, `audio.level`, `audio.vad`, `asr.whisper`, `asr.sensevoice`, `voice.prints`, `asr.compare`. Clone it to change it.

</details>

<details markdown="1">
<summary>The automatic flows a recording meets (1 minute)</summary>

| Flow | Takes | Triggers | What it adds |
|---|---|---|---|
| `sounds` | audio and video | `media.added`, `resource.added`, `manual` | CLAP vectors and sound tags every 10 seconds, for sound search |
| `video-frames` | video | `media.added`, `resource.added`, `manual` | Keyframes, OCR, text by meaning, CLIP, a lookalike hash, scenes, objects, captions, faces found, small frames upscaled |
| `video-scenes` | video | `media.added`, `resource.added`, `manual` | Shots in the scene index, for scene search |
| `video-faces` | video | `media.added`, `resource.added`, `manual` | Faces on keyframes named after people you named (only while recognition is on) |

A watched folder's `flows` option can keep any of these off its files (ADR-060). The full list of built-in flows is in [the node catalogue](../nodes/catalogue.md).

</details>

## See also

- [Data and storage](data-and-storage.md): the tables each step writes.
- [The flow engine](flow-engine.md): how live runs pick up new recordings.
- [People](../concepts/people.md): voices, faces and names on one record.
- [Faces](../user/faces.md) and [the recording page](../user/recording-page.md).
