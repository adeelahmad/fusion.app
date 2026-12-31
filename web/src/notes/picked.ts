// What's done with the words or blocks picked in a page: AI asked about them, or moved to a page of their own. The
// editor's own button for the second (Create Linked Doc) makes a page only it can see, which nothing here keeps, so the
// words would be lost: every way to it is ours instead.
import type {EditorHost} from '@blocksuite/block-std';
import {AffineFormatBarWidget, AffineSlashMenuWidget, MarkdownAdapter} from '@blocksuite/blocks';
import {type BlockModel, type Doc, Job, Slice} from '@blocksuite/store';
import {html} from 'lit';
import {unsafeHTML} from 'lit/directives/unsafe-html.js';
import {lineSvg, type LineIcon} from '../shell/icons';
import {ASK, type Asking, MAKE, type Making} from './asks';
import {blocksOf, piecesOf, putBlocks} from './fromMarkdown';

const drawn = (name: LineIcon) => html`<span style="display:inline-flex;width:20px">${unsafeHTML(lineSvg(name))}</span>`;
const WORDS = ['affine:paragraph', 'affine:list', 'affine:code'];
/** Nothing in it but words: AI's answer can take its place. */
const allWords = (b: BlockModel): boolean => WORDS.includes(b.flavour) && b.children.every(allWords);

interface Picked {
  blocks: BlockModel[];
  /** Part of one block's words. */
  part: {at: number; long: number} | null;
}

/** What's picked: some words of a block, or whole blocks (a few lines picked are those lines, whole). */
export function picked(host: EditorHost): Picked | null {
  let t = host.selection.find('text');
  let one = t && !t.to ? host.doc.getBlock(t.from.blockId)?.model : null;
  if (t && one?.text && t.from.length && t.from.length < one.text.length) {
    return {blocks: [one], part: {at: t.from.index, long: t.from.length}};
  }
  let [, ctx] = host.std.command.chain().getSelectedModels({types: ['block', 'text'], mode: 'highest'}).run() as [boolean, {selectedModels?: BlockModel[]}];
  let blocks = (ctx.selectedModels || []).filter(b => b.flavour !== 'affine:note');
  return blocks.length ? {blocks, part: null} : null;
}

const snapshotOf = (doc: Doc, blocks: BlockModel[]) => {
  let job = new Job({collection: doc.collection});
  return {job, slice: job.sliceToSnapshot(Slice.fromModels(doc, blocks))};
};

/** Blocks as Markdown, with their headings, boxes and links. */
export async function markdownFrom(doc: Doc, blocks: BlockModel[]) {
  let {job, slice} = snapshotOf(doc, blocks);
  if (!slice) {
    return '';
  }
  let {file} = await new MarkdownAdapter(job).fromSliceSnapshot({snapshot: slice, assets: job.assetsManager});
  return file.trim();
}

/** AI asked about what's picked. What it says goes over it, or under it. */
export async function askAbout(host: EditorHost) {
  let p = picked(host);
  if (!p) {
    return;
  }
  let {doc} = host;
  let {blocks, part} = p;
  let one = blocks[0];
  let was = part ? one.text!.toString().slice(part.at, part.at + part.long) : '';
  let text = part ? was : await markdownFrom(doc, blocks);
  let up = doc.getParent(one);
  let detail: Asking = {
    text,
    over: blocks.every(allWords) && blocks.every(b => doc.getParent(b) === up) ? async said => {
      // (it may have been written in from elsewhere while the answer came)
      if (blocks.some(b => !doc.getBlock(b.id)) || (part && one.text!.toString().slice(part.at, part.at + part.long) !== was)) {
        return false;
      }
      let made = await blocksOf(doc, said);
      if (part) {
        let pieces = made.length === 1 && made[0].flavour === 'affine:paragraph' ? piecesOf(made[0]) : [{insert: said.trim()}];
        // (words from the middle of a sentence came back with a capital: the sentence goes on)
        let before = one.text!.toString().slice(0, part.at).trimEnd();
        let [first] = pieces;
        if (first && before && !/[.!?:…]["”’)]?$/.test(before) && first.insert[0] !== was[0] && first.insert[0]?.toLowerCase() === was[0]) {
          first.insert = was[0] + first.insert.slice(1);
        }
        doc.captureSync();
        doc.transact(() => {
          one.text!.delete(part.at, part.long);
          let at = part.at;
          for (let x of pieces) {
            one.text!.insert(x.insert, at, x.attributes);
            at += x.insert.length;
          }
        });
        return true;
      }
      doc.captureSync();
      let parent = doc.getParent(one)!;
      await putBlocks(doc, made, parent.id, parent.children.indexOf(one));
      blocks.forEach(b => doc.deleteBlock(b));
      doc.captureSync();
      return true;
    } : null,
    async under(said) {
      let last = doc.getBlock(blocks.at(-1)!.id)?.model;
      let parent = last && doc.getParent(last);
      if (!last || !parent) {
        return false;
      }
      doc.captureSync();
      await putBlocks(doc, await blocksOf(doc, said), parent.id, parent.children.indexOf(last) + 1);
      doc.captureSync();
      return true;
    }
  };
  // (its bar would stay over the dialog)
  host.selection.clear();
  host.dispatchEvent(new CustomEvent<Asking>(ASK, {bubbles: true, composed: true, detail}));
}

/** The blocks picked become a page of their own under this one, with a link where they were. They're taken out only
 * once the new page is kept. */
export function ownPage(host: EditorHost) {
  let p = picked(host);
  if (!p) {
    return;
  }
  let {doc} = host;
  let {blocks} = p;
  let {slice} = snapshotOf(doc, blocks);
  let up = doc.getParent(blocks[0]);
  if (!slice?.content.length || !up || up.flavour !== 'affine:note' || blocks.some(b => doc.getParent(b) !== up)) {
    return;
  }
  let head = blocks[0];
  let titled = head.flavour === 'affine:paragraph' && /^h\d$/.test((head as BlockModel & {type?: string}).type || '');
  let said = blocks.map(b => b.text?.toString().trim() || '').find(t => t)?.replace(/\s+/g, ' ') || '';
  let short = said.length > 60 ? `${said.slice(0, 60).replace(/\s+\S*$/, '')}…` : said;
  let {content} = slice;
  host.dispatchEvent(new CustomEvent<Making>(MAKE, {bubbles: true, composed: true, detail: {
    what: 'own', title: titled ? said.slice(0, 200) : short,
    blocks: titled && !head.children.length && content.length > 1 ? content.slice(1) : content,
    put(path, title) {
      let parent = blocks.every(b => doc.getBlock(b.id)) ? doc.getParent(blocks[0]) : null;
      if (!parent) {
        return false;
      }
      doc.captureSync();
      doc.transact(() => {
        doc.addBlock('affine:bookmark', {url: window.location.origin + path, title}, parent!, parent!.children.indexOf(blocks[0]));
        blocks.forEach(b => doc.deleteBlock(b));
        if (!parent!.children.at(-1)?.text) {
          doc.addBlock('affine:paragraph', {}, parent!);
        }
      });
      doc.captureSync();
      return true;
    }
  }}));
}

interface Bar extends HTMLElement {
  host: EditorHost;
  configItems: {type: string; id?: string; [k: string]: unknown}[];
  connectedCallback(): void;
}

/** Before the editor's elements are defined (a browser reads this method once, then): its bar over picked words. */
export function ownBar() {
  let bar = AffineFormatBarWidget.prototype as unknown as Bar;
  let was = bar.connectedCallback;
  bar.connectedCallback = function (this: Bar) {
    was.call(this);
    if (!this.configItems.length || this.configItems.some(i => i.id === 'fusion-ask')) {
      return;
    }
    let items = this.configItems.filter(i => i.id !== 'convert-to-linked-doc');
    let any = () => true;
    let never = () => false;
    this.configItems = [
      {type: 'inline-action', id: 'fusion-ask', name: 'Ask AI to change it, shorten it or translate it', icon: html`<span class="fu-askai" style="display:inline-flex;align-items:center;gap:4px;padding:0 4px;font-size:14px;line-height:20px;white-space:nowrap">${drawn('assistant')}Ask AI</span>`,
        isActive: never, showWhen: any, action: (_: unknown, b: Bar) => void askAbout(b.host)},
      {type: 'divider'}, ...items, {type: 'divider'},
      {type: 'inline-action', id: 'fusion-own-page', name: 'Move to a page of its own', icon: drawn('doc'), isActive: never,
        showWhen: (_: unknown, b: Bar) => {
          let p = picked(b.host);
          return !!p && !p.part && p.blocks.every(x => b.host.doc.getParent(x)?.flavour === 'affine:note');
        }, action: (_: unknown, b: Bar) => ownPage(b.host)}
    ];
  };
}

/** Once they're there: the other ways to a page of its own that would lose what's picked. */
export function ownMenus() {
  // (a row of a table in a page: its name would become a link to a page that isn't kept)
  let row = customElements.get('database-datasource-note-renderer')?.prototype as {renderNote?: () => unknown} | undefined;
  if (row) {
    row.renderNote = () => undefined;
  }
  let {items} = AffineSlashMenuWidget.DEFAULT_CONFIG;
  for (let i = items.length - 1; i >= 0; i--) {
    let x = items[i] as {name?: string; groupName?: string};
    if (['New Doc', 'Linked Doc'].includes(x.name || '') || x.groupName === 'Page') {
      items.splice(i, 1);
    }
  }
}

/** The canvas's own menus say the same two things. */
export const canvasMenu = {
  configure: <T extends {items: {type: string}[]}>(groups: T[]): T[] =>
    groups.map(g => ({...g, items: g.items.filter(i => !['turn-into-linked-doc', 'create-linked-doc'].includes(i.type))}))
};

/** ⌘⇧L is the editor's key for the same. */
export const isOwnPageKey = (e: KeyboardEvent) => (e.metaKey || e.ctrlKey) && e.shiftKey && !e.altKey && e.key.toLowerCase() === 'l';
