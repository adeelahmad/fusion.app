// A thing of Fusion's shown inside a page of notes. It's kept as BlockSuite's own bookmark block, whose address is the
// thing's page, so the page's format is unchanged: an older Fusion, or another BlockSuite editor, shows a link card. Here
// the block gives React a box to draw the thing in (Embed.tsx): it says so with a `fusion-embed` event, heard by
// NotesPage. A bookmark of any other site stays a card, and nothing is asked about it: BlockSuite's own would send the
// address to AFFiNE's server for a picture and a title.
import {BlockViewIdentifier, type ExtensionType} from '@blocksuite/block-std';
import type {BookmarkBlockComponent} from '@blocksuite/blocks';
import type {BlockModel, Doc} from '@blocksuite/store';
import {html} from 'lit';
import {literal} from 'lit/static-html.js';
import {embeds, refOf} from '../mention/refs';

export interface EmbedBox {
  /** Where it's drawn. */
  box: HTMLElement;
  id: string;
  ref: string;
  url: string;
  /** What it was called when it was put in: said when it's gone. */
  title: string;
  /** Changes the link the page keeps (how the thing is shown is said in it). */
  set?: (url: string) => void;
  /** On the canvas it has the size it's given. */
  fixed: boolean;
}
/** Told as the block comes, changes and goes. */
export const EMBED = 'fusion-embed';
export type EmbedEvent = CustomEvent<{box: EmbedBox; gone: (f: () => void) => void}>;

const CONTROL = 'a, button, input, textarea, select, video, audio, iframe, summary, canvas, [role=slider], [role=button], [tabindex="0"]';

type Bookmark = new () => BookmarkBlockComponent;

/** The bookmark's own element, drawing Fusion's things itself. */
function drawn(Base: Bookmark, fixed: boolean): CustomElementConstructor {
  return class extends Base {
    private box: HTMLElement | null = null;
    private left: (() => void)[] = [];

    constructor() {
      super();
      this.refreshData = () => this.name();
    }

    /** A link to somewhere else says its site and address until it's given a title: nothing is fetched for it. */
    private name() {
      let {url, title} = this.model;
      if (title || !url || refOf(url) || this.doc.readonly) {
        return;
      }
      try {
        let u = new URL(/^[a-z]+:/i.test(url) ? url : `https://${url}`);
        this.doc.updateBlock(this.model, {title: u.hostname.replace(/^www\./, '') + (u.pathname === '/' ? '' : u.pathname)});
      } catch { /* not an address: the card says what was written */ }
    }

    private get ref_() {
      let r = refOf(this.model.url);
      return embeds(r) ? r : null;
    }

    private tell() {
      let r = this.ref_;
      if (!r || !this.box || !this.isConnected) {
        return;
      }
      this.dispatchEvent(new CustomEvent(EMBED, {bubbles: true, composed: true, detail: {
        box: {box: this.box, id: this.model.id, ref: r, url: this.model.url, title: this.model.title || '', fixed,
          set: this.doc.readonly ? undefined : (url: string) => this.doc.updateBlock(this.model, {url})},
        gone: (f: () => void) => this.left.push(f)
      }}));
    }

    override connectedCallback() {
      super.connectedCallback();
      this.disposables.add(this.model.propsUpdated.on(({key}) => {
        if (key === 'url' || key === 'title') {
          this.requestUpdate();
          this.tell();
        }
      }));
      void this.updateComplete.then(() => this.tell());
    }

    override disconnectedCallback() {
      super.disconnectedCallback();
      let left = this.left;
      this.left = [];
      left.forEach(f => f());
    }

    private makeBox() {
      let b = document.createElement('div');
      b.className = 'fu-embedbox';
      // its controls are used, not the editor around them; anywhere else on it picks the block, as with any block
      for (let kind of ['pointerdown', 'mousedown', 'click', 'dblclick', 'keydown', 'keyup', 'keypress', 'copy', 'cut', 'paste', 'beforeinput', 'dragstart'] as const) {
        b.addEventListener(kind, e => {
          if ((e.target as Element | null)?.closest?.(CONTROL)) {
            e.stopPropagation();
          } else if (kind === 'click' && this.model.parent?.flavour !== 'affine:surface') {
            this.host.selection.setGroup('note', [this.host.selection.create('block', {blockId: this.blockId})]);
          }
        });
      }
      return b;
    }

    override renderBlock() {
      if (!this.ref_) {
        return super.renderBlock();
      }
      this.box ??= this.makeBox();
      return html`<div class="fu-embedblock" data-fixed=${fixed} draggable=${this.blockDraggable ? 'true' : 'false'}>${this.box}</div>`;
    }
  };
}

/** Once BlockSuite's elements are there. */
export function registerEmbeds() {
  for (let [name, own, fixed] of [['fusion-bookmark', 'affine-bookmark', false], ['fusion-edgeless-bookmark', 'affine-edgeless-bookmark', true]] as const) {
    let base = customElements.get(own);
    if (base && !customElements.get(name)) {
      customElements.define(name, drawn(base as unknown as Bookmark, fixed));
    }
  }
}

/** The bookmark block's view, in place of BlockSuite's. */
export const embedView: ExtensionType = {
  setup: di => {
    di.override(BlockViewIdentifier('affine:bookmark'), () => (model: BlockModel) =>
      (model.parent?.flavour === 'affine:surface' ? literal`fusion-edgeless-bookmark` : literal`fusion-bookmark`));
  }
};

/** Puts a thing after a block of the page, and says which paragraph comes after it; null when a block can't go there (a
 * table's cell). */
export function embed(doc: Doc, after: BlockModel, url: string, title: string): string | null {
  let parent = doc.getParent(after);
  try {
    doc.schema.validate('affine:bookmark', parent?.flavour);
  } catch {
    return null;
  }
  if (!parent) {
    return null;
  }
  let at = parent.children.indexOf(after) + 1;
  doc.addBlock('affine:bookmark', {url, title}, parent, at);
  let next = parent.children[at + 1];
  let id = next?.text ? next.id : doc.addBlock('affine:paragraph', {}, parent, at + 1);
  if (after.flavour === 'affine:paragraph' && !after.text?.length && !after.children.length) {
    doc.deleteBlock(after);
  }
  return id;
}
