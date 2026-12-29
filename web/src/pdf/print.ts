// Printing a PDF, with its highlights and comments or without. Each page is drawn here and put on a sheet of paper
// of its own size, then the page's own print is used: the desktop app's window can't print a PDF by itself.
import {HL_SOLID} from '../pages/file/Highlights';
import type {PdfDocument} from './engine';
import {onScreen} from './model';
import type {PdfHighlight} from './model';

const DPI = 150;
const MOST_SIDE = 3500;

let made: {box: HTMLElement; sheet: HTMLStyleElement; urls: string[]} | null = null;

/** Takes the sheets made for the last printing off the page. */
export function clearPrint() {
  document.documentElement.classList.remove('fu-pdf-printing');
  made?.box.remove();
  made?.sheet.remove();
  made?.urls.forEach(u => URL.revokeObjectURL(u));
  made = null;
}

function said(marks: PdfHighlight[]) {
  let page = document.createElement('section');
  page.className = 'fu-pdf-said';
  let h = document.createElement('h1');
  h.textContent = 'Highlights and comments';
  let list = document.createElement('ol');
  for (let m of marks) {
    let li = document.createElement('li');
    li.style.borderInlineStartColor = HL_SOLID[m.color];
    let where = document.createElement('b');
    where.textContent = `Page ${m.page}`;
    li.append(where);
    if (!m.quote) {
      where.textContent += ', the part in the frame';
    } else {
      let q = document.createElement('q');
      q.textContent = m.quote;
      li.append(q);
    }
    for (let c of m.comments) {
      let p = document.createElement('p');
      p.textContent = c.text;
      li.append(p);
    }
    list.append(li);
  }
  page.append(h, list);
  return page;
}

/** Prints it. `marks`: the highlights to draw, or none. `onPage` hears of each page drawn; false from it stops. */
export async function printPdf(pdf: PdfDocument, marks: PdfHighlight[], onPage: (n: number, of: number) => boolean) {
  clearPrint();
  let box = document.createElement('div');
  box.id = 'fu-pdf-print';
  box.setAttribute('aria-hidden', 'true');
  let sheet = document.createElement('style');
  made = {box, sheet, urls: []};
  let mine = made;
  let ready: Promise<unknown>[] = [];
  let sizes: string[] = [];
  for (let n = 1; n <= pdf.numPages; n++) {
    if (!onPage(n, pdf.numPages) || made !== mine) {
      mine.urls.forEach(u => URL.revokeObjectURL(u));
      return false;
    }
    let page = await pdf.getPage(n);
    let one = page.getViewport({scale: 1});
    let scale = Math.min(DPI / 72, MOST_SIDE / Math.max(one.width, one.height));
    let viewport = page.getViewport({scale});
    let canvas = document.createElement('canvas');
    canvas.width = Math.round(viewport.width);
    canvas.height = Math.round(viewport.height);
    let ctx = canvas.getContext('2d')!;
    ctx.fillStyle = '#fff';
    ctx.fillRect(0, 0, canvas.width, canvas.height);
    await page.render({canvas, viewport, intent: 'print'}).promise;
    let here = marks.filter(m => m.page === n);
    for (let m of here) {
      ctx.save();
      ctx.fillStyle = ctx.strokeStyle = HL_SOLID[m.color];
      ctx.lineWidth = 1.5 * scale;
      let first: number[] | null = null;
      for (let r of m.rects) {
        let [a, b, c, d] = onScreen(viewport, r);
        let [x, y, w, h] = [Math.min(a, c), Math.min(b, d), Math.abs(c - a), Math.abs(d - b)];
        first = first || [x + w, y];
        if (m.kind === 'area') {
          ctx.strokeRect(x, y, w, h);
        } else {
          ctx.globalCompositeOperation = 'multiply';
          ctx.globalAlpha = 0.42;
          ctx.fillRect(x, y, w, h);
        }
      }
      ctx.restore();
      if (m.comments.length && first) {
        // its number on the last sheet, where its comments are
        let size = 8 * scale;
        ctx.font = `bold ${size}px sans-serif`;
        ctx.fillStyle = '#1a1a1a';
        ctx.fillText(String(marks.indexOf(m) + 1), Math.min(first[0] + scale, canvas.width - 2 * size), Math.max(size, first[1] + size * 0.4));
      }
    }
    let blob = await new Promise<Blob | null>(done => canvas.toBlob(done, 'image/png'));
    canvas.width = canvas.height = 0;
    if (!blob) {
      throw new Error(`Page ${n} couldn't be drawn. Close other windows and try again.`);
    }
    let img = document.createElement('img');
    img.src = URL.createObjectURL(blob);
    img.alt = '';
    mine.urls.push(img.src);
    ready.push(img.decode().catch(() => {}));
    let size = `${one.width.toFixed(2)}pt ${one.height.toFixed(2)}pt`;
    if (!sizes.includes(size)) {
      sizes.push(size);
    }
    let paper = document.createElement('div');
    paper.className = 'fu-pdf-sheet';
    paper.style.setProperty('page', `fu${sizes.indexOf(size)}`);
    paper.append(img);
    box.append(paper);
  }
  await Promise.all(ready);
  if (marks.length) {
    box.append(said(marks));
  }
  sheet.textContent = `@page { margin: 0; size: ${sizes[0]} }\n@page fusaid { margin: 18mm }\n` + sizes.map((s, i) => `@page fu${i} { margin: 0; size: ${s} }`).join('\n');
  document.head.append(sheet);
  document.body.append(box);
  document.documentElement.classList.add('fu-pdf-printing');
  window.print();
  return true;
}
