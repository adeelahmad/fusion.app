// Everything waiting on you, from every part of the app, as one list of questions: who a voice or a face is, where a
// thing belongs, which email to keep, what a workflow asks, two names that may be one, examples to check. Each is
// answered where it is; the parts it comes from keep their own pages.
import {useCallback, useEffect, useRef, useState} from 'react';
import {get} from '../api';
import {useEvents} from '../events';
import {expiry, Paper, Papers, sayWaiting} from '../people/paperwork';
import {covers, href as clipHref, Question, Questions} from '../found/model';
import type {LineIcon} from '../shell/icons';

export type Part = 'names' | 'homes' | 'kinds' | 'email' | 'approvals' | 'doubles' | 'answers' | 'papers' | 'found';
export const PARTS: [Part, string][] = [['approvals', 'Approvals'], ['papers', 'Documents'], ['names', 'Names'], ['found', 'What Fusion found'], ['homes', 'Homes'], ['kinds', 'Kinds'],
  ['email', 'Email'], ['doubles', 'Doubles'], ['answers', 'Answers to check']];

/** What answering does; the page knows how (answers.ts). */
export type Ask =
  | {do: 'home'; target: string; guess: {id: number; name: string}}
  | {do: 'kind'; target: string; guess: {id: number; name: string}}
  | {do: 'email'; id: number}
  | {do: 'approval'; id: number}
  | {do: 'paper'; paper: Paper}
  | {do: 'expiry'; paper: Paper}
  | {do: 'double'; a: number; b: number; keep: number; name: string}
  | {do: 'found'; q: Question}
  | {do: 'open'; label: string};

export interface Item {
  key: string;
  part: Part;
  question: string;
  detail: string;
  href: string;
  ask: Ask;
  icon: LineIcon;
  image?: string | null;
  /** The part of the picture it's about. */
  box?: [number, number, number, number] | null;
  /** A voice to listen to: from here in this recording. */
  play?: {id: number; name: string; at: number; duration?: number | null};
}

export interface Review {
  items: Item[];
  /** How many there are of each, more than are listed when there are many. */
  counts: Record<Part, number>;
  total: number;
  homes: {id: number; name: string}[];
  kinds: {id: number; name: string}[];
  people: string[];
  /** The parts that couldn't be read, by name. */
  missing: string[];
}

const PER = 30;
/** The questions about people: voices and faces taken for somebody, those nobody named, and names picked out of text. */
const WHO = 'person,voice,face,name';
const ICONS: Record<Question['clip']['kind'], LineIcon> = {picture: 'picture', video: 'video', sound: 'mic', text: 'doc'};
const say = (...parts: (string | null | undefined | false)[]) => parts.filter(Boolean).join(', ');
const n = (k: number, one: string, many = one + 's') => `${k.toLocaleString()} ${k === 1 ? one : many}`;
const an = (word: string) => `${/^[aeiou]/i.test(word) ? 'an' : 'a'} ${word}`;

const OF: Record<string, Part> = {Approvals: 'approvals', People: 'names', Names: 'names', Homes: 'homes', Kinds: 'kinds', Email: 'email', Doubles: 'doubles', Datasets: 'answers', Documents: 'papers', 'Same or not?': 'answers', 'What Fusion found': 'found'};

/** What's waiting: all of it, or only some parts (a place shows its own). */
export async function load(only?: Part[]): Promise<Review> {
  let missing: string[] = [];
  let ask = async <T = any>(part: string, path: string): Promise<T | null> => (only && !only.includes(OF[part])) ? null : get<T>(path).catch(e => {
    // a part this app was built without isn't one that failed
    if (e?.status !== 404) {
      missing.push(part);
    }
    return null;
  });
  let [approvals, voices, who, homes, homeNeeds, kinds, kindNeeds, mail, people, other, sets, same, papers, due, found] = await Promise.all([
    ask('Approvals', `/api/approvals?state=pending&limit=${PER}`), ask('People', '/api/voices'), ask<Questions>('Names', `/api/questions?ask=${WHO}&n=${PER}`),
    ask('Homes', '/api/homes'), ask('Homes', '/api/homes/needs?limit=200'), ask('Kinds', '/api/kinds'), ask('Kinds', '/api/kinds/needs?limit=200'),
    ask('Email', `/api/mail/inbox?show=waiting&limit=${PER}`), ask('Doubles', `/api/graph/duplicates?section=people&state=open&per=${PER}`),
    ask('Doubles', `/api/graph/duplicates?section=other&state=open&per=${PER}`), ask('Datasets', '/api/datasets'), ask('Same or not?', '/api/same'),
    ask<Papers>('Documents', '/api/papers?state=waiting'), ask<Papers>('Documents', '/api/papers?due=1'),
    ask<Questions>('What Fusion found', `/api/questions?ask=is,link,word&n=${PER}`)
  ]);
  let items: Item[] = [];
  let counts: Record<Part, number> = {names: 0, homes: 0, kinds: 0, email: 0, approvals: 0, doubles: 0, answers: 0, papers: 0, found: 0};

  for (let a of approvals?.approvals || []) {
    items.push({key: `a${a.id}`, part: 'approvals', question: a.title, icon: 'check', href: `/approvals?id=${a.id}`,
      detail: a.message || (a.flow === 'assistant' ? 'From the assistant' : `From the workflow ${a.flow}`), ask: {do: 'approval', id: a.id}});
  }
  counts.approvals = approvals?.pending ?? items.length;

  for (let p of (papers?.items || []).slice(0, PER)) {
    items.push({key: `p${p.ref}`, part: 'papers', question: `File this ${(p.type_name || 'document').replace(/^[A-Z](?=[a-z])/, c => c.toLowerCase())}?`, icon: 'doc', href: `/resource/${p.ref}`,
      detail: say(sayWaiting(p)), ask: {do: 'paper', paper: p}});
  }
  for (let p of due?.items || []) {
    items.push({key: `e${p.ref}-${p.status}`, part: 'papers', question: `${p.people.join(' and ')}: ${p.type_name || p.title}`, icon: 'clock', href: `/resource/${p.ref}`,
      detail: expiry(p), ask: {do: 'expiry', paper: p}});
  }
  counts.papers = (papers?.items.length || 0) + (due?.items.length || 0);

  // what models found and who they took people for, the most common first: one answer settles every find like it
  for (let [part, qs] of [['names', who], ['found', found]] as [Part, Questions | null][]) {
    for (let q of qs?.questions || []) {
      let c = q.clip;
      let sound = c.kind === 'sound' && c.ref.startsWith('m') && c.t0 != null;
      items.push({key: `q${q.id}-${c.find}`, part, question: q.question, icon: ICONS[c.kind], image: c.image, box: c.box, href: clipHref(c),
        detail: [c.text ? `“${c.text}”` : null, `${covers(q)}.`, q.why].filter(Boolean).join(' '),
        play: sound ? {id: Number(c.ref.slice(1)), name: c.name || c.ref, at: c.t0!} : undefined, ask: {do: 'found', q}});
    }
    counts[part] = qs?.total ?? 0;
  }

  // what Fusion has no guess for is one line, however much there is: that's sorting, on its own page
  let rest = (part: Part, left: number, what: string, detail: string, href: string) => {
    if (left > 0) {
      items.push({key: `${part}-rest`, part, question: `${n(left, 'thing')} ${what}`, detail, href, icon: part === 'homes' ? 'folder' : 'tag', ask: {do: 'open', label: 'Sort them'}});
    }
    counts[part] = items.filter(i => i.part === part).length;
  };
  // (with no homes or kinds made yet, everything would be waiting: nothing is, then)
  let places = ((homes?.homes || []) as any[]).filter(h => !h.archived).map(h => ({id: h.id, name: h.name}));
  if (places.length && homeNeeds) {
    let sure = homeNeeds.items.filter((t: any) => t.suggested);
    for (let t of sure) {
      items.push({key: `h${t.target}`, part: 'homes', question: `Where does ${t.name} belong?`, icon: 'folder', href: t.href,
        detail: `Guess: ${t.suggested.home}`, ask: {do: 'home', target: t.target, guess: {id: t.suggested.home_id, name: t.suggested.home}}});
    }
    rest('homes', homeNeeds.total - sure.length, 'without a home', 'File them, or ask AI to guess', '/homes/needs');
  }
  let classes = ((kinds?.classes || []) as any[]).map(k => ({id: k.id, name: k.name}));
  if (classes.length && kindNeeds) {
    let sure = kindNeeds.items.filter((t: any) => t.guess);
    for (let t of sure) {
      items.push({key: `k${t.target}`, part: 'kinds', question: `Is ${t.name} ${an(t.guess.name)}?`, icon: 'tag', href: t.href,
        detail: t.type || 'No kind yet', ask: {do: 'kind', target: t.target, guess: {id: t.guess.class_id, name: t.guess.name}}});
    }
    rest('kinds', kindNeeds.total - sure.length, 'without a kind', 'Say what they are, or ask AI to guess', '/kinds/needs');
  }

  for (let m of mail?.items || []) {
    items.push({key: `m${m.id}`, part: 'email', question: `Keep “${m.subject || '(no subject)'}”?`, icon: 'mail', href: `/inbox?show=held&id=${m.id}`,
      detail: say(`From ${m.from.name || m.from.address || 'an unknown sender'}`, (m.reasons || [])[0]), ask: {do: 'email', id: m.id}});
  }
  counts.email = mail?.total ?? 0;

  for (let d of [people, other]) {
    for (let p of d?.pairs || []) {
      let why = p.why || (p.rules || []).map((r: string) => d.rules?.[r])[0];
      let a = p.a_mentions >= p.b_mentions;
      items.push({key: `d${p.a}-${p.b}`, part: 'doubles', question: `Are ${p.a_name} and ${p.b_name} one ${d === people ? 'person' : 'thing'}?`, icon: 'people',
        detail: say(why && why[0].toUpperCase() + why.slice(1), p.shared_docs ? n(p.shared_docs, 'shared recording') : null) || 'Alike names',
        href: `/graph/node/${encodeURIComponent(p.a_node)}`,
        ask: {do: 'double', a: p.a, b: p.b, keep: a ? p.a : p.b, name: a ? p.a_name : p.b_name}});
    }
    counts.doubles += d?.total ?? 0;
  }

  for (let s of sets?.datasets || []) {
    let left = s.latest?.state === 'draft' ? s.latest.counts?.review || 0 : 0;
    if (left) {
      items.push({key: `s${s.id}`, part: 'answers', question: `${n(left, 'example')} to check`, icon: 'data', detail: `Dataset “${s.title}”`,
        href: `/datasets/${encodeURIComponent(s.slug)}`, ask: {do: 'open', label: 'Check them'}});
    }
  }
  for (let k of same?.kinds || []) {
    if (k.answers?.waiting) {
      items.push({key: `j${k.kind}`, part: 'answers', question: `${n(k.answers.waiting, 'pair')} of ${k.kind}s to judge`, icon: 'teach', detail: k.question,
        href: `/same?kind=${k.kind}`, ask: {do: 'open', label: 'Judge them'}});
    }
  }
  counts.answers = items.filter(i => i.part === 'answers').length;
  return {items, counts, total: Object.values(counts).reduce((a, b) => a + b, 0), homes: places, kinds: classes,
    people: ((voices?.voices || []) as {name: string; auto: number}[]).filter(v => !v.auto).map(v => v.name), missing: [...new Set(missing)]};
}

/** The list, read again when something in the app changes what's waiting. */
export function useReview(only?: Part) {
  let [data, setData] = useState<Review | null>(null);
  let turn = useRef(0);
  let reload = useCallback(() => {
    let mine = ++turn.current;
    load(only && [only]).then(r => mine === turn.current && setData(r), () => {});
  }, [only]);
  useEffect(() => {
    reload();
    return () => {
      turn.current = -1;
    };
  }, [reload]);
  useEvents(ev => {
    if (ev?.type === 'homes' || ev?.type === 'approvals' || ev?.type === 'papers' || ev?.type === 'questions') {
      reload();
    }
  });
  return {data, reload};
}
