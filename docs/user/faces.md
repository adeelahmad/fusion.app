# Faces: who is in your videos and pictures

Fusion can find the faces in your videos and pictures, and tell you who each one is, for the people you name. It
is off until you turn it on, it runs on this computer, and the faces never leave it.

## Turn it on

1. Open **Faces** (in the menu).
2. Turn on **Recognise faces**. The face model (39 MB) downloads the first time.

That's all. From then on:

- **Every new video** has its keyframes (a frame every 10 seconds and at each change of scene) looked at: the faces
  on them are found, printed, and matched to the people you named. The flow is **Faces in videos** (`video-faces`).
- **Every new picture** gets the same: **Faces in pictures** (`picture-faces`).
- **The files already here** are done in the background when you turn it on. **Find faces in my files** on the Faces
  page does it again (after you add a folder, say). **Automate › Runs** shows how far it is.

Turned off, nothing new is found or matched, and the faces already found stay.

## Name people once

Faces nobody is named for are put with their lookalikes under **Lookalikes to name**. Open a group, type the
person's name and press Enter. From then on their face is recognised in every new video and picture. The person is
the same record as their voice and the people the knowledge graph names, so a name you give a face and a name you
give a voice are one person.

- **Not them**: takes a name off a face, and that face is never matched to them again.
- **Merge**, **Forget these faces**, and **Group again** (after you change how alike faces must be) are on the
  same page.

## Put a person's faces right

Open a person (or a group of lookalikes) on the Faces page, or the **Faces** tab of their person page.

- **Take faces away**: press the faces that aren't them (or **Select all**, then press the ones that are to put them
  back; **Select none** clears it), then **Not <name>**. They are never matched to them again. **Undo** is on the
  toast. In a group, **Take out of group** gives each picked face a group of its own.
- **Add faces**: under **Add faces** are the faces that look like them, at least as alike as the **How alike** bar.
  Move the bar and the list changes as you move it; the faces Fusion matched to them below the bar fade, to show
  which it would drop. Or type another person's name in **Or faces of** to see their faces. Pick the ones that are
  this person (**Select all** / **Select none** work here too) and press **Add to <name>**.
- **Match everything at this**: keeps the bar as the level a face must reach to be taken for someone, and matches
  every face again at it. What you named yourself never changes.

## How faces are matched

Each face gets a print (SFace, a face recognition model from OpenCV's model zoo). A new face is taken for a person
when:

- it is a **good face**: at least 40 pixels across, sharp and turned toward the camera. A smaller, blurred or
  turned face gives a rough print that sits close to many people's, so Fusion never guesses who it is (it isn't put
  in a group either). You can still name it by hand on its picture's page; the page header counts them.
- the mean similarity of its **three closest faces of that person** reaches the bar (40% unless you change it), so
  one wrong or rough face of theirs can't pull strangers in;
- it is clearly closer to them than to anyone else (5 points ahead of the next person); a face as close to two
  people is left for you.

Only good faces you named, and good faces matched with 60% or more, are used to recognise them. Lookalikes are
grouped by how alike a face is to the group as a whole, so a chain of faces each a little like the next doesn't
become one group.

**Match again** on the Faces page matches every face by these rules again, and groups the rest again. What you named,
and every "not them", stays. Faces matched before December 2026 were matched by older rules (a face's single closest
face, rough faces included, which took some faces for the wrong person); the Faces page offers **Match again now**
until you run it.

In a video, the same person is found on frame after frame; two faces on one frame are never taken for the same
person. Each face is kept at its time in the video, beside the transcript.

## Find someone

- On a person's page (**Faces** tab), their faces and the pictures and videos they're in, and **Looks like them**:
  faces close to theirs to confirm or turn down ([A person's voices and faces](people.md)).
- The node **Face search** (`face.search`), and the search filter `kind:faces label:<name>`.
- For agents: the MCP tool `search_faces`, and the API (`GET /api/faces`, `GET /api/faces/prints?person=<name>`).

## Change what runs

Both flows are on the **Workflows** page; clone one to change it (say, keyframes every 5 seconds, or only sharper
faces with **Least certainty** on the Faces node). A watched folder's settings can keep a flow off its files.

Fusion also guesses gender and how a face looks (happy, sad), as questions for you on [To review](to-review.md#gender-and-feelings), where you can switch it off. No age, and nothing else, is read off a face.

A recording's page lists the faces seen in it, by person and time, on its Faces tab: see
[A recording's Faces, Objects and Datasets tabs](recording-faces-datasets.md).
