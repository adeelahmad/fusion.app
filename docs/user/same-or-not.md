# Same or not?

Two faces, two voices, two pictures or two passages side by side, and one key: are they the same? Your answers
make a dataset of yours and teach Fusion what "the same" means to you, on this computer.

![Same or not? with two voices](../screenshots/brochure/samevoice.jpg)

Open **Same or not?** in the menu (it's under Faces), pick **Faces**, **Voices**, **Pictures** or **Passages**,
and answer.

| Key | What it does |
|---|---|
| **→** or **Y** | The same |
| **←** or **N** | Not the same |
| **Space** | Not sure (asked, not counted) |
| **Z** or **Backspace** | Undo the last answer |
| **1**, **2** | Play voice 1 or 2 (Voices) |

You judge blind: no names are shown, only the face, the clip or the picture, and the file it is in (**open** takes
you there). Fusion never asks about a person's traits: only whether two faces or two voices are one person, or two
pictures the same kind of picture.

## Which pairs it asks about

Fusion picks pairs from what it already has: the faces it found (Faces page), the speakers of your recordings, and
the pictures and video keyframes it looked at. Of every ten:

- four it is **least sure of** (closest to its line between the same and not),
- three **near pairs it put with two different people** (if it's wrong there, that's the most useful thing to tell
  it),
- two **nearest** pairs,
- one **at random**.

It never asks about the same pair twice, nor about two faces of one picture (they are never one person). More pairs
are picked by themselves as you go.

## What your answers do

- **A dataset.** Your answers are the `same-faces`, `same-voices` or `same-pictures` dataset (Datasets), one row per
  pair: both sides, and your answer. They go in when you train, or when you press **Put in the dataset**; an answer
  you change or undo later changes the draft too. Freeze it and export it like any dataset.
- **Training.** With at least 8 "the same" and 8 "not the same" to learn from, **Train** makes a small adapter for
  that model on this computer in seconds. The names you already gave on the Faces and People pages count too, as
  lighter labels. A fifth of your answers are kept aside, and the page shows how it does on those, before and after.
- **Nothing changes until you pick it.** **Use it** makes Fusion compare faces (recognising and grouping them,
  lookalikes, a person's "Looks like them"), voices (Find by voice, "Sounds like them") or pictures (Like this)
  through it. Faces are grouped again at once. **Compare as the model has them** switches back; the prints Fusion
  stored never change.

Passages are search by meaning's fine-tuning: you can answer them here too, and train and choose in
**Datasets › Fine-tune**.

## Similarity sets: passages you choose

To teach search by meaning what *you* count as "about the same thing", start from passages you pick:

1. In **Search**, find some lines and tick them (or tick whole recordings in the list).
2. Press **Build similarity set**. Fusion finds the passages nearest to each one with the model search by meaning
   uses (recordings and, once indexed, documents, emails and text read from pictures) and opens **Same or not? ›
   Passages** with that set.
3. Each pair shows the passage you chose on the left and a near one on the right.
   - **Not the same (←)**: the next nearest passage comes up for that line, up to 12 of them.
   - **Same (→)**: that line is done; the near passages you weren't shown are dropped, and the next line comes up.
   - **Undo (Z)** takes the answer back (and opens the line again).
4. Press **Save as dataset**. Every passage answer goes in the **Similar passages** dataset (`similar-passages`), one
   row per pair: both passages (`sentence1`, `sentence2`), your answer (`label` 1 or 0), and both files and
   recordings they came from. Freeze a version, edit rows, and export it like any dataset to fine-tune an embedding
   model anywhere; an answer you change later changes the draft too.

The answers also train search by meaning's own adapter (**Datasets › Fine-tune**). Every answer you give or take
back is kept, in order, with when and how (`GET /api/tune/pairs/{id}/history`).

## For agents

Everything on the page is in the API (`/api/same…`):

- `GET /api/same`: each kind, its answers, adapters and the one in use.
- `GET /api/same/pairs?kind=face`: pairs waiting, with what each side shows; `POST /api/same/pairs {kind, n}` picks more.
- `POST /api/same/pairs/{id}/answer {answer: same | not_same | skip | undo}`.
- `POST /api/same/train {kind}`, `POST /api/same/adapters/{name}/use {kind}` (`none` switches back),
  `DELETE /api/same/adapters/{name}`, `POST /api/same/dataset {kind}`.
- Similarity sets: `POST /api/tune/sets {lines: [{media_id, idx}], resources: ["m12", "x40"], passages: [{text}]}`
  builds one; `GET /api/tune/sets`, `GET /api/tune/sets/{id}`, `GET /api/tune/sets/{id}/pairs` (the next pair for
  each passage not done yet); answer with `POST /api/tune/pairs/{id}/label {label: similar | not_similar | skip |
  undo}`; `POST /api/tune/dataset` saves the answers as `similar-passages`; `GET /api/tune/pairs/{id}/history` is a
  pair's audit trail.

## Not yet

- The adapter applies inside Fusion's comparisons. Naming speakers while a recording is transcribed still uses the
  voices as the model has them.
- A small model trained end to end on the faces or voices themselves (rather than an adapter on their prints) is
  for later.

To keep learning as you answer, with a dataset version per turn, a score against the model in use and one-click roll
back, see [Learning](learning.md).
