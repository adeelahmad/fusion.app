(() => {
  // what a plugin's screen gets as window.fusion: calls through the app around it, and what it's shown for
  const waiting = new Map();
  const heard = [];
  let n = 0;
  let about = null;
  const parentSays = window.parent;
  addEventListener('message', e => {
    if (e.source !== parentSays || !e.data || typeof e.data !== 'object') return;
    const m = e.data;
    if (m.fusion === 'reply' && waiting.has(m.n)) {
      const {ok, no} = waiting.get(m.n);
      waiting.delete(m.n);
      if (m.status >= 200 && m.status < 300) ok(m.body);
      else no(Object.assign(new Error((m.body && m.body.error) || 'Fusion answered ' + m.status), {status: m.status}));
    } else if (m.fusion === 'about') {
      about = m.about;
      const root = document.documentElement;
      root.style.colorScheme = about.dark ? 'dark' : 'light';
      root.dataset.scheme = about.dark ? 'dark' : 'light';
      for (const [k, v] of Object.entries(about.colors || {})) root.style.setProperty('--fusion-' + k, v);
      heard.splice(0).forEach(f => f(about));
      dispatchEvent(new CustomEvent('fusion:about', {detail: about}));
    }
  });
  const say = m => parentSays.postMessage(m, '*');
  window.fusion = Object.freeze({
    /** One call to Fusion's API, among the ones the plugin asked for and you allowed: its answer, or an error. */
    api: (method, path, body) => new Promise((ok, no) => {
      waiting.set(++n, {ok, no});
      say({fusion: 'call', n, method, path, body});
    }),
    /** What the screen is shown for: {resource, dark, colors, language}. */
    about: () => about ? Promise.resolve(about) : new Promise(ok => heard.push(ok)),
    /** Opens one of Fusion's own pages, such as /resource/x12. */
    open: path => say({fusion: 'open', path: String(path)})
  });
  // ⌘K (Ctrl+K) opens the app's own search from here too
  const mac = /Mac|iPhone|iPad/.test(navigator.platform || navigator.userAgent);
  addEventListener('keydown', e => {
    if ((mac ? e.metaKey && !e.ctrlKey : e.ctrlKey && !e.metaKey) && !e.altKey && !e.shiftKey && !e.repeat && (e.key.toLowerCase() === 'k' || (e.code === 'KeyK' && !/^[ -~]$/.test(e.key)))) {
      e.preventDefault();
      say({fusion: 'find'});
    }
  }, true);
  const size = () => say({fusion: 'size', height: Math.ceil(document.documentElement.getBoundingClientRect().height)});
  addEventListener('load', () => {
    new ResizeObserver(size).observe(document.documentElement);
    size();
  });
  say({fusion: 'ready'});
})();
