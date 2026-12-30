# Dictionary, snippets and the Mac keyboard

Your **dictionary** holds the words Fusion should know (names, places, terms) and **snippets**: longer texts you
type again and again, such as an address or a reply. Fusion types them for you in any app, with Quick Search or
with its own keyboard.

![Capture › Dictionary: words, and snippets with their shortcuts](../screenshots/brochure/dictionary.jpg)

## Add words and snippets

**Capture › Dictionary › New entry**. Choose **Word** or **Snippet**, write the text, and give it a **Shortcut** if
you like, such as `;addr`. The note is only for you: it's searched, never typed.

## Ideas from your archive

**Capture › Dictionary › Ideas** reads your archive on this computer and suggests:

- people whose voices you named;
- names that come up in several recordings;
- words you corrected transcripts to;
- lines you've written in three or more documents or emails.

**Add** puts one in your dictionary. **Skip** hides it for good. Nothing is added by itself.

## Quick Search: use it in any app

Press **Option+Space** anywhere on a Mac (or **Search…** in Fusion's menu bar menu) and type. It finds everything
[Cmd+K](getting-around.md#one-box-for-everything-cmdk) does: your dictionary, [what you copied](clipboard.md), lines of
the archive, files, people, pages, things to do, sums and dates.

| Key | What it does |
|---|---|
| Return | Inserts the text into the app you were in. What isn't a text (a file, a person, a page) opens in Fusion, and a thing to do is done there. |
| ⌘Return | Opens where it's from in Fusion. |
| ⌘S | Keeps something you copied, or a line, as a snippet. |
| Esc, or the shortcut again | Closes it, and you're back in the app you were in. |

### Choose its shortcut, or replace Spotlight

Press **Change** at the bottom of Quick Search, or choose **Search Shortcut…** in the Fusion menu. Pick one:

- **Option+Space** (**Alt+Space** on Windows and Linux): what it starts with.
- **Cmd+Space**, in place of Spotlight, on a Mac.
- **Other keys**: press the ones you want. Keys that another app has are refused, and the ones you had stay.
- **No keys**: it opens only from the menu.

macOS uses Cmd+Space for Spotlight until you turn that off, and no app can do it for you. Once you pick Cmd+Space:

1. Press **Open Keyboard Settings**.
2. Choose **Keyboard Shortcuts…**, then **Spotlight**.
3. Turn off **Show Spotlight search**, and choose **Done**.

Fusion sees it within two seconds and says so. Until then your usual keys open Quick Search. Spotlight itself stays on, in the
menu bar. To go back, pick other keys here and turn **Show Spotlight search** on again.

On Linux with Wayland (Ubuntu and Fedora as they come), apps can't take keys for themselves. In the computer's own
keyboard settings, add a shortcut that runs `fusion-desktop --search`.

The first time you insert something, macOS asks to let Fusion control your computer. Turn on **Fusion** in System
Settings › Privacy & Security › Accessibility: that's what lets it type into another app. Until then Fusion puts the
text on the clipboard, and you press ⌘V. A short line is typed; anything else is pasted, and what was on your
clipboard is put back.

On Linux and Windows, Return copies the text for you to paste.

## Fusion's keyboard for the Mac

An input method, like the ones for Japanese or Chinese, that types like your English keyboard and offers your
dictionary as you go.

1. In Fusion's menu bar menu, choose **Set Up Keyboard…**.
2. Choose **Fusion Keyboard** in the input menu, in the menu bar. If it isn't there, open System Settings › Keyboard ›
   Text Input › Edit, press **+**, choose **English**, and add **Fusion Keyboard**. If it isn't listed there either,
   log out and in once.

Then type in any app:

- the start of a word, or a shortcut, shows what matches. **Tab** types the first one; the arrows and Return, or a
  click, type another; Esc puts the list away;
- `;;` and a few words searches what you copied and your archive. Return types the line you choose.

Good to know:

- The keyboard sees what you type only while it's the one you chose, and keeps none of it. macOS turns it off in
  password fields.
- It works while Fusion is closed, from the dictionary as it was last saved. `;;` needs Fusion open.
- It uses your English (Latin) layout. For Urdu and other scripts, use Quick Search.
- A new version of Fusion updates it by itself.

## On your phone

The iPhone and iPad keyboard uses the same dictionary. Its pencil rewrites what you typed with AI:
choose the tones and templates, write your own and try them under **AI writing** on this page.
[More about the keyboard](iphone.md#use-the-keyboard).

## Where it's kept

In `dictionary.json` in Fusion's home folder, on this computer, and in the settings backup. Your templates are beside it, in `writing.json`. Each
[namespace](namespaces.md) has its own.
