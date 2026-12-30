# The assistant: Fusion's own AI engineer on every page

Press **✦ Assistant** at the bottom right of any page (or ⌘I on a Mac, Ctrl+I elsewhere) and tell it what you want
done. It works the way you would: it looks first, then calls Fusion's own actions one at a time, and shows each step
in the chat. You don't need to know how models are trained: ask for the result.

![The assistant open beside a page, with things to try](../screenshots/brochure/assistant.jpg)

Things to ask:

- "Find the meetings where we talked about the budget and put them in a collection."
- "Which of my documents have personal details or API keys in them?"
- "Clean my Q&A dataset, remove personal details, then fine-tune a reranking model."
- "What models would I need to search these pictures by what they show?"
- "Add my Downloads folder as a watched folder."

The conversation is kept until you start a new one with **New chat**. **Full page** opens it in Chats, where you can
export it like any chat.

## What it may do on its own

Pick a mode in the chat's header or in **Settings › Assistant**:

| Mode | Runs by itself | Asks you first |
|---|---|---|
| **Ask for everything** | Looking things up | Every change |
| **Autopilot** (default) | Looking things up and changes it can undo | Your files and folders, deleting, sending, publishing, anything paid |
| **Allow everything** | Everything, deletes and paid steps too | [Exporting everything](export-everything.md), every time (budgets still stop what goes over them) |

When it asks, a card shows what it wants to do and what it would send:

- **Allow once**: this step only.
- **Allow in this conversation**: this kind of step, until you start a new chat. Paid steps are always asked one by one.
- **Don't allow**: add a note to say why or what to do instead; the assistant reads it and doesn't try another way
  round.

A question left unanswered for 30 minutes counts as **Don't allow**.

Some things are always yours, in every mode: permissions and approvals, budgets, letting code run, sign-in, tokens,
keys and secrets, usage statistics and the assistant's own mode. It can't reach them at all.

## In Ask

The **Chats** page can do everything the assistant can: pick the same three modes beside the question box, then ask a
question or say what you want done. See [Do things by asking](ask.md#do-things-by-asking).

## Plans

Before work of three or more changes (or any plan with a delete or a paid step), the assistant shows its plan:

- **Run it all**: every step of the plan goes ahead in this conversation, except paid steps, which still ask.
- **Step by step**: each step asks or runs as your mode says.
- **Don't do it**: it stops and asks what to change.

In **Allow everything** the plan is only shown.

## Answering from elsewhere

Every question also waits on the **Approvals** page, and on Telegram with Allow and Don't allow buttons when the
Telegram bot is set up, so you can answer from your phone. Whichever answer comes first counts; an answer there
allows the step once.

## Steps and Undo

Every change shows in the chat as **Done: …**. Where Fusion has an opposite action (removing a tag it added,
taking a recording out of a collection, deleting a collection or dataset it made, stopping a sandbox it started),
the step has **Undo**. Edits too: Fusion notes what was there before it renames a collection, changes a file's
details, turns a workflow on or off, merges people or moves something to another home, and Undo puts that back. Steps are kept in `assistant-steps.jsonl` in Fusion's home.

## Personal details and secrets

The assistant has three tools for text, and the same three are workflow nodes (under **take-in/text**):

- **Find personal details** (`text.pii`): names the graph knows, emails, phone, card, bank and tax numbers, addresses
  and secrets. It gives where each is and its type, never the detail itself.
- **Find secrets** (`text.secrets`): API keys, access tokens, private keys and passwords in connection strings.
- **Remove personal details** (`text.redact`): masks them the way datasets are masked. Names, emails and phones
  become steady pseudonyms; the rest become `[TYPE]`. Set **how** to `redact` to mask everything as `[TYPE]`.

Turn on **model_names** on either node to also ask the AI model in Settings › AI (on your computer by default) for
names the graph doesn't know yet: people, places and organisations it finds are masked too.

Everything else runs on your computer with fixed rules. Datasets already mask personal details by themselves when rows
are made; secrets are now masked there too.

## For developers

Every action the assistant and Chats have is one line in `rust/actions/src/registry.rs` or `more.rs`: what it does, and
what people say when they want it. Every route of Fusion's API is in `rust/actions/routes.json` and every page in
`pages.json` (run `python3 -I rust/tools/actions_routes.py` after adding either). `cargo test` in `rust/actions` fails
for a route that has no action, unless `left-out.txt` gives the reason. See ADR-129 and ADR-154.

## In the chat's shell

The assistant's sandboxed shell has every tool as a command. `fusion help` lists them, `fusion search <words>` finds
one by what it does, `<tool> --help` shows its options, and `/fusion/tools/<tool>.json` holds each one's description
and parameters, so an agent can `ls`, `cat` and `grep` them like files.

