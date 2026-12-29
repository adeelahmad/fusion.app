// A text as the sentences it's heard in, and the voice that can say it.
import {speakableText} from '../voice/voice';

export interface Voice {id: string; name: string; language: string}
/** One sentence: who says it (a script), its words, and its paragraph's number. */
export interface Said {text: string; who?: string; voice?: string; para: number}

const SHORT = /(^|[\s(])(\d{1,3}|[A-Z]|Mr|Mrs|Ms|Dr|St|vs|e\.g|i\.e|etc)\.$/;

/** The sentences of a line; very short ones go with the next, and "Dr." ends nothing. */
export function sentencesOf(line: string): string[] {
  let out: string[] = [];
  let cur = '';
  for (let s of line.match(/[^.!?。！？۔।؟]+[.!?。！？۔।؟]*["”’)]*\s*|[.!?。！？۔।؟]+\s*/g) || []) {
    cur += s;
    let t = cur.trim();
    if (t.length >= 12 && !SHORT.test(t) && (/\s$/.test(s) || /[。！？۔।؟]$/.test(t))) {
      out.push(t);
      cur = '';
    }
  }
  if (cur.trim()) {
    out.push(cur.trim());
  }
  return out;
}

/** A name at the start of a line, as scripts write them. */
const NAMED = /^\**([^\s:*#[\]()][^\n:*#[\]()]{0,23}?)\**\s*:\**\s+(.+)$/s;

/** The names in a script, in the order they first speak; none when it isn't one. */
export function namesIn(text: string): string[] {
  let lines = text.split(/\n+/).map(l => l.trim()).filter(Boolean);
  let count = new Map<string, number>();
  for (let l of lines) {
    let m = NAMED.exec(l);
    if (m && m[1].split(/\s+/).length <= 3) {
      count.set(m[1], (count.get(m[1]) || 0) + 1);
    }
  }
  let all = [...count.values()].reduce((a, b) => a + b, 0);
  return count.size >= 2 && count.size <= 4 && all * 2 >= lines.length ? [...count.keys()] : [];
}

/** A text's sentences, with who says each when it's a script. */
export function said(text: string): Said[] {
  let names = namesIn(text);
  let out: Said[] = [];
  let who: string | undefined;
  text.replace(/```[\s\S]*?```/g, '').split(/\n+/).forEach((l, para) => {
    let m = names.length ? NAMED.exec(l.trim()) : null;
    if (m && names.includes(m[1])) {
      who = m[1];
      l = m[2];
    }
    let words = speakableText(l);
    if (/[\p{L}\p{N}]/u.test(words)) {
      out.push(...sentencesOf(words).map(t => ({text: t, who, para})));
    }
  });
  return out;
}

/** The language a text's letters tell, when they do. */
function byLetters(text: string): string {
  let has = (r: RegExp) => (text.match(r)?.length || 0) * 4 > text.length;
  return has(/[\u0A00-\u0A7F]/g) ? 'pa' : has(/[\u0600-\u06FF]/g) ? 'ur' : has(/[\u0900-\u097F]/g) ? 'hi'
    : has(/[\u3040-\u30FF]/g) ? 'ja' : has(/[\u4E00-\u9FFF]/g) ? 'zh' : '';
}

const LIKED = ['af_heart', 'am_michael', 'bf_emma', 'bm_george'];

/** `n` voices for a text: ones that speak its language, unlike each other. */
export function voicesFor(text: string, voices: Voice[], n: number, tag?: string | null): string[] {
  let of = (l: string) => l.split('-')[0];
  let lang = byLetters(text.slice(0, 2000)) || (tag && /^[a-z]{2}(-|$)/i.test(tag) ? of(tag.toLowerCase()) : '') || 'en';
  let can = voices.filter(v => of(v.language) === lang).map(v => v.id);
  let row = [...LIKED.filter(v => can.includes(v)), ...can.filter(v => !LIKED.includes(v))];
  if (!row.length) {
    row = LIKED;
  }
  return Array.from({length: n}, (_, i) => row[i % row.length]);
}
