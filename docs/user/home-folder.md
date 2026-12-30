# Where Fusion keeps everything

Fusion keeps its own things in one folder: its databases, settings, models, email and the files it makes. It's
`~/.config/fusion` unless you choose another. Your recordings, photos and documents stay in your own folders.

You can move Fusion's folder to another drive, and set the most room it may take. Both are in **Settings › Storage › Place and size limit**.
To see what takes the room and free some, read [Free up space](storage.md).

## Move it

1. [Back up](backups.md) first.
2. Under **Where Fusion keeps everything**, press a drive, or type an empty or new folder and press **Check this folder**.
   Fusion says how much it copies and how much room there is. Nothing has moved yet.
3. Press **Move it**. Go on working while it copies.
4. When everything is copied and nothing is being transcribed, Fusion restarts by itself, copies its databases and
   switches.

Fusion compares every file it copied with the old one before it switches. If the computer stops or the drive comes loose
halfway, the old folder is still the one in use: open **Place and size limit** and press **Go on**, or **Stop the move**.

The old folder stays, renamed, until you press **Delete the old folder**. On the same drive nothing is copied: the folder is
only renamed.

The old address keeps working. It becomes a link to the new place, so backups, phones and scripts find
everything as before. The next [backup](backups.md) sends only what changed.

If the folder you choose has other things in it, Fusion makes a folder called `Fusion` in it.

**It can't go** inside itself or an old Fusion folder, on a network drive, in a folder that a cloud drive syncs, or on a
drive formatted as FAT or exFAT. Those can damage a database. Format an external drive as APFS on a Mac, NTFS on Windows or
ext4 on Linux.

## When the drive isn't connected

Fusion says which drive it needs and waits. It never starts with an empty library. Connect the drive and it goes on, even if
the drive has another name now.

If you unplug the drive while Fusion is open, Fusion stops using it and waits. What you did in the last second or two may be lost, so
quit Fusion before you take the drive out.

If the folder is somewhere else now, say where:

```sh
fusion home use "/Volumes/New drive/Fusion"
```

## Someone else with the drive

A drive that's easy to carry is easy to lose. Anyone who has it can read what isn't locked. [Lock what Fusion
keeps](encryption.md) (its files' names and sizes still show), or encrypt the drive with your system: Disk Utility on a Mac, BitLocker on Windows, LUKS on Linux.

## Limit how much it takes

Under **Size limit**, type the most Fusion may take, in GB, and press **Save limit**.
Everything counts: databases, models, email, copies.

At the limit, Fusion:

1. deletes what it can make or fetch again: working copies, and files fetched from your stores;
2. moves older files it made to your [default store](guide.md), if you set one;
3. stops taking in new recordings, email and files, and says so.

It never deletes anything of yours to make room. New email waits in your mailbox, a phone keeps what it recorded, and a
recording that has started is never cut short, so Fusion can go a little over the limit. Copies made before an update aren't stopped either.

**Local storage**, under **Storage › Drives and cloud stores**, is a second limit on only the files Fusion fetches and makes.

The old folder of a move isn't counted.

## In Terminal

```sh
fusion home                                  # where it is, how large, how far a move is
fusion home move "/Volumes/My drive/Fusion"
fusion home back                             # to its usual place
fusion home go-on                            # a move that stopped
fusion home stop
fusion home forget-old                       # the old folders; name one to delete it
```
