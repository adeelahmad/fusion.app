// A file or a folder as it is on the disk (`/api/files/in`, ADR-194), and what the Files page does with some of them.
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {post, qs} from '../api';
import {download} from '../download';
import {plural} from '../format';
import type {Card} from '../search/model';
import type {LineIcon} from '../shell/icons';

export interface Item {
  /** None for something starred that isn't in one of the folders (a letter, a file on a cloud drive). */
  path: string | null;
  name: string; folder: boolean; size: number | null; changed: number | null; kind: string;
  /** `m12`, `x34`, `folder:5`; none until something has looked at it. */
  ref: string | null;
  title: string; starred: boolean; image: string | null; duration?: number | null;
  /** The folder it's in, in the list of what's starred. */
  in?: string;
}
export interface Crumb {name: string; path: string}
export interface Folder {
  path: string; name: string; ref: string | null; starred: boolean; root: boolean; trail: Crumb[];
  items: Item[]; total: number; from: number; transcripts: number;
}
export interface Place {path: string; name: string; kind: string; here: boolean}
export interface Version {id: string; at: number; size: number; modified?: number | null}
export interface About extends Item {trail: Crumb[]; versions: Version[]}
export interface Trashed {id: string; name: string; folder: boolean; kind: string; from: string | null; was: string; size: number | null; files: number | null; at: number; until: number}

interface Answer {done: any[]; left: {ref: string; name: string; why: string}[]; entries?: string[]}

export const keyOf = (i: Item) => i.path ?? i.ref ?? i.name;
export const named = (l: {name: string}[]) => (l.length === 1 ? l[0].name : plural(l.length, 'thing'));
const parent = (path: string) => path.replace(/[\\/][^\\/]+$/, '');
export const folderHref = (path: string) => `/files${qs({path})}`;

const ICONS: Record<string, LineIcon> = {folder: 'folder', audio: 'mic', video: 'video', image: 'picture', email: 'mail', webpage: 'web'};
export const iconOf = (kind: string): LineIcon => ICONS[kind] || 'doc';
const KINDS: Record<string, string> = {
  folder: 'Folder', audio: 'Recording', video: 'Video', image: 'Picture', email: 'Email', webpage: 'Web page', document: 'Document', archive: 'Archive'
};
export const kindOf = (i: {kind: string}) => KINDS[i.kind] || 'File';

/** Where a press on its name goes: a folder opens here, a file on its own page. A file Fusion hasn't read is downloaded. */
export function hrefOf(i: Item): string {
  if (i.folder) {
    return folderHref(i.path!);
  }
  return i.ref ? (i.ref.startsWith('m') ? `/file/${i.ref.slice(1)}` : `/resource/${i.ref}`) : `/api/files/download${qs({path: i.path})}`;
}

/** The same file as the details beside a list take it. */
export function cardOf(i: Item): Card | null {
  if (!i.ref || i.folder) {
    return null;
  }
  let type = ({audio: 'recording', video: 'video', image: 'picture', email: 'email', webpage: 'page'} as Record<string, Card['type']>)[i.kind] || 'document';
  return {
    ref: i.ref, type, kind: i.kind, title: i.title || i.name, name: i.name, path: i.path || '', href: hrefOf(i), dated: i.changed, duration: i.duration ?? null,
    size: i.size, language: '', people: [], snippets: [], image: i.image
  };
}

const what = (l: Item[]) => ({paths: l.filter(i => i.path).map(i => i.path), refs: l.filter(i => !i.path && i.ref).map(i => i.ref)});

/** Says which ones couldn't be done, and why. */
function left(a: Answer) {
  if (a.left.length) {
    let more = a.left.length - 1;
    ToastQueue.negative(`${a.left[0].name}: ${a.left[0].why}${more ? ` (and ${more} more)` : ''}`, {timeout: 8000});
  }
}
const failed = (e: any) => {
  ToastQueue.negative(e.message, {timeout: 8000});
};

/** Done at once, with Undo for a few seconds. */
function undoable(text: string, undo: () => Promise<unknown>) {
  ToastQueue.positive(text, {timeout: 8000, actionLabel: 'Undo', shouldCloseOnAction: true, onAction: () => void undo().catch(failed)});
}

export async function star(l: Item[], on: boolean) {
  try {
    left(await post<Answer>('/api/files/star', {...what(l), on}));
  } catch (e) {
    failed(e);
  }
}

export async function trash(l: Item[]) {
  try {
    let a = await post<Answer>('/api/files/trash', what(l));
    left(a);
    if (a.done.length) {
      undoable(`${a.done.length === l.length ? named(l) : plural(a.done.length, 'thing')} moved to the trash`, () => post('/api/files/restore', {entries: a.entries}).then(left));
    }
  } catch (e) {
    failed(e);
  }
}

export async function move(l: Item[], to: Crumb) {
  try {
    let a = await post<Answer>('/api/files/move', {...what(l), to: to.path});
    left(a);
    if (a.done.length) {
      undoable(`${a.done.length === l.length ? named(l) : plural(a.done.length, 'thing')} moved to ${to.name}`, async () => {
        let back = new Map<string, string[]>();
        for (let d of a.done as {from: string; path: string}[]) {
          back.set(parent(d.from), [...(back.get(parent(d.from)) || []), d.path]);
        }
        for (let [folder, paths] of back) {
          left(await post<Answer>('/api/files/move', {paths, to: folder}));
        }
      });
    }
  } catch (e) {
    failed(e);
  }
}

export async function restore(l: Trashed[]) {
  try {
    let a = await post<Answer>('/api/files/restore', {entries: l.map(t => t.id)});
    left(a);
    if (a.done.length) {
      ToastQueue.positive(`${a.done.length === l.length ? named(l) : plural(a.done.length, 'thing')} put back`, {timeout: 5000});
    }
  } catch (e) {
    failed(e);
  }
}

export async function empty(l: Trashed[] | null) {
  try {
    left(await post<Answer>('/api/files/empty', {confirm: true, ...(l && {entries: l.map(t => t.id)})}));
  } catch (e) {
    failed(e);
  }
}

/** One file as it is; several, or a folder, as a zip. */
export function save(l: Item[]) {
  let q = new URLSearchParams();
  l.forEach(i => (i.path ? q.append('path', i.path) : q.append('ref', i.ref!)));
  let name = l.length === 1 ? (l[0].folder ? `${l[0].name}.zip` : l[0].name) : 'Files.zip';
  return download(`/api/files/download?${q}`, name).catch(failed);
}
