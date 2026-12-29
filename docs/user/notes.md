# The knowledge workspace: notes, whiteboards and links

Fusion finds a lot on its own. The workspace is where you add what you know: notes of your own under **Notes**, and a
page on every recording, collection, person, topic and name in the graph. You write with BlockSuite, the open-source
editor AFFiNE is built on.

## Your own notes

Open **Notes** and press **New note**. Type a name and write. It is kept as you go.

- **Pages inside pages.** Type **/** and pick **New page inside**, or press **+** beside a note in the list. Drag a note
  onto another to put it inside, or between two to change the order. **Move to…** in its menu does the same.
- **Today.** **Today** opens the note for today, and makes it the first time.
- **Templates.** Start from a meeting, a project, a weekly plan, a trip and more. To make one of your own, open a note's
  menu and pick **Use as a template**. **Start each day's note with it** does that for every new day.
- **Icons and stars.** Press **Icon** above the name to pick one. A star keeps the note at the top of the list.
- **Older versions.** **History** shows how the note was, and puts a version back. Fusion keeps one as you write, at most
  every ten minutes. Putting one back keeps how the note was a moment ago.
- **Trash.** A deleted note goes to **Notes › Trash** with the pages inside it. After 30 days it is deleted for good.
  It is the same trash as in **Files**, and renaming a note's file there renames the note.
- **Details.** The project or area it belongs to, its tags, and its columns in every collection it is in. Change them there.
- **Make from it.** A summary, the key points or a proofread, by a small model on this computer. Nothing changes in the
  note until you put it there. **Questions and answers for a dataset** turns the note into examples to teach a model.
- **Two windows** on one note both keep what is written in them.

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
  in **Settings › Ask**.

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

## Connected notes

- Type **@** and a few letters to link to anything Fusion knows: people, places and topics, recordings and other files,
  collections, homes, tags, workflows, datasets and days (`@tomorrow`, `@3 March`). Type **#** for files and collections
  only. Names come first, then files with those words inside them.
- **@** works the same everywhere else you write, and each thing lists what it's linked with under **Links**. See
  [Link anything with @](links.md).
- In the **Ask** box, what you tag is what gets read: "What did @Foo say in @Site visit?" is about that person and that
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
- `GET /api/pages/<target>/versions`: a page's older versions.
- Targets: `m<id>` a recording, `c<id>` a collection, `x<id>` a file, a graph node id, a person.

## Not yet

- Two people writing in one note at the same time on two computers. Two windows on one computer work.
- A note changed by another app while Fusion has a newer page of it: Fusion's page stays, and the file is written again.
