// Agents (ADR-205) as the API gives them, and how one is said in words.
import {daysWords} from '../flows/model';

export interface Starts {when: 'time' | 'every' | 'new' | 'hand'; at: string; days: string[]; every: number; unit: 'm' | 'h' | 'd'}
export interface Agent {title: string; about: string; starts: Starts; looks: string[]; search: string; may: string[]; check: boolean; endpoint: string}
export interface Did {what: 'todo' | 'note' | 'draft' | 'event' | 'tag'; id: string; words: string; href: string; error?: string; undone?: boolean}
export interface Time {
  run: string; at: number; title: string; message: string; things: number; trial?: boolean; would?: string[]; asked?: boolean; held?: string[]; did: Did[];
  approval?: {id: number; state: 'pending' | 'approved' | 'rejected' | 'withdrawn'; href: string};
}
export interface AgentRow {
  id: string; title: string; about: string; on: boolean; agent: Agent | null; changed: string | null;
  state: 'on' | 'off' | 'working' | 'waiting' | 'stuck'; error: {run: string; at: number; error: string | null} | null;
  waits: string | null; looked: number | null; last: Time | null;
}
export interface AgentOne extends AgentRow {times: Time[]; note: string; no_ai: string; better: string | null}
export interface Kind {id: string; name: string; about: string}
export interface Kinds {looks: Kind[]; may: Kind[]; brings: string[]; singly: string[]; ais: {id: string; label: string}[]; better: string | null}
export interface Agents extends Kinds {agents: AgentRow[]; starters: {id: string; about: string; agent: Agent}[]; no_ai: string}

/** Whether its job is done a letter at a time, which the small AI does well; the rest needs the larger one. */
export const singly = (a: Agent, k: Kinds) => !a.search.trim() && a.looks.every(l => k.singly.includes(l));

const UNITS = {m: 'minute', h: 'hour', d: 'day'};

/** When it works, as a sentence. */
export function whenWords(s: Starts): string {
  if (s.when === 'time') {
    let w = `${daysWords(s.days)} at ${s.at}`;
    return w[0].toUpperCase() + w.slice(1);
  }
  if (s.when === 'every') {
    return s.every === 1 ? `Every ${UNITS[s.unit]}` : `Every ${s.every} ${UNITS[s.unit]}s`;
  }
  return s.when === 'new' ? 'When something new comes in' : 'When you ask it';
}

export const BLANK: Agent = {
  title: '', about: '', starts: {when: 'time', at: '08:00', days: [], every: 6, unit: 'h'}, looks: ['email'], search: '', may: ['tell'], check: false, endpoint: ''
};

/** What was started on the list's page, for the page that finishes it. */
let begun: Agent | null = null;
export const begin = (a: Agent) => {
  begun = a;
};
export const started = () => begun;

/** What came of a time it worked, in a few words. */
export function outcome(t: Time): string {
  if (t.title) {
    return t.title;
  }
  let n = t.did.filter(d => !d.error).length;
  return n ? `${n} ${n === 1 ? 'thing' : 'things'} done` : t.would?.length ? 'It would do this' : 'Nothing needed doing';
}
