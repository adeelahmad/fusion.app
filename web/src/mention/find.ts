// What @ finds: everything with a page of its own, through the search Cmd+K uses (GET /api/spotlight). By name first, all
// from this computer's lists, so it answers as you type; then the files with those words in them.
import {get} from '../api';
import type {LineIcon} from '../shell/icons';
import {grouped, Item, recent, together, today} from '../spotlight/model';
import {pageOf, refOf} from './refs';

export interface Found {
  ref: string;
  kind: string;
  group: string;
  name: string;
  detail: string;
  icon: LineIcon;
  /** Its page as a link says it: a person's by name, with the ref after it. */
  href: string;
  /** Its page by number, which stays when it's renamed. */
  path: string;
}

const KINDS = ['person', 'thing', 'file', 'collection', 'home', 'tag', 'workflow', 'dataset', 'day', 'note', 'todo', 'date', 'contact', 'mail', 'folder', 'chat'];
/** A to-do or a subject can be a paragraph: a link says how it starts. */
const LONGEST = 60;

function found(i: Item): Found | null {
  if (!KINDS.includes(i.kind) || !i.title) {
    return null;
  }
  let ref = i.kind === 'person' ? (i.id ? `v${i.id}` : null) : refOf(i.href);
  if (!ref) {
    return null;
  }
  let of = i.kind === 'file' ? i.title.replace(/\.[A-Za-z0-9]{1,5}$/, '') : i.title;
  // (a page of notes opens as one, whatever it's the notes of)
  let path = i.kind === 'note' ? i.href.replace(/\?.*$/, '') : pageOf(ref) || i.href;
  return {
    ref, kind: i.kind, group: i.group, name: of.length > LONGEST ? `${of.slice(0, LONGEST).trimEnd()}…` : of, detail: i.detail || '', icon: i.icon || 'doc',
    href: i.kind === 'person' ? `${i.href}#ref=${ref}` : path, path
  };
}

interface Answer {items: Item[]; gone?: boolean}
const ME = `at${Math.random().toString(36).slice(2)}`;

/** By name, and with nothing typed what was opened lately. */
export async function byName(q: string, signal?: AbortSignal): Promise<Item[]> {
  let a = await get<Answer>(`/api/spotlight?q=${encodeURIComponent(q.trim())}&for=mention&today=${today()}`, signal);
  if (q.trim()) {
    return a.items;
  }
  let lately = recent().filter(i => KINDS.includes(i.kind) && i.kind !== 'person').slice(0, 6);
  return [...lately.map((i, n) => ({...i, group: 'Lately', score: 90 - n})), ...a.items.filter(i => !lately.some(l => l.key === i.key))];
}

/** The files, and pages of notes, with those words in them. */
export async function inFiles(q: string, signal?: AbortSignal): Promise<Item[]> {
  if (q.trim().length < 2) {
    return [];
  }
  let a = await get<Answer>(`/api/spotlight?q=${encodeURIComponent(q.trim())}&part=files&by=words&who=${ME}`, signal);
  return a.gone ? [] : a.items;
}

export interface FoundGroup {name: string; items: Found[]}

/** Both, in groups, the best first; a thing found twice once. */
export function inGroups(lists: (Item[] | undefined)[], each = 5): FoundGroup[] {
  let seen = new Set<string>();
  return grouped(together(lists, recent()), 40).map(g => ({
    name: g.name,
    items: g.items.map(found).filter((f): f is Found => !!f && !seen.has(f.kind + f.ref) && !!seen.add(f.kind + f.ref)).slice(0, each)
  })).filter(g => g.items.length);
}
