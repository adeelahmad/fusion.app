# Voice chat

Talk to **Chats** (and the assistant) and hear the answer. Your words show while you speak, and the answer is read from
its first sentence, while the rest is still being written. What you say is heard on this computer: on a Mac by Apple's
speech recognition that runs on the Mac itself, everywhere else and for every other language by the speech model
transcription already uses. The answer is spoken by your Mac's own voices, by Fusion's own voices, or by the browser's.
Nothing you say is kept or sent to Apple.

## Talk

- **Push to talk** (the default): hold **Talk** under the question box, or hold **Space** while you're not typing,
  and speak. Let go to send. A quick click starts listening and the next click sends.
- **Hands-free**: press **Hands-free**, then **Listen**. Fusion listens; a pause of about a second sends what you
  said. While an answer is being worked on it waits, then listens again, so a whole conversation can go by voice.
- The first time, the browser (or the Fusion window) asks to use the microphone. On a Mac, if you said no, allow
  Fusion in System Settings › Privacy & Security › Microphone.
- While the microphone is on, a line above the question box says **Microphone on** with the words heard so far and a
  **Turn off** button. With push to talk, the microphone turns itself off half a minute after you stop talking.
- The words you said go in as the question, exactly as if you'd typed them.
- When the assistant asks you something before it goes on, answer yes or no by voice for things it looks up or changes
  and can undo. Deleting, sending, paying and running things on your computer always need a press.

## Talk about something

Press **Talk** on Home to start a conversation at once: Chats opens and listens, hands-free. On the page of a file, a collection, a
person or a topic, and beside anything you made, **Listen › Talk about it** does the same with that thing in hand. Its name shows
above the question box, and your first question is asked about it. The answers come from your files, with their sources.

## Hear the answer

An answer to a question asked by voice is read aloud (turn this off with **Speak answers to questions asked by
voice**). Citations, links and code are left out; the words are read sentence by sentence while they're written, so it
starts quickly.

To interrupt: start talking (hands-free), press **Talk**, press **Esc**, or press **Stop**. When you start talking, the
answer goes quiet first, so Fusion hears you and not itself. What you say over an answer that's still being written stops
it, and is asked next.

## Settings › Voice

| Setting | What it does |
|---|---|
| How you talk | Push to talk or hands-free. |
| Who hears you | **Whichever hears your language best** (the default): Apple's recognition on this Mac for the languages it has, Fusion's own model for the rest. **Always Fusion's own model** never uses Apple's. Windows and Linux always use Fusion's. |
| Speak answers | Read answers aloud when the question was asked by voice. |
| Voices from | **Fusion's own voices** (any system; 63 of them, made where Fusion runs: English, Chinese, Hindi, Japanese, French, German, Spanish, Italian, Portuguese, Dutch, Punjabi and Urdu; 125 to 160 MB for a language, 1.1 GB for Punjabi and Urdu, downloaded once), this computer's system voices through Fusion (macOS), or the browser's voices (any system, and when Fusion runs on another machine). |
| Voice | The voice answers are read in. **My voice** is there once you've [recorded it](#my-voice). Enhanced and premium voices sound best: add them in System Settings › Accessibility › Spoken Content › System voice › Manage Voices. |
| Pace | How fast answers are read, from 50% to 200%. |
| The language you speak | A language code such as `en`, `ur` or `pa`. Empty uses the transcription's language setting. |

**Try the voice** reads a sentence with what you picked.

## Languages

Apple's recognition on the Mac needs macOS 26 or later and knows ten languages: Cantonese, Chinese, English, French,
German, Italian, Japanese, Korean, Portuguese and Spanish. macOS downloads a language's model from Apple the first time it's needed; Fusion's
own model hears you until it's there. Fusion only uses the part of Apple's speech recognition that has no way to send
sound to Apple.

Urdu, Punjabi and Hindi aren't in it, so Fusion's own model hears those. With no language set, Apple's starts in your
system's language, and Fusion's model checks after two seconds that you're speaking it and takes over if you aren't.
The larger speech models hear Urdu and Punjabi far better than the small ones (Settings › Speech to text).

An answer is read in a voice that can read its writing. If this computer has no voice for it, Fusion says so instead of
reading nonsense: macOS has a voice for Hindi, and none for Urdu or Punjabi. Fusion's own voices read both: Punjabi in
Gurmukhi and Shahmukhi, and Urdu in Urdu letters or Roman Urdu. They take about 2 GB of memory while they speak. On a
computer without a strong processor, the first words can take several seconds.

## My voice

Fusion can read aloud in a copy of your own voice, in Urdu, Punjabi, Hindi and English.

1. Open **Settings › Languages and speech**, and under **My voice** press **Record my voice**.
2. Press **Start reading**, read the sentence aloud, and press **Done**. It says that this is your own voice and that Fusion
   may copy it, with four words picked at random this time.
3. Pick the language Fusion will read to you most, and read the passage as you normally speak, for at least 8 seconds.
   Record in the language you want to hear: a voice recorded only in English reads Urdu and Punjabi badly.

**My voice** is then the first voice wherever one is picked: voice chat, **Read aloud**, the voice studio and podcast episodes.

- **Only your own.** Both readings have to be one person's. If your archive knows the voice as someone else's, or knows your
  own voice and this isn't it, Fusion refuses. The check is good, not perfect: a close relative or a careful imitation could pass.
- **What's kept** is 192 numbers that describe the voice, and the words of your yes, on the computer Fusion runs on. The
  recordings aren't kept, and nothing is sent anywhere. **Delete my voice** removes the numbers; sound files you already made stay.
- **Marked as made by AI.** Every file made with it says so in its details (the comment field). Other programs can remove that.

## What it needs

- A speech model: Settings › Speech to text › Model (the one transcription uses, so it's usually set already). If
  it isn't, Settings › Voice says so and the microphone is off.
- An AI model for the answers (Settings › AI), as Chats always does.

## How it works

The page records 16 kHz audio and sends it four times a second to `POST /api/voice/hear`, which gives back the words so
far (`id` names what's being said, `next` marks a later piece, `last` ends it, `drop` forgets it). On a Mac they come from Apple's `SpeechAnalyzer`;
otherwise Fusion's built-in whisper.cpp hears what there is so far, over and over, and the whole of it at the end (the
model loads when you first open the microphone, `POST /api/voice/warm`). If Fusion restarts while you speak, the page
sends the whole recording to `POST /api/voice/transcribe` instead. Answers go to
`POST /api/voice/speak`, which speaks them with macOS's own speech synthesizer (the engine and voices `say` uses) and
sends back the audio: Fusion tries it in-process first and otherwise has `/usr/bin/say` write the file. With Fusion's
own voices picked, Kokoro, Pocket TTS or Phonon makes the audio inside Fusion instead (`{"engine": "kokoro"}`; the voices:
`GET /api/voice/voices?from=kokoro`), which works on Linux and Windows too. Settings are kept in `voice.json` in
Fusion's home (`GET /api/voice`, `PUT /api/voice/settings`, `GET /api/voice/voices`). ADR-131, ADR-155.

Punjabi, Urdu and your own voice are read by ZONOS3-Mini, in Rust, inside Fusion (`GET`, `POST` and `DELETE
/api/voice/mine`, `POST /api/voice/mine/agree`). ADR-181.

On an iPhone or iPad, see [Talk with Fusion in the app](iphone.md).
