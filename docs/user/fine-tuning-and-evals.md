# Fine-tuning a chat model, and checking it's better

To teach a chat model on your own computer instead, see [Your models](your-models.md).

Fusion can send a frozen dataset version to a fine-tuning service that speaks the OpenAI fine-tuning API, follow the
job to the model it makes, and then ask that model and its base the questions you held out, to show whether the
fine-tune helped. Nothing leaves your computer until you press **Fine-tune**.

## The short way

Open **Datasets › Fine-tune › Chat model**. The newest frozen dataset is already picked (the demo ships one, "Demo:
meeting Q&A", so you can try this right after **Explore the demo**). If the plugin has no key yet, a key field shows
right there: paste the key and press **Fine-tune**. Fusion saves the key, asks the server the price, and shows it in
a confirm box; press **Start** and the job runs. That's five steps: open the page, paste the key, press
**Fine-tune**, confirm the price, wait. The key is asked only once.

## Set it up once (everything else)

1. Nothing to install: the plugin comes built into Fusion's releases. (Built from source? Run `make plugins` in
   Fusion's folder, then restart Fusion.)
2. Automate › Plugins › **OpenAI-compatible fine-tuning** (the key can also be pasted on the Fine-tune page):
   - **API key** (kept in your system's secret store).
   - **Server**: `https://api.openai.com/v1` by default. Any server with the same API works, for example an Azure
     OpenAI resource (`https://<your-resource>.openai.azure.com/openai/v1`, with **Key header** set to `api-key`).
     Fusion lets the plugin reach only the server you name here.
   - **Base model** (`gpt-4.1-mini-2025-04-14` by default) and, for servers whose prices Fusion doesn't know, the
     **price per million training tokens**.
   - **Extra job fields**: JSON added to the job as it is, for example `{"trainingType": "Standard"}` on Azure.
   - "Stop after this many hours" (24 by default).

OpenAI says its own self-serve fine-tuning stops taking new jobs on 15 December 2026; after that, use another
server with the same API (Azure OpenAI, or a provider or local server that offers it).

## Fine-tune

Freeze a version of the dataset on the Datasets page first: only frozen versions are sent. Then open
**Datasets › Fine-tune › Chat model**, pick the version (the most recently frozen one is picked for you) and the
plugin (its price shows under them) and press **Fine-tune**, then **Start** in the price box; runs show below with their state, model and cost, and a **Stop** button. Agents:
`POST /api/tune/chat/train` with `{"dataset": "work-tech-qa"}` (the newest frozen version; add `"version": N` for
another). The same call with `"quote": true` only asks the price. Fusion:

1. writes the version's train rows (and its validation rows, when there are any) as chat examples: the row's input
   as your turn, its output as the answer, after your system prompt if you give one. **Test rows are never sent**:
   they are what the eval asks later.
2. asks the plugin the price (tokens × epochs × the price per million tokens, labelled estimated) and checks it
   against this month's AI budget. Over budget, nothing starts.
3. uploads the files, starts the job and follows it (`GET /api/tune/chat/runs/{name}`); stop it with
   `POST /api/tune/chat/runs/{name}/stop`.
4. when it's done, keeps the model's name with the run, deletes the uploaded files from the server, and writes what
   it cost to the spend ledger once.

## Check it's better

**Datasets › Fine-tune › Evals**: pick a frozen version and press **Carve eval set**, then pick the set and press
**Compare base and fine-tuned** (the fine-tuned model is the newest made from that dataset unless you name one; name
its provider and server too when it isn't on Settings › AI's server). The report shows each model's scores and, under
**Show answers**, every question with both answers. Agents: `GET /api/evals`, `POST /api/evals/sets` (`{dataset,
version, split, size, seed}`), `POST /api/evals/compare` (`{set, tuned_model, tuned_provider, tuned_base_url, model,
max_rows, judge, judge_model}`), `GET /api/evals/reports/{key}`.

The built-in workflow **Evaluate: fine-tuned vs base model** (`dataset-eval`, run by hand on any one item) has two
nodes you can also use in your own workflows:

- **Carve an eval set** (`eval.set`): the frozen version's test rows (or validation), minus any whose question is
  also in the training rows, up to 100 picked by a seed. It's written once to `evals/sets/` in Fusion's folder with a
  manifest and a digest, so the same set is asked every time. It waits while the version isn't frozen.
- **Compare base and fine-tuned** (`eval.compare`): asks the base model (the node's model settings, Settings › AI by
  default) and the fine-tuned one (the newest one made from the set's dataset, unless you name one) every question,
  and scores both against the set's answers: right or not, and word overlap (F1). Turn on **Judge with a model** to also
  have a model say which answer is better, shown in a mixed order. The report (`evals/runs/`) says which is better and
  shows every question with both answers. It is made once per set and models: the other items of the run, and a run
  again, read it without asking the models again. Model calls count against your AI budgets like every model node's.

### How each kind of question is scored

A set made with **Eval questions** mixes kinds, and each is scored by its own rule. The report shows a line for each
kind, so you can see where the fine-tuned model got better and where it didn't.

| Kind | Right when | Word overlap (F1) |
|---|---|---|
| True or false | the answer says the right one of the two, whatever words are around it | 100% or 0% |
| One right choice | it picks the right letter (`B`, `B. Paris`, `The answer is B`), or gives that choice's text | 100% or 0% |
| Several right choices | it picks every right letter and no other | how far the two sets of letters overlap |
| Short answer | it says the reference (case and punctuation aside) | how far the words overlap |
| Open | it says the reference word for word, which is rare: go by the overlap, or turn on the judge | how far the words overlap |

A set you carved earlier works too. Compare it again to get the lines by kind (the models are asked again).

## For agents

Everything above is the HTTP API (`/api/tune/chat…`, `/api/evals…`) and the workflow nodes (`eval.set`, `eval.compare`), which any
workflow, the MCP server's workflow tools or the API can start.
