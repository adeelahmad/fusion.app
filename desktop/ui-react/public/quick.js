'use strict';
// Quick Search: from anywhere (its global shortcut, or Search… in the menu bar) finds your words and snippets, what
// you copied, lines of the archive, and recordings (the fusion_quick_search command). Return puts a text into the app
// you came from, or opens a recording at the line found; ⌘Return opens where it's from in Fusion.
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

// A snippet's words, its matches marked - built from the parsed text, never inserted as HTML.
function snippet(html) {
  const out = document.createDocumentFragment();
  const doc = new DOMParser().parseFromString(`<p>${html || ''}</p>`, 'text/html');
  for (const n of doc.body.firstChild ? doc.body.firstChild.childNodes : []) {
    if (n.nodeType === Node.TEXT_NODE) out.appendChild(document.createTextNode(n.textContent));
    else if (n.nodeType === Node.ELEMENT_NODE) {
      const tag = n.tagName;
      const el = document.createElement(tag === 'MARK' || tag === 'B' || tag === 'EM' ? 'mark' : 'span');
      el.textContent = n.textContent;
      out.appendChild(el);
    }
  }
  return out;
}

// What was found, as one list: {kind, id, text, title, side, line, go}; `text` is what's inserted.
function flat(r) {
  const out = [];
  for (const e of r.entries || []) {
    out.push({ group: 'Dictionary', kind: 'entry', id: e.id, text: e.text, title: e.text, side: e.shortcut || '', line: e.note || '', go: '/dictionary' });
  }
  for (const c of r.clips || []) {
    const picture = c.kind === 'picture';
    const title = picture ? 'Picture' : c.kind === 'files' ? c.text.split('\n').map((p) => p.split('/').pop()).join(', ') : c.text;
    out.push({ group: 'Copied', kind: 'clip', id: c.id, text: picture ? '' : c.text, picture, title, side: c.app_name || '', line: picture ? c.text : '', go: '/clipboard' });
  }
  for (const l of r.lines || []) {
    out.push({ group: 'From the archive', kind: 'line', id: '', text: l.text, title: l.text, side: '', line: [l.title, l.t != null && clock(l.t)].filter(Boolean).join(' · '), go: l.url });
  }
  for (const h of r.results || []) {
    const s = (h.snippets || [])[0];
    out.push({ group: 'Recordings', kind: 'file', id: h.id, t: s ? s.t0 : null, title: h.title || (h.name || '').replace(/\.[^.]+$/, ''), side: h.dated ? new Date(h.dated * 1000).toLocaleDateString() : '', said: s });
  }
  return out;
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
    title.append(el('span', 'name', h.title.replace(/\s+/g, ' ').slice(0, 300)), el('span', 'when', h.side));
    row.append(title);
    if (h.said) {
      const line = el('div', 'line');
      line.append(el('b', '', `${clock(h.said.t0)}${h.said.speaker ? ' ' + h.said.speaker : ''} `), snippet(h.said.html));
      row.append(line);
    } else if (h.line) {
      row.append(el('div', 'line', h.line.replace(/\s+/g, ' ').slice(0, 300)));
    }
    row.addEventListener('mousemove', () => {
      if (pick !== i) {
        pick = i;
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
    : h.kind === 'file'
      ? 'Return to open · Esc to close'
      : `Return to ${MAC ? 'insert' : 'copy'} · ${CMD}Return to open${keep ? ` · ${CMD}S to keep as a snippet` : ''}`;
}

const MAC = /Mac/.test(navigator.platform);
const CMD = MAC ? '⌘' : 'Ctrl+';
const say = (e) => {
  note.textContent = String((e && e.message) || e);
};

async function search() {
  const text = q.value.trim();
  const mine = ++seq;
  try {
    const r = await invoke('fusion_quick_search', { q: text });
    if (mine !== seq) return;
    hits = flat(r);
    pick = 0;
    const files = (r.results || []).length;
    note.textContent = hits.length ? (r.total > files ? `${r.total} recordings; the first ${files}` : '') : text ? `Nothing has “${text}”.` : '';
    render();
  } catch (e) {
    if (mine === seq) say(e);
  }
}

// Return: a text goes into the app you came from (elsewhere than on a Mac it's copied); a recording opens.
async function use(i) {
  const h = hits[i];
  if (!h) return;
  try {
    if (h.kind === 'file') {
      await invoke('fusion_quick_open', { id: h.id, t: h.t });
      return;
    }
    const r = await invoke('fusion_quick_insert', { kind: h.kind, id: String(h.id), text: h.text });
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
    if (h.kind === 'file') await invoke('fusion_quick_open', { id: h.id, t: h.t });
    else await invoke('fusion_quick_go', { to: h.go });
  } catch (e) {
    say(e);
  }
}

async function keep(h) {
  if (h.picture || (h.kind !== 'clip' && h.kind !== 'line')) return;
  try {
    const added = await invoke('fusion_quick_keep', { kind: h.kind, id: String(h.id), text: h.text });
    note.textContent = added ? 'Added to your dictionary as a snippet.' : 'Your dictionary has it already.';
  } catch (e) {
    say(e);
  }
}

q.addEventListener('input', () => {
  clearTimeout(timer);
  timer = setTimeout(search, 160);
});

document.addEventListener('keydown', (e) => {
  if (listening) return;
  if (e.key === 'Escape') {
    e.preventDefault();
    invoke('fusion_quick_hide');
  } else if (e.key === 'ArrowDown' && hits.length) {
    e.preventDefault();
    pick = (pick + 1) % hits.length;
    mark();
  } else if (e.key === 'ArrowUp' && hits.length) {
    e.preventDefault();
    pick = (pick - 1 + hits.length) % hits.length;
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

// The shortcut: shown, and changed by pressing the new keys.
let listening = false;
const keys = $('keys');
async function showKeys() {
  try {
    keys.textContent = (await invoke('fusion_quick_shortcut', { keys: null })) || 'none';
  } catch {
    keys.textContent = '?';
  }
}
$('change').addEventListener('click', () => {
  listening = true;
  keys.textContent = 'press the keys…';
  keys.classList.add('listening');
});
const NAMES = { ' ': 'Space', ArrowUp: 'Up', ArrowDown: 'Down', ArrowLeft: 'Left', ArrowRight: 'Right' };
window.addEventListener('keydown', async (e) => {
  if (!listening) return;
  e.preventDefault();
  e.stopPropagation();
  if (e.key === 'Escape') {
    listening = false;
    keys.classList.remove('listening');
    showKeys();
    return;
  }
  if (['Shift', 'Control', 'Alt', 'Meta'].includes(e.key)) return;
  const mods = [e.metaKey && 'Cmd', e.ctrlKey && 'Ctrl', e.altKey && 'Alt', e.shiftKey && 'Shift'].filter(Boolean);
  if (!mods.length) {
    note.textContent = 'Hold Cmd, Ctrl or Alt with it.';
    return;
  }
  const key = NAMES[e.key] || (e.code.startsWith('Key') ? e.code.slice(3) : e.code.startsWith('Digit') ? e.code.slice(5) : e.key.length === 1 ? e.key.toUpperCase() : e.key);
  const combo = [...mods, key].join('+');
  listening = false;
  keys.classList.remove('listening');
  try {
    keys.textContent = await invoke('fusion_quick_shortcut', { keys: combo });
    note.textContent = `Quick Search opens with ${combo} now.`;
  } catch (err) {
    note.textContent = String((err && err.message) || err);
    showKeys();
  }
}, true);

T.event.listen('quick-open', () => {
  q.focus();
  q.select();
  search();
});
search();
showKeys();
q.focus();
