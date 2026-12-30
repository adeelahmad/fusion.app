// Large files sent to Fusion in pieces (POST /api/import/upload): a dropped connection waits and goes on from there, and
// so does the same file chosen again after the page was closed. It goes on while you move around the app.
import {useSyncExternalStore} from 'react';
import {get} from '../api';

/** What the files are for: each page sees only its own. */
export type For = 'notes' | 'chats';
export interface Sending {id: number; what: For; file: File; sent: number; upload: string; state: 'waiting' | 'sending' | 'offline' | 'done' | 'failed'; error: string}

const PIECE = 3 << 20;
let list: Sending[] = [];
let going = false;
let next = 1;
const watchers = new Set<() => void>();
const set = (l: Sending[]) => {
  list = l;
  watchers.forEach(f => f());
};
const change = (id: number, to: Partial<Sending>) => set(list.map(s => (s.id === id ? {...s, ...to} : s)));
const here = (id: number) => list.some(s => s.id === id);

const watch = (f: () => void) => {
  watchers.add(f);
  return () => {
    watchers.delete(f);
  };
};

export const useSending = (what: For = 'notes') => useSyncExternalStore(watch, () => list).filter(s => s.what === what);

const rest = (ms: number) => new Promise(ok => setTimeout(ok, ms));

async function piece(f: File, at: number, body: Blob): Promise<{id: string; have: number}> {
  let q = new URLSearchParams({name: f.name, size: String(f.size), changed: String(f.lastModified), at: String(at)});
  let res = await fetch(`/api/import/upload?${q}`, {method: 'POST', headers: {'X-Fusion': '1', 'Content-Type': 'application/octet-stream'}, credentials: 'same-origin', body});
  let got = await res.json().catch(() => null);
  if (res.ok && got) {
    return got;
  }
  let e: any = new Error(got?.error || `Fusion answered ${res.status}.`);
  // (what's between the two gives up at times, a tunnel or a proxy: only Fusion's own no is final)
  e.final = res.status >= 400 && res.status < 500 && ![408, 425, 429].includes(res.status);
  throw e;
}

async function send(s: Sending) {
  // (nothing is sent the first time: Fusion says how much of it is there already)
  let at = 0;
  let asked = false;
  let wait = 1000;
  while (here(s.id)) {
    try {
      let got = await piece(s.file, at, asked ? s.file.slice(at, at + PIECE) : new Blob());
      asked = true;
      at = got.have;
      wait = 1000;
      change(s.id, {sent: at, upload: got.id, state: 'sending'});
      if (at >= s.file.size) {
        change(s.id, {state: 'done'});
        return;
      }
    } catch (e: any) {
      if (e.final || e.name === 'NotReadableError') {
        change(s.id, {state: 'failed', error: e.name === 'NotReadableError' ? 'The file can’t be read. Choose it again.' : e.message});
        if (e.message.startsWith('Sign in')) {
          void get('/api/import').catch(() => {});
        }
        return;
      }
      change(s.id, {state: 'offline'});
      asked = false;
      await rest(wait);
      wait = Math.min(wait * 2, 30_000);
    }
  }
}

async function run() {
  if (going) {
    return;
  }
  going = true;
  for (let s = list.find(x => x.state === 'waiting'); s; s = list.find(x => x.state === 'waiting')) {
    change(s.id, {state: 'sending'});
    await send(s);
  }
  going = false;
}

export function sendUp(files: File[], what: For = 'notes') {
  let same = (f: File) => list.some(s => s.what === what && s.file.name === f.name && s.file.size === f.size && s.state !== 'failed');
  set([...list.filter(s => s.what !== what || s.state !== 'failed'), ...files.filter(f => !same(f)).map(file => ({id: next++, what, file, sent: 0, upload: '', state: 'waiting' as const, error: ''}))]);
  void run();
}

export const dropSent = (id?: number, what: For = 'notes') => set(list.filter(s => (id == null ? s.what !== what : s.id !== id)));

/** The uploads' ids once every file sent for `what` is whole; null when they were all left out, or one can't be sent. */
export const allSent = (what: For) => new Promise<string[] | null>(ok => {
  let look = () => {
    let mine = list.filter(s => s.what === what);
    if (!mine.length || (mine.every(s => s.state === 'done' || s.state === 'failed'))) {
      watchers.delete(look);
      ok(mine.length && mine.every(s => s.state === 'done') ? mine.map(s => s.upload) : null);
    }
  };
  watchers.add(look);
  look();
});

window.addEventListener('beforeunload', e => {
  if (going) {
    e.preventDefault();
  }
});
