// Calendars (ADR-201, ADR-202): what the API says of them, and the arithmetic of days and times the page is drawn with.
import {del, post, put, qs, useApi} from '../api';
import {MONTHS} from '../people/dates';
import {oops, told} from '../people/paperwork';

export type Colour = 'blue' | 'green' | 'orange' | 'purple' | 'red' | 'teal' | 'pink' | 'grey';
export const COLOURS: Colour[] = ['blue', 'green', 'orange', 'purple', 'red', 'teal', 'pink', 'grey'];

export interface Calendar {
  id: string; name: string; colour: Colour; kind: 'address' | 'file' | 'own' | 'local' | 'email' | 'birthdays' | 'todos' | 'caldav'; host: string; on: boolean;
  every: number; checked: number | null; error: string | null; account: string; writes: boolean; remind: boolean;
}
export interface Account {id: string; kind: string; user: string; name: string; error: string}
export interface Guest {name: string; email: string; said: string}
export interface CalEvent {
  /** One of its times; `event`: the event itself, null for a birthday or a to-do. */
  id: string; event: string | null; kind?: 'birthday' | 'todo'; ref?: string; href?: string;
  calendar: string; calendar_name: string; colour: Colour; title: string; place: string; notes: string;
  link: string | null; organizer: string | null; /** The person asks its guests. */ mine: boolean; people: Guest[];
  /** Where the person is: 2026-12-29T09:30, or a day when it's on all day. */
  start: string; end: string; day: string; last: string; all_day: boolean; repeats: boolean; free: boolean;
  /** Which of its times it is, as the API takes it. */
  time?: number;
  /** It can be changed; it waits to be sent; what went wrong; what the person answered. */
  writes: boolean; waits: boolean; error: string; said: string | null; remind: number[];
  turns?: number | null; person?: string; late?: boolean;
}
/** An event as its form has it. */
export interface Form {
  id?: string; calendar?: string; title: string; start: string; end: string; place: string; notes: string; link: string;
  repeats: string; rule: string; until: string; count: number; remind: number[]; free: boolean; guests: string[];
}
export interface Invitation {id: string; from: string; event: CalEvent}
export interface CalendarView {
  today: string; zone: string; from: string; to: string; calendars: Calendar[]; first: string; accounts: Account[];
  events: CalEvent[]; invitations: Invitation[]; busy: boolean;
}
export interface FoundEvent {
  id: string; calendar_name: string; colour: Colour; title: string; place: string; day: string; clock: string; repeats: number;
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

// ---------------------------------------------------------------------------------------------- changes

export type Scope = 'one' | 'following' | 'all';
interface Changed {event: {id: string}; undo: string | null; letters?: number; problem?: string | null}
const which = (e: CalEvent, scope?: Scope) => qs({calendar: e.calendar, scope, time: scope && scope !== 'all' ? e.time : undefined});

/** Says it's done, with the way back. (Letters wait a few seconds: taken back by then, they don't go.) */
const done = (r: Changed, text: string, after: () => void) => {
  r.problem ? oops(r.problem) : told(r.letters ? `${text} An email goes to the guests.` : text, r.undo ? () => post('/api/calendar/undo', {undo: r.undo, tell: true}).then(after) : undefined);
  after();
};
export const create = (b: object, after: () => void) => post<Changed>('/api/calendar/events', b).then(r => done(r, 'It’s on your calendar.', after));
/** `from`: when the time that was pressed starts, so a change of all of them moves each by as much. */
export const change = (e: CalEvent, b: object, scope: Scope | undefined, after: () => void) =>
  put<Changed>(`/api/calendar/events/${e.event}${which(e, scope)}`, {from: e.start, ...b}).then(r => done(r, 'Saved.', after));
export const remove = (e: CalEvent, scope: Scope | undefined, after: () => void) =>
  del<Changed>(`/api/calendar/events/${e.event}${qs({calendar: e.calendar, scope, time: scope && scope !== 'all' ? e.time : undefined, tell: e.people.length ? true : undefined})}`).then(r => done(r, 'It’s deleted.', after), oops);
export const answer = (e: CalEvent, said: string, scope: Scope | undefined, after: () => void) =>
  post<Changed>(`/api/calendar/events/${e.event}/answer${which(e, scope)}`, {said}).then(r => done(r, 'Your answer is saved.', after), oops);

/** What guests see of an event: a change of anything else goes without a word. */
const SEEN = ['title', 'start', 'end', 'place', 'link', 'notes', 'repeats', 'rule', 'until', 'count', 'guests', 'calendar'];
export const seen = (b: object) => Object.keys(b).some(k => SEEN.includes(k));
/** "Ann Lee, Tom and 2 others". */
export function several(names: string[]) {
  let few = names.length > 4 ? [...names.slice(0, 3), `${names.length - 3} others`] : names;
  return few.length > 1 ? `${few.slice(0, -1).join(', ')} and ${few[few.length - 1]}` : few[0] || '';
}

// ---------------------------------------------------------------------------------------------- where things go

export type View = 'day' | 'week' | 'month' | 'year' | 'schedule';
export const VIEWS: [View, string, string][] = [['day', 'Day', 'd'], ['week', 'Week', 'w'], ['month', 'Month', 'm'], ['year', 'Year', 'y'], ['schedule', 'Schedule', 'a']];
/** How many days the schedule shows at first, and each time more are asked for. */
export const AHEAD = 60;

export const daysFrom = (day: string, n: number) => Array.from({length: n}, (_, i) => plus(day, i));
/** The days a view shows, around one of them; a phone shows three in place of a week. */
export function daysOf(view: View, day: string, phone: boolean, more = 0): string[] {
  switch (view) {
    case 'day': return [day];
    case 'week': return phone ? daysFrom(day, 3) : daysFrom(plus(day, -weekday(day)), 7);
    case 'month': return monthDays(day);
    case 'year': return [`${day.slice(0, 4)}-01-01`, `${day.slice(0, 4)}-12-31`];
    default: return daysFrom(day, AHEAD * (1 + more));
  }
}
/** The day a view goes to, one step on or back. */
export function step(view: View, day: string, n: number, phone: boolean): string {
  if (view === 'month' || view === 'year') {
    let to = new Date(Number(day.slice(0, 4)) + (view === 'year' ? n : 0), Number(day.slice(5, 7)) - 1 + (view === 'month' ? n : 0), 1);
    let first = toDay(to);
    return first.slice(0, 7) === today().slice(0, 7) ? today() : first;
  }
  return plus(day, n * (view === 'day' ? 1 : view === 'week' ? (phone ? 3 : 7) : 14));
}
/** What a view is of: "January 2027", "28 Dec 2026 – 3 Jan 2027". */
export function titleOf(view: View, days: string[], day: string): string {
  if (view === 'year') {
    return day.slice(0, 4);
  }
  if (view === 'day') {
    return `${longDay(day)} ${day.slice(0, 4)}`;
  }
  if (view === 'month' || view === 'schedule') {
    return monthName(day);
  }
  let [a, b] = [days[0], days[days.length - 1]];
  let short = (d: string) => MONTHS[Number(d.slice(5, 7)) - 1].slice(0, 3);
  return a.slice(0, 7) === b.slice(0, 7) ? monthName(a) : `${short(a)}${a.slice(0, 4) === b.slice(0, 4) ? '' : ` ${a.slice(0, 4)}`} – ${short(b)} ${b.slice(0, 4)}`;
}

export const minutes = (t: string) => Number(t.slice(11, 13)) * 60 + Number(t.slice(14, 16));
export const clock = (m: number) => `${two(Math.floor(m / 60))}:${two(m % 60)}`;
/** A moment, some minutes after a day began (or before, or on a later one). */
export function moment(day: string, m: number) {
  let n = Math.floor(m / 1440);
  return `${n ? plus(day, n) : day}T${clock(m - n * 1440)}`;
}
/** Minutes from one moment to another. */
export const between = (a: string, b: string) => Math.round((toDate(b).getTime() - toDate(a).getTime()) / 86400000) * 1440 + minutes(b) - minutes(a);
/** Whether it goes in the row above the hours: on all day, or for a day and longer. */
export const across = (e: CalEvent) => e.all_day || between(e.start, e.end) >= 1440;

/** One event's part of a day, side by side with those at the same time. */
export interface Block {e: CalEvent; from: number; to: number; col: number; cols: number}
export function blocks(events: CalEvent[], day: string): Block[] {
  let all = on(events, day).filter(e => !across(e)).map(e => {
    let from = e.start.slice(0, 10) === day ? minutes(e.start) : 0;
    let to = e.end.slice(0, 10) === day ? minutes(e.end) : 1440;
    // (a short one is still tall enough to read and press)
    return {e, from: Math.min(from, 1440 - 24), to: Math.max(to, Math.min(from, 1440 - 24) + 24), col: 0, cols: 1};
  }).sort((a, b) => a.from - b.from || b.to - a.to);
  let out: Block[] = [];
  let group: Block[] = [];
  let end = -1;
  let close = () => {
    let cols = Math.max(0, ...group.map(b => b.col)) + 1;
    group.forEach(b => { b.cols = cols; });
    group = [];
  };
  for (let b of all) {
    if (b.from >= end) {
      close();
    }
    let taken = new Set(group.filter(g => g.to > b.from).map(g => g.col));
    while (taken.has(b.col)) {
      b.col++;
    }
    group.push(b);
    out.push(b);
    end = Math.max(end, b.to);
  }
  close();
  return out;
}

/** One event's bar over the days of a row, and which line of the row it's on. */
export interface Bar {e: CalEvent; from: number; days: number; line: number; begins: boolean; ends: boolean}
export function bars(events: CalEvent[], days: string[], which: (e: CalEvent) => boolean = () => true): Bar[] {
  let [first, last] = [days[0], days[days.length - 1]];
  let lines: number[][] = [];
  let long = (e: CalEvent) => between(`${e.day}T00:00`, `${e.last}T00:00`);
  return events.filter(e => which(e) && e.day <= last && e.last >= first)
    .sort((a, b) => Number(across(b)) - Number(across(a)) || long(b) - long(a) || (a.start < b.start ? -1 : a.start > b.start ? 1 : 0))
    .map(e => {
      let from = Math.max(0, days.indexOf(e.day));
      let to = e.last > last ? days.length - 1 : days.indexOf(e.last);
      let line = 0;
      let free = (l: number) => !lines[l]?.some(d => d >= from && d <= to);
      while (!free(line)) {
        line++;
      }
      (lines[line] ||= []).push(...Array.from({length: to - from + 1}, (_, i) => from + i));
      return {e, from, days: to - from + 1, line, begins: e.day >= first, ends: e.last <= last};
    });
}

// ---------------------------------------------------------------------------------------------- in words

/** How a screen reader says one: "Lunch, 13:00 – 14:00, Friday, 8 January, Family". */
export function said(e: CalEvent, day = e.day): string {
  let answer = e.said === '' ? 'not answered yet' : e.said === 'declined' ? 'you said no' : '';
  return [e.title, hours(e, day), longDay(day), e.place, e.calendar_name, answer].filter(Boolean).join(', ');
}

/** "Friday, 8 January 2027, 13:00 – 14:00", "Friday, 8 January – Sunday, 10 January 2027". */
export function whenOf(e: {start: string; end: string}): string {
  let [a, b] = [e.start.slice(0, 10), (e.end || e.start).slice(0, 10)];
  let year = (d: string) => ` ${d.slice(0, 4)}`;
  if (e.start.length === 10) {
    return a === b ? `${longDay(a)}${year(a)}` : `${longDay(a)}${a.slice(0, 4) === b.slice(0, 4) ? '' : year(a)} – ${longDay(b)}${year(b)}`;
  }
  let [from, to] = [e.start.slice(11), e.end.slice(11)];
  return a === b ? `${longDay(a)}${year(a)}, ${from}${from === to ? '' : ` – ${to}`}` : `${longDay(a)}, ${from} – ${longDay(b)}${year(b)}, ${to}`;
}

const CODES = ['MO', 'TU', 'WE', 'TH', 'FR', 'SA', 'SU'];
export interface Every {n: number; unit: 'DAILY' | 'WEEKLY' | 'MONTHLY' | 'YEARLY'; on: number[]}
/** A rule the form can show; null: one with more in it, which stays as it is. */
export function every(rule: string): Every | null {
  let parts = new Map(rule.split(';').filter(Boolean).map(p => p.split('=') as [string, string]));
  let days = (parts.get('BYDAY') || '').split(',').filter(Boolean);
  let known = [...parts.keys()].every(k => ['FREQ', 'INTERVAL', 'BYDAY', 'WKST'].includes(k)) && days.every(d => CODES.includes(d)) && (!days.length || parts.get('FREQ') === 'WEEKLY');
  return known ? {n: Number(parts.get('INTERVAL') || 1), unit: (parts.get('FREQ') || 'WEEKLY') as Every['unit'], on: days.map(d => CODES.indexOf(d))} : null;
}
export const ruleOf = (e: Every) => [`FREQ=${e.unit}`, e.n > 1 && `INTERVAL=${e.n}`, e.unit === 'WEEKLY' && e.on.length && `BYDAY=${[...e.on].sort().map(d => CODES[d]).join(',')}`].filter(Boolean).join(';');
export const UNITS: Record<Every['unit'], string> = {DAILY: 'day', WEEKLY: 'week', MONTHLY: 'month', YEARLY: 'year'};

const NTH: Record<string, string> = {1: 'first', 2: 'second', 3: 'third', 4: 'fourth', '-1': 'last'};
/** "FREQ=MONTHLY;BYDAY=1TH": "Every month on the first Thursday". */
function monthly(rule: string): string {
  let m = /^FREQ=MONTHLY;BYDAY=(-?\d)([A-Z]{2})$/.exec(rule);
  return m && NTH[m[1]] ? `Every month on the ${NTH[m[1]]} ${DAYS[CODES.indexOf(m[2])]}` : 'In its own way';
}

/** "Every 3 weeks on Monday and Friday, until 30 June 2027". */
export function repeatsOf(f: Pick<Form, 'repeats' | 'rule' | 'until' | 'count'>): string {
  if (!f.repeats) {
    return '';
  }
  let e = f.repeats === 'custom' ? every(f.rule) : null;
  let days = e?.on.map(d => DAYS[d]) || [];
  let how = f.repeats !== 'custom' ? REPEATS.find(([v]) => v === f.repeats)?.[1] || 'Yes'
    : e ? `Every ${e.n > 1 ? `${e.n} ${UNITS[e.unit]}s` : UNITS[e.unit]}${days.length ? ` on ${days.length > 1 ? `${days.slice(0, -1).join(', ')} and ` : ''}${days[days.length - 1]}` : ''}` : monthly(f.rule);
  return `${how}${f.count ? `, ${f.count} times` : f.until ? `, until ${longDay(f.until)} ${f.until.slice(0, 4)}` : ''}`;
}

/** "10 minutes before", and for an event on all day "The day before at 09:00". */
export function remindOf(m: number, allDay: boolean): string {
  if (allDay) {
    let days = Math.ceil(m / 1440);
    let at = clock(days * 1440 - m);
    return days <= 0 ? `On the day at ${clock(-m)}` : `${days === 1 ? 'The day' : days === 7 ? 'A week' : `${days} days`} before at ${at}`;
  }
  return m <= 0 ? 'When it starts' : m % 10080 === 0 ? `${m === 10080 ? 'A week' : `${m / 10080} weeks`} before` : m % 1440 === 0 ? `${m === 1440 ? 'A day' : `${m / 1440} days`} before`
    : m % 60 === 0 ? `${m === 60 ? 'An hour' : `${m / 60} hours`} before` : `${m} minutes before`;
}
export const REMINDS = [0, 5, 10, 30, 60, 1440, 10080];
export const DAY_REMINDS = [-540, 900, 9540];

/** A link that opens in a browser, not a phone number or an app of its own. */
export const looksLikeWeb = (s: string) => /^https?:\/\//i.test(s);
