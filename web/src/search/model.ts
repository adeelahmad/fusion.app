// The search engine's shapes (ADR-141, /api/search/…) and the results page's address: what's in it is what's asked.
import {useEffect, useState} from 'react';
import {get, qs} from '../api';
import {clock, date, duration, language, plural, size} from '../format';
import type {LineIcon} from '../shell/icons';

export interface Part {t: string; hit: boolean}
export interface Snippet {parts: Part[]; t0?: number | null; line?: number | null; page?: number | null; speaker?: string; label?: string; source?: string}
export interface Card {
  /** `m12` (a recording) or `x12` (any other file). */
  ref: string;
  type: 'recording' | 'video' | 'clip' | 'picture' | 'document' | 'page' | 'email'
    /** What a collection can hold beside files (ADR-175). */ | 'collection' | 'person' | 'topic' | 'group' | 'dataset' | 'workflow';
  kind?: string;
  title: string; name: string; path: string; href: string;
  /** When it came in (asked for with sort=added). */ added?: number | null;
  dated: number | null; duration: number | null; size: number | null; language: string; status?: string;
  people: {name: string; how: string}[];
  /** The owner's homes, collections and tags it's in. */
  labels?: {kind: 'home' | 'collection' | 'tag'; name: string; href: string}[];
  snippets: Snippet[];
  image: string | null;
  by?: ('words' | 'meaning')[];
  moment?: {t0: number | null; page: number | null};
  resource?: string;
  description?: string; author?: string; url?: string; site?: string | null;
  pages?: number | null; width?: number | null; height?: number | null;
  email?: {from: any; to: any; subject: string | null; attachments: number};
}
export interface Found {
  q: string; tab: string; tabs: {id: string; label: string; count: number}[];
  total: number; page: number; per: number; more: boolean; sort: string;
  results: Card[];
  people: {name: string; href: string; recordings: number; files: number; search: string}[];
  things: {name: string; type: string; description: string | null; href: string}[];
  chips: {param?: string; label?: string; text?: string; without?: string; /** The order that stays when it goes. */ sort?: string}[];
  /** Plain words, as the operators they were read as. */ read?: string;
  words: string[]; dropped: string[]; /** No file has every word: these have some. */ any?: boolean; variants: string[]; warning: string;
  meaning: {state: string; problem: string; /** Nothing found is surely about it: these are only the closest. */ closest?: boolean};
  seconds: number;
}
export interface Choice {id: string; label: string; params?: string[]; set?: Record<string, string>}
export interface Tool {param: string; label: string; choices?: Choice[]; complete?: string}
export interface Field {param: string; label: string; example?: string; choices?: Choice[]; complete?: string}
export interface Language {
  tabs: {id: string; label: string}[];
  operators: {name: string; example: string; about: string; group: string}[];
  tools: Tool[];
  advanced: Field[];
}
export interface Suggestion {kind: 'value' | 'operator' | 'recent' | 'person' | 'collection' | 'title'; text: string; q: string; about: string}

let spoken: Promise<Language> | null = null;
/** What the search understands (asked for once). */
export function useLanguage(): Language | null {
  let [l, setL] = useState<Language | null>(null);
  useEffect(() => {
    let live = true;
    spoken ??= get<Language>('/api/search/language');
    spoken.then(x => live && setL(x), () => {
      spoken = null;
    });
    return () => {
      live = false;
    };
  }, []);
  return l;
}

/** The tools' parameters in the page's address, as the API takes them. */
export const NARROW = ['when', 'from', 'to', 'type', 'filetype', 'person', 'folder', 'site', 'lang', 'collection', 'tag', 'min', 'max', 'exact'];

export function askedOf(params: URLSearchParams): Record<string, string> {
  let out: Record<string, string> = {};
  for (let k of ['q', 'tab', 'sort', 'by', ...NARROW]) {
    let v = params.get(k);
    if (v) {
      out[k] = v;
    }
  }
  return out;
}

export function findHref(q: string, more: Record<string, string> = {}) {
  return `/find${qs({q: q.trim(), ...more})}`;
}

const WHEN_DAYS: Record<string, number> = {hour: 1, day: 1, week: 7, month: 31, year: 366};
/** This search written as one line of operators (for a collection's rules, or to keep). */
export function asOneLine(a: Record<string, string>): string {
  let quote = (v: string) => (/\s/.test(v) ? `"${v.replace(/"/g, '')}"` : v);
  let out = [a.q || ''];
  let day = (n: number) => new Date(Date.now() - n * 86_400_000).toISOString().slice(0, 10);
  if (a.when && WHEN_DAYS[a.when]) {
    out.push(`after:${day(WHEN_DAYS[a.when])}`);
  }
  for (let [k, op] of [['from', 'after'], ['to', 'before'], ['type', 'type'], ['filetype', 'filetype'], ['person', 'person'], ['folder', 'folder'],
    ['site', 'site'], ['lang', 'lang'], ['collection', 'in'], ['tag', 'tag']]) {
    if (a[k]) {
      out.push(`${op}:${quote(a[k])}`);
    }
  }
  if (a.min) {
    out.push(`duration>=${a.min}m`);
  }
  if (a.max) {
    out.push(`duration<=${a.max}m`);
  }
  return out.filter(Boolean).join(' ').trim();
}

export const TYPE: Record<Card['type'], {label: string; icon: LineIcon}> = {
  recording: {label: 'Recording', icon: 'mic'}, video: {label: 'Video', icon: 'video'}, clip: {label: 'Clip', icon: 'clip'}, picture: {label: 'Picture', icon: 'picture'},
  document: {label: 'Document', icon: 'doc'}, page: {label: 'Web page', icon: 'web'}, email: {label: 'Email', icon: 'mail'},
  collection: {label: 'Collection', icon: 'folder'}, person: {label: 'Person', icon: 'people'}, topic: {label: 'Topic', icon: 'tag'},
  group: {label: 'Group', icon: 'tag'}, dataset: {label: 'Dataset', icon: 'data'}, workflow: {label: 'Workflow', icon: 'automate'}
};

/** The recording's number, for a card that has a player and a transcript. */
export const mediaId = (c: {ref: string}): number | null => (c.ref.startsWith('m') ? Number(c.ref.slice(1)) : null);

/** A person in an email's header, however it was read. */
function who(v: any): string {
  let one = Array.isArray(v) ? v[0] : v;
  return !one ? '' : typeof one === 'string' ? one.replace(/\s*<[^>]*>/, '').replace(/"/g, '') || one : one.name || one.email || one.address || '';
}

const names = (l: string[]) => (l.length > 2 ? `${l.slice(0, 2).join(', ')} and ${l.length - 2} more` : l.join(' and '));

/** The line under a title: what it is, when, how long, in what language, who. */
export function metaOf(c: Card, type = true): string {
  let people = c.people.filter(p => p.how === 'voice').map(p => p.name);
  let bits: (string | null | undefined | false)[] = [
    type && (c.type === 'email' && who(c.email?.from) ? `Email from ${who(c.email?.from)}` : TYPE[c.type]?.label),
    c.dated ? date(c.dated) : '',
    c.duration ? clock(c.duration) : '',
    c.pages ? plural(c.pages, 'page') : '',
    c.type === 'picture' && c.width && c.height ? `${c.width} × ${c.height}` : '',
    c.language && c.type !== 'picture' ? language(c.language) : '',
    c.type === 'page' ? c.site : '',
    people.length ? names(people) : '',
    c.email?.attachments ? plural(c.email.attachments, 'attachment') : '',
    c.type === 'document' ? c.author : '',
    c.type === 'picture' && c.size ? size(c.size) : ''
  ];
  return bits.filter(Boolean).join(', ');
}

/** Where a passage opens: at its moment, its page, or the words found. */
export function hrefAt(c: Card, s?: Snippet, q = ''): string {
  let at: Record<string, string> = {};
  let t = s?.t0 ?? (s ? null : c.moment?.t0);
  if (t != null) {
    at.t = String(Math.floor(t));
  }
  let hit = s?.parts.find(p => p.hit)?.t || q;
  if (hit && c.type !== 'picture') {
    at.q = hit;
  }
  return c.href + qs(at);
}

export const lengthOf = (c: Card) => (c.duration ? duration(c.duration) : '');
