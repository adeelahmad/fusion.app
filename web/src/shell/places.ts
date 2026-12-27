// The app's places (the rail on a computer, the tabs on a phone) and the sections of each, by what they're for. Every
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
  /** Other addresses that are this section's (a page under it): their beginnings. */
  under?: string[];
}
export interface SectionGroup {label?: string; sections: PlaceSection[]}
export interface Place {
  id: 'home' | 'library' | 'people' | 'capture' | 'teach' | 'automate' | 'settings';
  href: string;
  label: string;
  icon: LineIcon;
  about: string;
  groups: SectionGroup[];
}

export const PLACES: Place[] = [
  {id: 'home', href: '/', label: 'Home', icon: 'home', about: 'Search and ask', groups: [
    {sections: [
      {href: '/review', label: 'To review', about: 'Names, homes, email and approvals waiting on you'},
      {href: '/find', label: 'Search', about: 'Every file, by words and by meaning'},
      {href: '/find/advanced', label: 'Advanced search', about: 'A form for exact searches'},
      {href: '/ask', label: 'Ask', about: 'A conversation about your files'},
      {href: '/scenes', label: 'Scenes', about: 'Moments in videos, by what is in them'},
      {href: '/dashboard', label: 'Dashboard', about: 'What is in the archive and how it is used'}
    ]}
  ]},
  {id: 'library', href: '/resources?tab=all', label: 'Library', icon: 'library', about: 'All your files', groups: [
    {sections: [
      {href: '/resources?tab=all', label: 'Everything', about: 'Every file', under: ['/resource/']},
      {href: '/search', label: 'Recordings', about: 'Every recording, as a table with filters', under: ['/file/']},
      {href: '/resources?tab=all&kind=video', label: 'Videos'},
      {href: '/resources?tab=all&kind=image', label: 'Pictures'},
      {href: '/resources?tab=all&kind=document', label: 'Documents'},
      {href: '/resources?tab=all&kind=email', label: 'Email'},
      {href: '/resources?tab=all&kind=webpage', label: 'Web pages'}
    ]},
    {label: 'Organised by you', sections: [
      {href: '/homes', label: 'Homes', about: 'Projects and areas of your life', under: ['/homes/']},
      {href: '/collections', label: 'Collections', under: ['/collections/']},
      {href: '/tags', label: 'Tags', under: ['/tags/']}
    ]},
    {label: 'Organised by Fusion', sections: [
      {href: '/kinds', label: 'Kinds', about: 'Bills, contracts, meetings and more', under: ['/kinds/']},
      {href: '/day', label: 'Days', about: 'What happened on a day', under: ['/day/']},
      {href: '/graph', label: 'Map', about: 'People, places and topics, and how they connect', under: ['/graph/', '/notes/']},
      {href: '/graph?tab=claims', label: 'Claims', about: 'Who said what'},
      {href: '/resources', label: 'Found inside', about: 'What the nodes read, saw and heard in your files'}
    ]},
    {label: 'Tidy up', sections: [
      {href: '/homes/needs', label: 'Needs a home'},
      {href: '/kinds/needs', label: 'Needs a kind'},
      {href: '/duplicates', label: 'Duplicates'},
      {href: '/search?f.kind=failed', label: 'Files that failed'}
    ]}
  ]},
  {id: 'people', href: '/people', label: 'People', icon: 'people', about: 'Voices, faces and names', groups: [
    {sections: [
      {href: '/people', label: 'Everyone', under: ['/people/']},
      {href: '/catch-up', label: 'Catch up', about: 'What you said you would do, and what to ask about', under: ['/catch-up/']},
      {href: '/people?show=unnamed', label: 'To name', about: 'Voices without a name'}
    ]},
    {label: 'How Fusion knows them', sections: [
      {href: '/people?show=voices', label: 'Voices'},
      {href: '/faces', label: 'Faces', about: 'Faces found in pictures and videos'},
      {href: '/people?show=text', label: 'Names in text', about: 'People talked or written about'}
    ]},
    {label: 'Together', sections: [
      {href: '/graph?tab=groups', label: 'Groups', about: 'People and names that come up together'},
      {href: '/people?view=table', label: 'As a table', about: 'Who is most linked, and merging several at once'}
    ]},
    {label: 'Tidy up', sections: [
      {href: '/graph?tab=same', label: 'Possible doubles', about: 'Two names that may be one person or thing'},
      {href: '/graph?tab=history', label: 'Changes to undo', about: 'Merges and fixes, and taking them back'}
    ]}
  ]},
  {id: 'capture', href: '/capture', label: 'Capture', icon: 'capture', about: 'Bring things in', groups: [
    {sections: [
      {href: '/capture', label: 'Bring things in', about: 'Record, add files or a link, and see what is being read'},
      {href: '/capture/new', label: 'Just in', about: 'What came in last'}
    ]},
    {label: 'Comes in by itself', sections: [
      {href: '/watch', label: 'Watched folders', about: 'Folders Fusion reads, and what is waiting'},
      {href: '/inbox', label: 'Email', about: 'What your mail accounts took in'},
      {href: '/capture/email', label: 'Email accounts'},
      {href: '/capture/phone', label: 'Phone', about: 'Your iPhone or iPad'},
      {href: '/clipboard', label: 'Clipboard', about: 'What you copied'},
      {href: '/capture/screen', label: 'Screen', about: 'Record what you do'}
    ]},
    {label: 'For typing', sections: [
      {href: '/dictionary', label: 'Dictionary', about: 'Your words, names and snippets'},
      {href: '/dictionary/ideas', label: 'Suggested words'}
    ]}
  ]},
  {id: 'teach', href: '/teach', label: 'Teach', icon: 'teach', about: 'Judge, datasets, training', groups: [
    {sections: [
      {href: '/teach', label: 'Teach Fusion', about: 'A pair to judge, what Fusion learned, and your datasets'},
      {href: '/models', label: 'Your models', about: 'An AI model of your own, taught from your files on this computer', under: ['/models/']}
    ]},
    {label: 'Judge', sections: [
      {href: '/same', label: 'Same or not?', about: 'Is it the same voice, face or picture?'},
      {href: '/prefer', label: 'Better answer?', about: 'Pick the better of two answers'},
      {href: '/rank', label: 'Which passage answers?', about: 'Pick the passage that answers'}
    ]},
    {label: 'Collect', sections: [
      {href: '/datasets', label: 'Datasets', under: ['/datasets/', '/datasets/refine']},
      {href: '/datasets/topics', label: 'Topics', about: 'Data about one subject', under: ['/datasets/topic/', '/datasets/make/']},
      {href: '/make-data', label: 'Make examples', about: 'Questions, dialogues and labels from your files'},
      {href: '/make-data?tab=prompts', label: 'Prompts', about: 'What models are told when they make examples'}
    ]},
    {label: 'Train and test', sections: [
      {href: '/learning', label: 'Models in use', about: 'What learned from your answers'},
      {href: '/datasets/tune', label: 'Training runs', about: 'Fine-tune a model'},
      {href: '/benchmarks', label: 'Benchmarks', about: 'Test models on your own questions'},
      {href: '/playground', label: 'Playground', about: 'Try models side by side'}
    ]}
  ]},
  {id: 'automate', href: '/workflows', label: 'Automate', icon: 'automate', about: 'Workflows and what they run', groups: [
    {sections: [
      {href: '/workflows', label: 'Workflows', under: ['/workflows/', '/flows', '/flows/']},
      {href: '/workflows/runs', label: 'Runs', under: ['/workflows/runs/', '/flows/runs', '/flows/runs/']},
      {href: '/approvals', label: 'Waiting for you', about: 'Steps that need your OK'}
    ]},
    {label: 'Get more', sections: [
      {href: '/marketplace', label: 'Marketplace', about: 'Workflows and nodes to add'},
      {href: '/settings/plugins', label: 'Plugins', about: 'Parts others made'},
      {href: '/functions', label: 'Functions', about: 'Your own code as steps'}
    ]},
    {label: 'Look closer', sections: [
      {href: '/workflows/dashboard', label: 'How runs went'},
      {href: '/workflows/compare', label: 'Compare workflows'},
      {href: '/workflows/events', label: 'Events'},
      {href: '/workflows/hooks', label: 'Webhooks', about: 'Start a workflow from outside'}
    ]}
  ]},
  {id: 'settings', href: '/settings', label: 'Settings', icon: 'settings', about: 'Everyday, AI, machines, your data', groups: [
    {sections: [{href: '/settings', label: 'All settings', icon: 'settings', about: 'Find any setting', under: ['/settings/all']}]},
    ...GROUPS.map(label => ({label, sections: TOPICS.filter(t => t.group === label).map(t => ({href: t.href || `/settings/${t.id}`, label: t.label, icon: t.icon, about: t.about}))}))
  ]}
];

export const sectionsOf = (p: Place) => p.groups.flatMap(g => g.sections);

/** Pages that take the whole width: no sections beside them (a file, a canvas, the front page). */
const WHOLE = [/^\/$/, /^\/file\//, /^\/resource\//, /^\/(workflows|flows)\/[^/]+\/edit$/, /^\/flows\/(?!runs)[^/]+$/, /^\/find(\/|$)/, /^\/review$/, /^\/more$/];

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
    for (let section of sectionsOf(place)) {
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
