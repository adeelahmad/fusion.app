# Topic and person pages

Click a topic (Teach › Topics), a person (People) or anything in the graph and it opens on one page in three parts,
so you can see everything about it and read where it comes up without leaving the page.

## Left: about it

- **About**: its name and kind (Topic, Place, Person…), other names it goes by, how many connections, sources and
  quotes it has, and when it first and last came up. A person also shows their faces, how long they talk, and buttons
  for **Their voice**, **Faces** and **With whom**.
- **People**: everyone tied to it, each with their face, how (says it, talks with, works at…) and **Play** to hear
  their voice: on a topic, the people who talk about it and the people the graph connects it to; on a person, who they
  talk with and who they're connected to. Click a name to open their page.
- **Places**: the places it's connected to and, for a person, the places they talk about. Click one to open it.
- **What's said about it**: its description, what each of its connections says about it, and the claims your
  recordings state about it. Five show; **Show all** shows the rest.
- **Connections**: the people, places and things it's connected to, grouped by how (talks with, part of, costs…), with
  how many in each group. Click a group to open it, and a name to go to that page.
- **Where it comes up**: every recording, video and document that mentions it, the most mentions first, with the
  date, length, how many people speak and the number of mentions. Ten show at a time; **Next** shows more.
- **Quotes**: the lines that mention it, newest first, with who said it, where and when. Ten at a time.

Click a source or a quote and it opens in the reader on the right.

## Middle: the page

- **Summary**: a few paragraphs written by AI from the quotes, each sentence linking the line it comes from.
  **Write a summary with AI** writes it the first time (it needs AI: Settings › AI); **Write it again** updates it.
- **Your page**: your own notes, kept as you type. Type **/** for a heading, list, table or board, **@** to link to
  anything Fusion knows or show a file here; what you link to lists this page under [**Links**](links.md). **Page** and **Canvas**
  switch between a page and an endless canvas. A person's page is the same page as before, so nothing you wrote is
  lost.
- Under it: on a topic, **Datasets about it** and **Generate dataset** at the top
  ([Topics](topics.md)); on a person, the tabs you know: where they speak, their AI profile, topics and words,
  sentiment, with whom, a map around them, voices, faces and fields.

## Right: the reader

The source you clicked, in full: each line with who says it and when (or the page, for a document). Every mention is
highlighted and the one you're on is stronger. **↑** and **↓** step from one mention to the next ("3 of 14"), **Play**
plays the recording from that moment, and **Open its page** opens the recording. **×** closes the reader; it opens on
the source with the most mentions when you come to the page.

## Fold what you don't need

- **Hide a side**: the **«** button at the top of the left side, or **»** in the reader's top bar, shrinks it to a
  thin strip and the middle page takes the room. Click the strip (or its arrow) to bring it back. On the keyboard,
  **[** hides or shows the left side and **]** the reader, whenever you aren't typing.
- **Fold a card**: click a card's heading on the left (About, People, Places…) to fold it to that heading; click
  again to open it. **Fold all** and **Open all** at the top do every card at once.
- Fusion remembers all of this for every topic and person page, so they open the way you left them. Clicking a
  source or a quote shows the reader again.

## Simple and Advanced

The page is Simple by default. Turn on **Advanced** (top right, remembered) to also see:

- the graph's own name for each kind of connection, where each connection came from, and hidden ones;
- how each quote was found: **said** (the words name it), **Fusion's reading** (AI found it), **file details**,
  **DBpedia** or **you said so**;
- its ids, its DBpedia link and how it was found;
- the claims about it marked stated, denied or uncertain;
- **Change it**: rename, change its kind, link it to DBpedia, merge it into another, connect it, hide or remove it;
- **Read it again** in the reader: Fusion reads that recording for the graph again and the marks update.

## For agents

The same page is one call: `GET /api/graph/node/{node}/dossier` (`node` is `e<id>` for a topic or thing, `v<id>` for
a person; `page` and `qpage` page the sources and quotes) and `GET /api/graph/node/{node}/reader?media_id=` (or
`resource_id=`) for a source's lines and marks. The MCP tool **get_dossier** gives the same, cut down for a model, with
quotes to cite.

## Wrong people or places

A word that isn't a name (an everyday Roman Urdu or Punjabi word, say) can be hidden from **People** or **Places**
with **⋯ › Not a person** or **Not a place**, and a wrong type fixed with **⋯ › It's a ...**. **Clean up names** at the
top cleans every name at once. See [Clean up names](clean-up-names.md).

## Its home

The **Home** picker at the top of the page files the topic or person into one of your homes (a project, an area or a
resource), or takes it out. A link beside it opens the home. See [Homes](homes.md).

## Its kind and links

The **Kind** picker beside it says what the topic or person is (a Person, a Place, an Event, or a kind of your own),
and **Links** shows and makes its typed links to other things ("John attended Launch day"). See [Kinds](kinds.md).
