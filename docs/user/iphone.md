# iPhone and iPad: the app and its keyboard

Fusion on your iPhone and iPad, in two parts:

- **The app**: search or ask your archive, look through your library and people, record, add photos and files, and
  answer what waits for you.
- **The keyboard**: in any app it suggests the names and spellings in your dictionary, turns a shortcut into a whole
  text, works out sums and dates as you type them, rewrites your text with AI, and searches your archive so you can
  insert what you find.

!!! warning "New, and not tried on a real device yet"
    The app and its keyboard work in Apple's iPhone and iPad simulator, but nobody has used them on a real iPhone or
    iPad yet.

**What stays where.** Your dictionary and snippets are kept on the device, so they work without a connection. Your
archive and clipboard history stay on your computer: the device asks for them, so the computer has to be awake with
Fusion running. What you record or add on the device is kept there until your computer has it.

## Put it on your device

You need a Mac with Xcode and an Apple account; a free one is enough.

1. In Xcode, open **Settings › Accounts** and add your Apple account.
2. Connect the iPhone or iPad with a cable, unlock it and tap **Trust**.
3. On the device, turn on **Settings › Privacy & Security › Developer Mode**.
4. In Fusion's folder on the Mac, run `make iphone`.
5. On the device, allow the app in **Settings › General › VPN & Device Management**.

With a free Apple account the app stops opening after 7 days. Run `make iphone` again to renew it; your dictionary and
pairing stay.

## Pair it with your Fusion

The device reaches your computer over a Cloudflare tunnel or the mesh. Turn one on first:

- **Your own Cloudflare tunnel** (Settings › Sign-in and remote access): works anywhere, and the address stays.
- **The mesh** (Settings › Mesh): private, through the Mobile Nebula app. The device must be on the mesh.
- **A quick tunnel** works too, but its address changes each time it starts, and then you pair again.

With both a tunnel and the mesh on, the device tries the tunnel first.

Whichever it is, what the device and your computer say to each other is locked for the two of them, end to end: Cloudflare
passes it on and can't read it. It sees that there was a call, when, and how big it was.

A device paired before Fusion could do this locks its calls after its next contact, by itself. To be sure nobody stood in
between at that moment, unpair it and pair it again: the code on your screen carries your computer's key.

There are two locks, one inside of the other. The second is ML-KEM, which a future quantum computer isn't known to open, so a
call someone keeps today stays closed then too. It needs the newest app and the newest Fusion, and turns on by itself. If you
go back to an older Fusion after that, the device can't reach it until you update again.

1. On the computer, open **Capture › Phone** and press **Pair a device**.
2. Point the device's camera at the code and tap the link. Fusion opens and pairs.

The code works once, for 10 minutes. No camera at hand? Press **Copy the link instead**, get the link to the device,
and tap **Paste the pairing link** in the app's **More › Set up**.

## Use the app

| Tab | What it's for |
|---|---|
| **Home** | One box to search or ask anything. Under it: your latest searches, and how many things wait for you |
| **Library** | Everything you keep, newest first, by day. Pick recordings, videos, pictures, documents or email, or go by homes, collections, tags, kinds, days, or topics and places |
| **Capture** | Record sound, film, record the screen, take photos, scan paper, add photos, videos and files, paste a link to a web page. Below: what Fusion works on now, and which folders it watches |
| **People** | Everyone Fusion knows by voice or face, voices and faces still to be named, and catching up with people |
| **More** | What waits for you, alerts, your dictionary, setting up, and every other page of Fusion |

**To talk with Fusion**, tap the microphone at the top of any screen (⇧⌘T on an iPad's own keyboard). Ask out loud: your
words show while you speak, a pause sends them, and the answer is read from its first sentence. Speak over it to stop it
and ask the next thing. **Microphone on** shows, with a red dot, for as long as it is; it turns off when you close the
screen or leave the app. You can type as well: that answer isn't read out. A conversation here only looks things up. It
can't change, send or delete anything.

An iPhone or iPad with iOS 26 hears ten languages by itself (Cantonese, Chinese, English, French, German, Italian,
Japanese, Korean, Portuguese and Spanish). Every other language, such as Urdu and Punjabi, and all of them on an older
device, your own computer hears. Your voice never goes to Apple. The device's own voices read the answer; there's none
for Urdu or Punjabi, and then it's only shown.

On an iPad, the library and people show the list and the details side by side.

**Results** come like on Fusion's own search page: an answer when you asked a question, with its sources numbered, then
people, files and pictures. The [search operators](search.md) work here too.

**To sort or narrow a list**, in the library or the results, tap **Sort and filter**: by time, person, language, length,
tag, collection or folder. What you picked stays above the list; tap it to change it.

**To do one thing with several files**, tap **Choose files**, tap each one, then **With 3 files** at the top: add them to
a collection, tag them, or put them in a home.

**A recording** opens with its text. Tap a line to play it from there, and the text follows the sound. Change the
speed or skip in the bar at the bottom; it plays on with the screen locked. In a recording you can also:

- tap who's speaking to name or correct them;
- hold a line to fix it, add one, delete it or copy it;
- open its chapters, find words in it, and read what the AI wrote or ask for a summary, tasks or minutes;
- share the text, or put the recording in a home, a collection or under a tag.

**To review** lists what waits for you: voices and faces to name, homes, kinds, email, documents to file or
running out, possible doubles, answers to check and approvals. The **More** tab shows how many. Hear a voice before you name it. After each answer, **Undo**
takes it back.

**Birthdays**: **More › People › Birthdays** has everyone's, the nearest first. Add one in a line, such as "Omar Rivers, 3 April
1990". Your phone reminds you a week before and on the day, even when your computer is off.

**Family documents**: **More › People › Documents** adds them by **Scan**, **Files**, **Photos** or **Camera**, and
**Capture** does too. Fusion says what it is, whose, and when it runs out, and **File it** puts it under that person. The same
page has all of them, by section, and **Change the sections and kinds**; each person's page has theirs. Numbers such as a passport's stay hidden; open the file to read them.
[More about documents and family](papers.md).

**Family**: on a person's page, tap **Add … family or friends**, pick what they are, then who. **More › People ›
Family** shows everyone, and asks about what seems to follow.

**A person's page** has their voice and faces, homes, the words they use and what to catch up on. Rename them there, or
merge two entries that are one person.

**Your own fields** (Settings › Fields on the computer) show on recordings, people, collections and topics. Tap one to
fill it in. Fields that link to other things are filled in on the computer.

**To add something**, use **Capture**: record sound, film, record the screen, take a photo, scan paper into one PDF, or
add photos, files or a link. [Record on iPhone, iPad and Apple Watch](recording-on-iphone.md) has all of recording: from
the lock screen, without a connection, and what iOS doesn't allow.

**To send your photos by themselves**, open **More › Set up › Send new photos by itself**, let iOS show Fusion your photos,
and pick **All of them** or **Only new ones from now on**. Each photo and video goes to your own computer once, as it was
taken, a Live Photo with its moving part. Ones your Fusion has already aren't sent again. They go when the app is open and
when iOS gives it time in the background, most often while the device charges, and only over Wi-Fi until you turn on
**Over mobile data too**. Fusion never changes or deletes a photo on the device. This hasn't been tried on a real device
yet.

**All your photos by day**, also the ones from your computer, are under **More › Photos & videos**, with your favourites,
videos, screenshots, what you put away, and this day in other years. [More about photos](photos.md).

**From another app**, tap **Share** and pick **Fusion** (the first time, under **More**): files, photos, web pages or
words. They're kept on the device, then sent. If you like, add a **note, people, tags** or a **collection** before you
tap **Done**. Touch nothing and it closes by itself.

**To look something up from another app**, select words, or pick a file, tap **Share** and pick **Search in Fusion** in
the list below the apps. Your results open over the app you're in, and **Done** takes you back. For a file, it opens
Fusion's own copy of it, whatever it's called, or says that Fusion doesn't have it.

**In the Files app**, go to **On My iPhone › Fusion › Send to Fusion** and put files or whole folders there. The next time
you open Fusion they're sent, and they leave the folder.

What you add goes to your computer at once when it answers. If it doesn't, it's listed under **Waiting to be sent** and
goes the next time you open the app, or in the background when iOS allows it, most often while the device charges. A long
video goes on from where it stopped. On the computer the files are in `from-devices` in Fusion's folder, a folder for
each day.

**For typing**, under **More**: **Suggested words** are names and lines from your archive to add to the dictionary with a
tap. **Clipboard** lists what you copied on your computer, once you allow it there; tap one to copy it here.

**With an iPad's own keyboard**, hold **⌘** to see the shortcuts: ⌘F to search, ⌘1 to ⌘5 for the tabs, ⇧⌘N to record,
⇧⌘R for what waits, ⇧⌘T to talk.

**Every other page of Fusion** is under **More › All of Fusion**, listed as on the computer: the assistant, Teach,
Automate, Settings and the rest. Those with a window beside them are your computer's own pages, shown inside the app.
They open once you have [opened Fusion to the internet](remote-access.md) behind a sign-in; you sign in once.

**Games**, in **More**, asks what's right in what Fusion found, [as five short games](games.md).

**Without opening the app**, ask Siri, build a shortcut, link to Fusion from another app, or use your Apple Watch:
[Siri, Shortcuts and Apple Watch](siri-shortcuts-watch.md).

### Outside the app

Each of these is an extra: Fusion works the same without it. They haven't been tried on a real device yet.

| Where | What Fusion does there |
|---|---|
| **The search of your device** (swipe down on the Home Screen) | Finds your 1,000 newest files and the people in your library by name. A tap opens them in Fusion |
| **Widgets** | **To-dos**, where you tap a circle to tick one off, **To review**, **Ask** and **Record**. On the Home Screen and the lock screen. A Mac shows an iPhone's widgets on its desktop too |
| **Control Centre and the Action button** (iOS 18 or newer) | **Record**, **Ask Fusion**, **Talk with Fusion** and **Fusion's to-dos** |
| **Notices** | One when something waits for your yes or no, with **Approve** and **Reject** when it's a single thing, and one at 9:00 on the day a to-do is due |
| **The app's icon** | Hold it for **Search or ask**, **Record**, **Talk with Fusion** and **To-dos** |
| **Your other devices** (Handoff) | Go on with the screen you have open: in the app on an iPad or iPhone, or in the Mac's browser once you've [opened Fusion to the internet](remote-access.md) |

**Notices are off until you turn them on:** More › Set up › **Tell me what waits and what's due**. Your device asks your
computer itself, and iOS decides when, from how often you use the app. It can take hours. To hear about an
important email or an approval in seconds, on your Apple Watch too, [turn on notices on your phone](notifications.md#on-your-phone-and-watch)
as well: it uses Fusion on your Home Screen instead of the app. A to-do's notice is on time, as
long as the app has seen the to-do before.

**To keep Fusion quiet in a Focus**, open **Settings › Focus**, pick one, tap **Add Filter › Fusion** and turn on **Quiet**.
What waits is told once the Focus is over. A to-do due that day still tells you; the Focus itself can silence it.

**Answers while your computer is away.** On an iPhone 15 Pro or newer, or an iPad with an M chip or A17 Pro, with iOS 26 and Apple
Intelligence on, Apple's model on the device answers from the pages you opened before. The answer says so. It works
offline and nothing is sent. Other devices show the pages that match instead. Turn it off with More › Set up ›
**Answer here while your computer is away**.

**To take your files out of the device's search**, turn off More › Set up › **Your files in this device's search**. They
leave it at once, and also when you unpair.

### When your computer isn't connected

The app keeps working, and a line on top says **Your computer isn't connected**:

- **What you opened before is still there**, with the time it was saved. The app keeps up to 200 MB of pages and small
  pictures on the device. Recordings to play and whole files aren't kept, so those need the computer.
- **Changes wait on the device** and the line counts them: names, notes, tags, approvals and the rest. A page shows a
  change once your computer has it.
- **Recordings, photos and files** you add wait too.

When the computer answers again, the app sends everything in the order you did it and loads the page anew. You don't
press anything. Each change counts once, even if the connection broke halfway. If your computer won't take a change, for
example because the file is gone by then, the app tells you which and why.

If you moved to a new computer with a backup, the app follows the new one and passes over the old one, should that wake
up later.

### What a device may do

Capture › Phone on your computer has three switches for each device:

| Switch | Lets the device | At first |
|---|---|---|
| **Library** | Search and open your files, people and alerts | On when you pair |
| **Add and change** | Add recordings and files, name voices and faces, fix text, put things in order, approve or reject | On when you pair |
| **Clipboard history** | See what you copied on the computer | Off |

A device you paired before this version has **Library** and **Add and change** off: turn them on there.

## Turn on the keyboard

In the app, **More › Set up** has these steps too:

1. Open **Settings › General › Keyboard › Keyboards › Add New Keyboard** and pick **Fusion**.
2. Tap **Fusion** there and turn on **Allow Full Access**.
3. In any app, hold the globe key and pick **Fusion**.

iOS warns that Full Access lets a keyboard send what you type. Fusion's keyboard doesn't: it needs Full Access to
read your pairing and reach your own computer. It sends the words you search for, and the text before the cursor (or
the text you selected) when you tap the pencil. Both go to your Fusion alone, never as you type. Without Full Access it
still types, checks spelling and suggests, but can't search your archive, rewrite or add words. For passwords, iOS always shows its own keyboard.

## Use the keyboard

| To | Do |
|---|---|
| Use one of your words | Type its start and tap it on the bar above the keys |
| Expand a snippet | Type its shortcut (like `;addr`), then a space. Delete right after puts back what you typed |
| Search your archive | Tap the Fusion button on the left, then **Search your archive**, and type. Tap a result to insert it |
| Insert something you copied on your computer | Tap the Fusion button: the newest clips are under **Copied**. Search to find older ones |
| Fix spelling | Tap the Fusion button. The number on it says how many words look wrong. Tap one, or **Fix all** |
| Rewrite your text with AI | Tap the pencil on the right. Read what it wrote, then tap **Use it** |
| Choose a tone or a template | Touch and hold the pencil and pick one, or say what you want in your own words |
| Say it instead of typing | Tap the microphone beside the pencil. Fusion opens and listens; go back to your app, keep talking, and tap **Done** on the keyboard |
| Add a word | Type it and tap **＋** beside it, or select any text and tap **＋** |
| Add a snippet, or a shortcut | In the app, **More › Dictionary**, then **+** |

### What the bar suggests as you type

Beside your own words, the keyboard works some things out by itself, on the device and without a connection. It offers
them on the bar, and nothing changes until you tap one.

| Type | It offers |
|---|---|
| `12*4.5` | `54`, or `=54` after it |
| `2500` | `two thousand five hundred`, `2.5K`, `2,500` |
| `0412345678` | `0412 345 678` |
| `name@` | `gmail.com`, `outlook.com`, `icloud.com` |
| `10 km`, `40C`, `30mph` | `6.21 miles`, `104°F`, `48.28 km/h` |
| `4/5` | `4 May`, or `April 5` where the month comes first |
| `happy` | 😊 😁 🥳 |

### The pencil: tones and templates

A tap on the pencil corrects your text, unless you pick another template for it. The AI on your own computer writes it, so the
computer has to be awake. Nothing in your text changes until you tap **Use it**.

Touch and hold the pencil for the whole menu: correct, shorten, make it formal or friendly, turn it into an email, and
your own templates. Pick **Say what you want…** to write your own instruction, then **Keep prompt** if you want it in the
menu next time.

To choose what a tap does, which ones the menu lists, and to write your own:

- on the device, **More › AI writing**;
- on the computer, **Capture › Dictionary › AI writing**, where you can also try each one on a text.

The keyboard sees only the text near the cursor, because iOS gives it no more. For a long text, select the part you mean.

### Dictation

iOS gives no keyboard the microphone, so Fusion's app listens for it:

1. Tap the microphone. Fusion opens and starts listening. The first time, iOS asks if it may use the microphone.
2. Swipe right along the bottom edge of the screen to go back to your app, and keep talking. The keyboard shows your words
   as you say them.
3. Tap **Done** on the keyboard. The words go in at the cursor. Delete, pressed next, takes them out again. **Cancel**
   throws them away.

iOS shows its orange dot for as long as Fusion listens. It stops by itself after a minute without a new word, and after
15 minutes in all. Fusion never starts listening from a link or another app: only just after you tapped the microphone on
its keyboard. What you say is heard by the device or your own computer, as when you [talk with Fusion](#use-the-app), and
the sound isn't kept. The words stay on the device until the keyboard has put them in.

What you add on the device goes to your Fusion, and the other way, each time the app or the keyboard opens. When the
same entry changed in both places, the newer change wins.

## If the device is lost

In **Capture › Phone**, press **Unpair** beside it. It can't reach your Fusion from that moment. The
dictionary stays on the device, behind its passcode, until the app is deleted.

## If something doesn't work

| You see | Do |
|---|---|
| "A phone can't reach this Fusion yet" | Turn on a tunnel or the mesh, as above |
| "Your computer isn't connected" stays | Wake the computer and check that Fusion runs and the tunnel or mesh is on. Pull the page down to try again |
| The search says your Fusion can't be reached | Wake the computer and check that Fusion runs and the tunnel or mesh is on |
| The app says this device isn't paired, and it was | It was unpaired on the computer. Pair it again; your dictionary is still there |
| "Something answered, but not the Fusion this device is paired with" | Update Fusion on the computer: one from before calls were locked can't read them. If it stays, or you moved to a new computer, unpair the device and pair it again |
| "This device's clock and your computer's are more than five minutes apart" | Set both to set the time by themselves |
| "Your computer has another space open" | A device belongs to the [space](namespaces.md) it was paired in. Open that space on the computer |
| "This device can't open your library", or it can look but not change | Turn on **Library** or **Add and change** for it in Capture › Phone |
| **Share** doesn't show Fusion | At the end of the row of apps, tap **More** and turn on **Fusion** |
| The keyboard stays on "Opening Fusion…" | Open the Fusion app yourself within a minute: it starts listening. Then go back |
| A file stays under **Waiting to be sent** | Open the app while your computer is awake. **Remove** takes it back |
| The app doesn't open | A free Apple account's 7 days are over: run `make iphone` again |

The keyboard types in English letters (QWERTY) for now. It suggests entries in any language.
