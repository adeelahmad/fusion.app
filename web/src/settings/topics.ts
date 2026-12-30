// What Settings is made of: topics, each a page of its own (/settings/<id>) with the groups of settings and the cards
// it holds, or a page that was there already. /settings/all has every one of them on one page.
import type {LineIcon} from '../shell/icons';

export const GROUPS = ['Everyday', 'AI', 'Machines', 'Your data'] as const;

export interface Topic {
  id: string;
  label: string;
  about: string;
  icon: LineIcon;
  group: (typeof GROUPS)[number];
  /** The settings' own groups (fusion's schema) shown here. */
  groups: string[];
  /** The parts shown here, by their ids on the page. */
  cards: string[];
  /** Other words people look for it by. */
  also?: string;
  /** Where it was before, and what can be done there (places.ts). */
  was?: string;
  can?: string[];
  /** Another page, instead of one of these. */
  href?: string;
}

const page = (href: string, label: string, about: string, icon: LineIcon, group: Topic['group'], was?: string, can?: string[]): Topic => ({id: href.slice(1).replace(/\//g, '-'), label, about, icon, group, groups: [], cards: [], href, was, can});

export const TOPICS: Topic[] = [
  {id: 'account', label: 'Sign-in and remote access', about: 'Open Fusion from anywhere, who may, and AI apps over MCP', icon: 'lock', group: 'Everyday', groups: [], cards: ['mcp-settings'], was: 'Settings › MCP and remote access', also: 'account password tunnel cloudflare token chatgpt claude cursor'},
  {id: 'phones', label: 'iPhone and iPad', about: 'Pair your phone and its keyboard', icon: 'phone', group: 'Everyday', groups: [], cards: ['phone-settings'], was: 'Settings › iPhone and iPad', also: 'ios app qr code'},
  {id: 'sync', label: 'Sync between devices', about: 'Your dictionary, clipboard and search index, through iCloud Drive', icon: 'share', group: 'Everyday', groups: [], cards: ['sync-settings'], also: 'icloud clipboard passphrase mac'},
  {id: 'looks', label: 'Looks', about: 'Light or dark, colour, text size', icon: 'home', group: 'Everyday', groups: [], cards: ['looks'], was: 'The … menu › Appearance', can: ['Accent colour', 'Text size', 'Compact spacing', 'Attention map', 'What Home shows']},
  page('/settings/notifications', 'Notifications', 'On your phone and watch, important email, and quiet hours', 'bell', 'Everyday', 'Settings › Notifications'),
  {id: 'speech', label: 'Languages and speech', about: 'How recordings are written down, and voice chat', icon: 'mic', group: 'Everyday',
    groups: ['Speech to text (whisper.cpp)', 'Language and long files', 'Speakers and voices', 'Translation', 'Audio clean-up', 'Repairing garbled lines'], cards: ['voice'], was: 'Settings › Speech to text, Voice', also: 'whisper transcription microphone speak my voice punjabi urdu'},
  page('/settings/music', 'Music', 'What counts as music', 'music', 'Everyday'),

  {id: 'models', label: 'Models', about: 'What answers, reads and listens', icon: 'teach', group: 'AI', groups: ['AI', 'Collection indexes'], cards: [], was: 'Settings › AI', also: 'api key provider embeddings cheap ollama openai'},
  {id: 'costs', label: 'Costs', about: 'Budgets, and what was spent', icon: 'coin', group: 'AI', groups: [], cards: ['costs', 'spend'], was: 'Settings › Costs, AI spend', also: 'ai spend price'},
  {id: 'search', label: 'Search and chats', about: 'Answers, web results, words left out', icon: 'search', group: 'AI', groups: ['Search'], cards: ['search-answers', 'ask-settings'], was: 'Settings › Search and Ask', also: 'ask stop words searxng folders sources'},
  {id: 'assistant', label: 'Assistant', about: 'What it may do without asking', icon: 'assistant', group: 'AI', groups: [], cards: ['assistant'], was: 'Settings › Assistant'},
  page('/settings/apps', 'Apps that ask', 'Let a chat app or a program ask your library, as if it were an AI model', 'assistant', 'AI', undefined, ['Make a key for an app', 'Take a key away']),
  {id: 'map', label: 'Map and fields', about: 'How people, places and topics are found, and your own fields', icon: 'share', group: 'AI', groups: ['Knowledge graph'], cards: ['your-fields'], was: 'Settings › Knowledge graph, Your fields', also: 'knowledge graph dbpedia'},

  page('/monitor', 'Monitor', 'Processor, memory and graphics now', 'chip', 'Machines', 'Workflows › Monitor', ['Set a limit and be told']),
  page('/nodes', 'Your machines', 'Other computers, and rented ones', 'screen', 'Machines', 'Workflows › Nodes', ['Add a machine', 'Rent a graphics card', 'Start, stop and move work']),
  {id: 'mesh', label: 'Mesh', about: 'A private network of your own devices', icon: 'web', group: 'Machines', groups: [], cards: ['mesh-settings'], was: 'Settings › Mesh', also: 'nebula vpn network certificate'},
  page('/sandboxes', 'Sandboxes', 'Safe places code runs in', 'lock', 'Machines', 'Workflows › Sandboxes', ['See what runs', 'Clean up the disk']),
  page('/system', 'Queue and logs', 'What is waiting, and what failed', 'bolt', 'Machines', 'Workflows › System', ['The queue', 'Logs', 'What each part is doing']),
  {id: 'computer', label: 'Speed and memory', about: 'How much of this computer Fusion uses, its addresses and logs', icon: 'tune', group: 'Machines',
    groups: ['Hardware and speed', 'Web app and API', 'Nodes', 'Logs and debugging', 'System'], cards: ['memory', 'busy'], was: 'Settings › Memory, Hardware and speed', can: ['Memory limit', 'Let unused models go', 'Slow down when this computer is busy'], also: 'pause automatically battery load'},

  page('/storage', 'Storage', 'What each feature takes, and turning them off', 'folder', 'Your data', 'Library › Storage', ['Free up space', 'Remove downloads', 'Turn a feature off', 'Size limit', 'Default store', 'Biggest items', 'Upload to the cloud']),
  {...page('/settings/export', 'Export everything', 'All of it in one folder, in formats other apps open', 'share', 'Your data', undefined, ['Take everything with you', 'Go on with one that stopped']), also: 'leave takeout download my data move out migrate vcard mbox markdown ics'},
  page('/system/backups', 'Backups', 'Copies of the catalogue', 'data', 'Your data', 'Workflows › System › Backups', ['Back up now', 'Go back to a copy']),
  {id: 'files', label: 'Files Fusion reads', about: 'Which files, watched folders, and what is written next to them', icon: 'doc', group: 'Your data',
    groups: ['What to process', 'Watched folders', 'Outputs and re-runs', 'Archive', 'Storage', 'Exports'], cards: [], was: 'Settings › What to process, Outputs'},
  {id: 'connected', label: 'Connected apps', about: 'Email accounts, Mattermost, Telegram and screen capture', icon: 'mail', group: 'Your data', groups: [], cards: ['mail-settings', 'mattermost-settings', 'telegram-settings', 'capture-settings'], was: 'Settings › Email accounts, Telegram, Screen capture', also: 'imap gmail bot record screen mattermost chat channels'},
  page('/settings/use', 'What you use', 'How often you use each part of Fusion, kept on this computer', 'clock', 'Your data', undefined, ['What you never opened', 'Mark what works for you', 'Save the counts']),
  page('/settings/passwords', 'Passwords', 'Sign in with KeePass, Bitwarden or 1Password, and what may', 'lock', 'Your data', undefined, ['Connect a password manager', 'Unlock and lock it', 'What may sign in without asking']),
  {id: 'privacy', label: 'Privacy', about: 'Usage statistics, and where keys and settings are kept', icon: 'shield', group: 'Your data', groups: [], cards: ['privacy', 'secrets', 'store'], was: 'Settings › Privacy, Secrets', also: 'secrets api keys telemetry'}
];

/** The topic that holds a part of the page (what comes after # in an older address), if any. */
export function topicOf(part: string): string | null {
  if (!part) {
    return null;
  }
  return part === 'ai' ? 'models' : TOPICS.find(t => t.cards.includes(part))?.id || null;
}
