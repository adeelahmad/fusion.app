// Chats brought in from ChatGPT, Claude, Gemini and others (ADR-220): the files are sent, then read, and it goes on
// while you do something else. The dialog shows how far it is; closed, a toast says how it went.
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {useEffect, useSyncExternalStore} from 'react';
import {get, post} from '../api';
import {allSent, dropSent, sendUp} from '../capture/sendup';
import {plural} from '../format';
import {followJob, JobEvent, JOBS_CHANGED} from '../jobs';
import {navigate} from '../router';

export interface Brought {
  batch: string; at: number; says: string; added: number; updated: number; same: number; went_on: number; missing: number;
  new: Record<string, number>; left: {name: string; why: string}[]; chat: number | null; undone?: boolean;
}
export interface Bringing {
  state: 'idle' | 'sending' | 'reading' | 'done' | 'failed';
  job: string | null; done: number; total: number; text: string; error: string; result: Brought | null;
}

/** Told when chats came, went or changed elsewhere on the page. */
export const CHATS_CHANGED = 'fusion:chats-changed';
export const chatsChanged = () => window.dispatchEvent(new CustomEvent(CHATS_CHANGED));

const IDLE: Bringing = {state: 'idle', job: null, done: 0, total: 0, text: '', error: '', result: null};
let now = IDLE;
let looking = 0;
const watchers = new Set<() => void>();
const set = (to: Partial<Bringing>) => {
  now = {...now, ...to};
  watchers.forEach(f => f());
};

export const useBringing = () => useSyncExternalStore(f => {
  watchers.add(f);
  return () => {
    watchers.delete(f);
  };
}, () => now);

/** While a dialog shows it, no toast says it too. */
export const useLooking = () => useEffect(() => {
  looking += 1;
  return () => {
    looking -= 1;
  };
}, []);

/** Follows one, whoever began it (another window, or the command line's watched folder). */
export async function followBringing(job: string) {
  if (now.job === job && now.state === 'reading') {
    return;
  }
  set({...IDLE, state: 'reading', job});
  window.dispatchEvent(new CustomEvent(JOBS_CHANGED));
  try {
    let end = await followJob(job, (e: JobEvent) => {
      if (e.type === 'progress') {
        set({done: e.done, total: e.total, text: e.text || ''});
      }
    });
    if (end.status === 'failed') {
      throw new Error(end.error || 'The chats weren’t brought in.');
    }
    let result = end.result as Brought | null;
    set({state: 'done', result, error: ''});
    if (!looking && result) {
      let chat = result.chat;
      ToastQueue.positive(result.says, {timeout: 12000, actionLabel: chat ? 'Open it' : 'Open Chats', shouldCloseOnAction: true, onAction: () => navigate(chat ? `/chats/${chat}` : '/chats')});
    }
  } catch (e: any) {
    set({state: 'failed', error: String(e?.message || e)});
    if (!looking) {
      ToastQueue.negative(now.error, {timeout: 12000});
    }
  }
  window.dispatchEvent(new CustomEvent(JOBS_CHANGED));
  chatsChanged();
}

async function start(ask: {uploads: string[]} | {paths: string[]}) {
  try {
    let {job} = await post<{job: string}>('/api/ask/import', ask);
    void followBringing(job);
  } catch (e: any) {
    set({state: 'failed', error: e.message});
  }
}

export async function bringFiles(files: File[]) {
  let ok = files.filter(f => /\.(zip|json|jsonl|html?)$/i.test(f.name));
  if (!ok.length) {
    set({...IDLE, state: 'failed', error: 'That isn’t an export. Choose the zip file the app sent you, or a JSON file of chats.'});
    return;
  }
  let more = now.state === 'sending';
  sendUp(ok, 'chats');
  if (more) {
    return;  // (they go with the ones on their way)
  }
  set({...IDLE, state: 'sending'});
  let uploads = await allSent('chats');
  if (uploads) {
    dropSent(undefined, 'chats');
    await start({uploads});
  } else {
    set({state: 'idle'});
  }
}

export const bringPath = (path: string) => start({paths: [path]});

export async function undoBringing(batch: string) {
  let r = await post<{deleted: number; stayed: number}>('/api/ask/import/undo', {batch});
  if (now.result?.batch === batch) {
    set({result: {...now.result, undone: true}});
  }
  chatsChanged();
  ToastQueue.positive(`${plural(r.deleted, 'chat')} taken back out.${r.stayed ? ` ${plural(r.stayed, 'chat')} you went on with stayed.` : ''}`, {timeout: 8000});
}

export const lastBringing = () => get<{job: string | null; last: Brought | null}>('/api/ask/import');
export const stopBringing = () => now.job && post(`/api/jobs/${encodeURIComponent(now.job)}/cancel`).catch(() => {});
