# Siri, Shortcuts and Apple Watch

Ask your Fusion something, or add to it, without opening the app: with your voice, from a shortcut, from another app's
link, or from your wrist.

!!! warning "New, and not tried on a device yet"
    Links, Siri's questions and the Shortcuts actions work in Apple's iPhone simulator. Nobody has spoken to Siri or used
    a real device yet, and the Apple Watch app has never run.

**What stays where.** Nothing new leaves your devices. A question goes to your own computer, as in
[the app](iphone.md), and the answer comes back. Siri itself is Apple's: Apple may hear the words you say to it, and
Siri speaks the answer. Your device must be [paired](iphone.md#pair-it-with-your-fusion) and the computer awake.

## Ask Siri

Siri knows these as soon as the app is on the device. There's nothing to set up.

| Say | Fusion |
|---|---|
| "Ask Fusion" | Asks what you want to know, then answers from your files. Without an AI model it reads you the closest match |
| "Search Fusion" | Asks what to look for, then says how much it found and reads the first |
| "Add to Fusion", "Tell Fusion something" | Asks for the note and keeps it in your library |
| "Add a to-do to Fusion", "Add to my Fusion list" | Asks what there is to do, and puts it in your [to-dos](todos.md) |
| "What's on my Fusion list" | Says how many to-dos you have, and the first three |
| "Add a project to Fusion" | Asks for its name and makes the project |
| "Record in Fusion" | Opens the app and starts recording |
| "What's waiting in Fusion" | Says what waits for your yes or no, and how many faces have no name |
| "Catch me up in Fusion" | Says what you told people you'd do, and what to ask them ([Catch up](catch-up.md)) |

- **Say the first part, then wait for the question.** Siri doesn't take your question in the same sentence: Apple
  lets an app name fixed phrases only.
- **The device must be unlocked.** Siri asks you to unlock it first, since an answer can hold anything in your library.
- **Approving isn't in Siri's list**, because a word can be misheard. Do it in the app or on your Apple Watch.
- While your computer is away, you hear what it answered last, and that it's from earlier. A note, to-do or project, a
  yes or a no waits on the device and goes once the computer is back.

The same phrases are in Spotlight, and an iPhone with an Action button can run any of them: **Settings › Action Button ›
Shortcut**.

## Use it in Shortcuts

In the Shortcuts app, search for **Fusion** when you add an action.

| Action | Gives |
|---|---|
| **Ask Fusion** | The answer as text |
| **Search Fusion** | A list of results. Each has a name, a kind, a text and a link |
| **Add a note to Fusion** | What happened, as text |
| **Add a to-do to Fusion** | The same. It goes in the project or area you name |
| **Add a project to Fusion**, **Add an area to Fusion** | The same |
| **What's on my list in Fusion** | Your open to-dos as text, the soonest due first |
| **Add files to Fusion** | The same. Takes photos, recordings, documents: anything an action before it gives |
| **Add a web page to Fusion** | The same |
| **Get what I copied on my computer** | The newest text of your clipboard history. Turn on **Clipboard history** for the device first |
| **Open in Fusion** | Opens one result's page |
| **Start recording sound**, **Pause or continue recording**, **Stop recording** | Also with the device locked (iOS 18 or newer for starting). See [Record](recording-on-iphone.md) |
| **Record in Fusion**, **What's waiting in Fusion**, **Catch up with people** | As with Siri |

Some to start from:

- **Every morning at 8:00:** Catch up with people › Speak text.
- **From any app's Share button:** Add files to Fusion, with **Show in Share Sheet** turned on in the shortcut's details.
- **Before a call:** Ask for input › Ask Fusion › Show result.

## Use it from another app

Apps like Drafts, Bear or a web page can open a link to Fusion. They follow
[x-callback-url](https://x-callback-url.com), so an app can get the answer back.

| Link | Does |
|---|---|
| `fusion://x-callback-url/ask?q=…` | Answers a question |
| `fusion://x-callback-url/search?q=…&limit=5` | Searches |
| `fusion://x-callback-url/add?text=…` or `add?url=https://…` | Adds a note or a web page |
| `fusion://x-callback-url/todo?text=…&home=…` | Adds a to-do. `home` is a project's or area's name, and can be left out |
| `fusion://x-callback-url/project?name=…` or `area?name=…` | Adds a project or an area |
| `fusion://x-callback-url/record` | Opens Capture. You press Record |
| `fusion://x-callback-url/open?screen=…` | Opens `home`, `library`, `people`, `capture`, `review`, `todos`, `catch-up`, `alerts` or `dictionary` |

Write what you look for the way links need it: `rent%20due` for "rent due".

**To get an answer back**, add the other app's own link as `x-success`. Fusion opens it with what it found:

```
fusion://x-callback-url/ask?q=when%20is%20the%20rent%20due&x-source=Drafts&x-success=drafts://create
```

| Added to `x-success` | Holds |
|---|---|
| `text` | The answer, or the results as lines |
| `found` | The results as JSON: `id`, `title`, `detail`, `text`, `link` |
| `kept=1` | What was added waits on the device |

`x-error` gets `errorCode` and `errorMessage`. `x-cancel` is opened when you say no.

### What a link may do

iOS doesn't tell Fusion which app opened a link, so Fusion asks you.

- **A link that wants an answer** shows the question and where the answer goes. Pick **Allow once**, **Always allow
  this app** or **Don't allow**. An app is known by its links' first part, like `drafts://`, not by the name it gives.
- **A link that adds something** shows it first, each time.
- **Answers never go to a web page**, only to an app on the device.
- To stop an app you allowed for good, open **More › Set up** and tap it under **Apps that get answers**.

## Use it on a Mac

Fusion.app on your Mac has the same Siri phrases, Shortcuts actions and links. There's nothing to pair: it asks the
Fusion on that Mac, and works offline.

- **Record in Fusion** opens Capture, where you press Record.
- **A link that wants an answer** is asked about each time. There's no "always" on the Mac.
- The actions come with a Fusion.app built where Xcode is installed (`make desktop`). Without Xcode, only links work.

## Use it on Apple Watch

The Watch app comes with the iPhone app: when `make iphone WATCH=1` has put Fusion on an iPhone with a paired Apple Watch, open
the **Watch** app on the iPhone and press **Install** beside Fusion. It needs watchOS 10 or newer.

| Screen | Does |
|---|---|
| **Ask** | Say or write a question, read the answer and its sources. Turn on **Say answers aloud** to hear them |
| **Record** | [Records with the Watch's microphone](recording-on-iphone.md#on-apple-watch), wrist down too. The recording goes to your iPhone, then to Fusion |
| **Add** | A to-do, a note, a project or an area. Say or write it |
| **To-dos** | What there is to do. Tap one to tick it off |
| **Swipe** | [The quickest game](games.md): something Fusion found, right or not. Swipe or tap **Yes**, **No** or **Not sure**, and **Undo** |
| **To review** | What waits for you, with **Approve** and **Reject** |
| **Catch up** | What to do for people, and what to ask them |

**On the Watch face**, hold the face, tap **Edit**, and pick Fusion for a place on it: **Ask Fusion**, **Record**, **Add to
Fusion** or **To-dos**. A tap opens that screen; Record starts at once. They show no text of yours.

Siri on the Watch knows the same phrases as on the iPhone, and opens the Watch app to answer.

**The Watch asks through your iPhone**, so the iPhone must be near and have been unlocked since it started; it can stay
in your pocket. What you record or add doesn't need that: it waits on the Watch and goes across later. The Watch may do what
[its iPhone may do](iphone.md#what-a-device-may-do), and nothing else.

## What a free Apple account changes

All of the above works with a free account. Three things follow from it:

- The app and the Watch app stop opening after 7 days, and Siri's phrases stop with them. Run `make iphone WATCH=1` again (without `WATCH=1` if you don't use the Watch app).
- Apple's servers send no notices for Fusion, so [your device makes them itself](iphone.md#outside-the-app), when iOS lets it
  look.
- Apple's older SiriKit needs a paid account, so Fusion doesn't use it. That one would let you say "send a message with
  Fusion"; nothing on this page needs it.

## If something doesn't work

| You see | Do |
|---|---|
| Siri searches the web instead | Open Fusion once after installing it, then say "Ask Fusion" and wait for the question |
| "Pair this device with your Fusion first" | Pair it: **More › Set up** in the app |
| "Kept for now" | Your computer didn't answer. Open the app while it's awake |
| Nothing found, or a match instead of an answer | An answer needs an AI model: **Settings › AI** on your computer |
| "Nothing in your Fusion has those words. The closest is …" | No file has what you said, so it tells you the nearest one in meaning, which may have nothing to do with it. Try other words |
| "This link wants Fusion's answer sent somewhere that isn't an app" | `x-success` must be an app's own link, like `drafts://…` |
| "Your iPhone is out of reach" on the Watch | Bring the iPhone closer, and unlock it once if it was restarted |
| No Fusion in the iPhone's Watch app | It was built without the Watch part. In Xcode › Settings › Components, install watchOS, then run `make iphone WATCH=1` |
