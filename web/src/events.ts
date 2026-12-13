// The API's event stream (/api/events): watch progress, jobs starting and ending. One connection, shared.
import {useEffect, useRef} from 'react';

type Handler = (ev: any) => void;
const handlers = new Set<Handler>();
let source: EventSource | null = null;
let retry: ReturnType<typeof setTimeout> | null = null;

function connect() {
  if (source || !handlers.size) {
    return;
  }
  source = new EventSource('/api/events', {withCredentials: true});
  source.onmessage = m => {
    let ev: any;
    try {
      ev = JSON.parse(m.data);
    } catch {
      return;
    }
    handlers.forEach(h => h(ev));
  };
  source.onerror = () => {
    source?.close();
    source = null;
    if (!retry && handlers.size) {
      retry = setTimeout(() => {
        retry = null;
        connect();
      }, 5000);
    }
  };
}

export function useEvents(handler: Handler) {
  let ref = useRef(handler);
  ref.current = handler;
  useEffect(() => {
    let h: Handler = ev => ref.current(ev);
    handlers.add(h);
    connect();
    return () => {
      handlers.delete(h);
      if (!handlers.size && source) {
        source.close();
        source = null;
      }
    };
  }, []);
}
