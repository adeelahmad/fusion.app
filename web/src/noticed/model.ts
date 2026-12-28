// Worth knowing (ADR-153): what files say together, as the server gives it, and reading files that weren't read yet.
import {useEffect, useRef, useState} from 'react';
import {post, useApi} from '../api';
import {followJob} from '../jobs';

export interface Place {
  /** `m12` a recording, `x34` any other file. */
  file: string; kind: 'recording' | 'email' | 'document' | 'picture'; title: string; day: string | null; t: number | null;
  page: number | null; by: string | null; by_me: boolean;
}
export interface Step {label: string; quote: string; on: 'fact' | 'said' | 'paper' | 'known'; id: number | string | null; at: Place | null}
export interface Notice {
  key: string; kind: string; title: string; why: string; sure: boolean; day: string | null; person: string; todo: string;
  to: string | null; message: string | null; steps: Step[]; state: 'open' | 'done' | 'no';
}
export interface Noticed {today: string; items: Notice[]; put_away: number; waiting: number}

/** What's worth knowing. Files nobody has read yet are read first, by rules on this computer: at most `most` of them
 * without being asked. `reading` is null when nothing is being read. */
export function useNoticed({all, most = Infinity}: {all?: boolean; most?: number} = {}) {
  let res = useApi<Noticed>(`/api/noticed${all ? '?all=1' : ''}`);
  let [reading, setReading] = useState<string | null>(null);
  let started = useRef(false);
  let waiting = res.data?.waiting || 0;
  let read = () => {
    setReading('');
    return post<{job: string}>('/api/noticed/read').then(r => followJob(r.job, ev => {
      if (ev.type === 'progress' && ev.total) {
        setReading(`${ev.done} of ${ev.total}`);
      }
    })).then(res.reload).finally(() => setReading(null));
  };
  useEffect(() => {
    if (waiting && waiting <= most && !started.current) {
      started.current = true;
      // (what can't be read now is read the next time the page opens)
      read().catch(() => {});
    }
  }, [waiting]);
  return {...res, reading, read};
}

export const fileHref = (p: Place) => (p.file.startsWith('m') ? `/file/${p.file.slice(1)}${p.t != null ? `?t=${Math.floor(p.t)}` : ''}` : `/resource/${p.file}`);
const dayOf = (d: string) => new Date(`${d}T12:00:00`);

/** "today", "tomorrow", "in 5 days", "Fri 8 Jan". */
export function when(day: string, today: string): string {
  let n = Math.round((dayOf(day).getTime() - dayOf(today).getTime()) / 86400000);
  return n === 0 ? 'today' : n === 1 ? 'tomorrow' : n === -1 ? 'yesterday' : n > 1 && n < 7 ? `in ${n} days`
    : dayOf(day).toLocaleDateString('en-GB', {weekday: 'short', day: 'numeric', month: 'short'});
}
export const shortDay = (day: string) => dayOf(day).toLocaleDateString('en-GB', {day: 'numeric', month: 'long'});
