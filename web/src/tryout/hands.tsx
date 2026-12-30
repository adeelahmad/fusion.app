// The checks of "Try everything" that need a person: hands, a permission, a device or an account. Each says what you
// should see, so that anyone can say whether it works. Add one by adding an entry: what needs nothing else comes first,
// then what macOS asks permission for, and what needs another device or an account is on the optional list.
import type {TryPart} from './steps';

const MAC = 'a Mac, with Fusion.app open';

const PERMIT: TryPart['steps'][number] = {
  id: 'allow', title: 'Say yes to macOS once', minutes: 3, needs: 'a Mac. Open Fusion.app itself, not Fusion from Terminal',
  why: 'Then nothing further down stops to ask.',
  todo: [
    'In Cameras and screens, press Allow… beside the cameras, the microphones and the screens, and say yes.',
    'In System Settings, open Privacy & Security › Accessibility and turn Fusion on.',
    'Search System Settings for Extensions, and turn Fusion on under Sharing and under Finder.',
    'Quit Fusion and open it again: macOS wants that for the screen.'
  ],
  see: 'No Allow… button is left in Cameras and screens. You can turn each of these off again in the same places.',
  href: '/capture/record', open: 'Open Cameras and screens'
};

export const HANDS: TryPart = {id: 'hands', title: 'With your own hands', about: 'Fusion can’t check these by itself. They’re a minute or two each. On a Mac, the ones that need a permission say which, so you can give it once and go on.', steps: [
  {
    id: 'drop', title: 'Drop a file of your own', minutes: 2,
    why: 'Yours, not ours.',
    todo: ['Open Capture and drop any photo or PDF on it. It goes in with the Hartleys, not in your own files.'],
    see: 'It’s read within a minute or two, and a word from it finds it in Search.',
    href: '/capture', open: 'Open Capture'
  },
  {
    id: 'chat', title: 'A chat, voice messages and all', minutes: 3, needs: 'a chat exported from WhatsApp or Telegram',
    why: 'Years of what you told each other, and today you can only scroll it.',
    todo: ['In WhatsApp, open a chat, choose Export chat, and get the .zip to this computer.', 'Drop the .zip on Capture, and search for a word from it.'],
    see: 'The chat reads day by day, with who said what. The voice messages in it are recordings of their own, and get written down.',
    href: '/capture', open: 'Open Capture'
  },
  {
    id: 'chats-in', title: 'Your chats from ChatGPT, Claude or Gemini', minutes: 3, needs: 'the zip one of them sends you. Ask for it first: it can take from minutes to a week',
    why: 'Years of questions and answers, on your own computer, with a search that finds them.',
    todo: ['On Chats, press Import, pick the app and choose the zip.', 'In Search your chats, type a word you remember.', 'Open a chat and ask one more question.', 'Import the same zip again.'],
    see: 'Your chats, with their own dates and From ChatGPT on each. The second time nothing comes twice. Undo in the import window takes them all back out.',
    href: '/chats?do=import-chats', open: 'Open Import'
  },
  {
    id: 'oldmail', title: 'Old mail from a file', minutes: 3, needs: 'an .mbox file, from Google Takeout, Thunderbird or Apple Mail',
    why: 'Mail from an account you closed long ago.',
    todo: ['Drop the .mbox file on Capture.', 'Open Email, and open an email that was answered.'],
    see: 'The emails, and the whole conversation in order when you open one of them. Mail from people Fusion doesn’t know stays in Email, out of your library.',
    href: '/capture', open: 'Open Capture'
  },
  {
    id: 'follow', title: 'Follow a website', minutes: 2, needs: 'the internet',
    why: 'What you mean to read is kept, and found later.',
    todo: ['In Capture, press Follow a website or podcast, and give it one you like.', 'Wait a minute, then open Library.'],
    see: 'Its newest posts or episodes are files of yours, and new ones come in by themselves.',
    href: '/capture', open: 'Open Capture'
  },
  {
    id: 'table', title: 'A spreadsheet as training examples', minutes: 3, needs: 'a spreadsheet or CSV with a column of questions and one of answers',
    why: 'You may have the examples already.',
    todo: ['Drop the file on Capture.', 'Make a dataset of questions and answers, and use From a table in it.', 'Pick the columns, and look at the examples.'],
    see: 'A row for each example. Rows without an answer are left out, and it says how many.',
    href: '/datasets', open: 'Open Datasets'
  },
  {
    id: 'look', title: 'How it looks to you', minutes: 2,
    why: 'Nobody else can say.',
    todo: ['Open the menu at the top right and choose Appearance.', 'Try dark, and the largest text.', 'Make the window narrow, as on a phone.'],
    see: 'Everything stays readable and in its place.'
  },
  {
    id: 'voiceover', title: 'Without looking', minutes: 2, needs: 'a Mac (VoiceOver)',
    why: 'For someone who can’t see the screen, this is the whole app.',
    todo: ['Press Command+F5 to turn VoiceOver on.', 'Go through Home, Search and a recording with the Tab key.', 'Press Command+F5 again to turn it off.'],
    see: 'Every button and row says what it is, in an order that makes sense.',
    href: '/', open: 'Open Home'
  },
  PERMIT,
  {
    id: 'mic', title: 'Record yourself', minutes: 2, needs: 'a microphone. Allow it when asked',
    why: 'Everything starts with something you said.',
    todo: ['Open Capture and record two sentences. Say: I’ll send Grace the photos tomorrow. The weather is lovely.', 'Stop, and wait until it’s written down.'],
    see: 'A recording with your words, right or nearly. Name your voice, and the promise is in Catch up.',
    href: '/capture', open: 'Open Capture'
  },
  {
    id: 'talk', title: 'Talk with Fusion', minutes: 2, needs: 'a microphone and a speaker',
    why: 'A question by voice, answered aloud.',
    todo: ['In Chats, hold Talk (or Space) and ask: What did Colin say the roof would cost?', 'Then press Hands-free and Listen, ask something else, and talk over the answer.', 'Look for the line that says Microphone on, and turn it off there.'],
    see: 'Your words as you say them, the answer read aloud while it’s still being written, and silence as soon as you talk over it.',
    href: '/chats', open: 'Open Chats'
  },
  {
    id: 'media-keys', title: 'Play it, and go somewhere else', minutes: 2, needs: 'a keyboard with a play key, or headphones with a button',
    why: 'Listening shouldn’t keep you on one page, or in one app.',
    todo: ['In Library, press play on a recording, then open Home.', 'Drag the player somewhere else. Press its handle, then the minus.', 'Switch to another app, and press your keyboard’s play key. Press it again, then press Next.'],
    see: 'The player stays with you, where you put it. The play key pauses Fusion and plays it on from behind the other app, and Next plays the next one in the list. On a Mac, Now Playing in the menu bar shows its name.',
    href: '/library', open: 'Open Library'
  },
  {
    id: 'my-voice', title: 'Fusion in your own voice', minutes: 4, needs: 'a microphone and a quiet room. The voice downloads once (1.1 GB)',
    why: 'A message or a story in the voice your family knows. Only yours: you say yes aloud first.',
    todo: ['In Settings › Languages and speech, under My voice, press Record my voice, and read the sentence with its four words.', 'Pick a language you speak, and read the passage as you normally talk.', 'Press Listen.', 'Record it again, and have somebody else read the passage.'],
    see: 'A voice that’s recognisably yours. Somebody else’s reading is refused, and says why. Delete my voice takes it away.',
    href: '/settings/speech#my-voice', open: 'Open Languages and speech'
  },
  {
    id: 'screen', title: 'Record your screen, but not all of it', minutes: 3, needs: 'a Mac. Allow Screen & System Audio Recording when asked',
    why: 'What you did is searchable, and what’s private isn’t there.',
    todo: ['Open a private window in your browser, and leave it in view.', 'In Capture › Screen, press Start recording, and stop after a minute.', 'Open the video once it’s read.'],
    see: 'The private window is cut out of the picture. A word that was on your screen finds the video.',
    href: '/capture/screen', open: 'Open Screen'
  },
  {
    id: 'send', title: 'Send it from anywhere', minutes: 4, needs: 'the computer Fusion is installed on. The Share menu and Finder’s marks need a Mac',
    why: 'You’re reading something in another app, and you want to keep it.',
    todo: [
      'In Finder, right-click an invented file and choose Send to Fusion. Do it again with a note.',
      'Right-click the same file and choose Show in Fusion.',
      'Share a page from Safari and a picture from Photos to Fusion.',
      'Select a few words anywhere, right-click › Services › Send to Fusion.',
      'Quit Fusion, send one more file, and open Fusion again.'
    ],
    see: 'Each one says it’s in Fusion and is there with its note. The file has a tick in Finder and stays where it was. The one you sent while Fusion was closed is there too.'
  },
  {
    id: 'cameras', title: 'Two cameras, two microphones, one press', minutes: 5, needs: 'a Mac, from Fusion.app. An iPhone nearby counts as a camera',
    why: 'Everyone in the room, from every side, in step.',
    todo: [
      'Tick two or more cameras, microphones, a screen or a window, and look at the previews.',
      'Press Record. Unplug or switch off one device for ten seconds, then bring it back.',
      'Go to another page, then stop from Fusion’s menu bar icon.',
      'Play the file: the pictures side by side, then one microphone alone.',
      'If you like, record again with a film from a streaming service playing.'
    ],
    see: 'The other devices go on when one drops out, and the page says so. A bar and the menu bar say Recording. Everything is in step. The film’s picture is black; note below whether its sound was recorded.',
    href: '/capture/record', open: 'Open Cameras and screens'
  },
  {
    id: 'clipboard', title: 'What you copied', minutes: 3, needs: MAC,
    why: 'The thing you copied an hour ago.',
    todo: ['Open Clipboard and turn it on.', 'Copy a line in Notes, and one in Passwords.', 'Click Fusion’s menu bar icon, pause the clipboard for 15 minutes, copy another line, and resume.', 'Quit Fusion, copy one more, and open Fusion again.', 'Look here, then turn it off again if you don’t want it.'],
    see: 'The line from Notes, with the app’s name, and the one you copied while Fusion was closed. The one from Passwords and the one from the pause aren’t there.',
    href: '/clipboard', open: 'Open Clipboard'
  },
  {
    id: 'quick', title: 'Quick Search in any app', minutes: 2, needs: `${MAC}. Allow Accessibility when asked`,
    why: 'Your files and snippets, wherever you’re typing.',
    todo: ['In Capture › Dictionary, add a snippet with the shortcut ;addr.', 'Click in a note in Notes and press Option+Space.', 'Type the start of the snippet and press Return.'],
    see: 'The snippet is typed where the cursor was.',
    href: '/dictionary', open: 'Open Dictionary'
  },
  {
    id: 'apps', title: 'Say it, and your Mac does it', minutes: 4, needs: `${MAC}. Allow Accessibility when asked. The first time, a 2.5 GB download`,
    why: 'A small model on your own Mac can press the buttons for you.',
    todo: ['In Automate › Use my apps, switch it on.', 'Say Turn on dark mode, press Return, and take your hands off the mouse.', 'Say Make a new note that says Buy stamps. Press Esc halfway.'],
    see: 'The Mac goes dark, and each step is on the page. Esc stops it at once. It asks you before it sends, buys or deletes anything.',
    href: '/apps', open: 'Open Use my apps'
  },
  {
    id: 'keyboard', title: 'Fusion’s keyboard', minutes: 3, needs: MAC,
    why: 'Your words offered as you type, in every app.',
    todo: ['In Fusion’s menu bar menu, choose Set Up Keyboard…, then pick Fusion Keyboard in the input menu.', 'In Notes, type the start of a word from your dictionary and press Tab.', 'Type ;; and walnuts.'],
    see: 'Tab finishes the word. After ;; you see lines from the Hartleys’ files, and Return types the one you choose.'
  },
  {
    id: 'siri', title: 'Ask Fusion with Siri', minutes: 2, needs: MAC,
    why: 'A question without opening anything.',
    todo: ['Say or type to Siri: Ask Fusion.', 'When it asks, say: walnuts.', 'In the Shortcuts app, search for Fusion.'],
    see: 'What the Hartleys’ files say about walnuts, spoken or shown. Shortcuts has Fusion’s own actions: ask, search, add.'
  },
  {
    id: 'copy', title: 'A copy you can share', minutes: 5,
    why: 'You want to show somebody the recording, not everybody’s faces.',
    todo: ['Open the screen recording you made above, and press Make a copy.', 'Choose With faces and private text blurred, and let it work.', 'Open More › Copies and play it.'],
    see: 'Faces, email addresses and phone numbers can’t be read in the copy. Your original is as it was.'
  },
  {
    id: 'cut', title: 'Take it out of the recording', minutes: 2,
    why: 'The part you want is often ten minutes inside an hour.',
    todo: ['Open any recording with a transcript, and press Make a copy.', 'Choose Without some of its words, and pick a line or two.', 'Press Create, then play it under More › Copies.'],
    see: 'The lines are gone, and the sound still matches the picture. Your original is as it was.'
  },
  {
    id: 'plain', title: 'Search the way you’d say it', minutes: 1,
    why: 'Nobody remembers search operators.',
    todo: ['Search for: photos from last month.', 'Look at the buttons over the results, and press one to take it off.', 'Then search for something nobody here ever talked about.'],
    see: 'The buttons say what Fusion understood. For something that isn’t there, it says so instead of showing files that have nothing to do with it.',
    href: '/find', open: 'Open Search'
  },
  {
    id: 'todo', title: 'What there is to do', minutes: 1,
    why: 'What Fusion noticed is worth something once somebody does it.',
    todo: ['Type: move the Lisbon trip, and press Enter.', 'Tick it off.', 'On a Mac, tell Siri: Add a to-do to Fusion.'],
    see: 'Each to-do is on the list once, however you added it.',
    href: '/todos', open: 'Open To-dos'
  },
  {
    id: 'todo-home', title: 'One list, wherever it was written', minutes: 2,
    why: 'What you have to do is in your notes, your calls and your email, not only on a list.',
    todo: ['Open the notes of Ruth. Type [] and a space, then: buy a card, and press Enter.', 'Open Home, and find it under To do.', 'Tick it off there, and look at the notes again.', 'Press Add beside a promise Fusion found in a call.'],
    see: 'The box is ticked in the notes too, and the promise is on your list with the call it’s from.',
    href: '/', open: 'Open Home'
  },
  {
    id: 'pause', title: 'Give me my computer back', minutes: 2,
    why: 'You need the memory for something else, now.',
    todo: ['Drop a long recording on Fusion, so it has work to do.', 'Press Pause, then Pause now.', 'Read the strip across the top.', 'Press Resume.'],
    see: 'It stops within seconds. The strip says the memory was freed and how much Fusion still uses. The recording goes on from where it was.'
  },
  {
    id: 'undo', title: 'Take back what a chat did', minutes: 3, needs: 'a larger AI model, chosen in Settings › AI. The free small one seldom makes changes',
    why: 'You let it change something, and it was wrong.',
    todo: ['In Chats, ask it to correct a word in one of the Hartleys’ recordings, and allow it.', 'Press Changes, above the chat.', 'Press Undo on the change.'],
    see: 'Every change the chat made is listed. After Undo the recording says what it said before.',
    href: '/chats', open: 'Open Chats'
  },
  {
    id: 'plugin', title: 'A plugin with a page of its own', minutes: 3, needs: 'Fusion’s source folder and a terminal',
    why: 'Somebody else’s idea in your Fusion, seeing only what you allow.',
    todo: ['In the source folder, run: fusion plugin link rust/plugins/examples/glance', 'Open Plugins, look at what it asks for, and allow it.', 'Open its page, Library at a glance.'],
    see: 'The page is there without a restart, and shows the newest files. Before you allow it, it sees nothing.',
    href: '/settings/plugins', open: 'Open Plugins'
  },
  {
    id: 'backup', title: 'A backup you can count on', minutes: 4, needs: 'a drive plugged in, or a cloud drive set up in Storage. Go back to your own files first',
    why: 'So a lost computer doesn’t take your files with it.',
    todo: ['In Backups, press Back up here beside a place it suggests.', 'Write the recovery key down, away from this computer.', 'While it runs, quit Fusion and open it again.', 'When it’s done, press Check now.'],
    see: 'It goes on by itself from where it was, then says when the last good backup was made and that it was checked.',
    href: '/system/backups', open: 'Open Backups'
  },
  {
    id: 'use', title: 'What you use', minutes: 2,
    why: 'What you never open tells us what to do better.',
    todo: ['Open What you use, and tick the features that work for you.', 'Look at Never worked and Never opened.'],
    see: 'What you opened today is counted. It’s kept on this computer and never sent.',
    href: '/settings/use', open: 'Open What you use'
  }
]};

export const AWAY: TryPart = {id: 'away', title: 'If you have a phone or an account handy', about: 'All optional: skip any of them.', steps: [
  {
    id: 'phone', title: 'On your iPhone or iPad', minutes: 5, needs: 'an iPhone or iPad with the Fusion app',
    why: 'The same files in your pocket.',
    todo: ['Press Pair a device, and scan the code with the camera.', 'Search for walnuts there.', 'Unpair it here.'],
    see: 'The same results as here. After you unpair it, the phone can’t open anything.',
    href: '/settings/phones', open: 'Open iPhone and iPad'
  },
  {
    id: 'phone-pencil', title: 'Let the keyboard write it better', minutes: 3, needs: 'an iPhone or iPad with the Fusion keyboard turned on, paired',
    why: 'A message that sounds like you on a good day.',
    todo: ['In Notes on the phone, with the Fusion keyboard, type: i am goin to the shop tomorow. Tap the pencil.', 'Tap Use it.', 'Touch and hold the pencil and pick a tone.', 'Type 12*4.5 and look at the bar.'],
    see: 'The sentence is corrected only once you tap Use it. The menu opens in place of the keys, and the bar offers 54.',
    href: '/dictionary/writing', open: 'Open AI writing'
  },
  {
    id: 'phone-dictate', title: 'Say it, and the keyboard types it', minutes: 2, needs: 'an iPhone or iPad with the Fusion keyboard turned on, paired',
    why: 'Some messages are easier said than typed.',
    todo: ['In Notes on the phone, with the Fusion keyboard, tap the microphone.', 'When Fusion opens, swipe right along the bottom edge to go back to Notes.', 'Say two sentences, in any language you speak at home. Tap Done.'],
    see: 'The words show on the keyboard as you speak, and go into the note once you tap Done. The orange dot goes out.'
  },
  {
    id: 'phone-record', title: 'Record on your phone, with the Mac out of reach', minutes: 5, needs: 'an iPhone or iPad with the Fusion app, paired',
    why: 'A meeting or a walk doesn’t wait for a connection.',
    todo: [
      'Turn on Airplane Mode on the phone. In the app, open Capture and tap Record.',
      'Say a few sentences, lock the phone for half a minute, and unlock it. Then tap Stop and add.',
      'Turn Airplane Mode off, and open the app again.',
      'Do the same with Film, and with Record screen.'
    ],
    see: 'Each one says it’s waiting, then it’s in your library here with nothing missing, and it’s gone from the phone only after that.',
    href: '/resources?tab=all', open: 'Open your library'
  },
  {
    id: 'anywhere', title: 'From anywhere, behind a sign-in', minutes: 4, needs: 'any phone. Sets up a free Cloudflare address',
    why: 'The whole app at an address of its own, for you only.',
    todo: ['Turn on Open Fusion to the internet, with a sign-in, and make a password.', 'Press Get an address, and open it on the phone.', 'Turn it off again.'],
    see: 'A sign-in page first, then the same Fusion as here. Once it’s off, the address opens nothing.',
    href: '/settings/account', open: 'Open Sign-in and remote access'
  },
  {
    id: 'mesh', title: 'Your own private network', minutes: 5, needs: 'a phone with the Nebula app',
    why: 'Your devices find each other with nobody in between.',
    todo: ['Add the phone with its code.', 'Turn Wi-Fi off on the phone, and open Fusion’s mesh address there.'],
    see: 'Fusion opens over mobile data.',
    href: '/settings/mesh', open: 'Open Mesh'
  },
  {
    id: 'spread', title: 'Two computers, one queue', minutes: 10, needs: 'a second computer added in Settings › Nodes',
    why: 'The other one is doing nothing.',
    todo: ['Make a copy of a workflow that has a Transcribe (whisper) node, and set its Run on to This computer and my other machines.', 'Run it on several recordings.'],
    see: 'Both computers work through the same queue, and each recording is done once.',
    href: '/workflows', open: 'Open Workflows'
  },
  {
    id: 'mcp', title: 'Your files in another AI app', minutes: 5, needs: 'an account with Claude, ChatGPT or another app that takes MCP servers',
    why: 'Their model, your files, your rules.',
    todo: ['Follow the steps for your app under AI apps.', 'Ask it: what does Fusion say about walnuts?'],
    see: 'An answer that quotes Grace and the recipe. The words it reads go to that app’s maker.',
    href: '/settings/account', open: 'Open AI apps'
  },
  {
    id: 'photos', title: 'Your photos out of iCloud', minutes: 10, needs: 'a Mac with the Photos app, or a download from privacy.apple.com. Go back to your own files first',
    why: 'Plain folders that are yours, without Apple.',
    todo: ['Go back to your own files, so your photos don’t go in with the Hartleys.', 'In Capture › Photos from Apple, choose where from and which folder.', 'Stop it once and go on, then press Check every file.'],
    see: 'Folders by year and month with your originals, albums as collections, and a line that says whether anything is missing. Nothing at Apple changes.',
    href: '/capture/photos', open: 'Open Photos from Apple'
  },
  {
    id: 'google-photos', title: 'Your photos out of Google Photos', minutes: 10, needs: 'the zip files from takeout.google.com, with only Google Photos ticked. Go back to your own files first',
    why: 'Years of photos on your own computer, in the order you took them.',
    todo: ['Go back to your own files, so your photos don’t go in with the Hartleys.', 'In Capture › Photos from Google, press Find it in Downloads, then Bring them over.', 'Press See them in Photos, and drag the slider to a summer you remember.', 'Open one, press Edit, then Auto, and Save.'],
    see: 'Every photo on the day you took it, with its place, album and caption. The changed one goes back to how it was with Put all back. Nothing at Google changes.',
    href: '/capture/google-photos', open: 'Open Photos from Google'
  },
  {
    id: 'notes', title: 'Your notes out of another app', minutes: 10, needs: 'an export from Notion, Trilium or Apple Notes, as the zip files it gave you. Go back to your own files first',
    why: 'Years of notes, as plain files that are yours.',
    todo: ['Go back to your own files, so your notes don’t go in with the Hartleys.', 'In Capture › Notes from other apps, choose the zip files, all of them together, and press Bring them over.', 'Press Stop once, then Carry on.', 'Open a note you know and follow a link in it.'],
    see: 'As many notes as you had, in the same folders, with their dates and tags. A database is a collection. The same export again brings nothing twice.',
    href: '/capture/notes', open: 'Open Notes from other apps'
  },
  {
    id: 'data', title: 'A spreadsheet of yours, as a table', minutes: 3, needs: 'a spreadsheet, a CSV file or a SQLite file',
    why: 'Answers from your own data, without a formula.',
    todo: ['In Docs › Data, press Open a file and pick it.', 'Press a column’s name to sort, then Count by and press a value.', 'Press Save as a file, choose A page anyone can open, and open it.'],
    see: 'Your rows, sorted and counted, and a page that searches by itself. The file you opened hasn’t changed.',
    href: '/data', open: 'Open Data'
  },
  {
    id: 'mailbox', title: 'A real mailbox', minutes: 5, needs: 'an email account and an app password for it',
    why: 'The post that matters is yours.',
    todo: ['Add the account, open Email, and let the newest emails in.', 'Open one with a file attached, and press Add to documents.', 'Press Write, and send an email to yourself.'],
    see: 'Your folders as they are in your other mail app, the file under Documents with its dates filled in, and your email back in the inbox. What you archive or delete here is archived or deleted in your real mailbox too. Fusion’s copies are kept with the Hartleys, and go when you delete them.',
    href: '/capture/email', open: 'Open Email accounts'
  },
  {
    id: 'mailme', title: 'Email it to yourself', minutes: 2, needs: 'the email account from the step before',
    why: 'What Fusion made, where you’ll read it.',
    todo: ['In Make, open something you made and press Email it to me.'],
    see: 'It’s in your own mailbox. Fusion sends only to the account’s own address.',
    href: '/make', open: 'Open Make'
  }
]};
