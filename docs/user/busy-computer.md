# When this computer is busy

When something else needs your computer, Fusion makes way by itself: it does less at once in the background, then waits,
and goes on once things are calm. It's on from the start.

## What it looks at

Every 2 seconds, from the same readings as [Monitor](monitor.md):

| Reading | Fusion slows down | It waits |
|---|---|---|
| Other programs' share of the processor | from 50% (half as much at once), 65% (one thing at a time) | from 85% |
| A full processor that others want more of | when they have 15% to 20% of it | when they have 30% |
| Load average, the others' part of it | from 1.25 for each core | from 4 for each core |
| Graphics, while Fusion does next to nothing | from 60% | from 85% |
| Memory | when it gets short | at once, when it's nearly gone |
| Heat | when the computer is hot | at once, when it's too hot |
| Battery | when it runs on it | at once, under 20% |

Fusion's own work doesn't count, nor what the programs it started do, nor a local model server (Ollama, LM Studio, llama.cpp)
while it answers Fusion. So Fusion never slows down because of itself.

While Fusion's own AI writes an answer for you, background work stands still, so the answer has the whole computer.

It goes down one step at a time, and only when a reading stays up for 10 seconds, so opening a page changes nothing. It
comes back one step at a time, each after a minute of calm. If the computer gets busy again right away, the next wait is
twice as long, up to 15 minutes, so it doesn't keep starting and stopping.

## What waits, and what doesn't

**Waits:** transcribing watched folders, workflows that start by themselves, running a workflow over everything (a
backfill), indexing, reading names, learning. What was done is kept, and it carries on from there. The models it had loaded
give their memory back.

**Goes on:**

- what you start yourself: a workflow you run, files you add or try again, Ask, an export, an install;
- a recording. While one goes, background work does one thing at a time beside it;
- backups. They slow down and go on, so a busy computer still has one. Only heat, a low battery or no memory holds them.

After you add files or run a workflow, the work that follows isn't put off for 10 minutes: it goes one thing at a time.

On a computer that's busy all day, waiting work gets **15 minutes every 2 hours**, one thing at a time. So everything gets
done, later.

## See it, and change it

- While background work waits, a strip across the top of every page says why ("Blender is using 80% of the processor.").
  **Go on anyway** works at full speed for an hour. It isn't offered when the computer is too hot, or the battery or
  memory is nearly gone.
- **Pause**, beside the search box, says **Slowed down** or **Waiting** meanwhile, and its menu says why.
- To turn it off, open **Settings › Speed and memory › When this computer is busy** and switch off **Slow down and wait
  by itself**.
- Or ask: "why is Fusion slow", "go on anyway", "don't slow down when the computer is busy".

It isn't [your own pause](guide.md#pausing-a-node-or-every-node): that one stays until you press **Resume**, whatever the
computer does. This one ends by itself.

## What it can't tell

- **Whose work the graphics do.** No system says, so graphics count only while Fusion itself is at rest. A game that needs
  the graphics but little of the processor may share them with a transcription: press **Pause** for that.
- **That you're there**, on a Linux computer whose desktop doesn't say so.

## For developers

- `GET /api/ease`: `{on, level, held, why, text, does, since, going_on, turn}`. `level` is `full`, `half`, `one`, `still` or
  `stop`; `why` is `programs`, `load`, `graphics`, `memory`, `heat`, `battery` or `recording`.
- `PUT /api/ease` with `{"on": false}`; `POST /api/ease/go-on` with `{"minutes": 60}` (0: give way again).
- On the event stream: `{"type": "ease", "ease": …}` when it changes.
- New background work asks `fusion_reads::rest` (`begin`, then `hold` between two pieces), and gives way with no more
  code. `fusion_vitals::busy::idle(time)` says whether nobody has used the computer for that long and nothing else needs
  it: for work that should wait for the night.
- The setting is `ease.json` in Fusion's home. `FUSION_EASE=off` keeps it off for one start.
