// Long work (AI, exports, re-processing, transcription) runs as jobs on the API; their events stream over SSE.
import {useCallback, useEffect, useRef, useState} from 'react';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {get, plainError, post, JobView} from './api';

export interface JobEvent {
  type: string;
  [k: string]: any;
}

function inWords(job: JobView): JobView {
  return job.error ? {...job, error: plainError(job.error)} : job;
}

/** Follow a job's events until it ends; resolves with the finished job (status, result, error). */
export function followJob(id: string, onEvent?: (ev: JobEvent) => void, signal?: AbortSignal): Promise<JobView> {
  return new Promise((resolve, reject) => {
    let es = new EventSource(`/api/jobs/${encodeURIComponent(id)}/events`, {withCredentials: true});
    let done = false;
    let finish = async () => {
      if (done) {
        return;
      }
      done = true;
      es.close();
      try {
        resolve(inWords(await get<JobView>(`/api/jobs/${encodeURIComponent(id)}`)));
      } catch (e) {
        reject(e);
      }
    };
    signal?.addEventListener('abort', () => {
      done = true;
      es.close();
    });
    es.onmessage = m => {
      let ev: JobEvent;
      try {
        ev = JSON.parse(m.data);
      } catch {
        return;
      }
      if (ev.type === 'end') {
        finish();
        return;
      }
      onEvent?.(ev);
    };
    es.onerror = () => {
      // the stream dropped: ask how the job is doing instead
      if (done) {
        return;
      }
      es.close();
      let poll = async () => {
        if (done) {
          return;
        }
        try {
          let j = await get<JobView>(`/api/jobs/${encodeURIComponent(id)}`);
          if (j.status !== 'running') {
            done = true;
            resolve(inWords(j));
            return;
          }
        } catch (e) {
          done = true;
          reject(e);
          return;
        }
        setTimeout(poll, 1500);
      };
      setTimeout(poll, 800);
    };
  });
}

export interface JobState {
  id: string | null;
  status: 'idle' | 'running' | 'done' | 'failed' | 'cancelled';
  events: JobEvent[];
  text: string;          // the streamed reply so far
  thinking: string;      // streamed reasoning, if the model shows it
  label: string;         // what it's doing now
  progress: {done: number; total: number} | null;
  result: any;
  error: string;
}

const IDLE: JobState = {id: null, status: 'idle', events: [], text: '', thinking: '', label: '', progress: null, result: null, error: ''};

export function describe(ev: JobEvent): string {
  switch (ev.type) {
    case 'call':
      return ev.label ? `Asking the model: ${ev.label}` : 'Asking the model';
    case 'step':
      return `Step ${ev.n} of ${ev.of}${ev.kind ? ` (${ev.kind})` : ''}`;
    case 'writing':
      return `Writing (about ${ev.words} words so far)`;
    case 'tool':
      return `${toolLabel(ev.name)}${ev.args ? ': ' + shortArgs(ev.args) : ''}`;
    case 'note':
      return ev.text || '';
    case 'progress':
      return ev.text || (ev.total ? `${ev.step ? ev.step + ': ' : ''}${ev.done} of ${ev.total}` : '');
    case 'log':
      return ev.message || '';
    case 'watch.file':
      return `${ev.status || ''} ${ev.file || ''}`.trim();
    case 'ai.waiting':  // the AI calls' gate: its turn
      return ev.paused ? 'Waiting: this node is paused (Resume to go on)'
        : ev.rate ? `Waiting for the AI: ${ev.per_minute} calls a minute at most`
          : `Waiting for the AI: ${ev.ahead ? `${ev.ahead} ahead` : `${ev.going} going`}`;
    case 'ai.retry':
      return `The AI server didn't answer properly (${String(ev.why || '').slice(0, 90)}): trying again in ${ev.in} s (try ${ev.try}${ev.of ? ` of ${ev.of}` : ''})`;
    case 'restart':
      return 'Writing again from the start';
    case 'retry': {  // the whole action failed for now: Fusion tries it again by itself
      let mins = Math.max(1, Math.round(((ev.at || 0) * 1000 - Date.now()) / 60000));
      return `Failed (${plainError(ev.error).slice(0, 90)}): trying again in about ${mins} min (${ev.attempt} of ${ev.of})`;
    }
    case 'retrying':
      return `Trying again (${ev.attempt})`;
    default:
      return '';
  }
}

export function toolLabel(name: string) {
  return ({
    search_transcripts: 'Searching transcripts',
    list_files: 'Listing recordings',
    read_transcript: 'Reading a transcript',
    file_info: 'Looking at a recording',
    count: 'Counting',
    list_speakers: 'Listing people'
  } as Record<string, string>)[name] || name.replace(/_/g, ' ');
}

function shortArgs(args: any) {
  if (typeof args === 'string') {
    try {
      args = JSON.parse(args);
    } catch {
      return args.slice(0, 80);
    }
  }
  if (!args || typeof args !== 'object') {
    return '';
  }
  return Object.entries(args).filter(([, v]) => v !== '' && v != null).map(([k, v]) => `${k} ${typeof v === 'string' ? `"${v}"` : JSON.stringify(v)}`).join(', ').slice(0, 120);
}

/** Start a job (the request returns {job}) and keep its state as events arrive. */
export function useJob(onDone?: (job: JobView) => void) {
  let [state, setState] = useState<JobState>(IDLE);
  let ctl = useRef<AbortController | null>(null);
  let doneRef = useRef(onDone);
  doneRef.current = onDone;

  let live = useRef<{id: string | null; running: boolean}>({id: null, running: false});
  live.current = {id: state.id, running: state.status === 'running'};
  // closed while it ran (its dialog or page went): it carries on in the background, not lost from sight
  useEffect(() => () => {
    ctl.current?.abort();
    if (live.current.running && live.current.id) {
      adopt(live.current.id);
    }
  }, []);

  let follow = useCallback((id: string) => {
    ctl.current?.abort();
    let c = new AbortController();
    ctl.current = c;
    setState({...IDLE, id, status: 'running', label: 'Starting'});
    followJob(id, ev => {
      setState(s => {
        let next = {...s, events: s.events.length > 400 ? [...s.events.slice(-300), ev] : [...s.events, ev]};
        if (ev.type === 'text') {
          next.text = s.text + (ev.text || '');
        } else if (ev.type === 'restart') {
          next.text = '';  // an AI call tried again: what it had written goes
        } else if (ev.type === 'thinking') {
          next.thinking = (s.thinking ? s.thinking + '\n' : '') + (ev.text || '');
        } else if (ev.type === 'progress' && ev.total) {
          next.progress = {done: ev.done, total: ev.total};
        } else if (ev.type === 'watch.progress' && ev.files_total) {
          next.progress = {done: ev.files_done, total: ev.files_total};
        }
        let d = describe(ev);
        if (d) {
          next.label = d;
        }
        return next;
      });
    }, c.signal).then(job => {
      if (c.signal.aborted) {
        return;
      }
      setState(s => ({...s, status: job.status === 'running' ? 'done' : job.status, result: job.result, error: job.error}));
      doneRef.current?.(job);
    }, e => {
      if (!c.signal.aborted) {
        setState(s => ({...s, status: 'failed', error: String(e?.message || e)}));
      }
    });
  }, []);

  let start = useCallback(async (request: () => Promise<{job: string}>) => {
    setState({...IDLE, status: 'running', label: 'Starting'});
    try {
      let {job} = await request();
      follow(job);
      return job;
    } catch (e: any) {
      setState({...IDLE, status: 'failed', error: String(e?.message || e)});
      return null;
    }
  }, [follow]);

  let cancel = useCallback(() => {
    if (state.id) {
      post(`/api/jobs/${state.id}/cancel`).catch(() => {});
    }
  }, [state.id]);

  let reset = useCallback(() => {
    ctl.current?.abort();
    setState(IDLE);
  }, []);

  return {...state, start, follow, cancel, reset, running: state.status === 'running'};
}

/** What a background action says when it ends: the toast's words and, optionally, a button on it. */
export interface Ending {
  text: string;
  action?: {label: string; run: () => void};
}

export interface Background {
  /** What it is, as the jobs list and the toasts say it ("Re-processing 150 recordings"). */
  title: string;
  /** Starts it: the request answers {job}. */
  request: () => Promise<{job: string}>;
  /** The toast when it finishes (default: "<title>: done"). */
  done?: (job: JobView) => Ending | string | undefined;
  /** Runs when it ends, however it ends (reload a table...). */
  onEnd?: (job: JobView) => void;
}

/** Window events for the header's jobs list: a job started (open it once), or changed (reload). */
export const JOBS_CHANGED = 'fusion:jobs-changed';
export const JOBS_OPEN = 'fusion:jobs-open';

/** Start a long action and let it run in the background: nothing waits on it. The dialog that started it
 * closes, its progress and Stop are in the header's jobs list, and a toast says when it ends (with what it
 * made). Resolves with the job's id once started, or null when it couldn't start (the toast says why). */
export async function runInBackground(b: Background): Promise<string | null> {
  let id: string;
  try {
    id = (await b.request()).job;
  } catch (e: any) {
    ToastQueue.negative(`${b.title}: ${String(e?.message || e)}`, {timeout: 8000});
    return null;
  }
  window.dispatchEvent(new CustomEvent(JOBS_CHANGED));
  ToastQueue.info(`${b.title}: running in the background. Its progress and Stop are under Jobs, top right.`, {
    timeout: 6000, actionLabel: 'Show', shouldCloseOnAction: true,
    onAction: () => window.dispatchEvent(new CustomEvent(JOBS_OPEN))
  });
  watchEnd(id, b);
  return id;
}

/** Conversations stream in their own panel: they aren't background work. */
export const NOT_BACKGROUND = new Set(['chat', 'ask']);

/** Toast when a background job ends (and run its onEnd). */
function watchEnd(id: string, b: Omit<Background, 'request'>) {
  followJob(id).then(job => {
    window.dispatchEvent(new CustomEvent(JOBS_CHANGED));
    try {
      b.onEnd?.(job);
    } catch {
      // (whoever asked may be gone)
    }
    let title = b.title || job.title;
    if (job.status === 'done' || job.status === 'running') {
      let said = b.done?.(job);
      let end: Ending = typeof said === 'string' ? {text: said} : said || {text: `${title}: done`};
      ToastQueue.positive(end.text, end.action
        ? {timeout: 12000, actionLabel: end.action.label, onAction: end.action.run, shouldCloseOnAction: true}
        : {timeout: 8000});
    } else if (job.status === 'failed') {
      ToastQueue.negative(`${title}: ${job.error || 'failed'}`, {timeout: 12000});
    } else {
      ToastQueue.info(`${title}: stopped`, {timeout: 5000});
    }
  }, () => {});
}

/** A job whose dialog or page closed while it ran: it keeps running on the server, so it goes on in the
 * background - the header's Jobs list has it, and a toast says when it ends. */
export async function adopt(id: string) {
  let job: JobView;
  try {
    job = await get<JobView>(`/api/jobs/${encodeURIComponent(id)}`);
  } catch {
    return;
  }
  if (job.status !== 'running' || NOT_BACKGROUND.has(job.kind)) {
    return;
  }
  window.dispatchEvent(new CustomEvent(JOBS_CHANGED));
  ToastQueue.info(`${job.title}: still running in the background (Jobs, top right)`, {
    timeout: 5000, actionLabel: 'Show', shouldCloseOnAction: true,
    onAction: () => window.dispatchEvent(new CustomEvent(JOBS_OPEN))
  });
  watchEnd(id, {title: job.title});
}
