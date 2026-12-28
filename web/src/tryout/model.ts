// "Try everything" (ADR-153): whether the invented family is there and open, and how each step was marked. One answer for
// the page and the bar that follows you through the app.
import {useEffect, useSyncExternalStore} from 'react';
import {get, post} from '../api';

export type Mark = 'works' | 'broken' | 'skipped' | '';
export interface Marked {mark: Mark; note: string; at: number}
export interface Trying {
  exists: boolean; id: string | null; name: string; open: boolean; started: number | null;
  brought: Partial<Record<'post' | 'note', {at: number; files: string[]}>>; marks: Record<string, Marked>;
}

let kept: Trying | null = null;
let asked = false;
let watchers = new Set<() => void>();
const set = (t: Trying | null) => {
  kept = t;
  watchers.forEach(f => f());
};
const load = () => get<Trying>('/api/try').then(set, () => {});

export function useTry() {
  let data = useSyncExternalStore(f => {
    watchers.add(f);
    return () => watchers.delete(f);
  }, () => kept);
  useEffect(() => {
    if (!asked) {
      asked = true;
      void load();
    }
  }, []);
  return {data, reload: load};
}

export async function mark(step: string, how: Mark, note = '') {
  let r = await post<{marks: Trying['marks']}>('/api/try/mark', {step, mark: how, note});
  if (kept) {
    set({...kept, marks: r.marks});
  }
}

/** Another namespace is opening: wait for the server to come back on it, then go to `to`. */
export async function opens(id: string, to: string) {
  document.body.setAttribute('data-switching', 'Fusion');
  let until = Date.now() + 90_000;
  while (Date.now() < until) {
    await new Promise(r => setTimeout(r, 700));
    try {
      let l = await get<{open: string}>('/api/namespaces');
      if (l.open === id) {
        window.location.assign(to);
        return;
      }
    } catch {
      // restarting: not answering for a moment
    }
  }
  document.body.removeAttribute('data-switching');
  throw new Error('Fusion didn’t open again within a minute and a half. Check that it’s running, then reload this page.');
}

const AT = 'fusion.try.step';
export const lastStep = () => {
  try {
    return localStorage.getItem(AT) || '';
  } catch {
    return '';
  }
};
export const keepStep = (id: string) => {
  try {
    localStorage.setItem(AT, id);
  } catch {
    // private mode: the first step without a mark is shown instead
  }
};
