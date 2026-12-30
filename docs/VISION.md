# Vision

**A digital home of your own: one free, open-source app for your digital life, with an AI that learns from you
and belongs to you.**

**What.** Where Fusion is going, what it promises, and how far it has got. **Where.** This page is the direction;
[the feature list](FEATURES.md) is the evidence, feature by feature. **Why.** Your mail, notes, photos and files
mostly sit with a few large companies, and their AI learns from people more than people learn from it. **How.** Be
good enough to use every day, keep everything on your own computer, and let your AI grow from what you confirm.

*Last updated: 30 December 2026.*

## The idea

> "I really hope the architecture supports the vision here: liberating users from large corps and their
> data-hungry AIs."

That's the maintainer's own sentence, and the test for every decision. Fusion is a **personal digital operating
system, built around AI**: the place your digital life lives, on machines you own. It isn't a tool you visit for one job.

It began with a narrower goal, **knowledge transfer from humans to AI**, and that is still the engine: what you know
becomes models you own. What changed is the way in. People don't wake up wanting to train a model. They want
to read their mail and find a photo. So Fusion has to earn its place there first.

```mermaid
flowchart LR
  day["Use it every day: mail, notes, photos, files"] --> found["AI finds and suggests"]
  found --> yes["You confirm or correct"]
  yes --> known["A graph you can trust"]
  known --> models["Models trained at home, yours"]
  models --> day
```

*Everyday use brings your data home, your answers make it trustworthy, and the models that learn from it make the
next day easier.*

## What Fusion promises

1. **Free and open source.** Nobody is charged. It has to be useful on an ordinary computer, to someone with no
   money for AI services: "build for masses, not for one".
2. **Yours, on your machine.** Your data stays on computers you own. Local models are the default; an online model
   is a choice you make, and you can see what leaves.
3. **Leaving is as easy as arriving.** You're only free if you can walk away. Moving in from the big services should
   be simple, and moving out of Fusion should be just as simple, in open formats.
4. **You have the final say.** AI finds and suggests; a person confirms.
5. **No manual.** "Easy enough and intuitive enough that people don't have to learn anything", with finer control
   for those who go looking for it.
6. **Locked properly.** Encryption to the highest standards, using well-known formats and never home-made ones.

## The app you open every day

Mail, notes, calendar, to-dos, photos, documents, contacts, recordings and the sites you follow, in one place, each
good enough to choose over the app you use now. "Deliver a product that humans would love, live and use."

- **Everything is connected.** A message, a photo, a birthday and a note are all the same kind of thing underneath,
  so anything can link to anything with **@**, and all of it can live under a project or an area of your life.
- **People are at the centre.** "It all makes sense only if you put a voice to a face." A voice, a face, a name and
  a phone number lead to one person.
- **It comes to you.** The one important email reaches your phone. A morning briefing says what today needs; an
  evening one says what happened and what's next.

## AI in everything

Anything you can do in Fusion, you can ask for in words, and AI apps you connect can do through
[MCP](user/mcp.md), within the limits you set. That holds for each new feature, not only for a chat page. Risky steps,
such as sending or deleting, ask first unless you've chosen otherwise.

## Built by people, with AI's help

Fusion shouldn't quietly write facts about your life. It should find them, show you the clip or the line, and ask.
The most common things come first, so one answer settles many: confirm a voice once and it counts across recordings,
videos and pictures. The graph ends up built almost entirely by a person, with AI doing the searching.

Answering questions can be dull, so it should be **play**. Bored for a minute? Open Fusion and play a round of
*Swipe* or *Who's that?* on your own memories. You name your AI and pick its avatar, and it grows because it really
has learned something from your answers. At first it watches. Then it takes turns and you correct it. In time it
brings you a whole stack it's sure of, and you check them together.

The games are for the player's benefit, and that sets their limits:

- careful answers count, not fast ones, and "Not sure" and undo are always there;
- each session has a clear end;
- reminders are off until you turn them on;
- your AI never shrinks or sulks because you were away.

## An AI you own

Each correction is a lesson. Fusion turns them into datasets and trains small models at home: speech that knows your
languages and names, search that knows what you mean, faces, voices, and the assistant itself. If you turn it on, this
happens overnight while the computer is idle. A new model is used only when it beats the old one on examples it hasn't
seen, and you can go back.

Agents learn the same way: show Fusion a task once, correct it when it slips, and keep a small agent of your own that
does it.

## Where it stands

"Built" means it's in Fusion today. Much of it is tested only automatically, not in daily use; the
[feature list](FEATURES.md) says which is which.

| Part of the vision | Built | Being built | Later |
|---|---|---|---|
| **Everyday app** | Mail, notes, files, photos, contacts, to-dos, feeds, documents under people, birthdays, briefings, **@** links, calendars that write back, everything out in one press, chats brought in from other assistants | | Families' own Fusions talking to each other |
| **Yours, at home** | One program for Mac, Linux and Windows; local models; backups; several machines; phone and tablet app; encryption, off until you turn it on; your own password manager | | A second main computer with a live copy |
| **AI in everything** | An assistant on every page, with permission modes and Undo; MCP for reading, for making datasets you review, and for doing what the pages do, with risky steps asking first; small everyday agents | | |
| **You confirm** | Suggestions to confirm for people's voices and faces; pairs to judge; transcripts to correct; everything found, most common first | The games; an AI you name | An AI that takes its own turns in the games |
| **An AI you own** | Datasets; models taught from your corrections, by night if you like; a small model of Fusion's own; an agent trained by showing it a task | | Vision and computer-use models, larger chat models |

## What still leans on others

Freedom that hides its exceptions isn't worth much. Today:

- **Your mailbox** still sits with your email provider. Fusion replaces the app, not the address.
- **Phone alerts** travel through Apple's or Google's delivery service, locked so only your phone can read them. Apple
  also decides which apps an iPhone can run.
- **Opening Fusion from outside** is easiest through Cloudflare. Fusion's own private network needs no such company, but
  takes more setting up.
- **Hard questions** are still answered better by large online models. Fusion makes that a choice, not a default.

## How to use this page

Before building something, ask:

1. Would someone choose this over the app they use now?
2. Does it work for a person with an ordinary computer and no money for AI?
3. Can it be asked for in words, and used by a connected AI app?
4. Does the person confirm what AI found?
5. Can they take it with them when they leave?

A "no" needs a reason. When the direction changes, change this page, and move a line in
[Where it stands](#where-it-stands) only when the feature has merged.
