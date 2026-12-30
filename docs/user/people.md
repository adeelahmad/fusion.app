# A person's voices and faces

Open someone from **People**. Their page is laid out like a topic's ([Topic and person pages](topic-and-person-pages.md)):
what's said about them, their connections, where they come up and their quotes on the left, a reader on the right,
their page of notes in the middle, and under it a tab for each side of them. Two of those tabs help you find more of
them: **Voices** and **Faces**. People are the hub: a voice or face you confirm here joins the same person record
as their name in the graph, their other voices and their tagged pictures.

## Resources

A person's **Resources** tab lists the documents and email that are about them, newest first, and the email they're
in through an address you linked to them ("they're in it"). To add one, open the file (or the email in
**Email**) and **Assign to a person** (in an email's **⋯** menu, **Who it's about**).
One file can be about several people. See [Email](email.md).

## Voices

- **Sounds like them**: speakers in other recordings whose voices are close to this person's, most alike first
  (at least 45% alike). Each shows the recording, who it is now (nobody yet, an unnamed voice, or someone else), and
  how alike it is.
  - **Play** plays a short clip: the start of that speaker's longest turn.
  - **It's them** adds that speaker to this person.
  - **Not them** is remembered: that speaker is never suggested for this person again.
  - Speakers your own workflows found (with **Speakers** then **Index voices**) are suggested too, marked **found by a
    workflow**. **It's them** puts the file on their **Resources** tab, counts it in the people graph, and stays when
    the workflow runs again.
  - Both can be taken back with **Undo** on the message that appears.
- **People merged into them**: each person merged into this one; **Take out** makes it its own person again, with
  the recordings, faces, tagged pictures, email addresses, names and mentions it brought.
- **Recordings with their voice**: every recording they speak in, each with a **Play** button for a clip of them.
  Pick the ones that aren't them, then **Move to someone else** or **Not them** (also remembered, so they aren't
  suggested back).

## Merge people

The same person can end up as two: you named a voice "Sam" in one recording and "Sameen" in another, or a face and
a voice got different names. On **People**, tick them, choose **Merge** and pick the name to keep. The others become
part of that person, with everything that was theirs:

- their recordings (the speakers named as them);
- their faces, in pictures and videos, and the pictures they were tagged in;
- their email addresses;
- their name and mentions in the graph (the name is kept as another name for them);
- the "not them" answers you gave.

Choose **Undo** on the message, or **Take out** under *People merged into them* on the person's page, to make each
their own person again, with all of it. Renaming someone to a name another person has also merges them, the same
way.

In a recording, two speakers named as the same person (the transcriber sometimes splits one voice in two) share one
row and one colour under the player. The Speakers panel still lists each, so you can rename one that isn't them.

## Rank and clusters

Fusion links two people once for every occasion they share: a recording both are heard in, a picture or video both
are seen or tagged in, an email both are on (sender or recipient, through the addresses that are them) and a document
about both. A video's faces and its voices are one occasion, so a person seen and another heard in it are linked once.
It reads two things off those links:

- **Rank**: how central someone is among your people, worked out with PageRank: someone heard often with people who
  are themselves heard with many others ranks high. The People page shows it as **3 of 40**; someone heard with
  nobody else shows **Not linked** and comes last.
- **Cluster**: people heard together more than with the rest, found with the Leiden method. A cluster is named after
  its two highest-ranked people, such as **John, Foo and 4 more**.

On **People**, sort by **Rank** or **Cluster**, or pick a cluster in **Cluster** to see only its people. A person's
page shows their rank, how many people they're linked with, and the others in their cluster (pick a name to open them).

**How do they know…** on a person's page: pick anyone else to see the chain of people between them, such as
**John — 4 times together — Foo — 2 times together — Bar**. Fusion takes the chain with the fewest people in between
and, among those, the one whose people are together most often.

Only faces and addresses that are someone count: a face nobody named, or an address you said isn't them, links nobody.
Rank and clusters are worked out again each time you open the page, so they follow your renames and merges. The same
recordings, pictures and emails always give the same clusters.

## Faces

- **Their faces**: the faces named or recognised as them, in pictures and in videos' keyframes. Pick faces (or
  **Select all** / **Select none**) and press **Not <name>** to take them away: they are never matched to them again,
  and the toast has **Undo**.
- **Add faces**: faces close to theirs that aren't theirs yet (faces nobody is named for, and faces Fusion took for
  someone else), at least as alike as the **How alike** bar, which updates the list as you move it. A face you named
  for someone else yourself is never suggested. Or type a name in **Or faces of** to pick from another person's faces.
  **Add to <name>** names the picked faces for them. **Match everything at this** keeps the bar for matching and
  matches every face again (see [Faces](faces.md#how-faces-are-matched)). Needs face recognition on.

Fusion also guesses gender and feelings, as questions for you on [To review](to-review.md#gender-and-feelings), where you can switch it off. No age, and nothing else, is read off a voice or a face.

## For agents

The same through the API:

| What | Call |
|---|---|
| Voices that sound like a person | `GET /api/voices/{name}/suggestions?min=0.45&limit=24` |
| A clip of each of their own speakers | `GET /api/voices/{name}/clips` (`{clips: {speaker id: {t0, t1}}}`; play `/media/{media_id}` from `t0`) |
| It's them | `POST /api/speakers/name` `{ids, name}`; a suggestion with `print` in place of `id` (found by a workflow): `POST /api/voices/{name}/prints` `{prints}`, with `undo: true` to take it back |
| Not them, and taking it back | `POST /api/voices/{name}/reject` `{ids}`, `POST /api/voices/{name}/unreject` `{ids}` (both take `prints` too) |
| Faces that look like a person or a group | `GET /api/faces/suggestions?person=<name>` or `?group=<n>`, with `&min=<0..1>&limit=24` (`min` defaults to the Faces page's "group" setting; a person's score is the mean of their three closest faces) |
| Put faces in a group, or each in a group of its own | `POST /api/faces/group` `{prints, group?}` |
| Match every face again by the rules in use | `POST /api/faces/rematch` |
| It's them | `POST /api/faces/name` `{prints, name}` |
| Not them, and taking it back | `POST /api/faces/reject` `{prints, name}`, `POST /api/faces/unreject` `{prints, name}` |
| Merge people | `POST /api/people/merge` `{into, names}` (`{into, merges: [{id, name, graph}], count}`) |
| What was merged into someone | `GET /api/voices/{name}/merges` (`links`, `links_still`: what else each brought, and how much can go back) |
| Unmerge | `POST /api/merges/{id}/undo` `{}` (or `{name}` to bring them back under another name) |
| How one person knows another | `GET /api/graph/people?name=A&to=B` (`{from, to, steps, path: [{name, together}]}`; `together` is how often they are with the next person; `path` is empty when nothing links them) |
| Everyone's rank and cluster | `GET /api/graph/people` (`{people: [{name, rank, place, of, links, together, cluster}], clusters: [{id, name, size, members}], islands, links}`; `rank` is 0 to 1, the top person 1) |
| One person's | `GET /api/graph/people?name=<name>` (adds `cluster_members`, up to 12 others) |
