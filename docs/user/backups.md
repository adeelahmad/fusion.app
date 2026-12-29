# Backups

Pick a place once. Fusion then backs up by itself, sends only what changed, goes on after an interruption, and checks
that the backups can be put back.

![Settings › Backups: a drive with a finished, checked backup](../screenshots/brochure/backups.jpg)

## Turn them on

1. Plug in a drive, or set up a cloud drive in **Storage**.
2. Open **Settings › Backups**. Fusion lists the drives and cloud drives it can use.
3. Press **Back up here**.
4. Fusion shows your **recovery key**. Copy it or save it as a file, and keep it away from this computer: in a password
   manager, or printed. Fusion shows it once.

The first backup starts straight away. After that Fusion backs up every day while it's open, and catches up if the
computer was asleep. For another folder, press **Pick a folder or remote**.

If a drive is too small for your recordings, Fusion says so and backs up everything else.

## What's in a backup

- **The catalogue:** transcripts, people, notes, tags and search indexes.
- **Your settings:** everything else in Fusion's folder that can't be made or downloaded again, such as chats, workflows, keys, paired
  devices and models you taught.
- **Transcript files** beside your recordings.
- **Recordings and other files:** audio, video, pictures, documents and email.

Downloaded models, caches and what you copied to the clipboard aren't in it. Each [namespace](namespaces.md) has backups of its own.

Fusion encrypts everything before it leaves this computer. The company that runs your cloud drive can't read it.

## What takes the space

Each place shows **What takes space**: how much is recordings, the catalogue, transcript files and settings, and the ten
largest files under **Largest files**. It's there after the next backup. To send less, change what goes in (the pencil
beside the place), or move what you don't need out of your folders.

## Is it working?

Each place says **Last good backup** and how long ago, with one of these:

| It says | It means |
|---|---|
| **Good** | The last backup finished, and what Fusion read back was right. |
| **First backup** | The first one isn't finished. It shows how much is safe so far. |
| **Waiting** | The drive isn't connected, the cloud drive can't be reached, or Fusion is paused. Fusion goes on by itself, after a pause when you resume it. To back up during a pause, press **Back up now**. |
| **Needs you** | Something only you can fix, such as a full drive or a sign-in that ended. It says what to do. |

You can close Fusion, unplug the drive or lose the connection at any time. The next backup goes on from what was sent.
If you stop one yourself, it goes on by itself six hours later, or when you press **Back up now**.
A very large archive goes in parts, small and important things first, so a lot is safe long before it's all there.

Fusion reads back a little after every backup. Once a week it checks a larger part, going round all of it over time, and
puts some files back to a scratch folder to see that they come back right. If something at the place is damaged,
Fusion moves it aside and sends it again. **Check now** does this at once.

A file you deleted, or one on a drive that's unplugged, stays in the backups for as long as Fusion's catalogue has it.

## Put a backup back

1. Open **Settings › Backups** and go to **Put a backup back**.
2. Pick the place, and press **Show the backups**.
3. Pick a backup and what you want from it, then press **Put it back**.

Files go back where they were, or into a folder you pick. Ones that are there already stay as they are. If it stops, start it again and
it goes on. The catalogue and settings go in place when Fusion restarts; what was there is moved aside, not deleted.

### On a new computer

Install Fusion and open **Settings › Backups**. Under **Put a backup back**, pick **Somewhere else**, say where the backups
are, and type your recovery key. Fusion puts everything back and takes over from the old computer, with the same paired
devices. Don't keep using Fusion on the old one.

## The recovery key and a passphrase

The recovery key opens your backups on any computer. If you lose it, press **Get a new recovery key** while this computer
still works: the old one stops opening the backups at each place after its next backup. You can add a passphrase too;
it does the same.

Without this computer, the recovery key and the passphrase, nobody can open the backups. Fusion can't either.

## A GPG key or YubiKey

If you use GnuPG, your own key can open the backups and a [locked archive](encryption.md) too. This is a choice; keep your
recovery key all the same.

1. Run `gpg --armor --export you@example.com` in a terminal.
2. Open **Settings › Backups**, press **Add a GPG key or YubiKey** and paste what it printed.

Fusion makes a further recovery key and encrypts it to your public key. It never asks for your private key and never runs
gpg. Each place gets it with its next backup.

To open the backups on a new computer, choose the place under **Put a backup back** and press **Show the backups**. Fusion
shows your GPG key with **Copy the command**. Paste that in a terminal where the key is (gpg asks for the YubiKey's PIN),
and type what it prints as the recovery key.

**Remove** beside a key stops it opening each place after its next backup. Someone who opened a backup with it before may
still have what they read.

The key has to be able to encrypt, and must not have expired. If it expires later, what was encrypted to it still opens.

## Without Fusion

The backups are in the format of [restic](https://restic.net), a widely used free backup program. If you ever can't run
Fusion, restic opens them with your recovery key as its password. The folder is `repository`, inside your computer's folder at
the place:

```sh
restic -r "/Volumes/My drive/Fusion backups/my-mac-1a2b3c4/repository" snapshots
restic -r "/Volumes/My drive/Fusion backups/my-mac-1a2b3c4/repository" restore latest --target ~/Restored
```

Your files are inside at the same paths they had. Fusion's own are in `fusion-backup`.

## In Terminal

```sh
fusion backup                                  # how they are
fusion backup add "/Volumes/My drive/Fusion"   # a place, and the recovery key
fusion backup now
fusion backup check --full                     # read all of it back
fusion backup list
fusion backup restore --what recordings --to ~/Restored
fusion backup recovery                         # a new recovery key
fusion backup password                         # what opens them in restic
```

## Backups from before

Backups made by an older Fusion stay where they are, in the same list, and can still be put back. Fusion never deletes
them. Once you have a new backup, you can delete the folders `chunks` and `snapshots` beside `repository` yourself to
free the space.
