# Notifications

The bell at the top right keeps what happened that you'd want to know. Settings › Notifications sets each kind
off, in the app, as pop-ups, or both; quiet hours; and how close together like ones are grouped.

## On your iPhone or iPad

The app can tell you when something waits for your yes or no, and at 9:00 on the day a to-do is due:
[Outside the app](iphone.md#outside-the-app).

## A transcription run ends

Off unless you turn it on. When a run of watched files ends, the notification says what it did, for example:

> **A transcription run ended**
> 3 transcribed, 1 failed, 12 already done in 10 min

The counts, in this order, each only when it isn't zero:

| Count | Meaning |
|---|---|
| transcribed | Transcribed in this run. |
| reused from a copy | The same recording was transcribed before; its transcript was reused. |
| failed | Couldn't be transcribed: each also has its own "fails to transcribe" notification. |
| no speech | Looked at and found silent. |
| voices only | Voices indexed but not transcribed (your voice rules). |
| already done | Done in an earlier run: nothing to do. |
| left for later | English, left for later as your settings say. |
| not got to | The run stopped (or was paused) before it reached them. |

A run that did nothing (every file already done, or stopped before any) sends no notification.

Why such runs happened, and what changed (2026-12-08):

- A file an earlier run found silent (it has a `.transcription.skipped` file beside it) but the catalogue didn't
  know was handed to a run again after every restart. The run now catalogues it as no speech, so it's done for good.
- A file catalogued with its voices only, that the watcher thought should now be transcribed but the run still
  skipped, went to a run on every look (once a minute). The watcher now remembers what a run skipped and doesn't send
  it again until the file changes, who speaks or the voice rules change, or you press Retry.
