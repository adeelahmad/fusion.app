// Where every day and every photo of the page goes, worked out from how many there are on each day: the page has its
// whole length before a single photo is read, so the slider and the scroll bar are right from the start.
import type {Day} from './model';

export const GAP = 4;
const HEAD = 44;
const AFTER = 20;

export interface Section {day: number; count: number; /** Its first photo, in the whole list. */ start: number; /** Its first column. */ col: number}
/** One day of any size, or several small days side by side. */
export interface Band {top: number; height: number; rows: number; sections: Section[]}
export interface Layout {cols: number; tile: number; head: number; height: number; bands: Band[]}

/** `months`: a heading a month instead of a day. */
export function layout(days: Day[], width: number, want: number, months: boolean): Layout {
  let cols = Math.max(3, Math.round((width + GAP) / (want + GAP)));
  let tile = Math.max(1, (width - (cols - 1) * GAP) / cols);
  let bands: Band[] = [];
  let top = 0;
  let start = 0;
  let row: Section[] = [];
  let used = 0;
  let put = (sections: Section[], count: number) => {
    let rows = Math.ceil(count / cols);
    let head = sections[0].day ? HEAD : 0;
    let height = head + rows * (tile + GAP) + AFTER;
    bands.push({top, height, rows, sections});
    top += height;
  };
  let flush = () => {
    if (row.length) {
      put(row, 1);
      row = [];
      used = 0;
    }
  };
  let all = months ? byMonth(days) : days;
  // (a heading needs about 120 pixels, so a day takes at least that much of a row)
  let least = Math.max(1, Math.ceil(120 / (tile + GAP)));
  for (let [day, count] of all) {
    let takes = Math.max(count, least);
    if (count > cols || takes > cols) {
      flush();
      put([{day, count, start, col: 0}], count);
    } else {
      if (used + takes > cols) {
        flush();
      }
      row.push({day, count, start, col: used});
      used += takes;
    }
    start += count;
  }
  flush();
  return {cols, tile, head: HEAD, height: top, bands};
}

function byMonth(days: Day[]): Day[] {
  let out: Day[] = [];
  for (let [day, count] of days) {
    let month = Math.floor(day / 100) * 100 + 1;
    let last = out[out.length - 1];
    if (last && last[0] === month) {
      last[1] += count;
    } else {
      out.push([month, count]);
    }
  }
  return out;
}

/** The band at a height (the last that starts above it). */
export function bandAt(l: Layout, y: number): number {
  let lo = 0;
  let hi = l.bands.length - 1;
  while (lo < hi) {
    let mid = (lo + hi + 1) >> 1;
    if (l.bands[mid].top <= y) {
      lo = mid;
    } else {
      hi = mid - 1;
    }
  }
  return lo;
}

/** Where a photo is: from the top of the page, in pixels. */
export function placeOf(l: Layout, i: number): {top: number; left: number; band: Band; section: Section} | null {
  let lo = 0;
  let hi = l.bands.length - 1;
  while (lo < hi) {
    let mid = (lo + hi + 1) >> 1;
    if (l.bands[mid].sections[0].start <= i) {
      lo = mid;
    } else {
      hi = mid - 1;
    }
  }
  let band = l.bands[lo];
  let section = band && [...band.sections].reverse().find(s => s.start <= i);
  if (!band || !section || i >= section.start + section.count) {
    return null;
  }
  let n = section.col + i - section.start;
  let head = section.day ? l.head : 0;
  return {top: band.top + head + Math.floor(n / l.cols) * (l.tile + GAP), left: (n % l.cols) * (l.tile + GAP), band, section};
}
