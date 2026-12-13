# Document nodes

Fusion reads documents on this computer, inside the app: nothing to install, nothing sent anywhere. Every node is
built (ADR-072); each is a separate node on the canvas, under **Take in › Document** (and **Make a PDF** under
**Make › Document**).

## What it reads

| Format | Files | Parts | Details read |
|---|---|---|---|
| PDF | `.pdf` | pages | title, author, subject, keywords, created, changed, producer, pages |
| Word | `.docx`, `.docm`, `.dotx` | sections (by heading) | Word's document properties, pages |
| PowerPoint | `.pptx`, `.ppsx` | slides (with speaker notes) | properties, slides |
| Excel and others | `.xlsx`, `.xlsm`, `.xlsb`, `.xls`, `.ods` | sheets (rows as tab-separated lines) | properties, sheets |
| OpenDocument | `.odt`, `.odp` | sections, slides | `meta.xml` |
| EPUB | `.epub` | chapters, in reading order | title, authors, language, date, publisher |
| Markdown | `.md` | sections | YAML front matter (title, author, date, tags, ...) |
| HTML | `.html`, `.htm` | sections | `<title>`, author, description, keywords, language, dates |
| Text, CSV | `.txt`, `.csv`, ... | one (split later) | its encoding (UTF-8, Windows-1252, Shift JIS, ...) |

Not read yet, with a message saying what to do: Word 97-2003 `.doc`, PowerPoint 97-2003 `.ppt`, `.rtf` (save as
`.docx` or `.txt`), books locked with DRM, password-locked files. Office files are read as text: their own page
layout would need Microsoft Office or LibreOffice, which Fusion doesn't run.

Limits keep a small file from using all memory: an entry of a zip (Office, OpenDocument, EPUB) unpacks to at most
256 MB and a whole file to 1 GB (more is refused as a likely zip bomb), at most 64 million characters of text and
200,000 rows a sheet are kept.

## The nodes

**Document details** (`doc.meta`, meta). The file's own details as facts: `title`, `author`, `dated`, `language`, and
under `document`: `format`, `pages` (or `slides`, `sheets`, `chapters`, `sections`), `words`, `subject`, `keywords`,
`created`, `modified` and whatever else the file says (`producer`, `publisher`, `description`, ...). Search finds them
(`title:`, `author:`).

**Document text** (`doc.text`, extract). The text page by page (slides, sheets, chapters) or heading by heading, kept
for search by words, and by meaning once **Index text by meaning** (last in the Documents flow, see
[Search by meaning](../search-by-meaning.md)) has run; a result says the page it is on. Its `pages` output lists each part with
`needs_ocr` true for a PDF page with almost no text of its own (fewer than 16 letters or digits: a scan).

**Read scanned pages (OCR)** (`doc.ocr`, extract). Draws each PDF page that has no text and reads it with the same
reader as *Read text (OCR)* (ocrs, its two models, 12 MB, downloaded on first use and checked; `FUSION_MODEL_DOWNLOAD=0`
stops that). Given *Document text*'s `pages`, it reads only the pages marked; *Every page* reads them all (a PDF whose
text layer is wrong). Each line is kept with where it is on the page, and the text is searchable by page. Settings:
*Sharpness* (200 dpi), *At most* (2,000 pages), *Shortest line*. Documents other than PDFs have their own text: the
node does nothing for them.

**Draw pages** (`doc.render`, derive). Each page as a PNG picture (`page_image`, one per page), for the picture nodes
and to look at. A PDF is drawn as it is (hayro, in the app); any other document is made into a PDF first and then
drawn. Settings: *Sharpness* (144 dpi), *Pages* (`all`, or like `1-3, 7`), *At most* (500).

**Split into parts** (`doc.split`, derive). Pieces for models, search by meaning and datasets: *auto* (pages for PDFs,
slides, sheets and books, sections for the rest), *page*, *section*, or *size* (chunks of about *Largest piece*
characters, 2,000 by default, short parts joined and *Overlap*, 200, repeated between chunks). Pieces are cut at a
paragraph, a line, a sentence or a word, in that order; each knows its page and heading. Given *Read scanned pages*'
`pages` on its `ocr` input, the scanned pages' text is used.

**Make a PDF** (`doc.to_pdf`, derive). A searchable PDF/A-3a, the archival kind, made with the owner's anytopdf: a
Word, PowerPoint, Excel, EPUB, Markdown, HTML or text file becomes tagged text pages (DejaVu Sans; set `ANYTOPDF_FONT`
to a font for scripts it lacks); a PDF becomes its pages as pictures with their text laid invisibly on top, line by
line where OCR read it (give it *Read scanned pages*' `pages` on `ocr`), so any PDF viewer can search and copy a scan.
The file is kept as the document's `pdf` derivative. Settings: *Sharpness* (150 dpi), *At most* (1,000 pages),
*Where it came from* (a last page listing where each page came from; off).

## The flows

- **Documents** (`document`), automatic: each new document (from a watched folder whose kinds include *document*, an
  email's attachment, an upload) gets its details, its text, OCR of the pages that have none, and its parts. Run it by
  hand over documents you already have (Workflows › Documents › Run). Turn it off for one source in the folder's
  dialog (its flows), or for all on its page.
- **Make a searchable PDF** (`document-pdf`), by hand: text, OCR of scanned pages, then the PDF.

A watched folder takes documents only when its kinds include *document* (Watched folders › the folder › Kinds); a
folder with no kinds set takes recordings only, as before.

## For agents

Everything is reachable without the web app: `fusion flow run document <file>` (or `document-pdf`),
`POST /api/flows/{id}/run`, the run's results through `/api/resources/{id}/analysis` and search
(`/api/resources/results?node=doc.ocr`), the text through the MCP server's `resource_info` and `search_results`.
