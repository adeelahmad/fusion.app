# The knowledge workspace: notes, whiteboards and links

Fusion finds a lot on its own. The workspace is where you add what you know. Every recording, collection, person,
topic and name in the graph has a page you write on, using BlockSuite, the open-source editor AFFiNE is built on.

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
- **@** works the same in comments on highlights, in notes on a recording and in the **Ask** box. In Ask, what you tag is
  what gets read: "What did @Foo say in @Site visit?" is about that person and that recording.
- Each thing lists what mentions it under **Mentioned in**: pages of notes and comments. People, topics, files,
  collections, homes, tags, days and datasets all have it.
- Topic and person pages put your notes beside what Fusion found: the people and places, the sources with every
  mention highlighted.

![A person's page with notes in the middle](../screenshots/brochure/persontone.jpg)

## For agents

- `GET /api/pages/<target>`: a page's state, title, words, view (`page` or `edgeless`) and `linked_from`.
- `GET /api/refs?to=<ref>`: every page of notes and every comment that mentions a thing.
- `GET /api/search/all?refs=m1,x2`: those files as cards, in that order.
- `GET /api/spotlight?q=<words>&for=mention`: what @ offers.
- Targets: `m<id>` a recording, `c<id>` a collection, `x<id>` a file, a graph node id, a person.

## Not yet

- Your notes aren't sent to the MCP server's tools yet, and there are no write tools for assistants.
