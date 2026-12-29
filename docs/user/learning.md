# Learning

Fusion learns from your corrections. Open **Teach › Models in use**. There is one loop for each model Fusion trains:

| Loop | Your corrections | What it trains | Scored on |
|---|---|---|---|
| **Faces**, **Voices**, **Pictures** | Answers on [Same or not?](same-or-not.md) | A small adapter, on this computer, in seconds | Pairs AUC |
| **Search by meaning** | "Similar?" answers on Same or not? › Passages, and your similarity sets | An embedding adapter, on this computer | Pairs AUC |
| **Reranking** | Picks on **Which passage answers?** | An embedding adapter, on this computer, from your picks and passage answers | How often your picked passage comes first |
| **Speech model** | Lines you corrected or picked for the speech dataset | A Whisper LoRA, in Fusion's VM (or a node's, or a compute plugin's) | Word accuracy (1 − WER) on recordings it never saw |
| **Cheap model** | Picks on **Better answer?** | A fine-tune of the cheap model, on a fine-tuning plugin | Overlap with your chosen answers it never saw (F1) |

![The Learning page after a turn: the new faces model scores 1.000 on held-out answers against 0.889 for the one in use (the demo's invented faces)](../screenshots/brochure/learning.jpg)

Every turn of a loop does the same five things:

1. **Corrections.** The link on each loop takes you to where you make them.
2. **A dataset version.** Your corrections are frozen as a new version of the loop's dataset (`same-faces`,
   `similar-passages`, `reranking`, `prefer-sft` …) on the Datasets page, so you can always see what a model learnt
   from. Old versions stay as they were.
3. **Training.** Faces, voices, pictures, search by meaning and reranking train on this computer, on the CPU, in
   seconds; nothing leaves the computer. The speech model trains in Fusion's VM (minutes to hours), and the cheap
   model on the fine-tuning plugin you set up; while they train, the loop shows **Training** and judges the model
   when it is done.
4. **Scoring.** The new model, the one in use and the model as it is are scored on corrections none of them was
   trained on (a fixed share of your corrections is always kept back for this).
5. **Switching.** The new model is used only if it scores better than the one in use, by at least the margin you
   set. By default Fusion asks first: **Use it** or **Keep what is in use**. Faces are regrouped with the new model
   when it is used; a new speech model is used for the next recording transcribed.
   With **Use it at once**, Fusion also checks that the gain isn't luck: with few answers to judge by, a new model can
   look better by chance, and then it waits for your OK instead.

**Roll back** puts back the model that was in use before the last switch. When a new model scores worse, Fusion
keeps what is in use and says so; the run stays in the history, and you can still pick it with **Use this one**.

## Running by itself

Every loop runs by itself, except the cheap model's: fine-tuning it costs money, so turn it on yourself. Fusion looks
every 10 minutes. A loop runs a turn when enough new corrections are in, or when any are and it hasn't trained for a
week. A loop that couldn't run (too few corrections, nothing to train on) waits a day before trying again with the
same corrections.

Under **Settings and history**:

| Setting | Default | What it does |
|---|---|---|
| Run by itself | on (cheap model: off) | Turn a loop off to run it only by hand |
| New corrections to start a turn | 20 (speech and cheap model: 50) | How many new corrections start a turn |
| Or after this many days, with any new | 7 | A turn with fewer new corrections once this long has passed (0: never) |
| When it is better | Ask me first | Or **Use it at once** |
| Better by at least | 0.01 | The margin on the held-out score (0 to 1) |
| Trainings a day, at most | 4 (speech and cheap model: 1) | The budget: once reached, a turn stops and says so |
| Trains on | Fusion's VM (speech), the first fine-tuning plugin (cheap) | `sandbox`, `node:<id>` or `plugin:<id>` |

**Run now** runs a turn whenever you like, once there is at least one new correction. A paid plugin's run starts only
when the most it may cost fits your AI budgets.

The cheap model's loop needs the cheap model to be on a server that can fine-tune (an OpenAI-compatible **custom**
server, the same one your fine-tuning plugin uses). DeepSeek and Ollama can't fine-tune, so the loop says so and does
nothing.

## In a workflow

The **Workflows** page has `learning-faces`, `learning-voices`, `learning-pictures`, `learning-meaning`,
`learning-rerank`, `learning-speech` and `learning-cheap`: **Learn from corrections** → if it is better, **Ask
before switching** (on the Approvals page and in Telegram) → **Use the better model**. Copy one to change it, for
example to switch without asking.

## Try it

With no faces yet, the Faces loop shows **Try it on invented faces**: Fusion invents 48 face prints of 6 people (no
pictures) and answers 100 pairs for you. Press **Run now** and the tuned model scores higher than the model as it is.
Do this in an empty home only, such as the demo.

## For agents

- MCP: `learning_status` shows every loop: the model in use, its score, corrections, the last runs.
- API: `GET /api/learning`, `GET|PUT /api/learning/{kind}` (`kind`: face, voice, picture, meaning, rerank, speech,
  cheap), `POST /api/learning/{kind}/run`, `POST /api/learning/runs/{id}/switch`,
  `POST /api/learning/runs/{id}/keep`, `POST /api/learning/{kind}/rollback`.
