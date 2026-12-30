// Keeps what you save until Fusion has it, and the right-click menu and shortcuts. (Firefox lists fusion.js itself.)
if (typeof Fusion === 'undefined') {
  importScripts('fusion.js');
}

const MENUS = [
  ['page', 'Save this page', ['page']], ['selection', 'Save what’s selected', ['selection']], ['link', 'Save this link', ['link']],
  ['image', 'Save this picture', ['image']], ['pick', 'Pick a part to save', ['page', 'selection', 'link', 'image']]
];

ext.runtime.onInstalled.addListener(async () => {
  await ext.contextMenus.removeAll();
  for (const [id, title, contexts] of MENUS) {
    ext.contextMenus.create({id, title, contexts, documentUrlPatterns: ['http://*/*', 'https://*/*', 'file:///*']});
  }
});

const inPage = (tab, func, ...args) => ext.scripting.executeScript({target: {tabId: tab.id}, func, args}).then(r => r[0]?.result);
const ready = tab => ext.scripting.executeScript({target: {tabId: tab.id}, files: ['readability.js', 'page.js']});

async function badge(text, bad) {
  await ext.action.setBadgeBackgroundColor({color: bad ? '#b3261e' : '#1a7f4b'});
  await ext.action.setBadgeText({text});
}

/** Says how it went on the page, else on the button. */
async function say(tab, text, bad) {
  try {
    await ready(tab);
    await inPage(tab, (t, b) => globalThis.__fusionSave.say(t, b), text, !!bad);
  } catch {
    await badge(bad ? '!' : '✓', bad);
    if (!bad) {
      setTimeout(() => void waiting(), 2500);
    }
  }
}

// ---- what waits for Fusion ----

const KEEP = 'wait-';
async function queue() {
  const all = await ext.storage.local.get(null);
  return Object.keys(all).filter(k => k.startsWith(KEEP)).sort().map(k => [k, all[k]]);
}

async function waiting() {
  const n = (await queue()).length;
  await badge(n ? String(n) : '', true);
  if (n) {
    await ext.alarms.create('send', {periodInMinutes: 1});
  } else {
    await ext.alarms.clear('send');
  }
  return n;
}

let sending = null;
/** Sends what waits, the oldest first: what stopped it, if something did. */
function flush() {
  sending ??= (async () => {
    let why = null;
    for (const [k, what] of await queue()) {
      const r = await Fusion.call('send', what);
      if (r.ok || (r.status >= 400 && r.status < 500 && ![401, 408, 409, 429].includes(r.status))) {
        // (Fusion won't ever take a refused one: it's dropped and said, not tried for ever)
        await ext.storage.local.remove(k);
        why = r.ok ? why : r;
        continue;
      }
      why = r;
      break;
    }
    await waiting();
    return why;
  })().finally(() => {
    sending = null;
  });
  return sending;
}

/** Keeps it, then sends it. {ok, said}. */
async function save(what) {
  try {
    await ext.storage.local.set({[`${KEEP}${Date.now()}-${Math.random().toString(36).slice(2, 8)}`]: what});
  } catch {
    return {ok: false, said: 'This browser has no room to keep it.'};
  }
  let why = await flush();
  // (it may have joined a flush that had already listed what waits)
  if (!why && (await queue()).length) {
    why = await flush();
  }
  if (!why) {
    return {ok: true, said: 'Saved to Fusion'};
  }
  // (502 to 504: the web app is there and what's behind it isn't)
  if (why.status === 0 || (why.status >= 502 && why.status <= 504)) {
    return {ok: true, said: 'Fusion is closed. This is sent when it opens.'};
  }
  if (why.status === 401) {
    return {ok: false, said: 'This browser isn’t connected to Fusion. Press the Fusion button to connect it. What you saved waits.'};
  }
  return {ok: false, said: why.body.error || 'Fusion couldn’t take this.'};
}

/** The page, what's selected, or the page's file when it isn't a web page (a PDF, a picture). */
async function savePage(tab, mode, more = {}) {
  let got;
  try {
    await ready(tab);
    const about = await inPage(tab, () => globalThis.__fusionSave.about());
    if (/html|xml/.test(about.type)) {
      const as = mode === 'auto' ? (about.selected ? 'selection' : 'page') : mode;
      got = await inPage(tab, (m, n) => globalThis.__fusionSave.grab(m, n), as, more.title || '');
      if (got.error) {
        return {ok: false, said: got.error};
      }
      return save({...more, ...got});
    }
  } catch {
    // (a page extensions can't read, such as the browser's own PDF window)
  }
  return saveFile(tab, tab.url, more);
}

/** A file by its address: from the page first, since the site may want you signed in; else its link. */
async function saveFile(tab, url, more = {}) {
  let got = null;
  try {
    await ready(tab);
    got = await inPage(tab, u => globalThis.__fusionSave.fetch(u), url);
  } catch {
    got = null;
  }
  if (!got) {
    try {
      const r = await fetch(url, {credentials: 'include'});
      const b = r.ok ? await r.blob() : null;
      if (b && !/html/.test(b.type) && b.size <= 30 * 1024 * 1024) {
        const bytes = new Uint8Array(await b.arrayBuffer());
        let s = '';
        for (let i = 0; i < bytes.length; i += 0x8000) {
          s += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
        }
        got = {data: btoa(s), type: b.type};
      }
    } catch {
      got = null;
    }
  }
  if (got?.data) {
    return save({...more, url, ...got});
  }
  return /^https?:/i.test(url) ? save({...more, url}) : {ok: false, said: 'This page can’t be read by an extension.'};
}

async function startPick(tab, more = {}) {
  try {
    await ready(tab);
    await inPage(tab, m => void globalThis.__fusionSave.pick(m), more);
    return {ok: true};
  } catch {
    return {ok: false, said: 'This page can’t be read by an extension.'};
  }
}

const told = async (tab, going) => {
  const r = await going;
  if (r.said) {
    await say(tab, r.said, !r.ok);
  }
};

ext.contextMenus.onClicked.addListener((info, tab) => {
  if (info.menuItemId === 'link') {
    void told(tab, save({url: info.linkUrl, title: info.linkText || info.selectionText || ''}));
  } else if (info.menuItemId === 'image') {
    void told(tab, saveFile(tab, info.srcUrl));
  } else if (info.menuItemId === 'pick') {
    void told(tab, startPick(tab));
  } else {
    void told(tab, savePage(tab, info.menuItemId));
  }
});

ext.commands.onCommand.addListener(async (name, given) => {
  const tab = given || (await ext.tabs.query({active: true, currentWindow: true}))[0];
  if (tab && name === 'save') {
    await told(tab, savePage(tab, 'auto'));
  } else if (tab && name === 'pick') {
    await told(tab, startPick(tab));
  }
});

ext.runtime.onMessage.addListener((m, from, answer) => {
  if (m.save && from.tab) {
    void told(from.tab, save(m.save));
  } else if (m.page) {
    void savePage(m.tab, m.page, m.more).then(answer);
    return true;
  } else if (m.link) {
    void save({...m.more, url: m.tab.url}).then(answer);
    return true;
  } else if (m.pick) {
    void startPick(m.tab, m.more).then(answer);
    return true;
  } else if (m.flush) {
    void flush().then(async why => answer({why, waiting: (await queue()).length}));
    return true;
  }
});

ext.alarms.onAlarm.addListener(() => void flush());
ext.runtime.onStartup.addListener(() => void flush());
