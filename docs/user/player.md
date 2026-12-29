# The player: a waveform with the people in it

A recording's page plays it from a waveform: for a video, the waveform sits under the picture. Click or drag
anywhere on it to play from there; the arrow keys move five seconds. The bars are coloured by who is speaking, and
the part already played is solid.

## It floats while you do something else

Open another page, or scroll down so the page's own player is out of sight, and what's playing goes on in a small
player that floats over the page. It shows the same shape (click it to go to that moment) and, for a video, the
picture.

- **Move it:** drag it by its picture or its handle (the dots). Press the handle to send it to the next corner, or use
  the arrow keys on it (with Shift for bigger steps).
- **Make it small** with the minus: only its name and Play. The plus brings the rest back.
- **Close the picture** and the sound goes on. The cross at the top right stops it.
- **Keep the picture over other apps:** the button beside the minus gives the video a window of its own, in browsers
  that can.
- Its name, or the picture, takes you back to where it came from.

Where you leave it, and its size, are kept for that browser. On a phone it sits over the tabs. Sounds and videos nobody
transcribed, spoken summaries and podcast episodes play in it too.

## Media keys

The play, next and previous keys on a keyboard, the buttons on headphones, and the system's own controls (**Now
Playing** in a Mac's menu bar, the media controls in Windows, a Linux desktop's, a phone's lock screen) work what
Fusion plays, also while another app is in front. They show its name and how far in it is.

| Key | What it does |
|---|---|
| Play or pause | Pauses, and plays on from there |
| Next | The next recording in the list you played it from (Library, Search, a collection). With no list, 30 seconds on |
| Previous | The one before in that list, or the start of this one when it's more than a few seconds in. With no list, 15 seconds back |

While a text is [read aloud](make.md), Next and Previous go by a sentence. Only one thing plays at a time: starting
another pauses the first. If the keys open a music app instead, press Play in Fusion once: the keys go to whatever
played last.

## The people along the waveform

Under the waveform, each person in the recording has a small round badge at the time they are in it, the way
comments sit along a music site's waveform:

- **Their face**, when Fusion has one: a face found on the video's keyframes at that moment (see [Faces](faces.md)),
  or the face of the person whose voice is speaking (a voice you named, matched to the same person as a face).
- **The first letter of their name** in their speaker colour when there is no face yet. A speaker nobody has named
  shows their number (Speaker 1 shows `1`).

A badge is placed where someone starts speaking, and again at most every half minute while they keep talking; and
where their face shows up on screen (again after half a minute without it). A conversation going back and forth isn't
a badge at every turn: the colours of the bars show who speaks when. A face and that person's own voice at the same
moment are one badge.

- **Hover** (or Tab to it): who it is, the time, and whether they were heard, seen, or both.
- **Click**: plays from there.
- The badge of whoever is on now is ringed while it plays.
- Badges too close together stack on a second row; any that still don't fit are counted at the end (`+3`). A wider
  window shows them.

Naming a speaker or a face updates the badges: name a voice once and their face appears wherever they speak.

The rows under the waveform show who speaks when, one per person, with the chapters and the time. Two speakers named as the same person (the transcriber sometimes splits one voice in two) share a row and a colour; see [Merge people](people.md#merge-people).

## The waveform is drawn once

The waveform is worked out the first time the page opens (a few seconds for an hour of sound, with ffmpeg) and
kept in the catalogue, so it shows at once after that. It is worked out again only when the file changes.

## Files that aren't on this computer

When a recording's file isn't here any more (its drive isn't plugged in, or it was offloaded to make room) but a copy
is in your storage (the default store every transcribed recording is copied to, or the remote it came from), the
page says **Playing the copy** and plays it from there, streamed as it plays through `rclone serve` (seeking works).
Its transcript, people, notes and everything else on the page are the same; the waveform is drawn from the copy
too. The file on this computer is always used when it's there.

## For agents

- `GET /api/files/{id}/peaks?n=1600`: the waveform (`peaks`, 0 to 255, and `duration`); `cached=1` answers only
  from what's kept.
- `GET /api/files/{id}/people`: who is in it and when: `faces` (`t`, `person` or lookalike `group`, `image`) from
  the keyframes, and `voices` (each named speaker's face picture, or null).
- `GET /api/files/{id}`: `media.plays_from` says where it plays from: `here`, `copy` (streamed), or null.
