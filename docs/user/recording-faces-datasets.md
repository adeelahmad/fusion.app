# A recording's Faces and Datasets tabs

A recording's page has two tabs, in the panels beside the transcript (pick them from **More**, or open the page with
`?tab=faces` or `?tab=datasets`).

## Faces

Who was seen in the recording, and when:

- One card per person, named people first: their name links to their page. Faces not named yet are grouped with
  their lookalikes and link to [Faces](faces.md), where you can name them.
- Each face's picture and the time it was seen; click one to play from there.
- With no faces, the tab says whether face recognition is off (turn it on in Faces) or the video hasn't been looked
  at yet. Faces are found on a video's keyframes while recognition is on (see [Faces](faces.md)).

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
- `GET /api/resources/{id}/datasets` (`id`: `m<id>` for a recording, `x<id>` or the number for any other resource;
  `limit`: rows per dataset, default 50, at most 500): `resource`, `recording`, `related` (each resource looked at:
  `this`, `part` or `made`, with its kind and name) and `datasets`, each with `href`, `rows_total`, `versions`
  (`version`, `state`, `rows`, `href`) and `rows` (`row`, `kind`, `input`, `output`, `version`, `seq`, `split`,
  `state`, and `via`: `how` (`this`, `part`, `made` or `run`), `resource`, `recording`, `lines`, `t0`, `t1`,
  `flow`). Reads only; with no datasets yet the list is empty.
