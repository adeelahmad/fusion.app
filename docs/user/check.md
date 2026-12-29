# Check: ask, compare, and take a passport photo

**Check** (under Home) does by hand what a workflow does with your files. Paste a text, or use a picture or a sound, and
read the answer. Small models on this computer read it, and nothing is kept. Each model downloads the first time you use it.

## Ask questions

Write or paste a text, or press **Use a picture or a sound**. Then ask as many questions about it as you like, of three kinds:

| Kind | What you fill in | What you get |
|---|---|---|
| **Yes or no** | What yes means, such as "The writer needs an answer today." **Say yes from** sets how sure it must be | Yes or no, and how likely |
| **Choose one** | The answers, and when to pick each | The best answer, and how likely each one is. It says so when another could be right too |
| **Score** | The steps, from the least to the most | The step it falls on, and the average |

It answers again as you type. **Start from** fills the form with an example: sorting a message, whether a passage answers a
question, checking a draft, picking a model for a task, or sorting a picture. **Edit as JSON** shows the questions the way
`POST /api/decide` and the decision steps of a workflow take them, so you can try them here and use them there.

Each example brings the model that answered it best when we tried them; change it under **Model**. **Gemma 4** is the surest and the
slowest. A small model can be wrong: near 50% it doesn't know. It's rough with sounds: to hear
what a sound is, use **Capture › Live**.

## Compare two things

Two texts, pictures or sounds, in any mix: a text with a picture shows how well it describes it. You get a word for it
(*Nearly the same*, *Much alike*, *Something in common*, *Not alike*) and the number behind it.

## Passport photo

Say what the photo is for, then press **Use the camera** or **Use a photo**. The camera is checked as you stand before it and
tells you what to do: *Turn your head to face the camera*, *Move back*, *Stand before a plain wall*. When all is right it takes
the photo by itself, if you leave that on.

It checks for one face, room around the head, the size, a straight head, open eyes, a closed mouth, a plain and light
background, even light and sharpness. It also looks for glasses, a hat and headphones, and for anything you add in your own
words under **Also look for**. **Download it, cut to size** gives a photo of the right shape for a 35 × 45 mm or a 2 × 2 inch
print, or a square one for a badge.

This is a help, not a promise: rules differ from country to country, and the office has the last word. The face is measured,
never recognised.

## Tone

Whether an English text reads as positive or negative, as a whole and sentence by sentence. It reads the words, not how the
writer feels.

## Draw and guess

Draw with the mouse, a pen or a finger, and it says which of a list of things it takes it for. Change the list to what you like.

## For programs

- `POST /api/decide`: `{"text": "...", "questions": {"Urgent": {"type": "noul", "condition": "It can't wait."}}}`; `image` or
  `sound` (a data URL) in place of `text`.
- `POST /api/compare`: `{"a": {"text": "a red car"}, "b": {"image": "data:image/jpeg;base64,..."}}`.
- `POST /api/tone`: `{"text": "..."}`.
- `POST /api/photo`: `{"image": "data:...", "kind": "passport", "rules": [{"say": "a bare head", "fail": "a hat"}]}`; `kind` is
  `passport`, `square` or `badge`. `"quick": true` leaves the rules in words out.
