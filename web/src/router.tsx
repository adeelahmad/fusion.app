// A small history router: the app has a handful of routes, so no router library.
import {useSyncExternalStore} from 'react';

const listeners = new Set<() => void>();

function notify() {
  listeners.forEach(l => l());
}

if (typeof window !== 'undefined') {
  window.addEventListener('popstate', notify);
}

export function navigate(to: string, opts?: {replace?: boolean; keepScroll?: boolean}) {
  let current = window.location.pathname + window.location.search + window.location.hash;
  if (to === current) {
    return;
  }
  if (opts?.replace) {
    window.history.replaceState(null, '', to);
  } else {
    window.history.pushState(null, '', to);
    if (!opts?.keepScroll) {
      window.scrollTo({top: 0});  // (the page itself scrolls; the header stays)
    }
  }
  notify();
}

function subscribe(cb: () => void) {
  listeners.add(cb);
  return () => {
    listeners.delete(cb);
  };
}

function snapshot() {
  return window.location.pathname + window.location.search;
}

export interface Location {
  pathname: string;
  search: string;
  params: URLSearchParams;
}

export function useLocation(): Location {
  let url = useSyncExternalStore(subscribe, snapshot);
  let i = url.indexOf('?');
  let pathname = i < 0 ? url : url.slice(0, i);
  let search = i < 0 ? '' : url.slice(i);
  return {pathname, search, params: new URLSearchParams(search)};
}

export function useHref(href: string) {
  return href;
}

/** `/file/:id` against `/file/12` -> {id: '12'}; null when it doesn't match. */
export function match(pattern: string, pathname: string): Record<string, string> | null {
  let p = pattern.split('/').filter(Boolean);
  let s = pathname.split('/').filter(Boolean);
  if (p.length !== s.length) {
    return null;
  }
  let out: Record<string, string> = {};
  for (let i = 0; i < p.length; i++) {
    if (p[i].startsWith(':')) {
      out[p[i].slice(1)] = decodeURIComponent(s[i]);
    } else if (p[i] !== s[i]) {
      return null;
    }
  }
  return out;
}

/** Change some query parameters of the current page (null removes one). */
export function setParams(changes: Record<string, string | string[] | null | undefined>, opts?: {replace?: boolean}) {
  let params = new URLSearchParams(window.location.search);
  for (let [k, v] of Object.entries(changes)) {
    params.delete(k);
    if (v == null || v === '') {
      continue;
    }
    for (let one of Array.isArray(v) ? v : [v]) {
      params.append(k, one);
    }
  }
  let qs = params.toString();
  navigate(window.location.pathname + (qs ? '?' + qs : ''), {replace: opts?.replace ?? true, keepScroll: true});
}
