# A document's page, and languages

Open a PDF, a scan, a Word or PowerPoint file, an email or a saved web page (from **Docs › Everything**, Search or a
person's page) and it reads like a recording's transcript, without the player. A PDF
shows its pages first: see [Highlight and comment on a PDF](#highlight-and-comment-on-a-pdf).

- **Pages** on the left (on a wide window): click one to jump to it.
- **The text** in the middle, page by page, as Fusion read it (scans by OCR). **Find** highlights a word and steps
  through it with the arrows. **Names** turns the highlighting of the names it says on or off; click a highlighted
  name to open that person's or that topic's page. **Open the file** opens the original.
- **On the right**, the same panels as a recording: **People** in it, **Mentioned** (people, places and things it
  says, with how often), its **Graph**, **Chats** about it, **Tags**, **Notes**, **Language**, the **Datasets** made from
  it, **Analysis** (what Fusion's nodes found) and **Details**.

The names a document says go into the graph by themselves, so a person mentioned only in a letter still has a page.
In a very long file, names and search by meaning cover the first four million characters (about 1,500 pages). Search by words
finds all of it.

## Highlight and comment on a PDF

A PDF opens as it looks. **Text**, at the top left, shows the words Fusion read in it instead, and Fusion remembers which
you picked.

- **Words:** select them, then pick one of the five colours or **Comment**.
- **A part of a page** (a figure, a table, a scan): hold Shift, or ⌘ on a Mac and Ctrl elsewhere, and drag round it. Or press
  **Area** and click two corners. With the keyboard, press **Area**, then use the arrow keys to move the frame, Shift and the
  arrow keys to size it, and Enter to keep it.
- **Click a highlight** to read its comments, add one, change its colour or remove it.
- **Highlights**, on the right, lists them page by page. Press one to go to it.
- **Copy link** gives an address that opens the PDF at that highlight. Paste it into a note.

The bar has the outline (when the PDF has one), the page number, zoom, **Find**, and light, warm or dark pages.

**Your PDF is never changed.** Highlights and comments are kept in Fusion's database, and Search finds the comments.

### Export or print, with them or without

**Export** and **Print** each ask which you want:

| | With highlights and comments | Without them |
|---|---|---|
| **Export** | A copy with your highlights as PDF annotations, which other PDF apps can show and change | The original file |
| **Print** | The pages with your highlights, and the comments listed after the last page | The pages alone |

Annotations that were already in a PDF are shown, but you can't change them in Fusion. A PDF locked with a password asks for
it each time you open it, and can't be exported with highlights.

## Languages

Every file and recording has a **language** (the one it's written or spoken in) and, where there are any, the
languages it was **translated into**. Fusion writes them as short standard tags: `en` English, `ur` Urdu, `ur-Latn`
Urdu in Latin script (Roman Urdu), `pa-Arab` Punjabi in Shahmukhi, `en-GB` British English, `mul` several languages.
The page says them in words.

- When the file itself or you haven't said, Fusion **finds the language on your computer** from the text (nothing is
  sent anywhere). Files read before this are caught up in the background.
- It's a guess: very short or mixed text can be wrong. A language you set yourself always wins.
- **Files › All files › Language** shows only the files in one language; `ur` includes Roman Urdu.
- Chats can read a document with `read_document`; AI assistants over MCP can also `list_files` by language and
  `list_languages`.
