# The copy before an update

Before a new version of Fusion changes anything, it saves a copy of its databases and settings on this computer. You
don't turn it on. If an update goes wrong, you can go back.

**In the copy:** what Fusion knows (transcripts, people, notes, workflows, chats, clipboard history's texts, costs) and
your settings.

**Not in it:** recordings, pictures, documents and other large files, the search indexes, and passwords and keys. An
update leaves those as they are. For a copy of everything, somewhere safer than this computer, set up
[backups](backups.md).

Fusion keeps the last three copies in `before-updates` in its home folder. On a Mac a copy takes almost no space at
first, because the disk shares what's the same.

## Go back

Open **Settings › Backups**. Under **Before updates**, press **Go back to this copy** beside a copy. Fusion restarts with its
databases and settings as they were then. What you did since isn't in them, so Fusion saves it as a copy first: you
can come back to it on the same page.

To use the older version of Fusion as well, go back to the copy, quit Fusion, then install that version and open it.

If Fusion doesn't open at all, use Terminal:

```sh
fusion copies              # the copies there are
fusion copies go-back 20261227T114500Z
```

## When there's no room

Fusion checks the space first. If the copy doesn't fit, Fusion doesn't start and changes nothing: it says how much to
free. Free that much and open it again. To go on without a copy:

```sh
fusion copies skip
```

If the computer stops halfway through a copy or going back, open Fusion again: it finishes.
