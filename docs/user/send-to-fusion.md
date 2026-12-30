# Send anything to Fusion

Right-click a file, or share a page, and choose **Send to Fusion**. That's all it takes. Fusion keeps a copy, and the
original stays where it is, unchanged.

It works while Fusion is closed too: what you sent waits in Fusion's folder and is taken in when Fusion opens.

## What you can send

- Files of any kind, and folders with everything in them. Hidden files and programs are left out.
- Links to web pages. Fusion keeps the page, not just the address.
- Words you select in any app.

If Fusion already has a file, it doesn't keep it twice. It adds what you wrote to the one it has.

**Send to Fusion with a note** opens a page in Fusion first, where you can write a note, say who it's about, add tags and
put it in a collection. All of it is optional, and new names are made as you type them.

**Show in Fusion** opens a file's page: what it says, who's in it, its tags and notes.

## On a Mac

Install Fusion.app and open it once. Then:

| Where | How |
|---|---|
| Finder | Right-click a file › **Services** (or **Quick Actions**) › **Send to Fusion** |
| Any app | Select some words or a link, right-click › **Services** › **Send to Fusion** |
| Safari, Photos, Notes and other apps | The **Share** button › **Fusion** |
| Finder, with marks | Right-click a file › **Send to Fusion** or **Show in Fusion**, and a tick on every file Fusion has |

The first two work straight away. The Share menu and Finder's marks are extensions, and macOS wants you to turn those on
yourself: open **System Settings**, search for **Extensions**, and turn on **Fusion** under Sharing and under Finder.

### Without a paid Apple developer account

Fusion isn't signed with one. Here is what that means:

- The services work.
- The Share menu and Finder extensions work once you've opened Fusion.app yourself (on a downloaded copy, with **Open
  Anyway**) and turned them on.
- Finder's extension is the least dependable part of macOS here: some versions of macOS drop such extensions after an
  update. If the marks go away, turn it off and on again. The services do the same job without it.
- If you keep Fusion's home somewhere else, [moved to another drive](home-folder.md) or with `FUSION_HOME`, use the services. macOS doesn't let extensions reach a
  folder of your choosing.

## On Windows

The installed Fusion adds **Send to Fusion**, **Send to Fusion with a note** and **Show in Fusion** to a file's
right-click menu. On Windows 11 they're under **Show more options**: its short menu only takes entries from apps in a
signed package.

This hasn't been tried on a Windows computer yet.

## On Linux

The same three entries, in the file managers Fusion finds on your computer:

- **Files** (GNOME) and **Caja**: under **Scripts**.
- **Dolphin**, **Nemo** and **Thunar** (under **Send To**): in the menu itself.
- Any other: **Open With › Send to Fusion**.

## Turn the menus off or on

On Windows and Linux: **Capture › Send to Fusion › Right-click a file**, or `fusion menus off` and `fusion menus on`. On
a Mac, System Settings does it.

## From a browser

The [browser extension](browser.md) saves a page as you see it, what you selected, or one part of it.

Without it, **Capture › Sent to Fusion › From a web page** has a bookmark to drag to your bookmarks bar. Press it on any page to
send the page, with the words you've selected. On an Android phone, where Fusion is added to the home screen, Fusion is
in the browser's own Share menu.

## On an iPhone or iPad

Share › **Fusion**, in Fusion's own app. See [iPhone and iPad](iphone.md).

## From the command line

```sh
fusion send Lease.pdf --person "John Foo" --tag house --note "Renew in March"
fusion send ~/Recipes https://example.org/kitchen
pbpaste | fusion send --text - --title "Call the plumber"
fusion known Lease.pdf          # does Fusion have it? who is it about?
```

## See what you sent

**Capture › Send to Fusion** lists the last things sent and where each one is: waiting, being read, or in your library. A
link that can't be read yet is tried again. If it never answers, Fusion keeps its address.

## Where it's kept

What you send waits in `sent` in Fusion's home (`~/.config/fusion/sent`), readable only by your own account. Once it's in
your library the waiting copy is deleted. The list of people, tags and collections that the Share window offers is there
too, in `choices.json`. Nothing leaves your computer.
