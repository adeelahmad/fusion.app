# Save pages from your browser

The **Save to Fusion** extension saves what you're reading: the whole page, what you selected, or one part of it. It
saves the page as you see it, so it works on pages you're signed in to.

## Add it

1. In Fusion, open **Capture › Browser**, choose your browser and press **Get the extension**. Fusion makes a folder with
   the extension in it and shows it to you.
2. In Chrome, Edge, Brave or another browser like them, go to `chrome://extensions`, turn on **Developer mode**, press **Load
   unpacked** and choose the folder. In Firefox, go to `about:debugging#/runtime/this-firefox`, press **Load Temporary
   Add-on** and choose `manifest.json` in the folder.
3. Press the Fusion button beside the address box, then **Open Fusion**. Fusion shows the same code as the extension.
   Press **Allow**.

The extension isn't in the browsers' own shops yet, which is why it's added by hand. Firefox forgets one added this way when
it closes. After Fusion is updated, press the round arrow on the extension's card in `chrome://extensions` to use its new files.

In Safari, use **Share › Fusion** instead: see [Send to Fusion from any app](send-to-fusion.md).

## Save something

| To save | Do this |
|---|---|
| The page | Press the Fusion button, add a note, people, tags or a collection if you want, and press **Save** |
| What you selected | The same: what's selected is chosen already |
| One part of the page | Choose **A part I pick**, then click the part. ↑ takes in more, ↓ less, Esc stops |
| A link or a picture | Right-click it and choose **Save this link** or **Save this picture** |
| At once, without the window | `Alt+Shift+S` for the page or the selection, `Alt+Shift+P` to pick a part |

A PDF open in the browser is saved as the file. What you save is under **Capture › Sent to Fusion**, and in your library
once it's been read.

Scripts, menus, adverts beside the text, forms and anything typed into them are left out. Pictures stay links to the site, so
they show only while the site has them.

If Fusion is closed, what you save waits in the browser, and the button shows how many. They're sent when Fusion opens.

## What it can do

It can add things to Fusion, and read the names of your people, tags and collections so it can offer them. It can't open or
search your library. It reads a page only when you press its button, a shortcut or its right-click menu.

It reaches Fusion on the same computer, and nothing else. Each browser is connected to the namespace that was open when you
allowed it.

To stop one, open **Capture › Browser** and press **Remove** beside it.

## If it doesn't work

- **Fusion isn't open:** open Fusion, then press **Try again**. If Fusion's own page has another address than
  `http://127.0.0.1:8765`, type it under **Fusion is at another address**.
- **This page can't be read by an extension:** browsers keep extensions out of their own pages and their extension shops.
- **It saves to another namespace:** open that namespace in Fusion, or remove the browser there and connect it here.
