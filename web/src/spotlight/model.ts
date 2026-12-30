// What the box that finds everything shows: /api/spotlight's two answers (names at once; what's in the files a moment
// later, by its words and then by meaning) as one list, best group first. What was opened from it comes first next time.
import {useEffect, useMemo, useState} from 'react';
import {get} from '../api';
import type {LineIcon} from '../shell/icons';

export interface Item {
  key: string;
  kind: 'answer' | 'page' | 'action' | 'setting' | 'person' | 'thing' | 'file' | 'collection' | 'home' | 'tag' | 'workflow' | 'dataset' | 'day' | 'entry' | 'clip' | 'note' | 'claim' | 'todo' | 'date' | 'contact' | 'mail' | 'folder' | 'ask' | 'agent' | 'search';
  group: string;
  title: string;
  detail?: string;
  icon?: LineIcon;
  href: string;
  score?: number;
  /** What's copied (or typed for you) when it's picked. */
  text?: string | null;
  about?: string;
  can?: string[];
  image?: string | null;
  snippet?: {t: string; hit?: boolean}[] | null;
  speaker?: string | null;
  at?: number | null;
  dated?: number | null;
  people?: string[];
  id?: number | string;
  picture?: boolean;
  cut?: boolean;
}
export interface Group {name: string; items: Item[]}

const RECENT = 'fusion.spotlight.recent';
/** Kinds that aren't remembered: what's copied or typed stays out of the browser's own storage. */
const PASSING = ['answer', 'clip', 'entry', 'ask', 'agent', 'search'];

export function recent(): Item[] {
  try {
    let v = JSON.parse(localStorage.getItem(RECENT) || '[]');
    return Array.isArray(v) ? v.filter(i => i && typeof i.key === 'string' && typeof i.title === 'string' && typeof i.href === 'string') : [];
  } catch {
    return [];
  }
}

export function remember(i: Item) {
  if (PASSING.includes(i.kind)) {
    return;
  }
  let {key, kind, title, detail, icon, href, about} = i;
  try {
    localStorage.setItem(RECENT, JSON.stringify([{key, kind, group: 'Lately', title, detail, icon, href, about}, ...recent().filter(r => r.key !== key)].slice(0, 30)));
  } catch { /* private browsing: not remembered */ }
}

/** Both answers as one list: a thing found twice is shown once, with what each knows of it. */
export function together(lists: (Item[] | undefined)[], lately: Item[]): Item[] {
  let by = new Map<string, Item>();
  for (let i of lists.flatMap(l => l || [])) {
    let had = by.get(i.key);
    by.set(i.key, had ? {...had, ...i, group: had.group, score: Math.max(had.score || 0, i.score || 0)} : i);
  }
  let place = new Map(lately.map((r, n) => [r.key, n]));
  // (a little: what was opened lately wins between two that fit alike, never over a name typed whole)
  return [...by.values()].map(i => (place.has(i.key) && (i.score || 0) < 100 ? {...i, score: Math.min(99, (i.score || 0) + 8 - Math.min(6, place.get(i.key)!))} : i));
}

/** In groups, the one with the best match first, the best first in each. */
export function grouped(items: Item[], most = 8): Group[] {
  let by = new Map<string, Item[]>();
  for (let i of items) {
    by.set(i.group, [...(by.get(i.group) || []), i]);
  }
  return [...by].map(([name, l]) => ({name, items: l.sort((a, b) => (b.score || 0) - (a.score || 0)).slice(0, most)}))
    .sort((a, b) => (b.items[0].score || 0) - (a.items[0].score || 0));
}

export const today = () => {
  let d = new Date();
  return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`;
};

interface Answer {q: string; items: Item[]; more?: Item[]; total?: number; meaning?: string; gone?: boolean}

/** This page, to the server: it looks for the last thing each one typed, not for all that was typed on the way. */
const ME = Math.random().toString(36).slice(2);
/** Whether searching by meaning is set up here; until the first answer, it may be. */
let meaning = true;

/** What's found for `q`, better a moment after the last key; `busy` until the last of it is in. */
export function useSpotlight(q: string) {
  // "@anna" is what it is everywhere else: the thing with that name
  let at = q.trimStart().startsWith('@');
  let text = (at ? q.trimStart().slice(1) : q).trim();
  let [names, setNames] = useState<Answer | null>(null);
  let [files, setFiles] = useState<Answer | null>(null);
  let [error, setError] = useState('');
  let [busy, setBusy] = useState(false);
  useEffect(() => {
    let ctl = new AbortController();
    let ask = (more: string) => get<Answer>(`/api/spotlight?q=${encodeURIComponent(text)}&today=${today()}${more}`, ctl.signal);
    let live = <T,>(f: (v: T) => void) => (v: T) => {
      if (!ctl.signal.aborted) {
        f(v);
      }
    };
    setBusy(true);
    let first = setTimeout(() => ask(at ? '&for=mention' : '').then(live(a => {
      setNames(a);
      setError('');
      if (text.length < 2) {
        setFiles(null);
        setBusy(false);
      }
    }), live((e: any) => {
      setError(e?.message || String(e));
      setBusy(false);
    })), 30);
    let timers = [first];
    if (text.length >= 2) {
      let done = () => !ctl.signal.aborted && setBusy(false);
      // by their words first, then by meaning too (when that's set up: else the first answer is all of it)
      timers.push(setTimeout(() => ask(`&part=files&by=words&who=${ME}`).then(live(a => !a.gone && setFiles(a)), () => {}).then(() => {
        if (!meaning || ctl.signal.aborted) {
          return;
        }
        return ask(`&part=files&who=${ME}`).then(live(a => {
          if (!a.gone) {
            meaning = a.meaning === 'used' || a.meaning === 'failed';
            setFiles(a);
          }
        }), () => {});
      }).finally(done), 140));
    }
    return () => {
      timers.forEach(clearTimeout);
      ctl.abort();
    };
  }, [text, at]);
  let groups = useMemo(() => {
    let lately = recent();
    if (!text) {
      let had = lately.slice(0, 7);
      let keys = new Set(had.map(i => i.key));
      return [...(had.length ? [{name: 'Lately', items: had}] : []), ...grouped((names?.q === '' ? names.items : []).filter(i => !keys.has(i.key)), 5)];
    }
    // (while the next answer comes, the one before stays, as long as what's typed goes on from it)
    let fits = (a: Answer | null) => (a && (a.q === text || (a.q && text.startsWith(a.q)) || a.q.startsWith(text)) ? a : null);
    let n = fits(names);
    let out = grouped(together([n?.items, fits(files)?.items], lately));
    return n?.more?.length ? [...out, {name: 'More', items: n.more}] : out;
  }, [text, names, files]);
  return {groups, busy, error, total: files?.q === text ? files.total : undefined};
}
