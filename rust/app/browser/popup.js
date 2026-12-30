// The button's window: connect this browser once; then a title, a note and Save.
const main = document.getElementById('main');
const $ = id => document.getElementById(id);
const show = id => main.replaceChildren($(id).content.cloneNode(true));
const said = (text, bad) => {
  $('said').textContent = text;
  $('said').classList.toggle('bad', !!bad);
};
const names = v => v.split(',').map(n => n.trim()).filter(Boolean);
let tab;

async function connect() {
  show('t-connect');
  const {ask, code} = await Fusion.ask();
  $('code').textContent = code;
  $('connect').focus();
  $('connect').onclick = async () => {
    const {at} = await Fusion.settings();
    const agent = navigator.userAgent;
    const name = /Edg\//.test(agent) ? 'Edge' : /Firefox\//.test(agent) ? 'Firefox' : /OPR\//.test(agent) ? 'Opera' : 'Chrome';
    await ext.tabs.create({url: `${at}/capture/browser?ask=${ask}&name=${encodeURIComponent(name)}`});
    window.close();
  };
}

async function away(why) {
  show('t-away');
  if (why) {
    said(why, true);
  }
  $('at').value = (await Fusion.settings()).at;
  $('again').onclick = () => void start();
  $('keep').onclick = async () => {
    const r = await ext.runtime.sendMessage({page: 'auto', tab, more: {}});
    said(r.said, !r.ok);
  };
  $('address').onsubmit = async e => {
    e.preventDefault();
    try {
      await Fusion.setAddress($('at').value.trim());
      await start();
    } catch (x) {
      said(x.message, true);
    }
  };
  $('again').focus();
}

/** The last name after a comma is the one being typed, so what's offered has the names before it. */
function offer(id, all) {
  const box = $(id);
  const list = $(`${id}-l`);
  const fill = () => {
    const before = id === 'collection' ? '' : box.value.replace(/[^,]*$/, '').replace(/,\s*$/, ', ');
    const have = names(before).map(n => n.toLowerCase());
    list.replaceChildren(...all.filter(n => !have.includes(n.toLowerCase())).slice(0, 200).map(n => new Option('', before + n)));
  };
  box.addEventListener('input', fill);
  fill();
}

async function form() {
  show('t-form');
  $('title').value = tab.title || '';
  const f = main.querySelector('form');
  const what = f.elements.what;
  $('note').focus();
  // (Enter in a note is a new line; with Ctrl or Command it saves)
  $('note').onkeydown = e => {
    if (e.key === 'Enter' && (e.ctrlKey || e.metaKey)) {
      f.requestSubmit();
    }
  };
  f.onsubmit = async e => {
    e.preventDefault();
    const more = {title: $('title').value.trim(), note: $('note').value.trim(), people: names($('people').value), tags: names($('tags').value), collection: $('collection').value.trim()};
    const button = f.querySelector('button');
    button.disabled = true;
    said('Saving…');
    const mode = what.value;
    const r = await ext.runtime.sendMessage(mode === 'pick' ? {pick: true, tab, more} : mode === 'link' ? {link: true, tab, more} : {page: mode, tab, more});
    if (r.ok && mode === 'pick') {
      return window.close();
    }
    said(r.said, !r.ok);
    button.disabled = r.ok;
    if (r.ok) {
      setTimeout(() => window.close(), 1200);
    }
  };
  // whether something is selected, and the page's own title
  try {
    await ext.scripting.executeScript({target: {tabId: tab.id}, files: ['readability.js', 'page.js']});
    const [{result}] = await ext.scripting.executeScript({target: {tabId: tab.id}, func: () => globalThis.__fusionSave.about()});
    if ($('title').value === (tab.title || '')) {
      $('title').value = result.title;
    }
    what[1].disabled = !result.selected;
    what.value = result.selected ? 'selection' : 'page';
  } catch {
    // (the browser's own pages, its PDF window: the file or the link)
    what[1].disabled = what[2].disabled = true;
  }
  const c = await Fusion.call('choices');
  if (c.ok) {
    offer('people', c.body.people);
    offer('tags', c.body.tags);
    offer('collection', c.body.collections);
  }
}

async function start() {
  [tab] = await ext.tabs.query({active: true, currentWindow: true});
  // (Firefox asks for this apart; Chrome gave it when the extension was added)
  const reach = {origins: ['http://127.0.0.1/*', 'http://localhost/*']};
  if (!(await ext.permissions.contains(reach))) {
    show('t-connect');
    main.querySelector('p').textContent = 'Let this extension reach Fusion on this computer.';
    $('code').remove();
    $('connect').textContent = 'Allow';
    $('connect').onclick = () => ext.permissions.request(reach).then(ok => ok && start());
    return;
  }
  await Fusion.key();
  const me = await Fusion.call('me');
  if (me.status === 0) {
    return away(me.body.error === 'Fusion isn’t open.' ? '' : me.body.error);
  }
  if (me.status === 409) {
    return away(me.body.error);
  }
  if (!me.ok) {
    return connect();
  }
  void ext.runtime.sendMessage({flush: true});
  if (!/^(https?|file):/.test(tab?.url || '')) {
    main.replaceChildren(Object.assign(document.createElement('p'), {textContent: 'Open a web page to save it. This one is the browser’s own.'}));
    return;
  }
  await form();
}

void start();
