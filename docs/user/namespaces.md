# Namespaces: Work, Home and more

A namespace is a separate space inside your Fusion, such as **Work** and **Home**. Each one keeps its own:

- watched folders, inboxes and other sources
- recordings, files, transcripts and the knowledge graph
- people, voices and faces
- workflows, chats, datasets and settings

Nothing in one namespace shows up in another, except when you search across them on purpose (see below). Downloaded
models are shared, so a new namespace doesn't download anything again.

Your existing Fusion is the first namespace, called **Main**. Nothing in it moves when you add others. You can rename
it, for example to "Home".

## Switching

The namespace menu sits next to **Fusion** at the top left. It shows the namespace that's open now.

- **Switch:** open the menu and pick a namespace, or press **Alt+1** to **Alt+9** (**Option+1** to **Option+9** on a
  Mac) to open the namespace in that place in the list. Fusion restarts on that namespace, which takes a few seconds,
  and the page reloads.
- **Reorder:** drag a namespace up or down the list. The order sets which key opens which namespace.
- **Make one:** type a name in the box at the bottom of the menu and press Enter. Fusion makes the namespace and
  switches to it.
- **Rename:** double-click a namespace's name.
- **Delete:** click the × beside a namespace. Its folder moves to the trash, and **Undo** in the message brings it
  back. You can't delete the namespace that's open, or Main.

Only the open namespace does work in the background. Watched folders in the other namespaces catch up when you open
them again.

## Searching across namespaces

On the **Search** page, the **Namespace** filter shows how many recordings match in each namespace. Tick more than
one to search them together. Results from another namespace carry an **In Work** (or similar) badge. Opening one
switches to that namespace first. You can't pick results from another namespace for batch actions, because those act
on the open namespace.

## For agents (MCP)

- `list_namespaces` lists the namespaces: id, name, how many recordings each holds, and which is open.
- The recordings' tools (`search_words`, `search_meaning`, `graph_find`, `graph_walk`, `recording_info`,
  `read_recording` and the others Ask has) take an optional `namespace`: an id or name searches that namespace,
  and `all` searches every one. Left out, they search the open one.
- A recording in another namespace is cited `[#work/42 @ 00:01:23]`. Passing `#work/42` as an id opens it there.
- Switching namespace is for you, not for agents: MCP only reads.

The other MCP tools (pictures, faces, search_results and so on) work on the open namespace for now.

## Command line

```sh
fusion ns                          # list them (* open now, > opens at the next start)
fusion ns new Work --use           # make one and switch to it
fusion ns use home                 # switch (the running app restarts on it)
fusion ns rename default Home      # rename one
fusion ns order work default       # put them in this order
fusion ns delete work              # move to the trash
fusion ns restore work             # bring it back
FUSION_NAMESPACE=work fusion search budget   # run any command in another namespace
```

## API

- `GET /api/namespaces`: the list, with `open`, `active` and each namespace's `recordings`.
- `POST /api/namespaces` with `{"name": "Work", "color": "#3a7bd5", "switch": true}`: make one.
- `PATCH /api/namespaces/{id}` with `{"name": ..., "color": ...}`: rename or recolour.
- `PUT /api/namespaces/order` with `{"order": ["work", "default"]}`: reorder.
- `POST /api/namespaces/{id}/use`: switch (the API restarts).
- `DELETE /api/namespaces/{id}`, then `POST /api/namespaces/{id}/restore` to undo.
- `GET /api/search?f.ns=work&f.ns=default&q=...`: search those namespaces together.

## Where things are kept

- Main is your usual Fusion folder (`~/.config/fusion`), unchanged.
- Each other namespace is a folder of its own: `~/.config/fusion/spaces/<id>/`.
- The list is `~/.config/fusion/namespaces.json`.
- A new namespace starts with Main's addresses and ports (where the app and API listen) and nothing else. Every
  other setting starts at its default, and settings you change there stay in that namespace.
- Backups back up the open namespace. Set up backups in each namespace you want backed up.
