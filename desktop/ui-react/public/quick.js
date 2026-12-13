'use strict';
// Quick Search: Fusion's search from anywhere (its global shortcut, or Search… in the menu bar). Results come from
// the fusion_quick_search command; Return opens the recording at the line found, in Fusion's window.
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

function render() {
  list.textContent = '';
  hits.forEach((h, i) => {
    const li = document.createElement('li');
    li.setAttribute('role', 'option');
    li.setAttribute('aria-selected', String(i === pick));
    li.id = `r${i}`;
    const title = document.createElement('div');
    title.className = 'title';
    const name = document.createElement('span');
    name.textContent = h.title || (h.name || '').replace(/\.[^.]+$/, '');
    const when = document.createElement('span');
    when.className = 'when';
    when.textContent = h.dated ? new Date(h.dated * 1000).toLocaleDateString() : '';
    title.append(name, when);
    li.appendChild(title);
    const s = (h.snippets || [])[0];
    if (s) {
      const line = document.createElement('div');
      line.className = 'line';
      const who = document.createElement('b');
      who.textContent = `${clock(s.t0)}${s.speaker ? ' ' + s.speaker : ''} `;
      line.append(who, snippet(s.html));
      li.appendChild(line);
    }
    li.addEventListener('mousemove', () => {
      if (pick !== i) {
        pick = i;
        mark();
      }
    });
    li.addEventListener('click', () => open(i));
    list.appendChild(li);
  });
  q.setAttribute('aria-activedescendant', hits.length ? `r${pick}` : '');
}

function mark() {
  [...list.children].forEach((li, i) => li.setAttribute('aria-selected', String(i === pick)));
  q.setAttribute('aria-activedescendant', `r${pick}`);
  list.children[pick]?.scrollIntoView({ block: 'nearest' });
}

async function search() {
  const text = q.value.trim();
  const mine = ++seq;
  if (!text) {
    hits = [];
    note.textContent = '';
    render();
    return;
  }
  try {
    const r = await invoke('fusion_quick_search', { q: text });
    if (mine !== seq) return;
    hits = r.results || [];
    pick = 0;
    note.textContent = hits.length ? (r.total > hits.length ? `${r.total} recordings; the first ${hits.length}` : '') : `Nothing says “${text}”.`;
    render();
  } catch (e) {
    if (mine === seq) note.textContent = String((e && e.message) || e);
  }
}

async function open(i) {
  const h = hits[i];
  if (!h) return;
  const s = (h.snippets || [])[0];
  try {
    await invoke('fusion_quick_open', { id: h.id, t: s ? s.t0 : null });
  } catch (e) {
    note.textContent = String((e && e.message) || e);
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
  } else if (e.key === 'Enter') {
    e.preventDefault();
    open(pick);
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
});
showKeys();
q.focus();
