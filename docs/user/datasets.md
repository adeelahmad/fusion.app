# Datasets

A dataset is a set of examples that teach a model to do what you do: something someone asks, and a good answer.
Open **Teach › Datasets**.

The page shows every dataset on the left and the one you picked on the right. It opens in **Simple** view. Turn on
**Advanced** (top right) for the table, filters, numbers and raw text. Fusion remembers your choice.

## Start one

Press **New dataset** and say what it teaches, like "Answering client e-mails". Fusion makes the short name from it,
and workflows find the dataset by that name. Then add examples on **Make more**.

The fastest first dataset needs only an AI model (Settings › AI): **New dataset**, say what it teaches, **Make it**,
then on **Make more** pick a kind and press **Make**. Keep the good ones, then **Finish and use**.

### Work and tech Q&A from your recordings

The built-in **Work and tech Q&A** dataset is made by a workflow over your recordings: your lines, kept to work and
tech, masked, turned into questions and answers by a model, then checked by you. It uses your voice's lines
(Settings › Graph › Your own names, and your voice named the same on the People page). Until Fusion knows which voice
is yours, it uses every speaker's lines instead of stopping, so it works on the demo and on a first run; the run's
trace says so. Set your names and name your voice to keep it to what you said.

## Examples

Each example reads as words, never as JSON:

- **Someone asks**: the question or request.
- **Fusion should**: the answer. A tool call reads as what it does ("Find scenes in videos · looking for: a red car"),
  a plan reads as numbered steps, and a structured answer reads as labelled fields.
- Names, e-mail addresses and numbers that were masked show as marked pieces, like **[NAME_1]**.

Fusion checks each answer. If it names a tool Fusion doesn't have, the example says so and offers the nearest real
one: press **Use …** to swap it in.

For each example:

- **Keep** puts it in the dataset (or **Keep anyway** when the check found a problem).
- **Throw out** leaves it out.
- **Fix it** opens the answer as fields (a tool and its settings, or plain text). Save puts your fixed example in
  place of the old one, and History records it. **Esc** cancels and **Ctrl+Enter** (**Cmd+Enter** on a Mac) saves.

The pills on top show **To check**, **Kept**, **Thrown out** or **All**. When everything waiting looks right,
**Keep all** keeps them in one press. Search finds words in the question or the answer.

### Advanced

- Numbers: how many examples, kept, to check, the kinds, and the train, validation and test parts.
- Filters for kind, part and where an example came from (a workflow, Make more, written by you, a file).
- **Table** view: tick examples to keep, throw out or move to another part in one go. **↑ ↓** move, **K** keeps,
  **D** throws out. The picked example opens beside the table.
- **Show raw** on an example shows its stored text. **Fix it** can edit the raw text too.
- **Copy** and **Download** give the examples shown as JSON Lines.

### A Topics run's Sources

A run on the **Topics** tab puts the passages it found about its topics in a dataset called **Sources: <topics>**.
These aren't examples to train on: they are what a model reads before it writes examples. Each card shows the
passage, the recording or file it's from (with the time, and **Play it there**), and **Keep** or **Throw out**.

- **Find the passages again** looks for the topics' passages once more: new ones are added and kept, old ones not
  found now are thrown out. Use it on a Sources dataset made before 10 Dec 2026, whose passages held only the
  topic's name (a card says so: "Only the topic's name was found here").
- **Make examples from them** opens the run, where models write examples grounded in the passages you kept.
- For agents: `POST /api/topic-data/runs/{id}/sources` (optional `{"passages": n}` per topic) answers
  `{added, dropped, run}`.

## Make more

### Make them

A model writes new examples, and you keep the good ones. Nothing goes in the dataset until you keep it.

1. **What should it learn?** Pick one: More like the ones I kept (new examples in the style of up to 12 of this
   dataset's own kept training examples; its test ones are never shown), Find things in my library, Do jobs in steps, Answer from my documents, Check
   with me first, Say no when it should, Pass it to another helper, Handle tricky asks, or Something else (say what
   in your own words).
2. **Anything it should know?** Optional: who the people are, the words they use, what to avoid.
3. **How many?** 5, 10 or 25, then **Make**.

The examples show the same way as on Examples. **Keep** adds one at once; **Keep the N good ones** adds every one
that passed the check; **Throw all out** clears them. Under the button it says which model is used: on this computer
(free, nothing leaves it) or a cloud model (it costs money and counts in AI spend and your budgets).

**More options** (Advanced): the model (Settings › AI's, or an Ask endpoint), the variety (steady, mixed or wild),
whether it's told about your workflows, and **See and change the exact instructions** sent to the model. Once you
change them, yours are used until you press **Go back to the made ones**.

### From a table

A spreadsheet, CSV or JSON file in your library becomes examples: find it, then press the columns that make up what
someone asks and the ones that make the answer. You can write around them, like `What does {Item} cost?`. The first
rows show how they'll read. Up to 50,000 rows are added at once, with the file named as where they came from.

### Write or bring

- **Write one yourself**: what someone asks and a good answer. It's kept at once.
- **Bring a file** (Advanced): a JSON Lines file or a JSON list. Each line needs `input` (or `prompt`) and `output`
  (or `answer`); `kind` and `split` are optional. Lines that don't read are counted and skipped.
- Links to **Make data**, **Topics** and **Better answer?**, which make examples from your documents, topics and
  model answers.

## Finish and use

A dataset's newest version is being made until you **Finish** it. A finished version never changes: its digest names
exactly its kept examples. Then you can export it as JSON Lines or Parquet, publish it, train on it (Fine-tune tab), or open it in
OpenRefine (Advanced) or Label Studio. To change a finished dataset, start a new version: it begins with the same
examples. **Download** (top right) gives the kept examples of the version shown at any time.

While it's being made, **People written several ways** shows names in it that are other names of people you know, or a
letter or two away. **Use this name** writes each as that person's own name in every example.

![Finish and use: a finished version, how many examples are kept and thrown out, and where to send it](../screenshots/brochure/refine.jpg)

![A dataset with Open in Label Studio at the top (invented example rows)](../screenshots/brochure/lsbutton.jpg)

**Open in Label Studio** is at the top of every dataset, next to **Download**. One click opens the version shown on
the *Keep or drop, fix the answer* screen, and Fusion signs you in to Label Studio itself, so there is no login. For
another screen (labels of your own, or Label Studio's XML), use **⋯ › Another labelling screen…** beside it. Fusion
starts Label Studio in a sandbox (the first time it downloads, a few minutes), or uses one you run, and brings your
answers back as a new draft as soon as you close its tab. If Label Studio does ask you to sign in (you opened Fusion
from another computer, or use a Label Studio of your own), the message Fusion shows gives the login. **Open in OpenRefine** does the same
with OpenRefine's facets, clustering and transforms. OpenRefine and Label Studio are separate open-source projects
(Label Studio is a trademark of HumanSignal, Inc.); Fusion works with them and is not endorsed by either.

![Open in Label Studio: the labelling screen made for this dataset](../screenshots/brochure/labelstudio.jpg)

### Parquet and Hugging Face

- **Parquet**: a file for each part (train, validation, test), with any pictures inside. pandas, DuckDB, Polars and
  every training tool open it.
- **Publish to Hugging Face** sends that version and a card that says what it is, its columns and how many rows had
  something masked. You see the card first. It's **private** unless you say otherwise, and needs a write token from
  your Hugging Face account (kept on this computer). If rows look unmasked, it says so before you publish.

### Package it for someone else

**Package to license** makes a zip of a finished version for a lab, a company or a friend to train or test a model on.
Before it does, it says what stands in the way:

- **Passwords and keys** in the examples always stop it. Take them out in a new version.
- **Phone numbers, addresses and accounts** stop it until you cover them, or look at them and say they may stay.
- **People.** Everyone Fusion knows who is named in the examples, or whose recording, face or name is on the file an
  example was made from, also a voice nobody has named yet. Note who said yes and how they said it, or leave out the
  examples of everyone who hasn't. For someone from public life, note that as the reason.
- **What others wrote.** Examples from web pages and email need your word that you may pass them on.

In the zip are the examples, tasks held out to test a model on, with their answers and a small grader (`grade.py`), a
description with what was checked, your terms in plain words, and a list of every file with its SHA-256. It never holds
the names of the people who said yes, or where on your computer an example came from. Fusion keeps who said yes, and which
examples are theirs, beside the dataset, so you can have them deleted if someone changes their mind.

Fusion doesn't send it or sell it. The terms are a start, not a lawyer's contract.

**History** (Advanced) shows who kept, threw out, fixed or moved each example, and when.

## For agents and scripts

The same things through the API:

| What | Call |
|---|---|
| The card, before publishing | `GET /api/datasets/{id}/versions/{v}/card` |
| Publish to Hugging Face | `POST /api/datasets/{id}/versions/{v}/publish` `{repo?, private?}` |
| Package it for others | `POST /api/datasets/{id}/versions/{v}/gym` `{consent, leave_out?, details_ok?, rights?, terms?, tasks?}` (`…/gym/look` first says what stands in the way) |
| A file as a table | `GET /api/resources/{id}/table?rows=` |
| Examples from a table | `POST /api/datasets/{id}/table` `{resource, sheet?, input, output, kind?, state?}`, columns as `{Name}` |
| Examples, filtered | `GET /api/datasets/{id}/versions/{v}/rows?state=&split=&kind=&q=&made=` |
| Numbers | `GET /api/datasets/{id}/versions/{v}/stats` |
| Download as JSON Lines | `GET /api/datasets/{id}/versions/{v}/jsonl` (same filters) |
| Add examples | `POST /api/datasets/{id}/rows` `{rows: [{input, output, kind?, split?}], made: "hand"\|"import"\|"build:<mode>", state: "kept"\|"review"}` |
| Fix one | `PATCH /api/datasets/{id}/rows/{digest}` `{input?, output?, kind?, data?}` |
| Move to a part | `POST /api/datasets/{id}/split` `{rows: [digest…], split: "train"\|"validation"\|"test"}` |
| Keep or throw out | `POST /api/datasets/{id}/review` (unchanged) |
| Kinds, models, tools | `GET /api/dataset-build` |
| The instructions | `POST /api/dataset-build/prompt` `{mode, context, count, workflows, dataset?}` |
| Make examples (not saved) | `POST /api/dataset-build/make` `{mode, context, count, workflows, dataset?, model, temperature, prompt?}`, then add the kept ones with `POST …/rows` and the `made` it returns |

A finished version refuses changes (403): start a new version first.
