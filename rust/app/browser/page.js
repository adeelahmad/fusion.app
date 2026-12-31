// Runs in the page you save, only when you ask: it reads the page, what's selected or the part you pick, and hands it
// over as plain HTML without scripts, forms or anything typed into them. It keeps nothing and changes nothing.
// Taken from Lense's clipper (MIT, the same author) and made to hand over HTML.
if (!globalThis.__fusionSave) {
  const Z = '2147483647';
  const esc = s => String(s ?? '').replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;');
  const meta = (...names) => {
    for (const n of names) {
      const v = document.querySelector(`meta[property="${n}"], meta[name="${n}"]`)?.getAttribute('content')?.trim();
      if (v) {
        return v;
      }
    }
    return '';
  };
  const title = () => meta('og:title') || document.title.trim() || document.querySelector('h1')?.textContent.trim().slice(0, 200) || location.hostname;

  /** What's selected, with the list, table or quote it's in around it. */
  const selection = () => {
    const sel = document.getSelection();
    if (!sel || sel.isCollapsed) {
      return '';
    }
    const box = document.createElement('div');
    for (let i = 0; i < sel.rangeCount; i++) {
      const range = sel.getRangeAt(i);
      const common = range.commonAncestorContainer;
      const holder = common.nodeType === 1 ? common : common.parentElement;
      const wrap = holder?.matches?.('ul, ol') ? holder : holder?.closest?.('pre, code, li, table, blockquote');
      const shell = (wrap || document.createElement('p')).cloneNode(false);
      shell.append(range.cloneContents());
      box.append(shell);
    }
    return box.innerHTML;
  };

  /** What's inside a component (its shadow root), or a frame of the same site: a plain copy of the page leaves both out. */
  const inner = e => {
    try {
      const root = e.shadowRoot || globalThis.chrome?.dom?.openOrClosedShadowRoot?.(e);
      if (root) {
        return root;
      }
    } catch {
      // (not an element that can have one)
    }
    try {
      // (a small one is an advert or a counter)
      return e.localName === 'iframe' && e.offsetWidth > 200 && e.offsetHeight > 100 ? e.contentDocument?.body : null;
    } catch {
      return null;
    }
  };

  /** Puts what's inside each of `live` into its copy in `made`, however deep. */
  const fill = (live, made) => live.forEach((e, i) => {
    const from = inner(e);
    const to = made[i];
    if (!from || !to) {
      return;
    }
    const doc = to.ownerDocument;
    const box = doc.createElement('div');
    box.append(...[...from.childNodes].map(n => doc.importNode(n, true)));
    fill([...from.querySelectorAll('*')], [...box.querySelectorAll('*')]);
    if (e.localName === 'iframe') {
      for (const x of box.querySelectorAll('[href], [src]')) {
        const n = x.hasAttribute('href') ? 'href' : 'src';
        try {
          x.setAttribute(n, new URL(x.getAttribute(n), from.baseURI).href);
        } catch {
          x.removeAttribute(n);
        }
      }
      to.replaceWith(box);
      return;
    }
    // (what the page put between the component's tags goes where the component shows it)
    for (const s of box.querySelectorAll('slot')) {
      const own = [...to.childNodes].filter(n => (n.nodeType === 1 ? n.getAttribute('slot') || '' : '') === (s.getAttribute('name') || ''));
      own.length ? s.replaceWith(...own) : s.replaceWith(...s.childNodes);
    }
    to.replaceChildren(...box.childNodes);
  });

  /** A copy of the page as it's seen, to read and to take apart. */
  const copy = () => {
    const doc = document.cloneNode(true);
    fill([...document.querySelectorAll('*')], [...doc.querySelectorAll('*')]);
    return doc;
  };
  const part = e => {
    const box = document.implementation.createHTMLDocument('').createElement('div');
    box.append(box.ownerDocument.importNode(e, true));
    fill([e, ...e.querySelectorAll('*')], [...box.querySelectorAll('*')]);
    return box.innerHTML;
  };

  /** Only what's read: no scripts, forms or hidden things, and whole addresses. */
  const clean = html => {
    // (an inert document: nothing in it runs or loads)
    const inert = document.implementation.createHTMLDocument('');
    const box = inert.createElement('div');
    box.innerHTML = html;
    const base = document.baseURI;
    const whole = v => {
      try {
        const u = new URL(v, base);
        return ['http:', 'https:', 'mailto:', 'tel:'].includes(u.protocol) ? u.href : '';
      } catch {
        return '';
      }
    };
    for (const f of box.querySelectorAll('iframe[src], embed[src], video, audio')) {
      const at = whole(f.getAttribute('src') || f.querySelector('source')?.getAttribute('src') || '');
      const a = inert.createElement('a');
      a.href = at;
      a.textContent = f.getAttribute('title') || at;
      at ? f.replaceWith(a) : f.remove();
    }
    box.querySelectorAll('script, style, link, meta, base, noscript, template, object, input, select, textarea, button, dialog:not([open]), [hidden]').forEach(e => e.remove());
    for (const e of box.querySelectorAll('*')) {
      if (e.localName === 'img') {
        const src = e.getAttribute('src') || '';
        const lazy = e.getAttribute('data-src') || e.getAttribute('data-original') || '';
        const at = whole((!src || src.startsWith('data:')) && lazy ? lazy : src);
        // (a small picture written into the page stays; a big one would be most of the file)
        const inside = /^data:image\/(png|jpeg|gif|webp);base64,/i.test(src) && src.length < 400_000;
        if (!at && !inside) {
          e.remove();
          continue;
        }
        e.setAttribute('src', at || src);
      }
      for (const a of [...e.attributes]) {
        const n = a.name.toLowerCase();
        if (n === 'href') {
          const at = whole(a.value);
          at ? e.setAttribute('href', at) : e.removeAttribute('href');
        } else if (!['src', 'alt', 'title', 'colspan', 'rowspan', 'datetime', 'lang', 'dir', 'start', 'class'].includes(n) || (n === 'src' && e.localName !== 'img') || (n === 'class' && !/^(code|pre)$/.test(e.localName))) {
          e.removeAttribute(a.name);
        }
      }
    }
    return box.innerHTML.trim();
  };

  const words = html => {
    const inert = document.implementation.createHTMLDocument('');
    inert.body.innerHTML = html;
    return inert.body.textContent.trim();
  };

  /** A page as a file of its own, saying where it's from as browsers do. */
  const file = (inside, name) => {
    const url = location.href.replace(/[\s<>]/g, '').replace(/--/g, '%2D%2D');
    const head = [
      `<meta charset="utf-8">`, `<title>${esc(name)}</title>`,
      ...[['name', 'author', meta('author', 'article:author')], ['name', 'description', meta('description', 'og:description')],
        ['property', 'og:site_name', meta('og:site_name')], ['property', 'og:type', meta('og:type')],
        ['property', 'article:published_time', meta('article:published_time') || document.querySelector('article time[datetime]')?.getAttribute('datetime') || '']]
        .filter(m => m[2]).map(m => `<meta ${m[0]}="${m[1]}" content="${esc(m[2])}">`)
    ];
    const lang = document.documentElement.lang;
    return `<!doctype html>\n<!-- saved from url=(${String(url.length).padStart(4, '0')})${url} -->\n<html${lang ? ` lang="${esc(lang)}"` : ''}><head>\n${head.join('\n')}\n</head><body>\n<article>\n<h1>${esc(name)}</h1>\n${inside}\n</article>\n</body></html>\n`;
  };

  const say = (text, bad) => {
    document.getElementById('fusion-said')?.remove();
    const tip = document.createElement('div');
    tip.id = 'fusion-said';
    tip.setAttribute('role', 'status');
    tip.textContent = text;
    Object.assign(tip.style, {position: 'fixed', zIndex: Z, right: '16px', bottom: '16px', maxWidth: '320px', font: '14px/1.4 system-ui, sans-serif',
      color: '#fff', background: bad ? '#8f1d1d' : '#1f1f1f', padding: '10px 14px', borderRadius: '8px', boxShadow: '0 4px 16px rgba(0,0,0,.3)'});
    document.documentElement.append(tip);
    setTimeout(() => tip.remove(), bad ? 6000 : 2500);
  };

  /** Point at a part: a click takes it, the up arrow widens, the down arrow narrows, Esc stops. */
  const pick = () => new Promise(done => {
    const box = document.createElement('div');
    const tip = document.createElement('div');
    tip.id = 'fusion-pick';
    tip.setAttribute('role', 'status');
    Object.assign(box.style, {position: 'fixed', pointerEvents: 'none', zIndex: Z, border: '2px solid #3b63fb', background: 'rgba(59,99,251,.14)', borderRadius: '3px', boxSizing: 'border-box'});
    Object.assign(tip.style, {position: 'fixed', zIndex: Z, pointerEvents: 'none', left: '50%', bottom: '16px', transform: 'translateX(-50%)',
      font: '14px/1.4 system-ui, sans-serif', color: '#fff', background: '#1f1f1f', padding: '8px 14px', borderRadius: '8px'});
    tip.textContent = 'Click the part to save. ↑ takes in more, ↓ less, Esc stops.';
    document.documentElement.append(box, tip);
    let at = null;
    let trail = [];
    const show = e => {
      at = e;
      const r = e.getBoundingClientRect();
      Object.assign(box.style, {left: `${r.left}px`, top: `${r.top}px`, width: `${r.width}px`, height: `${r.height}px`});
    };
    const move = e => {
      const under = document.elementFromPoint(e.clientX, e.clientY);
      if (under && under !== at && under !== document.documentElement) {
        trail = [];
        show(under);
      }
    };
    const stop = e => {
      e.preventDefault();
      e.stopImmediatePropagation();
    };
    const end = e => {
      for (const [n, f] of on) {
        window.removeEventListener(n, f, true);
      }
      box.remove();
      tip.remove();
      done(e);
    };
    const click = e => {
      stop(e);
      move(e);
      at && end(at);
    };
    const key = e => {
      if (e.key === 'Escape') {
        stop(e);
        end(null);
      } else if (e.key === 'ArrowUp' && at?.parentElement && at.parentElement !== document.documentElement) {
        trail.push(at);
        stop(e);
        show(at.parentElement);
      } else if (e.key === 'ArrowDown' && trail.length) {
        stop(e);
        show(trail.pop());
      } else if (e.key === 'Enter' && at) {
        stop(e);
        end(at);
      }
    };
    const on = [['mousemove', move], ['click', click], ['keydown', key], ['mousedown', stop], ['mouseup', stop], ['scroll', () => at && show(at)]];
    for (const [n, f] of on) {
      window.addEventListener(n, f, true);
    }
  });

  globalThis.__fusionSave = {
    say,
    about: () => ({title: title(), selected: !!document.getSelection()?.toString().trim(), type: document.contentType}),
    /** The page, or what's selected: {title, html}, or {error}. */
    grab(mode, name) {
      const called = name || title();
      if (mode === 'selection') {
        const html = clean(selection());
        return html ? {title: called, html: file(html, called)} : {error: 'Nothing is selected on the page.'};
      }
      let main = '';
      try {
        main = new Readability(copy(), {keepClasses: true}).parse()?.content || '';
      } catch {
        main = '';
      }
      const all = () => {
        const doc = copy();
        return clean((doc.querySelector('main, [role="main"]') || doc.body).outerHTML);
      };
      let html = clean(main);
      // (a list of links or a shop's page has no article: then it's all of it)
      if (words(html).length < 200) {
        html = all();
      }
      return html ? {title: called, html: file(html, called)} : {error: 'This page has nothing to read.'};
    },
    /** Starts picking. What's picked goes to the background, since the popup closes. */
    async pick(more) {
      document.getElementById('fusion-pick')?.remove();
      const e = await pick();
      if (!e) {
        return;
      }
      const called = more.title || title();
      const html = clean(part(e));
      if (!html) {
        return say('That part has nothing to read.', true);
      }
      await (globalThis.browser ?? globalThis.chrome).runtime.sendMessage({save: {...more, title: called, html: file(html, called)}});
    },
    /** A picture or a file as the page sees it: base64, or nothing when the site doesn't let the page read it. */
    async fetch(url) {
      try {
        const b = await (await fetch(url)).blob();
        if (b.size > 30 * 1024 * 1024) {
          return null;
        }
        const data = await new Promise((ok, no) => {
          const r = new FileReader();
          r.onload = () => ok(String(r.result).split(',')[1] || '');
          r.onerror = no;
          r.readAsDataURL(b);
        });
        return {data, type: b.type};
      } catch {
        return null;
      }
    }
  };
}
