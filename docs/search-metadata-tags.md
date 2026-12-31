# Search, metadata, tags, voices and faces in flows

Fusion's flows can search, read and change a file's metadata, tag files, and find and tag people by voice or face,
each as a node on the canvas. This page says what each node does and how to use it. (ADR-066)

## Tags

A tag is a short text on a file, such as `invoice`, `trip 2026` or `to check`. Tags are kept trimmed, in lower case,
each once, at most 200 on a file. They live in the file's own metadata under the key `tags`, so a flow's conditions
see them like any other fact.

Who can tag a file:

- **You**, on the file's page: the **Tags** section. Type a tag and press Enter (commas add several); × takes one off.
  Tags you have used before are suggested as you type. A tag links to every file that has it.
- **The Tags page** (sidebar › Tags) lists every tag with how many files have it. Pick one to see those files.
- **A flow**, with the **Add tags** (`tag.add`) and **Remove tags** (`tag.remove`) nodes. Their Tags setting is used
  when nothing comes in on their `tags` input. Wire another node's labels into it to tag by what was found (for
  example Dominant colours' labels, or a model's answer).
- **A plugin**, by returning `metadata` in its reply (see [Plugins](#plugins)).
- **An agent**, through `POST /api/resources/{id}/tags` with `{"add": [...], "remove": [...]}`.

When a tag is new to a file, Fusion announces it as an event:
`{"type": "tag.added", "resource": 12, "tag": "invoice", "by": "user"}`. `by` is `user` when you added it, or
`step:<node kind>` (such as `step:tag.add`) when a flow did. A workflow starts on it with the trigger
`tag.added:<tag>` (or `tag.added` for any tag): see [Hooks and triggers](hooks-and-triggers.md).

## Metadata

A file's metadata is its facts from every source (the file itself, a sidecar, a model, you). For each key the best
source wins: yours first. The metadata nodes change only yours, so what you set always wins.

On a file's page, **About it** lists its title, date, author, description and place. Press a value to change it: Enter
keeps it, Esc leaves it as it was, and **Put back** returns to what Fusion found. The file itself doesn't change.
**Add property** keeps anything else, such as `client`, `budget` or `due`: numbers, `yes` or `no`, dates as
`2027-03-01`, lists as `[a, b]`. Names and values you have used before are suggested. Search finds files by them, with
`client:acme`, `budget>1000` or `due<2027-06-01`, and the nodes below read and change the same properties. A recording's
page has its own fields instead (Settings › Map and fields).

| Node | What it does |
|---|---|
| **Get metadata** (`meta.get`) | Puts out one key's value (`value`, `found`), all the facts (`facts`) and the tags (`tags`). A dot path reads inside an object: `exif.make`. Empty key: everything. |
| **Put metadata** (`meta.put`) | Sets one key to the value coming in on `value`, else the node's Value. A dot path (`billing.total`) sets inside an object. An empty value takes the key off. |
| **Update metadata** (`meta.update`) | Sets several keys at once (`set`, an object, or what comes in on `set`) and takes others off (`remove`, a list of keys). |
| **Find by tags** (`search.tags`) | The files that have all the given tags (`resources`, `count`). |

Agents use `GET /api/resources/{id}/metadata` and `PATCH /api/resources/{id}/metadata` with
`{"set": {"rating": 4}, "remove": ["old"], "tag": ["work"], "untag": ["home"]}`.

### Metadata conditions

**If / else** and **Switch** test metadata with a fact test:

```json
{"op": "fact", "key": "tags", "cmp": "contains", "value": "invoice"}
{"op": "fact", "key": "exif.make", "cmp": "like", "value": "canon"}
{"op": "fact", "key": "billing.total", "cmp": "ge", "value": 100}
{"op": "fact", "key": "rating", "cmp": "missing"}
```

- `cmp` is one of `eq`, `ne`, `lt`, `le`, `gt`, `ge`, `in`, `contains`, `exists`, `missing`, and the new `like`.
- `like` ignores case and spaces at the ends, and holds when the text contains the value. On a list such as tags, it
  holds when any item does.
- A dot path in `key` reads inside an object (`exif.lens.mm`).
- A node that sets metadata earlier in the same run is seen by an if after it.

## Search nodes

| Node | What it does |
|---|---|
| **Search the graph** (`search.graph`) | People, places and things by name. Match `fuzzy` (default: also names spelled otherwise, at least Min similarity 0.85 alike), `contains` or `exact`. Type narrows it (Person, Location...). Puts out `nodes` (with how alike each is), `entities` and `count`. |
| **Search everything** (`search.content`) | Words anywhere: transcripts, what nodes found (labels, OCR text, facts) and file names and details. Fuzzy (on by default) also finds words one or two letters off, once the search index is built. Puts out `hits` (each with its `source`), `resources` and `count`. |
| **Index text by meaning** (`text.embed`) | Keeps a file's text (pages, emails, OCR, captions) for search by meaning with the model Settings › Search and chats uses; last in the Documents, Email and Video frames flows. See [Search by meaning](search-by-meaning.md). |

## Voices

| Node | What it does |
|---|---|
| **Index voices** (`voice.index`) | Keeps the speakers' voiceprints (from **Speakers**, `voice.prints`) so they can be found later, and names each after the person whose voice it is closest to (at least "Name when at least this alike"; 0 uses the transcription's setting, 0.70 by default). Puts out `entities` (the people heard) and `voices`. |
| **Voice search** (`voice.search`) | Finds who sounds like the voiceprints coming in, or like a person by name (Who). Looks through people, recordings' speakers and indexed voices; puts out `matches` and `people`. |

## Faces

Face recognition is off until you turn it on (Faces page) and stays on this computer. A face's person is the same
person record as their voice: one per name.

| Node | What it does |
|---|---|
| **Index faces** (`face.index`) | Keeps the faces found (from **Faces**, `image.faces`) in the face index, grouped with lookalikes, without naming anyone. |
| **Face search** (`face.search`) | Finds faces like a person's (Who) or like this picture's faces, at least "At least this alike". |
| **Tag a person's face** (`face.tag`) | Tags a face in the picture as a person (Who): the biggest face, all of them, or face number N. |

### Tagging people by face

- On a picture's page, **People in this picture** shows each face found. Type a name under a face and press Enter to
  tag them. A named face shows the person (a `?` means Fusion recognised them; plain means you named them). **Not
  them** takes the name off, and that face is never matched to them again.
- On a person's page, the **Faces** tab shows every face tagged as them, each linking to its picture.
- The Faces page still names whole groups of lookalikes at once.
- People named in a photo's own metadata (face regions in an XMP sidecar from Lightroom or digiKam, or `people` in
  Google Takeout's JSON) are linked to the person of that name when **Written metadata** (`meta.sidecar`) runs. Their
  page lists those photos under the faces, and **Face search** by name finds them (marked as tagged). Take a name
  out of the sidecar and the tag goes on the next run.

## Describing pictures

Two nodes write what a picture shows in words, so a search for "a dog on a beach" finds it. Both keep a `caption`
result and `caption` words, so either can stand in for the other in a flow.

| Node | What it does |
|---|---|
| **Describe picture (built-in)** (`image.describe`) | What the picture shows, from a captioner built into Fusion. It runs on this computer with no model server and nothing to set up. **Captioner** picks BLIP (the default: a short sentence such as "A dog sitting on a red blanket", about a second a picture) or Florence-2 (one line, a few sentences or a paragraph, as **How much to say** asks; a few seconds a picture). Each model downloads the first time it is used (BLIP 271 MB, Florence-2 275 MB). |
| **Describe picture (vision model)** (`image.caption`) | A fuller description and what people or animals are doing, from the vision model set in Settings › AI (or the node's own). Use it when you have a vision model running. |

Neither says anything about a person beyond what they are doing.

Florence-2 does two other jobs too, picked on those nodes:

- **Find in picture** (`image.find`) with **Finder** set to Florence-2 finds what a longer phrase names ("the man
  holding the cake"). OWLv2, the default, says how sure it is; Florence-2 doesn't.
- **Read text (OCR)** (`image.ocr`) with **Reader** set to Florence-2 also reads handwriting and text in photos (signs,
  labels), each line with its place. Fusion's own reader, the default, is smaller and quicker for printed text, screens and signs.

## Plugins

A plugin node changes metadata and tags by adding `metadata` to its reply:

```json
{"outputs": {...}, "metadata": {"set": {"vendor": "ACME"}, "remove": ["draft"], "tag": ["invoice"], "untag": ["inbox"]}}
```

Fusion makes the change when the node's results are kept, in the same step, and announces new tags as `tag.added`
with `by` set to `step:<the plugin node's kind>`. Plugins never write the catalogue themselves.
