# Lock what Fusion keeps

Fusion's databases hold your transcripts, names, notes, chats and clipboard history. You can lock them, so that nobody
reads them from the disk, a stolen computer or a copied folder without this computer's key. It's off until you turn it on.

**Locked:** every database Fusion keeps, in the format SQLCipher uses, as Signal's desktop app does. Backups, and the
catalogue snapshots in your storage, are locked as soon as backups are set up.

**Locked with the databases,** in rclone's crypt format:

- what Fusion makes from your files: video frames, thumbnails, page images, face pictures and email attachments;
- things you had Fusion make for you, and packages made to share;
- the email it archives, your calendars, datasets, and models you taught;
- the pictures and long texts of the clipboard history;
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
- copies of your own recordings that Fusion fetched from a cloud drive (`remote_cache`) or took in for you (`inbox`, `added`, `capture`, `data`);
- exports you asked for (`exports`), and what's in Label Studio and OpenRefine, which are other programs;
- a training's folder while it runs. It's locked when the training ends;
- the logs Fusion writes, until it closes. After a crash they stay readable until Fusion is opened and closed again;
- settings, flows, and models from the internet;
- names and sizes: someone with the disk sees what the files are called, and how large they are.

To protect the rest too, also when you [move Fusion to a drive you carry](home-folder.md), turn on your system's disk
encryption (FileVault, BitLocker or LUKS).

## Lock the databases

Open **Settings › Backups**. Fusion asks for three things first, so you can't lock yourself out:

1. **Set up [backups](backups.md).** Fusion shows a recovery key once. Keep it away from this computer: on paper or in a password manager.
2. **Type the recovery key** under **Locked databases**, so it's sure you have it.
3. **Make a backup and check it.** Press **Back up now**, then **Check now**. A check counts for 30 days.

Then press **Lock the databases**. Fusion restarts, makes a locked copy of each database and compares every row before the copy
takes the old one's place. A large archive takes some minutes and needs free space of about twice its largest
database. If something stops it halfway, nothing is lost, and Fusion goes on when it starts next.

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

Each file has its own folder in Fusion's home, under `vault`. If the catalogue is ever lost, Terminal still gets them out:

```sh
fusion encryption vault                          # the folders, and what each holds
fusion encryption vault out 3f0c9a1b2d4e5f60 ~/Desktop
```

## Go back

Press **Make them readable again**, or use Terminal and then quit and open Fusion:

```sh
fusion encryption            # what's locked
fusion encryption unlock     # readable again when Fusion starts next
```

What's in the vault stays there until you take it out.
