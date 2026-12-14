# Make data

Training and eval datasets made from your own documents, a topic, or pictures, on this computer. Every model call uses
Settings › AI's model (local by default; a remote one if you set it there), goes through AI spend and your budgets,
and only ever sees text after personal details are masked. Built (ADR-090).

Open **Make data** in the menu (under Datasets). It has four tabs.

## Flows

The ready-made flows. Open one, pick what it runs on, press **Run**. None runs on its own: nothing changes for files
you already have.

| Flow | What it makes | Dataset |
|---|---|---|
| Questions and answers from documents (`dataset-doc-qa`) | clean, split into chunks, mask, build a label tree, tag chunks, write questions, answer them with reasoning, score, keep the good ones | `doc-qa` |
| Conversations from documents (`dataset-doc-dialogue`) | multi-turn chats grounded in each chunk | `doc-dialogue` |
| Eval questions from documents (`dataset-doc-eval`) | true/false, single choice, multiple choice, short answer and open questions with their right answers | `doc-eval` |
| Distil a topic (`dataset-distill`) | no documents: a topic becomes a tree of sub-topics, questions for each, answered with reasoning | `distilled` |
| Picture questions (`dataset-image-qa`) | questions and answers about a picture | `image-qa` |
| PDF pages as pictures (`dataset-pdf-qa`) | each page of a PDF rendered, then picture questions | `image-qa` |

Every flow ends the usual way: split, review, freeze a version, export JSON Lines. Conversations export as whole
chats for chat fine-tuning.

## Chunks

See how a document will be cut before the flows run, and fix it by hand.

1. Type part of a document's name and pick it.
2. Pick **How to cut** (auto, by headings, by paragraphs and sentences, every N characters, or by functions for
   code), a size and an overlap. Press **Preview**.
3. Press ✂ on a line to cut before it, or **Merge with next** to join two chunks. Press **Keep my cuts**.

Your cuts are used by **Split text into chunks** while the document's text stays the same. If the text changes, the
automatic split is used again. **Forget my cuts** goes back to automatic.

## Label trees

Each dataset has a tree of domain labels (for example "Install › Linux"). **Domain label tree** builds or grows it
from the chunks; **Tag chunks with labels** puts each chunk under one or more labels, which then travel with the
questions made from it. Here you rename, add or remove labels and press **Save**. The nodes add to your tree; they
never throw your edits away.

## Prompts

Every prompt the dataset nodes send, one card each: questions, answers, improving an answer, conversations, genre and
audience, label tree, tagging, distilling, eval questions, picture questions and cleaning. Change the text and press
**Keep**; **Reset** puts the built-in text back. Words in `{braces}` are filled in by the node (for example
`{passage}`, `{count}`). A node's own prompt, set on the canvas, wins over the one here.

## Playground

Open **Playground** (under Advanced). Tick up to three models (Settings › AI's and your Ask endpoints), type a question
and press **Ask** (or Ctrl/⌘+Enter). Each model answers in its own column, with how long it took and the tokens used.
Keep asking: each one keeps its own chat. Calls are counted in AI spend as `playground`. With screens:
[The arena](arena.md).

## Leaderboard

On **Better answer?**, the **Leaderboard** ranks models by your blind picks there: a win for the model whose answer
you picked as best, a loss for the worst's, with an Elo score (from 1000). See [The arena](arena.md).

## Not built yet

- Pictures from a ZIP: import the ZIP into Files first, then run the picture flow on them.
- Latency per model on the AI spend page.
- Scoring each eval question type separately in **Compare models** (it scores exact match, F1 and with a judge).

A recording's page lists the datasets that use it (through its transcript, keyframes, parts and the files
made from it) on its Datasets tab: see [A recording's Faces and Datasets tabs](recording-faces-datasets.md).
