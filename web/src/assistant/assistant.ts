// The assistant (ADR-129): the chat docked on every page, where every app action is a tool for the AI, under a
// permission mode. These are its calls; the dock is AssistantDock.tsx, the settings AssistantSettings.tsx.
import {get, post, put} from '../api';

export type AssistantMode = 'ask' | 'autopilot' | 'everything';

export interface Question {
  type: 'permission';
  id: string;
  chat: number | null;
  tool: string;
  label: string;
  args: any;
  risk: 'read' | 'local' | 'change' | 'destructive' | 'paid';
  says: string;
  at: number;
  /** "Allow for this conversation" is offered (not for a paid step). */
  for_chat: boolean;
  local: boolean;
  /** A plan shown before it runs: its goal and steps. */
  kind?: 'plan';
  goal?: string;
  steps?: {tool: string; does: string; risk: Question['risk']; known: boolean}[];
}

export interface AssistantOverview {
  mode: AssistantMode;
  modes: {id: AssistantMode; label: string; about: string}[];
  pending: Question[];
  actions: number;
  routes: number;
}

export interface ActionInfo {
  name: string;
  area: string;
  summary: string;
  method: string;
  path: string;
  risk: Question['risk'];
  undo: string | null;
}

export const MODE_LABELS: Record<AssistantMode, string> = {
  ask: 'Ask for everything',
  autopilot: 'Autopilot',
  everything: 'Allow everything'
};

export const overview = () => get<AssistantOverview>('/api/assistant');
export const setMode = (mode: AssistantMode) => put<{mode: AssistantMode}>('/api/assistant', {mode});
export const answerQuestion = (id: string, answer: 'once' | 'chat' | 'no', note?: string) =>
  post(`/api/assistant/permissions/${encodeURIComponent(id)}`, {answer, note});
export const undoStep = (id: string) => post(`/api/assistant/steps/${encodeURIComponent(id)}/undo`, {});

/** The questions still waiting among a run's events: asked, and not answered yet. */
export function waiting(events: {type: string; id?: string}[]): Question[] {
  let done = new Set(events.filter(e => e.type === 'permission.done').map(e => e.id));
  return events.filter(e => e.type === 'permission' && !done.has(e.id)) as unknown as Question[];
}

const KEY = 'fusion.assistant';

/** The dock's own state, kept in this browser: open or not, and the conversation it shows. */
export function kept(): {open: boolean; chat: number | null} {
  try {
    let v = JSON.parse(localStorage.getItem(KEY) || '{}');
    return {open: !!v.open, chat: typeof v.chat === 'number' ? v.chat : null};
  } catch {
    return {open: false, chat: null};
  }
}

export function keep(patch: Partial<{open: boolean; chat: number | null}>) {
  try {
    localStorage.setItem(KEY, JSON.stringify({...kept(), ...patch}));
  } catch {
    // private windows may refuse: the dock just forgets
  }
}
