// What the mail page works with (ADR-196): the shapes its API answers in, and what a person does with messages, each
// with its Undo.
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {get, post, put} from '../api';
import {plural} from '../format';
import type {LineIcon} from '../shell/icons';

export type View = 'inbox' | 'important' | 'starred' | 'snoozed' | 'sent' | 'drafts' | 'archive' | 'spam' | 'trash' | 'folder' | 'anywhere';

export interface FileOf {id: number; n: number; name: string; mime: string; size: number}
export interface From {address: string; name: string | null; me: boolean; unread: boolean; draft?: boolean}
export interface Row {
  thread: number; id: number; ids: number[]; account: string | null; subject: string | null; snippet: string | null; from: From[]; to: string | null;
  count: number; unread: boolean; starred: boolean; dated: number | null; snoozed: number | null; attachments: FileOf[]; bulk: boolean; saved: boolean; important: boolean; important_why: string[] | null;
  muted: boolean; unanswered: number | null; code: string | null;
}
export interface Box {total: number; view: View; items: Row[]}
export interface Folder {account: string; name: string; shown: string; role: string | null; unread: number; waiting: number; messages: number | null}
export interface Boxes {
  folders: Folder[]; unread: {primary: number; mailings: number}; snoozed: number; drafts: number; outgoing: number; unsent: number; to_tell: number; refused: string[];
  searches: (Search & {unread: number})[];
}
export interface MailAccount {id: string; label: string; title: string; user: string; from_name: string; signature: string; whole: boolean; enabled: boolean; has_secret: boolean;
  status: {state: string; error?: string | null}}

export interface Place {folder: string; role: string | null}
export interface Message {
  id: number; account: string | null; subject: string | null; from: {address: string | null; name: string | null}; dated: number | null;
  attachments: {name: string; mime: string; size: number}[] | null; bulk: boolean; relevant: boolean; reasons: string[] | null; resource_id: number | null; ref: string | null;
  people: string[]; this: boolean; unread: boolean; starred: boolean; important: boolean; important_why: string[] | null; snoozed: number | null; snippet: string; places: Place[]; gone: boolean; html: boolean;
  muted: boolean; nudge: number | null; code: string | null; leave_page: string | null; leave_address: string | null; to?: string[]; cc?: string[]; bcc?: string[]; body?: string; quoted?: boolean; error?: string;
}
export interface Thread {thread: number; total: number; people: string[]; messages: Message[]}

export interface Draft {
  id: number; account: string; mode: 'new' | 'reply' | 'all' | 'forward' | 'draft'; about: number | null; to: string; cc: string; bcc: string; subject: string; html: string; quoted: string;
  snippet: string; files: {n: number; name: string; mime: string; size: number}[]; state: 'draft' | 'waiting' | 'sending' | 'sent' | 'failed' | 'unsure';
  send_at: number | null; error: string | null; sent_id: number | null; updated: number; remind: number | null;
}

/** What's done with email as it comes (ADR-204). */
export interface Rule {id?: number; name: string; q: string; read: boolean; star: boolean; put: '' | 'archive' | 'trash' | 'spam' | 'move'; folder: string; on: boolean;
  /** What a model has to find true of it, which model, and the emails one learns from (ADR-225). */
  ask?: string; by?: string; yes?: number[]; no?: number[]}
export interface Template {id?: number; name: string; subject: string; html: string}
export interface Search {id?: number; name: string; q: string}
export interface Own {rules: Rule[]; templates: Template[]; searches: Search[]; trouble?: Record<string, string>}

/** One more of the person's own templates or searches. */
export async function keep(what: 'templates' | 'searches', one: Template | Search) {
  let own = await get<Own>('/api/mail/own');
  return put<Own>('/api/mail/own', {[what]: [...own[what], one]});
}

/** Which email a rule is for, in words. */
export function about(r: Rule) {
  let what = r.by === 'examples' ? 'Email like the ones you picked' : r.ask ? `“${r.ask}”` : '';
  return what ? `${what}${r.q ? `, in ${r.q}` : ''}` : r.q;
}

/** What a rule does, in words. */
export function does(r: Rule) {
  let all = [r.read && 'mark as read', r.star && 'star', {'': '', archive: 'archive', trash: 'move to the bin', spam: 'mark as spam', move: `move to ${r.folder}`}[r.put]].filter(Boolean).join(', ');
  return all.charAt(0).toUpperCase() + all.slice(1);
}

export const VIEWS: {id: View; label: string; icon: LineIcon; empty: [string, string]}[] = [
  {id: 'inbox', label: 'Inbox', icon: 'inbox', empty: ['Nothing in your inbox', 'New email shows here as it comes.']},
  {id: 'important', label: 'Important', icon: 'important', empty: ['No important email yet', 'What counts is in Settings › Notifications, and you can mark any email yourself.']},
  {id: 'starred', label: 'Starred', icon: 'star', empty: ['Nothing starred', 'Star an email to find it here.']},
  {id: 'snoozed', label: 'Snoozed', icon: 'clock', empty: ['Nothing snoozed', 'Snooze an email and it comes back to your inbox when you said.']},
  {id: 'sent', label: 'Sent', icon: 'send', empty: ['Nothing sent yet', 'What you send shows here.']},
  {id: 'drafts', label: 'Drafts', icon: 'pen', empty: ['No drafts', 'What you start writing is kept here until you send it.']},
  {id: 'archive', label: 'All mail', icon: 'archive', empty: ['No email yet', 'Everything but spam and the bin shows here, archived email too.']},
  {id: 'spam', label: 'Spam', icon: 'spam', empty: ['No spam', 'What your provider took for spam shows here.']},
  {id: 'trash', label: 'Bin', icon: 'bin', empty: ['The bin is empty', 'What you delete waits here first.']}
];

export type Act = 'read' | 'unread' | 'star' | 'unstar' | 'archive' | 'trash' | 'spam' | 'inbox' | 'move' | 'snooze' | 'unsnooze' | 'delete' | 'mute' | 'unmute';

const DONE: Partial<Record<Act, string>> = {
  archive: 'archived', trash: 'moved to the bin', spam: 'marked as spam', inbox: 'moved to your inbox', move: 'moved', snooze: 'snoozed', unsnooze: 'back in your inbox', delete: 'deleted for good',
  mute: 'muted: answers skip your inbox', unmute: 'no longer muted'
};
const undoing = new Set<() => void>();
/** Called after an Undo, so the page shows what came back. */
export function onUndo(f: () => void) {
  undoing.add(f);
  return () => {
    undoing.delete(f);
  };
}

/** Does it to messages (`whole`: to their conversations), says so and offers Undo where it's something to undo. */
export async function act(what: Act, ids: number[], more: {whole?: boolean; to?: string; from?: string; until?: number; n?: number} = {}) {
  let {n, ...rest} = more;
  let r = await post<{done: number; undo: unknown[]}>('/api/mail/act', {do: what, ids, whole: true, ...rest});
  let said = DONE[what];
  if (said) {
    let many = n ?? ids.length;
    ToastQueue.neutral(`${many === 1 ? 'Conversation' : plural(many, 'conversation')} ${said}`, {
      timeout: 6000,
      ...(what === 'delete' ? {} : {
        actionLabel: 'Undo', shouldCloseOnAction: true,
        onAction: () => {
          post('/api/mail/act', {undo: r.undo}).then(() => undoing.forEach(f => f()), oops);
        }
      })
    });
  }
  return r;
}

export function oops(e: any) {
  ToastQueue.negative(e?.message || String(e));
}

export const off = () => -new Date().getTimezoneOffset() * 60;

/** Times to come back at, as people say them. */
export function laters(now = new Date()): {id: string; label: string; at: Date}[] {
  let at = (days: number, hour: number) => {
    let d = new Date(now);
    d.setDate(d.getDate() + days);
    d.setHours(hour, 0, 0, 0);
    return d;
  };
  let day = now.getDay();
  let out = [];
  if (now.getHours() < 17) {
    out.push({id: 'today', label: 'This evening', at: at(0, 18)});
  }
  out.push({id: 'tomorrow', label: 'Tomorrow morning', at: at(1, 8)});
  if (day >= 1 && day <= 4) {
    out.push({id: 'weekend', label: 'This weekend', at: at(6 - day, 9)});
  }
  let monday = ((8 - day) % 7) || 7;
  if (monday > 1) {
    out.push({id: 'week', label: 'Next week', at: at(monday, 8)});
  }
  return out;
}

const weekday = new Intl.DateTimeFormat(undefined, {weekday: 'short'});
const time = new Intl.DateTimeFormat(undefined, {hour: '2-digit', minute: '2-digit', hourCycle: 'h23'});
const dayMonth = new Intl.DateTimeFormat(undefined, {day: 'numeric', month: 'short'});
const withYear = new Intl.DateTimeFormat(undefined, {day: 'numeric', month: 'short', year: 'numeric'});

/** A date as short as it can be: today's time, this year's day, else with its year. */
export function short(epoch: number | null | undefined, now = new Date()) {
  if (!epoch) {
    return '';
  }
  let d = new Date(epoch * 1000);
  if (d.toDateString() === now.toDateString()) {
    return time.format(d);
  }
  return d.getFullYear() === now.getFullYear() ? dayMonth.format(d) : withYear.format(d);
}

export const soon = (d: Date) => `${weekday.format(d)} ${dayMonth.format(d)}, ${time.format(d)}`;

/** Who a conversation is between, in a few names: "Ada, me 3". */
export function names(r: Row) {
  let one = (f: From) => (f.draft ? 'Draft' : f.me ? 'me' : f.name || f.address || 'Unknown sender');
  if (r.from.length === 1) {
    return [{name: one(r.from[0]), unread: r.from[0].unread}];
  }
  let firsts = r.from.map(f => ({name: one(f).split(/\s+/)[0].replace(/,$/, ''), unread: f.unread}));
  return firsts.length > 3 ? [firsts[0], {name: '…', unread: false}, ...firsts.slice(-2)] : firsts;
}

/** `Ada <ada@example.com>, "L, Bob" <bob@example.com>` cut between people. */
export function people(list: string): string[] {
  let out: string[] = [];
  let one = '';
  let quoted = false;
  for (let i = 0; i < list.length; i++) {
    let c = list[i];
    if (c === '\\' && quoted) {
      one += c + (list[++i] ?? '');
    } else if (c === '"') {
      quoted = !quoted;
      one += c;
    } else if (!quoted && /[,;\n]/.test(c)) {
      out.push(one);
      one = '';
    } else {
      one += c;
    }
  }
  return [...out, one].map(s => s.trim()).filter(Boolean);
}

/** A person as an address line says them, the name in quotes when it has to be. */
export function said(name: string | null | undefined, address: string) {
  if (!name || name === address) {
    return address;
  }
  let plain = name.replace(/[\r\n]/g, ' ');
  return `${/^[\p{L}\p{N} '’-]+$/u.test(plain) ? plain : `"${plain.replace(/(["\\])/g, '\\$1')}"`} <${address}>`;
}

/** The name in `Ada <ada@example.com>`, else the address. */
export function nameIn(who: string) {
  let m = /^\s*"?(.*?)"?\s*<([^>]+)>\s*$/.exec(who);
  return m ? m[1].replace(/\\(.)/g, '$1') || m[2] : who;
}
export const addressIn = (who: string) => (/<([^>]+)>\s*$/.exec(who)?.[1] || who).trim().toLowerCase();
export const looksRight = (who: string) => /^[^\s@,]+@[^\s@,]+\.[^\s@,]+$|^[^\s@,]+@localhost$/.test(addressIn(who));

/** How long nobody has answered, from when it was sent. */
export function waited(sent: number, now = Date.now()) {
  let days = Math.round((now / 1000 - sent) / 86400);
  return days < 1 ? 'No answer yet' : `No answer in ${days === 1 ? 'a day' : `${days} days`}`;
}
