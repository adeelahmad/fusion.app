# Screen capture

**Fusion can record your screen as short video files, transcribe their sound and keep their keyframes, like any
recording. On a Mac it leaves your private windows out of the picture instead of stopping.**

**What.** A recorder that writes the screen (and, if you turn them on, the microphone and the computer's own sound)
to files of a few minutes each. **Where.** **Settings › Screen capture**. **Why.** Your meetings, calls and work on
screen become searchable text, keyframes and datasets, on your own computer. **How.** Turn it on, pick what's
private, and leave it running.

```mermaid
flowchart LR
  S["Screen"] --> C["Capture"]
  P["Private windows"] -. "cut out (Mac)" .-> C
  A["Microphone and computer sound"] --> C
  C --> F["A file every 5 min"]
  F --> T["Transcript, keyframes, text on screen"]
```

*Each finished file goes to the watcher like any recording you add yourself.*

## Turn it on

1. Open **Settings › Screen capture** and press **Start recording**.
2. The first time, macOS asks for **Screen & System Audio Recording** permission. Allow it in
   **System Settings › Privacy & Security › Screen & System Audio Recording**, then press **Start recording** again.
3. To record a meeting, turn on **Record the microphone too** and, on a Mac, **Record the computer's sound too** (the
   other side of the call, a video you're watching).

Capture is off until you turn it on. Files go to `<home>/capture/screen/<day>/` and are deleted after 30 days (change
**Keep files for**; 0 keeps them).

## Private windows

The lists under the switches say what's private: apps (password managers by default) and words in a window's title
(private and incognito browser windows by default). One a line, any case.

| Computer | What happens to a private window |
|---|---|
| Mac with macOS 15 or later | **Cut out of the picture.** Recording goes on; the private window shows as empty space. Fusion checks the window list twice a second, so a private window that opens is gone within half a second. |
| Older Mac, or **Record with ffmpeg instead** on | Recording **pauses** while a private app is in front (apps only; titles can't be read). |
| Linux (X11) | Recording pauses while a private app or title is in front. |
| Windows | Fusion can't tell what's in front. Press **Pause** when something private is on screen. |

While recording, the status line names what's being left out, for example "Recording, leaving out 1Password".
**Pause** and **Pause 15 minutes** still stop everything, sound included.

## How it records

- **Mac (macOS 15 and later):** through Apple's ScreenCaptureKit, built into Fusion. The system's own encoder writes
  an `.mp4` (H.264, AAC sound). Nothing else is installed.
- **Everywhere else:** through ffmpeg's screen grabber (the ffmpeg Fusion already uses), into `.mkv` files. ffmpeg
  can't record the computer's own sound.

Frames a second (1 by default) and minutes a file (5) are on the same page. A file with sound is transcribed; a file
without sound is catalogued as a video straight away. Either way its keyframes get text read from the screen, faces
and the rest of the [video workflow](../nodes/video-workflows.md).

## When it can't record

The status line says why and what to do. The usual one is permission: allow Fusion (or the Terminal running it) in
**System Settings › Privacy & Security › Screen & System Audio Recording**, then start again.

## For developers

Settings are `<home>/capture.json`; the routes are `GET`/`PUT /api/capture` and `POST /api/capture/start|stop|pause|resume`.
New keys: `system_audio` (true or false) and `engine` (`auto` or `ffmpeg`). `GET` says under `platform` whether this
computer records through ScreenCaptureKit (`screencapturekit`) and under `status.left_out` what's cut out now. The
code is `rust/server/src/capture.rs` and `rust/server/src/capture/mac.rs` (ADR-115).
