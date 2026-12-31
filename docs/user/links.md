# Link anything with @

Type **@** and a few letters wherever you write, and pick what you mean. That's all there is to it.

## What @ finds

People, places and topics, recordings, pictures, documents and other files, collections, projects and areas, tags,
workflows, datasets, days (`@tomorrow`, `@3 March`), to-dos, birthdays, folders, emails and chats. With nothing typed after
it, @ shows what you opened lately. Names come first, then files with those words inside them.

Pick with the arrow keys and Enter, or click. **Esc** leaves the @ as you typed it. If what you want isn't there yet,
pick **New to-do**, **New event** or **New note** at the end of the list, and it's made and linked.

## Where it works

- Pages of notes, notes on a recording, and comments on documents
- To-dos
- What you write about a project, an area or a collection
- Notes on someone's documents, and in **Catch up**
- Notes on a person, place or topic in the graph
- **Chats**, where what you tag is what gets read
- An email, while you write it
- The search box: `@Foo` goes straight to Foo's page

An email you send never has these links in it: the person you write to sees the name. The one kept in Fusion
still shows under **Links** on what you tagged.

## Links go both ways

Mention Foo in a to-do, and Foo's page lists the to-do under **Links**, with the words around the mention. You write it
once. A file, a person, a collection, a project, a tag, a day, a dataset and a to-do each have **Links** on their page.
A recording has it with its details.

To link two things without writing about them, open either one, go to **Links** and type a name. **Unlink** takes it off
again, and **Undo** puts it back. A link that comes from something you wrote goes when you change the words.

When you rename something, what you wrote keeps the name it had, and the link still opens it. When you merge two
people, what linked to either one leads to the one who stays; **Unmerge** puts it back.

## For agents

| Call | Does |
|---|---|
| `GET /api/links?of=<ref>` | Everything a thing is linked with: `ref`, `kind`, `name`, `href`, where it was written (`what`) and the words (`said`). `mine` says it was linked by hand |
| `POST /api/links` | Link two things: `{"a": "v5", "b": "todo:4"}`. Twice is one link |
| `DELETE /api/links?a=&b=` | Take off a link made by hand |
| `GET /api/spotlight?q=<words>&for=mention` | What @ offers |

A reference is a letter and a number, or a word and what follows it: `m12` a recording, `x12` another file, `v5` a
person, `e9` something in the graph, `c3` a collection, `h2` a project or area, `d1` a dataset, `tag:garden`,
`flow:<id>`, `day:2027-03-03`, `todo:4`, `date:7` a birthday, `mail:8` an email that isn't filed, `folder:2`.

In text, a mention is a Markdown link: `[@Foo](/graph/node/v5)`.

## Not yet

- A page of notes that mentions someone you merged keeps the old number until the page is next edited. The link still
  opens the right person.
- Custom fields and the note on something you send have no @ yet.
