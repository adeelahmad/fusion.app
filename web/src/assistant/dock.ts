// Whether the assistant is open, and how many of its questions wait: shared by the dock and the buttons that open it
// (the rail on a computer, the top row on a phone).
import {useSyncExternalStore} from 'react';
import {keep, kept} from './assistant';

interface Dock {open: boolean; pending: number}
let state: Dock = {open: kept().open, pending: 0};
const listeners = new Set<() => void>();

function set(change: Partial<Dock>) {
  state = {...state, ...change};
  listeners.forEach(l => l());
}

export function openAssistant(open: boolean) {
  keep({open});
  set({open});
}
export function assistantPending(pending: number) {
  if (pending !== state.pending) {
    set({pending});
  }
}
export function toggleAssistant() {
  openAssistant(!state.open);
}
export function useDock(): Dock {
  return useSyncExternalStore(cb => {
    listeners.add(cb);
    return () => {
      listeners.delete(cb);
    };
  }, () => state);
}
/** The key that opens it, as this computer writes it. */
export const ASSISTANT_KEY = /Mac|iPhone|iPad/.test(navigator.platform || navigator.userAgent) ? '⌘I' : 'Ctrl+I';
