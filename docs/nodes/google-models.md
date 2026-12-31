# Hands, faces, bodies, cut-outs, sounds, writing, decisions and speech

Google publishes a set of small models under the name MediaPipe. Fusion runs them itself, on this computer, inside the
same single program: there is nothing else to install. Each model downloads the first time a step needs it (most are
under 40 MB) and is checked against a pinned checksum. `FUSION_MODEL_DOWNLOAD=0` stops downloads.

Nobody is identified here, and no mood, age or gender is read from a face, a body or a voice. *Faces* is the step that
can match a face to a person, and only once you turn face recognition on.

## Pictures and video frames

Every step here takes a picture, or a video's keyframes, and writes its results onto the file's page and into search.
*What kind of thing* and *How alike two pictures look* can read only a part of the picture (*Only this part*), and
*Hands and gestures* can be told which gestures to say.

| Step | Title | What you get |
|---|---|---|
| `image.hands` | Hands and gestures | 21 points on each hand (in the picture and in metres), left or right, and the gesture: closed fist, open palm, pointing up, thumb down, thumb up, victory, I love you |
| `image.face_boxes` | Find faces (quick) | each face's box and six points. *Near* suits selfies and calls; the default reaches about five metres |
| `image.face_mesh` | Face mesh | 478 points on each face in three dimensions, how the head is turned, and, when you ask, how far each part of the face is moved, for driving an avatar |
| `image.pose3d` | Body pose in 3D | 33 points on each body with the same points in metres, and a cut-out of each person when you ask |
| `image.whole_body` | Whole body | body, both hands and face together, one result for each person in the picture |
| `image.classify` | What kind of thing | what the picture is of, from 1,000 kinds |
| `image.look` | How alike two pictures look | a vector of how the picture looks, and how alike it is to another, from 0 to 1 |
| `image.detect` | Objects | *At most this many things*, *Only these things* and *Never these things* pick what is kept. With a choice of model: YOLOX (as before), RF-DETR (better on small and crowded things) or EfficientDet (small and quick) |

## Live, from a camera or a microphone

**Capture › Live** shows what these models find as it happens: hands and gestures, faces, the face mesh, bodies in 3D, whole
bodies, objects, what kind of thing it is, and people or hair cut out, with the background blurred or cleared if you like.
It also names what the microphone hears, of 521 kinds of sound, and writes down what is said. Play a video file through it instead of the camera if
you have none.

Each frame goes to Fusion on this computer, is read and is forgotten. Nothing is kept unless you press **Save this
picture**. How many frames a second it manages depends on the look and the computer: when it falls behind, it skips to
the newest frame.

**Follow what you press on.** Pick *What I press on*, then press on a thing in the picture or draw a box round it. It is cut
out and followed as it moves, up to five things at once. When it goes out of sight the list says so, and it is picked up
again when it is back. Press again to add a part or take one away, and *Let go* when you are done. *Fine* gives cleaner
edges and takes longer. *Follow what’s in the middle* does it without a mouse.

**Words, as they are said.** Under *What it hears*, pick *Words*. The line being said changes as more is heard, and is
finished when the speaker rests. *Parakeet* is quick and knows 25 European languages (a 672 MB download, once). *Your
speech model* is the one that transcribes your recordings: it knows Punjabi, Urdu and many more, and is slower.
*Save the words* keeps them as a text file. The sound is never kept.

**Something on your face.** With *Face mesh*, **Put on** draws sunglasses, a party hat, a moustache, or dog ears and a nose
that follow your head, or a drawn face in place of yours that blinks, looks and opens its mouth as you do. With *Hands and
gestures*, **From the fingertips** leaves a trail of light or sparks. *Save this picture* saves what you see.

**A sign that does something.** Under *Hands and gestures*, **Make a sign do something**: a thumb up, a victory sign, an open
palm and four more can save the picture, save it three seconds later, start or stop writing down what is said, or turn
the camera off. Hold the sign for about a second.

Programs have the same at `POST /api/live`: `{"step": "image.hands", "params": {}, "picture": "<data URL>"}`, or
`{"step": "sound.classify", "sound": "<base64, 16 kHz, 16-bit>"}`. Following
and words need a `session` (a name you make up, the same for each call), and `"end": true` when done; one left alone
ends after a minute:

- `{"step": "objects.follow", "session": "s1", "params": {"size": "quick"}, "picture": "...", "show": [{"id": 1, "label":
  "Dog", "places": [[0.4, 0.5, true]]}], "drop": []}`. A place is across, down (from 0 to 1) and whether it is on the
  thing; `box` is `[x, y, width, height]`. The answer has the cut-outs in `items` and what is out of sight in `lost`.
- `{"step": "asr.parakeet", "session": "s2", "sound": "..."}`, each time with only the new sound. The answer has the
  finished lines in `final` and the one being said in `now`. `asr.whisper` is your own speech model, and takes a
  `language` in `params`.

## Cut-outs

| Step | Title | What you get |
|---|---|---|
| `image.cutout` | Cut out people and things | people; or hair, skin, clothes and accessories; or hair alone; or twenty everyday things |
| `image.touch` | Cut out what I mark | whatever is under a stroke or a dot. A second stroke, on what isn't the thing, takes that part away |
| `image.background` | Change the background | a copy of the picture with everything but the cut-outs cleared, blurred or painted over |
| `video.spotlight` | Blur or keep what you press on | a copy of a video with the things pressed on blurred, or kept while everything else is dimmed, blurred, black or green. By hand: open the video, *Make a copy* |
| `objects.follow` | Follow things | a thing shown once is cut out of every later frame, with the times it goes out of sight and comes back |

**By hand:** open a picture, then *Cut out*. Draw over the thing, switch to *Not part of it* to take something away,
and save the cut-out as a PNG with nothing behind it. With the keyboard, move the cross with the arrow keys and press
Enter to mark.

## Sounds and words

| Step | Title | What you get |
|---|---|---|
| `sound.classify` | Which sounds | each stretch of each sound, from 521 kinds, with its times. A voice is only ever Speech or Singing |
| `text.proofread` | Proofread | English spelling and grammar put right, with every change listed. The file isn't changed |
| `text.summarise` | Summarise | an English text in a sentence or two, or as key points, kept on the file's page and in search |
| `text.sentiment` | Tone of the text | with a choice: the built-in word list (as before), MobileBERT, which reads each sentence as a whole, or *Average of the words*, Google's smallest (1 MB), quick and rough |

Proofread and Summarise need no AI provider. Their models read English only: a text in another language comes out as it
was, and *Note* says so. For other languages, or your own instructions, use *Prompt* with a model from Settings › AI.

**Without a file:** in **Make**, open *Proofread or shorten* and paste a text. The answer shows word by word as it is
written, and what was changed is marked. A text in another language goes to the AI model you picked in Settings › AI. If
that model isn’t on this computer, the page says where the text goes. Programs have it at `POST /api/write`:
`{"job": "proofread", "text": "..."}` (or `short`, `points`), as events when they accept `text/event-stream`, and with
`"by": "ai"` always with your own model.

They are small models (200 million weights), so check names and numbers in a summary against the text. In **Make** and in notes Fusion checks
them for you: a sentence that mixes things up gives way to the text's own.

## Decisions

Three steps that answer a question about a text, a picture or a sound without a chat model. The answer is always one
of yours, and comes with how likely each one is.

| Step | Title | What you get |
|---|---|---|
| `decide.choice` | Choose one | the answer that fits best, of up to 20, and the likeliest few |
| `decide.yes_no` | Yes or no | whether a statement is true; the flow goes on through *then* or *else* |
| `decide.score` | Score | a place on a scale whose levels you describe |

Each answer is kept with the file, under the node's name, and found in *Search › Results*. The model takes words
literally: "I was charged twice" is not quite "The sender asks for a refund". When it misses, say the statement in the
words people use, give a few examples, or lower *Yes from*.

Describe each answer in a few words (`billing: invoices, payments, refunds`), or give two or three examples of each and
the step learns them on the spot. *Model* picks what reads it:

| Model | Reads | Good to know |
|---|---|---|
| Laya (what *Automatic* uses for a text) | texts in many languages | 678 MB, about a second an answer |
| EmbeddingGemma 2 (*Automatic* for a picture or a sound) | texts, pictures and sounds | the quickest. It compares, so *Choose one* is safer than *Yes or no* |
| GLiNER2.5-Decide | texts, mostly English | 981 MB. Surer than Laya about yes and no in our small trial |
| Gemma 4 | texts, pictures and sounds | 3.4 GB, several seconds an answer on an ordinary computer, the best with a picture |
 Look at the probabilities before you let a step
do something that can't be undone, or put *Wait for approval* after it.

From a program, `POST /api/decide` takes the questions as Google's Decision Maker writes them, or a JSON schema's
properties:

```json
{"text": "I was charged twice", "questions": {
  "team": {"type": "choice", "instructions": "Who should answer?", "criteria": {"billing": "money", "support": "a fault"}},
  "refund": {"type": "noul", "condition": "The sender asks for their money back"}}}
```

**Keep what it learnt.** When questions carry examples, add `"export": true` and the answer has `taught`: what each
question learnt from them, as numbers in JSON. Give it back as a question's `taught` and it decides the same with no
examples, on another computer too.

AI apps connected over MCP have the same as the tool `decide`.

## Ask Gemma about a file

`media.ask` (**Ask Gemma**) answers a question about a text, a picture or a sound in words: "What is written on the
sign?", "List the dishes on the table". Gemma 4 E2B does it on this computer. It hears up to 30 seconds of a sound. Set
**Use Gemma 4** in Settings › AI and Chats uses it too. On four processor cores a picture takes about 20 seconds and a short sound about 7. It is a small model: check names,
numbers, counts and small print.

## Speech

| Step | Title | What you get |
|---|---|---|
| `text.speak` | Read aloud | a recording of the text in one of 68 voices and twelve languages, or in your own voice, kept beside the file as a WAV, with the time of each word |
| `asr.parakeet` | Transcribe (Parakeet) | what was said, with full stops and capitals and the time of each sentence, in 25 European languages |

- **Read aloud** has Kokoro's voices for English, Chinese, Hindi and Japanese (157 MB; Japanese also takes a 13 MB
  dictionary), and Pocket TTS's for French, German, Spanish, Italian, Portuguese, Dutch and more English (about 125 MB a
  language; by Kyutai, CC BY 4.0). Five more English voices are Phonon's,
  the smallest and quickest (86 MB). Punjabi (both alphabets) and Urdu are ZONOS3-Mini's (1.1 GB), and so is **My
  voice**, a copy of your own, once you've recorded it in Settings › Languages and speech. Pick a voice that speaks the
  text's own language. The same voices can read answers in [voice chat](../user/voice.md).
- **Transcribe (Parakeet)** is much faster than whisper on a computer without a graphics card. It doesn't know Punjabi,
  Urdu, Hindi, Arabic or Chinese, so your recordings are still transcribed by whisper unless you put this step in a
  workflow of your own.

## Ready workflows

Run these from the Workflows page; none runs by itself.

| Workflow | What it does |
|---|---|
| **Pictures in detail: hands, faces, bodies, cut-outs** (`picture-detail`) | hands, whole bodies, face mesh, the kind of thing, people cut out, and a copy with the background cleared |
| **Follow things through a video** (`video-follow`) | a frame every second, the objects in them, and each followed from frame to frame |
| **Which sounds, second by second** (`sound-classes`) | the sounds in a recording, with their times |

## Good to know

- Following takes about a second a frame on a laptop, and works best on frames a second or less apart.
- RF-DETR can call a dog a teddy bear. Each result has a confidence; raise *At least this sure* to keep fewer.
- The models come from Google's `litert-community` on Hugging Face. Most are Apache-2.0. Proofread and Summarise are
  under the Gemma Terms of Use; Gemma 4 is Apache-2.0. [The models Fusion uses](../models.md) lists each with its size and licence.
- How Fusion runs them without Google's own runtime is in ADR-135 (`rust/DECISIONS.md`).
