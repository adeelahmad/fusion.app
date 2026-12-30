# A recording's Faces, Objects and Datasets tabs

A recording's page has three tabs, in the panels beside the transcript (pick them from **More**, or open the page with
`?tab=faces`, `?tab=objects` or `?tab=datasets`).

## Faces

Who was seen in the recording, and when:

- One card per person, named people first: their name links to their page. Faces not named yet are grouped with
  their lookalikes and link to [Faces](faces.md), where you can name them.
- Each face's picture and the time it was seen; click one to play from there.
- With no faces, the tab says whether face recognition is off (turn it on in Faces) or the video hasn't been looked
  at yet. Faces are found on a video's keyframes while recognition is on (see [Faces](faces.md)).

## Objects

What was found in a video or a picture: people, dogs, cars, cups, laptops and other everyday things.

- **In a video**, one card for each kind of thing, with the moments it's seen. Each moment shows the picture with a box
  around the thing. Press one to play from there. A video is looked at on its key moments, about every 10 seconds and at
  each change of scene, so something seen for a second in between can be missed.
- **In a picture**, the picture with a box around everything found. **Show where** keeps only one kind of thing. A
  picture's page has this under **Objects**, and so does the details card beside your search results.
- **What else has it** lists the other pictures and videos with the same thing, newest first. A video opens at the
  first moment it's seen.
- Things you looked for by words with the **Find in picture** step are listed too.

New pictures and videos are looked at by themselves (see [Pictures and video](../nodes/pictures.md)). For an older one,
press **Look at this picture** or **Look at this video**. It's done on your computer; the first time, the models
download. A person is only ever "person" here: who they are is on the Faces tab. A recording with sound only has no
objects.

## Datasets

Every dataset with a row made from this recording, and the rows themselves:

- A row counts when it was made from the recording itself or from anything that belongs to it: its transcript lines,
  keyframes, subtitles, text read from it and its other derivatives; its parts (an e-mail's messages and attachments,
  a document's pages); and the files a workflow made from it. A row that a run over the recording put in counts too.
- Each dataset links to its page, and each version to its rows (draft or frozen, with how many of these rows it has).
- Each row shows its question or text, its place in the version, its split, whether it is waiting for you, kept or
  dropped, and where it came from: the lines of the transcript (with a button to play from there), a part, or a file
  made from it (with a link to open it).
- Up to 50 rows show per dataset; **See all** opens the dataset's rows.

## For agents

- `GET /api/files/{id}/people`: the faces (`t`, `person` or lookalike `group`, `image`, `id`) and named voices.
- `GET /api/resources/{id}/objects` (`id`: `x12`, or `m34` for a recording): `looked` (false when nobody has looked yet),
  `objects`, each with its `label`, `most` (at one moment), `moments`, `confidence` and `at` (`t0` in seconds, `page`,
  `frame`, `boxes` as fractions `[x, y, w, h]`), and `frames`, the pictures the boxes are on.
- `GET /api/resources/objects?label=dog` (`not`: a file to leave out; `limit`: 24, at most 200): the files that have it,
  newest first, with `total`. The label is the whole name: `car` doesn't find `carrot`.
- `GET /api/resources/{id}/datasets` (`id`: `m<id>` for a recording, `x<id>` or the number for any other resource;
  `limit`: rows per dataset, default 50, at most 500): `resource`, `recording`, `related` (each resource looked at:
  `this`, `part` or `made`, with its kind and name) and `datasets`, each with `href`, `rows_total`, `versions`
  (`version`, `state`, `rows`, `href`) and `rows` (`row`, `kind`, `input`, `output`, `version`, `seq`, `split`,
  `state`, and `via`: `how` (`this`, `part`, `made` or `run`), `resource`, `recording`, `lines`, `t0`, `t1`,
  `flow`). Reads only; with no datasets yet the list is empty.
