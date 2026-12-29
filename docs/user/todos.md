# To-dos

What there is to do, a line each: the to-dos you add, the checkboxes in your [notes](guide.md#pages-of-notes), and what
you kept from calls and email. Open **Library › To-dos**. The first few are on **Home** too, under the search box.

![Library › To-dos: what was said you'd do, with the home each belongs to](../screenshots/brochure/todos.jpg)

## Add one

- **On the computer:** type it in **What is there to do?**, pick a project or area if it has one, and press Enter. A
  project's or area's own page has the same box under **To-dos**.
- **On an iPhone or iPad:** open **More › To-dos**, then **Add a to-do**. A project's or area's own page has it too.
- **By voice:** say "Add a to-do to Fusion" to Siri.
- **On an Apple Watch:** open Fusion, then **Add**. The Watch face can have a button for it.
- **From a shortcut or another app:** see [Siri, Shortcuts and Apple Watch](siri-shortcuts-watch.md).
- **Ask the [assistant](assistant.md):** "Add a to-do: order the tiles, in Kitchen".

When you say or write a project's name, Fusion finds it by its name or by its **Other words for it**. If you have no
project or area called that, the to-do is added without one, and Fusion tells you.

**With no connection**, a to-do added on your phone or Watch waits there. It goes to your computer the next time the
app opens and your computer answers. It's never added twice.

## Collected for you

| From | What's there |
|---|---|
| Your notes | Every checkbox in a page of notes: type `[]` and a space, or `/` and **To-do list**. They're on the list at once |
| Calls and recordings | What you said you'd do, found by [Catch up](catch-up.md). It's a suggestion until you add it |
| Email | What someone you know asks of you, and what you promise in an email of your own, in the last 45 days. A suggestion too |

Each line says where it's from. Click that to open the note, the email or the recording; press play to hear the moment.

A suggestion waits under **Should these be on your list?** Press **Add** to put it on the list, or **Not a to-do** to
put it away for good. **Undo** takes either back.

Tick a line off in either place and it's ticked in both: a box you tick on Home is ticked in the note, even while the
note is open, and a promise is ticked in Catch up.

Finding them is free. It's done with rules, on your computer; no AI reads your email or calls for it. It needs to know
which voice is yours: open **People › Catch up** and pick your name once. Email counts when the sender is linked to
someone in People, and not when it went to more than four people. Rules miss things said in unusual ways.

**With more than one [namespace](namespaces.md)**, each has its own list. Home and To-dos show the one that's open.

On the iPhone, iPad, Apple Watch and in Siri, you see the to-dos you added, not yet the ones collected.

## Do it

| To | Do |
|---|---|
| Tick one off | Click its box. Click again to open it |
| See what's done | Turn on **Show the ones that are done** |
| Change its words | Click the text, change it and press Enter |
| Link it to something | Type **@** in it and pick a person, a file, a day or [anything else](links.md) |
| Give it a day | Pick a date beside it. The soonest come first, and **Late** shows on one whose day has passed |
| Move it | Pick another project or area beside it |
| Delete it | Press **Delete**. **Undo** brings it back |

Lines from notes, calls and email can be ticked off here. To change their words, open where they're from.

On an iPhone or iPad, Fusion can tell you at 9:00 on the day: open **More › Set up** and turn on **Tell me what waits and
what's due**. A to-do reaches the device when the app or iOS looks for what's new. On the computer there's no reminder.

If you delete a project, its to-dos stay, with no project. Bring the project back with **Undo** and they're in it again.

## For agents

| Call | Does |
|---|---|
| `GET /api/todos?home=&done=1` | The open to-dos, in one home if you name its number, with the done ones too if you ask |
| `GET /api/todos/{id}` | One to-do. `written` has its words with their links, when it has some |
| `POST /api/todos` | Add one: `{text, home_id? or home?, due?, uid?}`. `due` is a day, as `2027-01-31`. The same `uid` twice is one to-do |
| `PATCH /api/todos/{id}` | Change any of `text`, `home_id` or `home`, `due`, `done`, `deleted`. `{id}` is its number or its `uid` |
| `DELETE /api/todos/{id}` | Delete it. `PATCH` with `{"deleted": false}` brings it back |
| `GET /api/todos/all?done=1` | Everything there is to do in the open namespace (`todos`), what may be (`suggested`), and where each is from |
| `PATCH /api/todos/found/{ref}` | One of `{"done": true}`, `{"keep": true}` (add a suggestion) or `{"no": true}` (put it away). `false` takes it back. `{ref}` is the line's `ref` |
| `POST /api/todos/look` | Look through email that wasn't yet looked through |
