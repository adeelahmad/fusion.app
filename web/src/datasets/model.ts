// Datasets (plan P8): the API's shapes (/api/datasets…, /api/ontology…) and the words the pages use for them.

export interface Counts {
  kept: number;
  dropped: number;
  review: number;
  total: number;
  splits: Record<string, number>;
}

export interface VersionInfo {
  id: number;
  version: number;
  state: 'draft' | 'frozen' | string;
  digest: string | null;
  parent: number | null;
  recipe: {from?: number | null; runs?: {run: string; flow?: string | null}[]};
  counts: Counts;
  note: string | null;
  created: number | null;
  frozen: number | null;
  checked?: boolean;
  exports?: ExportInfo[];
}

export interface DatasetSummary {
  id: number;
  slug: string;
  title: string;
  description: string | null;
  task: string | null;
  license: string | null;
  created: number | null;
  updated: number | null;
  versions?: number | VersionInfo[];
  latest?: VersionInfo | null;
  draft?: number | null;
  exporters?: {format: string; title: string}[];
}

export interface BuiltinDataset {
  slug: string;
  title: string;
  description: string;
  task: string;
}

export interface MaskSpan {
  field: string;
  start: number;
  end: number;
  type: string;
  rule: string;
  how: string;
  mask: string;
}

export interface Source {
  resource: number | null;
  media: number | null;
  recording: string | null;
  idx0: number | null;
  idx1: number | null;
  t0: number | null;
  t1: number | null;
  steps: string[];
  models: Record<string, string>;
}

export interface RowInfo {
  id: number;
  digest: string;
  seq: number;
  split: string;
  state: 'review' | 'kept' | 'dropped' | string;
  note: string | null;
  kind: string;
  input: string;
  output: string;
  data: {context?: string; topics?: string[]; judge?: {grounded: number; useful: number; on_topic: number; score: number}};
  pii: MaskSpan[];
  resource: number | null;
  source: Source;
}

export interface ReviewGroup {
  resource: number;
  recording: string | null;
  media: number | null;
  name: string | null;
  waiting: number;
  gate: {run: string; item: number} | null;
}

export interface ReviewQueue {
  version: number | null;
  groups: ReviewGroup[];
  rows: RowInfo[];
  next: number | null;
  waiting: number;
  counts?: Counts;
}

export interface ExportFile {
  split: string;
  name: string;
  rows: number;
  bytes: number;
  sha256: string;
}

export interface ExportInfo {
  id: number;
  format: string;
  dir: string;
  files: ExportFile[];
  state: string;
  error: string | null;
  at: number | null;
}

export interface Decision {
  id: number;
  decision: 'keep' | 'drop';
  by: string;
  note: string | null;
  at: number;
  resource_id: number | null;
  row_id: number | null;
  digest: string | null;
  version: number | null;
}

export interface Topic {
  id: number;
  name: string;
  definition: string | null;
  keywords: string[] | string | null;
  area: string | null;
  state: 'proposed' | 'accepted' | 'rejected' | string;
  by: string | null;
}

/** The built-in flow that fills the first dataset. */
export const FIRST_FLOW = 'dataset-work-tech';

export const STATE_WORDS: Record<string, string> = {review: 'Waiting for you', kept: 'Kept', dropped: 'Dropped'};
export const STATE_TONES: Record<string, string> = {review: 'warn', kept: 'good', dropped: ''};
export const SPLIT_WORDS: Record<string, string> = {train: 'Train', validation: 'Validation', test: 'Test'};
export const BY_WORDS: Record<string, string> = {
  owner: 'you', gate: 'you, approving its recording', flow: 'the flow (no review before it)', freeze: 'freezing (left out)'
};
export const TOPIC_STATES: Record<string, string> = {proposed: 'Proposed', accepted: 'Accepted', rejected: 'Rejected'};

export function versionWords(v: VersionInfo | null | undefined): string {
  if (!v) {
    return 'no version yet';
  }
  return v.state === 'frozen' ? `version ${v.version}, frozen` : `version ${v.version}, a draft`;
}

/** A row's masks as the pages show them: the text in pieces, each mask its own piece. */
export function pieces(text: string): {text: string; mask: boolean}[] {
  let out: {text: string; mask: boolean}[] = [];
  let re = /\[[A-Z][A-Z0-9_]*(?:_[0-9a-f]{6})?\]/g;
  let at = 0;
  for (let m of text.matchAll(re)) {
    let i = m.index ?? 0;
    if (i > at) {
      out.push({text: text.slice(at, i), mask: false});
    }
    out.push({text: m[0], mask: true});
    at = i + m[0].length;
  }
  if (at < text.length) {
    out.push({text: text.slice(at), mask: false});
  }
  return out;
}

/** What a mask stands for, in words: `[PERSON_3f2a9c]` -> "a person (the same one wherever this mask is)". */
export function maskWords(mask: string): string {
  let inner = mask.replace(/^\[|\]$/g, '');
  let pseud = /_[0-9a-f]{6}$/.test(inner);
  let kind = (pseud ? inner.replace(/_[0-9a-f]{6}$/, '') : inner).toLowerCase();
  let words: Record<string, string> = {
    person: 'a person', place: 'a place', org: 'an organisation', email: 'an e-mail address', phone: 'a phone number',
    card: 'a card number', iban: 'a bank account (IBAN)', tfn: 'a tax file number', abn: 'a business number (ABN)',
    secret: 'a password or token', address: 'a street address'
  };
  let what = words[kind] || `masked (${kind})`;
  return pseud ? `${what}: the same one wherever this mask appears in the dataset` : `${what}, removed`;
}

export function keywordsOf(k: Topic['keywords']): string[] {
  if (Array.isArray(k)) {
    return k;
  }
  if (!k) {
    return [];
  }
  try {
    let v = JSON.parse(k);
    return Array.isArray(v) ? v.map(String) : [String(v)];
  } catch {
    return k.split(/[,\n]/).map(s => s.trim()).filter(Boolean);
  }
}

export function shortDigest(d: string | null | undefined): string {
  return d ? d.slice(0, 12) : '';
}
