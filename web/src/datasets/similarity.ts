// Similarity sets (ADR-117): passages you choose (lines in Search, whole recordings or files), the passages nearest
// to each shown beside them on Same or not? › Passages. "Not similar" brings the next nearest; "similar" closes it.
import {post} from '../api';
import {navigate} from '../router';
import {ToastQueue} from '@react-spectrum/s2/Toast';

export interface SetAsk {
  lines?: {media_id: number; idx: number}[];
  resources?: string[];
  passages?: {text: string; ref?: string}[];
  name?: string;
}

export interface SimilaritySet {
  id: number;
  name: string;
  passages: number;
  closed: number;
  similar: number;
  not_similar: number;
  waiting: number;
}

/** Builds the set and opens it on Same or not? › Passages. */
export async function buildSimilaritySet(ask: SetAsk): Promise<SimilaritySet | null> {
  try {
    let r = await post<{set: SimilaritySet & {made?: {seeds: number; pairs: number}}}>('/api/tune/sets', ask);
    navigate(`/same?kind=passage&set=${r.set.id}`);
    return r.set;
  } catch (e: any) {
    ToastQueue.negative(e.message, {timeout: 8000});
    return null;
  }
}
