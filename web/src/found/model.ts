// What Fusion found in files and asks about (ADR-222): /api/questions….
import {post} from '../api';

export type Topic = 'things' | 'actions' | 'sounds' | 'places' | 'dates' | 'gender' | 'feelings' | 'facts' | 'questions' | 'descriptions' | 'people' | 'names' | 'links';
export type Box = [number, number, number, number];

/** One find: where it was seen, heard or read. */
export interface Clip {
  find: number; ref: string; kind: 'picture' | 'video' | 'sound' | 'text'; file: string; name: string | null;
  t0: number | null; t1: number | null; page: number | null; box: Box | null; image: string | null; text: string | null; confidence: number | null;
}
export interface Question {
  id: string; ask: 'is' | 'person' | 'voice' | 'face' | 'name' | 'link'; topic: Topic; question: string; guess: string | null; why: string; person: string | null; others: string[]; clip: Clip;
  covers: {finds: number; files: number; kinds: Partial<Record<Clip['kind'], number>>};
}
export interface Questions {questions: Question[]; total: number; finds: number; reading: boolean}
export interface Group {
  group: number; topic: Topic; label: string; person: string | null; state: 'waiting' | 'yes' | 'no'; finds: number; confidence: number | null; yours: boolean; at: Clip[];
}
export interface About {
  ref: string; found: {topic: Topic; items: Group[]}[]; waiting: number;
  itself: {kind?: string; dated?: number | null; lat?: number | null; lon?: number | null; place?: {name?: string; city?: string; country?: string} | null; language?: string | null};
}
export interface Settled {settled: number; files: number; undo: number}
export interface FoundSettings {gender: boolean; feelings: boolean}

export const undo = (s: Settled) => post('/api/questions/undo', {undo: s.undo});

const n = (k: number, one: string) => `${k.toLocaleString()} ${k === 1 ? one : one + 's'}`;

/** What one answer covers: "31 finds in 12 files". */
export function covers(q: Question) {
  let c = q.covers;
  return c.finds > 1 ? `Your answer covers ${n(c.finds, 'find')} in ${n(c.files, 'file')}` : 'Found once';
}

/** After an answer: how much it settled. */
export function settled(text: string, s: Settled) {
  return s.settled > 1 ? `${text}: ${n(s.settled, 'find')} in ${n(s.files, 'file')} settled` : text;
}

/** The workflows that look for these things in a file, by its kind. */
export const LOOKS: Record<string, string[]> = {
  image: ['pictures', 'happening'],
  video: ['video-frames', 'happening', 'sounds', 'heard', 'recording-place'],
  audio: ['sounds', 'heard', 'recording-place'],
  document: ['document'], webpage: ['web-page'], email: ['email']
};
/** …and those run over the whole library for files from before it looked by itself (the older ones have buttons of
 * their own on Search). */
export const OLDER = ['happening', 'heard', 'sounds', 'recording-place'];

export const href = (c: Clip) => {
  let at = c.t0 != null ? `?t=${Math.floor(c.t0)}` : '';
  return c.ref.startsWith('m') ? `/file/${c.ref.slice(1)}${at}` : `/resource/${c.ref}${at}`;
};
