# Body pose, where people look, cut-outs, and what things sound like

Four nodes fill the gaps the analysis atoms left (ADR-088). Each runs a small open model on this computer; the model
downloads the first time a node needs it, checked against a pinned checksum. `FUSION_MODEL_DOWNLOAD=0` stops
downloads, and the nodes then wait until the model is there.

None of them reads personal traits. Pose is where a body's joints are; gaze is the direction someone looks; neither
says anything about who the person is, how they feel, their age or their gender.

| Node | Title | What you get | Model (downloads once) |
|---|---|---|---|
| `image.pose` | Body pose | each person's box and 17 body points (nose, eyes, ears, shoulders, elbows, wrists, hips, knees, ankles), each with a confidence. Left and right are the person's own | ViTPose base (Apache-2.0), 87 MB, plus YOLOX for people |
| `image.gaze` | Where they look | for each face: yaw and pitch in degrees, a direction on the picture, a label ("at the camera", "left", "down and right", "away"), and which object or person it looks at, when one is in the way | MobileGaze MobileOne-S0 (MIT code, weights trained on Gaze360), 5 MB, plus YuNet for faces |
| `image.masks` | Cut out (Segment Anything) | a mask per object, as COCO run-length encoding, with its box, area and score. It cuts out what an upstream `image.detect` found (wire its *detections* in), or the points you give, or by itself the objects YOLOX finds | SlimSAM (Apache-2.0), 14 MB |
| `sound.embed` | What it sounds like | a vector for every ten seconds of audio, so words find the moment ("dog barking", "rain on a window"); tags such as speech, music, applause, traffic, dog barking, call to prayer; "quiet" for near silence | CLAP HTSAT (Apache-2.0), 34 MB audio + 127 MB text |
| `search.sounds` | Find sounds by words | the stretches of audio closest to the words, closest first | the same CLAP |

All four take pictures or keyframes (`frames`) the way the other picture nodes do, and write their results onto the
picture's page and into search, so "person" finds a pose and "looks at the camera" finds a gaze.

The gaze weights were trained on Gaze360, which its authors released for research and personal non-commercial use.
That fits a personal, local app; don't put the gaze node in a product you sell without checking.

## Built-in workflows

| Workflow | Runs | What it does |
|---|---|---|
| **Sounds: what each recording sounds like (search)** (`sounds`) | by itself on every new recording or video, and from the button | decodes the audio and runs `sound.embed` |
| **Bodies, gaze and cut-outs (pictures)** (`bodies-and-gaze`) | from Run on the Workflows page | pose, gaze, objects, and masks of those objects, for pictures |
| **Bodies, gaze and cut-outs (videos)** (`video-bodies-and-gaze`) | from Run on the Workflows page | the same over each video's keyframes |

The bodies workflows don't run by themselves: cut-outs take about 3 seconds a picture on a laptop, which is too slow
to run on every photo you take in. Run them over a folder or a collection when you need them. The sounds workflow is
cheap (about a quarter of a second for each ten seconds of audio), so it runs on everything.

## Finding a sound

- **Search page:** type what you're listening for. Under the pictures, *Moments that sound like …* lists the
  recordings, with the time, closest first. A click opens the recording at that moment.
- **Listen to my recordings**, the button beside those results, runs the `sounds` workflow over the recordings and
  videos already in the library. New ones are listened to as they come in.
- **API:** `GET /api/sounds/search?q=dog barking&limit=20` gives `{sounds: [{resource, media_id, title, t0, t1,
  similarity}]}`. `GET /api/sounds/similar?resource=<id>&t=<seconds>` finds the stretches that sound most like the one
  at that time.
- **MCP:** the `search_sounds` tool (`query`, `limit`) answers the same, for ChatGPT, Claude or any MCP client.
- **In a workflow:** the `search.sounds` node, from the Search group.

## Refine later

- Pose and gaze on video run per keyframe; tracking a person across frames is not built.
- Masks are whole objects; parts (a hand, a sleeve) need a point prompt in the node's `points` parameter.
- Sound tags are a fixed list of everyday sounds. Searching by words covers anything else.
