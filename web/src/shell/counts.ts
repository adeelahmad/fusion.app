// The numbers beside a place's sections ("Watched folders 3"): asked for when a place opens, kept while you're in the
// app, and asked for again when something says they changed. A number that can't be had isn't shown.
import {useEffect, useSyncExternalStore} from 'react';
import {get} from '../api';

type Counts = Record<string, number | string>;
let kept: Record<string, Counts> = {};
let asked: Record<string, number> = {};
const watchers = new Set<() => void>();
const FRESH = 20_000;

/** One answer's counts; nothing when it can't be had. */
async function from<T = any>(path: string, read: (d: T) => Counts): Promise<Counts> {
  try {
    return read(await get<T>(path));
  } catch {
    return {};
  }
}
const tabs = (base: string, names: Record<string, string>) => from(base, d => Object.fromEntries(d.tabs.filter((t: any) => names[t.id]).map((t: any) => [names[t.id], t.count])));

const LOAD: Record<string, () => Promise<Counts>[]> = {
  docs: () => [
    tabs('/api/search/all?every=1&per=1&quiet=1', {all: '/resources?tab=all', recordings: '/resources?tab=all&kind=audio', videos: '/resources?tab=all&kind=video', pictures: '/resources?tab=all&kind=image', email: '/resources?tab=all&kind=email'}),
    from('/api/search?per=1', d => ({'/search': d.total})),  // (the table's own: it leaves music and doubles out)
    from('/api/search/all?every=1&per=1&quiet=1&type=document', d => ({'/resources?tab=all&kind=document': d.total})),
    from('/api/search/all?every=1&per=1&quiet=1&filetype=pdf', d => ({'/resources?tab=all&kind=pdf': d.total})),
    from('/api/my-notes', d => ({'/notes': d.count})),
    from('/api/feeds', d => ({'/feeds': d.unread})),
    from('/api/search/all?every=1&per=1&quiet=1&type=page', d => ({'/resources?tab=all&kind=webpage': d.total})),
    from('/api/moments', d => ({'/clips': d.clips.length})),
    from('/api/homes', d => ({'/homes': d.homes.filter((h: any) => !h.archived).length})),
    from('/api/kinds', d => ({'/kinds': (d.classes || []).filter((c: any) => c.things > 0).length}))
  ],
  collections: () => [
    from('/api/collections', d => ({'/collections': (Array.isArray(d) ? d : d.collections || []).length}))
  ],
  notes: () => [
    from('/api/my-notes', d => ({'/notes': d.count})),
    from('/api/my-notes/trash', d => ({'/notes/trash': d.notes.length}))
  ],
  people: () => [
    from<{voices: {auto: number}[]}>('/api/voices', d => ({'/people': d.voices.filter(v => !v.auto).length, '/people?show=unnamed': d.voices.filter(v => v.auto).length})),
    from('/api/papers?state=waiting', d => ({'/papers': d.filed}))
  ],
  email: () => [
    from('/api/mail/boxes', d => ({'/inbox': d.unread.primary, '/inbox?view=drafts': d.drafts}))
  ],
  capture: () => [
    from('/api/watch', d => ({'/watch': d.folders.length})),
    from('/api/mail', d => ({'/capture/email': d.accounts.length})),
    from('/api/phones', d => ({'/capture/phone': d.phones.length})),
    from('/api/browsers', d => ({'/capture/browser': d.browsers.length})),
    from('/api/clips/settings', d => ({'/clipboard': d.paused ? 'Paused' : d.settings.on ? 'On' : 'Off'})),
    from('/api/capture', d => ({'/capture/screen': d.settings.on ? 'On' : 'Off'})),
    from('/api/dictionary?limit=1', d => ({'/dictionary': d.total}))
  ],
  teach: () => [
    from('/api/datasets', d => ({'/datasets': d.datasets.length})),
    from('/api/same', d => ({'/same': d.kinds.reduce((n: number, k: any) => n + (k.answers?.waiting || 0), 0)}))
  ],
  automate: () => [
    from('/api/flows', d => ({'/workflows': d.flows.length})),
    from('/api/approvals', d => ({'/approvals': d.pending}))
  ]
};

const tell = () => {
  watchers.forEach(f => f());
};

function load(place: string) {
  asked[place] = Date.now();
  for (let one of LOAD[place]?.() || []) {
    void one.then(c => {
      kept = {...kept, [place]: {...kept[place], ...c}};
      tell();
    });
  }
}

/** Something was added, named or taken away: the numbers are asked for again. */
export function countsChanged() {
  asked = {};
  tell();
}

const NONE: Counts = {};
export function useCounts(place: string, at: string): Counts {
  let counts = useSyncExternalStore(f => {
    watchers.add(f);
    return () => watchers.delete(f);
  }, () => kept[place] || NONE);
  let due = !(asked[place] > Date.now() - FRESH);
  useEffect(() => {
    if (due) {
      load(place);
    }
  }, [place, at, due]);
  return counts;
}
