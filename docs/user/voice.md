# Voice chat

Talk to **Ask** (and the assistant) and hear the answer. What you say is heard on this computer by the speech model
transcription already uses; the answer is spoken by your Mac's own voices, by Fusion's own voices, or by the
browser's. Nothing you say is kept.

## Talk

- **Push to talk** (the default): hold **Talk** under the question box, or hold **Space** while you're not typing,
  and speak. Let go to send. A quick click starts listening and the next click sends.
- **Hands-free**: press **Hands-free**, then **Listen**. Fusion listens; a pause of about a second sends what you
  said. While an answer is being worked on it waits, then listens again, so a whole conversation can go by voice.
- The first time, the browser (or the Fusion window) asks to use the microphone. On a Mac, if you said no, allow
  Fusion in System Settings › Privacy & Security › Microphone.
- The words you said go in as the question, exactly as if you'd typed them.

## Hear the answer

An answer to a question asked by voice is read aloud (turn this off with **Speak answers to questions asked by
voice**). Citations, links and code are left out; the words are read a few sentences at a time, so it starts
quickly.

To interrupt: start talking (hands-free), press **Talk**, press **Esc**, or press **Stop**.

## Settings › Voice

| Setting | What it does |
|---|---|
| How you talk | Push to talk or hands-free. |
| Speak answers | Read answers aloud when the question was asked by voice. |
| Voices from | **Fusion's own voices** (any system; 59 of them, made where Fusion runs: English, Chinese, Hindi, Japanese, French, German, Spanish, Italian, Portuguese and Dutch; 125 to 160 MB for a language, downloaded once), this computer's system voices through Fusion (macOS), or the browser's voices (any system, and when Fusion runs on another machine). |
| Voice | The voice answers are read in. Enhanced and premium voices sound best: add them in System Settings › Accessibility › Spoken Content › System voice › Manage Voices. |
| Pace | How fast answers are read, from 50% to 200%. |
| The language you speak | A language code such as `en`, `ur` or `pa`. Empty uses the transcription's language setting. |

**Try the voice** reads a sentence with what you picked.

## What it needs

- A speech model: Settings › Speech to text › Model (the one transcription uses, so it's usually set already). If
  it isn't, Settings › Voice says so and the microphone is off.
- An AI model for the answers (Settings › AI), as Ask always does.

## How it works

The page records 16 kHz audio and sends it to `POST /api/voice/transcribe`, which runs Fusion's built-in
whisper.cpp on it (the model loads when you first open the microphone, `POST /api/voice/warm`). Answers go to
`POST /api/voice/speak`, which speaks them with macOS's own speech synthesizer (the engine and voices `say` uses) and
sends back the audio: Fusion tries it in-process first and otherwise has `/usr/bin/say` write the file. With Fusion's
own voices picked, Kokoro or Pocket TTS makes the audio inside Fusion instead (`{"engine": "kokoro"}`; the voices:
`GET /api/voice/voices?from=kokoro`), which works on Linux and Windows too. Settings are kept in `voice.json` in
Fusion's home (`GET /api/voice`, `PUT /api/voice/settings`, `GET /api/voice/voices`). ADR-131.
