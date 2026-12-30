# Bring your notes from Notion, Trilium or Apple Notes

**Capture › Notes from other apps** brings years of notes into Fusion: folders, dates, tags, links between notes,
pictures and attached files. They become plain Markdown files of yours, which open in any editor, with or without Fusion.

Nothing changes in the app they come from.

Chats with ChatGPT, Claude or Gemini come in on the **Chats** page: see [Bring in your chats](ask.md#bring-in-your-chats-from-chatgpt-claude-and-gemini).

## What you give Fusion

| From | What to export | What it looks like |
|---|---|---|
| **Notion** | Settings › General › **Export all workspace content**, as **Markdown & CSV** (HTML works too), with subpages in folders | One or more zip files, sometimes with zips inside |
| **Trilium** | Right-click a note › **Export** › this note and all of its descendants, as **HTML in a ZIP archive** (Markdown works too) | One zip file. Old `.trilium` files work |
| **Apple Notes** | [privacy.apple.com](https://privacy.apple.com) › **Request a copy of your data** › only **iCloud Notes** | One zip file, up to a week later |
| **Apple Notes, on a Mac** | Nothing: press **Bring them from the Notes app** | |
| **Obsidian and others** | Zip the folder of Markdown or HTML files | One zip file, or the folder itself |

## Bring them over

1. Open **Capture › Notes from other apps**, on any device that opens Fusion: a phone, a tablet, another computer.
2. Press **Choose the zip files** and pick **all the parts of one export together**, still zipped. Links from one part to
   another then work.
3. Look at the numbers, and press **Bring them over**.

On the computer Fusion runs on, you can paste the path of a zip file or a folder instead. Nothing is sent then.

A Notion or Trilium zip that reaches Fusion another way is known for what it is too: dropped on the Capture page, sent from
the iPhone app, or put in a watched folder that takes archives. It's brought in as notes instead of being unpacked.

## Large exports

- **A dropped connection** costs nothing. The page waits and goes on. If you closed the page, choose the same file again:
  it goes on from where it was.
- **It works in the background.** Close the page and do something else. The list of jobs at the top shows how far it is,
  with **Stop**. After **Carry on**, a restart or a power cut, it goes on from there.
- **Room on the disk** is checked first, and 1 GB is always left free. Zips are read as they are where they can be. What
  you sent from another device is deleted once it's in.
- Reading every note for search takes longer than bringing them. They show up in search as they're read.

## What you get

Everything is in `added/Notes/` in Fusion's folder, one folder for each app, laid out as it was there. You see it under
**Notes**, in the same folders, and can write in any of it. The first change you make is saved to Fusion's copy.

| There | In Fusion |
|---|---|
| A page or a note | A Markdown file, with its dates, tags and columns at the top |
| Subpages | A folder with the same name beside it |
| Links between notes | Links between the files. The note's page also has **Linked from** |
| Pictures and attachments | Files beside the note |
| A Notion database | A collection, with its columns as facts of each file, and a table of it |
| A Trilium notebook, a folder in Apple Notes | A collection |
| Labels and tags | Tags. A Trilium label with a value is a column |
| Trilium's relations | Links, with the relation's name |
| A Trilium clone | The note once, with a link in the other places |

## Bring them again

Export again next month and give it to Fusion the same way. Only what's new or changed comes. A note you've changed in
Fusion stays as you left it, and the page says how many did. A tag you took off, or a note you took out of a collection,
stays off.

Fusion never deletes a note because it's gone from the export.

## What doesn't come

- **Notion:** comments, page history, and how a database was filtered or sorted. Notion leaves them out of its export.
- **Trilium:** notes that are encrypted come only if you unlocked them before you exported. Scripts come as text and never
  run.
- **Apple Notes:** locked notes. Unlock them first. Drawings come as pictures, where Apple gives one.
- **From the Notes app on a Mac:** also which boxes of a checklist are ticked, the addresses behind links (the words come),
  and what's in Recently Deleted. Apple's copy from privacy.apple.com is the one to pick if those matter.

Use one way or the other for Apple Notes. Nothing in the two says which notes are the same, so both would bring every note
twice.

## With a command

```sh
fusion import --look ~/Downloads/Export-*.zip    # say what's in it, and bring nothing
fusion import ~/Downloads/Export-*.zip           # bring it
fusion import --apple-notes                      # from the Notes app on this Mac
```

It ends with an error when something didn't come.

## What's not certain yet

It has been tested with invented exports, one of them over 2 GB, and not yet with a real one. Notion, Trilium and Apple
don't describe their exports in full, so a real one may hold something Fusion hasn't seen: it then says what it left out.
Asking the Notes app hasn't been run on a Mac yet. Keep the export, and your notes where they are, until you've looked.
