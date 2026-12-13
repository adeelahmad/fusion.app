# Learning

Fusion learns from your corrections. Open **Data › Learning**. There is one loop for each thing Fusion can learn
here: **Faces**, **Voices** and **Pictures**.

![The Learning page after a turn: the new faces model scores 1.000 on held-out answers against 0.889 for the one in use (the demo's invented faces)](../screenshots/brochure/learning.jpg)

Every turn of a loop does the same five things:

1. **Corrections.** Your answers on [Same or not?](same-or-not.md) ("are these two faces one person?") are the
   corrections. **Correct in Same or not?** takes you there.
2. **A dataset version.** The answers are frozen as a new version of `same-faces`, `same-voices` or `same-pictures`
   on the Datasets page, so you can always see what a model learnt from. Old versions stay as they were.
3. **Training.** A small adapter is trained on this computer, on the CPU, in seconds. Nothing leaves the computer.
4. **Scoring.** The new adapter, the model in use and the model as it is are all scored on answers none of them was
   trained on (a fixed share of your answers is always kept back for this).
5. **Switching.** The new adapter is used only if it scores better than the one in use, by at least the margin you
   set. By default Fusion asks first: **Use it** or **Keep what is in use**. Faces are regrouped with the new model
   when it is used.

**Roll back** puts back the model that was in use before the last switch. When a new adapter scores worse, Fusion
keeps what is in use and says so; the run stays in the history, and you can still pick it with **Use this one**.

## Running by itself

Under **Settings and history**:

| Setting | Default | What it does |
|---|---|---|
| Run by itself | off | Fusion looks every 10 minutes and runs a turn when enough new corrections are in |
| New corrections to start a turn | 20 | How many new answers start a turn |
| When it is better | Ask me first | Or **Use it at once** |
| Better by at least | 0.01 | The margin on the held-out score (0 to 1) |
| Trainings a day, at most | 4 | The budget: once reached, a turn stops and says so |

**Run now** runs a turn whenever you like, once there is at least one new answer.

## In a workflow

The **Workflows** page has `learning-faces`, `learning-voices` and `learning-pictures`: **Learn from corrections**
→ if it is better, **Ask before switching** (on the Approvals page and in Telegram) → **Use the better model**.
Copy one to change it, for example to switch without asking.

## Try it

With no faces yet, the Faces loop shows **Try it on invented faces**: Fusion invents 48 face prints of 6 people (no
pictures) and answers 100 pairs for you. Press **Run now** and the tuned model scores higher than the model as it is.
Do this in an empty home only, such as the demo.

## For agents

- MCP: `learning_status` shows every loop: the model in use, its score, corrections, the last runs.
- API: `GET /api/learning`, `GET|PUT /api/learning/{kind}`, `POST /api/learning/{kind}/run`,
  `POST /api/learning/runs/{id}/switch`, `POST /api/learning/runs/{id}/keep`, `POST /api/learning/{kind}/rollback`.

Speech (Whisper) and meaning (embeddings) still learn from their own pages: **Datasets › Fine-tune** and the
Same or not? **Passages** tab.
