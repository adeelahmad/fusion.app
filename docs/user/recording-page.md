# A recording's page

Open any recording (from Search, a collection or Docs) and its page has everything about it in three parts.

![A recording's page](../screenshots/brochure/filetall.jpg)

- **Left**: the **chapters**, worked out from the transcript. Click one to jump there.
- **Middle**: the **player** with the waveform and who speaks when (a badge per speaker at each turn; click one to
  play from there), **Voice boost**, **Clean noise**, **Skip silence** and the speed; below it the **transcript** to
  read, follow while it plays, search, tag or edit.
- **Right**: **Summary** (TL;DR and action items), **Speakers** (name a voice, see who it sounds like) and
  **Entities** (people, places and things mentioned). **More** opens the rest: notes, recordings like it, an AI chat
  about it, its graph, tags, its own page, fields, history, files, faces, the datasets made from it, metadata, IIIF,
  details, words and activity.
- **Make a copy**: with subtitles, with faces blurred, in parts, smaller, larger and more. See [Make a copy](copies.md).
- **Top**: **Page** (a page of your own about it), **Share / Embed**, **Export** (text, subtitles, Markdown, JSON,
  PDF), **Reprocess**, and more under the **⋯** menu.

![More on the right](../screenshots/brochure/filemore.jpg)

See also [the player](player.md) and [faces, objects and datasets on a recording](recording-faces-datasets.md).

## Subtitles made elsewhere

If somebody already wrote subtitles for a recording, use them as its transcript. Open **Reprocess › Use subtitles made elsewhere** on the recording's page:

- a `.srt` or `.vtt` file beside the recording is there to use: `talk.srt`, `talk.en.vtt` or `talk.mp4.srt` for `talk.mp4`;
- or press **Pick a file**.

The lines come in with their own times. Who speaks comes from the file when it says so; otherwise Fusion keeps who it heard at that time. Subtitles that run past the end of the recording are refused, since they're another one's.

The transcript there was is kept: open **History** to compare the two or put it back. Your subtitle file isn't changed.

## Words it wasn't sure of

A word with a dotted underline is one transcription wasn't sure of. To go through them, press **Edit** above the transcript and turn on **Only doubtful words**: press a line's time to hear it, and double-click its text to correct it. A corrected word loses its underline.

Recordings transcribed on this computer have them, by Whisper or by Parakeet, the model a new Fusion uses for English and other European languages. Models on other machines don't say how sure they are, and recordings an older Fusion transcribed with Parakeet have none until they're transcribed again.
