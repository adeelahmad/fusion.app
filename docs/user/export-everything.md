# Export everything

**Copy your whole library to a folder or a drive, in formats other apps open. What comes out doesn't need Fusion.**

**What.** One press writes your contacts, calendars, notes, email, files, transcripts and everything else to a new folder.
**Where.** **Settings › Export everything**, `fusion export-everything`, or ask the assistant. **Why.** Your things are yours: moving
out of Fusion is as easy as moving in. **How.** Pick a folder, press the button, and open `Start here.html` in what comes out.

## Export

1. Open **Settings › Export everything**.
2. Type a folder, or press a connected drive. It has to be outside Fusion's own folder and the folders Fusion watches.
3. Press **Export everything**, read the warning, and press it again.

The export gets a folder of its own, such as `Fusion export 2026-12-30`. You can leave the page and go on working. Nothing in Fusion
changes.

!!! warning "Anyone who gets the export can read it"
    Other apps can open it, so it can't be locked, even when [your library is](encryption.md). It has your email, your notes, your
    documents with their numbers, and what's in your private vault. Keep it somewhere safe and delete it when you're done with it.

If your private vault has a [passphrase of its own](encryption.md), open it first. What's in a locked vault can't be exported: the page
says so before you start, and `What's missing.csv` in the export says it again.

If it stops, because you stopped it, the computer went off or the drive was unplugged, export to the same place again. It goes on where it was. A
finished export is never written over: the next one gets a new folder.

## What comes out

| Folder | What's in it | Opens in |
|---|---|---|
| People | Contacts (`.vcf`), birthdays, relationships, email addresses | Any contacts app; a spreadsheet |
| Calendar | A file for each calendar (`.ics`) | Any calendar app |
| To-dos | Tasks (`.ics`) and a list (`.csv`) | Apps with tasks; a spreadsheet |
| Notes | Markdown, in the folders they had, with their pictures and working links | Obsidian, Notion, any text editor |
| Email | A file for each folder of each account (`.mbox`), every message whole | Thunderbird, Apple Mail |
| Documents | Whose each document is, its numbers and when it runs out | A spreadsheet |
| Files | Your files as they are, in their folders. Tags and people are in an `.xmp` file beside each | Whatever opens them now |
| Transcripts | Text (`.md`), subtitles (`.vtt`), every line with its time and speaker (`.json`), your clips as a table (`clips.csv`) | A text editor, video players |
| Photos | When, where, who and which are favourites | A spreadsheet |
| Collections | Collections, projects, tags, stars and links | A spreadsheet |
| Graph | People, places and things and how they connect | Gephi, yEd, a spreadsheet |
| Chats | Each chat (`.md`) with its pictures and files in a folder beside it, and all of them in OpenAI's chat format (`.jsonl`) | A text editor, other AI apps |
| Datasets, Models | Your examples (`.jsonl`) and the models you taught | Hugging Face tools, whisper.cpp |
| Words | Your dictionary and snippets | A spreadsheet |
| Workflows | Your workflows (`.json`) the feeds you follow (`.opml`) and the posts you starred (`.csv`) | A text editor, any feed reader |
| Tasks | The steps of each task you showed your agent, to read (`.md`) and for programs (`.json`) | A text editor |
| Databases | All of Fusion's databases, readable | Any SQLite app |

`Start here.html` lists all this, with what's missing if something couldn't be read. `checksums.sha256` lets you check that every file
arrived whole: run `sha256sum -c checksums.sha256` in the folder (`shasum -a 256 -c` on a Mac).

**Your own folders.** Files in folders Fusion watches are copied too. To save room, turn off **Copy the files in my own folders
too**: the export then says where each one is. Files only Fusion has are always copied.

**Clipboard history** is off until you turn it on, because it may have passwords you copied.

**Never in it:** passwords, keys, sign-ins, links you shared, and what's in the trash. An address that opens a private calendar isn't either.

## From the command line

```sh
fusion export-everything --to /Volumes/Drive            # asks first; --yes doesn't
fusion export-everything --to ~/Export --without email --without files
fusion export-everything --to ~/Export --with clipboard --no-own-files
fusion export-everything --parts                        # the names for --without and --with
```

It prints the new folder's path when it's done. It works while Fusion is closed.

## By asking

Say "export everything to my drive" to the [assistant](assistant.md). It asks you first every time, even in **Allow everything**.

## Not yet

- **Each [namespace](namespaces.md) is exported on its own.** Switch to the other one and export again.
- **To move Fusion itself to another computer,** use [Backups](backups.md). Fusion can't read an export back in as a whole.
- A link in a note to a person or a tag has only its words outside Fusion: there's no file for it to open.

## See also

- [Backups](backups.md)
- [What Fusion locks](encryption.md)
- [Notes from other apps](notes-from-other-apps.md), [Photos from Google](photos-from-google.md): moving in
