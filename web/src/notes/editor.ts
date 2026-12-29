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
import {DocCollection, Schema, Text} from '@blocksuite/store';
import type {BlobSource} from '@blocksuite/sync';
import {Signal} from '@preact/signals-core';
import {html} from 'lit';
import {unsafeHTML} from 'lit/directives/unsafe-html.js';
import * as Y from 'yjs';
import '@toeverything/theme/style.css';
import {byName, Found, FoundGroup, inFiles, inGroups} from '../mention/find';
import {embeds, pathOf, refOf} from '../mention/refs';
import {lineSvg, type LineIcon} from '../shell/icons';
import {fromMarkdown, markdownOf} from './fromMarkdown';
import type {Item} from '../spotlight/model';
import {embed, embedView, registerEmbeds} from './embedBlock';
import {fetchPicture} from './pictures';

type SlashMenuItem = (typeof AffineSlashMenuWidget.DEFAULT_CONFIG)['items'][number];

let ready = false;
function register() {
  if (!ready) {
    blocksEffects();
    presetsEffects();
    registerEmbeds();
    // BlockSuite sends the address of every pasted picture, and of a video's link made a card, to a server of AFFiNE's:
    // here Fusion fetches the picture itself, and the card says what the video's own site says
    FetchUtils.fetchImage = fetchPicture;
    for (let s of [EmbedGithubBlockService, EmbedLoomBlockService, EmbedYoutubeBlockService]) {
      (s as unknown as {linkPreviewer: {query: () => Promise<object>}}).linkPreviewer.query = async () => ({});
    }
    let {items} = AffineSlashMenuWidget.DEFAULT_CONFIG;
    items.splice(items.findIndex(i => 'groupName' in i && i.groupName === 'Content & Media') + 1, 0, slashItem());
    items.splice(items.findIndex(i => 'groupName' in i && i.groupName === 'Basic'), 0, {groupName: 'Make'}, newItem('note'), newItem('collection'));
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
    }]}] : [])];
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
/** Asked by "/": make one of these, and `put` it in the page (false: it can't go there). */
export const MAKE = 'fusion-make';
export interface Making {what: 'note' | 'collection'; put: (path: string, title: string) => boolean}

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
  /** This window's name in what it saves: an event with it is its own. */
  by: string;
}

/** Changes that came from the server: not this window's to save. */
const REMOTE = 'remote';

/** Mount a page in `host`. `onSaved` hears each save (or its failure). */
export async function mount(host: HTMLElement, page: PageState, defaultTitle: string,
  onSaved: (ok: boolean, error?: string) => void, onOpen: (path: string) => void, onReopen: () => void, live: () => boolean): Promise<Mounted | null> {
  register();
  let schema = new Schema().register(AffineSchemas);
  let collection = new DocCollection({schema, id: `pytts-${page.target}`, blobSources: {main: blobs}});
  collection.meta.initialize();
  let doc = collection.createDoc({id: page.doc_id});
  if (page.state) {
    Y.applyUpdate(doc.spaceDoc, b64.from(page.state), REMOTE);
    doc.load();
  } else {
    let first = '';
    doc.load(() => {
      let root = doc.addBlock('affine:page', {title: new Text(defaultTitle)});
      doc.addBlock('affine:surface', {}, root);
      let note = doc.addBlock('affine:note', {}, root);
      first = note;
      if (!page.markdown?.trim()) {
        doc.addBlock('affine:paragraph', {}, note);
      }
    });
    if (page.markdown?.trim()) {
      await fromMarkdown(doc, page.markdown, first);
      if (!live()) {
        collection.dispose?.();
        return null;
      }
    }
    doc.resetHistory();
  }
  let config = ConfigExtension('affine:page', {linkedWidget: linkMenus()});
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
      onOpen(path);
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

  let mode = editor.mode as 'page' | 'edgeless';
  let timer: ReturnType<typeof setTimeout> | null = null;
  let saving: Promise<void> = Promise.resolve();
  let dirty = false;
  let gone = false;
  let by = crypto.getRandomValues(new Uint32Array(2)).join('-');
  let save = async () => {
    timer = null;
    if (!dirty || gone) {
      return;
    }
    dirty = false;
    let read = readDoc(doc.spaceDoc);
    let body = JSON.stringify({state: b64.to(Y.encodeStateAsUpdate(doc.spaceDoc)), text: read.text, title: read.title, mode,
      links: read.links, doc_id: page.doc_id, by, sha: page.sha});
    try {
      let r = await fetch(`/api/pages/${page.target}`, {method: 'PUT', credentials: 'same-origin', body,
        headers: {...H, 'Content-Type': 'application/json'}});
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
      onSaved(true);
    } catch (err: any) {
      dirty = true;
      onSaved(false, err.message || String(err));
    }
  };
  let later = (_?: Uint8Array, origin?: unknown) => {
    if (origin === REMOTE) {
      return;
    }
    dirty = true;
    if (timer) {
      clearTimeout(timer);
    }
    timer = setTimeout(() => {
      saving = saving.then(save);
    }, 800);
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
      if (timer) {
        clearTimeout(timer);
        timer = null;
        saving = saving.then(save);
      }
      await saving;
    },
    destroy() {
      doc.spaceDoc.off('update', later);
      host.removeEventListener('click', onClick, true);
      host.removeEventListener('paste', onPaste, true);
      if (timer) {
        clearTimeout(timer);
        timer = null;
        saving = saving.then(save);
      }
      editor.remove();
      return saving.finally(() => collection.dispose?.());
    }
  };
}
