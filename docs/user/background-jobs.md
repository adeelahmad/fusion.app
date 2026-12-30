# Long actions run in the background

Anything that takes a while runs in the background, so you can keep working while it goes:

- **Re-process** (match voices again, rewrite files, waveforms, AI summaries, emotions and sounds, transcribe again)
- **Export** of recordings
- **Graph** of picked recordings (refine with AI, or build again)
- **Archive** of failed recordings, and **Try again** on failed ones
- **Copy** in Storage's file explorer

Press **Start** (or Export, Refine, Archive, Copy...) and the dialog closes at once. A note says it's running.

## Where to follow it

While something runs, a **Jobs** button shows at the top right, beside the bell, with how many are running. Its list
has each job with:

- what it's doing now (for example `watch: transcribing 150 files`);
- a progress bar (`12 of 150`) when the job knows how many, or a moving bar when it doesn't;
- **Stop**, which stops it at its next step (what's done stays done);
- **Try now** / **Try again** for a job that failed and can be run again.

Jobs that ended in the last 10 minutes stay in the list. **All background work** opens System, where the last hour's
jobs are kept.

When a job ends, a message says so with what it did ("Re-processed: 40 speakers matched to a voice; ..."). Some
messages carry a button: **Download** for an export, **Open the graph** after a graph run.

## Everything else that takes a while

Other actions that show progress in place (repair garbled lines, add or update a node, back up, index a collection,
AI notes...) work the same way once started: closing the dialog or leaving the page doesn't stop them. They carry on
in the background, show under **Jobs**, and a message says when they end. Stop is in the Jobs list.

Answers in Chats stream in their own panel and aren't listed as jobs.

## For agents and scripts

Every one of these is a job on the API: the action's request answers `{"job": "<id>"}`.

- `GET /api/jobs`: the newest 50, each with `status` (`running`, `done`, `failed`, `cancelled`), `progress`
  (`{"done", "total"}` or `null`) and `now` (what it's doing, in words).
- `GET /api/jobs/<id>`, `GET /api/jobs/<id>/events` (server-sent events as it goes).
- `POST /api/jobs/<id>/cancel` stops it; `POST /api/jobs/<id>/retry` runs a failed one again.
