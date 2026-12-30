// The words transcription wasn't sure of, found in the lines as they are now: by the word and the ones beside it, since
// lines are split and corrected after they're heard. A corrected word isn't found, so it loses its underline.
import {useMemo} from 'react';
import {Segment, useApi} from '../../api';

export interface Doubt {word: string; before: string; after: string; p: number}

const bare = (w: string) => w.toLowerCase().replace(/^[^\p{L}\p{N}]+|[^\p{L}\p{N}]+$/gu, '');

export type Doubts = Map<string, Doubt[]>;

export function doubtsOf(words: Doubt[]): Doubts {
  let all: Doubts = new Map();
  for (let w of words) {
    let k = bare(w.word);
    let same = all.get(k);
    if (same) {
      same.push(w);
    } else {
      all.set(k, [w]);
    }
  }
  return all;
}

export interface Piece {text: string; p?: number}

/** A line in pieces, the doubtful words on their own; null when it has none. */
export function pieces(text: string, doubts: Doubts): Piece[] | null {
  if (!doubts.size) {
    return null;
  }
  // (words at the even places, what's between them at the odd ones)
  let parts = text.split(/(\s+)/);
  let words = parts.map((w, i) => i % 2 ? '' : bare(w));
  let out: Piece[] = [];
  let found = false;
  parts.forEach((t, i) => {
    let d = i % 2 || !words[i] ? undefined : doubts.get(words[i])?.find(x =>
      (i < 2 || bare(x.before) === words[i - 2]) && (i + 2 >= parts.length || bare(x.after) === words[i + 2]));
    // (a word alone in its line says nothing of where it was)
    if (d && (parts.length > 1 || (!d.before && !d.after))) {
      found = true;
      out.push({text: t, p: d.p});
    } else if (out.length && out[out.length - 1].p === undefined) {
      out[out.length - 1].text += t;
    } else {
      out.push({text: t});
    }
  });
  return found ? out : null;
}

export const doubtTitle = (p: number) => `Not sure of this word (${Math.round(p * 100)}%). Play the line to check it.`;

/** The lines with doubtful words, each in pieces. */
export function useDoubts(fileId: number, segments: Segment[]): Map<number, Piece[]> {
  let heard = useApi<{words: Doubt[]}>(`/api/files/${fileId}/unsure`);
  return useMemo(() => {
    let all = doubtsOf(heard.data?.words || []);
    let lines = new Map<number, Piece[]>();
    for (let s of segments) {
      let p = pieces(s.text, all);
      if (p) {
        lines.set(s.idx, p);
      }
    }
    return lines;
  }, [heard.data, segments]);
}
