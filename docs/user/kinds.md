# Kinds

Kinds say what each thing in your graph is: a person, an organisation, a place, an event, a project, or a kind of your
own. Homes say where a thing belongs for you; kinds say what it is. Together they are how Fusion organises your
data, just enough to keep things easier.

![Library › Kinds: people, places, things and ideas, each a kind of its own](../screenshots/brochure/kinds.jpg)

Open it from the **Library** menu: **Kinds**.

## Starting

The first time, the page offers **Add the common kinds**. It adds Person, Organisation, Place, Project, Event, Product
and Concept, and six relations (works on, member of, located in, attended, knows, part of). Kinds you already have,
such as ones you made on the Datasets page, stay as they are. Pressing it again changes nothing.

Each common kind covers one of the graph's types (Organisation covers Organization, Place covers Location), so most
things have a kind straight away without you doing anything.

## Your own kinds

- Type a name in the box at the top left and press Enter.
- On a kind's page, **Kinds of it** makes a kind inside it: a **Company** inside **Organisation**, a **Conference** inside
  **Event**. A thing of a kind inside another is also of the one above it.
- **A kind of** moves a kind under another. A kind can't sit under itself or one of its own kinds.
- **Covers the graph type** says which of the graph's types the kind stands for. Things of that type are of this kind
  unless you pick another.
- **Other words for it** and **DBpedia classes** help Fusion guess (see below). **Examples** are for you and for
  agents reading the kinds.
- **Delete** a kind: its things follow their graph type again, kinds inside it move up one level, and relations from
  or to it go from or to anything. **Undo** puts all of it back.

The kinds are the same ones the Datasets page calls the ontology's classes, so a kind made in one place shows in the
other.

## Needs a kind

**Needs a kind** lists the things in your graph that no kind covers yet (their type is "Other", or no kind covers it),
the most mentioned first. Dates and times never need a kind.

Each one may show Fusion's guess, as a button such as **It's a Place**. Guesses come from two cheap places only:

- **DBpedia**: when Fusion linked the name to DBpedia, and DBpedia says it's a Beach or a Place, it's guessed to be the
  kind whose DBpedia classes include that.
- **Its name**: a kind's name or one of its other words is a whole word in the thing's name ("Acme Pty Ltd" is an
  Organisation, "Weekly standup meeting" is an Event).

**Ask AI to guess** asks your AI model (Settings › AI) about the rest, 40 names at a time, in the background, with a
few of the words said about each one. Its guesses show as the same buttons. A name it was asked about isn't asked
again until you add or change a kind. Once a day the graph's daily review asks too.

Nothing gets a kind until you pick it. **Take every guess** takes all of them at once, with Undo.

## A thing's kind and links

Topic and person pages have a **Kind** picker at the top, beside the Home picker. Picking a kind also changes the
thing's graph type when the kind (or a kind above it) covers one: making a name a Place makes its type Location.
**Undo** puts back both.

**Links** opens how the thing links to others: "John attended Launch day", "London located in England". Pick which way,
the relation, then find the other thing by name and press **Link**. **Take away** removes a link, with Undo.

A thing with a kind can only link where its kind fits the relation: a Place can't attend an event. The message says
why.

**From the graph** in the same dialog lists links the graph already has (the relation's name or one of its other
words is the graph link's type, like "attended"), that fit the kinds and aren't links yet. **Link** makes one.

## Relations

**Relations** lists the relations, each from one kind to another (**Anything** for no limit), with how many links
use it. Add one with the row at the top (from, its name, to). Change its kinds with the pickers. Deleting a relation
takes its links with it, and Undo brings both back.

## For agents

Everything here is in the API (`/api/kinds`, `/api/kinds/needs`, `/api/kinds/of?target=`, `PUT /api/kinds/classify`,
`/api/kinds/links` (with `suggested`: links from the graph), `POST /api/kinds/ai` for AI guesses as a background
job, and the rest in ADR-098 and ADR-099). The MCP server has two read-only tools: `list_kinds` (the kinds,
relations and how many things need a kind) and `get_kind` (what one thing is, and its links).
