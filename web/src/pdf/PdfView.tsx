// A PDF as it looks, to read and to mark: select words, or draw round a part of a page, and choose a colour or write
// a comment. The marks are Fusion's own (model.ts); the file is only read. pdf.js draws the pages (engine.ts).
import {useCallback, useEffect, useMemo, useRef, useState} from 'react';
import type {ReactNode, RefObject} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Button} from '@react-spectrum/s2/Button';
import {DialogContainer} from '@react-spectrum/s2/Dialog';
import {Menu, MenuItem, MenuTrigger} from '@react-spectrum/s2/Menu';
import {SearchField} from '@react-spectrum/s2/SearchField';
import {Text} from '@react-spectrum/s2/Text';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {ToggleButton} from '@react-spectrum/s2/ToggleButton';
import ChevronDown from '@react-spectrum/s2/icons/ChevronDown';
import ChevronUp from '@react-spectrum/s2/icons/ChevronUp';
import Contrast from '@react-spectrum/s2/icons/Contrast';
import Download from '@react-spectrum/s2/icons/Download';
import Link from '@react-spectrum/s2/icons/Link';
import ListBulleted from '@react-spectrum/s2/icons/ListBulleted';
import Print from '@react-spectrum/s2/icons/Print';
import SelectRectangle from '@react-spectrum/s2/icons/SelectRectangle';
import ZoomIn from '@react-spectrum/s2/icons/ZoomIn';
import ZoomOut from '@react-spectrum/s2/icons/ZoomOut';
import {copy} from '../components/CopyLine';
import {download} from '../download';
import {keep, kept} from '../kept';
import {Said} from '../mention/Said';
import {HL_COLORS, HL_FILL, HL_SOLID, HighlightDialog, HighlightToolbar} from '../pages/file/Highlights';
import type {HLColor} from '../pages/file/Highlights';
import {openPdf} from './engine';
import type {PdfDocument} from './engine';
import {addHighlight, callsOf, hrefOf, nameOf, onScreen, shown} from './model';
import type {NewHighlight, PdfHighlight, Rect} from './model';
import {clearPrint, printPdf} from './print';
import {linesOf} from './select';
import type {Box} from './select';
import 'pdfjs-dist/legacy/web/pdf_viewer.css';
import './pdf.css';

export interface PdfHandle {
  page: (n: number) => void;
  /** scrolls to a highlight and points it out */
  show: (id: number) => void;
  /** its colour and comments */
  open: (id: number, comment?: boolean) => void;
}
type Look = 'light' | 'warm' | 'dark';
const LOOKS: [Look, string][] = [['light', 'Light'], ['warm', 'Warm'], ['dark', 'Dark']];
const SIZES: [string, string][] = [['page-width', 'Page width'], ['page-fit', 'Whole page'], ['0.5', '50%'], ['0.75', '75%'], ['1', '100%'],
  ['1.25', '125%'], ['1.5', '150%'], ['2', '200%'], ['3', '300%']];

interface Outline {title: string; dest: string | unknown[] | null; url: string | null; items: Outline[]}
interface Band {page: number; x0: number; y0: number; x1: number; y1: number}
interface Picked {rect: {top: number; bottom: number; left: number; width: number}; parts: NewHighlight[]}

export const linkOf = (h: PdfHighlight) => copy(new URL(hrefOf(h), window.location.href).href);

const between = (v: number, a: number, b: number) => Math.min(b, Math.max(a, v));

export function PdfView({target, name, all, reload, handle, first, modes}: {
  target: string; name: string; all: PdfHighlight[] | undefined; reload: () => void; handle: RefObject<PdfHandle | null>;
  /** the highlight the page was opened at */
  first: number | null; modes: ReactNode;
}) {
  let box = useRef<HTMLDivElement>(null);
  let pages = useRef<HTMLDivElement>(null);
  let on = useRef<{viewer: any; bus: any; links: any; pdf: PdfDocument} | null>(null);
  let marks = useRef<PdfHighlight[]>([]);
  let flash = useRef<number | null>(null);
  let band = useRef<{at: Band; el: HTMLElement; held: boolean; done: boolean; tool: boolean} | null>(null);
  let drew = useRef(0);
  let [error, setError] = useState<string | null>(null);
  let [locked, setLocked] = useState<{give: (p: string) => void; again: boolean} | null>(null);
  let [password, setPassword] = useState('');
  let [ready, setReady] = useState(false);
  let [count, setCount] = useState(0);
  let [page, setPage] = useState(1);
  let [typed, setTyped] = useState<string | null>(null);
  let [zoom, setZoom] = useState(100);
  let [outline, setOutline] = useState<Outline[] | null>(null);
  let [showOutline, setShowOutline] = useState(false);
  let [noWords, setNoWords] = useState(false);
  let [look, setLook] = useState<Look>(() => (LOOKS.some(l => l[0] === kept('pdf.look')) ? kept('pdf.look') as Look : 'light'));
  let [area, setArea] = useState(false);
  let [picked, setPicked] = useState<Picked | null>(null);
  let [open, setOpen] = useState<{id: number; comment: boolean} | null>(null);
  let [find, setFind] = useState('');
  let [found, setFound] = useState<{current: number; total: number}>({current: 0, total: 0});
  let [drawing, setDrawing] = useState<{n: number; of: number} | null>(null);
  let stop = useRef(false);

  // ---- the marks on a page, put on it each time it's drawn
  let paint = useCallback((n: number) => {
    let view = on.current?.viewer.getPageView(n - 1);
    let div: HTMLElement | undefined = view?.div;
    if (!div || !view.viewport) {
      return;
    }
    div.querySelectorAll(':scope > .fu-pdf-marks, :scope > .fu-pdf-keys').forEach(e => e.remove());
    let here = marks.current.filter(h => h.page === n);
    if (!here.length || !div.querySelector('canvas')) {
      return;
    }
    let ink = document.createElement('div');
    ink.className = 'fu-pdf-marks';
    ink.setAttribute('aria-hidden', 'true');
    let keys = document.createElement('div');
    keys.className = 'fu-pdf-keys';
    for (let h of here) {
      let one: HTMLElement | null = null;
      for (let r of h.rects) {
        let [a, b, c, d] = onScreen(view.viewport, r);
        let el = document.createElement('div');
        let place = {
          left: `${Math.min(a, c) / view.viewport.width * 100}%`, top: `${Math.min(b, d) / view.viewport.height * 100}%`,
          width: `${Math.abs(c - a) / view.viewport.width * 100}%`, height: `${Math.abs(d - b) / view.viewport.height * 100}%`
        };
        Object.assign(el.style, place);
        if (h.kind === 'area') {
          el.style.boxShadow = `inset 0 0 0 2px ${HL_SOLID[h.color]}`;
          el.style.backgroundColor = HL_FILL[h.color].replace(/[\d.]+\)$/, '0.12)');
        } else {
          el.style.backgroundColor = HL_FILL[h.color];
        }
        if (flash.current === h.id) {
          el.className = 'fu-pdf-flash';
        }
        ink.append(el);
        if (!one) {
          let key = document.createElement('button');
          key.type = 'button';
          key.dataset.highlight = String(h.id);
          key.setAttribute('aria-label', `Highlight: ${nameOf(h).slice(0, 120)}${h.comments.length ? `. ${h.comments.length} comment${h.comments.length === 1 ? '' : 's'}` : ''}`);
          Object.assign(key.style, place);
          key.addEventListener('click', e => {
            e.stopPropagation();
            setOpen({id: h.id, comment: false});
          });
          if (h.comments.length) {
            let dot = document.createElement('span');
            dot.textContent = String(h.comments.length);
            dot.style.borderColor = HL_SOLID[h.color];
            key.append(dot);
          }
          keys.append(key);
          one = key;
        }
      }
    }
    div.append(ink, keys);
  }, []);

  useEffect(() => {
    let was = new Set(marks.current.map(h => h.page));
    marks.current = all || [];
    marks.current.forEach(h => was.add(h.page));
    was.forEach(paint);
  }, [all, paint]);

  // ---- the document
  useEffect(() => {
    let gone = false;
    let task: {destroy: () => Promise<void>} | null = null;
    let watch: ResizeObserver | null = null;
    setError(null);
    setReady(false);
    (async () => {
      let opened = await openPdf(`/api/resources/${target}/file`, (give, again) => {
        if (!gone) {
          setPassword('');
          setLocked({give, again});
        }
      });
      if (gone) {
        opened.task.destroy();
        return;
      }
      task = opened.task;
      let pdf = await opened.task.promise;
      if (gone || !box.current || !pages.current) {
        return;
      }
      setLocked(null);
      let {EventBus, PDFFindController, PDFLinkService, PDFViewer, LinkTarget} = opened.viewer;
      let bus = new EventBus();
      let links = new PDFLinkService({eventBus: bus, externalLinkTarget: LinkTarget.BLANK, externalLinkRel: 'noopener noreferrer nofollow'});
      let finder = new PDFFindController({eventBus: bus, linkService: links});
      // (a match is brought into the PDF's own box, a little below its top, and the page round it stays where it is)
      let reveal = finder.scrollMatchIntoView.bind(finder);
      finder.scrollMatchIntoView = (match: any) => {
        let [x, y, was] = [window.scrollX, window.scrollY, box.current?.scrollTop];
        reveal(match);
        window.scrollTo(x, y);
        if (box.current && box.current.scrollTop !== was) {
          box.current.scrollTop -= 72;
        }
      };
      let viewer = new PDFViewer({
        container: box.current, viewer: pages.current, eventBus: bus, linkService: links, findController: finder,
        removePageBorders: true, annotationMode: opened.lib.AnnotationMode.ENABLE,
        annotationEditorMode: opened.lib.AnnotationEditorType.DISABLE
      } as any);
      links.setViewer(viewer);
      bus.on('pagesinit', () => {
        viewer.currentScaleValue = 'page-width';
        let was = Number(kept(`pdf.page.${target}`, 'session'));
        if (was > 1 && was <= pdf.numPages) {
          viewer.currentPageNumber = was;
        }
        setCount(pdf.numPages);
        setPage(viewer.currentPageNumber);
        setReady(true);
      });
      bus.on('pagechanging', (e: any) => {
        setPage(e.pageNumber);
        keep(`pdf.page.${target}`, String(e.pageNumber), 'session');
      });
      bus.on('scalechanging', (e: any) => setZoom(Math.round(e.scale * 100)));
      bus.on('pagerendered', (e: any) => paint(e.pageNumber));
      let counted = (e: any) => setFound({current: e.matchesCount?.current || 0, total: e.matchesCount?.total || 0});
      bus.on('updatefindmatchescount', counted);
      bus.on('updatefindcontrolstate', counted);
      on.current = {viewer, bus, links, pdf};
      viewer.setDocument(pdf);
      links.setDocument(pdf, null);
      watch = new ResizeObserver(() => {
        if (['page-width', 'page-fit'].includes(viewer.currentScaleValue)) {
          viewer.currentScaleValue = viewer.currentScaleValue;
        }
      });
      watch.observe(box.current);
      pdf.getOutline().then((o: any) => !gone && setOutline(o?.length ? o : null), () => {});
      let words = false;
      for (let n = 1; n <= Math.min(3, pdf.numPages) && !words; n++) {
        words = (await (await pdf.getPage(n)).getTextContent()).items.some((i: any) => i.str?.trim());
      }
      if (!gone) {
        setNoWords(!words);
      }
    })().catch(e => {
      if (!gone) {
        setError(e?.name === 'InvalidPDFException' ? 'This file isn’t a PDF Fusion can show. Select Text to read what was found in it.'
          : e?.name === 'ResponseException' ? 'The PDF isn’t on this computer now. Connect the disk it’s on, or bring it back from its store, and try again.'
            : `The PDF couldn’t be opened: ${e?.message || e}`);
      }
    });
    return () => {
      gone = true;
      watch?.disconnect();
      on.current?.viewer.setDocument(null);
      on.current?.links.setDocument(null, null);
      on.current = null;
      task?.destroy();
      clearPrint();
    };
  }, [target, paint]);

  // ---- going to a highlight
  let show = useCallback((id: number) => {
    let h = marks.current.find(x => x.id === id);
    let v = on.current?.viewer;
    if (!h || !v) {
      return;
    }
    let left = Math.min(...h.rects.map(r => r[0]));
    let top = Math.max(...h.rects.map(r => r[3]));
    flash.current = id;
    v.scrollPageIntoView({pageNumber: h.page, destArray: [null, {name: 'XYZ'}, Math.max(0, left - 24), top + 72, null], ignoreDestinationZoom: true});
    paint(h.page);
    setTimeout(() => {
      if (flash.current === id) {
        flash.current = null;
      }
    }, 2500);
  }, [paint]);
  useEffect(() => {
    handle.current = {
      page: n => {
        if (on.current) {
          on.current.viewer.currentPageNumber = between(n, 1, on.current.pdf.numPages);
        }
      },
      show,
      open: (id, comment = false) => {
        show(id);
        setOpen({id, comment});
      }
    };
    return () => {
      handle.current = null;
    };
  }, [show, handle]);
  let went = useRef<number | null>(null);
  useEffect(() => {
    if (first == null) {
      went.current = null;
    } else if (ready && all && went.current !== first) {
      went.current = first;
      if (all.some(h => h.id === first)) {
        show(first);
      } else {
        ToastQueue.info('That highlight was removed.', {timeout: 5000});
      }
    }
  }, [first, ready, all, show]);

  // ---- find
  let seek = useCallback((type: '' | 'again', back = false, query = find) => {
    on.current?.bus.dispatch('find', {source: null, type, query, caseSensitive: false, entireWord: false, highlightAll: true, findPrevious: back, matchDiacritics: false});
  }, [find]);
  useEffect(() => {
    if (ready) {
      let t = setTimeout(() => seek(''), 250);
      return () => clearTimeout(t);
    }
  }, [find, ready]);

  // ---- where something on the screen is on a page
  let toPdf = useCallback((n: number, b: Box): Rect => {
    let view = on.current!.viewer.getPageView(n - 1);
    let r = view.div.getBoundingClientRect();
    let [ox, oy] = [r.left + view.div.clientLeft, r.top + view.div.clientTop];
    let [ax, ay] = view.viewport.convertToPdfPoint(b.x0 - ox, b.y0 - oy);
    let [bx, by] = view.viewport.convertToPdfPoint(b.x1 - ox, b.y1 - oy);
    return [Math.min(ax, bx), Math.min(ay, by), Math.max(ax, bx), Math.max(ay, by)];
  }, []);

  // ---- selected words
  useEffect(() => {
    let down = false;
    let read = () => {
      let s = window.getSelection();
      if (band.current?.done) {
        return;
      }
      if (!s || s.isCollapsed || !s.rangeCount || !box.current || !on.current || !box.current.contains(s.getRangeAt(0).commonAncestorContainer)) {
        setPicked(null);
        return;
      }
      let on_ = linesOf(s.getRangeAt(0), box.current);
      if (!on_.length) {
        setPicked(null);
        return;
      }
      let boxes = on_.flatMap(p => p.boxes);
      let left = Math.min(...boxes.map(b => b.x0));
      let seen = box.current.getBoundingClientRect();
      setPicked({
        rect: {left, width: Math.max(...boxes.map(b => b.x1)) - left,
          top: between(Math.min(...boxes.map(b => b.y0)), seen.top, seen.bottom - 56), bottom: between(Math.max(...boxes.map(b => b.y1)), seen.top, seen.bottom - 56)},
        parts: on_.map(p => ({kind: 'text', page: p.page, quote: p.text, rects: p.boxes.map(b => toPdf(p.page, b))}))
      });
    };
    let changed = () => {
      if (!down) {
        read();
      }
    };
    let pressed = (e: MouseEvent) => {
      if ((e.target as Element | null)?.closest?.('[data-hl-toolbar], [role="dialog"], [role="alertdialog"]')) {
        return;
      }
      down = true;
    };
    let let_go = () => {
      if (down) {
        down = false;
        setTimeout(read, 0);
      }
    };
    document.addEventListener('selectionchange', changed);
    document.addEventListener('mousedown', pressed);
    document.addEventListener('mouseup', let_go);
    let el = box.current;
    el?.addEventListener('scroll', changed);
    window.addEventListener('scroll', changed);
    return () => {
      document.removeEventListener('selectionchange', changed);
      document.removeEventListener('mousedown', pressed);
      document.removeEventListener('mouseup', let_go);
      el?.removeEventListener('scroll', changed);
      window.removeEventListener('scroll', changed);
    };
  }, [toPdf]);

  // ---- an area of a page: dragged, or marked by two corners, or with the arrow keys
  let dropBand = useCallback(() => {
    band.current?.el.remove();
    band.current = null;
  }, []);
  let place = () => {
    let b = band.current;
    if (b) {
      let {x0, y0, x1, y1} = b.at;
      Object.assign(b.el.style, {left: `${Math.min(x0, x1) * 100}%`, top: `${Math.min(y0, y1) * 100}%`, width: `${Math.abs(x1 - x0) * 100}%`, height: `${Math.abs(y1 - y0) * 100}%`});
    }
  };
  let startBand = (n: number, x: number, y: number, held: boolean, tool: boolean) => {
    dropBand();
    let el = document.createElement('div');
    el.className = 'fu-pdf-band';
    on.current!.viewer.getPageView(n - 1).div.append(el);
    band.current = {at: {page: n, x0: x, y0: y, x1: x, y1: y}, el, held, done: false, tool};
    place();
  };
  let finishBand = () => {
    let b = band.current;
    if (!b || !on.current) {
      return;
    }
    b.done = true;
    b.held = false;
    let r = b.el.getBoundingClientRect();
    window.getSelection()?.removeAllRanges();
    setPicked({
      rect: {left: r.left, width: r.width, top: r.top, bottom: r.bottom},
      parts: [{kind: 'area', page: b.at.page, rects: [toPdf(b.at.page, {x0: r.left, y0: r.top, x1: r.right, y1: r.bottom})]}]
    });
  };
  let within = (n: number, e: {clientX: number; clientY: number}) => {
    let r = on.current!.viewer.getPageView(n - 1).div.getBoundingClientRect();
    return [between((e.clientX - r.left) / r.width, 0, 1), between((e.clientY - r.top) / r.height, 0, 1)];
  };
  let pageAt = (t: EventTarget | null) => {
    let el = (t as Element | null)?.closest?.<HTMLElement>('.page');
    return el ? Number(el.dataset.pageNumber) : null;
  };
  let bigEnough = (b: Band) => {
    let r = on.current!.viewer.getPageView(b.page - 1).div;
    return Math.abs(b.x1 - b.x0) * r.clientWidth > 6 && Math.abs(b.y1 - b.y0) * r.clientHeight > 6;
  };
  let wantsArea = (e: React.PointerEvent) =>
    area || e.metaKey || e.ctrlKey || (e.shiftKey && (window.getSelection()?.isCollapsed ?? true));
  let onDown = (e: React.PointerEvent) => {
    let n = pageAt(e.target);
    if (e.button !== 0 || !on.current || n == null || !wantsArea(e)) {
      return;
    }
    if (band.current && !band.current.done && band.current.at.page === n) {
      band.current.held = true;  // the second corner
    } else {
      let [x, y] = within(n, e);
      setPicked(null);
      startBand(n, x, y, true, area);
    }
    box.current?.setPointerCapture(e.pointerId);
  };
  let onMove = (e: React.PointerEvent) => {
    let b = band.current;
    if (b && !b.done) {
      [b.at.x1, b.at.y1] = within(b.at.page, e);
      place();
    }
  };
  let onUp = (e: React.PointerEvent) => {
    let b = band.current;
    if (!b || b.done || !b.held) {
      return;
    }
    [b.at.x1, b.at.y1] = within(b.at.page, e);
    b.held = false;
    if (bigEnough(b.at)) {
      drew.current = Date.now();
      finishBand();
    } else if (!b.tool) {
      dropBand();
    }
  };
  let onKey = (e: React.KeyboardEvent) => {
    if (e.key === 'Escape' && (band.current || area)) {
      e.stopPropagation();
      dropBand();
      setPicked(null);
      setArea(false);
      return;
    }
    let by = ({ArrowLeft: [-0.01, 0], ArrowRight: [0.01, 0], ArrowUp: [0, -0.01], ArrowDown: [0, 0.01]} as Record<string, number[]>)[e.key];
    if (!area || !on.current || (!by && e.key !== 'Enter') || (e.target as Element).closest('button')) {
      return;
    }
    e.preventDefault();
    if (!band.current || band.current.done) {
      startBand(on.current.viewer.currentPageNumber, 0.3, 0.3, false, true);
      band.current!.at.x1 = band.current!.at.y1 = 0.6;
    } else if (e.key === 'Enter') {
      finishBand();
      return;
    } else if (by) {
      let a = band.current.at;
      a.x1 = between(a.x1 + by[0], 0, 1);
      a.y1 = between(a.y1 + by[1], 0, 1);
      if (!e.shiftKey) {
        a.x0 = between(a.x0 + by[0], 0, 1);
        a.y0 = between(a.y0 + by[1], 0, 1);
      }
    }
    place();
    band.current?.el.scrollIntoView({block: 'nearest'});
  };

  // ---- a click on a highlight
  let hit = (e: {clientX: number; clientY: number; target: EventTarget | null}) => {
    let n = pageAt(e.target);
    if (n == null || !on.current) {
      return null;
    }
    let p = toPdf(n, {x0: e.clientX, y0: e.clientY, x1: e.clientX, y1: e.clientY});
    let size = (h: PdfHighlight) => h.rects.reduce((s, r) => s + (r[2] - r[0]) * (r[3] - r[1]), 0);
    return marks.current.filter(h => h.page === n && h.rects.some(r => p[0] >= r[0] && p[0] <= r[2] && p[1] >= r[1] && p[1] <= r[3]))
      .sort((a, b) => size(a) - size(b))[0] || null;
  };
  let onClick = (e: React.MouseEvent) => {
    if (Date.now() - drew.current < 400 || band.current || area || !(window.getSelection()?.isCollapsed ?? true) || (e.target as Element).closest('a')) {
      return;
    }
    let h = hit(e);
    if (h) {
      setOpen({id: h.id, comment: false});
    }
  };

  // ---- keeping one
  let save = async (color: HLColor, comment: boolean) => {
    if (!picked) {
      return;
    }
    let parts = picked.parts;
    setPicked(null);
    dropBand();
    window.getSelection()?.removeAllRanges();
    keep('pdf.color', color);
    try {
      let last: PdfHighlight | null = null;
      for (let p of parts) {
        last = await addHighlight(target, p, color);
      }
      marks.current = [...marks.current, ...(last ? [last] : [])];
      if (last) {
        paint(last.page);
      }
      reload();
      if (comment && last) {
        setOpen({id: last.id, comment: true});
      }
    } catch (e: any) {
      ToastQueue.negative(e.message);
    }
  };
  let lastColor = (HL_COLORS as readonly string[]).includes(kept('pdf.color') || '') ? kept('pdf.color') as HLColor : 'yellow';
  let opened = open ? all?.find(h => h.id === open!.id) : undefined;

  let print = async (withThem: boolean) => {
    if (!on.current) {
      return;
    }
    stop.current = false;
    try {
      await printPdf(on.current.pdf, withThem ? marks.current : [], (n, of) => {
        setDrawing({n, of});
        return !stop.current;
      });
    } catch (e: any) {
      ToastQueue.negative(`Couldn’t print: ${e?.message || e}`, {timeout: 8000});
    } finally {
      setDrawing(null);
    }
  };
  let zoomTo = (v: string | number) => {
    if (on.current) {
      on.current.viewer.currentScaleValue = String(v);
    }
  };
  let none = !all?.length;
  let tree = useMemo(() => {
    let level = (items: Outline[]): ReactNode => (
      <ul>
        {items.map((o, i) => (
          <li key={i}>
            <button type="button" onClick={() => {
              if (o.dest) {
                on.current?.links.goToDestination(o.dest);
              } else if (o.url) {
                window.open(o.url, '_blank', 'noopener');
              }
            }}>{o.title}</button>
            {o.items?.length > 0 && level(o.items)}
          </li>
        ))}
      </ul>
    );
    return outline && level(outline);
  }, [outline]);

  return (
    <section className="fu-section fu-pdf" data-attn="medium" data-look={look} aria-label="The PDF">
      <div className="fu-pdf-bar" role="toolbar" aria-label="PDF">
        {modes}
        {outline && <ToggleButton size="S" isQuiet isSelected={showOutline} onChange={setShowOutline} aria-label="Outline"><ListBulleted /></ToggleButton>}
        <span className="fu-pdf-group">
          <ActionButton size="S" isQuiet aria-label="Previous page" isDisabled={page <= 1} onPress={() => handle.current?.page(page - 1)}><ChevronUp /></ActionButton>
          <input aria-label="Page" inputMode="numeric" value={typed ?? String(page)} disabled={!ready} onFocus={e => e.target.select()}
            onChange={e => setTyped(e.target.value)} onBlur={() => setTyped(null)} onKeyDown={e => {
              if (e.key === 'Enter' && Number(typed)) {
                handle.current?.page(Number(typed));
                setTyped(null);
              }
            }} />
          <span className="fu-muted">{`of ${count || '…'}`}</span>
          <ActionButton size="S" isQuiet aria-label="Next page" isDisabled={page >= count} onPress={() => handle.current?.page(page + 1)}><ChevronDown /></ActionButton>
        </span>
        <span className="fu-pdf-group">
          <ActionButton size="S" isQuiet aria-label="Zoom out" isDisabled={!ready} onPress={() => on.current?.viewer.decreaseScale()}><ZoomOut /></ActionButton>
          <MenuTrigger>
            <ActionButton size="S" isQuiet aria-label={`Zoom: ${zoom}%`} isDisabled={!ready}><Text>{`${zoom}%`}</Text></ActionButton>
            <Menu onAction={k => zoomTo(String(k))}>{SIZES.map(([k, l]) => <MenuItem key={k} id={k}>{l}</MenuItem>)}</Menu>
          </MenuTrigger>
          <ActionButton size="S" isQuiet aria-label="Zoom in" isDisabled={!ready} onPress={() => on.current?.viewer.increaseScale()}><ZoomIn /></ActionButton>
        </span>
        <ToggleButton size="S" isSelected={area} isDisabled={!ready} onChange={v => {
          setArea(v);
          dropBand();
          setPicked(null);
          if (v) {
            box.current?.focus();
          }
        }}><SelectRectangle /><Text>Area</Text></ToggleButton>
        <span className="fu-pdf-space" />
        <span className="fu-pdf-group">
          <SearchField aria-label="Find in the PDF" placeholder="Find" value={find} size="S" onChange={setFind} onSubmit={() => seek('again')} UNSAFE_style={{width: 124}} />
          {find.trim() && (
            <>
              <span className="fu-muted" aria-live="polite">{found.total ? `${found.current} of ${found.total}` : 'none'}</span>
              <ActionButton size="S" isQuiet aria-label="Previous match" isDisabled={!found.total} onPress={() => seek('again', true)}><ChevronUp /></ActionButton>
              <ActionButton size="S" isQuiet aria-label="Next match" isDisabled={!found.total} onPress={() => seek('again')}><ChevronDown /></ActionButton>
            </>
          )}
        </span>
        <MenuTrigger>
          <ActionButton size="S" isQuiet aria-label="Page colours"><Contrast /></ActionButton>
          <Menu selectionMode="single" selectedKeys={[look]} onAction={k => {
            setLook(k as Look);
            keep('pdf.look', String(k));
          }}>{LOOKS.map(([k, l]) => <MenuItem key={k} id={k}>{l}</MenuItem>)}</Menu>
        </MenuTrigger>
        <MenuTrigger>
          <ActionButton size="S" isQuiet aria-label="Export" isDisabled={!ready}><Download /></ActionButton>
          <Menu disabledKeys={none ? ['with'] : []} onAction={k => {
            if (k === 'with') {
              download(`/api/resources/${target}/annotated`);
            } else {
              download(`/api/resources/${target}/file`, name.toLowerCase().endsWith('.pdf') ? name : `${name}.pdf`);
            }
          }}>
            <MenuItem id="with" textValue="Export with highlights and comments"><Text slot="label">Export with highlights and comments</Text>
              <Text slot="description">{none ? 'Nothing is highlighted yet' : 'A copy that other PDF apps can show and edit'}</Text></MenuItem>
            <MenuItem id="without" textValue="Export without them"><Text slot="label">Export without them</Text><Text slot="description">The original file</Text></MenuItem>
          </Menu>
        </MenuTrigger>
        <MenuTrigger>
          <ActionButton size="S" isQuiet aria-label="Print" isDisabled={!ready || !!drawing}><Print /></ActionButton>
          <Menu disabledKeys={none ? ['with'] : []} onAction={k => print(k === 'with')}>
            <MenuItem id="with" textValue="Print with highlights and comments"><Text slot="label">Print with highlights and comments</Text>
              <Text slot="description">{none ? 'Nothing is highlighted yet' : 'Comments are listed after the last page'}</Text></MenuItem>
            <MenuItem id="without" textValue="Print without them"><Text slot="label">Print without them</Text><Text slot="description">The pages alone</Text></MenuItem>
          </Menu>
        </MenuTrigger>
      </div>
      <p className="fu-pdf-hint" role="status">
        {drawing ? <>{`Getting page ${drawing.n} of ${drawing.of} ready to print. `}<button type="button" onClick={() => {
          stop.current = true;
        }}>Stop</button></>
          : !ready ? '' : area ? 'Drag round a part of the page, or click two corners. With the keyboard: arrow keys move the frame, Shift and arrow keys size it, Enter keeps it, Esc leaves.'
            : noWords ? 'These pages are pictures, so their words can’t be selected. Select Area to mark a part of a page.'
              : `Select words to highlight them or comment on them. ${window.matchMedia('(pointer: coarse)').matches ? 'Select Area to mark a part of a page.' : 'Hold Shift and drag to mark a part of a page.'}`}
      </p>
      <div className="fu-pdf-frame">
        {showOutline && tree && <nav className="fu-pdf-outline" aria-label="Outline">{tree}</nav>}
        <div ref={box} className="fu-pdf-box" data-area={area || undefined} tabIndex={0} role="region" aria-label="Pages"
          onPointerDownCapture={onDown} onPointerMove={onMove} onPointerUp={onUp} onKeyDown={onKey} onClick={onClick}
          onMouseDownCapture={e => {
            if (band.current && !band.current.done) {
              e.preventDefault();  // (drawing an area selects no words)
              box.current?.focus({preventScroll: true});
            } else if (band.current?.done) {
              dropBand();
              setPicked(null);
            }
          }}
          onMouseMove={e => {
            if (!e.buttons && box.current) {
              box.current.toggleAttribute('data-on-mark', !area && !!hit(e));
            }
          }}>
          <div ref={pages} className="pdfViewer" />
        </div>
        {!ready && !error && !locked && <p className="fu-pdf-note" role="status">Opening the PDF…</p>}
        {error && <p className="fu-pdf-note" role="alert">{error}</p>}
        {locked && (
          <form className="fu-pdf-note" onSubmit={e => {
            e.preventDefault();
            locked!.give(password);
          }}>
            <p>{locked.again ? 'That password didn’t open it. Try again.' : 'This PDF is locked. Type its password to open it. Fusion doesn’t keep it.'}</p>
            <TextField label="Password" type="password" value={password} onChange={setPassword} autoFocus />
            <Button type="submit" variant="accent" isDisabled={!password}>Open</Button>
          </form>
        )}
      </div>
      {picked && <HighlightToolbar sel={picked} label={picked.parts[0].kind === 'area' ? 'Highlight this area' : undefined}
        onColor={c => save(c, false)} onComment={() => save(lastColor, true)} />}
      <DialogContainer onDismiss={() => setOpen(null)}>
        {open && opened && (
          <HighlightDialog h={shown(opened)} startComment={open.comment} calls={callsOf(opened.id)} onChanged={reload}
            picture={opened.image && <img className="fu-pdf-cut" src={opened.image} alt={`Part of page ${opened.page}`} />}
            more={<ActionButton size="S" isQuiet onPress={() => linkOf(opened!)}><Link /><Text>Copy link</Text></ActionButton>} />
        )}
      </DialogContainer>
    </section>
  );
}

/** The highlights listed beside the PDF. */
export function PdfHighlightList({all, onShow, onOpen}: {all: PdfHighlight[] | undefined; onShow: (id: number) => void; onOpen: (id: number, comment: boolean) => void}) {
  if (!all?.length) {
    return <p className="fu-muted">No highlights yet. Select words in the PDF, or hold Shift and drag round a part of a page, then choose a colour or write a comment.</p>;
  }
  return (
    <ol className="fu-pdf-list">
      {all.map(h => (
        <li key={h.id} style={{borderInlineStartColor: HL_SOLID[h.color]}}>
          <button type="button" className="fu-pdf-go" onClick={() => onShow(h.id)} aria-label={h.image ? `Page ${h.page}, a part of it` : undefined}>
            <b>{`Page ${h.page}`}</b>
            {h.image ? <img src={h.image} alt="" loading="lazy" /> : <span>{(h.quote || '').length > 240 ? `${h.quote!.slice(0, 238)}…` : h.quote}</span>}
          </button>
          {h.comments.map(c => <p key={c.id}><Said text={c.text} /></p>)}
          <span className="fu-pdf-acts">
            <ActionButton size="XS" isQuiet onPress={() => onOpen(h.id, true)}><Text>{h.comments.length ? 'Comments' : 'Comment'}</Text></ActionButton>
            <ActionButton size="XS" isQuiet onPress={() => linkOf(h)}><Text>Copy link</Text></ActionButton>
          </span>
        </li>
      ))}
    </ol>
  );
}
