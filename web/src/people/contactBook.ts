// Contacts (ADR-203): how to reach people. What the API says of one, and the few things done with it everywhere it shows
// (Contacts, a person's page and card).
import {ApiError, api, get, post, qs, useApi} from '../api';
import {useEvents} from '../events';
import {plural} from '../format';
import {MONTHS, readDay} from './dates';
import {told} from './paperwork';

export type Kind = 'email' | 'phone' | 'address' | 'link' | 'date' | 'relation' | 'chat';
export interface Address {street: string; city: string; region: string; postcode: string; country: string}
export interface Detail {ids?: string[]; kind: Kind; label: string; value: string; address?: Address; first?: boolean}
export interface Details {
  name: string; prefix: string; given: string; middle: string; family: string; suffix: string; nickname: string;
  company: string; department: string; job: string; note: string; birthday: string; labels: string[]; business: boolean; fields: Detail[];
}
export interface Contact {
  ref: string; name: string; person: string | null; business: boolean; company: string; job: string; email: string | null; phone: string | null;
  photo: string | null; labels: string[]; books: string[]; waiting?: boolean; error?: string | null;
}
export interface OneCard {id: number; book: string; book_name: string; account: string | null; writable: boolean; name: string; waiting: boolean}
export interface OneContact extends Contact {details: Details; groups: string[]; cards: OneCard[]}
export interface Book {id: string; name: string; account: string | null; writable: boolean; used: boolean; main: boolean; contacts?: number; error?: string | null; checked?: number | null; waiting?: number}
export interface Contacts {total: number; found: number; items: Contact[]; labels: {name: string; contacts: number}[]; books: Book[]; deleted: number}

export const KINDS: {kind: Kind; name: string; add: string; labels: string[]; type?: string; hint?: string}[] = [
  {kind: 'phone', name: 'Phone', add: 'Phone', labels: ['mobile', 'home', 'work', 'main', 'other'], type: 'tel'},
  {kind: 'email', name: 'Email', add: 'Email', labels: ['home', 'work', 'other'], type: 'email'},
  {kind: 'address', name: 'Address', add: 'Address', labels: ['home', 'work', 'other']},
  {kind: 'link', name: 'Website', add: 'Website', labels: ['homepage', 'work', 'blog'], type: 'url', hint: 'https://'},
  {kind: 'chat', name: 'Chat', add: 'Chat or social', labels: ['Signal', 'WhatsApp', 'Telegram', 'Matrix', 'Instagram', 'LinkedIn', 'Mastodon'], hint: 'Their name or number there'},
  {kind: 'date', name: 'Day', add: 'Another day', labels: ['anniversary', 'other'], hint: '20 June 2015'},
  {kind: 'relation', name: 'Related person', add: 'Related person', labels: ['partner', 'mother', 'father', 'child', 'sister', 'brother', 'friend', 'assistant', 'manager'], hint: 'Their name'}
];
export const kindOf = (k: Kind) => KINDS.find(x => x.kind === k)!;
export const blank = (d: Partial<Details> = {}): Details => ({
  name: '', prefix: '', given: '', middle: '', family: '', suffix: '', nickname: '', company: '', department: '', job: '', note: '', birthday: '', labels: [], business: false, fields: [], ...d
});

/** Read again when any contact changes, wherever it was changed. */
function useFresh<T>(path: string | null) {
  let res = useApi<T>(path);
  useEvents(ev => {
    if (ev?.type === 'contacts') {
      res.reload();
    }
  });
  return res;
}
export const useContacts = (params: Record<string, string | number | null | undefined>) => useFresh<Contacts>(`/api/contacts${qs(params)}`);
export const useContact = (ref: string | null) => useFresh<OneContact>(ref ? `/api/contacts/${ref}` : null);
export const useSame = () => useFresh<{total: number; items: Same[]}>('/api/contacts/same');
export const useDeleted = () => useFresh<{days: number; items: {id: number; name: string; gone: number; gone_by: string; book: string}[]}>('/api/contacts/deleted');
export const useBooks = () => useFresh<{books: Book[]; accounts: {id: string; name: string; user: string; error: string}[]; only_here: number}>('/api/contacts/books');
export interface Same {a: Contact; b: Contact; cards: [number, number]; why: string}

/** `1990-04-03` as 3 April 1990, `--04-03` as 3 April; anything else as it is. */
export function daySaid(d: string): string {
  let m = /^(\d{4}|-)?-(\d\d)-(\d\d)$/.exec(d);
  if (!m) {
    return d;
  }
  let r = readDay(`${m[1] && m[1] !== '-' ? m[1] : '0'}-${m[2]}-${m[3]}`);
  return MONTHS[r.month - 1] ? `${r.day} ${MONTHS[r.month - 1]}${r.year ? ` ${r.year}` : ''}` : d;
}

export const line = (c: Contact) => [c.business ? '' : [c.job, c.company].filter(Boolean).join(', '), c.phone || c.email || ''].filter(Boolean).join(' · ');
export const mailTo = (address: string) => `/inbox${qs({to: address})}`;
export const callTo = (n: string) => `tel:${n.replace(/[^\d+*#,;]/g, '')}`;
/** A web address that opens as one; nothing for anything else. */
export function webOf(v: string): string | null {
  let u = /^https?:\/\//i.test(v) ? v : /^[\w-]+(\.[\w-]+)+(\/|$)/.test(v) ? `https://${v}` : '';
  return u || null;
}

/** A file sent as it is, for the two routes whose body is one. */
async function send<T>(path: string, method: string, body: Blob): Promise<T> {
  let res = await fetch(path, {method, body, credentials: 'same-origin', headers: {'X-Fusion': '1', 'X-Pytts': '1', 'Content-Type': body.type || 'application/octet-stream'}});
  let data: any = await res.json().catch(() => null);
  if (!res.ok) {
    throw new ApiError(data?.error || 'That didn’t work. Try again.', res.status, data);
  }
  return data;
}

interface Read {added: number; filled: number; same: number; failed: number; batch: string}
/** Contacts read out of files: a line of what came of it, with Undo. */
export async function importFiles(files: File[], into: {book?: string | null; label?: string | null} = {}) {
  let all: Read[] = [];
  for (let f of files) {
    all.push(await send<Read>(`/api/contacts/import${qs(into)}`, 'POST', f));
  }
  let sum = (k: 'added' | 'filled' | 'same' | 'failed') => all.reduce((n, r) => n + r[k], 0);
  let {added, filled, same, failed} = {added: sum('added'), filled: sum('filled'), same: sum('same'), failed: sum('failed')};
  let said = [
    added ? `${plural(added, 'contact')} added.` : filled ? '' : 'Nothing new in there.',
    filled ? `${plural(filled, 'contact')} you had got something new.` : '',
    same && (added || filled) ? `${same} you already had.` : '',
    failed ? `${failed} couldn’t be read.` : ''
  ].filter(Boolean).join(' ');
  told(said, added || filled ? async () => {
    for (let r of [...all].reverse()) {
      await post('/api/contacts/import/undo', {batch: r.batch});
    }
  } : undefined);
}

export const exportHref = (p: Record<string, string | null | undefined>) => `/api/contacts/export${qs(p)}`;

export async function remove(refs: string[], what: string) {
  let {cards} = await post<{cards: number[]}>('/api/contacts/delete', {refs});
  told(`${what} deleted.`, () => post('/api/contacts/restore', {cards}));
}

/** The picture made small enough for every phone, and sent. */
export async function setPhoto(ref: string, f: File) {
  let img = await createImageBitmap(f).catch(() => {
    throw new Error('That picture can’t be opened here. Use a JPEG or a PNG.');
  });
  let most = 720, k = Math.min(1, most / Math.max(img.width, img.height));
  let c = document.createElement('canvas');
  c.width = Math.max(1, Math.round(img.width * k));
  c.height = Math.max(1, Math.round(img.height * k));
  let g = c.getContext('2d')!;
  g.fillStyle = '#fff';
  g.fillRect(0, 0, c.width, c.height);
  g.drawImage(img, 0, 0, c.width, c.height);
  let small = await new Promise<Blob | null>(ok => c.toBlob(ok, 'image/jpeg', .86));
  if (!small) {
    throw new Error('That picture can’t be opened here. Use a JPEG or a PNG.');
  }
  await send(`/api/contacts/${ref}/photo`, 'PUT', small);
}
export const dropPhoto = (ref: string) => api(`/api/contacts/${ref}/photo`, {method: 'DELETE'});
export const read = (ref: string) => get<OneContact>(`/api/contacts/${ref}`);
