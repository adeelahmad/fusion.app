// The app's places (the rail on a computer, the tabs on a phone) and the sections of each: one for each kind of thing
// a person has (people, mail, docs, chats, calendar, to-dos, photos, collections), then what Fusion is worked with. Every
// page belongs to one section of one place; a page added to App's routes gets its line here, and Find anything (Cmd-K)
// lists it from here too.
import {GROUPS, TOPICS} from '../settings/topics';
import type {LineIcon} from './icons';

export interface PlaceSection {
  href: string;
  label: string;
  /** What it's for, in a few words: under its name in More, and searched by Find anything. */
  about?: string;
  icon?: LineIcon;
  /** Where it was before December 2026 (Fusion 0.5 and earlier): shown in All features, and found by that name too. */
  was?: string;
  /** What can be done there, each a few words: listed in All features, and found by those words. */
  can?: string[];
  /** Other addresses that are this section's (a page under it): their beginnings. */
  under?: string[];
  /** This line only leads to another place (Notes, from Docs): its pages are that place's. */
  opens?: Place['id'];
}
export interface SectionGroup {label?: string; sections: PlaceSection[]}
export interface Place {
  id: 'home' | 'people' | 'graph' | 'email' | 'docs' | 'notes' | 'chats' | 'calendar' | 'todos' | 'photos' | 'collections' | 'capture' | 'automate' | 'teach' | 'settings';
  href: string;
  label: string;
  /** A part of another place: that one's button is lit, and its sections have the way back. */
  within?: Place['id'];
  /** What Fusion is worked with rather than what's in it: under a line in the rail. */
  tool?: true;
  icon: LineIcon;
  about: string;
  groups: SectionGroup[];
}

export const PLACES: Place[] = [
  {id: 'home', href: '/', label: 'Home', icon: 'home', about: 'Search, and what needs you', groups: [
    {sections: [
      {href: '/review', label: 'To review', about: 'Names, homes, email and approvals waiting on you', can: ['Confirm what Fusion found in your files', 'Name voices and faces', 'File things into homes and kinds', 'Keep or leave out email', 'Approve a workflow\'s step', 'Merge doubles']},
      {href: '/games', label: 'Games', about: 'Confirm what Fusion found by playing, and watch your own AI grow', can: ['Swipe yes or no', 'Pick who’s speaking', 'Tap the odd ones out', 'Draw who’s linked to whom', 'Fix a misheard word', 'Name your AI and choose its look']},
      {href: '/briefing', label: 'Briefing', about: 'What matters this morning, or how the day went and what’s next, to read or hear', can: ['Listen to it at once', 'Have it ready as a podcast every morning or evening', 'Choose what goes in, how long it is and who reads it', 'Tick off to-dos in it']},
      {href: '/noticed', label: 'Worth knowing', about: 'What your files say together: clashes, papers that run out, bills above the price', can: ['See each step it rests on, and the file it’s from', 'Say a step isn’t right', 'Draft a message', 'Add it to Catch up']},
      {href: '/find', label: 'Search', about: 'Every file, by words and by meaning', can: ['Search everything at once', 'AI answers with their sources', 'Results from the web', 'Search by voice']},
      {href: '/find/advanced', label: 'Advanced search', about: 'A form for exact searches'},
      {href: '/find/folders', label: 'Search a folder', about: 'Notes and code in a folder on this computer, by words and by meaning', can: ['Find a function by what it does', 'Search by a pattern']},
      {href: '/make', label: 'Make', about: 'Spoken summaries, podcasts with several hosts, texts, videos, translations and pictures from your files', can: ['Hear a summary of files, a collection, a person or a topic', 'Make a podcast with up to four hosts', 'Listen to a text from any sentence', 'Write a summary, letter or article', 'Proofread or shorten a text you paste', 'Read a text aloud', 'Voice studio: a script with a voice for each line', 'Make a video from your pictures', 'Translate a file', 'Draw a picture with ComfyUI', 'Email it to yourself', 'Follow your episodes in a podcast app']},
      {href: '/check', label: 'Check', about: 'Questions about a text, picture or sound, how alike two things are, and passport photos', can: ['Ask yes or no, pick one or score', 'Compare two texts, pictures or sounds', 'Check a passport or badge photo with the camera', 'Say how a text reads: positive or negative', 'Draw and let it guess']},
      {href: '/dashboard', label: 'Dashboard', about: 'What is in the archive and how it is used', was: 'The front page', can: ['What was transcribed, viewed and edited, day by day', 'How fast recordings are written down', 'Past runs', 'The activity log']},
      {href: '/try', label: 'Try everything', about: 'What Fusion does, step by step, on an invented family', can: ['Watch your computer read calls, email, photos and papers', 'Check the parts that need your hands', 'Mark what works and copy a report']}
    ]}
  ]},
  {id: 'people', href: '/people', label: 'People', icon: 'people', about: 'Voices, faces and names', groups: [
    {sections: [
      {href: '/people', label: 'Everyone', was: 'People › People', can: ['Rename, merge and take apart', 'Forget a voice', 'Group voices again', 'Rank and group'], under: ['/people/']},
      {href: '/contacts', label: 'Contacts', about: 'How to reach people', can: ['Bring contacts from a phone, Google or Outlook', 'Keep in step with iCloud, Google or your own server', 'Join two that are one person', 'Export as vCard'], under: ['/contacts/']},
      {href: '/catch-up', label: 'Catch up', about: 'What you said you would do, and what to ask about', under: ['/catch-up/']},
      {href: '/family', label: 'Family', about: 'Who is what to whom', can: ['Say who is whose mother, brother or friend', 'Accept what seems to follow']},
      {href: '/papers', label: 'Documents', about: 'Passports, reports and other papers, under the people they belong to', can: ['Drop files or a folder', 'File what was suggested', 'See what expires soon', 'Show a hidden number', 'Look through my files', 'Change the sections and kinds'], under: ['/papers/']},
      {href: '/birthdays', label: 'Birthdays', about: 'Whose is next, and a reminder in time', can: ['Add a birthday or another day', 'Say yes to one a document says', 'Keep a note of what they would like'], under: ['/birthdays/']},
      {href: '/people?show=unnamed', label: 'To name', about: 'Voices without a name', was: 'People › People, marked to name', can: ['Group voices again']}
    ]},
    {label: 'How it all connects', sections: [
      {href: '/graph', label: 'Graph', opens: 'graph'}
    ]},
    {label: 'How Fusion knows them', sections: [
      {href: '/people?show=voices', label: 'Voices'},
      {href: '/faces', label: 'Faces', about: 'Faces found in pictures and videos', was: 'People › Faces', can: ['Match again', 'Fix a person\'s faces']},
      {href: '/people?show=text', label: 'Names in text', about: 'People talked or written about'}
    ]},
    {label: 'At a glance', sections: [
      {href: '/people?view=table', label: 'As a table', about: 'Who is most linked, and merging several at once', was: 'People › People', can: ['Pick several and merge or forget them', 'Filter by group']}
    ]}
  ]},
  {id: 'graph', href: '/graph', within: 'people', label: 'Graph', icon: 'graph', about: 'How it all connects', groups: [
    {sections: [
      {href: '/graph', label: 'Graph map', about: 'People, places and topics, and how they connect', was: 'Library › Map', can: ['Turn it in 3D', 'Walk from one thing to the next', 'Groups and trees', 'Find the path between two', 'Refine with AI', 'Build again', 'Export it'], under: ['/graph/']},
      {href: '/graph?tab=groups', label: 'Groups', about: 'People and names that come up together', was: 'People › Groups'},
      {href: '/graph?tab=claims', label: 'Claims', about: 'Who said what', was: 'Library › Claims'},
      {href: '/graph?tab=ask', label: 'Ask the graph', about: 'A question about how people and things connect', was: 'Find › Graph › Ask'},
      {href: '/graph?tab=same', label: 'Possible doubles', about: 'Two names that may be one person or thing', was: 'People › Possible doubles'},
      {href: '/graph?tab=history', label: 'Changes to undo', about: 'Merges and fixes, and taking them back', was: 'People › Changes to undo', can: ['Take a snapshot', 'Go back to one']}
    ]}
  ]},
  {id: 'email', href: '/inbox', label: 'Mail', icon: 'mail', about: 'Read, write and file your email', groups: [
    {sections: [
      {href: '/inbox', label: 'Inbox', icon: 'inbox', about: 'All your email: read it, answer it, and file what matters', was: 'Library › Inbox', can: ['Write, reply and forward', 'Take back what you just sent', 'Send later', 'Snooze', 'Archive, star, move, spam and bin', 'Search your email', 'Add an attachment or an email to documents', 'Tag anything with @ in an email', 'People a message is about', 'Unsubscribe']},
      {href: '/inbox?view=important', label: 'Important email', icon: 'important', about: 'What needs you, and what your phone is told of'},
      {href: '/inbox?view=starred', label: 'Starred email', icon: 'star'},
      {href: '/inbox?view=snoozed', label: 'Snoozed email', icon: 'clock'},
      {href: '/inbox?view=sent', label: 'Sent email', icon: 'send'},
      {href: '/inbox?view=drafts', label: 'Email drafts', icon: 'pen', about: 'What you’re writing, and what waits to go'}
    ]}
  ]},
  {id: 'docs', href: '/resources?tab=all', label: 'Docs', icon: 'library', about: 'Notes, audio, videos, PDFs, images and every other file', groups: [
    {sections: [
      {href: '/resources?tab=all', label: 'Everything', about: 'Every file', was: 'Library › Everything', can: ['List, grid, table or timeline', 'Look at my pictures', 'Look at my videos', 'Run a workflow on many files'], under: ['/resource/']},
      {href: '/notes', label: 'Notes', opens: 'notes'},
      {href: '/feeds', label: 'Feeds', icon: 'feed', about: 'What’s new on the sites and podcasts you follow (RSS)', can: ['Follow a blog, news site, podcast or YouTube channel by its address', 'Read posts without the site around them', 'Star a post to keep it', 'Put sites in groups', 'Bring your list from another reader, or save it (OPML)', 'Mark all as read']},
      {href: '/resources?tab=all&kind=audio', label: 'Audio', about: 'Calls, meetings, voice notes and anything else to listen to'},
      {href: '/resources?tab=all&kind=video', label: 'Videos', was: 'Library › Videos'},
      {href: '/resources?tab=all&kind=pdf', label: 'PDFs', can: ['Highlight and comment on a PDF', 'Export or print it with your annotations or without']},
      {href: '/resources?tab=all&kind=image', label: 'Images', about: 'Photos, scans, screenshots and other pictures', was: 'Library › Pictures'},
      {href: '/resources?tab=all&kind=document', label: 'Documents', about: 'PDFs, Word files, slides, sheets and text', was: 'Library › Documents'},
      {href: '/resources?tab=all&kind=webpage', label: 'Web pages', was: 'Library › Web pages'},
      {href: '/resources?tab=all&kind=email', label: 'Saved email', about: 'The email that’s kept with your files', was: 'Library › Email'},
      {href: '/settings/music', label: 'Music', about: 'Songs, kept apart from what people say', was: 'Settings › Music', can: ['Move one back to the recordings']},
      {href: '/search', label: 'Recordings', about: 'Everything with speech in it, as a table with filters', was: 'Library › Recordings, and Find › Search', can: ['Filter by speaker, language, year, type, namespace and more', 'Sort by any column', 'Word cloud', 'Save a search as a collection', 'Tick lines for a speech dataset', 'Edit, re-process, export or forget many at once', 'Transcribe the rest', 'Build a similarity set or Q&A'], under: ['/file/']}
    ]},
    {label: 'Organised by you', sections: [
      {href: '/files', label: 'Files', about: 'Your folders, as they are on this computer', can: ['Drop files or whole folders in', 'New folder, rename and move', 'Star what you use often', 'Earlier versions of a file', 'Trash, and putting things back for 30 days', 'Download a folder as a zip'], under: ['/files/']},
      {href: '/homes', label: 'Homes', about: 'Projects and areas of your life', was: 'Library › Homes', under: ['/homes/']},
      {href: '/tags', label: 'Tags', was: 'Find › Tags', under: ['/tags/']},
      {href: '/clips', label: 'Clips', about: 'Moments of your recordings, kept under a name', can: ['Keep what was said as a clip, from its words or the player', 'Play clips from any recordings back to back', 'Put clips in a collection']},
      {href: '/share', label: 'Share', about: 'Who may have a file, and packages of only that', can: ['Label files private, for people you choose, or for anyone', 'A zip that opens in any browser', 'Cover phone numbers, addresses and names', 'Take out where pictures were taken']}
    ]},
    {label: 'Organised by Fusion', sections: [
      {href: '/kinds', label: 'Kinds', about: 'Bills, contracts, meetings and more', was: 'Library › Kinds', can: ['Relations between kinds'], under: ['/kinds/']},
      {href: '/data', label: 'Data', about: 'Your library, spreadsheets, databases and GitHub as tables', can: ['Sort, filter and count any table', 'Ask in SQL, and save the query', 'Bring in GitHub repositories, issues and stars', 'Save as CSV, JSON, SQLite or a page anyone can open']},
      {href: '/resources', label: 'Found inside', about: 'What the nodes read, saw and heard in your files', was: 'Library › Files › What the nodes found'}
    ]},
    {label: 'Tidy up', sections: [
      {href: '/homes/needs', label: 'Needs a home', was: 'Library › Homes › Needs a home'},
      {href: '/kinds/needs', label: 'Needs a kind', was: 'Library › Kinds › Needs a kind'},
      {href: '/duplicates', label: 'Duplicates', was: 'Library › Duplicates', can: ['Same recording twice', 'Similar pictures and videos']},
      {href: '/search?f.kind=failed', label: 'Files that failed', was: 'Find › Search › Status', can: ['Try them again']}
    ]}
  ]},
  {id: 'notes', href: '/notes', within: 'docs', label: 'Notes', icon: 'note', about: 'Pages of your own, one inside another', groups: [
    {sections: [
      {href: '/notes', label: 'Notes', about: 'Write anything, and link it to everything else', was: 'Notes › All notes', can: ['Ask AI about the words you picked', 'Two notes side by side', 'A canvas to draw on, and a mind map of a note', 'Pages inside pages', 'Today’s note', 'Type @ to link a person, a file or an email', 'Go back to an older version', 'Summarise or proofread a note', 'Download as Markdown', 'Make examples for a dataset from a note'], under: ['/notes/']},
      {href: '/notes/all', label: 'All notes', about: 'Every note in one list, to sort, narrow and tidy', can: ['Sort by name, or by when it changed or was made', 'Only those with a tag, in a collection or from another app', 'Star, tag, move or throw away several at once']},
      {href: '/notes/templates', label: 'Templates', about: 'Notes that start with their headings in place', can: ['Meeting, project, weekly plan, trip and more', 'Make a note of yours a template', 'Start each day’s note the same way']},
      {href: '/notes/trash', label: 'Trash', about: 'Deleted notes, kept for 30 days'}
    ]}
  ]},
  {id: 'chats', href: '/chats', label: 'Chats', icon: 'chats', about: 'Talk with the AI about everything you have, with your chats from ChatGPT, Claude and Gemini', groups: [
    {sections: [
      {href: '/chats', label: 'Chats', about: 'Talk with the AI about everything you have, with your chats from ChatGPT, Claude and Gemini', was: 'Home › Ask', can: ['Ask about your files', 'Import chats from ChatGPT, Claude and Gemini', 'Export chats, in ChatGPT’s own format too', 'Search, star, rename and delete chats', 'Quick or deep research', 'Write a report', 'Build a collection', 'Talk by voice, hands-free', 'Talk about one file or person', 'Attach files'], under: ['/chats/', '/ask']}
    ]}
  ]},
  {id: 'calendar', href: '/calendar', label: 'Calendar', icon: 'calendar', about: 'Events, invitations and what happened on a day', groups: [
    {sections: [
      {href: '/calendar', label: 'Calendar', about: 'Your calendars, birthdays and to-dos, kept in step with your phone’s calendar', was: 'Home › Calendar', can: ['Day, week, month, year and schedule', 'Keep iCloud, Google, Fastmail or any CalDAV calendar in step, both ways', 'Add an event by typing “Lunch with Grace Friday 1pm”', 'Drag an event to another time', 'Be reminded before it starts', 'Say yes, maybe or no to an invitation', 'Link an event to anything with @', 'Read an Outlook calendar, or an .ics file']},
      {href: '/day', label: 'Days', about: 'What happened on a day', was: 'Library › Days', under: ['/day/']}
    ]}
  ]},
  {id: 'todos', href: '/todos', label: 'To-dos', icon: 'todo', about: 'Everything there is to do, in one list', groups: [
    {sections: [
      {href: '/todos', label: 'To-dos', about: 'What there is to do, in your projects and areas', was: 'Library › To-dos', can: ['Checkboxes from your notes, promises from calls and asks from email, in one list', 'Add one by Siri, phone or Apple Watch', 'Tick off, with a due day', 'Link one to anything with @'], under: ['/todos/']}
    ]}
  ]},
  {id: 'photos', href: '/photos', label: 'Photos & videos', icon: 'picture', about: 'Every photo and video by day, with people, places and albums', groups: [
    {sections: [
      {href: '/photos', label: 'Photos & videos', about: 'Every photo and video by day, with people, places and albums', was: 'Library › Photos', can: ['Go to any month with the slider', 'On this day, in other years', 'Favourites, albums, share and download', 'Crop, turn, straighten, light and colour, with the original kept', 'Search by what a photo shows', 'Bring them from Google Photos or Apple Photos']},
      {href: '/scenes', label: 'Scenes', about: 'Moments in videos, by what is in them', was: 'Home › Scenes'}
    ]}
  ]},
  {id: 'collections', href: '/collections', label: 'Collections', icon: 'folder', about: 'Things that go together, as a list, a gallery, a table or a board', groups: [
    {sections: [
      {href: '/collections', label: 'All collections', was: 'Library › Collections', can: ['Anything in one collection: recordings, videos, pictures, documents, emails, people', 'List, gallery, table and board', 'Your own order, columns and saved views', 'Rules that keep a collection up to date', 'Voice rules', 'Star and sort'], under: ['/collections/']}
    ]}
  ]},
  {id: 'capture', href: '/capture', tool: true, label: 'Capture', icon: 'capture', about: 'Bring things in', groups: [
    {sections: [
      {href: '/capture', label: 'Bring things in', about: 'Record, add files or a link, and see what is being read'},
      {href: '/capture/record', label: 'Cameras and screens', about: 'Record several cameras, microphones, screens and windows at once', can: ['Save a set, such as Meeting', 'Discard a recording']},
      {href: '/capture/live', label: 'Live', about: 'What this computer sees and hears right now, without keeping any of it', can: ['Hands, gestures and body pose as you move', 'Objects in front of the camera', 'Blur or clear the background', 'Name the sounds around you', 'Try it on a video file']},
      {href: '/capture/new', label: 'Just in', about: 'What came in last'},
      {href: '/send', label: 'Sent to Fusion', about: 'What you sent from other apps, and how to', can: ['Send from a right-click or a Share menu', 'Send a web page with one press', 'Send with a note, people and tags']}
    ]},
    {label: 'Comes in by itself', sections: [
      {href: '/watch', label: 'Watched folders', about: 'Folders Fusion reads, and what is waiting', was: 'Library › Watched folders', can: ['What failed, and trying it again', 'Broken files', 'Rules for a folder']},
      {href: '/capture/email', label: 'Email accounts', about: 'Connect your email, sign in, your name and signature', was: 'Settings › Email accounts'},
      {href: '/capture/phone', label: 'Phone', about: 'Your iPhone or iPad', was: 'Settings › iPhone and iPad'},
      {href: '/capture/browser', label: 'Browser', about: 'Save pages from Chrome, Edge or Firefox', can: ['Save a page, what you selected or one part of it', 'Add a note, people, tags and a collection as you save', 'Save a link or a picture with a right-click', 'Remove a browser']},
      {href: '/clipboard', label: 'Clipboard', about: 'What you copied', was: 'Library › Clipboard'},
      {href: '/capture/screen', label: 'Screen', about: 'Record what you do', was: 'Settings › Screen capture'}
    ]},
    {label: 'Move in', sections: [
      {href: '/capture/google-photos', label: 'Photos from Google', about: 'Everything in Google Photos into folders of your own', can: ['Dates, places, captions, albums and favourites come too', 'See if anything is missing', 'Stop, and go on later']},
      {href: '/capture/photos', label: 'Photos from Apple', about: 'Your iCloud library into folders of your own'},
      {href: '/capture/notes', label: 'Notes from other apps', about: 'Out of Notion, Trilium, Apple Notes or Obsidian'}
    ]},
    {label: 'For typing', sections: [
      {href: '/dictionary', label: 'Dictionary', about: 'Your words, names and snippets', was: 'Library › Dictionary'},
      {href: '/dictionary/ideas', label: 'Suggested words', was: 'Library › Dictionary › Ideas'},
      {href: '/dictionary/writing', label: 'AI writing', about: 'Tones and prompts for the pencil on the keyboard'}
    ]}
  ]},
  {id: 'automate', href: '/workflows', tool: true, label: 'Automate & agents', icon: 'automate', about: 'What Fusion does by itself', groups: [
    {sections: [
      {href: '/agents', label: 'Agents', about: 'Small helpers for day-to-day jobs', can: ['Say a job in a sentence', 'Try it before it does anything', 'Undo what it did'], under: ['/agents/']},
      {href: '/workflows', label: 'Workflows', was: 'Workflows › Workflows', can: ['New workflow', 'Engine settings', 'Make a copy', 'Turn on or off', 'The canvas'], under: ['/workflows/', '/flows', '/flows/']},
      {href: '/workflows/runs', label: 'Runs', was: 'Workflows › Workflows › Runs', under: ['/workflows/runs/', '/flows/runs', '/flows/runs/']},
      {href: '/apps', label: 'Use my apps', about: 'Say it, and Fusion does it on your Mac', can: ['Turn on dark mode', 'Press buttons and type in other apps', 'Stop it']},
      {href: '/approvals', label: 'Waiting for you', about: 'Steps that need your OK', was: 'Workflows › Approvals'}
    ]},
    {label: 'Get more', sections: [
      {href: '/marketplace', label: 'Marketplace', about: 'Workflows and nodes to add', was: 'Workflows › Marketplace', can: ['Publish your own']},
      {href: '/settings/plugins', label: 'Plugins', about: 'Parts others made', was: 'Settings › Plugins', can: ['Allow a plugin\'s programs and calls', 'Python packages']},
      {href: '/plugin-pages', label: 'Plugin pages', about: 'Pages your plugins bring', under: ['/plugin-pages/']},
      {href: '/functions', label: 'Functions', about: 'Your own code as steps', was: 'Workflows › Functions'}
    ]},
    {label: 'Look closer', sections: [
      {href: '/workflows/dashboard', label: 'How runs went', was: 'Workflows › Workflows › Dashboard'},
      {href: '/workflows/compare', label: 'Compare workflows', was: 'Workflows › Workflows › Compare'},
      {href: '/workflows/events', label: 'Events', was: 'Workflows › Workflows › Events'},
      {href: '/workflows/hooks', label: 'Webhooks', about: 'Start a workflow from outside', was: 'Workflows › Workflows › Webhooks'}
    ]}
  ]},
  {id: 'teach', href: '/teach', tool: true, label: 'Teach', icon: 'teach', about: 'Judge, datasets, training', groups: [
    {sections: [
      {href: '/teach', label: 'Teach Fusion', about: 'A pair to judge, what Fusion learned, and your datasets'},
      {href: '/models', label: 'Your models', about: 'An AI model of your own, taught from your files on this computer', under: ['/models/']},
      {href: '/train-agent', label: 'Train your own agent', about: 'Show Fusion a task once, and it does it again', can: ['Record a task', 'Save it as a routine', 'Put its steps on the canvas', 'Teach it from what you put right', 'Use the apps on your Mac']}
    ]},
    {label: 'Judge', sections: [
      {href: '/same', label: 'Same or not?', about: 'Is it the same voice, face or picture?', was: 'People › Same or not?'},
      {href: '/prefer', label: 'Better answer?', about: 'Pick the better of two answers', was: 'Data › Better answer?'},
      {href: '/rank', label: 'Which passage answers?', about: 'Pick the passage that answers', was: 'Data › Which passage answers?'}
    ]},
    {label: 'Collect', sections: [
      {href: '/datasets', label: 'Datasets', was: 'Data › Datasets', can: ['Label Studio and OpenRefine', 'Mask names and numbers', 'Freeze a version', 'Export'], under: ['/datasets/', '/datasets/refine']},
      {href: '/datasets/topics', label: 'Topics', about: 'Data about one subject', was: 'Data › Topics', under: ['/datasets/topic/', '/datasets/make/']},
      {href: '/make-data', label: 'Make examples', about: 'Questions, dialogues and labels from your files', was: 'Data › Make data', can: ['Questions and answers', 'Dialogues', 'Label trees', 'Distill a model', 'Questions about pictures']},
      {href: '/make-data?tab=prompts', label: 'Prompts', about: 'What models are told when they make examples', was: 'Data › Make data › Prompts'}
    ]},
    {label: 'Train and test', sections: [
      {href: '/learning', label: 'Models in use', about: 'What learned from your answers', was: 'Data › Learning', can: ['Train on your corrections', 'Switch or go back']},
      {href: '/datasets/tune', label: 'Training runs', about: 'Fine-tune a model', was: 'Data › Datasets › Fine-tune', can: ['Whisper on your voice', 'Rented graphics cards', 'Compare with the base model']},
      {href: '/benchmarks', label: 'Benchmarks', about: 'Test models on your own questions', was: 'Data › Benchmarks'},
      {href: '/playground', label: 'Playground', about: 'Try models side by side', was: 'Data › Playground', can: ['Leaderboard']}
    ]}
  ]},
  {id: 'settings', href: '/settings', label: 'Settings', icon: 'settings', about: 'Everyday, AI, machines, your data', groups: [
    {sections: [{href: '/settings', label: 'All settings', icon: 'settings', about: 'Find any setting', under: ['/settings/all']}]},
    ...GROUPS.map(label => ({label, sections: TOPICS.filter(t => t.group === label).map(t => ({href: t.href || `/settings/${t.id}`, label: t.label, icon: t.icon, about: t.about, was: t.was, can: t.can, under: t.href === '/storage' ? ['/storage/'] : undefined}))}))
  ]}
];

export const sectionsOf = (p: Place) => p.groups.flatMap(g => g.sections);

/** The places with a button of their own; the others are parts of one of these. */
export const TOP: Place[] = PLACES.filter(p => !p.within);
export const placeOf = (id: Place['id']) => PLACES.find(p => p.id === id)!;
/** The place whose button is lit. */
export const topOf = (p: Place | null) => (p?.within ? placeOf(p.within) : p);

/** Pages that take the whole width: no sections beside them (a file, a canvas, the front page). */
const WHOLE = [/^\/$/, /^\/graph$/, /^\/file\//, /^\/resource\//, /^\/(workflows|flows)\/[^/]+\/edit$/, /^\/flows\/(?!runs)[^/]+$/, /^\/find(\/|$)/, /^\/review$/, /^\/more$/, /^\/inbox$/, /^\/feeds$/, /^\/calendar$/, /^\/photos$/];

/** How well an address fits a section: 0 not at all; its own page with more of its parameters beats a page under it. */
function fit(s: PlaceSection, pathname: string, params: URLSearchParams) {
  let [path, query] = s.href.split('?');
  if (path === pathname) {
    let wanted = [...new URLSearchParams(query || '')];
    return wanted.every(([k, v]) => params.getAll(k).includes(v)) ? 1000 + wanted.length : 0;
  }
  return Math.max(0, ...(s.under || []).filter(u => (u.endsWith('/') ? pathname.startsWith(u) : pathname === u)).map(u => u.length));
}

/** The place and the section an address is in. */
export function whereIs(pathname: string, params: URLSearchParams): {place: Place | null; section: PlaceSection | null; whole: boolean} {
  let best = 0;
  let at: {place: Place | null; section: PlaceSection | null} = {place: null, section: null};
  for (let place of PLACES) {
    for (let section of sectionsOf(place).filter(x => !x.opens)) {
      let n = fit(section, pathname, params);
      if (n > best) {
        best = n;
        at = {place, section};
      }
    }
  }
  if (!at.place && pathname === '/') {
    at.place = PLACES[0];
  }
  return {...at, whole: WHOLE.some(r => r.test(pathname))};
}

/** A section with the place it's in, as All features and the search boxes list it. */
export interface Feature extends PlaceSection {place: Place}

/** Every section once (one listed in two places is the first one's). */
export const FEATURES: Feature[] = PLACES.flatMap(place => sectionsOf(place).filter(s => !s.opens).map(s => ({...s, place}))).filter((f, i, all) => all.findIndex(x => x.href === f.href) === i);

/** The features these words name: by what it's called now or was called before, then by what it's for and can do. */
export function findFeatures(text: string): (Feature & {why?: string})[] {
  let words = text.toLowerCase().split(/\s+/).filter(Boolean);
  if (!words.length) {
    return [];
  }
  let all = (t: string | undefined) => !!t && words.every(w => ` ${t!.toLowerCase()}`.includes(` ${w}`));
  let score = (f: Feature) => (f.label.toLowerCase().startsWith(words.join(' ')) ? 4 : all(f.label) ? 3 : all(f.was?.replace(/›/g, '')) ? 2 : f.can?.some(all) || all(`${f.label} ${f.about || ''}`) ? 1 : 0);
  return FEATURES.map(f => ({f, n: score(f)})).filter(x => x.n).sort((a, b) => b.n - a.n)
    .map(({f, n}) => ({...f, why: n === 1 ? f.can?.find(all) : undefined}));
}
