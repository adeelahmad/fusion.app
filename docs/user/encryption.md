# Lock what Fusion keeps

Fusion's databases hold your transcripts, names, notes, chats and clipboard history. You can lock them, so that nobody
reads them from the disk, a stolen computer or a copied folder without this computer's key. It's off until you turn it on.

**Locked:** every database Fusion keeps, in the format SQLCipher uses, as Signal's desktop app does. Backups, and the
catalogue snapshots in your storage, are locked as soon as backups are set up.

**Locked with the databases,** in rclone's crypt format:

- what Fusion makes from your files: video frames, thumbnails, page images, face pictures and email attachments;
- things you had Fusion make for you, and packages made to share;
- the email it archives, your calendars, what your agents did, datasets, and models you taught;
- the pictures and long texts of the clipboard history;
- messages and files from your Mattermost channels, and the tables you send to the Data page;
- your dictionary, the sites you follow, saved questions about your data, the list of important emails, labels, what
  webhooks brought in, and files you attached to a chat;
- posters, and copies of recordings and videos made for the browser;
- logs, but for the ones being written.

New ones are locked from the moment the databases are. The ones from before are locked when you delete the readable
databases. They stay locked while Fusion runs, and after a crash.

The copies of your files in the [default store](#lock-the-default-store) are locked when you turn that on.

**Things Fusion made for you open only through Fusion** then. To use one in another app, or send it, download it from its
page first: what you save is an ordinary file.

**Not locked:**

- your own recordings, photos and documents, and the transcript files beside them. They stay ordinary files that open in any
  app. Move the private ones to the [vault](#the-vault);
- your files in Fusion's own folder: what you added and your notes (`added`), what you recorded (`capture`) and what your other computers
  sent (`inbox`). So are copies of recordings fetched from a cloud drive (`remote_cache`), and recordings somebody sent in Mattermost;
- a SQLite file over 1 GB sent to the Data page;
- exports you asked for (`exports`), and what's in Label Studio and OpenRefine, which are other programs;
- a training's folder while it runs. It's locked when the training ends;
- the articles of the sites you follow, and email and calendar settings (not their passwords, which are with the other secrets);
- files attached to a chat, while Fusion's AI runs commands on them. They're locked again when it's done;
- the logs Fusion writes, until it closes. After a crash they stay readable until Fusion is opened and closed again;
- settings, flows, and models from the internet;
- names and sizes: someone with the disk sees what the files are called, and how large they are.

Passwords for sites and apps aren't kept here at all: they stay in [your own password manager](passwords.md).

To protect the rest too, also when you [move Fusion to a drive you carry](home-folder.md), turn on your system's disk
encryption (FileVault, BitLocker or LUKS).

## Lock the databases

Open **Settings › Backups**. Fusion asks for three things first, so you can't lock yourself out:

1. **Set up [backups](backups.md).** Fusion shows a recovery key once. Keep it away from this computer: on paper or in a password manager.
2. **Type the recovery key** under **Locked databases**, so it's sure you have it.
3. **Make a backup and check it.** Press **Back up now**, then **Check now**. A check counts for 30 days.

Then press **Lock the databases**. Fusion restarts, makes a locked copy of each database and compares every row before the copy
takes the old one's place. A large archive takes some minutes. It needs free space for all the databases once more, and for the
largest one again: Fusion looks before it starts, and says how much to free. If something stops it halfway, nothing is lost, and Fusion goes on when it starts next.

The readable databases stay beside the locked ones, their names ending in `.readable`. After two weeks Fusion suggests
deleting them. Until you do, someone with your disk can still read those. Deleting them also deletes the readable
[copies saved before updates](before-updates.md), and starts locking the files Fusion made before. That goes on while you work,
and carries on after a restart. The page shows how far it is.

While a step works on a locked file, a readable copy of it lies in the step's work folder. It's deleted when the step is done.

Pages and searches were as fast on a locked test archive of 4,000 documents as on a readable one. A search of a very large
archive may be slower.

[Backups](backups.md) go on as before: locking sends nothing again, and only what changed is sent. What you put back is locked
in Fusion's folder, and an ordinary file anywhere else. The backups themselves are always encrypted.

While the archive is locked, a recording played from a cloud drive isn't kept on this computer, so playing it again
fetches it again.

Each [namespace](namespaces.md) is locked on its own, with a key of its own.

Locked databases don't open in a version of Fusion older than this one.

## The key

The key is made on this computer and kept in the Keychain on a Mac, Credential Manager on Windows, or the Secret Service on
Linux. Fusion takes it from there by itself, so you don't type anything when you open Fusion. Someone using your unlocked
computer, or a program that runs as you, can still read what you can.

While Fusion runs, the key is kept in memory that isn't written to swap where the system allows it, is left out of crash
files, and is wiped when it's no longer needed. Hibernation still writes all memory to the disk: disk encryption protects that.

On a computer without a key store, the key is in Fusion's own folder, beside what it opens. Settings › Backups says so.
With Fusion closed, `fusion secrets os` moves it to the key store once there is one.

A passphrase has at least 12 characters. One set in an older Fusion goes on working. Set it again, even the same one, and it
becomes harder to guess.

If the key is lost (a new Keychain, or the home folder moved to another computer), Fusion says so and opens nothing. Give it
your recovery key, or your passphrase if you set one:

```sh
fusion encryption open
```

**With a GPG key,** copy the command next to it in Settings before you need it, or run
`fusion encryption gpg | gpg --decrypt`. It prints a recovery key.

**With the passphrase, every recovery key and this computer's key all lost, nobody can open the archive.** Fusion can't
either.

## Lock the default store

The default store is the place Fusion copies your files to, such as a cloud drive. Set up [backups](backups.md) first: that makes the key. Then open
**Settings › Storage**, choose the remote and folder under **Default store**, turn on **Lock what goes there** and press
**Save**. For a new default store it's on already.

Copies leave this computer locked, names and contents, in rclone's crypt format. They go in a folder called `locked`
inside the folder you chose. Fusion opens them by itself when it plays or shows a file.

If the store was in use before, every file is copied again, locked. The readable copies stay where they were, and Fusion
says how many there are. It deletes nothing there.

On a new computer, set up the same remote and give Fusion your recovery key, or your passphrase if you set one. The key is kept beside the
store, in `locked-keys.json`, locked by both:

```sh
fusion store open gdrive:fusion
```

Then choose the store it names as the default store.

## The vault

For a file that only Fusion should open: a scanned passport, a doctor's letter, a private recording. Lock the databases first.
Then open the file's page and press **Move to the vault**. Fusion locks it, checks the locked copy, and deletes the readable
file and its transcript files from your folder. You still find it, read it and play it in Fusion. No other app opens it.

- **Settings › Backups › Vault** lists what's in there. **Take out** puts a file back where it was, as an ordinary file.
- Copies in other places stay readable: Photos, a cloud drive, Time Machine, another computer, or a default store you
  didn't lock. Fusion doesn't copy a file in the vault to the default store.
- To transcribe a recording again, repair it or put it in a dataset, take it out first.
- Deleted files can sometimes be recovered from a disk. With FileVault, BitLocker or LUKS on, they can't be read.
- The vault is in your backups, still locked. **If every key is lost, what's in the vault is lost too.**

### A passphrase for the vault

Without one, the vault opens with Fusion: anyone who can use Fusion on this computer sees what's in it. Give it a passphrase
of its own under **Settings › Backups › Vault › Give it a passphrase**. You type your recovery key too, because it opens the
vault if you forget the passphrase.

- **Locked,** Fusion doesn't know what's in the vault: not the names, the words, the pictures or who's in them. Search, AI,
  chat apps and your phone find nothing. You see how many files are in there.
- **To open it,** press **Open the vault** and type the passphrase, or the recovery key. Everything is back as it was.
- **It locks itself** after 10 minutes without use, when the computer has slept, and when Fusion closes. **Lock it now** does
  it at once. If Fusion is stopped while it's open, it's locked when Fusion starts next.
- After five wrong passphrases, each next try waits longer, up to five minutes.
- To move a file in or out, open the vault first.

The computer doesn't keep the vault's key while it's locked. **With the passphrase and the recovery key both lost, nobody can
open the vault.**

What stays outside, even while it's locked:

- how many files are in the vault, how large they are, when they were moved in, and an ending such as `.pdf`;
- what you made from a file before: datasets, exports, packages to share, other notes that quote it, and answers in Chats;
- backups made before you gave it a passphrase, or while it was open. They're encrypted, and your backup passphrase opens them;
- traces in the search index, until Fusion writes over them. They're locked with the other databases.

### If the catalogue is lost

Each file has its own folder in Fusion's home, under `vault`. If the catalogue is ever lost, Terminal still gets them out:

```sh
fusion encryption vault                          # the folders, and what each holds
fusion encryption vault out 3f0c9a1b2d4e5f60 ~/Desktop
```

Both ask for the vault's passphrase, if it has one.

## Go back

Press **Make them readable again**, or use Terminal and then quit and open Fusion:

```sh
fusion encryption            # what's locked
fusion encryption unlock     # readable again when Fusion starts next
```

What's in the vault stays there until you take it out.

## A copy other apps can open

[Export everything](export-everything.md) copies your library in formats other apps open. That copy is readable by anyone who gets it, even while
the library is locked. Fusion says so before it starts.
