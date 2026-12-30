// Talking to Fusion: its address, this browser's own key, and what waits until Fusion is open. The popup and the
// background share it. The key is made here and only its SHA-256 is shown to Fusion's page, where you press Allow.
/* exported Fusion */
const ext = globalThis.browser ?? globalThis.chrome;

const Fusion = {
  async settings() {
    const kept = await ext.storage.local.get(['at', 'key']);
    let at = kept.at;
    if (!at) {
      try {
        at = (await (await fetch(ext.runtime.getURL('fusion.json'))).json()).at;
      } catch {
        at = '';
      }
    }
    return {at: at || 'http://127.0.0.1:8765', key: kept.key || ''};
  },

  /** The address typed in the popup, or why it can't be used. */
  async setAddress(typed) {
    let u;
    try {
      u = new URL(/^https?:\/\//i.test(typed) ? typed : `http://${typed}`);
    } catch {
      throw new Error('That isn’t an address. Copy it from Fusion’s own page, such as http://127.0.0.1:8765.');
    }
    if (u.protocol !== 'http:' || !['127.0.0.1', 'localhost'].includes(u.hostname)) {
      throw new Error('This reaches Fusion on this computer only: an address that starts with http://127.0.0.1 or http://localhost.');
    }
    await ext.storage.local.set({at: u.origin});
  },

  /** This browser's key, made the first time. */
  async key() {
    const {key} = await Fusion.settings();
    if (key) {
      return key;
    }
    const bytes = crypto.getRandomValues(new Uint8Array(32));
    const made = 'fbr_' + btoa(String.fromCharCode(...bytes)).replace(/\+/g, '-').replace(/\//g, '_').replace(/=/g, '');
    await ext.storage.local.set({key: made});
    return made;
  },

  /** What Fusion's page is shown of the key, and the short code both show. */
  async ask() {
    const hash = await crypto.subtle.digest('SHA-256', new TextEncoder().encode(await Fusion.key()));
    const ask = [...new Uint8Array(hash)].map(b => b.toString(16).padStart(2, '0')).join('');
    return {ask, code: `${ask.slice(0, 4)} ${ask.slice(4, 8)}`.toUpperCase()};
  },

  /** One call: {ok, status, body}. status 0: Fusion isn't there. */
  async call(path, body) {
    const {at, key} = await Fusion.settings();
    let r;
    try {
      r = await fetch(`${at}/browser/v1/${path}`, {
        method: body ? 'POST' : 'GET',
        headers: {Authorization: `Bearer ${key}`, 'X-Fusion': '1', ...(body ? {'Content-Type': 'application/json'} : {})},
        body: body ? JSON.stringify(body) : undefined,
        cache: 'no-store',
        credentials: 'omit'
      });
    } catch {
      return {ok: false, status: 0, body: {error: 'Fusion isn’t open.'}};
    }
    const answer = await r.json().catch(() => ({}));
    // (another program on that port, or an older Fusion)
    if (r.ok && answer.fusion !== true) {
      return {ok: false, status: 0, body: {error: 'What answers at that address isn’t Fusion.'}};
    }
    return {ok: r.ok, status: r.status, body: answer};
  }
};
