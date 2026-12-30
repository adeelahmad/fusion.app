// What a collection holds (ADR-175, /api/collections/{id}/things): anything, each with its kind, your columns and order.
import {ToastQueue} from '@react-spectrum/s2/Toast';
import type {FieldVal, Ref} from '../fields/fields';
import {date} from '../format';
import type {Clip} from './clips';
import type {Card} from '../search/model';

export type Kind = Card['type'];
/** The kinds, in the order pages show them, and what several of one are called. */
export const KINDS: [Kind, string][] = [['recording', 'Recordings'], ['video', 'Videos'], ['clip', 'Clips'], ['picture', 'Pictures'], ['document', 'Documents'], ['page', 'Web pages'],
  ['email', 'Emails'], ['collection', 'Collections'], ['person', 'People'], ['topic', 'Topics'], ['group', 'Groups'], ['dataset', 'Datasets'], ['workflow', 'Workflows']];
const MANY = Object.fromEntries(KINDS) as Record<Kind, string>;

export interface Thing extends Card {
  /** How it got in: `added` by hand, by a `rule`, or by a workflow (`flow:<id>`). */
  how: string;
  at: number | null;
  values: Record<string, any>;
  folder?: string;
  group?: string | null;
  /** A clip's recording and where it is in it. */
  clip?: Clip | null;
}
export interface Column {name: string; label: string; type: string; options: {choices?: string[]; kinds?: string[]; multiple?: boolean; default?: any}; help: string; from: 'own' | 'recordings' | 'imported'}
export type Show = 'list' | 'gallery' | 'table' | 'board';
export const SHOWS: [Show, string][] = [['list', 'List'], ['gallery', 'Gallery'], ['table', 'Table'], ['board', 'Board']];
export interface Filter {by: string; op: string; value?: string}
/** How a collection is shown: what a saved view keeps. */
export interface Look {show: Show; sort: string; dir: 'asc' | 'desc'; group: string; type: string; filter: Filter[]; hide: string[]}
export const PLAIN: Look = {show: 'list', sort: 'order', dir: 'asc', group: '', type: '', filter: [], hide: []};
export interface View {id: number; name: string; kind: Show; settings: Partial<Look>}
export interface Things {
  collection: {id: number; name: string};
  count: number; counts: Partial<Record<Kind, number>>; total: number; page: number; per: number; more: boolean;
  items: Thing[]; links: Record<string, Ref>; groups: {group: string | null; count: number}[];
  columns: Column[]; views: View[]; folders: boolean; arranged: boolean;
  rules: {any: boolean; files: boolean};
}

export const countWords = (counts: Partial<Record<Kind, number>> | undefined): string => KINDS.filter(([k]) => counts?.[k]).map(([k, many]) => {
  let n = counts![k]!;
  let word = n === 1 ? ONE[k] : many.toLowerCase();
  return `${n.toLocaleString()} ${word}`;
}).join(', ');
const ONE: Record<Kind, string> = {recording: 'recording', video: 'video', clip: 'clip', picture: 'picture', document: 'document', page: 'web page', email: 'email', collection: 'collection',
  person: 'person', topic: 'topic', group: 'group', dataset: 'dataset', workflow: 'workflow'};

/** What can be sorted by, beside the columns. */
export const SORTS: [string, string][] = [['order', 'My order'], ['title', 'Name'], ['type', 'Kind'], ['dated', 'Date'], ['added', 'When it was added'], ['duration', 'Length'], ['size', 'Size']];

/** A date's month as words: `2026-05` is May 2026. */
const monthWords = (v: string) => (/^\d{4}-\d{2}$/.test(v) ? new Date(`${v}-02T12:00:00`).toLocaleDateString(undefined, {month: 'long', year: 'numeric'}) : v);

export function groupWords(by: string, group: string | null | undefined, columns: Column[]): string {
  let c = columns.find(x => `field:${x.name}` === by);
  if (group == null) {
    return by === 'type' ? 'Other' : by === 'folder' ? 'No folder' : c ? `No ${c.label.toLowerCase()}` : 'No date';
  }
  return by === 'type' ? MANY[group as Kind] || group : by === 'dated' || by === 'added' || c?.type === 'date' ? monthWords(group)
    : c?.type === 'boolean' ? (group === 'true' ? 'Yes' : 'No') : group;
}

/** A column's value as words. */
export function valueWords(c: Column, v: any, links: Record<string, Ref> = {}): string {
  if (v == null || v === '') {
    return '';
  }
  if (c.type === 'boolean') {
    return v ? 'Yes' : 'No';
  }
  if (c.type === 'date') {
    let at = Date.parse(String(v).length === 10 ? `${v}T12:00:00` : String(v));
    return Number.isNaN(at) ? String(v) : date(at / 1000);
  }
  if (c.type === 'ref') {
    return (Array.isArray(v) ? v : [v]).map(r => links[r]?.name || r).join(', ');
  }
  return Array.isArray(v) ? v.join(', ') : typeof v === 'number' ? v.toLocaleString() : typeof v === 'object' ? JSON.stringify(v) : String(v);
}

/** A column's value as the field editor takes it. */
export const asField = (c: Column, v: any, links: Record<string, Ref> = {}): FieldVal =>
  ({id: 0, name: c.name, label: c.label, type: c.type, options: c.options, help: c.help, value: v ?? null, refs: (Array.isArray(v) ? v : []).map((r: string) => links[r]).filter(Boolean)});

/** Do it, and say what went wrong if it did. */
export async function attempt<T>(fn: () => Promise<T>, ok?: string): Promise<T | null> {
  try {
    let r = await fn();
    if (ok) {
      ToastQueue.positive(ok, {timeout: 3000});
    }
    return r;
  } catch (e: any) {
    ToastQueue.negative(e.message || String(e));
    return null;
  }
}
