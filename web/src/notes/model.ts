// Notes of your own (ADR-198, /api/my-notes): a tree of pages, each a Markdown file in the library with a page beside it.
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {del, get, patch, post} from '../api';
import {navigate} from '../router';

export interface Note {
  ref: string; title: string; icon: string; kids: number; folder: boolean; starred: boolean; trashed: number | null;
  template: '' | 'page' | 'day'; day: string; app: string; changed: number; href: string;
}
export interface About extends Note {above: Note[]; inside: Note[]; created: number; path: string}
export interface Notes {notes: Note[]; starred: Note[]; recent: Note[]; count: number}
export interface BuiltIn {id: string; title: string; icon: string; about: string; text: string}
export interface Templates {own: Note[]; built_in: BuiltIn[]}
export interface Version {id: number; at: number; title: string; words: number}

/** What a note is called until it's given a name. */
export const UNTITLED = 'Untitled';

export const failed = (e: any) => void ToastQueue.negative(e?.message || String(e));

/** Made by a press a moment ago: left with nothing in it, it's as if it was never made. */
const fresh = new Set<string>();
export const isFresh = (ref: string) => fresh.has(ref);
export const settled = (ref: string) => fresh.delete(ref);
/** Made in a collection or inside another note: it stays when left empty, but its name is still what's typed next. */
const unnamed = new Set<string>();
export const nameNext = (ref: string) => unnamed.add(ref);
export const wantsName = (ref: string) => unnamed.delete(ref) || fresh.has(ref);

export interface NewNote {title?: string; text?: string; parent?: string; icon?: string; template?: string}
/** A new note, opened. */
export async function newNote(n: NewNote = {}): Promise<Note | null> {
  try {
    let made = await post<Note>('/api/my-notes', n);
    if (!n.title && !n.text && !n.template) {
      fresh.add(made.ref);
    }
    navigate(made.href);
    return made;
  } catch (e) {
    failed(e);
    return null;
  }
}

/** A new note that opens as a canvas to draw on. */
export async function newCanvas(parent?: string) {
  try {
    let made = await post<Note>('/api/my-notes', {canvas: true, ...parent && {parent}});
    fresh.add(made.ref);
    navigate(made.href);
  } catch (e) {
    failed(e);
  }
}

export const today = () => openDay();

/** A day's note (today's, when no day is said), made if there's none yet. */
export async function openDay(day?: string) {
  try {
    navigate((await post<Note>('/api/my-notes/today', day ? {day} : {})).href);
  } catch (e) {
    failed(e);
  }
}

export async function change(ref: string, what: {title?: string; parent?: string; before?: string; icon?: string; starred?: boolean; template?: string}, said?: string) {
  try {
    let n = await patch<About>(`/api/my-notes/${ref}`, what);
    said && ToastQueue.positive(said, {timeout: 3000});
    return n;
  } catch (e) {
    failed(e);
    return null;
  }
}

export async function putBack(ref: string) {
  try {
    await post(`/api/my-notes/${ref}/restore`);
    ToastQueue.positive('Put back', {timeout: 3000});
    return true;
  } catch (e) {
    failed(e);
    return false;
  }
}

/** To the trash, with what's inside; it can be put back from the message, or from the trash for 30 days. */
export async function toTrash(n: Note) {
  try {
    let {notes} = await del<{notes: number}>(`/api/my-notes/${n.ref}`);
    ToastQueue.neutral(notes > 1 ? `Moved “${n.title}” and ${notes - 1 === 1 ? 'the page' : `the ${notes - 1} pages`} inside it to the trash` : `Moved “${n.title}” to the trash`,
      {timeout: 8000, actionLabel: 'Undo', shouldCloseOnAction: true, onAction: () => void putBack(n.ref)});
    return true;
  } catch (e) {
    failed(e);
    return false;
  }
}

export async function duplicate(ref: string) {
  try {
    navigate((await post<Note>(`/api/my-notes/${ref}/copy`)).href);
  } catch (e) {
    failed(e);
  }
}

export const about = (ref: string) => get<About>(`/api/my-notes/${ref}`);
