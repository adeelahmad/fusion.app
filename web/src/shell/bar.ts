// The bar down the left as this browser keeps it: which buttons are on it and in what order (Change the bar, from All,
// Settings › Looks or a right-click on the bar). Home, All, the assistant and Settings are always there. A place that a
// newer Fusion brings shows by itself, where it stands in places.ts, until it's taken off. On a phone the first three are tabs.
import {useSyncExternalStore} from 'react';
import {keep, kept} from '../kept';
import type {LineIcon} from './icons';
import {Feature, FEATURES, Place, TOP} from './places';

/** A button: a place, or a page a person put there. */
export interface BarItem {key: string; href: string; label: string; icon: LineIcon; place?: Place}
interface Choice {order: string[]; off: string[]; plain?: boolean}

/** The places that may be moved or taken off. */
export const MOVABLE = TOP.filter(p => p.id !== 'home' && p.id !== 'settings');
const NAME = 'bar';
const watchers = new Set<() => void>();

function read(): Choice {
  try {
    let v = JSON.parse(kept(NAME) || '{}');
    let words = (x: unknown) => (Array.isArray(x) ? x.filter((s): s is string => typeof s === 'string') : []);
    return {order: words(v?.order), off: words(v?.off), plain: v?.plain === true};
  } catch {
    return {order: [], off: []};
  }
}

/** A page's name on the bar: a place's first page goes by the place's (Notes, not All notes). */
export const nameOf = (f: Feature) => (f.href === f.place.href ? f.place.label : f.label);

function item(key: string): BarItem | null {
  let place = MOVABLE.find(p => p.id === key);
  if (place) {
    return {key, href: place.href, label: place.label, icon: place.icon, place};
  }
  let page = key.startsWith('/') ? FEATURES.find(f => f.href === key) : undefined;
  return page ? {key, href: page.href, label: nameOf(page), icon: page.icon || page.place.icon} : null;
}

/** What's on the bar for a choice: what was put in order, and each place it doesn't know after the one it follows. */
export function arranged({order, off}: Choice): BarItem[] {
  let keys = [...new Set(order)].filter(k => !off.includes(k) && item(k));
  MOVABLE.forEach((p, i) => {
    if (!keys.includes(p.id) && !off.includes(p.id)) {
      let before = MOVABLE.slice(0, i).reverse().find(x => keys.includes(x.id));
      keys.splice(before ? keys.indexOf(before.id) + 1 : 0, 0, p.id);
    }
  });
  return keys.map(k => item(k)!);
}

let now = arranged(read());
let plain = !!read().plain;
const changed = () => {
  now = arranged(read());
  plain = !!read().plain;
  watchers.forEach(f => f());
};
// (another tab changed it)
window.addEventListener('storage', e => {
  if (!e.key || e.key.endsWith(`.${NAME}`)) {
    changed();
  }
});

export function setBar(keys: string[]) {
  keep(NAME, JSON.stringify({...read(), order: keys, off: MOVABLE.map(p => p.id).filter(id => !keys.includes(id))}));
  changed();
}

/** Whether the buttons say what waits and where agents work. */
export function showMarks(on: boolean) {
  keep(NAME, JSON.stringify({...read(), plain: !on}));
  changed();
}

export function resetBar() {
  keep(NAME, '{}');
  changed();
}

const watch = (f: () => void) => {
  watchers.add(f);
  return () => {
    watchers.delete(f);
  };
};
export const useBar = () => useSyncExternalStore(watch, () => now);
export const useShowsMarks = () => !useSyncExternalStore(watch, () => plain);

/** Change the bar, opened from anywhere. */
let open = false;
const doors = new Set<() => void>();
export function changeBar(on = true) {
  open = on;
  doors.forEach(f => f());
}
export const useChangingBar = () => useSyncExternalStore(f => {
  doors.add(f);
  return () => {
    doors.delete(f);
  };
}, () => open);
