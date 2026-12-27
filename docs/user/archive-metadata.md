# Fusion's metadata in your archive

**What.** Every file Fusion copies to your default store carries what Fusion knows about it, written inside the copy
as XMP: its ids in Fusion, where it came from, its tags, the people in it, its homes and collections, and the
original's checksum. **Where.** Your default store (**Settings › Storage › Default store**). **Why.** The archive
stands on its own: open a copy years from now, in any photo or media app, and it still says what it was and who is
in it. **How.** Nothing to do: set a default store and Fusion writes it as it copies.

```mermaid
flowchart LR
  O["Your original (only read)"] --> S["A staging copy with Fusion's record inside"]
  C["Catalogue: ids, tags, people, homes, collections"] --> S
  S --> D["Default store"]
  S -. "a format Fusion can't write inside" .-> X["copy + copy.xmp beside it"]
```

*Your original is never changed. The copy in the archive gets the metadata.*

## What goes into each copy

| Field | What it holds |
|---|---|
| Ids | The file's id in Fusion (`x45` in Fusion's links), its 16-character uid, and the recording's id |
| Lineage | Where the original is (its path and name), the file it came out of (an attachment's message), and when Fusion copied it |
| Checksum | The original's SHA-256 and size, read while the copy was made |
| Tags | Your tags |
| People | Each person you named, and how Fusion knows they're in it: by voice, by face, or tagged |
| Homes and collections | The homes it's filed in and the collections it's in |

Photo and media apps show the familiar parts too: tags as keywords, people as "person in image", the original as
"derived from". Where the file already had its own keywords or people, those stay as they were and Fusion's copy
keeps them; Fusion's own fields hold everything Fusion knows.

## Which files get it inside

| Files | Where the metadata goes |
|---|---|
| JPEG, PNG | Inside the picture (XMP) |
| MP4, MOV, M4A | Inside the file, at the end, so the video and sound are untouched |
| WAV | Inside the file, at the end |
| MP3 | Inside its ID3 tag |
| PDF | Inside the PDF, added after the original's bytes (the original version stays readable) |
| Anything else (HEIC, Office files, text), or a file too unusual to change safely | Beside the copy, as `<name>.xmp` |

Any XMP the file already had is kept. Copy the same file again and Fusion replaces only its own part.

## What gets copied

- Every transcribed recording, as before, and its transcripts.
- Pictures, videos, sounds and documents with files of their own (not attachments or pages inside other files).
  The same file in two places is copied once.

**Settings › Storage** shows how many copies carry the metadata inside, how many beside, and any that couldn't get it.

## Good to know

- **Your originals are only read.** Fusion writes a staging copy in its home folder, sends it to the store, then
  deletes the staging copy. If there's no room for it, the original goes to the store as before, without the
  metadata, and the log says so.
- **The copy isn't byte-for-byte the original** (for the formats above). Its `fusion:originalSha256` field says what
  the original's checksum was, so you can still prove which file it came from.
- **Backups don't change.** A backup gives your files back exactly as they were, so backups keep them as they are.
- **Copies follow your changes.** When you change a file's tags, people, homes or collections, the next copier round
  writes its copy again with what Fusion knows now (a few hundred copies are compared each round, the longest
  unchecked first). A copy whose original isn't here any more keeps what it has. Copies made before this came in
  count as up to date until the next change.
- Read it with any XMP reader, for example `exiftool -XMP-fusion:all copy.jpg`.

Technical detail: [ADR-120](https://github.com/adeelahmad/fusion.app/blob/master/rust/DECISIONS.md), the namespace
`https://fusion.app.adeelahmad.net/ns/archive/1.0/` (prefix `fusion`), and the writer in `rust/xmp`.
