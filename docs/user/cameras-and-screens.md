# Cameras and screens

**Record several cameras, microphones, screens and windows at once. Each keeps its own track, so afterwards you can
put them side by side, show one alone, or hear one microphone by itself.**

**What.** One panel that starts everything together and saves one ordinary video file. **Where.** **Capture › Cameras
and screens**. **Why.** A meeting, an interview or a lesson often has more than one camera and more than one person
talking. **How.** Tick what to record, look at the previews, press **Record**.

```mermaid
flowchart LR
  C["Cameras"] --> R["Recorder"]
  M["Microphones"] --> R
  S["Screens, windows, computer sound"] --> R
  R --> F["One video file, a track for each"]
  F --> L["Your library: transcript, people, pictures"]
```

*Everything stays on your computer.*

## Record

1. Open **Capture › Cameras and screens**.
2. Press **Allow…** beside anything your Mac hasn't let Fusion use yet, and say yes when macOS asks. For screens and the
   computer's sound, macOS wants Fusion opened again afterwards.
3. Tick what to record: any number of cameras, microphones, screens and single windows, and **the computer's sound** for
   the other side of a call.
4. Look at the live pictures and the sound levels. With more than one picture, press **Make main** on the one the
   recording should open with.
5. Tell everyone you're recording, and make sure they agree. You can write their names under **Who agreed?**; they're
   kept with the recording.
6. Press **Record**. **Stop and save** puts the file together and adds it to your library.

Press **Save these as a set** to keep what you ticked under a name, such as "Meeting" or "Interview". Next time, press the
set, then **Record**.

Nothing starts by itself. Opening the page doesn't turn a camera on: ticking something, pressing a set or pressing
**Show previews** does. While it records, a bar says so on every page, and the menu bar icon of Fusion.app says
**Recording** and has **Stop Recording**.

## If something goes wrong

- **A device is unplugged or stops.** Its tile says so and everything else goes on. Plug it back in and it carries on, with
  silence or a still picture where it was away.
- **Fusion or the computer stops.** What was recorded is on the disk already. Fusion puts it together at the next start.
- **The disk is nearly full.** The recording stops and is saved before the disk is full.
- **The computer can't keep up.** Before you start, Fusion checks and says so. Pick **Up to 1080p**, or fewer pictures.

## What a computer can keep up with

Measured on a MacBook with an M2 Max, with made-up pictures through the Mac's own video encoder. The Mac was busy with
other work at the time. Older Macs do less; the line above **Record** says what Fusion found on yours.

| At once | Pictures missed | Space for an hour |
|---|---|---|
| 1 camera and 1 screen | none | 3.7 GB |
| 2 cameras and 1 screen | none | 6.3 GB |
| 4 cameras and 2 screens | none | 12.4 GB |
| 2 cameras and 2 screens, all in 4K | 5.6% | 31.9 GB |

Several USB cameras on one hub can run out of USB bandwidth before the computer does. If one stays at "Starting…", plug it
into another port.

## Afterwards, on the recording's page

- **Picture:** **Side by side**, or one of them alone.
- **Sound:** **Everything**, or one microphone alone.
- **Who spoke at which microphone?** compares the microphones line by line, and says which speaker was mostly heard at
  which one. It helps you put a name to each speaker.

The file also plays in any other player. It opens with the main picture and all the sound; the other tracks are in the
player's track menu.

## What it can't record

- **Protected video.** Films from streaming services come out black, and Fusion doesn't work around that. macOS decides
  whether their sound is recorded.
- **Windows you keep private.** The apps and window titles listed in **Capture › Screen** are left out of a recorded
  screen here too.
- **From somewhere else.** Recording can only be started at the computer itself. A page open through your tunnel or on a
  phone can pause it or stop it. No AI can start, see or stop a recording.

| Computer | Cameras and microphones | Screens | Windows | Computer's sound |
|---|---|---|---|---|
| Mac | Yes | Yes | Yes | Yes |
| Windows | Yes | Yes | No | No |
| Linux | Yes | On X11 | No | Yes |

To record what you do all day in the background instead, use [screen capture](screen-capture.md).
