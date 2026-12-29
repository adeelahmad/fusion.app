# Organising: namespaces, homes, kinds, tags and topics

**Fusion organises just enough to keep things easy: separate spaces, a home for each thing, what each thing is, and
short tags.**

**What.** Five tools, each answering one question:

| Tool | Question it answers | Example |
|---|---|---|
| Namespace | Which part of my life is this in? | Work, Home |
| Home | Where does this belong for me? | Project "Train a Punjabi Whisper model", area "Family" |
| Kind | What is this thing? | Person, Place, Event, or a kind of your own |
| Tag | What short label does this file carry? | `invoice`, `to check` |
| Topic | What is my library about? | The places, events and ideas the graph found |

[Collections](../user/collections.md) sit alongside these: a named set of anything, by hand or by a rule such as
`said contains budget`, sorted, grouped and arranged your way. A thing has one home; it can be in many collections.

**Where.** The namespace menu at the top left; **Library › Homes**, **Library › Kinds**, **Library › Days**;
**Library › Tags**; **Teach › Topics**. Code: `rust/app/src/namespaces.rs` (ADR-076), `rust/reads/src/homes_api.rs`
(ADR-097), `rust/datasets/src/kinds.rs` (ADR-098).

**Why.** Where a thing belongs shapes what you can do with it: search one part of your life, make a dataset about
one area (one dataset per area, for a model per area, is the 💡 planned direction). Filing everything by hand never
lasts, so Fusion guesses and you confirm.

**How.** Namespaces keep spaces apart. Inside one, things get a home and a kind, mostly from cheap guesses or an AI
guess you accept. Recordings follow their topics into homes, so you rarely file a recording by hand.

```mermaid
flowchart TB
  ns[Namespace] --> home[Home]
  home --> topic[Topics]
  home --> person[People]
  home --> ds[Datasets]
  home --> coll[Collections]
  topic --> rec[Recordings follow their topics]
  kind[Kind] -.->|says what it is| topic
  kind -.-> person
```

*A namespace holds everything; a home says where a thing belongs; a kind says what it is.*

## Namespaces: separate spaces

A namespace is a separate space with its own sources, recordings, graph, people, workflows, datasets and settings.
Nothing in one shows in another, except when you search across them on purpose (the **Namespace** filter on Search).
Downloaded models are shared. Your first namespace is **Main**; the demo lives in its own, **Demo**.

- Switch with the namespace menu or **Alt+1** to **Alt+9** (**Option** on a Mac). Fusion restarts on that namespace in
  a few seconds.
- Only the open namespace works in the background; the others catch up when opened.
- Command line: `fusion ns`, `fusion ns new Work --use`, `fusion ns use home`.

Status: ⚙️ built, not yet used for real on a Mac. Details: [Namespaces](../user/namespaces.md).

## Homes: where things belong

Homes borrow the PARA way: a **project** (something you finish, with a status and a review every few days), an
**area** (a part of life you keep up) or a **resource** (a subject you collect things about). Homes can nest, and
**Archive** takes a finished one out of the default views.

You file topics, people, datasets and collections; each has one home. **Needs a home** lists what has none, with
guesses from cheap clues (names, links in the graph). **Ask AI to guess** asks your model (Settings › AI) about the
rest. Nothing is filed until you press the button, and every filing has **Undo**.

Status: ⚙️. Details: [Homes](../user/homes.md).

## Kinds: what a thing is

Kinds say what each thing in your graph is. **Add the common kinds** gives Person, Organisation, Place, Project, Event,
Product and Concept, plus relations such as *works on*, *member of*, *attended*. Make your own (a Company inside
Organisation). A link between two things must fit their kinds: a Place can't attend an event.

Guesses come from DBpedia classes and from names ("Acme Pty Ltd" is an Organisation); **Ask AI to guess** covers the
rest. Nothing gets a kind until you pick it.

This is not the same as a resource's kind (audio, video, image...), which is about files: see
[Resources](resources.md#kinds-of-resource).

Status: ⚙️. Details: [Kinds](../user/kinds.md).

## Tags: short labels on files

A tag is a short text on a file, kept in lower case, at most 200 on a file. You add them on a file's page; workflows
add them with the **Add tags** node; plugins and agents can too. A new tag is an event, so a workflow can start on it
(`tag.added:needs-review`): one workflow hands files to another by tagging them.

Status: ✅. Details: [Search, metadata and tags](../search-metadata-tags.md).

## Topics: what your library is about

Topics are the people-free things the graph found (places, events, projects, ideas), the topics you add, and the
graph's groups. **Teach › Topics** shows them as a word cloud and a grid for the open namespace. Each topic has a page,
and you can tick topics and **Generate dataset** about them.

Status: ✅. Details: [Topics](../user/topics.md).

## The day page

**Library › Days** shows one day: what was recorded, the files from it, each with its home, the people heard, what was
filed and the notes written. See [The day page](../user/day.md).

## See also

- [People are the hub](people.md): people are filed and linked like topics.
- [Datasets and learning](datasets-and-learning.md).
- [The graph](../user/graph.md).
- [Glossary](glossary.md).
