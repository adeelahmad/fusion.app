'use strict';
// Quick Search: from anywhere (its global shortcut, or Search… in the menu bar) finds everything the app's own box does
// (⌘K, web/src/spotlight): your words and snippets, what you copied, people, pages, files, what was said, things to do.
// Return puts a text into the app you came from, or opens what isn't one; ⌘Return opens where it's from in Fusion.
const T = window.__TAURI__;
const invoke = (cmd, args) => T.core.invoke(cmd, args);
const $ = (id) => document.getElementById(id);
const q = $('q');
const list = $('results');
const note = $('note');
let hits = [];
let pick = 0;
let seq = 0;
let timer = 0;

function clock(t) {
  t = Math.max(0, Math.floor(t || 0));
  const h = Math.floor(t / 3600);
  const m = Math.floor((t % 3600) / 60);
  const s = String(t % 60).padStart(2, '0');
  return h ? `${h}:${String(m).padStart(2, '0')}:${s}` : `${m}:${s}`;
}

// What was found, as one list, the group with the best match first: `text` is what's inserted, `go` what's opened.
let parts = {};
const TEXTS = ['entry', 'clip', 'answer', 'line'];
function flat() {
  const by = new Map();
  for (const i of [...(parts.names || []), ...(parts.files || parts.words || [])]) {
    const had = by.get(i.key);
    by.set(i.key, had ? { ...had, ...i, group: had.group, score: Math.max(had.score, i.score) } : i);
  }
  const groups = new Map();
  const put = (i) => groups.set(i.group, [...(groups.get(i.group) || []), i]);
  by.forEach(put);
  (parts.lines || []).forEach((l, n) => put({ key: `line:${n}:${l.text}`, kind: 'line', group: 'Lines to put in', title: l.text, text: l.text, detail: '', about: [l.title, l.t != null && clock(l.t)].filter(Boolean).join(' · '), href: l.url, score: 50 - n }));
  // nothing typed yet: what you can put in comes before what you can open
  const first = (g) => g[0].score + (!asked && TEXTS.includes(g[0].kind) ? 100 : 0);
  return [...groups.values()].map((g) => g.sort((a, b) => b.score - a.score).slice(0, 6)).sort((a, b) => first(b) - first(a)).flat().concat(parts.more || []);
}

function el(tag, name, text) {
  const e = document.createElement(tag);
  if (name) e.className = name;
  if (text) e.textContent = text;
  return e;
}

function render() {
  list.textContent = '';
  let group = null;
  let box = null;
  hits.forEach((h, i) => {
    if (h.group !== group) {
      group = h.group;
      box = el('div', 'group');
      box.setAttribute('role', 'group');
      const head = el('div', 'head', group);
      head.id = `g${i}`;
      box.setAttribute('aria-labelledby', head.id);
      box.append(head);
      list.append(box);
    }
    const row = el('div', 'row');
    row.setAttribute('role', 'option');
    row.id = `r${i}`;
    const title = el('div', 'title');
    const side = [h.detail, h.kind === 'file' && h.dated ? new Date(h.dated * 1000).toLocaleDateString() : ''].filter(Boolean).join(', ');
    title.append(el('span', 'name', h.title.replace(/\s+/g, ' ').slice(0, 300)), el('span', 'when', side));
    row.append(title);
    if ((h.snippet || []).length) {
      const line = el('div', 'line');
      if (h.at != null || h.speaker) line.append(el('b', '', `${[h.at != null && clock(h.at), h.speaker].filter(Boolean).join(' ')} `));
      for (const p of h.snippet) line.append(el(p.hit ? 'mark' : 'span', '', p.t));
      row.append(line);
    } else if (h.about && (h.kind === 'line' || h.picture)) {
      row.append(el('div', 'line', h.about.replace(/\s+/g, ' ').slice(0, 300)));
    }
    row.addEventListener('mousemove', () => {
      if (pick !== i) {
        pick = i;
        moved = h.key;
        mark(false);
      }
    });
    row.addEventListener('click', () => use(i));
    box.append(row);
  });
  mark();
}

const rows = () => [...list.querySelectorAll('.row')];
function mark(scroll = true) {
  rows().forEach((r, i) => r.setAttribute('aria-selected', String(i === pick)));
  const h = hits[pick];
  if (h) q.setAttribute('aria-activedescendant', `r${pick}`);
  else q.removeAttribute('aria-activedescendant');
  if (scroll) rows()[pick]?.scrollIntoView({ block: 'nearest' });
  const keep = h && !h.picture && (h.kind === 'clip' || h.kind === 'line');
  $('help').textContent = !h
    ? '↑ ↓ to choose · Esc to close'
    : !TEXTS.includes(h.kind)
      ? `Return to ${h.kind === 'action' || h.kind === 'agent' ? 'do it' : 'open'} · Esc to close`
      : `Return to ${MAC ? 'insert' : 'copy'} · ${CMD}Return to open${keep ? ` · ${CMD}S to keep as a snippet` : ''}`;
}

const MAC = /Mac/.test(navigator.platform);
const CMD = MAC ? '⌘' : 'Ctrl+';
const say = (e) => {
  note.textContent = String((e && e.message) || e);
};

let moved = null; // what the arrows chose: it stays chosen as more comes in
let asked = '';
function shown() {
  hits = flat();
  pick = Math.max(0, moved ? hits.findIndex((h) => h.key === moved) : 0);
  render();
}

const today = () => {
  const d = new Date();
  return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`;
};

// Names at once; what's in the files by its words a moment later, then by meaning too.
function search() {
  const text = q.value.trim();
  const mine = ++seq;
  const later = (ms) => new Promise((r) => setTimeout(r, ms));
  const find = async (part, wait) => {
    await later(wait);
    if (mine !== seq) return;
    const r = await invoke('fusion_quick_find', { q: text, part, today: today() });
    if (mine !== seq || r.gone) return;
    if (part === 'names') {
      asked = text;
      // (what's in the files for the words before stays until the new words' answer)
      parts = { ...(text.length > 1 ? parts : {}), names: r.items, more: r.more };
      note.textContent = '';
    } else {
      parts[part] = r.items;
      if (part === 'files') note.textContent = r.total ? `${r.total} ${r.total === 1 ? 'file has' : 'files have'} it.` : '';
    }
    shown();
  };
  find('names', 0).catch((e) => mine === seq && say(e));
  if (text.length > 1) {
    find('lines', 120).catch(() => {});
    find('words', 120)
      .then(() => find('files', 260))
      .catch(() => {});
  }
}

// Return: a text goes into the app you came from (elsewhere than on a Mac it's copied); a recording opens.
async function use(i) {
  const h = hits[i];
  if (!h) return;
  try {
    if (!TEXTS.includes(h.kind)) {
      await go(h);
      return;
    }
    const r = await invoke('fusion_quick_insert', { kind: h.kind, id: String(h.id || ''), text: h.text || '' });
    if (r.did !== 'copy') return;
    if (r.text == null) {
      note.textContent = 'Open the Clipboard page to copy a picture.';
      return;
    }
    await navigator.clipboard.writeText(r.text);
    invoke('fusion_quick_hide');
  } catch (e) {
    say(e);
  }
}

async function go(h) {
  try {
    if (h.href) await invoke('fusion_quick_go', { to: h.href, text: h.text || '' });
  } catch (e) {
    say(e);
  }
}

async function keep(h) {
  if (h.picture || (h.kind !== 'clip' && h.kind !== 'line')) return;
  try {
    const added = await invoke('fusion_quick_keep', { kind: h.kind, id: String(h.id || ''), text: h.text || '' });
    note.textContent = added ? 'Added to your dictionary as a snippet.' : 'Your dictionary has it already.';
  } catch (e) {
    say(e);
  }
}

q.addEventListener('input', () => {
  moved = null;
  clearTimeout(timer);
  timer = setTimeout(search, 40);
});

document.addEventListener('keydown', (e) => {
  if (choosing) return;
  if (e.key === 'Escape' || ((MAC ? e.metaKey : e.ctrlKey) && !e.altKey && !e.shiftKey && e.code === 'KeyK')) {
    e.preventDefault();
    invoke('fusion_quick_hide');
  } else if (e.key === 'ArrowDown' && hits.length) {
    e.preventDefault();
    pick = (pick + 1) % hits.length;
    moved = hits[pick].key;
    mark();
  } else if (e.key === 'ArrowUp' && hits.length) {
    e.preventDefault();
    pick = (pick - 1 + hits.length) % hits.length;
    moved = hits[pick].key;
    mark();
  } else if (e.key === 'Enter' && !e.isComposing) {
    e.preventDefault();
    if (e.metaKey || e.ctrlKey) {
      if (hits[pick]) go(hits[pick]);
    } else use(pick);
  } else if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 's') {
    e.preventDefault();
    if (hits[pick]) keep(hits[pick]);
  }
});

// The keys that open this window: shown at the bottom, and chosen in a panel of their own (Change, or Search Shortcut… in
// the menu). Cmd+Space is Spotlight's until it's turned off in System Settings: the steps say how, and it's looked at
// every second and a half until the keys are free (src-tauri/src/hotkeys.rs).
let listening = false;
let choosing = false;
let keys = { keys: '', said: '', works: null, waiting: null, problem: null, os: '' };
let looking = 0;

const plain = (k) => k.toLowerCase().replace('option', 'alt').replace(/cmd|command|meta/, 'super').split('+').sort().join('+');
const same = (a, b) => plain(a) === plain(b);
function offers() {
  if (keys.os === 'macos') {
    return [
      { keys: 'Alt+Space', name: 'Option+Space' },
      { keys: 'Cmd+Space', name: 'Cmd+Space', about: 'In place of Spotlight' },
    ];
  }
  return [{ keys: 'Alt+Space', name: 'Alt+Space' }];
}

function choice(on, name, about, press) {
  const b = el('button', 'choice');
  b.type = 'button';
  b.setAttribute('role', 'radio');
  b.setAttribute('aria-checked', String(on));
  b.append(el('b', '', name), el('span', '', about));
  b.addEventListener('click', press);
  return b;
}

function showKeys() {
  $('keys').textContent = keys.works || 'no keys';
  document.body.classList.toggle('choosing', choosing);
  $('shortcut').hidden = !choosing;
  list.hidden = choosing;
  $('now').hidden = choosing;
  $('done').hidden = !choosing;
  if (!choosing) return;
  $('help').textContent = listening ? 'Esc to keep the ones you have' : 'Esc to go back';
  const known = offers();
  const own = keys.keys && !known.some((o) => same(o.keys, keys.keys));
  const at = [...$('choices').children].indexOf(document.activeElement);
  $('choices').replaceChildren(
    ...known.map((o) => choice(!listening && same(o.keys, keys.keys), o.name, o.about || '', () => choose(o.keys))),
    listening
      ? choice(true, 'Press the keys…', keys.os === 'macos' ? 'With Cmd, Ctrl or Option held' : 'With Ctrl or Alt held', () => {})
      : choice(own, own ? keys.said : 'Other keys', own ? 'Press to change' : 'Press the ones you want', listen),
    choice(!listening && !keys.keys, 'No keys', 'Only from the menu', () => choose('')),
  );
  if (at >= 0) $('choices').children[at].focus();
  $('steps').hidden = !keys.waiting || listening;
  if (keys.waiting) {
    const spotlight = keys.waiting === 'Spotlight';
    $('steps-why').textContent = `macOS uses ${keys.said} for ${keys.waiting}. Turn that off once, and the keys are Fusion’s:`;
    $('steps-where').textContent = spotlight || keys.waiting === 'Finder search' ? 'Spotlight' : 'the list that has it';
    $('steps-what').hidden = !spotlight;
    $('steps-until').textContent = keys.works ? `Until then, ${keys.works} opens search.` : '';
  }
  clearInterval(looking);
  looking = keys.waiting ? setInterval(readKeys, 1500) : 0;
}

async function readKeys() {
  const waited = keys.waiting && keys.said;
  try {
    keys = await invoke('fusion_quick_shortcut', { keys: null });
  } catch (e) {
    say(e);
  }
  if (waited && !keys.waiting && keys.works) {
    note.textContent = `Done. ${keys.works} opens search from any app now.`;
    // (you're in System Settings: this window has nothing left to say there)
    if (!document.hasFocus()) setTimeout(() => document.hasFocus() || invoke('fusion_quick_hide', { stay: true }), 5000);
  } else if (keys.problem) {
    note.textContent = keys.problem;
  }
  showKeys();
}

async function choose(combo) {
  await stopListening();
  try {
    keys = await invoke('fusion_quick_shortcut', { keys: combo });
    note.textContent = keys.problem || (keys.waiting ? '' : keys.works ? `${keys.works} opens search from any app now.` : 'Search opens only from the menu now.');
  } catch (err) {
    say(err);
  }
  showKeys();
}

function listen() {
  listening = true;
  note.textContent = '';
  invoke('fusion_quick_listen', { on: true });
  showKeys();
}
async function stopListening() {
  if (!listening) return;
  listening = false;
  await invoke('fusion_quick_listen', { on: false });
}

function openKeys() {
  choosing = true;
  note.textContent = '';
  readKeys().then(() => ($('choices').querySelector('[aria-checked="true"]') || $('choices').firstChild).focus());
}
async function closeKeys() {
  await stopListening();
  choosing = false;
  clearInterval(looking);
  note.textContent = '';
  showKeys();
  mark();
  q.focus();
}
$('change').addEventListener('click', openKeys);
$('done').addEventListener('click', closeKeys);
$('system').addEventListener('click', () => invoke('fusion_quick_system').catch(say));
window.addEventListener('blur', () => stopListening().then(showKeys));

// A key by its place on the keyboard: with Option held, or in another script, it types something else.
const PLACES = { Escape: 'Escape', Comma: ',', Period: '.', Minus: '-', Equal: '=', Semicolon: ';', Quote: "'", Slash: '/', Backslash: '\\', Backquote: '`', BracketLeft: '[', BracketRight: ']' };
const named = (code) => PLACES[code] || (/^(Key[A-Z]|Digit\d)$/.test(code) ? code.slice(-1) : /^(F\d+|Space|Enter|Tab|Backspace|Delete|Insert|Home|End|PageUp|PageDown|Arrow\w+)$/.test(code) ? code : null);
window.addEventListener(
  'keydown',
  async (e) => {
    if (!choosing) return;
    if (!listening) {
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        closeKeys();
      } else if (e.key.startsWith('Arrow') && document.activeElement.parentElement === $('choices')) {
        e.preventDefault();
        const all = [...$('choices').children];
        const by = e.key === 'ArrowDown' || e.key === 'ArrowRight' ? 1 : -1;
        all[(all.indexOf(document.activeElement) + by + all.length) % all.length].focus();
      }
      if (e.key !== 'Tab') e.stopPropagation();
      return;
    }
    e.preventDefault();
    e.stopPropagation();
    if (['Shift', 'Control', 'Alt', 'Meta', 'AltGraph'].includes(e.key)) return;
    const mods = [e.metaKey && (keys.os === 'macos' ? 'Cmd' : 'Super'), e.ctrlKey && 'Ctrl', e.altKey && 'Alt', e.shiftKey && 'Shift'].filter(Boolean);
    if (e.key === 'Escape' && !mods.length) {
      await stopListening();
      showKeys();
      return;
    }
    const key = named(e.code);
    if (!key) {
      note.textContent = 'That key can’t be used. Press another.';
      return;
    }
    if (!/^F\d+$/.test(key) && !mods.some((m) => m !== 'Shift')) {
      note.textContent = keys.os === 'macos' ? 'Hold Cmd, Ctrl or Option with it.' : 'Hold Ctrl or Alt with it.';
      return;
    }
    choose([...mods, key].join('+'));
  },
  true,
);

T.event.listen('quick-open', () => {
  if (choosing) closeKeys();
  q.focus();
  q.select();
  moved = null;
  search();
  readKeys();
});
T.event.listen('quick-keys', openKeys);
search();
if (location.hash === '#keys') openKeys();
else readKeys();
q.focus();
