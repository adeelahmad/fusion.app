// Calendars (ADR-201): what the API says of them, and the few words about days and times used on the page.
import {qs, useApi} from '../api';
import {MONTHS} from '../people/dates';

export type Colour = 'blue' | 'green' | 'orange' | 'purple' | 'red' | 'teal' | 'pink' | 'grey';
export const COLOURS: Colour[] = ['blue', 'green', 'orange', 'purple', 'red', 'teal', 'pink', 'grey'];

export interface Calendar {
  id: string; name: string; colour: Colour; kind: 'address' | 'file' | 'own' | 'email'; host: string; on: boolean;
  every: number; checked: number | null; error: string | null;
}
export interface Guest {name: string; email: string; said: string}
export interface CalEvent {
  id: string; calendar: string; calendar_name: string; colour: Colour; title: string; place: string; notes: string;
  link: string | null; organizer: string | null; people: Guest[];
  /** Where the person is: 2026-12-29T09:30, or a day when it's on all day. */
  start: string; end: string; day: string; last: string; all_day: boolean; repeats: boolean; own: string | null;
}
/** One of the person's own events, as it's kept. */
export interface Own {
  id: string; title: string; start: string; end: string; place: string; notes: string; link: string; repeats: string; until: string;
}
export interface Invitation {id: string; from: string; event: CalEvent}
export interface CalendarView {
  today: string; zone: string; from: string; to: string; calendars: Calendar[]; events: CalEvent[]; invitations: Invitation[];
  mine: Record<string, Own>;
}

export const useCalendar = (from: string, to: string) => useApi<CalendarView>(`/api/calendar${qs({from, to})}`);

const two = (n: number) => String(n).padStart(2, '0');
export const DAYS = ['Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday', 'Saturday', 'Sunday'];

export const toDate = (day: string) => {
  let [y, m, d] = day.slice(0, 10).split('-').map(Number);
  return new Date(y, m - 1, d);
};
export const toDay = (d: Date) => `${d.getFullYear()}-${two(d.getMonth() + 1)}-${two(d.getDate())}`;
export const today = () => toDay(new Date());
export function plus(day: string, n: number) {
  let d = toDate(day);
  d.setDate(d.getDate() + n);
  return toDay(d);
}
/** 0 is Monday. */
export const weekday = (day: string) => (toDate(day).getDay() + 6) % 7;
/** "Tuesday, 29 December". */
export function longDay(day: string) {
  let d = toDate(day);
  return `${DAYS[weekday(day)]}, ${d.getDate()} ${MONTHS[d.getMonth()]}`;
}
export const monthName = (day: string) => `${MONTHS[Number(day.slice(5, 7)) - 1]} ${day.slice(0, 4)}`;
/** The weeks a month's page shows, Monday first: whole weeks around it. */
export function monthDays(day: string) {
  let first = `${day.slice(0, 7)}-01`;
  let from = plus(first, -weekday(first));
  let out: string[] = [];
  for (let d = from; out.length % 7 || out.length === 0 || d.slice(0, 7) === first.slice(0, 7); d = plus(d, 1)) {
    out.push(d);
  }
  return out;
}

/** "09:30 – 10:00", "All day", or until when, for one of the days it's on. */
export function hours(e: CalEvent, day = e.day): string {
  if (e.all_day) {
    return e.last > e.day ? (e.last > day ? `Until ${longDay(e.last)}` : 'Last day') : 'All day';
  }
  let from = e.start.slice(11);
  let to = e.end.slice(11);
  if (e.end.slice(0, 10) !== e.start.slice(0, 10)) {
    return day === e.day ? `From ${from}` : day === e.last ? `Until ${to}` : 'All day';
  }
  return from === to ? from : `${from} – ${to}`;
}

export const on = (events: CalEvent[], day: string) => events.filter(e => e.day <= day && day <= e.last);
export const REPEATS: [string, string][] = [['', 'Never'], ['daily', 'Every day'], ['weekdays', 'Every weekday'], ['weekly', 'Every week'], ['fortnightly', 'Every 2 weeks'], ['monthly', 'Every month'], ['yearly', 'Every year']];
