# The arena: which model is best for you

Benchmarks tell you which model is best on someone else's questions. The arena tells you which is best on yours.
Fusion asks several models the same thing, you judge their answers without knowing who wrote which, and your picks
rank them. Every pick is also a training row, so judging models and making a dataset are the same work.

The models come from **Settings › AI** (local by default) and the endpoints in **Settings › Search and chats › Models**. Local and
remote models can be compared side by side. Every call is priced in **AI spend** and held to your budgets. For the
models Fusion runs on its own (speech, faces, pictures, sounds), see [The models Fusion uses](../models.md).

## Playground: ask them all at once

![The Playground with three models ticked](../screenshots/brochure/playground.jpg)

Open **Teach › Playground**. Tick up to three models, type a question and press **Ask** (or Ctrl/⌘+Enter). Each model
answers in its own column, with how long it took and the tokens it used. Keep asking: each one keeps its own chat.
Nothing is kept after you leave the page. Calls show in AI spend as `playground`.

## Better answer?: judge them blind

![Better answer? with three answers, A, B and C](../screenshots/brochure/prefer.jpg)

Open **Teach › Better answer?** and pick a topic from your library (or type your own words). The models you tick write
questions that your archive answers, and the answering models each answer from the same passages, citing them as
[1], [2]. You see the answers as A, B, C, in a shuffled order: pick the best (1 to 6) and the worst (Shift+1 to 6),
then **Send**. Who wrote each answer shows after. Full steps: [Better answer?](better-answer.md).

## Leaderboard: your picks rank them

![The leaderboard: three models ranked by Elo](../screenshots/brochure/leaderboard.jpg)

At the bottom of **Better answer?**, the **Leaderboard** ranks every model by your blind picks: each pick is a win
for the best answer's model and a loss for the worst's. Models start at an Elo of 1000 (K 32, in the order you picked),
with wins, losses and win rate beside it. Answers you wrote yourself count for no model.

Your picks also land in two datasets: `prefer-sft` (the question and the best answer) and `prefer-dpo` (the best and
the worst). Freeze a version and fine-tune a chat model on it ([Fine-tuning and evals](fine-tuning-and-evals.md)),
then compare the tuned model with the one you started from in the Playground and on the leaderboard.

The screens above are from the demo. Its models are placeholders and its picks are invented, so the ranking shows
how the page works, not how any real model does.

## For agents

- `GET /api/playground`: the models to pick from. `POST /api/playground/ask` with
  `{model, prompt, system, history, temperature, max_tokens}`: one model's answer, with time and tokens.
- `GET /api/prefer/leaderboard`: `{models: [{model, elo, wins, losses, win_rate}], picks}`.
- Better answer?'s own endpoints are in [Better answer?](better-answer.md#for-agents).
