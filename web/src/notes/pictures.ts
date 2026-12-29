// The pictures in words pasted into a page of notes: Fusion fetches each from its own site and the page keeps a copy, so
// no service in between hears what was pasted. One that can't be fetched is left out, and said so once for the paste.
import {ToastQueue} from '@react-spectrum/s2/Toast';

let missed: string[] = [];
let saying: ReturnType<typeof setTimeout> | null = null;

function leftOut(why: string) {
  missed.push(why);
  if (saying) {
    clearTimeout(saying);
  }
  saying = setTimeout(() => {
    let n = missed.length;
    ToastQueue.negative(n === 1 ? `A picture was left out. ${missed[0]}` : `${n} pictures were left out. The first: ${missed[0]}`, {timeout: 10000});
    missed = [];
    saying = null;
  }, 1500);
}

/** In place of BlockSuite's own: the same answer, or null when there's no picture to put in. */
export async function fetchPicture(url: string, init?: RequestInit): Promise<Response | null> {
  try {
    if (/^(blob|data):/i.test(url) || new URL(url, window.location.href).origin === window.location.origin) {
      return await fetch(url, init);
    }
    let r = await fetch('/api/page-pictures', {
      ...init, method: 'POST', credentials: 'same-origin', body: JSON.stringify({url}),
      headers: {'X-Fusion': '1', 'X-Pytts': '1', 'Content-Type': 'application/json'}
    });
    if (r.ok) {
      return r;
    }
    leftOut((await r.json().catch(() => null))?.error || `It couldn’t be fetched (HTTP ${r.status}).`);
  } catch (e) {
    if (!init?.signal?.aborted) {
      leftOut(e instanceof Error ? e.message : String(e));
    }
  }
  return null;
}
