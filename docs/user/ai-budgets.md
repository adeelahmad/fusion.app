# AI spend and budgets

Fusion writes down every call it makes to a model: the AI prompt, map, reduce and ask steps in workflows, the judge and
agent steps, the chat, Fusion's own AI work (summaries, the graph) and remote training. Each call is kept with its
tokens and what it cost in US dollars. You decide how much may be spent, and workflows can look at the numbers before
they send a call.

## Free and paid models

- **Free:** a model on your own computer or network (Ollama, LM Studio, `localhost`, `192.168.x.x`, `10.x.x.x`, a
  `.local` name) costs nothing. Its calls are still listed, with their tokens, but never count against a budget.
- **Paid:** everything else. The price comes from, in this order:
  1. your own price for the endpoint (Settings › AI spend › Models, or `endpoints` in `prices.json`);
  2. your own price for the model;
  3. Fusion's default table (an estimate, dated; prices change, so check your provider's page);
  4. otherwise a fallback of $5 in and $25 out per million tokens, marked as an estimate, so an unknown model still
     counts until you give its price.
- **Turn Paid off** for an endpoint you pay for by subscription or use on a free tier. Its calls then cost nothing here.

## Budgets

Settings › AI spend. None is set at first, so nothing is held back until you set one.

| Budget | Counts |
|---|---|
| Month | every paid call this calendar month (your time zone), the chat's too |
| Workflow month | one workflow's paid calls this month |
| Each run | one run of a workflow (a default for every workflow, or the workflow's own) |
| Each item | one file in a run (a default, or the workflow's own) |

Before a paid call is sent, Fusion adds what it may cost (the prompt's tokens and the longest answer allowed) to what
has been spent and what calls still running may spend. If any budget would be crossed:

- **Wait for room** (the default): a workflow's item waits, shown as blocked on `budget`. It goes on by itself when you
  raise the budget, or when a new month starts. The chat tells you the call would cross the budget.
- **Fail the call**: the item fails at once with the reason.

What the call actually took is written down when it comes back.

## Deciding in a workflow

These steps are building blocks. Put them before a model step and branch on them.

| Step | What it gives |
|---|---|
| **AI budget** (`budget.state`) | `remaining` (USD under the tightest budget; empty when none is set), `spent_month`, `spent_flow_month`, `spent_run`, `spent_item`, `days_left`, `today`, and `state` with everything, including `day_of_month`, `weekday` (1 is Monday), `hour` and every limit |
| **Estimate AI cost** (`budget.estimate`) | `usd`, `fits` (true when no budget would be crossed), `paid`, and `estimate` with the tokens, the price used and `remaining_after`. Connect what you would send to `text`, and pick the model as on an AI prompt step |
| **Within AI budget?** (`budget.check`) | passes its value on `ok` or `over`. The cost is its `usd` input, or estimated from `text`. `keep` says how much must still be left afterwards |
| **Maths** (`math.expr`) | works out an expression over inputs `a` to `d`, and passes its value on `then` or `else` when the answer is true or false |

Maths understands `+ - * / % ^`, comparisons, `&& || !`, `min`, `max`, `floor`, `round`, `if(cond, a, b)` and text in
quotes. An object given to it (the AI budget's `state`, the estimate) gives each of its fields by name, and today's
`year`, `month_num`, `day_of_month`, `weekday` and `hour` are always there. A budget that isn't set counts as infinite.

### Examples

Only summarise with the paid model while there's more than a dollar left this month, and not in the last three days:

1. **AI budget** → its `state` into **Maths** `a`, with `remaining_month > 1 && days_left > 3`.
2. Maths `then` → the `go` input of an **AI prompt** step on the paid model.
3. Maths `else` → the `go` input of an **AI prompt** step on a local Ollama model.
4. **Merge** the two answers.

Send a long transcript only if it is worth it:

1. **Estimate AI cost** with the transcript on `text`.
2. **Maths** with the estimate on `a`: `usd < 0.05 || paid == false`.
3. `then` → the AI prompt step.

## Where to see it

- **Settings › AI spend:** this month's spend, calls and tokens, the budgets, each workflow's spend and budgets, and
  each model's price.
- **Workflows:** each workflow's card shows what it spent this month against its budget.
- **A run's page:** AI spend by step, with tokens and cost.

## For agents and scripts

| Route | What |
|---|---|
| `GET /api/spend?month=2026-12` | the month's totals, by workflow, model, day and source, with the budgets and their state |
| `GET /api/spend/calls?limit=100` | the last calls |
| `GET /api/spend/runs/{run}` | one run's spend by step and by file |
| `GET` / `PUT /api/spend/budgets` | `{"month_usd", "run_usd", "item_usd", "on_over": "queue" or "stop", "flows": {"<id>": {"month_usd", "run_usd", "item_usd"}}}` |
| `GET` / `PUT /api/spend/prices` | `{"endpoints": {"<id, provider or server>": {"paid", "input", "output"}}, "models": [{"match": "gpt-5*", "input", "output", "paid"}], "fallback": [5, 25]}` and the default table |
| `POST /api/spend/estimate` | `{"text", "endpoint" or "provider"/"model", "answer_tokens", "flow"}` → cost, price and whether it fits |

Files in Fusion's home: `spend.db` (the calls), `budgets.json`, `prices.json`.

## Remote training

A fine-tune on a rented GPU (RunPod, AWS SageMaker) is counted here too, under the source "training". Before it
starts, Fusion checks that the most it may cost (its hourly price times its "Stop after this many hours") fits this
month's budget; when it ends, however it ends, what it cost is written down. See
[Training on a rented GPU](remote-training.md).

Other things that cost money (AWS, plugins' paid calls out, rented machines, remote training) are covered by the
same budgets and ask for your OK: see [Costs](costs.md).

## Rented machines

Machines that Fusion rents for a pool are counted here too, under the source "machines", with the pool as the node.
Before a machine starts, Fusion checks that the most it may cost fits your budgets. That is its hourly price times
the pool's "Stop after" hours. Each machine is then metered by the hour in Settings › Costs, and stopped when a
budget or its grant's cap is reached. See [Rented machines](rented-machines.md).
