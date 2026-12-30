# People are the hub

**Every voice, face, name and mention of someone points to one person record.**

**What.** A **person** in Fusion is one record that holds their name, the speakers that are them in each recording,
their voiceprints, their faces in pictures and videos, the pictures they are tagged in, their email addresses, and
their name and mentions in the knowledge graph.

**Where.** **People** in the top bar lists everyone; each person has a page with **Voices** and **Faces** tabs. In
the catalogue a person is a `voices` row (`v<id>` in the API); merges are recorded in `rust/catalogue/src/people.rs`
(ADR-093).

**Why.** Knowledge is about people: who said what, to whom, and where they appear. A voice only makes sense once you
put a face and a name to it, so Fusion keeps one identity, never a separate one for voices and another for faces.

**How.** You name someone once, by their voice or their face. Fusion then finds them again by voiceprint and face
print, and everything it finds joins the same person.

```mermaid
flowchart TB
  p((Person))
  vp[Voiceprints] --> p
  sp["Speakers in recordings"] --> p
  fc[Faces] --> p
  tg[Tagged pictures] --> p
  em[Email addresses] --> p
  gr["Name and mentions in the graph"] --> p
```

*Everything that identifies someone points to one record, so naming a face and naming a voice name the same person.*

| Part | What it is | How it joins the person | Status |
|---|---|---|---|
| Speaker | A voice in one recording (S1, S2) | You name it, or Fusion matches its voiceprint | ✅ |
| Voiceprint | A CAM++ embedding of a speaker's voice | Each new speaker joins the person it matches closely enough | ✅ |
| Face | A face found in a picture or a video keyframe (YuNet), with a print (SFace) | You name it, or it is matched to people you named | ⚙️ Not yet used on a real Mac |
| Tagged picture | A picture's people, from its sidecar or from you | By name | ⚙️ |
| Email address | A sender or recipient | Read from the mail you add | ⚙️ |
| Graph name and mentions | The person as a thing in the knowledge graph | By name; merges move them too | ✅ |

## Voices

Name a speaker once on a recording's page (or `fusion name Foo call.m4a:S1` on the command line). From then on, a
new speaker whose voiceprint is close enough to Foo's joins them by itself. On their page, **Sounds like them** lists
speakers in other recordings that sound like them (at least 45% alike), each with **Play**, **It's them** and
**Not them**. A "not them" is remembered, so that speaker is never suggested for them again.

## Faces: opt-in and local

Face recognition is **off until you turn it on** (**People › Faces**, **Recognise faces**). It runs on your computer
and the faces never leave it. The face model (39 MB) downloads the first time.

Once on, every new picture and video keyframe has its faces found and matched to the people you named. Faces nobody
is named for wait under **Lookalikes to name**. A face is only taken for someone when it is a good face (sharp,
large enough, turned to the camera), close enough to three of their faces, and clearly closer to them than to anyone
else; a face as close to two people is left for you. Details: [Faces](../user/faces.md).

## Merge and unmerge

The same person can end up as two: "Sam" in one recording and "Sameen" in another, or a face and a voice with
different names. On **People**, tick both, choose **Merge** and pick the name to keep. Everything that was theirs
moves: recordings, faces, tagged pictures, email addresses, graph name and mentions, and your "not them" answers.
Renaming someone to a name another person has merges them the same way.

**Undo** on the message, or **Take out** under *People merged into them* on the person's page, makes each their own
person again, with everything they brought.

```mermaid
stateDiagram-v2
  [*] --> TwoPeople
  TwoPeople --> OnePerson: Merge
  OnePerson --> TwoPeople: Undo or Take out
```

*A merge is recorded row by row, so it can always be taken back.*

## What Fusion guesses, and what it never does

Fusion guesses two things about people from their faces and voices: gender, and how they look or sound (happy, sad, angry). Each is a
guess by a small model on this computer. It says "not confirmed yet" until you answer, and both can be
[switched off](../user/to-review.md#gender-and-feelings).

It never guesses age, origin, health, beliefs or any other personal trait. Gaze says where a face is looking, never who it is.

!!! video "Video coming: Name a person from a voice and a face (90 s)"
    Shows: naming a speaker on a recording, Sounds like them on the person's page, turning on face recognition,
    naming a group of lookalike faces, and both landing on the same person.

## See also

- [A person's voices and faces](../user/people.md): every button, and the API.
- [Faces](../user/faces.md) and [Same or not?](../user/same-or-not.md).
- [Topic and person pages](../user/topic-and-person-pages.md).
- [Datasets and learning](datasets-and-learning.md): your face and voice answers train better matchers.
