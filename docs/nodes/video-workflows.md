# Video workflows: by frames, by shots, scene search, training sets

Three ways to look at a video, each a built-in workflow you can run, copy and change on the canvas, plus a fourth
that turns a video into a training set for a video model (ADR-089). The pipeline is always the same shape:
**take in → cut into segments → pick keyframes → embed or describe → search.** Everything runs on this computer.
CLIP (154 MB) and Florence-2 (275 MB) download once, on first use; the rest is ffmpeg and arithmetic.

| Workflow | Runs | What it does |
|---|---|---|
| **Videos by frames** (`video-by-frames`) | by hand | A frame every 2 s, near repeats dropped, then each frame described (Florence-2), its objects found, its text read and indexed by meaning, its CLIP vector kept for picture search. The sound is transcribed beside it (whisper). |
| **Videos by shots** (`video-by-shots`) | by hand | The video cut at its shots, a frame a second, each shot's first, middle and last frames, then for each shot a vector (scene search), a caption, labels (shot size, light, colour, place) and a clip of its own. The sound is transcribed beside it. |
| **Videos: scenes for scene search** (`video-scenes`) | by itself, as videos come in | Shot cuts, a small frame a second, the middle of each shot, and each shot's vector in the scene index. Light: CLIP on one small frame per shot. **Index my videos** on the Scene search page runs it over the videos already in your library. |
| **Video training set** (`video-dataset`) | by hand | Shots cut and clipped exactly, each shot's frames scored for looks, watermark and motion, the poor ones dropped, the rest described in detail and exported as a training set. |

To pick which automatic workflows run for a watched folder, open it on the Watched folders page and switch them under
**Kinds of file and flows** (or set its `flows` through the API: `{"video-scenes": false}` keeps scene indexing off
for that folder). The by-hand workflows run from the Workflows page or
`POST /api/flows/<id>/runs`.

**Frames or shots?** Frames suit slides, screen recordings and talks: what's on screen matters, not how it moves.
Shots suit filmed video: each shot is one thing happening, so one caption and one vector per shot finds it. For a
video with very long shots (a lecture, a screen capture), swap **Shot cuts** for **Even stretches** (10 s each).

## Scene search

The **Scene search** page (`/scenes`, in the sidebar under Search) finds shots by:

- **Text:** type what you'd see ("a dog running on a beach") and press Enter.
- **Image:** drop, paste or choose a still. It's shrunk in the browser (448 px) and compared with every shot.
- **Like this:** on any result, finds shots that look like that frame.

Each card shows the shot's frame, how close it is (% match), the video, the shot number and its start–end time, and
its caption and labels when Videos by shots made them. **Play shot** plays the shot from the video itself; **Open
clip** plays the shot's own file when Clip each shot made one.

Agents get the same search: `GET /api/scenes/search?q=words` (or `?resource=x12&key=t=…` for shots like a picture
or frame), `POST /api/scenes/search {"image": "<data URL>"}` for a picture sent with the request, the MCP tool
`search_scenes`, and the flow node **Search scenes** (`search.scenes`).

A shot's vector is the mean of its frames' CLIP vectors: a true multimodal video embedding without a video model.
Cloud video-embedding services (Bedrock Nova Multimodal Embeddings, TwelveLabs Marengo) aren't built in; by the
project's rules they can only come as plugins, behind the AI spend guard (planned).

## The shot nodes (`take-in/video`)

Every shot node takes `scenes` (`[{start, end, keys, shot, …}]`) and gives them back with its own field added, so
they chain in any order and a later node sees what the earlier ones found.

| Node | Kind | What it does |
|---|---|---|
| Even stretches | `video.segments` | The video in stretches of the same length (10 s), shaped like Shot cuts' shots. |
| Frames of each shot | `shots.frames` | Picks each shot's middle frame, its first, middle and last, or all of them from a frame list. Nothing is read twice. |
| Clip each shot | `shots.clips` | Each shot as a file of its own (`clip` derivatives keyed `shot=001`). |
| Shot vectors (scene search) | `shots.embed` | Each shot's vector (mean of its frames' CLIP vectors), kept in the scene index. A video's shots replace those it had. |
| Describe each shot | `shots.describe` | What happens in each shot: Florence-2 or BLIP on its middle frame (built in), or the shot's frames together to a vision model (Settings › AI, local by default; its calls count against your AI budgets). Never names anyone or guesses traits. |
| Label each shot | `shots.classify` | A label from each list, CLIP zero-shot: by default shot size, light, colour and place. Write your own lists. |
| Motion in each shot | `shots.motion` | How much the shot moves, 0 to 1, from frame-to-frame differences (not optical flow). |
| Keep frames like this | `frames.like` | The frames or shots that look like a picture you name (x12) or like words, above a threshold. |
| Keep good shots | `shots.filter` | The shots within your limits: duration, and any score (`at_least: {"aesthetic": 5}`, `at_most: {"watermark": 0.5}`). |

## Picture scores (`look-at/pictures`)

| Node | Kind | What it does |
|---|---|---|
| How good it looks | `image.aesthetic` | About 1 to 10 (5 is ordinary), LAION's aesthetic predictor: a small linear layer over CLIP (MIT, 2 kB, built in). A picture, each frame, and each shot. |
| Watermark or logo | `image.watermark` | How likely a watermark, logo or text overlay is there, 0 to 1. CLIP zero-shot, so a guess to filter by, not a detector. |

## Training set export (`datasets/export`)

**Export video training set** (`export.video_dataset`) writes the shots that come in to
`<home>/exports/<video>/<name>/`:

- `videos/x12-shot-003.mp4`: each shot's clip;
- `videos.txt` and `prompts.txt`: a line each (the layout finetrainers and diffusers' video trainers read);
- `metadata.jsonl` and `metadata.csv` (`file_name`, `text`): Hugging Face's video folder;
- `shots.jsonl`: every shot with all its scores.

Shots without a clip are left out; without a caption, their labels stand in. **Before each caption** adds a trigger
word to every caption.

These follow the steps of Hugging Face's video-dataset-scripts (scene split, key frames, captions, aesthetic,
watermark and NSFW scores, motion, shot categories, reference similarity, packaging). NSFW is the existing
**Sensitive content** node (`image.moderate`); Florence-2 captions are the existing describer.
