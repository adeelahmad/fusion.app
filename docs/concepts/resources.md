# Resources, derivatives, sources and kinds

**Every file Fusion takes in or makes is a resource, with facts about it and the things derived from it.**

**What.** A **resource** is one file (a recording, a picture, a PDF, an email) or one part of a file (a message in a
mailbox, an attachment). Each has a **kind**, **facts** (date, place, camera, title...) and **derivatives** (keyframes,
OCR text, captions, faces...).

**Where.** Resources live in the catalogue (`pytts.db` in Fusion's home folder) as the `fusion_resources` extension;
derived files live on disk under `<home>/derived/`. Code: `rust/resources/src/model.rs`, `rust/resources/src/schema.rs`
(ADR-025).

**Why.** One model for every kind of file means one search, one kind of page and one set of workflow nodes for all of
them. A recording is a resource too, so everything built for audio works for the rest.

**How.** A source brings a file in, Fusion catalogues it as a resource, and workflows read its facts and add
derivatives and text, which search and the resource's own page then show.

```mermaid
flowchart LR
  subgraph src[Sources]
    wf[Watched folder]
    mail[Email account]
    scr[Screen capture]
  end
  src --> r[Resource]
  r --> facts[Facts]
  r --> der[Derivatives]
  r --> txt[Text]
  facts --> page[Resource page]
  der --> page
  txt --> search[Search]
```

*A file enters through a source, becomes a resource, and leaves as facts, derivatives and text you can search.*

## Sources: where things come in

| Source | What it brings | Status | Page |
|---|---|---|---|
| Watched folder (on this computer) | Recordings, videos, pictures, documents, mailboxes | ✅ | [The full guide](../user/guide.md#watching-folders) |
| Watched folder on an rclone remote (`remote:path`) | The same, streamed through rclone's cache | ✅ | [The full guide](../user/guide.md#storage-remotes-a-secure-store-caches) |
| Email account over IMAP | Messages and attachments | ⚙️ Not yet used with a real account | [Email](../user/email.md) |
| Screen capture | Screen and meeting recordings | ⚙️ Needs the macOS permission to confirm | [Setup steps](../setup-steps.md#blocks) |
| Make nodes (text, speech, pictures from models) | `made` resources, kept with what made them | 💡 Planned | [The feature list](../FEATURES.md#make) |

Each watched folder (and each mailbox) says which kinds of file it takes and which workflows run on them.

## Kinds of resource

| Kind | What it is |
|---|---|
| `audio` | A recording with no picture |
| `video` | A recording with a picture |
| `image` | A picture (JPEG, PNG, HEIC, WebP, TIFF, DNG...) |
| `sequence` | A folder of frames treated as one resource |
| `document` | PDF, Word, spreadsheets, Markdown, HTML, text |
| `email` | One message (a `.eml` file, or a part of a mailbox) |
| `mailbox` | A `.mbox` file |
| `webpage` | A saved web page |
| `archive` | An archive file |
| `other` | Anything else |

A resource also records how it came to be: **found** (in a source), **part** (of another resource), **imported** or
**made** (by Fusion, with what made it kept beside it; the Make nodes that will use this are 💡 planned).

This kind is about files. What a *thing in the graph* is (a person, a place, an event) is a different kind: see
[Organising](organising.md#kinds-what-a-thing-is).

## Facts, and which source wins

Facts about a resource can come from several places. For each fact, Fusion shows the one from the most trusted source:

| Rank | Source | Example |
|---|---|---|
| 1 | `user`: what you said | A title you typed |
| 2 | `embedded`: what the file says of itself | EXIF date, ID3 tags, PDF title |
| 3 | `sidecar`: a file beside it | XMP sidecar, Google Takeout JSON |
| 4 | `fs`: the file system | Modified time, size |
| 5 | `derived`: what a step worked out | A place name from GPS |
| 6 | `model`: a model's guess | A caption |

So a date you fix by hand is never overwritten by a model's guess.

## Derivatives

A **derivative** is something a step made from a resource and kept: a keyframe, a thumbnail, a page as a picture,
the scenes of a video, OCR text, a caption, object detections, faces, body points, an attachment. Each is tied to
its resource and, where it applies, to a time or a page, so a face found at 01:23 in a video opens the video there.

Derived files are stored by the **memo key** of the work that made them: a hash of the step, its version, its
settings and the bytes it read. The same bytes with the same settings are never processed twice, even under another
path, and a copy of a file shares its derivatives.

## A resource's page

Every resource has its own page, one click from search, lists, runs and the graph: the facts Fusion curated at the
top, your own notes below, and **What Fusion found** listing every node's results.

References: a resource is `x<id>` and a recording `m<id>` in the API and in workflows.

## See also

- [Workflows, nodes, triggers and runs](flows.md): what makes derivatives.
- [Search by meaning](../search-by-meaning.md) and [search, metadata and tags](../search-metadata-tags.md).
- [A recording's page](../user/recording-page.md).
- [Glossary](glossary.md).
