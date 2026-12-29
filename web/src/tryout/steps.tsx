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
      id: 'ask', title: 'Ask, on this computer', minutes: 4,
      why: 'Fusion’s own AI answers from the files. No account, no key, no cost.',
      todo: ['Press Ask it, then send the question: What is Leo allergic to?', 'Then ask something of your own.', 'Open a source under the answer.'],
      see: 'Two foods, though Grace said them on two different days (the second in the voice message), and the sources it used. It’s a small model: slower than the big ones, and sometimes wrong. The sources are how you tell. The first question downloads it (1.1 GB).',
      href: '/ask?q=' + encodeURIComponent('What is Leo allergic to?'), open: 'Ask it'
    },
    {
      id: 'inside', title: 'Put the recording in your note', minutes: 2,
      why: 'What you wrote, beside what it’s about.',
      todo: ['In Ruth’s page, click in the notes and type /, pick From Fusion, type gran and pick a recording. Press play.', 'Type @leo and pick Leo.', 'Open Leo’s page.'],
      see: 'The recording plays inside the note. Leo’s page lists your note under Mentioned in.',
      href: '/people/Ruth', open: 'Open Ruth’s page'
    },
    {
      id: 'teach', title: 'Teach a model of your own', minutes: 20,
      why: 'A model that knows what your family told you, made here, from your files.',
      todo: ['Open Your models, type “Gran’s stories” and press Find files.', 'Tick Gran’s stories only, and press Write the questions.', 'Leave out what’s wrong, then press Teach it. Go on with the other steps: Jobs says when it’s done.', 'Come back and compare the answers before and after.'],
      see: 'Before: the plain model makes things up about Ruth. After: more of them right, with the score on questions it never trained on.',
      href: '/models', open: 'Open Your models'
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
    }
  ]}
];
