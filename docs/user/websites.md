# Follow websites and podcasts

**Capture › Follow a website or podcast**: paste a site's address and Fusion finds its feed, or paste the feed's own.
From then on new articles come into your library as web pages and new episodes as recordings, and everything Fusion
does with your own files happens to them: search, names, topics, transcripts, Ask.

- **What comes first.** The five newest entries, or as many as you pick. After that, whatever is new.
- **How often.** Every hour, or as you set it for each site. **Look now** looks at once.
- **Articles** are kept as pages you can open without the web. When a feed gives only the first lines, Fusion fetches
  the page itself.
- **Podcast episodes** are downloaded and transcribed, up to 400 MB each. Turn that off for a site to keep only its
  show notes.
- **Bring your list.** Import an OPML file, which every feed reader and podcast app can export.
- **Turn off** keeps a site without looking at it. **Stop following** keeps what already came in.

Nothing about you is sent: Fusion asks each site for its feed as any browser would. An address on your own network is
refused, so a feed can't be used to read what's there.

## Chats, archives and other files

Drop any of these on **Capture**:

| File | What comes of it |
|---|---|
| WhatsApp's exported chat (`.txt`, or the `.zip` with its pictures) | The conversation, a part for each day, who wrote what |
| Telegram's `result.json` | The same |
| `.zip`, `.tar`, `.tar.gz`, `.gz` | Each file inside on its own, as if you'd added it. The archive stays as it is |
| `.mhtml`, `.webarchive`, `.html` | A web page, with the address it was saved from |
| `.doc`, `.ppt`, `.rtf`, `.xps`, `.vsdx` | A document with its text. Older Word and PowerPoint files don't need Office |
| A PDF with files inside | The files come in beside the PDF |

An archive gives up to 5,000 files and 20 GB; more than that is left in it, and the workflow's **Split an archive** node can
set other limits. Files with a password stay closed.

A spreadsheet, CSV or JSON file can also be read as records, a row at a time, for workflows and datasets: the
**Rows as records** node, and **Datasets › a dataset › Make more › From a table**.
