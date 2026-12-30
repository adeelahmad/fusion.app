# Search by meaning

Search by meaning finds passages close to what you describe, whatever words or language they use: "the email about
the late rent", "a contract that mentions penalties", "the slide with last year's sales". It covers:

- **Recordings**: their transcripts, in passages of about 45 seconds.
- **Files with text** (built 7 Dec 2026): documents' pages (PDF, Word, PowerPoint, Excel, EPUB, Markdown, text),
  emails (subject and body), and the text Fusion read from scanned pages, pictures and video frames (OCR) and
  captions.

Ask uses it when it searches (the `search_meaning` tool), and so do MCP clients through Fusion's MCP server. A file's
passage is cited as `[x12 p.3]` (file x12, page 3) or `[x12 @ 00:01:15]` (a video frame's time); `resource_info`
opens the file. A conversation narrowed to a collection or one recording searches only the recordings.

## How recordings get indexed

By themselves, when the embedding model costs nothing (the built-in one, Ollama, LM Studio): a minute after Fusion
starts and every ten minutes after that, recordings transcribed since are added to the index in use. With an AI
provider's embeddings, press **Bring it up to date** in **Settings › Search and chats › Search by meaning**.

## How files get indexed

The node **Index text by meaning** (`text.embed`, under Search on the canvas) runs last in the built-in **Documents**,
**Email** and **Video frames** flows, so every new document, email and video is indexed as it comes in. Files you
already had are caught up in the background a minute after Fusion starts. Nothing to set up.

It uses the embedding model chosen in **Settings › Search and chats** (the same one as for recordings):

- **The built-in local model**, Google's **EmbeddingGemma 2** (the default since 15 Dec 2026; 100+ languages, on
  this computer), and models served by **Ollama** or **LM Studio** cost nothing: files are indexed at once. The
  built-in model downloads once on first use (350 MB, checked against its SHA-256). The model Fusion used before,
  the multilingual MiniLM, is still built in.
- **An AI provider's embeddings** (OpenAI, OpenRouter, a custom server) may cost money, so files are not sent to it
  by themselves. Build the index in **Settings › Search and chats › Search by meaning**, or turn on **Paid embeddings too** on the
  node in your own copy of a flow.

Settings › Search and chats › Search by meaning shows how many recordings and files are indexed, and **Bring it up to date** /
**Build it all again** cover both. A file is embedded again only when its text changes.

## Everything at once: pictures, videos and sounds too

**Docs › Recordings › Everything** takes a sentence and answers from all you keep: what was said in recordings, what files
say, pictures, moments of videos, and stretches of sound. "Children playing by the sea" finds the photo, the minute of
the holiday video and the recording where someone talks about it. You can also search **with a picture** or **with a sound**, and
add words that are read together with it: a photo of the garden, and "but in winter". Or press **More like this** on
any result.

- Narrow it by kind, dates, tags or collection.
- Each kind has its own list, because closeness to a picture and closeness to a passage are not the same measure.
- Pictures, videos and sounds have to be read once by EmbeddingGemma 2: press **Read my pictures, videos and sounds**,
  or run the workflow **`meaning`**. New files are read too if you put **Index media by meaning** (`media.embed`) in your own
  workflow. The parts of the model that see and hear download the first time.
- Ask uses it by itself when it searches by meaning, AI apps have the tool `search_everything`, workflows the node
  **Search everything by meaning** (`search.everything`), and programs `GET /api/search/everything?q=`, or `POST` with `image`, `sound` (a WAV file) and `text`.

## Indexes, one per model

Vectors made by two models can't be compared, so each embedding model keeps its own **index**, side by side. Changing
the model never throws the old index away. **Settings › Search and chats › Search by meaning › Indexes** lists them, with how many
recordings, files and passages each holds:

- **In use** marks the index search uses: EmbeddingGemma 2 unless you pick another.
- **Use for search** switches search to another index at once (it sets the embedding model in your settings).
- **Add an index with** and **Add and build** make an index with another built-in model, in the background. For a large library,
  EmbeddingGemma 2 also comes with 512 or 256 numbers a passage: less room on disk and a little less exact. EmbeddingGemma
  300M is quicker and reads text only.
- The remove button throws an index away. The one in use can't be removed; pick another first.

In the background, a minute after Fusion starts and every ten minutes, every index whose model costs nothing is
brought up to date with new and changed files. The index in use also gets every recording it hasn't, so after the
switch to EmbeddingGemma 2 your recordings come back in search without building anything. To stop keeping an old index up to
date, remove it.

MCP clients and Chats can search any kept index: `search_meaning` takes an optional `index`, the model's id, such as
`fastembed:google/embeddinggemma-2` or `fastembed:sentence-transformers/paraphrase-multilingual-MiniLM-L12-v2`.
Left out, it searches the index in use.

To use it in your own flow, put **Index text by meaning** after the nodes that find the text (Document text, Read
scanned pages, Email text, Read text (OCR), captions) and connect any of their outputs to its **After** input.

| Setting | Default | What it does |
|---|---|---|
| Paid embeddings too | off | Also embed when the model is an AI provider's, which may charge |
| Embed again even when unchanged | off | Make the file's passages again |

Its outputs: `passages` (kept for this file; 0 when it was already up to date) and `skipped` (why nothing was
embedded, or empty).

## Not yet

- Labels and spreadsheet cells are searched by words only.
