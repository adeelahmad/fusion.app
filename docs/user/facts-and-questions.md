# Facts and questions

Every recording, document and email gets two tabs: **Facts**, the sentences of its text that state something, and
**Questions**, the questions its text answers, each with its answer. Small models find them on this computer, with
no AI provider:

- **English** text: a **question writer** (T5-small, trained on SQuAD) picks the answers a sentence holds and asks
  the question each one answers; a **reader** (TinyRoBERTa, trained on SQuAD 2.0) reads the text for each question.
  About 570 MB together.
- **Other languages** (Urdu in Urdu script, Roman Urdu, Punjabi, Hindi, Arabic and the other languages a passage can
  be in): Fusion's own model (Qwen2.5-1.5B, the one Settings › AI calls **Fusion**) picks the answers and writes each
  question in the passage's own language and script; a **many-languages reader** (XLM-R base, trained on SQuAD 2.0)
  reads the text for each question. About 2.2 GB together, and slower than the English models.

Either way a question is kept only when the reader finds the same answer in the text, so every question is grounded
in what was said or written. The models download once, the first time they're needed, at pinned versions checked by
size and SHA-256.

## Where they show

- **A recording's page**: the **Facts** and **Questions** panels beside the transcript (pick them in any panel's
  tab list). Each one has its time: press it to play from there. A recording is read in its English translation
  where it has one.
- **A file's page** (documents, emails, any file with text): the **Facts in the text** and **Questions it answers**
  sections.
- New documents and emails are read as they come in: the `document` and `email` flows end with the **Facts and
  questions** node (`text.facts`). Anything else is read the first time you open its tab.

Each passage is read in its own language: English passages by the English models, the others by the
many-languages ones. The language is found from the passage's text, or taken from the file's language when the text
is too short to tell ([Languages](documents.md)). A recording with an English translation is read in English; one
without is read as it was said, Roman Urdu included.

## Change them

| Action | What happens |
|---|---|
| **Change** | Edit a fact, or a question and its answer. Saved as a new version. |
| **Take out** | Hidden, not deleted. **Show the ones taken out** lists them; **Put back** restores one as it was. |
| **Add a fact** / **Add a question** | One of your own, with its answer. |
| **History** | Every change, oldest first: what it was before, who changed it (you, a flow), and when. |
| **Rank passages** | The question put up on [Which passage answers?](which-passage-answers.md), beside the passages search by meaning finds for it. |
| **Add to Q&A dataset** | Every question here in the **Grounded Q&A** dataset, with its answer and passage ([Build Q&A](which-passage-answers.md#build-qa)). |
| **Read again** | The text read again now. What you changed, added or took out stays as you left it, and a question you took out isn't asked again. |

A resource is read again only when its text changes (or you press **Read again**). What the models found before
is kept, marked as replaced, so the history still shows it.

## Where each one came from

Each fact and question keeps the passage it came from (`m<recording>:<first line>-<last line>` or
`x<file>:<passage>`), the words of that passage as they were read, where the answer sits in it, the models that
made it, the flow run or request that made it, and how sure the reader was. A later change to the transcript
doesn't change what an old fact quoted.

## For agents and scripts

| Route | What |
|---|---|
| `GET /api/facts` | How many resources were read, facts and questions found, and changed by you |
| `GET /api/facts/{ref}` | A resource's facts and questions (`removed=1`: with the ones taken out) |
| `POST /api/facts/{ref}/find` | Read it now (`{"force": true}`: even when its text didn't change) |
| `POST /api/facts/{ref}/items` | Add one: `{"kind": "question", "text": "…", "answer": "…"}` |
| `PATCH /api/facts/items/{id}` | Change one: `{"text": "…", "answer": "…"}` |
| `DELETE /api/facts/items/{id}`, `POST /api/facts/items/{id}/restore` | Take out, put back |
| `GET /api/facts/items/{id}/history` | Every change to one |

`{ref}` is `m<recording>`, `x<file>` or a file's number.
