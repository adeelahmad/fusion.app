# Homes

Homes say where things belong for you. Fusion borrows the PARA way of organising (projects, areas, resources,
archive) and keeps it small: organise just enough to keep things easier.

![Library › Homes: projects and areas, with what belongs to each](../screenshots/brochure/homes.jpg)

Open it from the **Library** menu: **Homes**.

A home is where a thing belongs, so each thing has one. To put things side by side, in as many sets as you like, use a
[collection](collections.md).

## The three kinds of home

| Kind | What it is | Example |
|---|---|---|
| **Project** | Something you finish. It has a status (active, paused, done) and asks for a look every few days. | Train a Punjabi Whisper model |
| **Area** | A part of your life or work you keep up, with no end. | Family, Work, Health |
| **Resource** | A subject you collect things about. | Recipes, Papers on speech models |

Homes can sit inside each other: a project inside an area, a resource inside a project. A home holds nothing of its
own. Its page shows what you filed into it.

**Archive** a home when you're done with it: it and everything in it leave the default views, and **Show archived**
brings them back. Archived homes never guess where things go.

## Making homes

- Type a name in the box at the top left, pick the kind and press Enter.
- On a home's page, **Homes in it** makes a home inside it.
- If you marked topics as project, area or resource on the Datasets › Topics page, or the graph found projects,
  the Homes page offers **Make these homes**. Each becomes a home of the same name, with its topic filed in it.
  Pressing it again changes nothing.

## Filing things

You file **topics** (the people-free things of the graph: places, events, projects, ideas), **people**,
**datasets** and **collections**. Each thing has one home.

- **Needs a home** lists everything with no home yet, the most mentioned first. Pick a home beside each one.
  When Fusion has a guess, it shows **Put in …** and why. It guesses only from cheap clues: the home's name or its
  **Other words for it** is in the thing's name, or the thing is linked in the graph to something already filed.
  **Put every guess in its home** files all the guesses on the page at once.
- **Ask AI to guess** asks your AI model (Settings › AI) about the things no cheap clue covers, 40 at a time, in the
  background (it shows under Jobs, top right). Its guesses show as **Put in …** buttons like the others, with the
  model's reason. A thing it was asked about isn't asked again until you add or change a home. Nothing is filed until
  you press the button.
- On a **topic, person or graph page**, the **Home** picker at the top files it.
- On a home's page, **Move to** moves a filed thing to another home, or **No home** takes it out.

Every filing shows a toast with **Undo**.

### Recordings and files follow their topics

You don't file recordings one by one. A recording belongs to the home of the topics it mentions most. A home's page
lists **Recordings about it** (the most mentions first) and the **People heard in them**. A recording you file by
hand stays where you put it.

## To-dos

A home's page has its own **To-dos**: what there is to do for that project or area. All of them together are in
**Library › To-dos**. See [To-dos](todos.md).

## Review

A project asks for a look every 7 days (change it on its page: **Look again every (days)**). **Review** lists the
projects due now. Press **Looked at it**, **It's done** or **Archive**. Done and archived projects never ask.

## Deleting a home

**Delete** on a home's page removes it. What was filed in it goes back to Needs a home, and the homes inside it move
up one level. The toast's **Undo** puts it all back.

## For agents

Everything on the page works through the API:

| Call | What it does |
|---|---|
| `GET /api/homes` | Every home with how much is filed in it, how many things need a home, how many projects are due |
| `POST /api/homes` | Make a home: `{kind, name, parent_id?, status?, review_every_days?, aliases?, note?}` |
| `GET /api/homes/{id}` | A home's page: where it sits, its homes, what's filed, recordings, people |
| `PATCH /api/homes/{id}` | Change any of the fields above, or `archived` |
| `DELETE /api/homes/{id}` | Delete it; send the answer to `POST /api/homes/restore` to undo |
| `POST /api/homes/{id}/reviewed` | Mark a project looked at |
| `GET /api/homes/needs?kind=&limit=&offset=` | Things with no home, with guesses (`kind`: e, t, g, v, d or c) |
| `PUT /api/homes/file` | `{targets: ["e7", "v3"], home_id}` files them; `home_id: null` takes them out |
| `GET /api/homes/of?target=m12` | A thing's home, and whether it was filed or comes from its topics |
| `POST /api/homes/seed` | Make homes from marked topics and the graph's projects |
| `POST /api/homes/suggestions` | File every guess |
| `POST /api/homes/ai` | Ask the AI model for guesses, as a background job: answers `{job}` (400 when AI isn't set up) |

Things are named the way Fusion names them everywhere: `e7` a graph thing, `t9` an ontology topic, `g3` a group,
`v3` a person, `d4` a dataset, `c2` a collection, `m12` a recording, `x45` a file, `f:<id>` a workflow.

The MCP server has two read-only tools: `list_homes` and `get_home`.

## Every day, by itself

Once a day, when the graph's daily review runs (Settings › AI, with AI set up), Fusion also asks the AI model for up
to five batches of home and kind guesses. They wait in **Needs a home** and **Needs a kind** for you; nothing is filed.

## The day page

**Library › Days** shows one day: what was recorded, the files from it (documents, emails, pictures), each with its
home, the people heard that day, what was filed and the notes written. **Back** and **Next** go to the nearest day
with something in it. See [the day page](day.md).

## Coming later

These parts of the design aren't built yet: guesses from meaning (embeddings), goals, and buttons on a home that run
a workflow.
