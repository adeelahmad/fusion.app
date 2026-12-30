// What the Feeds page asks for (ADR-206; rust/app/src/feeds.rs answers).
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {post} from '../api';

export interface Followed {
  id: string; url: string; title: string; site?: string | null; on: boolean; episodes: boolean; leave: boolean; group?: string | null; every: number;
  added: number; checked?: number | null; taken: number; last?: number | null; error?: string | null; unread: number;
}
export interface Following {feeds: Followed[]; unread: number; starred: number}

export interface Post {
  id: number; feed: string; site: string; title: string; link: string | null; author: string | null; dated: number; came: number; snippet: string; picture: string | null;
  episode: 'audio' | 'video' | null; kept: boolean; whole: boolean; ref: string | null; read: boolean; starred: boolean;
}
export interface Posts {posts: Post[]; total: number; newest: number}

export const oops = (e: any) => {
  ToastQueue.negative(e?.message || String(e));
};

export const mark = (ids: number[], how: {read?: boolean; starred?: boolean}) => post('/api/feeds/posts', {ids, ...how});

/** The groups there are, each with its sites, and the sites in none: all by name. */
export function grouped(feeds: Followed[]): {groups: [string, Followed[]][]; loose: Followed[]} {
  let by = new Map<string, Followed[]>();
  let sorted = [...feeds].sort((a, b) => a.title.localeCompare(b.title));
  for (let f of sorted) {
    if (f.group) {
      by.set(f.group, [...(by.get(f.group) || []), f]);
    }
  }
  return {groups: [...by].sort((a, b) => a[0].localeCompare(b[0])), loose: sorted.filter(f => !f.group)};
}
