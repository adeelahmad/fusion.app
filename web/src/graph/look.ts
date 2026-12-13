// How things look on the map and in its legend, as Fusion draws them: each type an outlined shape in its own colour
// round a pale tint of it; each kind of link its own line (a line, dots, dashes, two lines). One table for the map,
// the legend, the list and the pictures it exports.
export type ShapeName = 'circle' | 'square' | 'triangle' | 'diamond' | 'pentagon' | 'hexagon' | 'ring' | 'dot' | 'rect' | 'page' | 'plus';

export const SHAPE_CODE: Record<ShapeName, number> = {
  circle: 0, square: 1, triangle: 2, diamond: 3, pentagon: 4, hexagon: 5, ring: 6, dot: 7, rect: 8, page: 11, plus: 12
};

/** [light, dark] */
type Pair = [string, string];

export const TYPE_LOOK: Record<string, {shape: ShapeName; color: Pair}> = {
  Person: {shape: 'circle', color: ['#5A3FD6', '#A897FF']},
  Organization: {shape: 'square', color: ['#0A7D78', '#4FD1C9']},
  Location: {shape: 'triangle', color: ['#4F6B12', '#A6C95A']},
  Recording: {shape: 'hexagon', color: ['#B1246A', '#F27BB2']},
  Event: {shape: 'diamond', color: ['#9A4A00', '#F0A65A']},
  Date: {shape: 'page', color: ['#3A4A5E', '#9DB0C8']},
  Product: {shape: 'pentagon', color: ['#1D5FB4', '#7FB0F5']},
  Project: {shape: 'square', color: ['#6B3FA0', '#C9A2F2']},
  Concept: {shape: 'ring', color: ['#A1301D', '#FF8A75']},
  Other: {shape: 'plus', color: ['#505050', '#B4B4B4']}
};

export const TYPE_ORDER = ['Person', 'Organization', 'Location', 'Recording', 'Event', 'Date', 'Product', 'Project', 'Concept', 'Other'];

export function typeLook(type: string) {
  return TYPE_LOOK[type] || TYPE_LOOK.Other;
}

export function typeColor(type: string, dark: boolean) {
  return typeLook(type).color[dark ? 1 : 0];
}

/** The pale inside of a shape: its colour over the surface. */
export function tintOf(color: string, dark: boolean) {
  let h = color.replace('#', '');
  let v = parseInt(h, 16);
  let [r, g, b] = [(v >> 16) & 255, (v >> 8) & 255, v & 255];
  let [sr, sg, sb] = dark ? [31, 31, 31] : [255, 255, 255];
  let k = dark ? 0.3 : 0.15;
  let mix = (s: number, c: number) => Math.round(s + (c - s) * k);
  return `rgb(${mix(sr, r)}, ${mix(sg, g)}, ${mix(sb, b)})`;
}

export type LinkLookKey = 'said' | 'mentioned' | 'together' | 'details' | 'same';

/** pattern: 0 a line, 1 round dots, 2 dashes, 3 two lines */
export const LINK_LOOK: Record<LinkLookKey, {label: string; help: string; width: number; pattern: 0 | 1 | 2 | 3; color: Pair}> = {
  said: {label: 'Said to be linked', help: 'A link the recordings state: works at, is the parent of, lives in', width: 2, pattern: 0,
    color: ['#505050', '#B4B4B4']},
  mentioned: {label: 'Mentioned in', help: 'Who said it, or the recording it is said in', width: 1.2, pattern: 0, color: ['#8F8F8F', '#8C8C8C']},
  together: {label: 'Mentioned together', help: 'Said in the same breath, or people talking in the same recording', width: 2.4, pattern: 1,
    color: ['#6E6E6E', '#A0A0A0']},
  details: {label: 'Part of', help: 'From a recording’s details: where, about what, for whom', width: 4, pattern: 3, color: ['#8F8F8F', '#8C8C8C']},
  same: {label: 'Maybe the same', help: 'Two names that may be one thing: check them in Possible duplicates', width: 2, pattern: 2,
    color: ['#9A4A00', '#F0A65A']}
};

/** Which line a link gets, from its kind (and, for a stated link, its type). */
export function linkLookOf(kind: string | undefined, label?: string): LinkLookKey {
  if (kind === 'same') {
    return 'same';
  }
  if (kind === 'talk' || (kind === 'relation' && label === 'mentioned with')) {
    return 'together';
  }
  if (kind === 'meta') {
    return 'details';
  }
  if (kind === 'relation') {
    return 'said';
  }
  return 'mentioned';
}

/** An SVG of a type's shape (the legend's and the lists' icon). */
export function shapePath(shape: ShapeName, s: number): {d?: string; circle?: [number, number, number]} {
  let h = s / 2;
  let poly = (n: number, r: number, rot = -Math.PI / 2, dy = 0) => 'M' + Array.from({length: n}, (_, i) => {
    let a = rot + (i * 2 * Math.PI) / n;
    return `${(h + r * Math.cos(a)).toFixed(2)},${(h + dy + r * Math.sin(a)).toFixed(2)}`;
  }).join('L') + 'Z';
  let m = s * 0.12;
  switch (shape) {
    case 'circle':
      return {circle: [h, h, h - m]};
    case 'dot':
      return {circle: [h, h, h * 0.55]};
    case 'ring':
      return {d: `M${h},${m}a${h - m},${h - m} 0 1,0 0.01,0zM${h},${h * 0.55}a${h * 0.45},${h * 0.45} 0 1,0 0.01,0z`};
    case 'square':
      return {d: `M${m + 0.5},${m + 0.5}h${s - 2 * m - 1}v${s - 2 * m - 1}h${-(s - 2 * m - 1)}z`};
    case 'rect':
      return {d: `M${m * 0.5},${s * 0.25}h${s - m}v${s * 0.5}h${-(s - m)}z`};
    case 'triangle':
      return {d: poly(3, h * 0.98, -Math.PI / 2, h * 0.14)};
    case 'diamond':
      return {d: `M${h},${m * 0.6}L${s - m * 0.6},${h}L${h},${s - m * 0.6}L${m * 0.6},${h}Z`};
    case 'pentagon':
      return {d: poly(5, h * 0.92)};
    case 'hexagon':
      return {d: poly(6, h * 0.92, 0)};
    case 'page': {
      let x0 = s * 0.2;
      let x1 = s * 0.8;
      let y0 = m * 0.6;
      let y1 = s - m * 0.6;
      let c = s * 0.24;
      return {d: `M${x0},${y0}H${x1 - c}L${x1},${y0 + c}V${y1}H${x0}Z`};
    }
    case 'plus': {
      let a = s * 0.36;
      let b = s * 0.64;
      return {d: `M${a},${m}H${b}V${a}H${s - m}V${b}H${b}V${s - m}H${a}V${b}H${m}V${a}H${a}Z`};
    }
  }
}

/** One of a type, in words: Person, Place, Organisation, Occasion… */
export const TYPE_ONE: Record<string, string> = {
  Person: 'Person', Location: 'Place', Organization: 'Organisation', Event: 'Occasion', Date: 'Date', Product: 'Product',
  Project: 'Project', Concept: 'Idea', Other: 'Other', Recording: 'Recording'
};
