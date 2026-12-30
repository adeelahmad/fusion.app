# Which passage answers? and Build Q&A

Two ways to turn the questions your recordings and files answer ([Facts and questions](facts-and-questions.md)) into
data you own.

## Which passage answers? (reranking)

Open **Teach › Which passage answers?**. You see a question, and below it the passages search by meaning found for
it, stacked one above another. One of them is the passage the question was found in, but it isn't marked. Pick the
passage that answers the question best.

| Key | What it does |
|---|---|
| **1** to **5** | Pick that passage |
| **0** or **N** | None of them answers it |
| **Space** | Skip |
| **Z** or **Backspace** | Undo the last pick |

Questions get here three ways:

- **Rank passages** on a question in a recording's or file's **Questions** tab;
- **Put up my questions** on this page, when nothing is waiting: every question not ranked yet;
- **Ask your own**: type a question, and the passages nearest to it are put up.

**Save as dataset** puts every pick in the **Reranking** dataset (kind `rerank`): the question (`query`), the passage
you picked (`pos`) and the ones you didn't (`neg`), as sentence-transformers and FlagEmbedding read them, with where
each passage came from. "None of them" is left out. A pick you change later replaces its row in the draft; frozen
versions never change. Every pick, change and undo is kept (`GET /api/facts/ranks/{id}/history`).

Search by meaning has to be built first (Settings › Search and chats), so there are passages to compare.

## Build Q&A

In **Search**, tick recordings in the list and press **Build Q&A** (or press **Add to Q&A dataset** in a
**Questions** tab). Each one is read if it wasn't yet, then every question it answers goes in the **Grounded Q&A**
dataset (kind `qa`): the question, its answer, the passage it was found in (`context`) and where the answer starts
there in characters (`answer_start`, also as SQuAD's `answers`). Your changes count: a question you changed goes in
as you left it, one you took out stays out, and one you added goes in. Many recordings run in the background: the
header's **Jobs** shows the progress.

## For agents and scripts

| Route | What |
|---|---|
| `GET /api/facts/ranks?n=1` | The next waiting, and the counts |
| `POST /api/facts/ranks` | Put up: `{"questions": [12]}`, `{"resources": ["m4"]}`, `{"all": true}` or `{"query": "…"}` |
| `POST /api/facts/ranks/{id}/pick` | `{"pick": 2}` (a passage's place, from 0), `{"pick": -1}` none, `{"pick": null}` undo, `{"skip": true}` |
| `GET /api/facts/ranks/{id}/history` | Every pick of one |
| `POST /api/facts/ranks/dataset` | The picks in **Reranking** |
| `POST /api/facts/dataset` | Build Q&A: `{"resources": ["m4", "x12"]}` (a background job; `"wait": true` to wait) |
