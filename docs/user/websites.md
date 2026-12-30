# Websites, chats and archives

To follow a blog, a news site or a podcast, see [Feeds](feeds.md).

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

Mattermost needs no export: [connect it](mattermost.md) and its channels come in by themselves.

An archive gives up to 5,000 files and 20 GB; more than that is left in it, and the workflow's **Split an archive** node can
set other limits. Files with a password stay closed.

A spreadsheet, CSV or JSON file can also be read as records, a row at a time, for workflows and datasets: the
**Rows as records** node, and **Datasets › a dataset › Make more › From a table**.
