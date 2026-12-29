// Briefings (ADR-200): what the API says of one, and of what can be chosen about them.
import {useApi} from '../api';
import {useEvents} from '../events';

export type When = 'morning' | 'evening';
export interface Item {text: string; sub: string; time: string; href: string; say: string; todo: string | null; join: string | null}
export interface Part {id: string; title: string; lead: string; more: number; items: Item[]}
export interface Ready {on: boolean; at: string; days: number[]}
export interface Briefing {
  when: When; day: string; title: string; hello: string; bye: string; short: string; sections: Part[];
  text: string; script: string; seconds: number;
  /** Whether there's a calendar to look in. */
  calendars: boolean;
  episode: {making: boolean; made: {id: number; file: string; seconds: number} | null; error: string | null};
  ready: Ready;
}
export interface Host {name: string; voice: string}
export interface Choices {
  morning: Ready; evening: Ready; parts: {id: string; name: string; about: string; on: boolean}[];
  length: 'short' | 'usual' | 'long'; voices: 'one' | 'two' | 'talk'; hosts: Host[]; pace: number; keep: number;
  speakers: {id: string; name: string; language: string}[];
}

/** Left out, the one for the time of day. */
export function useBriefing(when?: When) {
  let res = useApi<Briefing>(`/api/briefing${when ? `?when=${when}` : ''}`);
  useEvents(ev => {
    if (ev?.type === 'todos') {
      res.reload();
    }
  });
  return res;
}

export const named = (w: When) => (w === 'morning' ? 'Morning' : 'Evening');
/** "about 2 minutes", or "less than a minute". */
export function long(seconds: number) {
  let n = Math.round(seconds / 60);
  return n < 1 ? 'less than a minute' : `about ${n} ${n === 1 ? 'minute' : 'minutes'}`;
}
