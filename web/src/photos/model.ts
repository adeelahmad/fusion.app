// The Photos page's photos (ADR-195, /api/gallery): how many there are on each day comes first, so the whole page has
// its right length at once, and the photos themselves come a few hundred at a time as they scroll into sight.
import {useCallback, useEffect, useMemo, useRef, useState} from 'react';
import {get, post, qs} from '../api';
import {useEvents} from '../events';
import type {Card} from '../search/model';

export interface Photo {
  /** `x12` (a picture) or `m3` (a video). */ r: string;
  /** When it was taken, as local digits: 20240712153000. */ t: number;
  /** Its name. */ n: string;
  /** Changes when the file or how it's shown does. */ z: string;
  /** Seconds, for a video. */ v?: number;
  w?: number; h?: number;
  /** A favourite. */ s?: 1;
  /** Put away. */ a?: 1;
  /** It moves (a Live Photo): the video that goes with it. */ l?: string;
}
export type Day = [day: number, count: number];
export interface Group {name: string; count: number; cover: Photo; key?: string; id?: number; face?: string | null}
export interface Explore {people: Group[]; places: Group[]; albums: Group[]; starred: number; videos: number; screenshots: number; archived: number}
export interface Memory {ago: number; day: number; count: number; cover: Photo}

/** What's looked at: the page's address says it (`?person=John`). */
export interface Choice {only?: string; person?: string; place?: string; album?: string; day?: string; q?: string}

const PAGE = 300;

/** The address part that asks for a choice. */
export function asked(c: Choice): string {
  let day = c.day || '';
  return qs({
    kind: ['photo', 'video', 'screenshot'].includes(c.only || '') ? c.only : '',
    starred: c.only === 'starred' ? 1 : '', archived: c.only === 'archived' ? 1 : '',
    person: c.person, place: c.place, album: c.album, from: day, to: day
  });
}

export interface Photos {
  days: Day[]; total: number; photos: number; videos: number;
  /** There's at least one photo in Fusion, whatever is looked at. */ any: boolean;
  loading: boolean; error: any;
  get: (i: number) => Photo | undefined;
  /** These are about to be seen. */ need: (from: number, to: number) => void;
  /** All of these, asked for if they aren't here yet. */ range: (from: number, to: number) => Promise<Photo[]>;
  /** One of them changed here (a favourite, an edit). */ change: (r: string, how: Partial<Photo>) => void;
  /** Where one is in the list. */ find: (r: string) => Promise<number>;
  reload: () => void;
}

const nothing = {days: [] as Day[], photos: 0, videos: 0, any: false};

const itemsOf = (ask: string, n: number) => `/api/gallery/items${ask}${ask ? '&' : '?'}offset=${n * PAGE}&limit=${PAGE}`;

/** The photos of a choice, by day. */
export function usePhotos(choice: Choice): Photos {
  let ask = asked(choice);
  let q = choice.q?.trim() || '';
  let key = ask + '\n' + q;
  let [head, setHead] = useState<{key: string; days: Day[]; photos: number; videos: number; any: boolean} | null>(null);
  let [error, setError] = useState<any>(null);
  let [, draw] = useState(0);
  let [tick, setTick] = useState(0);
  let pages = useRef(new Map<number, Photo[]>());
  let asking = useRef(new Map<number, Promise<Photo[]>>());
  let shown = useRef('');
  let sight = useRef<[number, number]>([0, 0]);

  useEffect(() => {
    let live = true;
    let clean = (now = new Map<number, Photo[]>()) => {
      pages.current = now;
      asking.current = new Map();
      shown.current = key;
    };
    let done = (h: typeof nothing) => {
      if (!live) {
        return;
      }
      // (the same days stay the same list, so nothing is laid out again)
      setHead(old => ({...h, key, days: old && old.key === key && JSON.stringify(old.days) === JSON.stringify(h.days) ? old.days : h.days}));
      setError(null);
      draw(n => n + 1);
    };
    let failed = (e: any) => live && setError(e);
    if (q) {
      // a search: the pictures it finds, best first, all in one go
      search(q).then(found => {
        if (live) {
          clean();
          pages.current.set(-1, found);
          done({days: found.length ? [[0, found.length]] : [], photos: found.length, videos: 0, any: true});
        }
      }, failed);
    } else {
      get<typeof nothing>(`/api/gallery${ask}`).then(async h => {
        // looked at again: what's in sight stays until its newer self is here
        let now = new Map<number, Photo[]>();
        if (live && shown.current === key) {
          let [from, to] = sight.current;
          let most = Math.floor(Math.max(0, h.photos + h.videos - 1) / PAGE);
          let ns = [];
          for (let n = Math.floor(from / PAGE); n <= Math.min(most, Math.floor(to / PAGE)); n++) {
            ns.push(n);
          }
          await Promise.all(ns.map(async n => now.set(n, (await get<{items: Photo[]}>(itemsOf(ask, n))).items)));
        }
        if (live) {
          clean(now);
          done(h);
        }
      }).catch(failed);
    }
    return () => {
      live = false;
    };
  }, [key, tick]);

  // new photos show by themselves: told of a change, and looked at again now and then
  let soon = useRef<ReturnType<typeof setTimeout> | null>(null);
  let again = useCallback(() => {
    soon.current ??= setTimeout(() => {
      soon.current = null;
      document.hidden || setTick(t => t + 1);
    }, 1500);
  }, []);
  useEvents(ev => (['gallery', 'files'].includes(ev.type) || (ev.type === 'resource.added' && ['image', 'video'].includes(ev.kind))) && again());
  useEffect(() => {
    let t = setInterval(again, 60_000);
    return () => clearInterval(t);
  }, [again]);

  let page = useCallback((n: number): Promise<Photo[]> => {
    let here = pages.current.get(n);
    if (here) {
      return Promise.resolve(here);
    }
    let on = asking.current.get(n);
    if (!on) {
      let mine = asking.current;
      on = get<{items: Photo[]}>(itemsOf(ask, n)).then(d => {
        if (mine === asking.current) {
          pages.current.set(n, d.items);
          mine.delete(n);
          draw(x => x + 1);
        }
        return d.items;
      });
      mine.set(n, on);
      on.catch(() => mine.delete(n));
    }
    return on;
  }, [ask]);

  return useMemo(() => {
    let ready = head?.key === key;
    let h = ready ? head! : nothing;
    let total = h.photos + h.videos;
    let at = (i: number) => (q ? pages.current.get(-1)?.[i] : pages.current.get(Math.floor(i / PAGE))?.[i % PAGE]);
    let range = async (from: number, to: number) => {
      if (q) {
        return (pages.current.get(-1) || []).slice(from, to + 1);
      }
      let wanted = [];
      for (let n = Math.floor(from / PAGE); n <= Math.floor(to / PAGE); n++) {
        wanted.push(page(n).then(list => list.slice(Math.max(0, from - n * PAGE), to - n * PAGE + 1)));
      }
      return (await Promise.all(wanted)).flat();
    };
    return {
      ...h, total, error, loading: !ready && !error, get: at, range,
      need: (from, to) => {
        sight.current = [Math.max(0, from), to];
        if (!q && ready && total) {
          range(Math.max(0, from), Math.min(total - 1, to)).catch(() => {});
        }
      },
      change: (r, how) => {
        pages.current.forEach((list, n) => {
          if (list.some(p => p.r === r)) {
            pages.current.set(n, list.map(p => (p.r === r ? {...p, ...how} : p)));
          }
        });
        draw(x => x + 1);
      },
      find: async r => {
        if (q) {
          return (pages.current.get(-1) || []).findIndex(p => p.r === r);
        }
        let d = await get<{at: number | null}>(`/api/gallery/items${ask}${ask ? '&' : '?'}limit=0&find=${r}`);
        return d.at ?? -1;
      },
      reload: () => setTick(t => t + 1)
    };
    // (pages change without the head doing so: `draw` renders again and the functions read them where they are)
  }, [head, key, error, page, ask, q]);
}

/** The pictures and videos a search finds, in its own order. */
async function search(q: string): Promise<Photo[]> {
  let refs: string[] = [];
  let found = await Promise.all(['pictures', 'videos'].map(tab =>
    get<{results: Card[]}>(`/api/search/all${qs({q, tab, per: 100})}`).catch(() => ({results: [] as Card[]}))));
  for (let list of found) {
    refs.push(...list.results.map(c => c.ref));
  }
  if (!refs.length) {
    return [];
  }
  return (await post<{items: Photo[]}>('/api/gallery/of', {refs})).items;
}

// ------------------------------------------------------------------------------------------------ one photo

export const small = (p: Photo, side: number) => `/api/gallery/small/${p.r}?side=${side}&v=${p.z}`;
export const isVideo = (p: Photo) => p.r[0] === 'm';
export const hrefOf = (p: Photo) => (isVideo(p) ? `/file/${p.r.slice(1)}` : `/resource/${p.r}`);
export const dayOf = (p: Photo) => Math.floor(p.t / 1_000_000);

/** Local digits as a date (its time zone is this computer's: the digits are what the camera's clock said). */
export function when(t: number): Date {
  let part = (div: number, by: number) => Math.floor(t / div) % by;
  return new Date(Math.floor(t / 1e10), part(1e8, 100) - 1, part(1e6, 100), part(1e4, 100), part(100, 100), t % 100);
}
export const dateOf = (day: number) => when(day * 1_000_000);

const THIS_YEAR = new Date().getFullYear();
/** `Today`, `Yesterday`, `Fri 12 July`, `Fri 12 July 2024`. */
export function dayName(day: number, short = false): string {
  if (!day) {
    return '';
  }
  let d = dateOf(day);
  let today = new Date();
  let ago = Math.round((new Date(today.getFullYear(), today.getMonth(), today.getDate()).getTime() - d.getTime()) / 86400000);
  if (ago === 0 || ago === 1) {
    return ago ? 'Yesterday' : 'Today';
  }
  let year = d.getFullYear() === THIS_YEAR ? undefined : 'numeric' as const;
  return d.toLocaleDateString(undefined, short ? {day: 'numeric', month: 'short', year} : {weekday: 'short', day: 'numeric', month: 'long', year});
}
export const monthName = (day: number) => dateOf(day).toLocaleDateString(undefined, {month: 'long', year: 'numeric'});

/** What a photo is called to someone who can't see it. */
export function spoken(p: Photo): string {
  let at = when(p.t).toLocaleString(undefined, {dateStyle: 'long', timeStyle: 'short'});
  return `${isVideo(p) ? 'Video' : 'Photo'}, ${at}${p.s ? ', favourite' : ''}`;
}

/** The same photo as a search result: what the panels about a file take. */
export function cardOf(p: Photo): Card {
  return {
    ref: p.r, type: isVideo(p) ? 'video' : 'picture', title: p.n.replace(/\.[^.]+$/, ''), name: p.n, path: '', href: hrefOf(p),
    dated: when(p.t).getTime() / 1000, duration: p.v ?? null, size: null, language: '', people: [], snippets: [],
    image: small(p, 640), width: p.w, height: p.h
  };
}
