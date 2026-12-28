// What a page is asked to do as it opens ("Record", "Run captions"): said here, in memory, never in an address, so that a
// link on some other site can't start a recording or an agent.
import {useEffect, useRef} from 'react';

export interface Intent {do: string; [more: string]: string}

let waiting: Intent | null = null;
const listeners = new Set<() => void>();

export function intend(i: Intent) {
  waiting = i;
  listeners.forEach(l => l());
}

/** Takes what's waiting, when it's one of `names`. */
export function taken(...names: string[]): Intent | null {
  if (!waiting || !names.includes(waiting.do)) {
    return null;
  }
  let i = waiting;
  waiting = null;
  return i;
}

/** Runs `then` when this page is asked to do one of `names`: as it opens, or while it's open. */
export function useIntent(names: string[], then: (i: Intent) => void, ready = true) {
  let run = useRef(then);
  run.current = then;
  useEffect(() => {
    if (!ready) {
      return;
    }
    let look = () => {
      let i = taken(...names);
      if (i) {
        run.current(i);
      }
    };
    look();
    listeners.add(look);
    return () => {
      listeners.delete(look);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [ready]);
}
