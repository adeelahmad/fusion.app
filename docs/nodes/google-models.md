# Hands, faces, bodies, cut-outs, sounds, writing, decisions and speech

Google publishes a set of small models under the name MediaPipe. Fusion runs them itself, on this computer, inside the
same single program: there is nothing else to install. Each model downloads the first time a step needs it (most are
under 40 MB) and is checked against a pinned checksum. `FUSION_MODEL_DOWNLOAD=0` stops downloads.

Nobody is identified here, and no mood, age or gender is read from a face, a body or a voice. *Faces* is the step that
can match a face to a person, and only once you turn face recognition on.

## Pictures and video frames

Every step here takes a picture, or a video's keyframes, and writes its results onto the file's page and into search.

| Step | Title | What you get |
|---|---|---|
| `image.hands` | Hands and gestures | 21 points on each hand (in the picture and in metres), left or right, and the gesture: closed fist, open palm, pointing up, thumb down, thumb up, victory, I love you |
| `image.face_boxes` | Find faces (quick) | each face's box and six points. *Near* suits selfies and calls; the default reaches about five metres |
| `image.face_mesh` | Face mesh | 478 points on each face in three dimensions, how the head is turned, and, when you ask, how far each part of the face is moved, for driving an avatar |
| `image.pose3d` | Body pose in 3D | 33 points on each body with the same points in metres, and a cut-out of each person when you ask |
| `image.whole_body` | Whole body | body, both hands and face together, one result for each person in the picture |
| `image.classify` | What kind of thing | what the picture is of, from 1,000 kinds |
| `image.look` | How alike two pictures look | a vector of how the picture looks, and how alike it is to another, from 0 to 1 |
| `image.detect` | Objects | now with a choice of model: YOLOX (as before), RF-DETR (better on small and crowded things) or EfficientDet (small and quick) |

## Cut-outs

| Step | Title | What you get |
|---|---|---|
| `image.cutout` | Cut out people and things | people; or hair, skin, clothes and accessories; or hair alone; or twenty everyday things |
| `image.touch` | Cut out what I mark | whatever is under a stroke or a dot. A second stroke, on what isn't the thing, takes that part away |
| `image.background` | Change the background | a copy of the picture with everything but the cut-outs cleared, blurred or painted over |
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
| `text.sentiment` | Tone of the text | now with a choice: the built-in word list (as before) or MobileBERT, which reads each sentence as a whole |

Proofread and Summarise need no AI provider. Their models read English only: a text in another language comes out as it
was, and *Note* says so. For other languages, or your own instructions, use *Prompt* with a model from Settings › AI.
They are small models (200 million weights), so check names and numbers in a summary against the text.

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
the step learns them on the spot. Texts are read by Laya, which knows many languages (678 MB, downloaded once);
pictures and sounds, or texts when you pick it, by EmbeddingGemma 2, which compares: it is good at choosing between
answers and weaker at a plain yes or no, so for a picture or a sound *Choose one* is the safer step. Look at the probabilities before you let a step
do something that can't be undone, or put *Wait for approval* after it.

From a program, `POST /api/decide` takes the questions as Google's Decision Maker writes them, or a JSON schema's
properties:

```json
{"text": "I was charged twice", "questions": {
  "team": {"type": "choice", "instructions": "Who should answer?", "criteria": {"billing": "money", "support": "a fault"}},
  "refund": {"type": "noul", "condition": "The sender asks for their money back"}}}
```

AI apps connected over MCP have the same as the tool `decide`.

## Speech

| Step | Title | What you get |
|---|---|---|
| `text.speak` | Read aloud | a recording of the text in one of 59 voices and ten languages, kept beside the file as a WAV |
| `asr.parakeet` | Transcribe (Parakeet) | what was said, with full stops and capitals and the time of each sentence, in 25 European languages |

- **Read aloud** has Kokoro's voices for English, Chinese, Hindi and Japanese (157 MB; Japanese also takes a 13 MB
  dictionary), and Pocket TTS's for French, German, Spanish, Italian, Portuguese, Dutch and more English (about 125 MB a
  language; by Kyutai, CC BY 4.0). Pick a voice that speaks the text's own language. Fusion doesn't copy a voice from a
  recording. The same voices can read answers in [voice chat](../user/voice.md).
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
  under the Gemma Terms of Use. [The models Fusion uses](../models.md) lists each with its size and licence.
- How Fusion runs them without Google's own runtime is in ADR-135 (`rust/DECISIONS.md`).
