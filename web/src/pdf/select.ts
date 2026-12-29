// The words selected on a PDF's pages, as rectangles on each page and the words in them.
export interface Box {x0: number; y0: number; x1: number; y1: number}
export interface OnPage {page: number; boxes: Box[]; text: string}

/** The words of a range, in lines: pieces that sit side by side are one rectangle. In screen pixels. */
export function linesOf(range: Range, root: HTMLElement): OnPage[] {
  let out = new Map<number, {boxes: Box[]; text: string}>();
  let walk = document.createTreeWalker(range.commonAncestorContainer, NodeFilter.SHOW_TEXT);
  let node: Node | null = range.commonAncestorContainer.nodeType === Node.TEXT_NODE ? range.commonAncestorContainer : walk.nextNode();
  for (; node; node = walk.nextNode()) {
    let el = node.parentElement;
    let page = el?.closest<HTMLElement>('.textLayer') && el.closest<HTMLElement>('.page');
    if (!page || !root.contains(page) || !range.intersectsNode(node)) {
      continue;
    }
    let piece = document.createRange();
    piece.selectNodeContents(node);
    if (node === range.startContainer) {
      piece.setStart(node, range.startOffset);
    }
    if (node === range.endContainer) {
      piece.setEnd(node, range.endOffset);
    }
    let text = piece.toString();
    let n = Number(page.dataset.pageNumber);
    let at = out.get(n) || {boxes: [], text: ''};
    out.set(n, at);
    if (!text.trim()) {
      at.text += at.text && !/\s$/.test(at.text) && text ? ' ' : '';
      continue;
    }
    let fresh = false;
    for (let r of piece.getClientRects()) {
      if (r.width < 0.5 || r.height < 0.5) {
        continue;
      }
      let last = at.boxes[at.boxes.length - 1];
      let same = last && Math.min(last.y1, r.bottom) - Math.max(last.y0, r.top) > 0.5 * Math.min(last.y1 - last.y0, r.height)
        && r.left - last.x1 < 1.5 * r.height && last.x0 - r.right < 1.5 * r.height;
      if (same) {
        last.x0 = Math.min(last.x0, r.left);
        last.x1 = Math.max(last.x1, r.right);
        last.y0 = Math.min(last.y0, r.top);
        last.y1 = Math.max(last.y1, r.bottom);
      } else {
        fresh = fresh || at.boxes.length > 0;
        at.boxes.push({x0: r.left, y0: r.top, x1: r.right, y1: r.bottom});
      }
    }
    if (fresh) {
      // a new line: a word broken over two is one word again
      at.text = /\p{L}-\s*$/u.test(at.text) && /^\p{Ll}/u.test(text) ? at.text.replace(/-\s*$/, '') : at.text.replace(/\s*$/, ' ');
    }
    at.text += text;
  }
  return [...out].map(([page, {boxes, text}]) => ({page, boxes, text: text.replace(/\s+/g, ' ').trim()}))
    .filter(p => p.boxes.length && p.text);
}
