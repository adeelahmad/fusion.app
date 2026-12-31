// A BlockSuite page (the editor AFFiNE is made of) for one of Fusion's things, kept through the API: its Yjs state,
// words, title, view and links are sent a moment after each change; attachments go by key to /api/page-blobs. @ and #
// find anything Fusion knows (mention/find.ts); picking one writes a link to its page (with the thing's id after #ref=, so
// the page knows what it links to), or puts the thing itself in the page (embedBlock.ts).
import type {AffineInlineEditor} from '@blocksuite/affine-components/rich-text';
import {focusTextModel, getInlineEditorByModel, insertContent} from '@blocksuite/affine-components/rich-text';
import {ConfigExtension, type EditorHost} from '@blocksuite/block-std';
import {FetchUtils} from '@blocksuite/affine-shared/adapters';
import {AffineSchemas, AffineSlashMenuWidget, EdgelessEditorBlockSpecs, EmbedGithubBlockService, EmbedLoomBlockService, EmbedYoutubeBlockService, PageEditorBlockSpecs, type AffineLinkedDocWidget} from '@blocksuite/blocks';
import {effects as blocksEffects} from '@blocksuite/blocks/effects';
import {AffineEditorContainer} from '@blocksuite/presets';
import {effects as presetsEffects} from '@blocksuite/presets/effects';
import {type BlockModel, type BlockSnapshot, type Doc, DocCollection, Schema, Text} from '@blocksuite/store';
import type {BlobSource} from '@blocksuite/sync';
import {Signal} from '@preact/signals-core';
import {html} from 'lit';
import {unsafeHTML} from 'lit/directives/unsafe-html.js';
import * as Y from 'yjs';
import '@toeverything/theme/style.css';
import {byName, Found, FoundGroup, inFiles, inGroups} from '../mention/find';
import {MAKES} from '../mention/make';
import {failed} from './model';
import {embeds, pathOf, refOf} from '../mention/refs';
import {lineSvg, type LineIcon} from '../shell/icons';
import {ASK, type Asking, type Heading, MAKE, type Making} from './asks';
import {blocksOf, fromMarkdown, markdownOf, putBlocks} from './fromMarkdown';
import {canvasMenu, isOwnPageKey, ownBar, ownMenus, ownPage} from './picked';
import type {Item} from '../spotlight/model';
import {embed, embedView, registerEmbeds} from './embedBlock';
import {fetchPicture} from './pictures';

type SlashMenuItem = (typeof AffineSlashMenuWidget.DEFAULT_CONFIG)['items'][number];

let ready = false;
function register() {
  if (!ready) {
    ownBar();
    blocksEffects();
    presetsEffects();
    registerEmbeds();
    ownMenus();
    // BlockSuite sends the address of every pasted picture, and of a video's link made a card, to a server of AFFiNE's:
    // here Fusion fetches the picture itself, and the card says what the video's own site says
    FetchUtils.fetchImage = fetchPicture;
    for (let s of [EmbedGithubBlockService, EmbedLoomBlockService, EmbedYoutubeBlockService]) {
      (s as unknown as {linkPreviewer: {query: () => Promise<object>}}).linkPreviewer.query = async () => ({});
    }
    let {items} = AffineSlashMenuWidget.DEFAULT_CONFIG;
    items.splice(items.findIndex(i => 'groupName' in i && i.groupName === 'Content & Media') + 1, 0, slashItem());
    items.splice(items.findIndex(i => 'groupName' in i && i.groupName === 'Basic'), 0, {groupName: 'Make'}, newItem('note'), newItem('collection'), goOnItem());
    ready = true;
  }
}

const H = {'X-Fusion': '1', 'X-Pytts': '1'};

export interface PageState {
  target: string;
  doc_id: string;
  mode: 'page' | 'edgeless';
  title: string;
  state: string | null;
  /** Notes added from outside the editor (sent along with a file): written in as paragraphs when it opens. */
  added?: string[];
  /** A note whose words are only in its file so far: them, as Markdown, and the file's mark. */
  markdown?: string;
  sha?: string;
  note?: boolean;
  trashed?: boolean;
}

const blobs: BlobSource = {
  name: 'pytts',
  readonly: false,
  async get(key) {
    let r = await fetch(`/api/page-blobs/${encodeURIComponent(key)}`, {credentials: 'same-origin', headers: H});
    return r.ok ? await r.blob() : null;
  },
  async set(key, value) {
    let r = await fetch(`/api/page-blobs/${encodeURIComponent(key)}`, {
      method: 'PUT', credentials: 'same-origin', body: value,
      headers: {...H, 'Content-Type': value.type || 'application/octet-stream'}
    });
    if (!r.ok) {
      throw new Error((await r.json().catch(() => null))?.error || `couldn't keep the attachment (HTTP ${r.status})`);
    }
    return key;
  },
  async delete(key) {
    await fetch(`/api/page-blobs/${encodeURIComponent(key)}`, {method: 'DELETE', credentials: 'same-origin', headers: H});
  },
  async list() {
    let r = await fetch('/api/page-blobs', {credentials: 'same-origin', headers: H});
    return r.ok ? (await r.json()).keys : [];
  }
};

const b64 = {
  from(s: string) {
    let bin = atob(s);
    let out = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) {
      out[i] = bin.charCodeAt(i);
    }
    return out;
  },
  to(bytes: Uint8Array) {
    let s = '';
    for (let i = 0; i < bytes.length; i += 0x8000) {
      s += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
    }
    return btoa(s);
  }
};

/** The page's words, title and links, read from its blocks (for search and "linked from"). */
function readDoc(space: Y.Doc) {
  let blocks = space.getMap('blocks') as Y.Map<Y.Map<unknown>>;
  let words: string[] = [];
  let links = new Set<string>();
  let title = '';
  blocks.forEach(b => {
    let flavour = b.get('sys:flavour');
    // something put in the page is mentioned by it: its name and caption are found by search too
    if (flavour === 'affine:bookmark') {
      let r = refOf(String(b.get('prop:url') || ''));
      if (r) {
        links.add(r);
      }
      words.push(...['prop:title', 'prop:caption'].map(k => b.get(k)).filter((s): s is string => typeof s === 'string' && !!s));
    }
    for (let key of ['prop:title', 'prop:text']) {
      let t = b.get(key);
      if (t instanceof Y.Text) {
        let s = t.toString();
        if (key === 'prop:title' && flavour === 'affine:page') {
          title = s;
        } else if (s) {
          words.push(s);
        }
        for (let op of t.toDelta() as {attributes?: {link?: string}}[]) {
          let r = op.attributes?.link ? refOf(op.attributes.link) : null;
          if (r) {
            links.add(r);
          }
        }
      }
    }
  });
  // what's written on the canvas (shapes, mind maps) is found too, unless the page says it already
  blocks.forEach(b => {
    let drawn = b.get('sys:flavour') === 'affine:surface' ? b.get('prop:elements') : null;
    let all = drawn instanceof Y.Map ? drawn.get('value') : null;
    if (all instanceof Y.Map) {
      let had = new Set(words);
      all.forEach(e => {
        let t = e instanceof Y.Map ? e.get('text') : null;
        let s = t instanceof Y.Text ? t.toString().trim() : '';
        if (s && s !== title && !had.has(s)) {
          had.add(s);
          words.push(s);
        }
      });
    }
  });
  return {title, text: words.join('\n'), links: [...links]};
}

const icon = (name: LineIcon) => html`<span style="display:inline-flex;width:20px;color:var(--affine-icon-color)">${unsafeHTML(lineSvg(name))}</span>`;
/** A result as one line: what it's called, and what it is when the name alone doesn't say. */
const line = (f: Found) => (f.detail && f.kind !== 'file' ? html`${f.name} <span style="opacity:.65">${f.detail}</span>` : f.name);

/** Where the slash menu asked for something to put in the page: what's picked after that @ is put in, not linked to. */
let putting: {inline: AffineInlineEditor; at: number} | null = null;

/** The menus after @ and #: @ finds everything Fusion knows, # files and collections first. Picking one writes a link to
 * it; a file, or a set of files, can be put in the page instead. */
function linkMenus() {
  let never = new Promise<never>(() => {});  // (the answer to a question that's been typed over)
  let getMenus = async (query: string, abort: () => void, host: EditorHost, inline: AffineInlineEditor, signal: AbortSignal) => {
    let text = inline.yTextString;
    let end = inline.getInlineRange()?.index ?? text.length;
    let start = Math.max(0, end - query.length - 1);
    let trigger = text[start] === '#' ? '#' : '@';
    let put = putting?.inline === inline && putting.at === start;
    if (!put) {
      putting = null;
    }
    // abort() closes the menu and takes away what was typed after @ or #; what's picked goes where that was
    let write = (label: string, href?: string) => {
      abort();
      let at = inline.getInlineRange()?.index ?? start;
      inline.insertText({index: at, length: 0}, label, href ? {link: href} : undefined);
      inline.insertText({index: at + label.length, length: 0}, ' ');
      inline.setInlineRange({index: at + label.length + 1, length: 0});
    };
    let address = (f: Found) => window.location.origin + f.href + (f.href.includes('#') ? '' : /^[a-z]\d/.test(f.ref) ? `#ref=${f.ref}` : '');
    let link = (f: Found) => ({key: `${f.kind}:${f.ref}`, name: line(f), icon: icon(f.icon), action: () => write(`${trigger}${f.name}`, address(f))});
    let show = (f: Found) => ({
      key: `put:${f.ref}`, name: line(f), icon: icon(f.icon),
      action: () => {
        abort();
        putting = null;
        let id = inline.rootElement?.closest('[data-block-id]')?.getAttribute('data-block-id');
        let at = id ? host.doc.getBlock(id)?.model : null;
        let next = at && embed(host.doc, at, address(f), f.name);
        if (next) {
          // the writing goes on under it
          void host.updateComplete.then(() => requestAnimationFrame(() => focusTextModel(host.std, next)));
        } else {
          write(`${trigger}${f.name}`, address(f));  // (a table's cell has room for a link only)
        }
      }
    });
    let groups = (files?: Item[]) => {
      let all = inGroups([names, files], 5);
      if (trigger === '#') {
        let first = (g: FoundGroup) => (g.items.some(f => ['file', 'collection'].includes(f.kind)) ? 0 : 1);
        all.sort((a, b) => first(a) - first(b));
      }
      let can = all.flatMap(g => g.items).filter(f => embeds(f.ref) && f.kind !== 'note');
      return put ? [{name: 'Put in the page', items: can.map(show)}]
        : [...all.map(g => ({name: g.name, items: g.items.map(link)})), {name: 'Show it in the page', items: can.filter(f => ['file', 'collection'].includes(f.kind)).slice(0, 4).map(show)}];
    };
    let names: Item[] = [];
    try {
      names = await byName(query, signal);
    } catch {
      if (signal.aborted) {
        return never;
      }
    }
    let now = groups();
    // what has the words inside comes a moment later, under what has the name
    let later = LATER.map(name => ({name, items: new Signal<ReturnType<typeof link>[]>([])}));
    inFiles(query, signal).then(files => {
      let had = new Set(now.flatMap(g => g.items.map(i => i.key)));
      let more = groups(files).map(g => ({name: g.name, items: g.items.filter(i => !had.has(i.key))}));
      later[0].items.value = more.filter(g => !['Show it in the page', 'Put in the page'].includes(g.name)).flatMap(g => g.items).slice(0, 6);
      later[1].items.value = more.filter(g => ['Show it in the page', 'Put in the page'].includes(g.name)).flatMap(g => g.items).slice(0, 4);
    }, () => {});
    return [...now, ...later, ...(query ? [{name: 'Or', items: [{
      key: 'plain', name: `Keep “${trigger}${query}” as it is`, icon: icon('close'), action: () => write(trigger + query)
    }]}] : []), ...(!put && trigger === '@' && query.trim().length > 1 ? [{name: 'New', items: MAKES.map(m => ({
      key: `make:${m.kind}`, name: `${m.name} “${query.trim()}”`, icon: icon(m.icon),
      action: () => m.make(query.trim()).then(f => write(`@${f.name}`, address(f)), failed)
    }))}] : [])];
  };
  return {triggerKeys: ['@', '#'] as [string, ...string[]], convertTriggerKey: false, getMenus};
}
const LATER = ['With those words inside', 'Show it in the page (words inside)'];

/** "/": a file, a person's files, a collection or anything else of Fusion's, put in the page. */
function slashItem(): SlashMenuItem {
  return {
    name: 'From Fusion',
    description: 'Show a recording, a picture, a document or a collection here.',
    icon: icon('library'),
    alias: ['embed', 'file', 'recording', 'video', 'picture', 'document', 'collection', 'resource'],
    showWhen: ({model}) => model.doc.schema.flavourSchemaMap.has('affine:bookmark'),
    action: ({rootComponent, model}) => {
      let widget = rootComponent.std.view.getWidget('affine-linked-doc-widget', rootComponent.model.id) as AffineLinkedDocWidget | null;
      let inline = getInlineEditorByModel(rootComponent.host, model);
      if (!widget || !inline) {
        return;
      }
      let at = inline.getInlineRange()?.index ?? inline.yTextLength;
      putting = {inline, at};
      insertContent(rootComponent.host, model, '@');
      inline.slots.inlineRangeSync.once(() => widget.show());
    }
  };
}

/** "/": AI goes on writing from here. */
function goOnItem(): SlashMenuItem {
  return {
    name: 'Go on writing', description: 'AI writes what comes next. You see it first.', icon: icon('assistant'), alias: ['ai', 'ask', 'continue', 'write'],
    action: ({rootComponent, model}) => {
      let {doc} = model;
      let all: BlockModel[] = [];
      let walk = (b: BlockModel) => {
        all.push(b);
        b.children.forEach(walk);
      };
      doc.getBlockByFlavour('affine:note').forEach(walk);
      let text = all.slice(0, all.indexOf(model) + 1).map(b => b.text?.toString().trim()).filter(Boolean).join('\n').slice(-6000);
      rootComponent.dispatchEvent(new CustomEvent<Asking>(ASK, {bubbles: true, composed: true, detail: {text, start: 'more', over: null, async under(said) {
        let at = doc.getBlock(model.id)?.model;
        let up = at && doc.getParent(at);
        if (!at || !up) {
          return false;
        }
        doc.captureSync();
        await putBlocks(doc, await blocksOf(doc, said), up.id, up.children.indexOf(at) + 1);
        if (at.flavour === 'affine:paragraph' && !at.text?.length && !at.children.length) {
          doc.deleteBlock(at);
        }
        doc.captureSync();
        return true;
      }}}));
    }
  };
}

/** "/": a page inside this one, or a collection, made and shown where the writing is. */
function newItem(what: 'note' | 'collection'): SlashMenuItem {
  let note = what === 'note';
  return {
    name: note ? 'New page inside' : 'New collection',
    description: note ? 'A note under this one, linked from here.' : 'A table, board or gallery of anything, shown here.',
    icon: icon(note ? 'doc' : 'folder'),
    alias: note ? ['page', 'note', 'subpage', 'child'] : ['table', 'database', 'board', 'gallery', 'list'],
    showWhen: ({model}) => model.doc.schema.flavourSchemaMap.has('affine:bookmark'),
    action: ({rootComponent, model}) => {
      rootComponent.dispatchEvent(new CustomEvent<Making>(MAKE, {bubbles: true, composed: true, detail: {what, put: (path, title) => {
        let at = model.doc.getBlock(model.id)?.model;
        return !!at && !!embed(model.doc, at, window.location.origin + path, title);
      }}}));
    }
  };
}
export interface Mounted {
  editor: AffineEditorContainer;
  setMode: (mode: 'page' | 'edgeless') => void;
  /** Takes in the page's state (base64) as it's kept now: a box ticked elsewhere (To-dos, Home). */
  merge: (state: string) => void;
  flush: () => Promise<void>;
  /** Closed, once what was written is kept. */
  destroy: () => Promise<void>;
  /** Whether anything was written here that isn't kept yet. */
  waiting: () => boolean;
  /** The page's words as Markdown (what AI reads), and more of them put at its end or its start. */
  words: () => string;
  write: (markdown: string, where: 'start' | 'end') => Promise<void>;
  /** Its headings, in order. */
  headings: () => Heading[];
  /** Told a moment after anything in the page changes, by whoever; gives back how to stop. */
  heard: (f: () => void) => () => void;
  /** A mind map of the page's headings and lists, drawn on its canvas; false: there's nothing to draw it from. */
  mindMap: () => boolean;
  /** The cursor in its title, to name it and go on; or, for a day's note, after what's written already. */
  begin: (at?: 'end') => void;
  /** This window's name in what it saves: an event with it is its own. */
  by: string;
}

/** Changes that came from the server: not this window's to save. */
const REMOTE = 'remote';

function newDoc(target: string, id: string) {
  let schema = new Schema().register(AffineSchemas);
  let collection = new DocCollection({schema, id: `pytts-${target}`, blobSources: {main: blobs}});
  collection.meta.initialize();
  return {collection, doc: collection.createDoc({id})};
}

/** An empty page with its title; the block its writing goes in. */
function begin(doc: Doc, title: string) {
  let first = '';
  doc.load(() => {
    let root = doc.addBlock('affine:page', {title: new Text(title)});
    doc.addBlock('affine:surface', {}, root);
    first = doc.addBlock('affine:note', {}, root);
  });
  return first;
}

/** What's sent of a page to be kept. */
function sent(doc: Doc, page: PageState, mode: 'page' | 'edgeless', by: string) {
  let read = readDoc(doc.spaceDoc);
  return JSON.stringify({state: b64.to(Y.encodeStateAsUpdate(doc.spaceDoc)), text: read.text, title: read.title, mode,
    links: read.links, doc_id: page.doc_id, by, sha: page.sha});
}
const putPage = (target: string, body: string, keepalive = false) => fetch(`/api/pages/${target}`, {method: 'PUT', credentials: 'same-origin', body, keepalive,
  headers: {...H, 'Content-Type': 'application/json'}});
/** The most a browser still sends for a window that's closing. */
const LAST_WORDS = 60_000;

/** Pages closed while Fusion couldn't be reached, by what they are: sent until they're kept. Nothing written is dropped
 * because Fusion was starting again. */
const owed = new Map<string, string>();
let asking: ReturnType<typeof setTimeout> | undefined;
function owe(target: string, body: string) {
  owed.set(target, body);
  asking ??= setTimeout(async () => {
    asking = undefined;
    for (let [t, b] of [...owed]) {
      // (an answer, even a no, is the end of it: it's only silence that's asked again)
      if (await putPage(t, b).then(r => r.status < 500, () => false) && owed.get(t) === b) {
        owed.delete(t);
      }
    }
    for (let [t, b] of [...owed].slice(0, 1)) {
      owe(t, b);
    }
  }, 2000);
}
window.addEventListener('beforeunload', e => {
  if (owed.size) {
    e.preventDefault();
  }
});

/** A new note filled with blocks taken from another page, and kept. */
export async function fill(target: string, title: string, blocks: BlockSnapshot[]) {
  let r = await fetch(`/api/pages/${target}`, {credentials: 'same-origin', headers: H});
  let page: PageState = await r.json();
  if (!r.ok) {
    throw new Error((page as unknown as {error?: string}).error || `HTTP ${r.status}`);
  }
  let {collection, doc} = newDoc(target, page.doc_id);
  let into = begin(doc, title);
  await putBlocks(doc, blocks, into);
  let put = await putPage(target, sent(doc, page, 'page', ''));
  collection.dispose?.();
  if (!put.ok) {
    throw new Error((await put.json().catch(() => null))?.error || `HTTP ${put.status}`);
  }
}

interface Twig {text: string; children: Twig[]}
/** The page's headings, with the lists under them, as a tree. */
function outline(doc: Doc, title: string): Twig {
  let root: Twig = {text: title || 'This note', children: []};
  let up: {deep: number; twig: Twig}[] = [{deep: 0, twig: root}];
  let n = 0;
  let add = (to: Twig, text: string) => {
    let t = {text: text.replace(/\s+/g, ' ').slice(0, 80), children: []};
    if (text.trim() && n++ < 200) {
      to.children.push(t);
    }
    return t;
  };
  let list = (b: BlockModel, to: Twig) => {
    if (b.flavour === 'affine:list') {
      let t = add(to, b.text?.toString() || '');
      b.children.forEach(c => list(c, t));
    }
  };
  for (let note of doc.getBlockByFlavour('affine:note')) {
    for (let b of note.children) {
      let h = levelOf(b);
      if (h && b.text?.length) {
        while (up.at(-1)!.deep >= h) {
          up.pop();
        }
        up.push({deep: h, twig: add(up.at(-1)!.twig, b.text.toString())});
      } else {
        list(b, up.at(-1)!.twig);
      }
    }
  }
  return root;
}
/** 1 to 6 for a heading. */
const levelOf = (b: BlockModel) => (b.flavour === 'affine:paragraph' ? Number(/^h([1-6])$/.exec((b as BlockModel & {type?: string}).type || '')?.[1] || 0) : 0);

/** Mount a page in `host`. `onSaved` hears each save (or its failure). */
export async function mount(host: HTMLElement, page: PageState, defaultTitle: string,
  onSaved: (ok: boolean, error?: string) => void, onOpen: (path: string, aside: boolean) => void, onReopen: () => void, live: () => boolean): Promise<Mounted | null> {
  register();
  let {collection, doc} = newDoc(page.target, page.doc_id);
  if (page.state) {
    Y.applyUpdate(doc.spaceDoc, b64.from(page.state), REMOTE);
    doc.load();
  } else {
    let first = begin(doc, defaultTitle);
    if (!page.markdown?.trim()) {
      doc.addBlock('affine:paragraph', {}, first);
    } else {
      await fromMarkdown(doc, page.markdown, first);
      if (!live()) {
        collection.dispose?.();
        return null;
      }
    }
    doc.resetHistory();
  }
  let config = ConfigExtension('affine:page', {linkedWidget: linkMenus(), toolbarMoreMenu: canvasMenu});
  let editor = new AffineEditorContainer();
  editor.pageSpecs = [...PageEditorBlockSpecs, config, embedView];
  editor.edgelessSpecs = [...EdgelessEditorBlockSpecs, config, embedView];
  editor.doc = doc;
  editor.mode = page.mode === 'edgeless' ? 'edgeless' : 'page';
  host.appendChild(editor);

  // links inside the page open here (not a new tab) when they're this site's
  let onClick = (e: MouseEvent) => {
    let a = (e.target as HTMLElement)?.closest?.('a');
    let href = a?.getAttribute('href');
    if (!a || !href || e.metaKey || e.ctrlKey || e.shiftKey || e.button !== 0) {
      return;
    }
    let path = pathOf(href);
    if (path && !path.startsWith('/api/')) {
      e.preventDefault();
      e.stopPropagation();
      onOpen(path, e.altKey);
    }
  };
  host.addEventListener('click', onClick, true);

  // an address of Fusion's pasted on an empty line (Copy link on a PDF's highlight, say) shows the thing there
  let onPaste = (e: ClipboardEvent) => {
    let said = e.clipboardData?.getData('text/plain').trim() || '';
    let from = e.composedPath()[0];
    let id = (from instanceof Element ? from : (from as Node | null)?.parentElement)?.closest?.('[data-block-id]')?.getAttribute('data-block-id')
      || window.getSelection()?.anchorNode?.parentElement?.closest('[data-block-id]')?.getAttribute('data-block-id');
    let at = id ? doc.getBlock(id)?.model : null;
    if (!/^https?:\/\/\S+$/.test(said) || !embeds(refOf(said)) || at?.flavour !== 'affine:paragraph' || at.text?.length) {
      return;
    }
    let next = embed(doc, at, said, '');
    if (next) {
      e.preventDefault();
      e.stopPropagation();
      let h = editor.host;
      void h?.updateComplete.then(() => requestAnimationFrame(() => focusTextModel(h.std, next)));
    }
  };
  host.addEventListener('paste', onPaste, true);
  let onKey = (e: KeyboardEvent) => {
    if (isOwnPageKey(e) && editor.host) {
      e.preventDefault();
      e.stopPropagation();
      ownPage(editor.host);
    }
  };
  host.addEventListener('keydown', onKey, true);

  let mode = editor.mode as 'page' | 'edgeless';
  let timer: ReturnType<typeof setTimeout> | null = null;
  let saving: Promise<void> = Promise.resolve();
  let dirty = false;
  let gone = false;
  let fails = 0;
  let by = crypto.getRandomValues(new Uint32Array(2)).join('-');
  let save = async () => {
    timer = null;
    if (!dirty || gone) {
      return;
    }
    dirty = false;
    let body = sent(doc, page, mode, by);
    try {
      let r = await putPage(page.target, body);
      let said = await r.json().catch(() => null);
      if (r.status === 409 && said?.reopen) {
        gone = true;
        onReopen();
        return;
      }
      if (!r.ok) {
        throw new Error(said?.error || `HTTP ${r.status}`);
      }
      if (said?.state) {
        Y.applyUpdate(doc.spaceDoc, b64.from(said.state), REMOTE);  // (written elsewhere meanwhile)
      }
      fails = 0;
      onSaved(true);
    } catch (err: any) {
      dirty = true;
      // (a fetch that gets no answer at all throws a TypeError, whose words are the browser's own)
      onSaved(false, err instanceof TypeError ? 'Fusion isn’t answering. What you typed is kept here, and saved when it’s back' : err.message || String(err));
      if (!closed) {
        arm(Math.min(30_000, 1500 * 2 ** fails++));  // (nobody has to write another word for it to be tried again)
      }
    }
  };
  let closed = false;
  let arm = (ms: number) => {
    if (timer) {
      clearTimeout(timer);
    }
    timer = setTimeout(() => {
      saving = saving.then(save);
    }, ms);
  };
  /** Kept now, when there's anything to keep. */
  let now = () => {
    if (timer) {
      clearTimeout(timer);
      timer = null;
    }
    if (dirty) {
      saving = saving.then(save);
    }
    return saving;
  };
  // the window is left or closed in the second before a save: what was written last goes with it
  let onHide = () => {
    if (document.visibilityState === 'hidden') {
      void now();
    }
  };
  let onLeave = () => {
    if (dirty && !gone) {
      let body = sent(doc, page, mode, by);
      void putPage(page.target, body, body.length < LAST_WORDS).catch(() => {});
    }
  };
  let onAsk = (e: BeforeUnloadEvent) => {
    if (dirty && !gone && (fails || sent(doc, page, mode, by).length >= LAST_WORDS)) {
      void now();
      e.preventDefault();
    }
  };
  document.addEventListener('visibilitychange', onHide);
  window.addEventListener('pagehide', onLeave);
  window.addEventListener('beforeunload', onAsk);
  let later = (_?: Uint8Array, origin?: unknown) => {
    if (origin === REMOTE) {
      return;
    }
    dirty = true;
    arm(800);
  };
  doc.spaceDoc.on('update', later);
  let [into] = page.added?.length ? doc.getBlockByFlavour('affine:note') : [];
  if (into) {
    for (let line of page.added!.flatMap(a => a.split('\n')).filter(l => l.trim())) {
      doc.addBlock('affine:paragraph', {text: new Text(line)}, into.id);
    }
  }
  return {
    editor,
    by,
    waiting: () => dirty,
    words: () => markdownOf(doc),
    async write(markdown, where) {
      let [note] = doc.getBlockByFlavour('affine:note');
      if (note) {
        await fromMarkdown(doc, markdown, note.id, where === 'start' ? 0 : undefined);
      }
    },
    headings: () => doc.getBlockByFlavour('affine:note').flatMap(n => n.children)
      .map(b => ({id: b.id, level: levelOf(b), text: b.text?.toString().trim() || ''})).filter(h => h.level && h.text),
    heard(f) {
      let t: ReturnType<typeof setTimeout> | undefined;
      let on = () => {
        clearTimeout(t);
        t = setTimeout(f, 250);
      };
      doc.spaceDoc.on('update', on);
      return () => {
        clearTimeout(t);
        doc.spaceDoc.off('update', on);
      };
    },
    mindMap() {
      let [surface] = doc.getBlockByFlavour('affine:surface') as (BlockModel & {addElement: (e: object) => string; getElementsByType: (t: string) => {xywh: string}[]})[];
      let tree = outline(doc, readDoc(doc.spaceDoc).title);
      if (!surface || !tree.children.length) {
        return false;
      }
      // beside the page on the canvas, under any other map there
      let [note] = doc.getBlockByFlavour('affine:note') as (BlockModel & {xywh: string})[];
      let box = (s: string): number[] => JSON.parse(s);
      let [x, y, w] = box(note?.xywh || '[0,0,800,100]');
      let under = Math.max(y, ...surface.getElementsByType('mindmap').map(m => box(m.xywh)).map(b => b[1] + b[3] + 120));
      doc.captureSync();
      surface.addElement({type: 'mindmap', children: {...tree, xywh: `[${x + w + 160},${under},145,50]`}, layoutType: 0, style: 4});
      doc.captureSync();
      return true;
    },
    merge(state) {
      Y.applyUpdate(doc.spaceDoc, b64.from(state), REMOTE);
    },
    setMode(m) {
      mode = m;
      editor.mode = m;
      dirty = true;
      later();
    },
    async flush() {
      await now();
    },
    begin(at) {
      type Rich = HTMLElement & {inlineEditor?: {focusEnd: () => void} | null};
      let last = at && [...editor.querySelectorAll<Rich>('affine-paragraph rich-text, affine-list rich-text')].pop();
      (last || editor.querySelector<Rich>('doc-title rich-text'))?.inlineEditor?.focusEnd();
    },
    destroy() {
      doc.spaceDoc.off('update', later);
      host.removeEventListener('click', onClick, true);
      host.removeEventListener('paste', onPaste, true);
      host.removeEventListener('keydown', onKey, true);
      document.removeEventListener('visibilitychange', onHide);
      window.removeEventListener('pagehide', onLeave);
      window.removeEventListener('beforeunload', onAsk);
      closed = true;
      now();
      editor.remove();
      return saving.then(() => {
        if (dirty && !gone) {
          owe(page.target, sent(doc, page, mode, by));
        }
      }).finally(() => collection.dispose?.());
    }
  };
}
