// Documents about people (ADR-148): what the API says of one, and the few things done with it everywhere it shows
// (its person's page, Documents, To review): file it, leave it out, look at a hidden number.
import {useEffect, useRef, useState, useSyncExternalStore} from 'react';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {get, post, put, qs, useApi} from '../api';
import {useEvents} from '../events';
import {addFiles} from '../capture/add';
import {plural} from '../format';
import {countsChanged} from '../shell/counts';

export interface Field {id?: number; key: string | null; label: string; kind: 'text' | 'date' | 'id'; value: string | null; hidden: boolean; sure?: boolean; by?: string}
export interface Paper {
  id: number; ref: string; name: string | null; kind: string; mime: string | null; state: 'filed' | 'waiting' | 'no' | '';
  section: string; section_name: string; type: string; type_name: string | null; title: string | null; own_title: string | null;
  note: string | null; people: string[]; unknown?: string[]; fields: Field[]; why: string | null; expires: string | null; days_left: number | null;
  status: 'expired' | 'soon' | 'good' | ''; due: boolean; old: boolean; old_set: boolean;
  replaced_by: {ref: string; title: string} | null; replaces: {ref: string; title: string} | null;
}
export interface Section {id: string; name: string; count: number; own?: boolean}
export interface Papers {items: Paper[]; sections: Section[]; filed: number; waiting: number; due: number; today: string}
export interface OnePaper extends Paper {
  sections: {id: string; name: string}[];
  types: {id: string; name: string; section: string; fields: {key: string; label: string; kind: Field['kind']; hidden: boolean}[]}[];
}

export const oops = (e: any) => {
  ToastQueue.negative(String(e?.message || e), {timeout: 6000});
};

/** Read again when any document changes, wherever it was changed. */
export function usePapers(params: Record<string, string | null | undefined> | null) {
  let res = useApi<Papers>(params ? `/api/papers${qs(params)}` : null);
  useEvents(ev => {
    if (ev?.type === 'papers') {
      res.reload();
    }
  });
  return res;
}

export const dayOf = (d: string) => new Date(`${d}T12:00:00`);
export const longDay = (d: string) => dayOf(d).toLocaleDateString('en-GB', {day: 'numeric', month: 'short', year: 'numeric'});

/** "Expires in 40 days", "Expired 3 months ago"; nothing for one without a last day. */
export function expiry(p: {expires: string | null; days_left: number | null}): string {
  let n = p.days_left;
  if (!p.expires || n == null) {
    return '';
  }
  let far = (d: number) => (d < 60 ? plural(d, 'day') : d < 700 ? plural(Math.round(d / 30.4), 'month') : '');
  return n === 0 ? 'Expires today' : n < 0 ? `Expired ${far(-n) ? `${far(-n)} ago` : longDay(p.expires)}` : n <= 400 ? `Expires in ${far(n)}` : `Expires ${longDay(p.expires)}`;
}
export const toneOf = (p: Paper): 'good' | 'wait' | 'bad' | 'off' => (p.old ? 'off' : p.status === 'expired' ? 'bad' : p.status === 'soon' ? 'wait' : 'off');

/** Whose a suggestion would be: those Fusion knows, else the name written on it. */
export function whose(p: Paper): string[] {
  if (p.people.length) {
    return p.people;
  }
  let tidy = (n: string) => (n === n.toUpperCase() ? n.toLowerCase().replace(/(^|[\s'-])\p{L}/gu, c => c.toUpperCase()) : n);
  if (p.unknown?.length) {
    return p.unknown.map(tidy);
  }
  let on = p.fields.find(f => f.key === 'name' && f.value)?.value;
  if (!on) {
    return [];
  }
  // a lease names each tenant: "John Foo and Nora Bar" are two people
  let each = on.split(/\s*(?:,|&|;|\sand\s)\s*/).filter(Boolean);
  return (each.every(n => n.includes(' ')) ? each : [on]).map(tidy);
}

/** What a suggestion says, in a line: whose, where it goes, until when, and what it takes the place of. */
export function sayWaiting(p: Paper): string {
  let who = whose(p);
  return [who.length ? `${who.join(' and ')}${p.people.length ? '' : ' (new in People)'}` : 'Whose isn’t clear', p.section_name, expiry(p), p.replaces ? `takes the place of “${p.replaces.title}”` : ''].filter(Boolean).join(' · ');
}

const state = (p: Paper, to: string) => post(`/api/papers/${p.ref}/state`, {state: to});

/** A picture with no words on it is a photo (a headshot, a signature); the rest is worked out from what's read. */
export const sectionOf = (p: Paper & {read?: boolean}) => (!p.type && p.kind === 'image' && p.read === false ? 'photos' : undefined);

/** A suggestion filed as it stands; `person` is added when it was dropped on their page. */
export const file = (p: Paper, person?: string) => {
  let who = [...new Set([...(person ? [person] : []), ...whose(p)])];
  return p.state === 'waiting' && p.people.length && (!person || p.people.includes(person)) ? state(p, 'filed') : put(`/api/papers/${p.ref}`, {people: who, section: sectionOf(p)});
};
export const leave = (p: Paper) => state(p, 'no');
/** Waiting again, as it was before the answer. */
export const backTo = (p: Paper) => state(p, 'waiting');

export function told(text: string, undo?: () => Promise<unknown>) {
  countsChanged();
  ToastQueue.positive(text, undo ? {timeout: 7000, actionLabel: 'Undo', shouldCloseOnAction: true, onAction: () => {
    undo().then(countsChanged, oops);
  }} : {timeout: 4000});
}
export const filedAs = (p: Paper, who: string[]) => `Filed ${who.length ? `under ${who.join(' and ')}` : `in ${p.section_name || 'Documents'}`}${p.replaces ? `. “${p.replaces.title}” is marked as replaced` : ''}`;

/** Several at once: what couldn't be is said, the rest is filed, and Undo puts all of it back. */
export async function fileAll(ps: Paper[], person?: string) {
  let plain = ps.filter(p => p.state === 'waiting' && p.people.length && (!person || p.people.includes(person)));
  let named = ps.filter(p => !plain.includes(p) && (person || whose(p).length));
  let done: string[] = [];
  let failed = ps.length - plain.length - named.length;
  if (plain.length) {
    let r = await post<{done: string[]; failed: unknown[]}>('/api/papers/state', {ids: plain.map(p => p.ref), state: 'filed'});
    done.push(...r.done);
    failed += r.failed.length;
  }
  for (let p of named) {
    await file(p, person).then(() => done.push(p.ref), () => failed++);
  }
  told(`${plural(done.length, 'document')} filed${failed ? `. ${failed} still ${failed === 1 ? 'needs' : 'need'} you to say whose` : ''}`,
    done.length ? () => post('/api/papers/state', {ids: done, state: 'waiting'}) : undefined);
}

export const shown = (ref: string) => post<{values: Record<string, string>}>(`/api/papers/${ref}/show`).then(r => r.values);

// Files added on Documents or on a person's page: followed until Fusion has read them, so one it can't place itself
// isn't lost, and one dropped on a person's page is theirs. Kept while the app is open.
export interface Aim {name: string; person: string | null; at: number; item?: Paper & {read: boolean}}
let aims: Aim[] = [];
const watchers = new Set<() => void>();
const setAims = (a: Aim[]) => {
  aims = a;
  watchers.forEach(f => f());
};
export const drop = (a: Aim) => setAims(aims.filter(x => x !== a));

export function addFor(files: Iterable<File>, person: string | null) {
  return addFiles(files, name => setAims([...aims.filter(a => a.name !== name), {name, person, at: Date.now()}]));
}

const LONG = 4000;
/** The files added here that aren't filed or suggested yet, and for whom each was dropped. */
export function useAims(person: string | null, waiting: Paper[]) {
  let all = useSyncExternalStore(f => {
    watchers.add(f);
    return () => watchers.delete(f);
  }, () => aims);
  let mine = all.filter(a => a.person === person);
  let [, turn] = useState(0);
  let busy = useRef(false);
  let open = mine.filter(a => !waiting.some(p => p.name === a.name)).length > 0;
  useEffect(() => {
    if (!open) {
      return;
    }
    let look = async () => {
      if (busy.current) {
        return;
      }
      busy.current = true;
      for (let a of aims.filter(x => x.person === person && !waiting.some(p => p.name === x.name))) {
        try {
          let {item} = await get<{item: (Paper & {read: boolean}) | null}>(`/api/papers${qs({named: a.name})}`);
          a.item = item || undefined;
          // added here by hand, and Fusion knows what it is: it waits to be filed whoever it names, and still does tomorrow
          if (item?.read && item.type && !item.state) {
            await post('/api/papers/look', {id: item.ref, added: true});
          }
          if (item?.state === 'filed' || item?.state === 'no') {
            drop(a);
          }
        } catch { /* (asked again in a moment) */ }
      }
      busy.current = false;
      turn(n => n + 1);
    };
    void look();
    let t = setInterval(look, LONG);
    return () => clearInterval(t);
  }, [open, person, waiting.length, mine.length]);
  let left = mine.filter(a => !waiting.some(p => p.name === a.name));
  let read = (a: Aim) => !!a.item && (a.item.read || Date.now() - a.at > 45000);
  return {
    /** Dropped here, for a waiting suggestion of the same name. */
    of: (p: Paper) => mine.find(a => a.name === p.name),
    reading: left.filter(a => !read(a)),
    unsure: left.filter(read)
  };
}
