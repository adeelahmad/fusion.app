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
*Sharpness* (200 dpi), *At most* (2,000 pages), *Shortest line*, *Scripts* (auto: Urdu and other Arabic script, Punjabi in
Gurmukhi, and the script of the document's language; see [Text in other scripts](pictures.md#text-in-other-scripts)). Documents other than PDFs have their own text: the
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

## Page layout: reading order, tables and fields

Four more nodes read *where* things are on a PDF's pages, not only the words (ADR-130). They use
[docling.rs](https://github.com/docling-project/docling.rs), docling's own Rust port, inside the app: docling's layout
model (heron, Apache-2.0), TableFormer for tables (CDLA-Permissive-2.0) and PP-OCR for scanned pages (Apache-2.0). The
models, about 310 MB, download the first time from docling.rs's release `models-v1` into `<home>/models/docling`, each
checked by size and SHA-256 (`FUSION_MODEL_DOWNLOAD=0` stops that). They run on macOS and Linux; on Windows the nodes
wait with "not on Windows yet". Documents other than PDFs keep their own headings and tables: the nodes pass them an
empty layout.

**Page layout** (`doc.layout`, extract). Each page's regions: title, headings (with their level), paragraphs, list
items, tables, pictures and captions, page headers and footers, footnotes, formulas, code, check boxes (ticked or not),
forms and key/value areas. Kept per page as the `layout` derivative (Search › Results: `node:doc.layout label:table`,
boxes shown on the page in the analysis view) and as docling's own JSON (`layout:docling`). Its `layout` output feeds
the next three. Settings: *Tables* (`model`: TableFormer, the best; `grid`: from where the words are, faster;
`off`), *Scanned pages* (`auto`: read pages and regions with no text of their own; `off`; `every`), *At most* (200
pages). The models load once and are let go when Fusion's memory limit needs the room.

**Reading order** (`doc.reading_order`, derive). The regions as one reads them: docling's order, with a table or
picture moved to where it stands (before the first region below it in its column), page headers and footers left out.
Outputs `text` (Markdown: `#` headings, `-` lists, `- [x]` check boxes, tables as Markdown tables) and `blocks`
(`[{n, label, text, page, box}]`); the Markdown is kept as `reading:markdown`.

**Tables** (`doc.tables`, extract). Each table as rows and columns, with how many heading rows it has, as CSV and
Markdown: kept as `table` derivatives (`page=00001;n=001`, with the table's box) and findable in Search › Results
(`kind:table`). Its `tables` output (`[{n, page, box, caption, label, header_rows, rows, csv, markdown}]`) goes on to
datasets or a spreadsheet.

**Fields (keys and values)** (`doc.fields`, extract). A form's or letter's fields, each with how sure it is: pairs the
layout model linked (0.9); check boxes, `yes` or `no` (0.8); `Key: value` lines, several on one line split where the
next key starts (0.7); a scan's paragraphs when there are no lines (0.6); a lone `Key:` with its value to the right or
on the next line (0.5). A key is 1 to 6 words, at most 40 characters, and doesn't end in a digit, so `10:30` and web
addresses aren't keys. Lines inside a table belong to the table. Give it *Read scanned pages*' `pages` on `ocr` to
read a scan's lines. Kept as the document's facts under `fields` (first value of each key) and as `fields`
derivatives per page (`kind:fields`). Setting: *Least sure* (0.5).

LayoutLMv3 isn't used: its weights are for non-commercial use only (CC BY-NC-SA). docling's models are permissive and
run without Python.

## The flows

- **Documents** (`document`), automatic: each new document (from a watched folder whose kinds include *document*, an
  email's attachment, an upload) gets its details, its text, OCR of the pages that have none, its parts, and (v5) its
  page layout, reading order, tables and fields. Run it by
  hand over documents you already have (Workflows › Documents › Run). Turn it off for one source in the folder's
  dialog (its flows), or for all on its page.
- **Make a searchable PDF** (`document-pdf`), by hand: text, OCR of scanned pages, then the PDF.
- **Page layout: reading order, tables and fields** (`document-layout`), by hand: text, OCR of scanned pages, page
  layout, then reading order, tables and fields side by side. Run it over documents you already have.

A watched folder takes documents only when its kinds include *document* (Watched folders › the folder › Kinds); a
folder with no kinds set takes recordings only, as before.

## For agents

Everything is reachable without the web app: `fusion flow run document <file>` (or `document-pdf`, `document-layout`),
`POST /api/flows/{id}/run`, the run's results through `/api/resources/{id}/analysis` and search
(`/api/resources/results?node=doc.ocr`), the text through the MCP server's `resource_info` and `search_results`.
