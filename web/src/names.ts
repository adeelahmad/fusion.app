// Where a page is now, in words the server still writes with the old menus' names ("add a key in Settings › AI"): a
// direction has to lead somewhere. Messages, settings' notes and the nodes' descriptions go through here.
const NOW: [string, string][] = [
  ['Settings › AI spend', 'Settings › Costs'],
  ["Settings › AI's", "Settings › Models'"],
  ['Settings › AI', 'Settings › Models'],
  ['Settings › Search and Ask', 'Settings › Search and chats'],
  ['Settings › Ask', 'Settings › Search and chats'],
  ['Settings › MCP and remote access', 'Settings › Sign-in and remote access'],
  ['Settings › MCP', 'Settings › Sign-in and remote access'],
  ['Settings › Graph', 'Settings › Map and fields'],
  ['Settings › Knowledge graph', 'Settings › Map and fields'],
  ['Settings › Memory', 'Settings › Speed and memory'],
  ['Settings › Plugins', 'Automate › Plugins'],
  ['Settings › Speech to text', 'Settings › Languages and speech'],
  ['Settings › Transcription', 'Settings › Languages and speech'],
  ['Settings › Audio', 'Settings › Languages and speech › Audio'],
  ['Settings › Faces', 'Settings › All settings › Faces'],
  ['Settings › Music', 'Docs › Music'],
  ['Datasets › Fine-tune', 'Teach › Training runs'],
  ['Workflows › Functions', 'Automate › Functions'],
  ['Workflows › Compare', 'Automate › Compare workflows'],
  ['System › Backups', 'Settings › Backups'],
  ['System › Logs', 'Settings › Queue and logs › Logs'],
  ['System › Restart', 'Settings › Queue and logs › Restart'],
  ['System › Tools', 'Settings › Queue and logs › Tools'],
  ['System › Catalogue', 'Settings › Queue and logs › Catalogue'],
  ['System › Web app', 'Settings › Queue and logs › Web app'],
  ['Storage › ', 'Settings › Storage › ']
];

/** The text with each old place's name as it is now. */
export function nowNames(text: string): string {
  if (!/[›>]/.test(text)) {
    return text;
  }
  for (let [was, now] of NOW) {
    let at = was.replace(/[.*+?^${}()|[\]\\]/g, '\\$&').replace(' › ', ' [›>] ');
    // not inside a longer path (System Settings › …, Settings › Storage › …), nor the start of a longer word
    text = text.replace(new RegExp(`(?<![›>] )(?<!System )(?<!Account & )\\b${at}${/\w$/.test(was) ? '\\b' : ''}`, 'g'), now);
  }
  return text;
}
