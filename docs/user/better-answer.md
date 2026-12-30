# Better answer?

Training data for a chat model of your own, made from your own archive, one quick pick at a time. Pick a topic;
several models write questions that what your archive says about it answers, and then answer them. You pick the
best and the worst answer. Every pick makes two rows at once:

- a **fine-tuning row (SFT)**: the question and the best answer, in the `prefer-sft` dataset;
- a **preference row (DPO)**: the question, the best answer and the worst, in the `prefer-dpo` dataset.

Open **Better answer?** in the menu (under Same or not?).

## Make questions

1. Type in **Topic**: the topics come from your graph (things, places and events it found, the ontology's topics, its
   groups), with how many of their questions you've picked so far. Pick one, or press **Use my words** to search
   your archive for what you typed instead.
2. Tick the **models that write questions** and the **models that answer**. The list is Settings › AI's model
   (local by default) and every endpoint in Settings › Search and chats › Models (a frontier model, another local server). Models
   on your own computer or network are marked; they cost nothing. With one model answering, it answers each question
   twice, differently, so there's always something to pick between.
3. Press **Write about "…"**. Fusion finds up to five passages about the topic (the lines the graph's evidence points
   at, then a full-text search of your transcripts, documents, email and the text in pictures), and each model writes
   questions those passages answer, saying which passages it used. Then each answering model answers each question
   from the same passages only, citing them as [1], [2]. It runs in the background; questions show up as they're
   answered.

Every call goes through AI spend and your budgets (Settings › AI budgets), counted as `prefer`.

### New questions every day

Turn on the workflow **Better answer?: new questions every day** on **Workflows** to find new questions waiting
each morning. Once a day it runs **Fill Better answer?**: when fewer than 20 questions wait for your picks, the models
write questions about the next topic (the one with the fewest questions so far, so it goes round your topics) and
answer them, as **Write about "…"** does. It's off until you turn it on, because it asks your models (a remote model
costs money; your budgets still hold).

Put **Fill Better answer?** in a workflow of your own to choose more: a topic (its key, or `w:<words>`), how many may
wait (`keep`), which models write and answer, how many questions each writes and how many passages they read.

## Pick

The question is at the top; **What the answers may use** opens the passages (each with **open** to go to where it
is). The answers are side by side, lettered, in an order that says nothing about who wrote them: you judge blind, and
a note after each pick says which model wrote the best and the worst.

| Key | What it does |
|---|---|
| **←** / **→** | (two answers) The left or right one is best: sent at once |
| **1**–**6** | That answer is the best |
| **Shift+1**–**6** | That answer is the worst (three or more answers) |
| **E** | Edit the best answer before it counts |
| **Enter** | Send |
| **Space** | Skip this question (no rows) |
| **Z** or **Backspace** | Undo the last pick |

- **Edit inline.** Press **Edit** (or **E**) on the best answer and fix it. Your edit becomes the chosen answer, and
  the answer as the model wrote it is kept as a rejected one: the DPO dataset gets your edit against it (and against
  the worst, when you picked one). With an edit you don't have to pick a worst.
- **Say what's wrong.** The worst answer has an optional box, *What's wrong with it?*. What you write is kept with the
  row, and the answer goes back to the model that wrote it, told what you said, to be written again. The new answer
  comes back here against your best so far: if it's better now, its SFT row replaces the old best's.
- **Undo** takes the pick's rows back out (the pick before it counts again) and forgets an edit it made.

## The datasets

Rows are kept rows of each dataset's draft at once. Open **Datasets** to look at them, freeze a version, and:

- fine-tune a chat model on `prefer-sft` in Datasets › Fine-tune › Chat model (each row's input is the question,
  its output the answer: the format that page sends);
- use `prefer-dpo` for preference tuning. `POST /api/prefer/dpo-files` with `{"version": N}` writes a frozen
  version as `<split>.trl.jsonl` (`{prompt, chosen, rejected}`, for TRL's DPO trainer) and `<split>.openai.jsonl`
  (OpenAI's preference fine-tuning format) beside its export in `<home>/datasets/prefer-dpo/v<N>/`.

Each row keeps the topic, the passages (by reference: a recording's lines `m<id>:<first>-<last>`, a file's text
`x<id>:<n>`), which passages the question cites, and which models wrote the question, the chosen and the rejected
answer. A topic's questions all go to one split (train, validation or test), so a test set never shares a topic with
training.

## For agents

Everything on the page is the API, `/api/prefer…`:

| Route | What |
|---|---|
| `GET /api/prefer` | Counts, the models (with why one can't be used yet), the jobs running |
| `GET /api/prefer/topics?q=&limit=` | Topics with their questions so far |
| `POST /api/prefer/generate` | `{topic, writers, answerers, n, passages, each, wait}`: `topic` is a topic's key (`e12`, `t3`, `g4`) or `w:<words>`; models default to every usable one; `wait: true` answers when done instead of starting a job |
| `GET /api/prefer/next?topic=&limit=` | Questions waiting for a pick, answers shuffled |
| `GET /api/prefer/prompts/{id}` | A question with every answer and its picks |
| `POST /api/prefer/prompts/{id}/pick` | `{chosen, rejected, edited, feedback, rewrite}` |
| `POST /api/prefer/prompts/{id}/skip` | `{skipped}` (false brings it back) |
| `POST /api/prefer/picks/{id}/undo` | Take a pick back |
| `POST /api/prefer/answers/{id}/rewrite` | `{feedback, model}`: an answer written again |
| `POST /api/prefer/dpo-files` | `{version, system}` |
