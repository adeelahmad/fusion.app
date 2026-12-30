// The marks on the bar's buttons, three kinds that differ in colour, corner and shape: what waits for you (red, round,
// at the right), what waits for an agent (violet, square, at the left) and an agent at work (the icon in green with a dot
// that beats). The server says what's in each part of the app (GET /api/marks, rust/app/src/marks.rs), by the ids of places.ts.
import {ReactNode, useEffect, useSyncExternalStore} from 'react';
import {get} from '../api';
import {useEvents} from '../events';
import type {BarItem} from './bar';

export interface Wait {n: number; what: string; href: string}
export interface Marks {you: Wait[]; agent: Wait[]; working: string[]}
type Parts = Record<string, Marks>;

const NONE: Marks = {you: [], agent: [], working: []};
let parts: Parts = {};
let busy = false;
let again = false;
let at = 0;
const watchers = new Set<() => void>();

async function load() {
  if (busy) {
    again = true;
    return;
  }
  busy = true;
  at = Date.now();
  try {
    parts = (await get<{parts: Parts}>('/api/marks')).parts || {};
    watchers.forEach(f => f());
  } catch {
    // (what was known stays till the next look)
  }
  busy = false;
  if (again) {
    again = false;
    void load();
  }
}

/** What changes a number on the bar, of what the app tells its pages. */
const TELLS = new Set(['marks', 'job', 'notify', 'collections', 'approvals', 'papers', 'todos', 'homes', 'watch.done']);
const watch = (f: () => void) => {
  watchers.add(f);
  return () => {
    watchers.delete(f);
  };
};

/** Every part's marks, kept current: asked for on each page, when something is told, and every 4 s while an agent works. */
export function useParts(where: string): Parts {
  let now = useSyncExternalStore(watch, () => parts);
  let working = Object.values(now).some(m => m.working.length);
  useEffect(() => {
    void load();
  }, [where]);
  useEffect(() => {
    let look = () => document.visibilityState === 'visible' && void load();
    let t = setInterval(look, working ? 4000 : 20000);
    document.addEventListener('visibilitychange', look);
    return () => {
      clearInterval(t);
      document.removeEventListener('visibilitychange', look);
    };
  }, [working]);
  useEvents(ev => {
    if (TELLS.has(ev?.type) && (ev.type === 'marks' || Date.now() - at > 1500)) {
      void load();
    }
  });
  return now;
}

/** A button's marks: its part's; for a page put on the bar, what waits on that page. */
export function marksOf(all: Parts, i: Pick<BarItem, 'key' | 'href' | 'place'>): Marks {
  if (i.key.startsWith('/')) {
    let you = Object.values(all).flatMap(m => m.you).filter(w => w.href === i.href);
    return {...NONE, you};
  }
  return all[i.key] || NONE;
}

/** What's in the parts that have no button here, together (under All, or More on a phone). */
export function elsewhere(all: Parts, shown: string[]): Marks {
  let rest = Object.entries(all).filter(([id]) => !shown.includes(id)).map(([, m]) => m);
  return {you: rest.flatMap(m => m.you), agent: rest.flatMap(m => m.agent), working: [...new Set(rest.flatMap(m => m.working))]};
}

const sum = (w: Wait[]) => w.reduce((n, x) => n + x.n, 0);
const short = (n: number) => (n > 99 ? '99+' : String(n));

/** The marks in words, as they're read out and shown when the mouse rests on the button. */
export function wordsOf(m: Marks): string[] {
  let list = (w: Wait[]) => w.map(x => x.what).join(', ');
  let who = m.working.slice(0, 3).join(', ') + (m.working.length > 3 ? ` and ${m.working.length - 3} more` : '');
  return [m.you.length ? `Waiting for you: ${list(m.you)}` : '', m.agent.length ? `Waiting for an agent: ${list(m.agent)}` : '', who ? `At work here: ${who}` : ''].filter(Boolean);
}

/** An icon with its marks. */
export function Marked({icon, marks}: {icon: ReactNode; marks: Marks}) {
  let you = sum(marks.you);
  let agent = sum(marks.agent);
  return (
    <span className="fu-railicon" data-working={marks.working.length ? '' : undefined}>
      {icon}
      {you > 0 && <span className="fu-railcount" data-n={short(you)} aria-hidden />}
      {agent > 0 && <span className="fu-railcount" data-for="agent" data-n={short(agent)} aria-hidden />}
      {marks.working.length > 0 && <span className="fu-railwork" aria-hidden />}
    </span>
  );
}

/** The marks in words, for a screen reader and (over the whole button) for a mouse. */
export function MarkWords({marks}: {marks: Marks}) {
  let words = wordsOf(marks);
  return words.length ? <><span className="fu-sr-only">{`. ${words.join('. ')}`}</span><span className="fu-railtip" title={words.join('\n')} aria-hidden /></> : null;
}
