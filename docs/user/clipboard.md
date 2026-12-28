# Clipboard history

Fusion can keep what you copy, so you can find it again and use it in any app: text, links, pictures and files (their
places, not the files themselves). It's off until you turn it on, and it stays on this
computer unless you [sync it](sync.md) with your others.

![Capture › Clipboard: what was copied, with search](../screenshots/brochure/clipboard.jpg)

## Turn it on

**Capture › Clipboard**, then turn on the history. Fusion.app does the watching, so it has to be open (its menu bar
icon is enough). This works on a Mac.

## Find something again

- On the page: search any word, or choose a kind or an app. The words inside a picture are searched too.
- Anywhere: **Option+Space** opens [Quick Search](dictionary.md#quick-search-use-it-in-any-app). Before you type, it shows the
  newest things you copied. Return inserts one.
- With [Fusion's keyboard](dictionary.md#fusions-keyboard-for-the-mac): type `;;` and a few words.

**⌘S** in Quick Search keeps a clip as a snippet, so it stays when the history is cleared.

## What's kept

| Setting | What it does |
|---|---|
| Keep for (days) | Older clips are deleted. 0 keeps them for good. |
| Up to (GB) | The oldest are deleted when there's more. 0 is no limit. |
| Keep pictures too | Turn off to keep text, links and files only. |
| Leave out what looks like a password or a key | On at first. |
| Forbidden apps | Nothing you copy in these apps is read. |

Password managers mark what they copy as secret, and Fusion never keeps that, whichever app it comes from.

No AI reads the clipboard history: not Ask, not the assistant, and not apps connected over MCP.

## Delete

Delete one clip on its row, or **Clear the history** for all of it. The files are deleted, and the words are wiped
from the search index. If you [sync](sync.md) the history, a clip you delete goes from every device; clearing is for
this computer only.

## How it's stored

In the `clips` folder in Fusion's home. Texts and the search index are in one small database. Pictures and long
texts are files of their own, so deleting them gives the space back at once and a large history stays quick: with
an invented history of 520,000 clips (11 GB), searching for a word took about 2 ms.

It isn't part of Fusion's backups.
