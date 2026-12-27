# iPhone and iPad: the app and its keyboard

Fusion on your iPhone and iPad, in two parts:

- **The app**: search or ask your archive, look through your library and people, record, add photos and files, and
  answer what waits for you.
- **The keyboard**: in any app it suggests the names and spellings in your dictionary, turns a shortcut into a whole
  text, and searches your archive so you can insert what you find.

!!! warning "New, and not tried on a device yet"
    The app is built and its logic is tested, but nobody has used it on an iPhone or iPad yet.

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

- **Your own Cloudflare tunnel** (Settings › MCP and remote access): works anywhere, and the address stays.
- **The mesh** (Settings › Mesh): private, through the Mobile Nebula app. The device must be on the mesh.
- **A quick tunnel** works too, but its address changes each time it starts, and then you pair again.

With both a tunnel and the mesh on, the device tries the tunnel first.

1. On the computer, open **Settings › iPhone and iPad** and press **Pair a device**.
2. Point the device's camera at the code and tap the link. Fusion opens and pairs.

The code works once, for 10 minutes. No camera at hand? Press **Copy the link instead**, get the link to the device,
and tap **Paste the pairing link** in the app's **More › Set up**.

## Use the app

| Tab | What it's for |
|---|---|
| **Home** | One box to search or ask anything. Under it: your latest searches, and how many things wait for you |
| **Library** | Everything you keep, newest first, by day. Pick recordings, videos, pictures, documents or email |
| **Capture** | Record, add photos and videos, add files, paste a link to a web page. Below: what Fusion works on now, and which folders it watches |
| **People** | Everyone Fusion knows by voice or face, and faces still to be named |
| **More** | What waits for you, alerts, your dictionary, setting up, and the rest of Fusion in the browser |

On an iPad, the library and people show the list and the details side by side.

**Results** come like on Fusion's own search page: an answer when you asked a question, with its sources numbered, then
people, files and pictures. The [search operators](search.md) work here too.

**A recording** opens with its text. Tap a line to play it from there. It plays on with the screen locked.

**To add something**, use **Capture**. It goes to your computer at once when it answers; if it doesn't, it's listed
under **Waiting to be sent** and goes the next time you open the app. Keep the app open while a long video is sent:
iOS stops an app soon after you leave it. On the computer the files are in `from-devices` in Fusion's folder, a folder for each day.

**The rest of Fusion** (the assistant, Teach, Automate, Settings) opens in the browser, once you have
[opened Fusion to the internet](remote-access.md) behind a sign-in.

### What a device may do

Settings › iPhone and iPad on your computer has three switches for each device:

| Switch | Lets the device | At first |
|---|---|---|
| **Library** | Search and open your files, people and alerts | On when you pair |
| **Add and change** | Add recordings and files, name faces, approve or reject | On when you pair |
| **Clipboard history** | See what you copied on the computer | Off |

A device you paired before this version has **Library** and **Add and change** off: turn them on there.

## Turn on the keyboard

In the app, **More › Set up** has these steps too:

1. Open **Settings › General › Keyboard › Keyboards › Add New Keyboard** and pick **Fusion**.
2. Tap **Fusion** there and turn on **Allow Full Access**.
3. In any app, hold the globe key and pick **Fusion**.

iOS warns that Full Access lets a keyboard send what you type. Fusion's keyboard doesn't: it needs Full Access to
read your pairing and reach your own computer, and it sends only the words you search for, to your Fusion alone.
Without Full Access it still types and suggests from the dictionary on the device, but can't search your archive or
add words. For passwords, iOS always shows its own keyboard.

## Use the keyboard

| To | Do |
|---|---|
| Use one of your words | Type its start and tap it on the bar above the keys |
| Expand a snippet | Type its shortcut (like `;addr`), then a space. Delete right after puts back what you typed |
| Search your archive | Tap the magnifier and type. Tap a result to insert it |
| Insert something you copied on your computer | Tap the magnifier: the newest clips are listed. Type to search the rest |
| Add a word | Type it and tap **＋** beside it, or select any text and tap **＋** |
| Add a snippet, or a shortcut | In the app, **More › Dictionary**, then **+** |

What you add on the device goes to your Fusion, and the other way, each time the app or the keyboard opens. When the
same entry changed in both places, the newer change wins.

## If the device is lost

In **Settings › iPhone and iPad**, press **Unpair** beside it. It can't reach your Fusion from that moment. The
dictionary stays on the device, behind its passcode, until the app is deleted.

## If something doesn't work

| You see | Do |
|---|---|
| "A phone can't reach this Fusion yet" | Turn on a tunnel or the mesh, as above |
| The search says your Fusion can't be reached | Wake the computer and check that Fusion runs and the tunnel or mesh is on |
| The app says this device isn't paired any more | It was unpaired on the computer. Pair it again; your dictionary is still there |
| "Your computer has another space open" | A device belongs to the [space](namespaces.md) it was paired in. Open that space on the computer |
| "This device can't open your library", or it can look but not change | Turn on **Library** or **Add and change** for it in Settings › iPhone and iPad |
| A file stays under **Waiting to be sent** | Open the app while your computer is awake. **Remove** takes it back |
| The app doesn't open | A free Apple account's 7 days are over: run `make iphone` again |

The keyboard types in English letters (QWERTY) for now. It suggests entries in any language.
