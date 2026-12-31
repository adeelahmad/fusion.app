// The new Ask (ADR-016), served by Fusion's Rust front door at /api/ask: a model per question, the sources
// it may use (the recordings, the web, folders on this computer, earlier conversations), quick answers or
// deep research, budgets, and runs that can be stopped and continued from their last step. The recordings
// are searched by their words, their meaning or the knowledge graph (the model picks). Each conversation
// keeps its own settings, starting from the defaults (Settings › Ask).
import {get, post, put} from './api';
import type {JobEvent} from './jobs';

export interface AskEndpoint {
  id: string;
  label: string;
  provider: string;
  base_url: string;
  model: string;
  problem: string;
}

export interface AskBackend {
  name: string;
  label: string;
  usable: boolean;
  why: string;
  resting: number | null;
}

export interface AskFolder {
  id: string;
  label: string;
  path: string;
  ok: boolean;
}

/** quick: an answer; deep: research with a plan; collect: find every recording that fits and make a collection. */
export type AskDepth = 'quick' | 'deep' | 'collect';

/** The ways the recordings may be searched: their words, their meaning, the knowledge graph. */
export interface AskSearch {
  words: boolean;
  meaning: boolean;
  graph: boolean;
}

export const ALL_SEARCH: AskSearch = {words: true, meaning: true, graph: true};

export interface AskDefaults {
  depth: AskDepth;
  recordings: boolean;
  web: boolean;
  folders: string[];
  steps_quick: number;
  steps_deep: number;
  steps_collect?: number;
  minutes_quick: number;
  minutes_deep: number;
  minutes_collect?: number;
  pages: number;
  report: boolean;
  conversations?: boolean;
  search?: AskSearch;
}

/** The whole archive's index of meanings: how much is indexed, with which model, and its build. */
export interface AskMeaning {
  available?: boolean;
  model: string;
  recordings: number;
  indexed: number;
  /** files with text found in them (documents, emails, OCR), and how many are indexed */
  files?: number;
  files_indexed?: number;
  costs?: boolean;
  problem?: string;
  building?: boolean | {running: boolean; model?: string; done: number; total: number; indexed: number; files_done?: number; files_indexed?: number; passages: number; error: string; stopped: boolean; started: number; finished: number | null};
  /** every index kept side by side, one per embedding model (ADR-125), and the one search uses */
  indexes?: MeaningIndexInfo[];
  /** the local models an index can be added with ("fastembed:<model>") */
  local?: string[];
}

/** One index of meanings: the passages kept for one embedding model. */
export interface MeaningIndexInfo {
  model: string;
  recordings: number;
  files: number;
  passages: number;
  /** pictures, videos and sounds read into it (ADR-136) */
  media?: number;
  in_use: boolean;
  costs: boolean;
}

/** A plain name for an index's model id. */
export function indexName(model: string): string {
  let [kind, ...rest] = model.split(':');
  let name = kind === 'ai' ? rest.slice(1).join(':') : rest.join(':');
  let [base, adapter] = name.split('+');
  let known: Record<string, string> = {
    'google/embeddinggemma-2': 'EmbeddingGemma 2 (Google, on this computer)',
    'google/embeddinggemma-2-512d': 'EmbeddingGemma 2, smaller index (512 numbers a passage)',
    'google/embeddinggemma-2-256d': 'EmbeddingGemma 2, smallest index (256 numbers a passage)',
    'google/embeddinggemma-300m': 'EmbeddingGemma 300M (Google, on this computer; quicker, text only)',
    'sentence-transformers/paraphrase-multilingual-MiniLM-L12-v2': 'Multilingual MiniLM (on this computer, the model before)'
  };
  let label = known[base] ?? (kind === 'ai' ? `${base} (${rest[0]})` : `${base} (on this computer)`);
  return adapter ? `${label}, through the adapter ${adapter}` : label;
}

export interface AskOptions {
  ai: {ready: boolean; problem: string; provider: string; model: string};
  endpoints: AskEndpoint[];
  default: {endpoint: string; model: string};
  fallback: {endpoint: string; model: string} | null;
  sources: {
    recordings: {available: boolean; count?: number; problem?: string};
    web: {backends: AskBackend[]};
    folders: AskFolder[];
    meaning?: AskMeaning;
    graph?: {available: boolean; entities: number};
    conversations?: {count: number};
  };
  defaults: AskDefaults;
  limits: {steps: [number, number]; minutes: [number, number]; pages: [number, number]};
  /** conversations get a shell (a microVM bound to their own folders) */
  sandbox?: boolean;
  /** the machines a shell can run on: this one and the compute nodes (ADR-100) */
  machines?: {place: string; name: string; ready: boolean; note: string}[];
  settings_problem?: string | null;
}

/** What a question is asked with: its conversation's settings. */
export interface AskChoice {
  endpoint: string;
  model: string;
  recordings: boolean;
  web: boolean;
  folders: string[];
  depth: AskDepth;
  steps: number;
  minutes: number;
  pages: number;
  report: boolean;
  /** earlier conversations as a source (off unless allowed) */
  conversations: boolean;
  search: AskSearch;
  /** folders on this computer added to this conversation alone (whole paths); its tools read only inside them */
  dirs?: string[];
  /** the shell may change this conversation's own folders (read only unless allowed) */
  sandbox_write?: boolean;
  /** where the shell runs: '' (the default in Settings › Sandboxes), 'here' or 'node:<id>' (ADR-100) */
  sandbox_on?: string;
  /** the AI may fix transcripts and the knowledge graph in this conversation (off unless allowed) */
  fixes?: boolean;
}

/** A file attached to a question: kept with its conversation, readable by the AI from then on. */
export interface AskAttachment {
  name: string;
  /** base64 */
  data: string;
  size: number;
}

/** A file as an attachment (read in the browser, sent with the question). */
export function readAttachment(f: File): Promise<AskAttachment> {
  return new Promise((resolve, reject) => {
    let r = new FileReader();
    r.onload = () => {
      let url = String(r.result || '');
      resolve({name: f.name, data: url.slice(url.indexOf(',') + 1), size: f.size});
    };
    r.onerror = () => reject(new Error(`${f.name} couldn't be read`));
    r.readAsDataURL(f);
  });
}

export interface AskSource {
  kind: 'recording' | 'document' | 'web' | 'file' | 'conversation';
  id?: number;
  about?: string;
  media_id?: number | null;
  collection_id?: number | null;
  name?: string;
  n?: number;
  url?: string;
  title?: string;
  path?: string;
  lines?: number[];
  read?: boolean;
}

export interface AskResult {
  answer: string;
  sources: AskSource[];
  chat_id: number | null;
  tool_calls: number;
  pages: number;
  status: 'complete' | 'budget' | 'stopped' | 'failed';
  cut: string;
  model: string;
  endpoint: string;
  fell_back: boolean;
  plan: string[];
  report_id: number | null;
  error: string;
  found: number;
  /** building a collection: the one made (null when nothing fitted, or not building one) */
  collection?: {id: number; name: string; count: number} | null;
  picked?: number;
}

export interface AskRun {
  id: string;
  status: 'running' | 'done' | 'failed' | 'cancelled';
  state: string;
  error: string;
  result: AskResult | null;
  resumable: boolean;
  attempt: number;
  chat_id: number;
}

export const askOptions = () => get<AskOptions>('/api/ask/options');
export const askModels = (endpoint: string, refresh = false) =>
  get<{endpoint: string; models: string[]; current: string; problem?: string}>(`/api/ask/models?endpoint=${encodeURIComponent(endpoint)}${refresh ? '&refresh=1' : ''}`);
/** Whose a conversation is: a collection's or a recording's (searched, read and listed only within it). */
export interface AskScope {
  collection_id?: number;
  file_id?: number;
}
export const startAsk = (body: AskChoice & AskScope & {question: string; chat_id: number | null; instead_of?: number; attachments?: {name: string; data: string}[]; assistant?: boolean; act?: boolean}) =>
  post<{run: string; chat_id: number; attempt?: number; attachments?: {name: string; size: number; text: boolean}[]}>('/api/ask', body);
export const stopAsk = (id: string) => post(`/api/ask/runs/${encodeURIComponent(id)}/stop`);
export const retryAsk = (id: string, body: Partial<{endpoint: string; model: string; steps: number; minutes: number; pages: number}> = {}) =>
  post<{run: string; chat_id: number; attempt: number}>(`/api/ask/runs/${encodeURIComponent(id)}/retry`, body);
export const askRun = (id: string) => get<AskRun>(`/api/ask/runs/${encodeURIComponent(id)}`);
export const askSettings = () => get<any>('/api/ask/settings');
export const saveAskSettings = (body: any) => put<any>('/api/ask/settings', body);
export const testAsk = (body: {web?: string; endpoint?: string; folder?: string}) => post<{ok: boolean; message: string}>('/api/ask/settings/test', body);

/** A conversation's settings (the defaults with its own over them; 0: a new conversation's). */
export interface ChatSettings {
  chat_id: number;
  settings: AskChoice;
  saved: boolean;
  defaults: AskChoice;
  scope: {file_id: number | null; collection_id: number | null} | null;
}
export const chatSettings = (chat: number) => get<ChatSettings>(`/api/ask/chats/${chat}/settings`);
export const saveChatSettings = (chat: number, settings: Partial<AskChoice>) => put<ChatSettings>(`/api/ask/chats/${chat}/settings`, {settings});
export const meaningStatus = () => get<AskMeaning>('/api/ask/meaning');
export const buildMeaning = (force = false, index?: string) => post<AskMeaning>('/api/ask/meaning/build', index ? {force, index} : {force});
export const removeMeaningIndex = (index: string) => post<AskMeaning>('/api/ask/meaning/remove', {index});
/** Search by meaning uses this index from now on (the embedding settings point at its model). */
export const pickMeaningIndex = (index: string) => {
  let [kind, ...rest] = index.split(':');
  let model = kind === 'ai' ? rest.slice(1).join(':') : rest.join(':');
  return post('/api/settings', {embed_provider: kind === 'ai' ? 'ai' : 'fastembed', embed_model: model});
};
export const stopMeaning = () => post<AskMeaning>('/api/ask/meaning/stop');

/** A choice as the server keeps it, made whole (what's missing from the defaults). */
export function choiceOf(s: Partial<AskChoice>, fallback: AskChoice): AskChoice {
  return {
    ...fallback,
    ...Object.fromEntries(Object.entries(s).filter(([, v]) => v != null)),
    search: {...ALL_SEARCH, ...fallback.search, ...(s.search || {})}
  } as AskChoice;
}

/** A new conversation's settings: the defaults, with their model. */
export function defaultChoice(o: AskOptions): AskChoice {
  let d = o.defaults;
  let endpoint = o.endpoints.some(e => e.id === o.default.endpoint) ? o.default.endpoint : 'main';
  return {
    endpoint,
    model: o.default.model || o.endpoints.find(e => e.id === endpoint)?.model || '',
    recordings: d.recordings && o.sources.recordings.available,
    web: d.web,
    folders: d.folders.filter(f => o.sources.folders.some(x => x.id === f)),
    depth: d.depth,
    ...budgetFor(d, d.depth),
    pages: d.pages,
    report: d.report,
    conversations: !!d.conversations,
    search: {...ALL_SEARCH, ...(d.search || {})}
  };
}

/** Where an earlier conversation is: Ask's own, a recording's, a collection's. */
export function conversationHref(s: AskSource) {
  if (s.media_id) {
    return `/file/${s.media_id}`;
  }
  if (s.collection_id) {
    return `/collections/${s.collection_id}`;
  }
  return `/chats/${s.id}`;
}

/** Follow a run's events until it ends (the stream picks up where it was after a drop); resolves with the run. */
export function followAsk(id: string, onEvent: (ev: JobEvent) => void, signal?: AbortSignal): Promise<AskRun> {
  return new Promise((resolve, reject) => {
    let es = new EventSource(`/api/ask/runs/${encodeURIComponent(id)}/events`, {withCredentials: true});
    let done = false;
    let finish = async () => {
      if (done) {
        return;
      }
      done = true;
      es.close();
      try {
        resolve(await askRun(id));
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
      onEvent(ev);
    };
    es.onerror = () => {
      // EventSource comes back by itself (with the last event's id); when it gave up, ask how the run is
      if (done || es.readyState !== EventSource.CLOSED) {
        return;
      }
      let poll = async () => {
        if (done) {
          return;
        }
        try {
          let r = await askRun(id);
          if (r.status !== 'running') {
            done = true;
            resolve(r);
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

/** [W3], [F2] and [C1] in an answer as links to its sources (recordings' [#12 @ 00:03:21] are the Markdown's own). */
export function linkSources(md: string, sources: AskSource[] | undefined) {
  // a file Fusion took in, by its number: its page
  md = md.replace(/\[(x\d+)( p\.\d+)?\](?!\()/g, (_, ref: string, page = '') => `[${ref}${page}](/resource/${ref})`);
  if (!sources?.length) {
    return md;
  }
  let kinds: Record<string, AskSource['kind']> = {W: 'web', F: 'file', C: 'conversation'};
  return md.replace(/\[(W|F|C)(\d+)\](?!\()/g, (whole, kind: string, n: string) => {
    let s = sources.find(x => x.kind === kinds[kind] && x.n === Number(n));
    if (!s) {
      return whole;
    }
    if (kind === 'W' && s.url) {
      return `[${kind}${n}](${s.url})`;
    }
    return kind === 'C' ? `[${kind}${n}](${conversationHref(s)})` : `\`${kind}${n}\``;
  });
}

/** The steps and minutes a depth starts with. */
export function budgetFor(d: AskDefaults, depth: AskDepth): {steps: number; minutes: number} {
  if (depth === 'collect') {
    return {steps: d.steps_collect || Math.max(60, d.steps_deep * 4), minutes: d.minutes_collect || 30};
  }
  return depth === 'deep' ? {steps: d.steps_deep, minutes: d.minutes_deep} : {steps: d.steps_quick, minutes: d.minutes_quick};
}
