# Clipboard history

Fusion can keep what you copy, so you can find it again and use it in any app: text, links, pictures and files (their
places, not the files themselves). It's off until you turn it on, and it stays on this
computer unless you [sync it](sync.md) with your others.

![Capture › Clipboard: what was copied, with search](../screenshots/brochure/clipboard.jpg)

## Turn it on

**Capture › Clipboard**, then turn on the history. Fusion.app does the watching, on a Mac.

**Keep going while Fusion is closed** is on with it. A small part of Fusion.app starts when you log in and goes on
after you quit Fusion, so nothing you copy is missed. It loads no models. When Fusion is open again, it reads the words in the
pictures you copied meanwhile. Turn the switch off, and Fusion keeps what you copy only while it's open (its menu bar
icon is enough). Turn the history off, and that part goes away too.

macOS shows it as Fusion in System Settings › General › Login Items & Extensions. Turn it off there, and it stays off.

## Pause it

In Fusion's menu bar icon: **Pause Clipboard for 15 Minutes**, **for an Hour** or **Until I Resume**. The Clipboard page has the
same. While it's paused, the menu says **Resume Clipboard** and until when, and so does the page.

What you copy during a pause is never kept, not even once it goes on. The pause counts while Fusion is closed too. The
rest of Fusion carries on: **Pause Workers** is a separate thing, and doesn't stop the clipboard history.

In a terminal: `fusion clips pause 15`, `fusion clips pause`, `fusion clips resume`.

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

With [locked databases](encryption.md), all of it is locked: the texts and the index with the databases, the pictures and
long texts as files Fusion makes. While Fusion is closed, too.

It isn't part of Fusion's backups.
