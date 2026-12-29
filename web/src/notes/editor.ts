// A BlockSuite page (the editor AFFiNE is made of) for one of Fusion's things, kept through the API: its Yjs state,
// words, title, view and links are sent a moment after each change; attachments go by key to /api/page-blobs. @ and #
// open a menu of people, names in the graph, recordings and collections; picking one writes a link to it (its page
// on this site, with the thing's id after #ref=, so the page knows what it links to).
import {ConfigExtension} from '@blocksuite/block-std';
import {AffineSchemas, EdgelessEditorBlockSpecs, PageEditorBlockSpecs} from '@blocksuite/blocks';
import {effects as blocksEffects} from '@blocksuite/blocks/effects';
import {AffineEditorContainer} from '@blocksuite/presets';
import {effects as presetsEffects} from '@blocksuite/presets/effects';
import {DocCollection, Schema, Text} from '@blocksuite/store';
import type {BlobSource} from '@blocksuite/sync';
import {html} from 'lit';
import * as Y from 'yjs';
import '@toeverything/theme/style.css';

let ready = false;
function register() {
  if (!ready) {
    blocksEffects();
    presetsEffects();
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
}

export interface Ref {ref: string; kind: string; name: string; type?: string; href: string | null}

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

/** The thing a link points at, from its href: #ref=v5, or the page it opens (/file/12, /collections/3, /graph/node/e7). */
export function refOf(href: string): string | null {
  try {
    let u = new URL(href, window.location.origin);
    if (u.origin !== window.location.origin) {
      return null;
    }
    let m = /ref=([mcve][1-9][0-9]*)/.exec(u.hash);
    if (m) {
      return m[1];
    }
    let p = u.pathname;
    return (m = /^\/file\/(\d+)/.exec(p)) ? `m${m[1]}` : (m = /^\/collections\/(\d+)/.exec(p)) ? `c${m[1]}`
      : (m = /^\/graph\/node\/([ve]\d+)/.exec(p)) ? m[1] : null;
  } catch {
    return null;
  }
}

/** The page's words, title and links, read from its blocks (for search and "linked from"). */
function readDoc(space: Y.Doc) {
  let blocks = space.getMap('blocks') as Y.Map<Y.Map<unknown>>;
  let words: string[] = [];
  let links = new Set<string>();
  let title = '';
  blocks.forEach(b => {
    let flavour = b.get('sys:flavour');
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

const KIND_GROUP: Record<string, string> = {person: 'People', entity: 'In the graph', recording: 'Recordings', collection: 'Collections'};
const ICON: Record<string, string> = {person: '◯', entity: '◇', recording: '▭', collection: '▤'};

async function findRefs(q: string, trigger: string): Promise<Ref[]> {
  let kinds = trigger === '#' ? 'recording,collection,entity' : 'person,entity,recording,collection';
  let r = await fetch(`/api/refs?q=${encodeURIComponent(q)}&kinds=${kinds}&limit=6`, {credentials: 'same-origin', headers: H});
  return r.ok ? (await r.json()).refs : [];
}

function linkMenus(onPick?: (ref: Ref) => void) {
  return {
    triggerKeys: ['@', '#'] as [string, ...string[]],
    convertTriggerKey: false,
    // the menu after @ (people first) or # (recordings and collections first): picking one writes a link to it
    getMenus: async (query: string, abort: () => void, _host: unknown, inline: any) => {
      let range = inline.getInlineRange();
      let text: string = inline.yTextString;
      let end: number = range ? range.index : text.length;
      let start = Math.max(0, end - query.length - 1);
      let trigger = text[start] === '#' ? '#' : '@';
      let refs = await findRefs(query, trigger);
      let groups = new Map<string, Ref[]>();
      for (let r of refs) {
        groups.set(r.kind, [...(groups.get(r.kind) || []), r]);
      }
      let order = trigger === '#' ? ['recording', 'collection', 'entity', 'person'] : ['person', 'entity', 'recording', 'collection'];
      return order.filter(k => groups.has(k)).map(k => ({
        name: KIND_GROUP[k],
        items: groups.get(k)!.map(r => ({
          key: r.ref,
          name: r.name,
          icon: html`<span style="font-size:14px;line-height:1">${ICON[r.kind] || '•'}</span>`,
          suffix: r.type || '',
          action: () => {
            // abort() closes the menu and takes away what was typed after @ or #; the link goes where that was
            abort();
            let at = inline.getInlineRange()?.index ?? start;
            let label = `${trigger}${r.name}`;
            let href = `${window.location.origin}${r.href || ''}${(r.href || '').includes('#') ? '' : `#ref=${r.ref}`}`;
            inline.insertText({index: at, length: 0}, label, {link: href});
            inline.insertText({index: at + label.length, length: 0}, ' ');
            inline.setInlineRange({index: at + label.length + 1, length: 0});
            onPick?.(r);
          }
        }))
      }));
    }
  };
}

export interface Mounted {
  editor: AffineEditorContainer;
  setMode: (mode: 'page' | 'edgeless') => void;
  /** Takes in the page's state (base64) as it's kept now: a box ticked elsewhere (To-dos, Home). */
  merge: (state: string) => void;
  flush: () => Promise<void>;
  destroy: () => void;
}

/** Mount a page in `host`. `onSaved` hears each save (or its failure). */
export function mount(host: HTMLElement, page: PageState, defaultTitle: string,
  onSaved: (ok: boolean, error?: string) => void, onOpen: (path: string) => void): Mounted {
  register();
  let schema = new Schema().register(AffineSchemas);
  let collection = new DocCollection({schema, id: `pytts-${page.target}`, blobSources: {main: blobs}});
  collection.meta.initialize();
  let doc = collection.createDoc({id: page.doc_id});
  if (page.state) {
    Y.applyUpdate(doc.spaceDoc, b64.from(page.state));
    doc.load();
  } else {
    doc.load(() => {
      let root = doc.addBlock('affine:page', {title: new Text(defaultTitle)});
      doc.addBlock('affine:surface', {}, root);
      let note = doc.addBlock('affine:note', {}, root);
      doc.addBlock('affine:paragraph', {}, note);
    });
  }
  let config = ConfigExtension('affine:page', {linkedWidget: linkMenus()});
  let editor = new AffineEditorContainer();
  editor.pageSpecs = [...PageEditorBlockSpecs, config];
  editor.edgelessSpecs = [...EdgelessEditorBlockSpecs, config];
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
    let u = new URL(href, window.location.origin);
    if (u.origin === window.location.origin) {
      e.preventDefault();
      e.stopPropagation();
      onOpen(u.pathname + u.search);
    }
  };
  host.addEventListener('click', onClick, true);

  let mode = editor.mode as 'page' | 'edgeless';
  let timer: ReturnType<typeof setTimeout> | null = null;
  let saving: Promise<void> = Promise.resolve();
  let dirty = false;
  let save = async () => {
    timer = null;
    if (!dirty) {
      return;
    }
    dirty = false;
    let read = readDoc(doc.spaceDoc);
    let body = JSON.stringify({state: b64.to(Y.encodeStateAsUpdate(doc.spaceDoc)), text: read.text, title: read.title, mode,
      links: read.links});
    try {
      let r = await fetch(`/api/pages/${page.target}`, {method: 'PUT', credentials: 'same-origin', body,
        headers: {...H, 'Content-Type': 'application/json'}});
      if (!r.ok) {
        throw new Error((await r.json().catch(() => null))?.error || `HTTP ${r.status}`);
      }
      onSaved(true);
    } catch (err: any) {
      dirty = true;
      onSaved(false, err.message || String(err));
    }
  };
  let later = () => {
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
    merge(state) {
      Y.applyUpdate(doc.spaceDoc, b64.from(state));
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
      if (timer) {
        clearTimeout(timer);
        void save();
      }
      editor.remove();
      collection.dispose?.();
    }
  };
}
