# The knowledge workspace: notes, whiteboards and links

Fusion finds a lot on its own. The workspace is where you add what you know. Every recording, collection, person,
topic and name in the graph has a page you write on, using BlockSuite, the open-source editor AFFiNE is built on.

## Knowledge editor

![A recording's notes page, with the launch plan written on it](../screenshots/brochure/notes.jpg)

Open a recording's **Notes**, the notes in the middle of a person's or topic's page, or `/notes/<thing>` (for
example `/notes/m1` for recording 1). Type and it is kept as you go ("Saved").

- Type **/** for a block: text, headings, quotes, code, lists, dividers and more.
- Drop files or pictures in to attach them; they are kept with the page.
- The editor is a large piece of code, so it loads the first time you open a page.

## Visual whiteboards

![The same page as a canvas](../screenshots/brochure/notescanvas.jpg)

Switch **Page** to **Canvas** and the same page becomes an endless whiteboard (BlockSuite's edgeless mode): move
notes around, add shapes, pictures and connectors, and arrange ideas in space. Switch back any time; Fusion
remembers the view you left it in.

## Connected notes

- Type **@** for people and names in the graph, **#** for recordings and collections. Picking one writes a link to
  its page.
- Each page lists **the pages that link here** under it, so a person's page shows every note that mentions them.
- Topic and person pages put your notes beside what Fusion found: the people and places, the sources with every
  mention highlighted.

![A person's page with notes in the middle](../screenshots/brochure/persontone.jpg)

## For agents

- `GET /api/pages/<target>`: a page's state, title, words, view (`page` or `edgeless`) and `linked_from`.
- Targets: `m<id>` a recording, `c<id>` a collection, `x<id>` a file, a graph node id, a person.

## Not yet

- Your notes aren't sent to the MCP server's tools yet, and there are no write tools for assistants.
