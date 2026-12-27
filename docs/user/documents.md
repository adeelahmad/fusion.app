# A document's page, and languages

Open a PDF, a scan, a Word or PowerPoint file, an email or a saved web page (from **Library › Everything**, Search or a
person's page) and it reads like a recording's transcript, without the player.

- **Pages** on the left (on a wide window): click one to jump to it.
- **The text** in the middle, page by page, as Fusion read it (scans by OCR). **Find** highlights a word and steps
  through it with the arrows. **Names** turns the highlighting of the names it says on or off; click a highlighted
  name to open that person's or that topic's page. **Open the file** opens the original.
- **On the right**, the same panels as a recording: **People** in it, **Mentioned** (people, places and things it
  says, with how often), its **Graph**, **Ask** about it, **Tags**, **Notes**, **Language**, the **Datasets** made from
  it, **Analysis** (what Fusion's nodes found) and **Details**.

The names a document says go into the graph by themselves, so a person mentioned only in a letter still has a page.

## Languages

Every file and recording has a **language** (the one it's written or spoken in) and, where there are any, the
languages it was **translated into**. Fusion writes them as short standard tags: `en` English, `ur` Urdu, `ur-Latn`
Urdu in Latin script (Roman Urdu), `pa-Arab` Punjabi in Shahmukhi, `en-GB` British English, `mul` several languages.
The page says them in words.

- When the file itself or you haven't said, Fusion **finds the language on your computer** from the text (nothing is
  sent anywhere). Files read before this are caught up in the background.
- It's a guess: very short or mixed text can be wrong. A language you set yourself always wins.
- **Files › All files › Language** shows only the files in one language; `ur` includes Roman Urdu.
- Ask can read a document with `read_document`; AI assistants over MCP can also `list_files` by language and
  `list_languages`.
