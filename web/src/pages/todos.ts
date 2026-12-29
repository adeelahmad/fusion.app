// Everything there is to do (ADR-180), as the server gives it: the to-dos, checkboxes in notes, what you said you'd do
// in calls and what email asks. Each line is ticked off where it's kept, so it's ticked in both places.
import {useEffect, useRef} from 'react';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {patch, post, useApi} from '../api';
import {useEvents} from '../events';

export interface Source {
  title: string | null; href: string; at: number | null;
  /** The recording it was said in, and when in it. */
  recording?: number; t?: number | null; duration?: number | null;
}
export interface Line {
  ref: string; from: 'list' | 'notes' | 'talk' | 'email'; text: string; written?: string; due: string | null; done: number | null;
  person?: string | null; quote?: string | null; source?: Source | null;
  /** On the to-do list itself. */
  id?: number; home?: string | null; home_id?: number | null;
}
export interface Everything {today: string; todos: Line[]; open: number; suggested: Line[]; waiting: number; me_known: boolean}

const wrong = (e: any) => ToastQueue.negative(String(e?.message || e), {timeout: 6000});

export function useEverything(done = false) {
  let res = useApi<Everything>(`/api/todos/all${done ? '?done=1' : ''}`);
  let looked = useRef(false);
  let waiting = res.data?.waiting || 0;
  useEvents(ev => {
    if (ev?.type === 'todos' || ev?.type === 'homes') {
      res.reload();
    }
  });
  useEffect(() => {
    if (waiting && !looked.current) {
      looked.current = true;
      // (what can't be read now is read the next time)
      post<{read: number}>('/api/todos/look').then(res.reload, () => {});
    }
  }, [waiting]);
  return res;
}

type Say = 'done' | 'keep' | 'no';
const SAID: Record<Say, string> = {done: 'Done.', keep: 'On your to-do list.', no: 'Put away. It won’t be suggested again.'};

/** Says it where the line is kept, with a way back. */
export async function say(l: Line, what: Say, reload: () => void, on = true) {
  let tell = (is: boolean) => patch(`/api/todos/found/${encodeURIComponent(l.ref)}`, {[what]: is});
  try {
    await tell(on);
    reload();
    if (on) {
      ToastQueue.positive(SAID[what], {timeout: 7000, actionLabel: 'Undo', shouldCloseOnAction: true, onAction: () => void tell(false).then(reload, wrong)});
    }
  } catch (e) {
    wrong(e);
  }
}
