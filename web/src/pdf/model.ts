// A PDF's highlights and comments (ADR-177): kept by Fusion beside the file, never in it. Where one is, is in the
// PDF's own points (page from 1, rectangles [x0, y0, x1, y1] from the page's origin), whatever the zoom or screen.
import {del, patch, post, useApi} from '../api';
import {useEvents} from '../events';
import type {AnyHighlight, HighlightCalls, HLColor} from '../pages/file/Highlights';

export type Rect = [number, number, number, number];

export interface PdfComment {
  id: number;
  text: string;
  created: number;
  updated: number | null;
}
export interface PdfHighlight {
  id: number;
  ref: string;
  title: string | null;
  kind: 'text' | 'area';
  page: number;
  rects: Rect[];
  quote: string | null;
  color: HLColor;
  /** an area's picture, drawn from the PDF when it's asked for */
  image: string | null;
  created: number;
  updated: number | null;
  comments: PdfComment[];
}
export interface NewHighlight {
  kind: 'text' | 'area';
  page: number;
  rects: Rect[];
  quote?: string;
}

export function isPdf(d: {mime: string | null; name: string | null}) {
  return d.mime === 'application/pdf' || /\.pdf$/i.test(d.name || '');
}

/** The highlights on a PDF, kept up to date with every window that changes them. */
export function usePdfHighlights(ref: string | null) {
  let r = useApi<{highlights: PdfHighlight[]}>(ref ? `/api/resources/${ref}/highlights` : null);
  useEvents(ev => {
    if (ev.type === 'highlights' && ev.ref === ref) {
      r.reload();
    }
  });
  return {all: r.data?.highlights, error: r.error, reload: r.reload};
}

export const addHighlight = (ref: string, h: NewHighlight, color: HLColor) =>
  post<PdfHighlight>(`/api/resources/${ref}/highlights`, {...h, color});

export const callsOf = (id: number): HighlightCalls => ({
  recolor: color => patch(`/api/resource-highlights/${id}`, {color}),
  remove: () => del(`/api/resource-highlights/${id}`),
  add: text => post(`/api/resource-highlights/${id}/comments`, {text}),
  edit: (n, text) => patch(`/api/resource-comments/${n}`, {text}),
  drop: n => del(`/api/resource-comments/${n}`)
});

/** As the dialog shows it. */
export const shown = (h: PdfHighlight): AnyHighlight => ({id: h.id, quote: h.quote, color: h.color, notes: h.comments});

/** The page that opens the PDF at this highlight. The hash is what a note reads to know which file it links to. */
export const hrefOf = (h: {id: number; ref: string}) => `/resource/${h.ref}?highlight=${h.id}#ref=${h.ref}`;

export const nameOf = (h: PdfHighlight) => h.quote || `A part of page ${h.page}`;

/** A rectangle of the page's own points as two corners in a view of it (a turned page swaps them). */
export function onScreen(viewport: {convertToViewportPoint: (x: number, y: number) => number[]}, r: Rect): Rect {
  let [a, b] = viewport.convertToViewportPoint(r[0], r[1]);
  let [c, d] = viewport.convertToViewportPoint(r[2], r[3]);
  return [a, b, c, d];
}
