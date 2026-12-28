# To-dos

What there is to do, a line each, in one of your [projects or areas](homes.md) or on its own. Open **Library › To-dos**.

![Library › To-dos: what was said you'd do, with the home each belongs to](../screenshots/brochure/todos.jpg)

## Add one

- **On the computer:** type it in **What is there to do?**, pick a project or area if it has one, and press Enter. A
  project's or area's own page has the same box under **To-dos**.
- **On an iPhone or iPad:** open **More › To-dos**, then **Add a to-do**. A project's or area's own page has it too.
- **By voice:** say "Add a to-do to Fusion" to Siri.
- **On an Apple Watch:** open Fusion, then **Add**.
- **From a shortcut or another app:** see [Siri, Shortcuts and Apple Watch](siri-shortcuts-watch.md).
- **Ask the [assistant](assistant.md):** "Add a to-do: order the tiles, in Kitchen".

When you say or write a project's name, Fusion finds it by its name or by its **Other words for it**. If you have no
project or area called that, the to-do is added without one, and Fusion tells you.

**With no connection**, a to-do added on your phone or Watch waits there. It goes to your computer the next time the
app opens and your computer answers. It's never added twice.

## Do it

| To | Do |
|---|---|
| Tick one off | Click its box. Click again to open it |
| See what's done | Turn on **Show the ones that are done** |
| Change its words | Click the text, change it and press Enter |
| Give it a day | Pick a date beside it. The soonest come first, and **Late** shows on one whose day has passed |
| Move it | Pick another project or area beside it |
| Delete it | Press **Delete**. **Undo** brings it back |

Fusion shows the day; it doesn't remind you when the day comes.

If you delete a project, its to-dos stay, with no project. Bring the project back with **Undo** and they're in it again.

## For agents

| Call | Does |
|---|---|
| `GET /api/todos?home=&done=1` | The open to-dos, in one home if you name its number, with the done ones too if you ask |
| `POST /api/todos` | Add one: `{text, home_id? or home?, due?, uid?}`. `due` is a day, as `2027-01-31`. The same `uid` twice is one to-do |
| `PATCH /api/todos/{id}` | Change any of `text`, `home_id` or `home`, `due`, `done`, `deleted`. `{id}` is its number or its `uid` |
| `DELETE /api/todos/{id}` | Delete it. `PATCH` with `{"deleted": false}` brings it back |
