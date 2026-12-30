# Sync between devices

**Keep your dictionary, clipboard history and search index the same on your computers, through iCloud Drive.**

![Settings › Sync between devices: what goes, and the passphrase](../screenshots/brochure/sync.jpg)

You choose what goes, and everything is off until you do. It's locked with your passphrase before it leaves your
computer, so Apple keeps files it can't read. It works with a free Apple account, and with any other folder that an
app keeps the same on your devices.

```mermaid
flowchart LR
  A["Fusion on one computer"] -- "locked with your passphrase" --> F["iCloud Drive › Fusion Sync"]
  F --> B["Fusion on the other"]
  B -- "locked the same way" --> F
  F --> A
```

*Each computer writes only its own files, and reads the others'.*

## Turn it on

1. Open **Settings › Sync between devices**.
2. Choose a passphrase, or press **Make one**. Press **Save**.
3. Turn on **Sync with your other devices**.
4. Choose what to sync.
5. On your other computer, do the same with **the same passphrase**. **Show it** on the first one lets you read it.

macOS may ask whether Fusion may use iCloud Drive. Choose **Allow**.

## What you can sync

| Switch | What goes | What doesn't |
|---|---|---|
| Dictionary and snippets | All of them, and your edits. The newest edit of an entry wins. | |
| Clipboard history | What you copied in the last 30 days (you can change that), and pictures if you tick them. | What [the history leaves out](clipboard.md#whats-kept): forbidden apps, passwords. |
| Search index | The words of your files, with their names, places, dates and people. Tick which kinds. Email is off at first. | The files themselves. |
| Search by meaning too | The index that finds by meaning, for the files whose words you sync. | |

Each computer decides for itself: it sends, and takes in, only what's on there. The clipboard history has to be on as
well, on each one that should keep it.

Copied things and the dictionary go about once a minute, files about once an hour. **Sync now** does it all at once.
iCloud then takes its own time, often under a minute.

## Find a file that's on another computer

Search as usual. Under your own results, **On your other devices** lists what matches there. Open one to read its
words and see where the file is. To play or change it, use the computer it's on.

These files stay apart from your own: they aren't in your library, your counts or your datasets, and Chats doesn't read
them.

## Delete

- **One clip:** deleting it deletes it on every device that syncs the clipboard.
- **Clear the history:** clears this computer only.
- **A computer you no longer have:** press **Remove** beside it.
- **Everything this computer sent:** press **Turn off and remove this computer's files**.

## If something isn't there

| It says | What to do |
|---|---|
| Still on its way from iCloud | Wait. Both computers need a connection, and iCloud Drive needs free room. |
| It has another passphrase | Press **Change it** on one of them and type the other's. |
| It has another namespace open | Only the same [namespace](namespaces.md) is shared. Open it on both. |
| iCloud Drive isn't on | Turn it on in **System Settings › your name › iCloud**, or give another folder under **Where**. |

## How it's stored

In iCloud Drive, a folder called `Fusion Sync` with one folder for each device. Each has a list of what's in it and
its parts, sealed with XChaCha20-Poly1305 under a key made from your passphrase (Argon2id). Someone with the folder but
not the passphrase can see how many devices you have, how many parts, their sizes and when they changed.

Your databases are never put in iCloud: a database that iCloud changes while it's open can break. What comes from
other devices is kept in `sync/theirs.db` in Fusion's home, and isn't part of Fusion's backups. The passphrase is kept
[with your other secrets](../threat-model.md).

The iPhone and iPad app doesn't read this folder yet. It gets your dictionary, and your clipboard history if you allow
it, [from your computer](iphone.md).
