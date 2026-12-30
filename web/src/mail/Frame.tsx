// A message as it was written: Fusion makes it safe (rust/mail/src/html.rs) and it's shown in a frame that runs nothing,
// on white as its sender saw it unless it's only words, as tall as it is. Pictures from the web wait for a press, since loading one tells the
// sender it was read. What it quotes of older messages is folded.
import {useEffect, useRef, useState} from 'react';

const FOLDS = 'blockquote';

/** The last quote in the body, with nothing said after it. */
function lastQuote(doc: Document): HTMLElement | null {
  let all = [...doc.querySelectorAll<HTMLElement>(FOLDS)].filter(b => !b.parentElement?.closest(FOLDS));
  let last = all[all.length - 1];
  if (!last) {
    return null;
  }
  let after = doc.createRange();
  after.setStartAfter(last);
  after.setEnd(doc.body, doc.body.childNodes.length);
  let before = doc.createRange();
  before.setStart(doc.body, 0);
  before.setEndBefore(last);
  return after.toString().trim().length < 3 && before.toString().trim().length > 0 ? last : null;
}

/** `src`: the page to show, made safe already; an email's by its `id`. */
export function Frame({id, src = `/api/mail/inbox/${id}/html`, title, fold}: {id?: number; src?: string; title: string; fold: boolean}) {
  let frame = useRef<HTMLIFrameElement>(null);
  let [high, setHigh] = useState(80);
  let [blocked, setBlocked] = useState(0);
  let [pictures, setPictures] = useState(false);
  let [quote, setQuote] = useState<'none' | 'folded' | 'open'>('none');
  let [plain, setPlain] = useState(false);
  let watch = useRef<ResizeObserver | null>(null);
  useEffect(() => () => watch.current?.disconnect(), []);
  let measure = () => {
    let doc = frame.current?.contentDocument;
    if (doc?.body) {
      // (a wide newsletter scrolls sideways inside its card; the scrollbar has room)
      let wide = doc.documentElement.scrollWidth > doc.documentElement.clientWidth + 1;
      setHigh(Math.max(24, Math.ceil(doc.body.getBoundingClientRect().height) + (wide ? 18 : 4)));
    }
  };
  let loaded = () => {
    let doc = frame.current?.contentDocument;
    if (!doc?.body) {
      return;
    }
    setBlocked(Number(doc.body.dataset.blocked) || 0);
    // words with no colours of their own take the app's, so they aren't a white page in the dark
    let around = frame.current?.parentElement;
    if ('plain' in doc.body.dataset && around) {
      let s = getComputedStyle(around);
      doc.documentElement.style.setProperty('--page', s.getPropertyValue('--fu-surface'));
      doc.documentElement.style.setProperty('--ink', s.getPropertyValue('--fu-ink'));
      doc.documentElement.style.setProperty('--link', s.getPropertyValue('--fu-accent'));
      setPlain(true);
    }
    let q = fold ? lastQuote(doc) : null;
    if (q && quote !== 'open') {
      q.style.display = 'none';
      setQuote('folded');
    }
    watch.current?.disconnect();
    watch.current = new ResizeObserver(measure);
    watch.current.observe(doc.body);
    measure();
  };
  let unfold = () => {
    let doc = frame.current?.contentDocument;
    let q = doc && lastQuoteHidden(doc);
    if (q) {
      let hide = quote === 'open';
      q.style.display = hide ? 'none' : '';
      setQuote(hide ? 'folded' : 'open');
      measure();
    }
  };
  return (
    <div className="fu-mailframe">
      {blocked > 0 && !pictures && (
        <p className="fu-mailnote">
          <span>Pictures from the web are left out, so the sender can’t tell you read it.</span>
          <button type="button" className="fu-link" onClick={() => setPictures(true)}>Show pictures</button>
        </p>
      )}
      <iframe ref={frame} data-plain={plain || undefined} title={title} src={`${src}${pictures ? '?pictures=1' : ''}`} sandbox="allow-same-origin allow-popups allow-popups-to-escape-sandbox"
        referrerPolicy="no-referrer" onLoad={loaded} style={{height: high}} />
      {quote !== 'none' && (
        <button type="button" className="fu-mailquoted" aria-expanded={quote === 'open'} aria-label={quote === 'open' ? 'Hide the older messages' : 'Show the older messages it quotes'}
          title={quote === 'open' ? 'Hide the older messages' : 'Show the older messages'} onClick={unfold}>•••</button>
      )}
    </div>
  );
}

function lastQuoteHidden(doc: Document) {
  let all = [...doc.querySelectorAll<HTMLElement>(FOLDS)].filter(b => !b.parentElement?.closest(FOLDS));
  return all[all.length - 1] || null;
}
