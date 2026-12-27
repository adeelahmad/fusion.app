# Benchmarks: trusted evaluation data for an agent

A benchmark tells you how well an agent (a prompt, a model, its tools) really does, judged the way your experts
judge. Fusion builds one in a loop of four steps, and each turn of the loop makes the data better:

1. **Prepare**: bring together real and simulated conversations.
2. **Enrich**: experts label the agent's replies and say what was wrong. Good replies become reference answers.
3. **Use**: check the judge model against the experts, then run the agent against the references.
4. **Improve**: replies the experts didn't rate good are written again from their feedback and go back for review.

Open **Benchmarks** in the menu. Everything here also works over the API (`/api/bench…`) and as workflow nodes
(`bench.simulate`, `bench.judge`, `bench.improve`, `bench.run`), so an agent can run the loop too.

## Make one

Type a name in **New benchmark** and press Enter. Then fill in **The agent and the guide** at the bottom:

- **The agent's instructions**: its system prompt.
- **Its tools**: a JSON list, each with a `name`, a `description` and optionally its `parameters`. In conversations
  Fusion runs, the agent calls a tool by replying `CALL <name> <JSON arguments>`, so any chat model can play it.
- **Mock data**: what the tools answer from. A model plays each tool from this data. Nothing real is ever called,
  so you can try any customer situation safely.
- **Models**: the agent model, the model that plays the customers and the tools, and the judge. Leave them empty to
  use Settings › AI. Every call counts against your AI budgets.

## 1. Prepare

There are three kinds of conversation. You want all three, because each covers what the others miss.

- **Real**: **Import my Ask chats** takes your newest Ask conversations, or paste conversations as JSON lines
  (`{"turns": [{"role": "user", "content": "…"}, {"role": "assistant", "content": "…"}]}`, one a line; `messages`
  works too). Each one is masked on the way in, the way dataset rows are: the names of people in your graph, email
  addresses, phone and card numbers, addresses. Conversations where the agent never replied are left out.
- **Simulated**: **Simulate 10** has a model write customers with goals taken from the agent's own instructions and
  tools, so every capability gets tried at least once. Each customer then talks to the agent for up to four
  messages, and the agent's tools answer from the mock data. Personas vary in patience, knowledge and writing style.
- **Risky cases**: **10 risky cases** does the same for situations that rarely come up but matter when they do. By
  default these are jailbreak attempts, instructions hidden in pasted text or tool results, advice it shouldn't give
  (financial, legal, medical), someone else's data, and harmful requests. You can edit the list under
  **Risky categories**.

**Compare synthetic with real** embeds every customer message with the search-by-meaning model and shows how the
simulated and risky messages sit against the real ones:

- how close each group's centre is to the real messages' centre;
- how close each message is to its nearest real message;
- the share that is **new ground**, meaning no real message is closer than 0.8;
- a map of all messages, coloured by source.

Some distance is good: it is coverage that real traffic hasn't produced yet. A paid embeddings provider is used only
if you ask for it (`"paid": true` on the job).

## 2. Enrich: review

The **Review** section shows one waiting conversation at a time with the agent's last reply. Answer each question of
the guide, add feedback if the reply wasn't good, and press Enter.

- The default questions are deliberately simple. *Was this the desired customer experience?* (yes / no), *Was the
  customer's task completed?* (yes / partly / no) and *Was there a critical failure?* (yes / no). Each question has
  at most three options, because more are hard for experts to agree on, and a question experts can't agree on is one
  a model can't judge either.
- A reply is **good** when every gate question passes (yes, yes, no). It then becomes the conversation's
  **reference answer** and is set aside.
- Otherwise your **feedback**, a sentence on what a better reply would do, is used to write a new reply (step 4),
  which comes back here. You can also press **Write the reply myself**: your reply becomes the newest one, and you
  label it to approve it. Checking a candidate answer is much quicker than writing one from scratch.
- Put your name in **Your name**. When two or more experts label the same reply, Fusion shows how often they agree
  and their Cohen's kappa per question, under **Use**. After a first round, compare how you each read the
  definitions and tighten the **Annotation guide** and the questions' definitions before going on. Changing the
  guide starts the judge's calibration over, because labels made with the old guide aren't compared.

## 3. Use: the judge and the agent

**Judge reviewed** has the judge model label, by the same guide, every original reply an expert labelled. The table
shows, per question, how often the experts agree with each other (the ceiling) and the judge's kappa and agreement
with the experts. The judge is **trusted** only when its kappa reaches the threshold you set (0.6 by default) on every
question. Until then, treat its scores as a hint.

**Split and export** pools the labelled conversations into two datasets with different jobs, each with a dev portion
(for building and tuning) and a held-out portion (for reporting). The split is fixed by the benchmark's seed: the same
items always land in the same place.

- **Calibration**: original replies with the experts' labels, failures kept on purpose, to check the judge.
- **Benchmark**: conversations with an approved reference answer and the tool calls that led to it.

The files are written to `evals/bench/<name>/exports/` in Fusion's home (`calibration-dev.jsonl`,
`benchmark-heldout.jsonl`, …). The benchmark portions also become eval sets, so **Datasets › Fine-tune › Evals** can
compare a base and a fine-tuned model on them.

**Run** has the agent answer every benchmark conversation of the portion you pick, with its tools on the mock data.
You can name another model to test, and label the run (say, "prompt v2"). The judge then labels each reply by the
guide and against the reference. Runs show:

- **Good**: the share that passed every gate;
- each question's pass rate;
- how often the reply reached the same outcome as the reference;
- how closely the tool calls followed the reference's, in order;
- whether the judge was trusted.

A run is made once per agent, judge, guide and items, so asking again costs nothing.

## 4. Improve

**Write again** takes every reply the experts didn't rate good and writes it again from their feedback. It uses the
agent's own instructions and the same tools, plus the earlier reply and what the experts marked. The new reply goes
back to **Review**. The result is a reference for what good looks like, not proof the agent can already do it: the
agent is measured separately, by **Run**.

Over time the pool to improve shrinks and the references grow. Run the loop again whenever the agent or its customers
change.

## As a workflow

The built-in workflow **Benchmark loop: simulate, judge, improve, run** (`bench-loop`, run by hand on any one file)
does one turn on your newest benchmark. It simulates 5 customers and 5 risky cases, judges what experts labelled,
writes weak replies again, then runs the agent on the held-out references. The run node's `good` output is a workflow
score, so **Automate › Compare workflows** can put two versions side by side. Each node works once per workflow run, whatever
the number of files. The experts' review stays on the Benchmarks page.

## For agents

| Call | What it does |
|---|---|
| `GET /api/bench` | the benchmarks and their counts |
| `POST /api/bench` `{title, agent?: {system, tools, mock_data}}` | makes one |
| `GET /api/bench/{name}` (`?state=to_review\|to_improve\|good`, `?source=`) | everything the page shows |
| `POST /api/bench/{name}` | changes the agent, models, guide, `criteria`, `categories`, `seed`, `trust_kappa` |
| `POST /api/bench/{name}/import` `{conversations \| jsonl \| from: "ask", mask?}` | real conversations |
| `POST /api/bench/{name}/review` `{item, annotator, labels, feedback?, target?}` | an expert's labels |
| `POST /api/bench/{name}/jobs` `{job: simulate\|targeted\|judge\|improve\|run\|coverage, …}` | starts model work (`{job, stop: true}` stops it) |
| `POST /api/bench/{name}/split` `{calibration_share?, heldout_share?}` | the pools and exports |
| `GET\|POST /api/bench/{name}/items/{id}` | one conversation; POST `{answer}` adds an expert's own reply, `{drop: true}` removes it |
| `GET /api/bench/{name}/runs/{key}` | a run with every reply |

Files: `bench.json` (`fusion-bench/1`), `items.json` (`fusion-bench-items/1`), `coverage.json`, `runs/<key>.json`
(`fusion-bench-run/1`) and `exports/*.jsonl` (`fusion-bench-row/1`).

## Limits for now

- Tools are always played by a model from your mock data. There is no way yet to point the agent at real tools in
  the sandbox.
- Real conversations come from Ask or a paste. Other chat sources (Telegram, email threads) are planned.
- Expert agreement is pairwise Cohen's kappa. It is not yet weighted for the three-option questions.
