# Privacy

Fusion is software you run on your own computer. There is no Fusion account, no Fusion server and no Fusion
company that receives your data. This page says what Fusion keeps, where, what can leave your computer, and what
you control. It describes version 0.6.0, a public alpha.

## What Fusion keeps, and where

Everything is in Fusion's home folder on your computer (`~/.config/fusion` on a new install; an existing
`~/.config/pytts` is used where it already exists) and in the folders you add:

- the catalogue (SQLite): files, transcripts, speakers, people, tags, metadata, the knowledge graph, workflow runs;
- what models found: faces and their embeddings, voiceprints, picture and text embeddings, OCR text;
- datasets you make, their versions, and models or adapters you train;
- settings (in the OS's own place: a plist on macOS, the registry on Windows, XDG on Linux);
- secrets (AI keys, tokens, passwords) in the OS keychain (Keychain, Credential Manager, Secret Service) when it answers,
  else in files only you can read;
- if you turn them on: what you copy (clipboard history), what your screen showed, and what cameras and microphones you
  chose recorded;
- documents you filed under people, with their numbers hidden until you ask to see one, and how people are related.

You can **lock** the databases, the files Fusion makes or archives (email, datasets and models too), the default store and a vault for private files, with a key
that only this computer and you have ([how](docs/user/encryption.md)). It's off until you turn it on, and some files stay
readable, so we also recommend your system's disk encryption (FileVault, BitLocker, LUKS). Backups are always encrypted
(restic's format, opened by your recovery key or passphrase). A paired phone's calls are locked end to end.

## What can leave your computer

Only what a feature you turned on sends, to the service you chose. On a new install, one thing reaches the internet by
itself: **model and tool downloads** (pinned files, checked by hash) the first time a feature needs them. **DBpedia
lookups**, which type and link names in the knowledge graph, start off on a new install; turn them on in Settings
(*DBpedia*: *names* sends only a name, never your recordings). Installs from before 0.1.0 keep the setting they had,
which was *names*. To keep even the names at home, send DBpedia's questions to one of your own nodes running DBpedia
Spotlight in a sandbox VM (Settings › Knowledge graph). Every connection is listed in [docs/network.md](docs/network.md).

**Anonymous usage statistics are opt-in and off by default.** On first run the web app asks once; unless you say yes,
nothing is sent. If you do, once a day Fusion sends a random install id, its version, the operating system and
processor kind, whether it's a new install or an update, and how many times each part of the app was used, to Google
Analytics. Never file names, text, people, faces, voices, settings or anything in your library. Change it in
Settings › Privacy or with `fusion usage-stats off`; `FUSION_NO_USAGE_STATS=1` or `DO_NOT_TRACK=1` forces it off.
[docs/usage-stats.md](docs/usage-stats.md) lists every field. Fusion also counts, on your computer only, how often you
open and use each feature, so you can see it in Settings › What you use. That is never sent, and has its own switch
([docs/user/what-you-use.md](docs/user/what-you-use.md)). Fusion has **no crash reporting or update check**.
(The project's website, fusion.app.adeelahmad.net, uses Google Tag Manager to count visits and clicks, such as
downloads, links to GitHub and searches of the feature list; [docs/analytics.md](docs/analytics.md) lists every
event. The app itself loads nothing from Google.)

When you add a cloud AI provider, Fusion sends it the prompt a task needs: your question and the passages picked to
answer it, or what a workflow node sends. Fusion records each paid call's tokens and cost in its spend log, and
budgets can stop calls that would go over. Local models (built in, or Ollama and LM Studio) keep it all on your
computer.

## Sensitive processing is opt-in

| Processing | Default | Notes |
|---|---|---|
| Face recognition (matching faces to people) | **Off** | Faces can be found in pictures, but they are only matched to people once you turn recognition on. Local models only. |
| Voiceprints (who is speaking) | On for transcription | Local model; voiceprints stay in the catalogue. You name people; Fusion suggests, you confirm. |
| My voice (a copy of your own voice) | Off | Made only after you say yes aloud. 192 numbers and the words of your yes, kept with Fusion's keys on this computer. No recording is kept, and you can delete it any time. |
| Letting an AI act in Fusion | Ask and the assistant make changes that can be undone, and ask before they touch your files, delete, send or pay | You pick the mode. Keys, budgets, sign-in, your clipboard history, cameras and hidden numbers are out of its reach in every mode. |
| Clipboard history | **Off** | Passwords and apps you name are left out. No AI reads it. |
| Cameras, microphones and screens recorded together | **Off** | Only a press at the computer starts it, and every page says it's on. |
| Sync between your devices | **Off** | Sealed with your passphrase before it reaches the shared folder. |
| Screen recording | **Off** | Password managers and private browser windows are left out by default (cut out of the picture on macOS 15 and later, a pause elsewhere); old captures are deleted after the days you set. |
| Microphone in screen recording | **Off** | A separate switch. |
| Guessing gender and feelings from faces and voices | On | Models on this computer only. Each guess is marked "not confirmed yet" until you answer, can be corrected, and never leaves this computer unless you send it. Switch either off in **To review › What Fusion found**. |
| Guessing age, origin, health, beliefs or any other personal trait from faces or voices | **Never** | Fusion has no node for it and won't add one. |
| Cloud AI, Telegram, the tunnel for AI apps and for opening Fusion from anywhere, remote training, email accounts, storage remotes | **Off** | Each needs you to add it. |

Recording other people can be regulated where you live (consent to record calls and meetings, biometric data
laws). Fusion gives you the switches; using them lawfully is up to you.

## Deleting data

Deleting a file, recording or person in Fusion removes it from the catalogue and its indexes. Files in your own
folders are yours: Fusion never deletes them unless an action says so and you confirm (screen captures it made
itself are deleted after their keep-days). To remove everything, quit Fusion and delete its home folder, then remove
its Keychain items (they are named Fusion or pytts). Backups and anything you sent to a cloud service follow that
service's rules.

*Verification status:* deletion, backup and restore are covered by automated tests (restic itself checks and restores
the backups), but a full restore of a real archive onto a new computer has not yet
been rehearsed. See the [threat model](docs/threat-model.md) for what is and isn't verified.

## Questions and problems

Open an issue for privacy questions. Report anything that could expose someone's data privately, as
[SECURITY.md](SECURITY.md) says.
