# The knowledge workspace: notes, whiteboards and links

Fusion finds a lot on its own. The workspace is where you add what you know: notes of your own under **Notes**, and a
page on every recording, collection, person, topic and name in the graph. You write with BlockSuite, the open-source
editor AFFiNE is built on.

## Your own notes

Open **Docs › Notes** and press **New note**. Type a name and write. It is kept as you go.

- **Pages inside pages.** Type **/** and pick **New page inside**, or press **+** beside a note in the list. Drag a note
  onto another to put it inside, or between two to change the order. **Move to…** in its menu does the same.
- **A note for each day.** **Today** opens the note for today, and makes it the first time. Over it is the week: press a day to open
  or start its note. What's in your [calendar](calendar.md) that day is listed too, and **Write about it** puts an
  event's name, time and people in the note.
- **Templates.** Start from a meeting, a project, a weekly plan, a trip and more. To make one of your own, open a note's
  menu and pick **Use as a template**. **Start each day's note with it** does that for every new day.
- **Icons and stars.** Press **Icon** above the name to pick one. A star keeps the note at the top of the list.
- **Older versions.** **History** shows how the note was, and puts a version back. Fusion keeps one as you write, at most
  every ten minutes. Putting one back keeps how the note was a moment ago.
- **Trash.** A deleted note goes to **Docs › Notes › Trash** with the pages inside it. After 30 days it is deleted for good.
  It is the same trash as in **Files**, and renaming a note's file there renames the note.
- **Details.** The project or area it belongs to, its tags, and its columns in every collection it is in. Change them there.
- **Make from it.** A summary, the key points or a proofread, by a small model on this computer. Nothing changes in the
  note until you put it there. **Questions and answers for a dataset** turns the note into examples to teach a model.
- **Contents.** A note with two or more headings lists them beside it on a wide window. Press one to go there.
- **Full width.** In the note's menu, for wide tables.
- **Two windows** on one note both keep what is written in them.

### All your notes in one list

**Notes › All notes** lists every note. Press **Name**, **Changed** or **Made** to sort. Narrow it to a tag, a collection, the starred
ones or the app they came from. Tick several to star, tag or move them, add them to a collection, or throw them away. **Undo** brings
those back.

### Ask AI about words you picked

Select some words and press **Ask AI**. Put them right, make them shorter, longer or plainer, translate them, list the to-dos in
them, or say what you want: "make it a table". You read the answer first. **Replace** puts it over your words, **Put it under** keeps
both. **/** then **Go on writing** carries on from what's above.

**To-dos in it** finds the lines that leave something to do and lists them in your own words. It never writes one of its own.

Everything else the AI writes is compared with your words, sentence by sentence:

- When you ask for your own words again (shorter, a summary, key points, plainer), a sentence that mixes things up or adds a
  name, a number or a day gives way to your own sentence. The answer says how many did.
- When you ask for more (**Explain**, **Go on writing**, your own question), what isn't in your words is listed under the answer. In the
  note it's marked *(the AI’s)*, so you can tell later.
- **Longer** says so when it could only get longer by making things up.

It catches most slips, not all of them: a word used for another can get through. Read an answer before you send it to somebody.

Small models on this computer put English right and summarise it. The rest is done by the model picked in **Settings › AI**, which is on
this computer unless you chose another.

### Move words to a page of their own

Select whole lines and press the page at the end of the bar over them, or **Ctrl+Shift+L** (**⌘⇧L** on a Mac). They move to a new page
inside the note, and a link stays where they were.

### Two notes side by side

In a note's menu pick **Open another beside it**, or press a link with **Alt** (**⌥**) held. You can write in both. A recording, a
document or a person opens beside a note the same way. On a narrow window it opens on its own.

### A note shown inside another

A link to a note on a line of its own has **Show it here**. It shows what that note says, and changes when the note does. **Only its name** folds
it away.

### Each note is a file you own

A note is a Markdown file in Fusion's folder, in `added/Notes/My notes`. Fusion writes the file a few seconds after you stop typing. Any other app can read it, search finds its words, and backups keep it. **Download as
Markdown** saves a copy, **Download with the pages inside** saves a zip with a folder for each note's pages, and **Print or save as PDF** is in the same menu.

The file stays readable when you [encrypt Fusion's databases](encryption.md), like your other documents.

Drawings on the canvas and the look of a table are kept in the page only. The file has the words.

### Notes from Notion, Apple Notes, Trilium or Obsidian

Notes you [brought in](notes-from-other-apps.md) are in the same list, in the same folders as before. Open one and write. The
first change you make is saved to Fusion's copy; the app you exported from is not touched.

### Rows that open as pages

In a [collection](collections.md), press **New note**, or **New note** at the bottom of a board's column. The note is a row there,
with that column's value, and opens as a page. A table in Notion works the same way.

## Knowledge editor

![A recording's notes page, with the launch plan written on it](../screenshots/brochure/notes.jpg)

Open a recording's **Notes**, the notes in the middle of a person's or topic's page, or `/notes/<thing>` (for
example `/notes/m1` for recording 1). Type and it is kept as you go ("Saved").

- Type **/** for a block: text, headings, quotes, code, lists, dividers and more.
- Drop files or pictures in to attach them; they are kept with the page.
- Paste words from a web page and its pictures come too. Fusion fetches each picture from its own site and keeps a copy
  with the page, so it stays if the site goes. A picture on your own network is left out, unless you allow that address
  in **Settings › Search and chats**.

## Your files inside a page

Type **/**, pick **From Fusion**, type a few letters and pick a file. Or type **@** and pick the file under **Show it in
the page**. It is shown where you are writing:

- **A recording or a video** plays right there. A link to a moment (`/file/12?t=90`) starts at that moment.
- **A picture** is shown.
- **A document** shows its first page. For a PDF, **Read it here** opens all of it inside the note.
- **A highlight on a PDF** shows its words or its picture, with your comments. On the PDF select **Copy link**, then paste
  it on an empty line.
- **An email or a web page** shows who or where it is from and how it starts.
- **A collection** shows the first things in it, in its own order. **A person, a topic or a tag** shows its newest files.
- **A home or a dataset** is a card that opens it.

The page keeps only a link, so nothing is copied. If you rename the file, the note shows the new name. If you take it out
of Fusion, the note says so. It works on the canvas too.

- The editor is a large piece of code, so it loads the first time you open a page.

## Visual whiteboards

![The same page as a canvas](../screenshots/brochure/notescanvas.jpg)

Switch **Page** to **Canvas** and the same page becomes an endless whiteboard (BlockSuite's edgeless mode): move
notes around, add shapes, pictures and connectors, and arrange ideas in space. Switch back any time; Fusion
remembers the view you left it in.

**New canvas** on the Notes page starts a note as a canvas. **Make from it › Mind map, on its canvas** draws the note's headings and lists
as a mind map beside the words, and changes none of them. Put frames around parts of a canvas to present them one by one.

## Change a note by asking

Ask the assistant: "Change the budget in my house note to 55 dollars", "Take the last sentence out of today's note", or "Rewrite my trip
note as a list". The note changes while you look at it. What it said before is kept, so you can go back to it. AI apps you connect can do
the same, with your permission.

A note with a drawing isn't rewritten whole, because the drawing would be lost. Ask for some of its words to change instead.

## Connected notes

- Type **@** and a few letters to link to anything Fusion knows: people, places and topics, recordings and other files,
  collections, homes, tags, workflows, datasets and days (`@tomorrow`, `@3 March`). Type **#** for files and collections
  only. Names come first, then files with those words inside them.
- **@** works the same everywhere else you write, and each thing lists what it's linked with under **Links**. See
  [Link anything with @](links.md).
- In the **Chats** box, what you tag is what gets read: "What did @Foo say in @Site visit?" is about that person and that
  recording.
- Topic and person pages put your notes beside what Fusion found: the people and places, the sources with every
  mention highlighted.

![A person's page with notes in the middle](../screenshots/brochure/persontone.jpg)

## For agents

- `GET /api/pages/<target>`: a page's state, title, words, view (`page` or `edgeless`) and `linked_from`.
- `GET /api/links?of=<ref>`: everything a thing is linked with. See [Link anything with @](links.md#for-agents).
- `GET /api/search/all?refs=m1,x2`: those files as cards, in that order.
- `GET /api/spotlight?q=<words>&for=mention`: what @ offers.
- `GET /api/my-notes`, `POST /api/my-notes` `{title, text, parent, template}`, `POST /api/my-notes/<ref>/add` `{text}`,
  `GET /api/my-notes/<ref>/markdown`: your own notes, listed, made, added to and read. The assistant has an action for each.
- `POST /api/my-notes/<ref>/words` `{find, with, every}`: some words of a note for others, within a paragraph. `{text}` writes the whole
  note anew. What it said is kept: `earlier` says `page` (the note's versions) or `file` (the file's).
- `GET /api/my-notes/all?q=&tag=&collection=&app=&starred=1&sort=changed|created|title`: every note in one list.
- `GET /api/my-notes/days?from=&to=` and `POST /api/my-notes/today` `{day}`: the daily notes, and one for any day.
- `POST /api/write` `{job, text, language, ask}`: words changed by AI. Nothing is kept. The answer's `own` lists the sentences that
  aren't in `text`, `marked` is the answer with those marked, `swapped` counts the wrong ones your own sentences took the place of, and `note` says why an answer is empty.
- `GET /api/pages/<target>/versions`: a page's older versions.
- Targets: `m<id>` a recording, `c<id>` a collection, `x<id>` a file, a graph node id, a person.

## Not yet

- Two people writing in one note at the same time on two computers. Two windows on one computer work.
- A note changed by another app while Fusion has a newer page of it: Fusion's page stays, and the file is written again.
