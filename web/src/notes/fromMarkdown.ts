// A note's Markdown put in a page of BlockSuite's, by BlockSuite's own reader: a note brought from another app, a
// template, or what AI wrote. A line that's only a link to something of Fusion's shows the thing, as it did in the page
// it was written from (rust/pages/src/ydoc.rs writes it so).
import {MarkdownAdapter} from '@blocksuite/blocks';
import {type BlockSnapshot, type Doc, Job} from '@blocksuite/store';
import {embeds, refOf} from '../mention/refs';

interface Piece {insert: string; attributes?: Record<string, unknown> & {link?: string}}
export const piecesOf = (b: BlockSnapshot) => (b.props.text as {delta?: Piece[]} | undefined)?.delta || [];

/** Addresses of this Fusion's are whole in a page; a picture that's a file beside the note is a link by its name. */
function readable(markdown: string) {
  let code = false;
  return markdown.split('\n').map(line => {
    if (/^\s*(```|~~~)/.test(line)) {
      code = !code;
    }
    return code ? line : line
      .replace(/!\[([^\]]*)\]\((?!https?:|data:|\/)([^)]*)\)/g, (_, name: string, to: string) => `[${name || decodeURI_(to)}](${to})`)
      .replace(/!\[([^\]]*)\]\((\/(?:resource|file)\/[^)]*)\)/g, '[$1]($2)')
      .replace(/\]\(\/(?!\/)/g, `](${window.location.origin}/`);
  }).join('\n');
}
function decodeURI_(s: string) {
  try {
    return decodeURIComponent(s.split('/').pop() || s);
  } catch {
    return s;
  }
}

/** A paragraph that's only a link to a thing (not a mention, `@Anna`) is the thing itself. */
function shown(b: BlockSnapshot): BlockSnapshot {
  let children = b.children.map(shown);
  let pieces = piecesOf(b).filter(p => p.insert.trim());
  let link = pieces.length === 1 && !/^[@#]/.test(pieces[0].insert) ? pieces[0].attributes?.link : undefined;
  if (b.flavour === 'affine:paragraph' && b.props.type === 'text' && !children.length && link && embeds(refOf(link))) {
    return {type: 'block', id: b.id, flavour: 'affine:bookmark', children: [], props: {
      style: 'horizontal', url: link, caption: null, description: null, icon: null, image: null, title: pieces[0].insert, index: 'a0', xywh: '[0,0,0,0]', lockedBySelf: false, rotate: 0
    }};
  }
  // (a box with nothing beside it yet, as templates have: the reader takes it for words)
  let box = b.flavour === 'affine:list' && pieces.length === 1 && /^\[([ xX])\]\s*$/.exec(pieces[0].insert);
  if (box) {
    return {...b, children, props: {...b.props, type: 'todo', checked: box[1] !== ' ', text: {...(b.props.text as object), delta: []}}};
  }
  return {...b, children};
}

/** Markdown as blocks, not in the page yet. */
export async function blocksOf(doc: Doc, markdown: string): Promise<BlockSnapshot[]> {
  let job = new Job({collection: doc.collection});
  let slice = await new MarkdownAdapter(job).toSliceSnapshot({file: readable(markdown), assets: job.assetsManager, workspaceId: doc.collection.id, pageId: doc.id});
  return (slice?.content.flatMap(x => x.children) || []).map(shown);
}

/** Put in a block of the page, from this place on or at the end. */
export async function putBlocks(doc: Doc, blocks: BlockSnapshot[], into: string, at?: number) {
  let job = new Job({collection: doc.collection});
  for (let b of blocks) {
    await job.snapshotToBlock(b, doc, into, at === undefined ? undefined : at++);
  }
}

/** Written into a block of the page (its `affine:note`), from this place on or at the end. */
export async function fromMarkdown(doc: Doc, markdown: string, into: string, at?: number) {
  await putBlocks(doc, await blocksOf(doc, markdown), into, at);
  // (there's always a line to go on writing in)
  let last = doc.getBlock(into)?.model.children.at(-1);
  if (at === undefined && (!last || !last.text)) {
    doc.addBlock('affine:paragraph', {}, into);
  }
}

/** The page's words, a block a line: what's sent to be proofread or summarised. */
export function markdownOf(doc: Doc) {
  let out: string[] = [];
  let walk = (id: string, deep: number) => {
    let b = doc.getBlock(id)?.model;
    if (!b) {
      return;
    }
    let text = b.text?.toString().trim();
    if (text) {
      out.push(b.flavour === 'affine:list' ? `${'  '.repeat(deep)}- ${text}` : text);
    }
    b.children.forEach(c => walk(c.id, b!.flavour === 'affine:list' ? deep + 1 : deep));
  };
  doc.getBlockByFlavour('affine:note').forEach(n => n.children.forEach(c => walk(c.id, 0)));
  return out.join('\n');
}
