# Pictures: what Fusion reads off them by itself

Every new picture is looked at on this computer as soon as Fusion takes it in: a photo in a watched folder whose
kinds include *image*, an upload, a picture attached to an email. Nothing is sent anywhere. The built-in workflow
**Pictures: search, objects, captions and text** (`pictures`) does it. Faces are a workflow of their own
(*Faces in pictures*), which runs while *Recognise faces* is on in Settings.

## What runs on each picture

| Step | Node | What you get | Model (downloads once) |
|---|---|---|---|
| EXIF | `image.meta` | camera, lens, when it was taken, size, GPS fix, as facts | none |
| Place | `meta.place` | the place the GPS fix names, offline | none |
| Sidecar | `meta.sidecar` | XMP inside and beside the file (Lightroom, darktable, digiKam), Google Takeout's JSON: title, description, keywords, rating, people tagged | none |
| Frames | `image.decode` | a viewable frame for RAW, HEIC, TIFF and GIF, so every step below reads them like a JPEG | none |
| Colours, codes, hash | `image.colors`, `image.codes`, `image.phash` | dominant colours, QR codes and barcodes (their text is searchable), a perceptual hash for lookalikes | none |
| What it shows | `image.embed` | a CLIP vector, so words find the picture ("a beach at sunset"), and tags such as beach, receipt, screenshot | CLIP, 154 MB |
| Objects | `image.detect` | everyday objects (80 kinds) with their boxes; "laptop" finds the picture | YOLOX, 36 MB |
| Describe picture | `image.describe` | a short caption ("a man cooking in a kitchen"), searchable | BLIP, 271 MB |
| Sensitive content | `image.moderate` | how likely nudity, violence or weapons are, so a flow or a dataset can leave flagged pictures out | 88 MB |
| Read text (OCR) | `image.ocr` | the printed text on the picture, line by line, searchable; Latin letters, and Urdu and other scripts ([below](#text-in-other-scripts)) | PP-OCRv6, 31 MB; 8 to 22 MB a script |
| Index text by meaning | `text.embed` | the text read off the picture (and its caption, once written), kept for search by meaning, so Chats and `search_meaning` find a receipt or a sign whatever words you use | the Settings › Search and chats model (built-in: free) |

The models download the first time a picture needs them, checked against a pinned checksum. Set
`FUSION_MODEL_DOWNLOAD=0` to stop downloads; the steps that need a model then wait until it is there.

## Text in other scripts

*Read text (OCR)* reads Latin letters with PaddleOCR's PP-OCRv6, on printed pages, screens, signs and
photos; on a photo it keeps only the words it's sure of. Each line it finds is also read by the recogniser of every script its
**Scripts** setting asks for (PaddleOCR's PP-OCRv5 models, and for Gurmukhi Indic Tiny OCR, made from one of them; all run in Fusion, one download of
8 to 22 MB per script),
and the surest reading in that script's own letters replaces the Latin one:

| Scripts | Languages |
|---|---|
| `arabic` | Urdu, Shahmukhi Punjabi, Persian, Arabic, Pashto, Sindhi |
| `gurmukhi` | Punjabi |
| `devanagari` | Hindi, Marathi, Nepali |
| `cyrillic` | Russian, Ukrainian, Serbian, Kazakh |
| `greek`, `korean`, `thai`, `tamil`, `telugu` | those languages |
| `chinese` | Chinese and Japanese |

**auto** (the default) reads Arabic script and the script of the file's language, and looks for Gurmukhi: the eight
widest lines of each picture are tried, and the rest only when one of them has it; **latin** reads Latin letters
only; **all** reads every script (slower); or name scripts with commas (`arabic, devanagari`). Printed Urdu (Naskh)
reads well; calligraphic Urdu (Nastaliq) is read poorly.

Punjabi was measured on the 300 Punjabi pieces of printed pages (19th century to today) in Sarvam's open
[Indic OCR Bench](https://huggingface.co/datasets/sarvamai/indic-ocr-bench), each checked by people: half of them come
out with 3.3% of the letters wrong or fewer, and 86% of letters and 73% of words are right on average. Clear print
reads almost without a mistake; faint or tiny old print, dictionaries that mix two scripts, and tables read poorly.
Handwriting wasn't measured. Check a reading before you rely on it.

A file read before Fusion knew a script keeps what was read then, and running its workflow again skips the step. To read
one file again, open its run and press **Replay from this step** on *Read text (OCR)*. To read many, change the step's **Scripts** in the
workflow (`arabic, gurmukhi`, say) and run it on them: a step whose settings changed does its work again.

## Pictures you already have

New pictures are looked at as they come in; pictures that were in the library before are not. To go over them:

- **Files › Look at my pictures**, or the same button above picture results on the Search page, starts the
  `pictures` workflow over every picture, in the background. Pictures already looked at are skipped (each step
  remembers what it did), so pressing it again only does what's missing.
- Or **Workflows › Pictures: search, objects, captions and text › Run** to choose a collection, a search or some files.
- An agent can do the same with `POST /api/flows/pictures/runs` and `{"scope": {"by": "all"}, "backfill": true}`.
- Text already read off older pictures is indexed by meaning by itself a minute after Fusion starts (with the
  built-in, free embedding model), so nothing needs pressing for that.

## Finding pictures

- **Search page:** type what a picture shows. Pictures (and video moments) that show it come first, as thumbnails,
  above the recordings.
- **Show where:** switch it on above the picture results and each of the 12 closest pictures and video moments shows
  a box around what you typed ("a red umbrella", "the whiteboard"; several things with commas). It uses the model
  of the **Find in picture** node (OWLv2, 155 MB, downloads the first time; about a second a picture), so finding a
  thing in your pictures needs no workflow. Nothing is saved; the switch is remembered in this browser.
- **API:** `GET /api/pictures/search?q=a beach at sunset` (closest first, with `similarity` from 0 to 1; add
  `boxes=1` for `found: [{label, confidence, box}]` on the closest 12, `boxes_top=N` for more, boxes as fractions
  `[x, y, w, h]`) and `GET /api/pictures/similar?resource=x12` (pictures like this one).
- **MCP:** `search_pictures` with `query` (and `show_where: true` for the boxes); `search_results` finds labels,
  objects, text and captions (`node:image.detect label:dog`); `search_meaning` finds text read off pictures by
  meaning.
- **Words:** colours, codes, tags, objects, captions and OCR text are all in the words index, so the Files page's
  search finds them too.

- **On its page:** what was found in a picture or a video, where and when, is on its **Objects** tab, with the other files
  that have the same thing: see [Objects](../user/recording-faces-datasets.md#objects).

## Turning it off

- For one watched folder: in the folder's settings (Watch page), switch off *Run "Pictures: search, objects, captions
  and text"* (`flows: {"pictures": false}`).
- To change the steps (say, Florence-2 captions instead of BLIP, or no OCR): on the Workflows page, copy the
  built-in workflow and change the copy, then switch the built-in one off for your folders.

## Video

Every new video is looked at by itself too, on this computer: the built-in workflow **Videos: keyframes, scenes,
text, objects, captions and faces** (`video-frames`) runs as soon as Fusion takes a video in (a recording with a
picture from a watched folder, an upload, a screen recording).

| Step | Node | What you get | Model (downloads once) |
|---|---|---|---|
| Keyframes | `video.keyframes` | a frame every 10 s and at each change of scene, near-repeats dropped | none (ffmpeg) |
| Read text (OCR) | `image.ocr` | the text on each keyframe, searchable at its time, and by meaning (`text.embed`) | PP-OCRv6, 31 MB |
| What it shows | `image.embed` | CLIP on each keyframe, so picture search finds the moment | CLIP, 154 MB |
| Lookalike hash | `image.phash` | a perceptual hash per keyframe: near-copies and Find duplicates | none |
| Scenes | `video.scenes` | the video cut into scenes where a keyframe looks unlike the one before | none |
| Objects | `image.detect` | everyday objects on each keyframe, at its time | YOLOX, 36 MB |
| Describe each keyframe | `image.describe` | a caption per keyframe at its time (a repeat is kept once), searchable | BLIP, 271 MB |
| Faces | `image.faces` | the faces on each keyframe, found only: who they are is *Faces in videos*, which runs while *Recognise faces* is on | YuNet, built in |
| Restore faces | `image.restore_faces` | each face found, restored and kept on its own at 512 × 512 (the keyframe stays as it is) | GFPGAN, 340 MB |
| Upscale small frames | `image.upscale` | keyframes of small videos (under 720 pixels on the longer side) made twice as large; HD videos are left alone | Real-ESRGAN, 70 MB |

Nothing in it guesses age, gender, mood or anything else about a person; a person is only ever "person" or a face.

The same picture search finds a moment in a video: the Search page shows the keyframe with "Video at 1:23",
`GET /api/pictures/search` gives the hit `kind: "video"`, `t` (seconds) and `image` (the keyframe's picture), and the
MCP tool `search_pictures` gives the time.

**Videos you already have:** **Files › Look at my videos** (or the button above picture results on the Search page)
runs `video-frames` over every video in the background; steps already done are skipped. An agent:
`POST /api/flows/video-frames/runs` with `{"scope": {"by": "all"}, "backfill": true}`. Turn it off for one watched
folder with `flows: {"video-frames": false}`.

## Like this, near-copies and nearby

A picture's or a video's page has **Like this**:

- **Looks like it:** pictures and video moments that show something like it (CLIP).
- **Near-copies:** the same picture resized, recompressed or lightly edited, among pictures and video keyframes
  (perceptual hash, at most 10 of 64 bits apart).
- **Taken nearby:** pictures and videos taken within 3 hours or 500 m of it; for a video's keyframe, also the frames
  around it.
- **Sort:** closest first, oldest first or by name. The Search page's picture results sort the same way.

API: `GET /api/pictures/similar?resource=x12&key=t=000012.000&by=looks|copies&sort=closest|date|name`,
`GET /api/pictures/nearby?resource=x12&key=&hours=3&km=0.5&around=60`. MCP: `similar_pictures`, `nearby_pictures`.

## Find duplicates

**System › Duplicates › Find duplicates** (and the **Duplicates** page's *Files, pictures and videos*) look over the
whole library and group:

- **The same file:** the same bytes (sha256), or for large media the same size and ends, anywhere in the library.
- **Pictures that look alike:** pictures within 8 of 64 bits of each other.
- **The same video:** strict. Both lengths are known and agree (within 1 second, or 1% of a long video), at least
  90% of the longer one's keyframes line up with the other's in the same order (each within 3 of 64 bits), and those
  frames come at the same times. A re-encoded or resized copy is the same video; a cut, a trimmed or extended version,
  or one with the scenes in another order is not.
- **Similar videos, not the same:** pairs that share at least half of the shorter one's keyframes but aren't the same
  video, best first, each with a score (how many keyframes line up in order, times how close the lengths are) and what
  differs: "different lengths (1:00 and 0:45)", "7 of 10 keyframes line up (70%)", "some shared frames come in a
  different order", "the same frames come 12.0 s apart", "a length isn't known". **Not alike** is remembered like
  Not duplicates.

The page opens with the last look at once (it says when it looked and how long it took); **Find duplicates** looks
again as a job, saying what it is doing, so a big library never leaves the page waiting on one long request. A file's
sha256 is worked out once and kept by path, size and modified time, so later looks don't read unchanged files again.
Open the files to compare them. **Not duplicates** is remembered (Undo forgets it). Nothing is hidden, moved or
deleted from here. Recordings that sound the same or whose transcripts say the same are further down the Duplicates
page, as before. API: `GET /api/library/duplicates?kind=image&bits=8` (looks now and keeps it as the last look; `&cached=1` answers the
last look at once, `never: true` if there was none), `POST /api/library/duplicates/look {"kind": "video"}` (a job),
`POST /api/library/duplicates/distinct {"items": ["x1", "x2"], "undo": false}`. MCP: `find_duplicates`.
