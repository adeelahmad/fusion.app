// Files added by hand: each is sent to Fusion on its own (/api/added), one after the other, and the list of them stays
// while you move around the app.
import {useSyncExternalStore} from 'react';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {post, qs} from '../api';
import {plural} from '../format';

export interface Adding {id: number; name: string; size: number; sent: number; state: 'waiting' | 'sending' | 'done' | 'failed'; error?: string; file?: File; then?: Then; to?: Into}
/** Told the name each file is kept under, and where, once it's in. */
export type Then = (name: string, path: string) => void;
/** Where files go: a folder of the person's own (the folders they were dropped in are made in it), and whether one with
 * the same name there is replaced and kept as an earlier version. Without it: My files, all beside each other. */
export interface Into {folder: string; same?: 'replace'}

let list: Adding[] = [];
let going = false;
let next = 1;
const watchers = new Set<() => void>();
const set = (l: Adding[]) => {
  list = l;
  watchers.forEach(f => f());
};
const change = (id: number, to: Partial<Adding>) => set(list.map(a => (a.id === id ? {...a, ...to} : a)));

export const useAdding = () => useSyncExternalStore(f => {
  watchers.add(f);
  return () => watchers.delete(f);
}, () => list);

/** The folders a dropped file was in, by file (`Trip/Day 1`). */
const inside = new WeakMap<File, string>();
export const insideOf = (f: File) => inside.get(f) ?? f.webkitRelativePath.split('/').slice(0, -1).join('/');

function send(a: Adding): Promise<{already: boolean; kept: {name: string; path: string}[]}> {
  return new Promise((ok, no) => {
    let x = new XMLHttpRequest();
    let body = new FormData();
    body.append('file', a.file!, a.file!.name);
    x.open('POST', `/api/added${qs({modified: a.file!.lastModified, ...(a.to && {...a.to, below: insideOf(a.file!)})})}`);
    x.setRequestHeader('X-Fusion', '1');
    x.upload.onprogress = e => change(a.id, {sent: e.loaded});
    x.onerror = () => no(new Error('Fusion didn’t answer. Try again.'));
    x.onload = () => {
      let got: any = null;
      try {
        got = JSON.parse(x.responseText);
      } catch { /* (said below) */ }
      if (x.status < 300 && got?.added) {
        ok({already: got.added.every((f: any) => f.already), kept: got.added});
      } else {
        no(new Error(got?.error || got?.detail || `Fusion answered ${x.status}.`));
      }
    };
    x.send(body);
  });
}

async function run() {
  if (going) {
    return;
  }
  going = true;
  let added = 0;
  let already = 0;
  let failed = 0;
  for (let a = list.find(x => x.state === 'waiting'); a; a = list.find(x => x.state === 'waiting')) {
    change(a.id, {state: 'sending'});
    try {
      let r = await send(a);
      r.already ? already++ : added++;
      r.kept.forEach(k => a.then?.(k.name, k.path));
      change(a.id, {state: 'done', file: undefined});
    } catch (e: any) {
      failed++;
      change(a.id, {state: 'failed', error: e.message});
    }
  }
  going = false;
  set(list.filter(a => a.state === 'failed'));
  if (added) {
    ToastQueue.positive(`${plural(added, 'file')} added. Fusion is reading ${added === 1 ? 'it' : 'them'}.`, {timeout: 5000});
  } else if (already && !failed) {
    ToastQueue.info(already === 1 ? 'Fusion has that file already.' : 'Fusion has those files already.', {timeout: 5000});
  }
}

export function addFiles(files: Iterable<File>, then?: Then, to?: Into) {
  set([...list, ...[...files].map(file => ({id: next++, name: file.name, size: file.size, sent: 0, state: 'waiting' as const, file, then, to}))]);
  return run();
}

export function again(id: number) {
  change(id, {state: 'waiting', error: undefined, sent: 0});
  void run();
}

export const forget = (id: number) => set(list.filter(a => a.id !== id));

/** The files of a drop, those in its folders too; what a system keeps for itself (.DS_Store) isn't one. */
export async function filesOf(d: DataTransfer): Promise<File[]> {
  let out: File[] = [];
  // (the entries are gone once the event is over: taken before anything is waited for)
  let entries = [...d.items].map(i => i.webkitGetAsEntry?.()).filter(e => !!e);
  if (!entries.length) {
    return [...d.files];
  }
  let walk = async (e: FileSystemEntry, below = ''): Promise<void> => {
    if (e.name.startsWith('.')) {
      return;
    }
    if (e.isFile) {
      let f = await new Promise<File>((ok, no) => (e as FileSystemFileEntry).file(ok, no));
      inside.set(f, below);
      out.push(f);
      return;
    }
    let reader = (e as FileSystemDirectoryEntry).createReader();
    // (a folder is read a hundred at a time)
    for (;;) {
      let some = await new Promise<FileSystemEntry[]>((ok, no) => reader.readEntries(ok, no));
      if (!some.length) {
        return;
      }
      for (let x of some) {
        await walk(x, below ? `${below}/${e.name}` : e.name);
      }
    }
  };
  for (let e of entries) {
    await walk(e);
  }
  return out;
}

/** The system's own file picker, or its folder picker. */
export function pickFiles(then: (files: File[]) => unknown = f => addFiles(f), folder = false) {
  let input = document.createElement('input');
  input.type = 'file';
  input.multiple = true;
  input.webkitdirectory = folder;
  input.onchange = () => input.files?.length && then([...input.files]);
  input.click();
}

export async function addLink(url: string) {
  let got = await post<{added: {name: string; already: boolean}[]}>('/api/added/link', {url});
  let f = got.added[0];
  ToastQueue[f.already ? 'info' : 'positive'](f.already ? 'Fusion has that page already.' : `${f.name} added. Fusion is reading it.`, {timeout: 5000});
}

window.addEventListener('beforeunload', e => {
  if (going) {
    e.preventDefault();
  }
});
