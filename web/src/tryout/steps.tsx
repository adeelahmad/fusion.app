// The steps of "Try everything" (ADR-153). Add one by adding an entry: what to do, what you should see, and where. One
// that needs your hands, a device or an account says what it needs (`needs`).
// Nothing here says a result: what a step shows is what Fusion does when you do it.
import type {ReactNode} from 'react';
import {Bring, Files, NoticesNow} from './live';

export interface TryStep {
  /** Kept with its mark: never changed once released. */
  id: string;
  title: string;
  /** Why it's worth trying, in a sentence. */
  why: string;
  /** What to do, a line each. */
  todo: ReactNode[];
  /** What you should see when it works. */
  see: ReactNode;
  /** The page it happens on, and what the button says. */
  href?: string;
  open?: string;
  /** Something that happens right here. */
  live?: () => ReactNode;
  /** What it needs besides this computer. */
  needs?: string;
  minutes?: number;
}
export interface TryPart {id: string; title: string; about: string; steps: TryStep[]}

export const PARTS: TryPart[] = [
  {id: 'together', title: 'What no single file says', about: 'The Hartleys are Nina (that’s you, for now), Omar and their son Theo. Three recordings of theirs were read when Fusion was made. The rest arrives as you go, and your computer reads it.', steps: [
    {
      id: 'post', title: 'Let the week’s post in', minutes: 3,
      why: 'Three emails, two photos and two documents that this computer has never seen.',
      todo: ['Press Let it in.', 'Watch the files being read, on this computer.'],
      see: 'Every file gets a tick, and Worth knowing fills up below. The first time, Fusion downloads what it needs to read pictures and documents.',
      live: () => <><Bring what="post" label="Let it in" /><Files what="post" /><NoticesNow /></>
    },
    {
      id: 'noticed', title: 'See what Fusion worked out', minutes: 4,
      why: 'Nobody told Fusion any of this. It’s in no single file: it follows from a call, an email, a photo and a recipe side by side.',
      todo: ['Open Worth knowing and read the four things on it.', 'For each, look under How Fusion knows and play a moment or open a file.', 'Press Keep it in Catch up on one.'],
      see: 'A trip on the day of an operation you promised to drive to. A passport that runs out too soon. A cake a guest can’t eat. A bill for £500 more than agreed. Each step shows its own words and where they are.',
      href: '/noticed', open: 'Open Worth knowing'
    },
    {
      id: 'voice', title: 'Name a voice once', minutes: 2,
      why: 'Fusion told the voices apart, but nobody has said who the one at the school gate is.',
      todo: ['Open the recording and play a line of the unnamed voice.', 'Name them Grace Park.'],
      see: 'Every line of theirs says Grace Park, and so does Worth knowing, where it said “Someone”.',
      href: '/people?show=unnamed', open: 'Open the voices without a name'
    },
    {
      id: 'note', title: 'A voice message arrives', minutes: 4,
      why: 'Nobody will tell Fusion who is speaking, or what matters in it.',
      todo: ['Press Let it in, and wait until it’s read.', 'Open Worth knowing again.'],
      see: 'Fusion knows Grace’s voice from the step before. There’s a new thing worth checking about the party, and it says it’s a guess, because it is. If the voice wasn’t named, name it now.',
      live: () => <><Bring what="note" label="Let it in" /><Files what="note" /><NoticesNow /></>,
      href: '/noticed', open: 'Open Worth knowing'
    },
    {
      id: 'wrong', title: 'Tell Fusion it’s wrong', minutes: 1,
      why: 'It will be wrong sometimes. What you say goes, and stays.',
      todo: ['On any of the things worth knowing, press That’s not right under one of its steps.', 'See what goes with it. Then press Undo in the message.'],
      see: 'Everything that rested on that step goes at once, and comes back with Undo. Without Undo, Fusion doesn’t find it again.',
      href: '/noticed', open: 'Open Worth knowing'
    },
    {
      id: 'catchup', title: 'Before you call Mum', minutes: 2,
      why: 'What you said you’d do, what they said they’d do, and what to ask about.',
      todo: ['Open Catch up for Ruth.', 'Play where you promised something.', 'Look at Grace Park too.'],
      see: 'Your promise to drive Ruth, her operation to ask about, and the recipe card she said she’d send. For Grace, the allergy plan she still owes you, and her driving test.',
      href: '/catch-up/Ruth', open: 'Open Catch up'
    }
  ]},
  {id: 'find', title: 'Find and ask', about: 'One box for every kind of file, and answers that say where they’re from.', steps: [
    {
      id: 'search', title: 'One search over everything', minutes: 2,
      why: 'You remember a word, not where you heard it.',
      todo: ['Search for walnuts.', 'Then try: party, passport, and “who is coming on Saturday”.'],
      see: 'The moment Grace says it, the recipe and more, in one list. A recording plays from the word. A photo is found by what’s written in it.',
      href: '/find?q=walnuts', open: 'Search for walnuts'
    },
    {
      id: 'tagmany', title: 'Tag all of it at once', minutes: 1,
      why: 'A search is a pile of files. A tag keeps the pile.',
      todo: ['Search for party, and press Tag them above the results.', 'Type Saturday and press Add. Press Undo in the message if you like.'],
      see: 'Every file the search found has the tag, whatever kind it is, and the message says how many.',
      href: '/find?q=party', open: 'Search for party'
    },
    {
      id: 'ask', title: 'Chat, on this computer', minutes: 4,
      why: 'Fusion’s own AI answers from the files. No account, no key, no cost.',
      todo: ['Press Ask it, then send the question: What is Leo allergic to?', 'Then ask something of your own.', 'Open a source under the answer.'],
      see: 'Two foods, though Grace said them on two different days (the second in the voice message), and the sources it used. It’s a small model: slower than the big ones, and sometimes wrong. The sources are how you tell. The first question downloads it (1.1 GB).',
      href: '/chats?q=' + encodeURIComponent('What is Leo allergic to?'), open: 'Ask it'
    },
    {
      id: 'notes', title: 'Write a note of your own', minutes: 3,
      why: 'What you know, kept with everything else, in files you own.',
      todo: ['Open Notes, press New note and call it Ruth’s birthday.', 'Type / and pick New page inside. Call that one Shopping, type [] and then candles.', 'Go back by the name at the top, press Make from it and pick Key points. Then press History.'],
      see: 'Shopping is a line in the first note, and under it in the side bar. Candles is on Home, under To do. The key points are written on this computer.',
      href: '/notes', open: 'Open Notes'
    },
    {
      id: 'inside', title: 'Put the recording in your note', minutes: 2,
      why: 'What you wrote, beside what it’s about.',
      todo: ['In Ruth’s page, click in the notes and type /, pick From Fusion, type gran and pick a recording. Press play.', 'Type @leo and pick Leo.', 'Open Leo’s page.'],
      see: 'The recording plays inside the note. Leo’s page lists your note under Links.',
      href: '/people/Ruth', open: 'Open Ruth’s page'
    },
    {
      id: 'link', title: 'Link a to-do to a person', minutes: 1,
      why: 'One key joins up everything you write.',
      todo: ['In To-dos, type Call @ruth, pick Ruth, then press Add.', 'Click @Ruth under the to-do.', 'On Ruth’s page, find Links, type leo and pick Leo.'],
      see: 'Ruth’s page lists your to-do and Leo under Links, and you only wrote each once.',
      href: '/todos', open: 'Open To-dos'
    },
    {
      id: 'teach', title: 'Teach a model of your own', minutes: 20,
      why: 'A model that knows what your family told you, made here, from your files.',
      todo: ['Open Your models, type “Gran’s stories” and press Find files.', 'Tick Gran’s stories only, and press Write the questions.', 'Leave out what’s wrong, then press Teach it. Go on with the other steps: Jobs says when it’s done.', 'Come back and compare the answers before and after.'],
      see: 'Before: the plain model makes things up about Ruth. After: more of them right, with the score on questions it never trained on.',
      href: '/models', open: 'Open Your models'
    },
    {
      id: 'teach-ask', title: 'Teach the AI in Chats to do two things at once', minutes: 5,
      why: 'The small model on this computer learns to do what you say, from requests like yours.',
      todo: ['In Chats, with Fusion’s own model, type “show my to-dos”, then “list my collections”.', 'Open Models in use, find Chats and press Pick requests. Tick both and press Teach with 2 requests.', 'Press Run now. It can take an hour or more: go on, and come back when it says it’s better.', 'Press Use it, and ask for two things in one sentence.'],
      see: 'Its score on requests it never saw, beside the model as it was. After Use it, it does both things, in order.',
      href: '/learning', open: 'Open Models in use'
    },
    {
      id: 'gym', title: 'What you know, on your terms', minutes: 5,
      why: 'Labs pay for what people know. This is how it leaves without anyone being surprised.',
      todo: ['Make a dataset, write three examples by hand, one of them about Ruth, and Finish it.', 'Under Finish and use, press Package to license.', 'Say how Ruth said yes, or leave out her example. Set your terms and make the package.'],
      see: 'It won’t go ahead until everyone in it said yes or is left out. The zip has your examples, tasks to test a model on, and your terms.',
      href: '/datasets', open: 'Open Datasets'
    }
  ]},
  {id: 'live', title: 'What Fusion sees and hears', about: 'Small models by Google, on this computer. Nothing here knows who anyone is, and nothing is kept.', steps: [
    {
      id: 'live', title: 'Wave at the camera', minutes: 2,
      why: 'See what a workflow would find before you build one.',
      todo: ['Press Turn on the camera, and allow it.', 'Give a thumbs up, then pick Body pose, then People cut out.', 'Pick Face mesh, and put on the sunglasses, then the drawn face.', 'Turn on the microphone and clap.'],
      see: 'Points on each finger and “Thumb up”, then your outline. The glasses follow your head. Clapping appears in the list of sounds.',
      href: '/capture/live', open: 'Open Live'
    },
    {
      id: 'check', title: 'Take a passport photo', minutes: 2,
      why: 'It tells you what is wrong before the office does.',
      todo: ['Open Passport photo and press Use the camera.', 'Do what it says until it takes the photo.', 'Open Ask questions and change the message: the answers change with it.'],
      see: 'A tick for each thing that is right, and the photo cut to size.',
      href: '/check?tab=photo', open: 'Open Check'
    }
  ]},
  {id: 'family', title: 'Papers and family', about: 'Whose it is, what’s in it and when it runs out.', steps: [
    {
      id: 'papers', title: 'File the passport with one press', minutes: 2,
      why: 'Fusion read the photo and saw what it is and whose.',
      todo: ['Open Documents and press File it on Theo’s passport.', 'Open it and look at its fields. The number stays hidden until you show it.'],
      see: 'It’s under Theo, with the day it runs out, marked as running out soon.',
      href: '/papers', open: 'Open Documents'
    },
    {
      id: 'family', title: 'Say who is who', minutes: 1,
      why: 'Said once, it reads both ways.',
      todo: ['Add: son, Theo Hartley. Then: mother, Ruth.', 'Answer the questions that follow, if any.'],
      see: 'Fusion asks what follows from it (is Ruth Theo’s grandmother?) rather than deciding.',
      href: '/family', open: 'Open Family'
    },
    {
      id: 'contacts', title: 'Bring your contacts', minutes: 1,
      why: 'A number or an address belongs to the person you already know here.',
      todo: ['Open Contacts and press New contact: Ruth, a phone number and an email address.', 'Press Cmd+K and type Ruth.', 'If your phone gave you a .vcf file, drop it on the page. Undo takes it all out again.'],
      see: 'Ruth is one person: her number is on her page, in the search box, and offered when you write an email.',
      href: '/contacts', open: 'Open Contacts'
    },
    {
      id: 'birthday', title: 'Never miss a birthday', minutes: 1,
      why: 'Theo’s passport says when it is, so you only say yes.',
      todo: ['Open Birthdays and press Yes on Theo’s, if it asks.', 'Press Add a birthday: Ruth, a day this week, and a note with what she’d like. Type @ in the note to link a recording.', 'Open Home.'],
      see: 'Both are listed with the nearest first, and Home says whose is this week.',
      href: '/birthdays', open: 'Open Birthdays'
    },
    {
      id: 'briefing', title: 'Hear your morning', minutes: 2,
      why: 'What’s on, what’s to do and who wrote, in one go, before you’ve opened anything else.',
      todo: ['Open Calendar, press New event and type: Lunch with Ruth today 1pm. Press Save.', 'Open Briefing and press Listen. Pick Evening, and look at what’s next.', 'Under Every day, by itself, turn on the morning one if you want it.'],
      see: 'The lunch is said with its time, then what’s to do. The recording and the page say the same.',
      href: '/briefing', open: 'Open Briefing'
    },
    {
      id: 'agents', title: 'Give a job away', minutes: 3,
      why: 'A small helper reads what came in and tells you what’s worth doing, so you don’t have to look.',
      todo: ['Type: Look at my to-dos and new documents, and tell me what can’t wait. Press Make the agent.', 'See when it works and what it may do, then press Save and try it.', 'Wait until it says what it would do. Turn it on if you want it.'],
      see: 'It names things from this family’s papers and to-dos, and nothing was added or sent.',
      href: '/agents', open: 'Open Agents'
    },
    {
      id: 'feeds', title: 'Follow a site you like', minutes: 2, needs: 'the internet',
      why: 'What you’d open ten sites for, in one list, with nothing around it.',
      todo: ['Press Follow and paste the address of a blog, news site or podcast you like. Press Follow.', 'Open a post, and star it.', 'Press Mark all as read, then Undo.'],
      see: 'New posts in one list, newest first. The one you starred is in your library, so it stays when the site takes it down.',
      href: '/feeds', open: 'Open Feeds'
    },
    {
      id: 'sections', title: 'Make the sections yours', minutes: 2,
      why: 'Every family sorts its papers its own way.',
      todo: ['Open Sections and kinds and press Add a section. Call it Pets.', 'Press Add a kind: Vet record, in Pets, with the words vet and vaccination.', 'Rename a section, move it up, and take one away. Then put it back.'],
      see: 'Documents and its forms use your sections at once. Taking one away moves its documents; nothing is deleted.',
      href: '/papers/setup', open: 'Open Sections and kinds'
    },
    {
      id: 'pdf', title: 'Write on a recipe without touching it', minutes: 2,
      why: 'Your notes stay yours, and the file stays as Mum sent it.',
      todo: ['Open Mum’s carrot cake from the search, and select a line of the PDF.', 'Pick a colour, then click the line and write a comment.', 'Press Export and pick with highlights and comments. Then export it without them.'],
      see: 'Highlights lists what you marked. The first copy shows it in any PDF app, with your comment. The second is the file as it was.',
      href: '/find?q=carrot%20cake', open: 'Search for the cake'
    }
  ]},
  {id: 'make', title: 'Make something from it', about: 'New texts and recordings from what the family’s files say, written and read aloud on this computer.', steps: [
    {
      id: 'maketext', title: 'A letter from a phone call', minutes: 4,
      why: 'What was said becomes something you can send.',
      todo: ['Press Write, choose a letter, and say what it’s about: a note to Mum about the lift to her operation.', 'Under Files to make it from, type operation and pick the phone call with Mum. Press Make it.', 'Open what it was made from, under the letter.'],
      see: 'A letter that uses what Ruth said, with the call it came from beside it. The model on this computer is small: read it before you send it.',
      href: '/make', open: 'Open Make'
    },
    {
      id: 'episode', title: 'The week as a podcast', minutes: 8,
      why: 'Listen to what you’d never sit down to read.',
      todo: ['Press Podcast episode, choose everything new from the last week, and set Minutes to 1.', 'Press Make it, go on with something else, then play it.', 'Under Your podcast, turn the address on, and off again.'],
      see: 'Two voices talking about the family’s week. The first time, the voices are downloaded. The address works in a podcast app only while it’s on.',
      href: '/make', open: 'Open Make'
    },
    {
      id: 'spoken', title: 'A summary to listen to', minutes: 5,
      why: 'Hear what a long call said while you do something else.',
      todo: ['Search for operation and open the phone call with Mum. Press Listen, then Hear a summary.', 'When it’s ready, play it, and press a line in the words to jump there.', 'Go back to the call, press Listen, then Read it aloud, and press a sentence halfway down.'],
      see: 'A summary written and read on this computer, with the words following the voice. Reading aloud starts at once, from the sentence you press.',
      href: '/find?q=operation', open: 'Search for the call'
    },
    {
      id: 'hosts', title: 'A podcast with three hosts', minutes: 8,
      why: 'A subject is easier to follow when people talk it through.',
      todo: ['Press Podcast episode, write what it’s about, such as Mum’s operation, and set Minutes to 1.', 'Set three hosts, change a name, and pick a voice for one of them. Leave the others on automatic.', 'Press Make it, then play it.'],
      see: 'Three voices you can tell apart, each saying their own lines. The small model can get a detail wrong.',
      href: '/make', open: 'Open Make'
    },
    {
      id: 'talkabout', title: 'Talk with the AI', minutes: 3,
      why: 'Ask by voice and hear the answer, with no typing.',
      todo: ['Press Talk on Home, allow the microphone, and ask what’s coming up this week.', 'Open the phone call with Mum, press Listen, then Talk about it, and ask what she needs.', 'Start talking while it answers.'],
      see: 'It listens, answers aloud from the family’s files, and stops when you speak.',
      href: '/', open: 'Open Home'
    },
    {
      id: 'studio', title: 'Two voices, line by line', minutes: 3,
      why: 'A message or a story sounds better when you can fix one line and leave the rest.',
      todo: ['Press Voice studio, type a line, and press Listen.', 'Add a line after it with another voice, and listen to all of it.', 'Press Make it.'],
      see: 'Each line in its own voice, and one recording of them. Change it in the studio opens the lines again.',
      href: '/make', open: 'Open Make'
    },
    {
      id: 'film', title: 'A video from a photo and a few words', minutes: 3,
      why: 'Something to show at the party.',
      todo: ['Press Video, type passport or any picture you have, and add it.', 'Write two sentences to be read over it, and press Make it.'],
      see: 'A video as long as the words take, read aloud over the picture.',
      href: '/make', open: 'Open Make'
    },
    {
      id: 'music', title: 'Music from a few words', minutes: 6,
      why: 'Music for the party video that nobody has to pay for, made on this computer.',
      todo: ['Press Music, and say what it should sound like: calm piano, slow and warm.', 'Set Seconds to 20 and press Make it.', 'Press Video, add a picture, write a sentence, and fill in Music under it.'],
      see: 'A short tune, and a video with music that goes quiet under the words. The first time, about 1 GB is downloaded.',
      href: '/make', open: 'Open Make'
    },
    {
      id: 'share', title: 'Share only what you mean to', minutes: 3,
      why: 'Some things are for everyone, some for family, and some for nobody.',
      todo: ['Label a photo Anyone and an email or a paper Private.', 'Pick Anyone, press See what goes in, then Make the package.', 'Save it, open the zip, and open index.html.'],
      see: 'Only what you labelled for anyone, with phone numbers covered in the words. The private one isn’t there.',
      href: '/share', open: 'Open Share'
    }
  ]},
  {id: 'yours', title: 'Make it work your way', about: 'What you know about a file, and what happens to the next one, without writing JSON.', steps: [
    {
      id: 'files', title: 'Keep your folders here', minutes: 3,
      why: 'Your folders stay ordinary folders on your computer, with a trash that gives things back.',
      todo: ['Drop a folder of yours on the page.', 'Press Add, make a folder called Party, and drag a file onto it.', 'Move something to the trash, then open Trash and put it back.'],
      see: 'The same folders show in Finder or Explorer. What you put back is where it was, with everything Fusion knew about it.',
      href: '/files', open: 'Open Files'
    },
    {
      id: 'collect', title: 'Put anything in one collection', minutes: 3,
      why: 'A trip or a move is never one kind of file.',
      todo: ['Make a collection called The party, and press Add.', 'Pick a photo, a document, a recording and Grace Park.', 'Show it as a gallery, and drag things into your own order.', 'Add a column Status with choices, then show it as a board.'],
      see: 'Each thing says what it is with its icon. Your order stays when you come back, and a view you save has its own tab.',
      href: '/collections', open: 'Open Collections'
    },
    {
      id: 'property', title: 'Say something Fusion can’t see', minutes: 2,
      why: 'The day by which you must act isn’t written in the file.',
      todo: ['Open Theo’s passport from the search, and look under About it.', 'Add the property due with the value 2027-05-01.', 'Search for due<2027-06-01.'],
      see: 'The passport is found by what you said about it. What Fusion found itself can be changed in the same place, and put back.',
      href: '/find?q=passport', open: 'Search for passport'
    },
    {
      id: 'condition', title: 'Only when it’s an invoice', minutes: 3,
      why: 'A workflow that runs on everything is no help.',
      todo: ['Make a new workflow and add an If / else.', 'Pick its test from the lists.', 'Add a Python node, press Start with an example, then Try it and Run.'],
      see: 'The condition reads as a sentence, and the example’s answer is shown at once, before the workflow runs on anything.',
      href: '/workflows', open: 'Open Workflows'
    },
    {
      id: 'games', title: 'Name your AI, and play', minutes: 3,
      why: 'Fusion guesses. You know. A minute of play settles many guesses at once.',
      todo: ['Name your AI and pick how it looks.', 'Pick a game and answer five questions. Not sure is fine.', 'Undo one answer, then look at your AI again.'],
      see: 'The end of the round says how many finds your answers settled, and in how many files. Your AI has grown a little.',
      href: '/games', open: 'Open Games'
    },
    {
      id: 'night', title: 'Let it learn while you sleep', minutes: 5,
      why: 'Search by meaning, faces, voices and speech get better from your files and your answers, without you doing anything.',
      todo: ['Open Models in use, and press Learn now to see what a night does.', 'Read what it says about each model.', 'Turn on Learn by itself at night if you like it.'],
      see: 'It writes questions about the files and tries to learn from them, then says for each model what it learned or why it didn’t. With only the Hartleys’ few files, most have too little to learn from, and it says so.',
      href: '/learning', open: 'Open Models in use'
    },
    {
      id: 'busy', title: 'Let something else have the computer', minutes: 4, needs: 'a program that works the processor hard',
      why: 'Fusion makes way by itself when you need your computer for something else.',
      todo: ['Start something heavy in another app: a video export, a game, a build.', 'Wait a minute, and look at the top of this page.', 'Quit it, and keep an eye on the strip.'],
      see: 'Pause says Slowed down, then a strip says that Fusion waits and names the program. A few minutes after you quit it, Fusion goes on by itself.',
      href: '/settings/computer', open: 'Open Speed and memory'
    },
    {
      id: 'lock', title: 'Lock it, and put the passport in the vault', minutes: 6, needs: 'an empty folder for a backup',
      why: 'Someone who copies your disk gets nothing they can read. This locks the Hartleys’ files only: yours stay as they are.',
      todo: [
        'Under Backups, add the folder, and keep the recovery key it shows.',
        'Under Locked databases, type the recovery key, back up, check it, and press Lock the databases.',
        'When Fusion is back, open Theo’s passport and move it to the vault.',
        'If you have a GPG key or a YubiKey, add its public key too.'
      ],
      see: 'Everything opens as before. The passport still opens here and is found by a search, and its file is gone from its folder.',
      href: '/system/backups', open: 'Open Backups'
    },
    {
      id: 'home', title: 'Put Fusion on another drive', minutes: 5, needs: 'a drive with room',
      why: 'Fusion’s own files grow, and this computer’s disk may be full or worn. This moves everything of Fusion’s, yours too, not only the Hartleys’.',
      todo: [
        'Back up first, under Backups.',
        'Under Where Fusion keeps everything, pick the drive, read what it says, and press Move it.',
        'Go on working. Fusion restarts by itself at the end.',
        'Quit Fusion, take the drive out, and open Fusion again. Then connect it.'
      ],
      see: 'Everything is there, from the drive. Without the drive Fusion says which one it needs, and goes on by itself once it’s back. The old folder stays until you delete it.',
      href: '/storage/home', open: 'Open Place and size limit'
    }
  ]}
];
