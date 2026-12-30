# Small nodes for video, pictures, sound and text

Twenty-two small nodes, each doing one thing, so a workflow can be built from exactly the pieces it needs. They came
from going through the owner's old video-analysis and visual-search scripts and keeping every operation Fusion didn't
have yet (ADR-087). Everything runs on this computer. Only **Names in the text** calls a model (the one Settings › AI
uses, local by default); the rest use ffmpeg or plain arithmetic, with nothing to download.

Find them in the canvas palette under their group, or list them with `GET /api/flows/steps`. Every node is a step
kind, so an agent can put them in a workflow through the flows API or MCP just as it uses any other node.

## Video (`take-in/video`)

| Node | Kind | What it does |
|---|---|---|
| Frames | `video.frames` | One frame every so often (every 1 s by default, or so many a second), every one kept. |
| Shot cuts | `video.cuts` | Where the video cuts from one shot to the next, from every frame (ffmpeg's scene score): the shots, each with its start and end. |
| Drop repeats | `frames.dedupe` | Leaves out frames that look like one just before (the rule Keyframes uses). |
| Motion | `video.motion` | How much the picture moves over time, the moments it jumps (events) and the stretches where nothing moves. Frame differencing or brightness histograms, not optical flow. |
| Clip | `video.clip` | A stretch of the video as a file of its own (copied, or re-encoded to be exact). |
| Summary reel | `video.summary` | Each scene's first seconds back to back: skim an hour in a minute. |
| Frames to video | `frames.video` | Frames put back together as a timelapse. |
| Frames to PDF | `frames.pdf` | A PDF of the frames, one a page with its time under it (slides from a talk). |
| Track objects | `objects.track` | Objects found on the frames followed from one frame to the next, each with when it was seen. It never tells people apart. |

**Keyframes, split into parts.** `video.keyframes` still does three things at once (a frame every so often, a frame
at each change of scene, near repeats dropped), and the built-in workflows still use it. **Frames**, **Shot cuts** and
**Drop repeats** are those three parts as their own nodes. Saved workflows that use Keyframes don't change.

## Pictures (`take-in/image`)

| Node | Kind | What it does |
|---|---|---|
| Draw boxes | `image.boxes` | Draws what another node found (objects, faces, codes, text) on a copy of the picture, one colour per kind. |
| Resize | `image.resize` | A smaller copy, as JPEG at a quality you pick or as PNG. |
| Regions | `image.segments` | The picture cut into regions of similar colour (SLIC superpixels), each with its box, its share of the picture and its mean colour. |
| Corners | `image.corners` | Corners where edges meet (Harris): how busy a picture is, and points a later node can follow. |

## Sound (`take-in/audio`)

| Node | Kind | What it does |
|---|---|---|
| Sound features | `audio.features` | Loudness, zero crossings, the spectrum's centre, spread, roll-off and flatness, the 12 pitch classes, the tempo and the length, saved as the fact `audio_features`. It measures the sound only, never who is speaking or how they feel. |
| Speakers on lines | `transcript.speakers` | Gives each line from Whisper the speaker from Speakers who talks most while the line is said. |

## Text (`take-in/text`)

Each reads the text connected to it, or else the text found in the file (a document's pages, an email, OCR,
captions, a transcript).

| Node | Kind | What it does |
|---|---|---|
| Key phrases | `text.keywords` | The phrases that say what the text is about (RAKE, English), searchable. |
| Links and addresses | `text.links` | Web addresses, email addresses and their domains. |
| Tidy text | `text.clean` | Tidies text read from pictures: rejoins words broken over lines, puts a paragraph's lines back together and fixes common misreadings. |
| Tone of the text | `text.sentiment` | How positive or negative a document, email or web page reads, from its words alone (VADER's lexicon, built in). It doesn't run on recordings and never reads a face or a voice. |
| Names in the text | `text.entities` | The people, places, organisations, dates, events and products the text names, from Settings › AI's model. It names them and guesses nothing about a person. |

## Exports

| Node | Kind | What it does |
|---|---|---|
| Save as JSON or XML | `export.file` | Writes whatever comes in as a JSON or XML file in Fusion's home (`exports/<resource>/`). |
| Export boxes for training | `export.boxes` | Writes the boxes found on a picture or on a video's frames as a detector training set (COCO or YOLO), with copies of the pictures. |

## Try it

Two built-in workflows put them together. Both run only when you start them (**Workflows › … › Run**, or
`POST /api/flows/<id>/runs`):

- **Video analysis, step by step** (`video-analysis`): shot cuts and a summary reel, motion, keyframes with repeats
  dropped saved as a PDF, and objects on the keyframes tracked.
- **Text: key phrases, links, tone, names** (`text-analysis`): for a document, email or web page. It tidies the text,
  then finds key phrases, links and addresses, the tone and the names.

Clone either one to change it. To build your own:

- **Motion events in a screen recording.** Workflows › New › add **Motion** (fps 2) › Run on a recording. The run's
  output lists the events, and the file gets the fact `motion` with the mean, the peak, the number of events and the
  seconds it was still.
- **A summary reel.** Add **Shot cuts**, then **Summary reel** with its Scenes input wired to the cuts' Scenes output,
  and run it on a video. The reel is saved with the video.
- **Slides as a PDF.** Add **Keyframes** › **Drop repeats** › **Frames to PDF** and run it on a recorded talk.
- **Who said each line.** In *Transcription, step by step*, add **Speakers on lines** after Whisper and Speakers.
- **A detector training set.** Add **Keyframes** › **Objects** › **Export boxes for training** (YOLO) and run it on a
  video. The set is written to `exports/<id>/boxes/`.

## Not added, and why

- **Age from faces**, and other personal traits: Fusion never reads them. Gender and feelings are guesses you confirm ([How people look](catalogue.md)).
- **Gaze direction, body pose and Segment Anything masks:** added since, as `image.gaze`, `image.pose` and
  `image.masks` ([Body pose, gaze, cut-outs and sounds](bodies-and-sounds.md), ADR-088).
- **A general sound embedding:** added since, as `sound.embed` with CLAP, which also makes sounds searchable by
  words ([Body pose, gaze, cut-outs and sounds](bodies-and-sounds.md)). Voices still use voiceprints.
- **Video classification with a trained Keras model**: describe frames with `image.embed` or `image.caption`
  instead. A zero-shot classifier over keyframes is planned.
- **SQL search over results**: `search.content`, `search.images` and search by meaning already cover keyword and
  vector search. Raw SQL from a workflow would reach the whole catalogue, so it's left out.
- **Screen capture, clipboard and window masks**: screen and meeting capture (unit SC) already covers these.
- **Celery, Redis, OpenSearch, LanceDB, PostgreSQL**: the scripts' plumbing. Fusion is one binary with one catalogue.
