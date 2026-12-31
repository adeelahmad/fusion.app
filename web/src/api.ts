import {nowNames} from './names';
import type {Highlight} from './pages/file/Highlights';
// Talking to `fusion api` (through `fusion ui`, which serves this app and forwards /api and /media).
import {useCallback, useEffect, useRef, useState} from 'react';

export class ApiError extends Error {
  status: number;
  data: any;
  constructor(message: string, status: number, data?: any) {
    super(nowNames(message));
    this.status = status;
    this.data = data;
  }
}

let onSignedOut: (() => void) | null = null;
export function whenSignedOut(fn: () => void) {
  onSignedOut = fn;
}

/** Why Fusion's folder can't be used now (ADR-188): its drive isn't connected, or the last of a move is being done. */
export interface HomeAway {error: string; home: 'missing' | 'moving'; done: number; total: number}
let onHomeAway: ((a: HomeAway) => void) | null = null;
export function whenHomeAway(fn: ((a: HomeAway) => void) | null) {
  onHomeAway = fn;
}

export async function api<T = any>(path: string, opts: {method?: string; body?: unknown; signal?: AbortSignal} = {}): Promise<T> {
  // (a change needs one of the two: X-Fusion, and X-Pytts for a server from before the rename)
  let headers: Record<string, string> = {'X-Fusion': '1', 'X-Pytts': '1'};
  if (opts.body !== undefined) {
    headers['Content-Type'] = 'application/json';
  }
  let res: Response;
  try {
    res = await fetch(path, {
      method: opts.method || 'GET',
      headers,
      body: opts.body !== undefined ? JSON.stringify(opts.body) : undefined,
      credentials: 'same-origin',
      signal: opts.signal
    });
  } catch (e: any) {
    if (e?.name === 'AbortError') {
      throw e;
    }
    throw new ApiError("Can't reach Fusion. Is it running?", 0);
  }
  let type = res.headers.get('content-type') || '';
  // an abort while the body is read stays an abort (not an answer of null)
  let data: any = type.includes('json') ? await res.json().catch(e => {
    if (e?.name === 'AbortError') {
      throw e;
    }
    return null;
  }) : await res.text();
  if (res.status === 401 && data?.signin) {
    // opened through the tunnel (ADR-140): its own sign-in page, then back here
    location.assign(`${data.signin}?next=${encodeURIComponent(location.pathname + location.search)}`);
  } else if (res.status === 401 && !path.startsWith('/api/login')) {
    onSignedOut?.();
  }
  if (res.status === 503 && data?.home) {
    onHomeAway?.(data);
  }
  if (!res.ok) {
    let message = (data && typeof data === 'object' && data.error) || (typeof data === 'string' && data.slice(0, 200)) || res.statusText;
    throw new ApiError(message, res.status, data);
  }
  return data as T;
}

export const get = <T = any>(path: string, signal?: AbortSignal) => api<T>(path, {signal});
export const post = <T = any>(path: string, body: unknown = {}) => api<T>(path, {method: 'POST', body});
export const patch = <T = any>(path: string, body: unknown = {}) => api<T>(path, {method: 'PATCH', body});
export const put = <T = any>(path: string, body: unknown = {}) => api<T>(path, {method: 'PUT', body});
export const del = <T = any>(path: string, body?: unknown) => api<T>(path, {method: 'DELETE', body});

/** What went wrong in words, without the sort of error the server puts in front of a failed job's ("ValueError: ..."). */
export function plainError(message: string | null | undefined): string {
  return String(message || '').replace(/^(?:[A-Z][A-Za-z]*(?:Error|Exception|Interrupt)): (?=\S)/, '');
}

export function qs(params: Record<string, string | number | boolean | null | undefined | (string | number)[]>) {
  let p = new URLSearchParams();
  for (let [k, v] of Object.entries(params)) {
    if (v == null || v === '' || v === false) {
      continue;
    }
    for (let one of Array.isArray(v) ? v : [v]) {
      p.append(k, String(one));
    }
  }
  let s = p.toString();
  return s ? '?' + s : '';
}

/** GET a path (null: nothing yet) and keep the answer; reload() fetches again. */
export function useApi<T = any>(path: string | null) {
  let [data, setData] = useState<T | undefined>(undefined);
  let [error, setError] = useState<ApiError | null>(null);
  let [loading, setLoading] = useState(!!path);
  let [tick, setTick] = useState(0);
  let current = useRef<string | null>(null);

  useEffect(() => {
    if (!path) {
      setLoading(false);
      return;
    }
    let ctl = new AbortController();
    current.current = path;
    setLoading(true);
    get<T>(path, ctl.signal).then(d => {
      if (current.current === path) {
        setData(d);
        setError(null);
        setLoading(false);
      }
    }, e => {
      if (e?.name !== 'AbortError') {
        setError(e instanceof ApiError ? e : new ApiError(String(e), 0));
        setLoading(false);
      }
    });
    return () => ctl.abort();
  }, [path, tick]);

  let reload = useCallback(() => setTick(t => t + 1), []);
  return {data, error, loading, reload, setData};
}

export function logActivity(action: 'view' | 'play' | 'download' | 'search', media_id?: number, detail?: unknown) {
  post('/api/activity', {action, media_id, detail}).catch(() => {});
}

// --------------------------------------------------------------------------- shapes
export interface FacetValue {
  value: string;
  count: number;
  selected: boolean;
  auto?: boolean;
  label?: string;  // shown instead of the value (the namespace facet's names)
}
export interface Facet {
  label: string;
  multi: boolean;
  values: FacetValue[];
}
export interface Snippet {
  idx: number;
  t0: number;
  speaker?: string;
  html: string;
}
export interface SearchHit {
  id: number;
  namespace?: string;       // from another namespace (searched across them): its id there, not here
  namespace_name?: string;
  path: string;
  name: string;
  dir: string;
  ext: string;
  duration: number | null;
  dated: number | null;
  has_video: number;
  size: number | null;
  kind: string;
  status: string;
  language: string | null;
  edited: number | null;
  /** conversation, mixed or music (null: not checked or set: a conversation) */
  class?: string | null;
  hits?: number;
  voices: string[];
  snippets: Snippet[];
  peaks: boolean;
  viewed?: number | null;
  title?: string | null;
  elsewhere?: {kind: string; ref: string; label: string; html: string}[];
  /** when it was transcribed (its result written), the file's modified (ns) and created times, when Fusion first saw
   * it, and how many speakers it has */
  transcribed?: number | null;
  mtime_ns?: number | null;
  birthtime?: number | null;
  first_seen?: number | null;
  speakers?: number;
  /** on a collection's page: it came into the collection since you last opened it */
  new?: boolean;
}
export interface SearchResponse {
  total: number;
  page: number;
  per_page: number;
  sort: string;
  q: string;
  results: SearchHit[];
  filters: Record<string, string[]>;
  facets: Record<string, Facet>;
  words?: string[];
  warning?: string;
  engine?: 'sonic' | 'sqlite';  // Sonic took part (words spelled otherwise found too)
  fuzzy?: boolean;              // ... asked for (exact=1: no)
  sonic?: boolean;              // Sonic runs here
  variants?: string[];          // the spellings Sonic found that aren't the words as written
  since?: number;               // one collection, since=: how many came into it after then, and whether they're first
  new?: number;
  new_first?: boolean;
}
export interface Segment {
  idx: number;
  t0: number;
  t1: number;
  speaker: string | null;
  language: string | null;
  text: string;
  translation: string | null;
}
export interface Speaker {
  id: number;
  label: string;
  seconds: number;
  turns: number;
  voice: string | null;
  auto: number;
}
export interface DocSummary {
  id: number;
  media_id?: number | null;
  file?: string | null;
  kind: string;
  title: string;
  workflow: string;
  model: string;
  created: number;
  prompt?: string;
  collection_id?: number | null;
  voice?: string | null;
  chars?: number;
}
export interface Doc extends DocSummary {
  content: string;
  meta?: any;
}
export interface FileDoc {
  media: Record<string, any> & {
    id: number;
    name: string;
    path: string;
    dir: string;
    duration: number | null;
    dated: number | null;
    language: string | null;
    kind: string;
    status: string;
    playable: boolean;
    exists: boolean;
    /** where it plays from: here, or (not here) its copy in a store or its remote, streamed; null: nowhere known */
    plays_from?: 'here' | 'copy' | null;
    has_video: number;
    size: number | null;
    edited: number | null;
    timings?: Record<string, number> | null;
    reused_from?: number | null;        // the same recording, done as this file: its transcript is this one's
    reused_from_name?: string | null;
    reused_parts?: {media_id: number; name: string; start: number; end: number; at: number; lines: number}[] | null;
    restore?: {steps?: string[]; sample_rate?: number} | null;   // repairs before transcribing
    quality?: Record<string, number> | null;                     // what was measured (what called for them)
    speech?: {noise_floor_db?: number; silence_threshold_db?: number; kept_s?: number; media_s?: number} | null;
  };
  speakers: Speaker[];
  segments: Segment[];
  ai_docs: DocSummary[];
  edits: number;
  edited_lines: number[];
  turns: {label: string; t0: number; t1: number}[];
  collections: {id: number; name: string; how?: string}[];
  names_changed: boolean;
  highlights?: Highlight[];
  notes?: {id: number; idx: number | null; t: number | null; text: string; highlight_id?: number | null; quote?: string | null; color?: string | null}[];
}
export interface Collection {
  id: number;
  name: string;
  description: string | null;
  rules: any;
  text?: string;
  created: number;
  updated: number;
  refreshed: number | null;
  members: number;
  seconds: number;
  error: string | null;
  added?: number;
  excluded?: number;
  ruled?: boolean;
  /** last opened (what came in after is new), how many came in since, starred (when) */
  seen_at?: number | null;
  new?: number;
  starred?: number | null;
  docs?: DocSummary[];
  chats?: ChatSummary[];
}
export interface ChatSummary {
  id: number;
  media_id: number | null;
  collection_id?: number | null;
  title: string;
  created: number;
  updated: number;
  questions?: number;
}
export interface ChatMessage {
  role: 'user' | 'assistant';
  content: string;
  meta: any;
  at: number;
}
export interface JobView {
  id: string;
  kind: string;
  title: string;
  status: 'running' | 'done' | 'failed' | 'cancelled';
  error: string;
  created: number;
  finished: number | null;
  result: any;
  events?: any[];
}
export interface Info {
  version: string;
  db: string;
  ai: {ready: boolean; problem: string; provider: string; model: string};
  watch: boolean;
  host: string;
}
