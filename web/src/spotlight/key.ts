// ⌘K (Ctrl+K off a Mac) wherever the focus is: in a text box or a dialog that keeps its keys to itself, with a keyboard
// that types Urdu, and inside the pages shown in a frame (an email, a text file). A plugin's screen sends the key itself
// (rust/plugins/src/screen_client.js); the browser's own PDF viewer keeps it, but the Mac app's menu has it there.

export const MAC = /Mac|iPhone|iPad/.test(navigator.platform || navigator.userAgent);

type Key = Pick<KeyboardEvent, 'key' | 'code' | 'metaKey' | 'ctrlKey' | 'altKey' | 'shiftKey'>;

/** Whether `e` is the key that finds anything. A keyboard whose K types another script's letter counts by its place. */
export function isFindKey(e: Key, mac = MAC): boolean {
  let held = mac ? e.metaKey && !e.ctrlKey : e.ctrlKey && !e.metaKey;
  return held && !e.altKey && !e.shiftKey && (e.key.toLowerCase() === 'k' || (e.code === 'KeyK' && !/^[\x20-\x7e]$/.test(e.key)));
}

/** Calls `find` on the key, before anything on the page sees it. */
export function onFindKey(find: () => void): () => void {
  let heard = new Set<Document>();
  let key = (e: KeyboardEvent) => {
    if (isFindKey(e)) {
      e.preventDefault();
      e.stopPropagation();
      if (!e.repeat) {
        find();
      }
    }
  };
  // a frame's document, once it's there: ours to listen to when it's from this address and not locked away
  let listen = (frame: HTMLIFrameElement) => {
    try {
      let doc = frame.contentDocument;
      if (doc && !heard.has(doc)) {
        heard.forEach(d => d.defaultView || heard.delete(d));
        heard.add(doc);
        doc.addEventListener('keydown', key, true);
      }
    } catch {
      // another site's
    }
  };
  let loaded = (e: Event) => e.target instanceof HTMLIFrameElement && listen(e.target);
  let asked = (e: MessageEvent) => {
    if (e.data?.fusion === 'find' && [...document.querySelectorAll('iframe')].some(f => f.contentWindow === e.source)) {
      find();
    }
  };
  document.querySelectorAll('iframe').forEach(listen);
  window.addEventListener('keydown', key, true);
  document.addEventListener('load', loaded, true);  // (a frame's load doesn't bubble)
  window.addEventListener('message', asked);
  return () => {
    window.removeEventListener('keydown', key, true);
    document.removeEventListener('load', loaded, true);
    window.removeEventListener('message', asked);
    heard.forEach(d => d.removeEventListener('keydown', key, true));
  };
}
