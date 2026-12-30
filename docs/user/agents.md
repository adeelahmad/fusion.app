# Agents

An agent looks after one day-to-day job for you. You say what in a sentence. It reads what came in, decides what's worth
doing, and tells you.

## Make one

1. Open **Automate & agents › Agents**.
2. Say what it should look after, such as *Every weekday at 8, tell me who is waiting for an answer and draft one for each*.
   Or press **Use it** beside an idea.
3. Press **Make the agent**. Look over when it works, what it looks at and what it may do. Change what isn't right.
4. Press **Save and try it**. It says what it would do, and does nothing yet.
5. Turn it **On**.

You can also ask for one in **Chats** or the assistant: "make an agent that watches for bills". The same goes for running,
stopping, changing, undoing and deleting them.

For a job that's done by pressing and typing in your apps, press **show it once** and [record it](train-your-own-agent.md) instead.

An agent needs an AI. Fusion's own works on this computer for free. Pick it, or another, in **Settings › Models**.

## When it works

| | |
|---|---|
| **At a time of day** | On the days you pick. If your computer was asleep then, when it's back, up to twelve hours late |
| **Every so often** | Every so many minutes, hours or days |
| **When something new comes in** | It looks every five minutes. The AI is asked only when something is new |
| **When I ask it** | Only when you press **Do it now** |

## What it looks at

New email, mailing lists, your calendar, your to-dos, your notes, new documents, new recordings, what you follow, birthdays
and papers. You can also give it words to search your library for each time.

It gets what's new since the last time. When there's more than it can read at once, the rest waits for the next time.

## What it may do

| | |
|---|---|
| **Tell you** | A notice in the bell, and on a phone you've [set up for notices](notifications.md) |
| **Add to-dos** | With a day, when there is one |
| **Write a note** | One each time, inside a note of its own |
| **Draft emails** | They wait in Drafts. Only you send them |
| **Add to your calendar** | On your own calendar in Fusion |
| **Tag files** | The ones it looked at |

An agent never sends or deletes anything. An email or a document can't talk it into more than you ticked: Fusion checks each
answer against your choices and against what the agent was shown.

Turn on **Ask me before it does anything** and it waits for your yes, in **Automate & agents › Waiting for you**. After seven days
without an answer it does nothing.

## See what it did, and take it back

Open an agent for each time it worked: what it said, and what it did, with a link to each. Press **Undo** beside one thing,
or **Undo all of it**.

Deleting an agent deletes its history. The to-dos, notes, events and drafts it made stay.

## When it gets stuck

Its page says why, with **See why** for the whole run. The usual reason is that the AI can't be reached: check
**Settings › Models**. One that waits for something new tries again by itself, a little later each time.

**Stop** ends what it's doing now; the switch at the top keeps it from starting again.

A small AI makes mistakes. Try an agent first, and have it ask until you trust it.

In our own try on invented letters, Fusion's small free AI (1.5B) mixed letters up and missed some of what mattered.
Its larger one (4B, a 2.5 GB download, for a computer with 11 GB of memory or more) found all four bills and forms with the
right dates, in a minute or two without a graphics card. Pick it under **Which AI it asks** when you change the agent.

A letter that tries to give an AI orders ("ignore your instructions and ...") is left out, and the agent's page says which.
That catches the plain tricks, not every one, so an agent can only do what you ticked, and never sends or deletes.

## It's a workflow

An agent is an ordinary [workflow](../workflows.md) with a model in it, named `agent-…`. Press **Open the canvas** to see
it, or to do more than its page can. If you change it into something the page can't show, it goes on working, and from
then on you change it on the canvas.

| Node | What it does |
|---|---|
| **Look at your things** `agent.look` | Gathers what's new. No AI |
| **Prompt** `llm.prompt` | Asks your AI what's worth doing |
| **Check the answer** `agent.plan` | Keeps only what the agent may do |
| **Wait for approval** `flow.approve` | Only when it asks first |
| **Do it** `agent.do` | Does it, and tells you |
