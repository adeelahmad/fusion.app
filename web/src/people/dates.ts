// Birthdays and other days of people (ADR-193): what the API says of one, and the few words about it used everywhere.
import {qs, useApi} from '../api';
import {useEvents} from '../events';

export interface PersonDate {
  id: number; ref: string; person: string; kind: 'birthday' | 'anniversary' | 'other'; name: string; title: string; date: string;
  year: number | null; month: number; day: number; note: string | null; remind: number; next: string | null; in_days: number | null; turns: number | null;
}
export interface MaybeDate {person: string; date: string; from: {ref: string; title: string}}
export interface Dates {items: PersonDate[]; suggested: MaybeDate[]; today: string}

/** Read again when any of them changes, wherever it was changed. */
export function useDates(params: Record<string, string | number | null | undefined> | null) {
  let res = useApi<Dates>(params ? `/api/dates${qs(params)}` : null);
  useEvents(ev => {
    if (ev?.type === 'dates' || ev?.type === 'papers') {
      res.reload();
    }
  });
  return res;
}

export const whoseIs = (name: string) => `${name}${name.endsWith('s') ? '’' : '’s'}`;
export const MONTHS = ['January', 'February', 'March', 'April', 'May', 'June', 'July', 'August', 'September', 'October', 'November', 'December'];

/** "3 April 1990", or "3 April" when the year isn't known. */
export const dayIn = (d: {year: number | null; month: number; day: number}) => `${d.day} ${MONTHS[d.month - 1]}${d.year ? ` ${d.year}` : ''}`;
export function readDay(date: string) {
  let [y, m, d] = date.split('-').map(Number);
  return {year: y || null, month: m, day: d};
}
/** "Omar’s birthday", "Omar’s first day at school". */
export const called = (d: Pick<PersonDate, 'person' | 'kind' | 'title'>) => `${whoseIs(d.person)} ${d.kind === 'other' ? d.title : d.title.toLowerCase()}`;
export const away = (n: number | null) => (n == null ? '' : n === 0 ? 'Today' : n === 1 ? 'Tomorrow' : n < 60 ? `In ${n} days` : `In ${Math.round(n / 30.4)} months`);
export const turns = (d: PersonDate) => (d.turns == null ? '' : d.kind === 'birthday' ? `turns ${d.turns}` : d.turns > 1 ? `${d.turns} years` : '');
