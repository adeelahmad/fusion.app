// Tells Fusion on this computer which page was opened, for Settings › What you use (ADR-165). The address is matched
// to a feature there and dropped: only the feature's count is kept, and nothing is sent anywhere.
import {useEffect} from 'react';
import {post} from '../api';

/** What of an address says which feature it is; a search, a name or a filter stays out. */
const SAYS = ['tab', 'show', 'view'];

export function opened(at: string) {
  post('/api/feature-use/opened', {at}).catch(() => {});
}

export function useOpened(pathname: string, params: URLSearchParams) {
  let query = SAYS.filter(k => params.get(k)).map(k => `${k}=${encodeURIComponent(params.get(k)!)}`).join('&');
  let at = query ? `${pathname}?${query}` : pathname;
  useEffect(() => {
    // (a page passed through on the way to another isn't opened)
    let t = window.setTimeout(() => opened(at), 1000);
    return () => window.clearTimeout(t);
  }, [at]);
}
