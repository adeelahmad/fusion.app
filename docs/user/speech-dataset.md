# Teaching whisper your words

Fusion can fine-tune the whisper model it transcribes with, so it learns the names, places and words of your own
recordings (Datasets › Fine-tune › Speech). It learns from pairs of a clip of audio and the words said in it. You
give it those pairs in two ways:

- **Correct lines** on a recording's page (or ask the chat to fix them). Every corrected line is a pair.
- **Pick lines in Search** and check their words. This is the quick way to gather many at once.

Both count toward the minimum to train (40 lines: 30 to learn from and 10 to judge by).

## Pick lines in Search

1. Search for words whisper tends to get wrong, a person, or a topic (for example `speaker:John budget`).
2. Each recording shows the lines that match. Tick the box beside the ones whose audio you want whisper to learn
   from, or press **Tick every line shown**. Ticks stay while you change the search, so lines from several searches
   add up.
3. Press **Add to speech dataset**. The lines join the dataset at once, each as a clip of the line's audio with its
   words.
4. The dialog that opens shows the words of each line. This is the cleaning step: press play to hear it, fix what
   whisper got wrong, and press Enter (or click away) to save. Whisper's first try is shown under the box.
5. Tick **Also change the transcript when I change the words** to fix the recording's transcript too. The change
   goes into the recording's edit history like any edit made on its page, so it can be undone there. Leave it off
   to change only the dataset.

Lines longer than 30 seconds are left out (whisper hears 30 seconds at a time), and the dialog says so.

## Check and tidy the passages

Datasets › Fine-tune › Speech lists every passage you picked, newest first. Each can be played, its words changed
(Enter saves), or left out with the bin button (**Undo** on the message puts it back). Leaving a passage out never
changes the transcript.

When you train, the passages and your corrected lines go in together. A line you both corrected and picked is used
once, with the words you picked it with. The results show the word error rate on corrected and picked lines from
recordings the model never trained on.

## For agents

The same through the API:

- `GET /api/tune/speech/picked`: the passages, newest first, with their recordings' names.
- `POST /api/tune/speech/picked` with `{"passages": [{"media_id": 12, "idx": 4, "text": "optional new words"}],
  "fix_transcript": false}`: lines picked. Without `text` the line's own words are used. `t0` and `t1` (seconds)
  trim the clip.
- `PATCH /api/tune/speech/picked/{id}` with `{"text": "…", "t0": 1.2, "t1": 6.0, "fix_transcript": true}`: a
  passage changed. Its id is `<media_id>-<idx>`.
- `DELETE /api/tune/speech/picked/{id}`: left out again. The answer holds the passage, so posting it back undoes it.
- `GET /api/tune/speech` counts them as `picked`.

## Where it is kept

The list is `tune/speech/picked.json` in Fusion's folder, on your computer. The clips are cut only when a training
run starts. They go into that run's folder and nowhere else, unless you train on a rented GPU.

## Not yet

- A passage is one line. Joining a few lines next to each other into one clip is planned.
- Clip edges are the line's start and end. Whisper's word timings aren't kept, so they can't be used to cut closer;
  trim through the API when a line starts or ends with someone else talking.
