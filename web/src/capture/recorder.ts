// What the computer itself is recording (cameras, microphones, screens and windows at once: /api/recorder, ADR-158).
// One answer shared by the panel and the bar, asked again when the server says it changed and while anything goes.
import {useEffect, useSyncExternalStore} from 'react';
import {get, post} from '../api';
import {useEvents} from '../events';

export type Kind = 'camera' | 'microphone' | 'sound' | 'screen' | 'window';
export interface Source {id: string; kind: Kind; name: string; app?: string; size?: [number, number]; usual?: boolean}
export interface SourceSet {name: string; sources: Source[]; main?: string | null; quality?: 'good' | 'best'; missing?: string[]}
export interface Live {id: string; kind: Kind; name?: string; app?: string; level: number; pictures: number; missed?: number; lost?: string | null; live?: boolean; error?: string | null}
export interface Status {
  state: 'off' | 'starting' | 'recording' | 'paused';
  name?: string;
  seconds: number;
  tracks: Live[];
  warning: string | null;
  looks: Live[];
  saving: {name: string; far: number | null; error?: string | null}[];
  said: {saved?: string; path?: string; seconds?: number; cut?: boolean; error?: string} | null;
  /** False: the page is open somewhere else (through the tunnel, on a phone). */
  here: boolean;
}

let now: Status | null = null;
let fast = 0;  // (how many panels are open: levels and pictures move there)
let users = 0;
let timer: ReturnType<typeof setTimeout> | null = null;
let asking = false;
const watchers = new Set<() => void>();

const busy = (s: Status | null) => !!s && (s.state !== 'off' || s.looks.length > 0 || s.saving.some(x => !x.error));

function plan() {
  if (timer) {
    clearTimeout(timer);
    timer = null;
  }
  if (users && busy(now)) {
    timer = setTimeout(refresh, fast ? 300 : 1000);
  }
}

export function took(s: Status) {
  now = s;
  watchers.forEach(f => f());
  plan();
}

export async function refresh() {
  if (asking) {
    return;
  }
  asking = true;
  try {
    took(await get<Status>('/api/recorder'));
  } catch {
    // (Fusion is starting again, or signed out: the last answer isn't true any more)
    now = null;
    watchers.forEach(f => f());
  } finally {
    asking = false;
  }
}

/** `panel`: asked often, for its levels and pictures. */
export function useRecorder(panel = false): Status | null {
  let s = useSyncExternalStore(f => {
    watchers.add(f);
    return () => watchers.delete(f);
  }, () => now);
  useEvents(ev => ev?.type === 'recorder' && void refresh());
  useEffect(() => {
    users++;
    fast += panel ? 1 : 0;
    void refresh();
    return () => {
      users--;
      fast -= panel ? 1 : 0;
    };
  }, [panel]);
  return s;
}

const TELL = {pause: '/api/recorder/pause', resume: '/api/recorder/resume', stop: '/api/recorder/stop', drop: '/api/recorder/drop', again: '/api/recorder/again'};
export const tell = async (what: keyof typeof TELL) => took(await post<Status>(TELL[what]));
export const isPicture = (k: Kind) => k === 'camera' || k === 'screen' || k === 'window';

/** `Meeting 2026-12-27 14.30`: a file's name can't hold a colon everywhere. */
export function titleNow(set: string, at = new Date()) {
  let two = (n: number) => String(n).padStart(2, '0');
  return `${set || 'Recording'} ${at.getFullYear()}-${two(at.getMonth() + 1)}-${two(at.getDate())} ${two(at.getHours())}.${two(at.getMinutes())}`;
}
