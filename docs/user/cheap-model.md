# The cheap model

Some of Fusion's AI work is many small, simple questions: is "Kaha" a person's name, which home does this note
belong in, what question does this passage answer, which of these two answers is better. A large model does these
well but is slow and, when it's paid, adds up. The **cheap model** is a second, small model just for this bulk work,
so the main model in **Settings › AI** is kept for answers that need it.

## Set it up

1. Open **Settings › AI** and scroll to **Cheap model**.
2. Turn on **Use a cheap model for bulk work**.
3. Pick a **Provider**:
   - **DeepSeek (hosted).** Paste your DeepSeek API key (or set `DEEPSEEK_API_KEY`). The model is `deepseek-chat`
     unless you type another. About $0.14 in and $0.28 out per million tokens (DeepSeek's list price on 14 Dec 2026).
   - **Ollama (on this computer).** Free, and nothing leaves the computer. Install Ollama, pull a model
     (`ollama pull deepseek-r1:8b`, or a smaller one such as `gemma3:4b`) and type its name. The requests are the
     same as DeepSeek's; only the address changes.
   - **Fusion's own model.** The small model Fusion runs by itself; nothing to install.
   - **Another OpenAI-compatible server.** Any server that speaks the OpenAI chat API (vLLM, LM Studio, a router):
     type its address, model and key.
4. Under **Use it for**, tick what it does (all four by default):
   - **Cleaning up names in the graph**: [Clean up names](clean-up-names.md) and **Refine graph with AI**.
   - **Labels, kinds and homes**: the daily guesses on [Homes](homes.md) and [Kinds](kinds.md), and the
     Topics, Labels and Tag steps in [Make data](make-data.md).
   - **Questions and answers for datasets**: the Questions and Answers steps in Make data.
   - **Ranking and judging at scale**: the dataset Judge step, when you have no time to rank by hand.
5. Press **Test it**. It asks the model for one word and shows what came back.

Anything not ticked, or a cheap model that's off or not ready, uses the main model as before.

## What it costs

Every call goes through [Costs](costs.md) and [AI spend](ai-budgets.md) like any model call, under the endpoint
`cheap`, and is held to your budgets.

- **Hosted:** counted at DeepSeek's list price (an estimate) unless you type your own under **Price per 100,000
  tokens**.
- **On this computer:** a local model would count as free, so it gets a small price too: **$0.01 per 100,000
  tokens** in and out, for the power and wear. Change it to what it costs you; set it to 0 to stop counting.

## In workflows

Any model node can pick it: set its **Endpoint** to `cheap`. The bulk nodes (Topics, Labels, Tag, Questions,
Answers, Judge) use it by themselves when it's on for their task and the node names no model of its own. Turning it
on changes the model those nodes call, so they run once more on what they had already done.

Make data's and Better answer?'s model lists show it as **Cheap model**.
