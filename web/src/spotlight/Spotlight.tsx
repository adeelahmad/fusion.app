// Find anything (⌘K or Ctrl+K anywhere, and its button in the top row): one box for the app and all that's in it. Pages,
// settings, people, files, what was said, your dictionary and what you copied come as you type, the best first; a sum or a
// date is answered; and things to do are done from it. ↑ ↓ to move, Enter to open, Esc to close. The search is
// rust/app/src/spotlight, which Quick Search on the Mac uses too.
import {useCallback, useEffect, useId, useMemo, useRef, useState, useSyncExternalStore} from 'react';
import {clock, date} from '../format';
import {useLocation} from '../router';
import {Line} from '../shell/icons';
import {whereIs} from '../shell/places';
import {useTheme} from '../theme';
import {Item, remember, useSpotlight} from './model';
import {canSwitch, copies, pick} from './run';
import './spotlight.css';

const MAC = /Mac|iPhone|iPad/.test(navigator.platform || navigator.userAgent);
/** The key that opens it, as this computer writes it. */
export const SPOTLIGHT_KEY = MAC ? '⌘K' : 'Ctrl+K';

let state: {open: boolean; text: string} = {open: false, text: ''};
const listeners = new Set<() => void>();
function set(s: typeof state) {
  state = s;
  listeners.forEach(l => l());
}
export const openSpotlight = (text = '') => set({open: true, text});
const close = () => state.open && set({open: false, text: ''});

/** Mounted once: listens for the key, and remembers the pages visited (they come first next time). */
export function Spotlight() {
  let {open, text} = useSyncExternalStore(cb => {
    listeners.add(cb);
    return () => {
      listeners.delete(cb);
    };
  }, () => state);
  let {pathname, params} = useLocation();
  let {dark, setTheme} = useTheme();
  useEffect(() => {
    let onKey = (e: KeyboardEvent) => {
      if ((MAC ? e.metaKey : e.ctrlKey) && !e.altKey && !e.shiftKey && e.key.toLowerCase() === 'k') {
        e.preventDefault();
        state.open ? close() : openSpotlight();
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, []);
  useEffect(() => {
    canSwitch(() => setTheme(dark ? 'light' : 'dark'));
    return () => canSwitch(null);
  }, [dark, setTheme]);
  let {place, section} = whereIs(pathname, params);
  useEffect(() => {
    if (section && place && section.href.split('?')[0] === pathname) {
      remember({key: `page:${section.href}`, kind: 'page', group: 'Pages', title: section.label, detail: place.label === section.label ? '' : place.label, icon: section.icon || place.icon, href: section.href, about: section.about});
    }
  }, [section, place, pathname]);
  return open ? <Box first={text} /> : null;
}

function When({i}: {i: Item}) {
  let bits = [i.detail, i.kind === 'file' && i.dated ? date(i.dated) : ''].filter(Boolean);
  return bits.length ? <span className="fu-spotdetail">{bits.join(', ')}</span> : null;
}

function Said({i}: {i: Item}) {
  return i.snippet?.length ? (
    <span className="fu-spotsaid">{i.speaker ? <b>{`${i.speaker}: `}</b> : null}{i.snippet.map((p, n) => (p.hit ? <mark key={n}>{p.t}</mark> : <span key={n}>{p.t}</span>))}</span>
  ) : null;
}

function Picture({i, size}: {i: Item; size: number}) {
  let [bad, setBad] = useState(false);
  useEffect(() => setBad(false), [i.image]);
  return i.image && !bad ? <img src={i.image} alt="" loading="lazy" onError={() => setBad(true)} /> : <Line name={i.icon || 'doc'} size={size} />;
}

/** What the one picked is, on a wide window. (Its words are read out with the row itself, so a screen reader skips this.) */
function Preview({i}: {i: Item}) {
  return (
    <aside className="fu-spotpreview" aria-hidden="true">
      <div className="fu-spotart" data-image={!!i.image || undefined}><Picture i={i} size={44} /></div>
      <b>{i.title}</b>
      <When i={i} />
      {i.about && <p>{i.about}</p>}
      {i.text && i.text !== i.title && i.kind !== 'agent' && <pre>{i.text.slice(0, 1200)}</pre>}
      {i.snippet?.length ? <p>{i.at != null && <b>{clock(i.at)} </b>}<Said i={i} /></p> : null}
      {!!i.people?.length && <p>{`With ${i.people.join(', ')}`}</p>}
      {!!i.can?.length && <ul>{i.can.map(c => <li key={c}>{c}</li>)}</ul>}
    </aside>
  );
}

function Box({first}: {first: string}) {
  let [q, setQ] = useState(first);
  let {groups, busy, error, total} = useSpotlight(q);
  let [moved, setMoved] = useState<string | null>(null);
  let id = useId();
  let dialog = useRef<HTMLDialogElement>(null);
  let input = useRef<HTMLInputElement>(null);
  let list = useRef<HTMLDivElement>(null);
  let items = useMemo(() => groups.flatMap(g => g.items), [groups]);
  // the first, until the arrows moved it: then the same one, wherever the list puts it as more comes in
  let at = Math.max(0, moved ? items.findIndex(i => i.key === moved) : 0);
  let current = items[at];
  useEffect(() => {
    let d = dialog.current;
    let from = document.activeElement as HTMLElement | null;
    d?.showModal();
    input.current?.focus();
    input.current?.select();
    return () => {
      d?.close();
      // (it's off the page by now, so the browser doesn't give the focus back itself)
      if (from?.isConnected && document.activeElement === document.body) {
        from.focus({preventScroll: true});
      }
    };
  }, []);
  useEffect(() => {
    list.current?.querySelector('[aria-selected="true"]')?.scrollIntoView({block: 'nearest'});
  }, [current?.key, at]);
  let use = useCallback((i: Item | undefined, open?: boolean) => {
    if (i) {
      close();
      // (after the box is gone, so the page it opens gets the focus)
      setTimeout(() => pick(i, open));
    }
  }, []);
  let move = (by: number) => items.length && setMoved(items[(at + by + items.length) % items.length].key);
  let found = items.filter(i => i.group !== 'More').length;
  let n = 0;
  let said = error ? '' : busy ? '' : q.trim() ? (found ? `${found} found. ${current?.title || ''}` : 'Nothing by that name yet.') : '';
  return (
    <dialog ref={dialog} className="fu-spot" aria-label="Find anything" onCancel={e => {
      e.preventDefault();
      close();
    }} onClick={e => e.target === dialog.current && close()}>
      <div className="fu-spotbox">
        <div className="fu-spotbar">
          <Line name="search" size={24} />
          <input ref={input} type="text" role="combobox" aria-label="Find anything" aria-expanded={items.length > 0} aria-controls={`${id}-list`} aria-autocomplete="list" aria-activedescendant={current ? `${id}-${at}` : undefined}
            autoComplete="off" autoCapitalize="off" autoCorrect="off" spellCheck={false} enterKeyHint="go" placeholder="Find a page, person, file, or something to do" value={q}
            onChange={e => {
              setQ(e.target.value);
              setMoved(null);
            }} onKeyDown={e => {
              if (e.nativeEvent.isComposing) {
                return;
              }
              if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
                e.preventDefault();
                move(e.key === 'ArrowDown' ? 1 : -1);
              } else if (e.key === 'PageDown' || e.key === 'PageUp') {
                e.preventDefault();
                items.length && setMoved(items[Math.min(items.length - 1, Math.max(0, at + (e.key === 'PageDown' ? 6 : -6)))].key);
              } else if (e.key === 'Enter') {
                e.preventDefault();
                use(current, e.metaKey || e.ctrlKey);
              }
            }} />
          {q && <button type="button" className="fu-searchbtn" aria-label="Clear" onClick={() => {
            setQ('');
            setMoved(null);
            input.current?.focus();
          }}><Line name="close" size={20} /></button>}
          <button type="button" className="fu-spotclose" title="Close" onClick={close}><span className="fu-spotesc">Esc</span><span className="fu-spotdone">Done</span><span className="fu-sr-only">, close</span></button>
        </div>
        <div className="fu-spotbody">
          <div className="fu-spotlist" ref={list} role="listbox" id={`${id}-list`} aria-label="Found">
            {groups.map(g => (
              <div key={g.name} role="group" aria-labelledby={`${id}-${g.name}`}>
                <div className="fu-spotgroup" id={`${id}-${g.name}`} role="presentation">{g.name}</div>
                {g.items.map(i => {
                  let k = n++;
                  return (
                    <div key={i.key} id={`${id}-${k}`} role="option" aria-selected={k === at} className="fu-spotrow" data-kind={i.kind} onMouseMove={() => k !== at && setMoved(i.key)} onMouseDown={e => e.preventDefault()} onClick={e => use(i, e.metaKey || e.ctrlKey)}>
                      <span className="fu-spoticon"><Picture i={i} size={22} /></span>
                      <span className="fu-spottext"><span className="fu-spottitle">{i.title}</span><Said i={i} /></span>
                      <When i={i} />
                    </div>
                  );
                })}
              </div>
            ))}
          </div>
          {current && <Preview i={current} />}
        </div>
        {error && <p className="fu-spoterror" role="alert">{error}</p>}
        <div className="fu-spotfoot">
          <span aria-hidden="true">{`↑ ↓ to move, Enter to ${current && copies(current) ? 'copy' : current?.kind === 'action' || current?.kind === 'agent' ? 'do it' : 'open'}`}</span>
          <span>{busy && q.trim().length > 1 ? 'Looking in your files…' : total ? `${total.toLocaleString()} ${total === 1 ? 'file has' : 'files have'} it` : ''}</span>
        </div>
        <span className="fu-vh" role="status">{said}</span>
      </div>
    </dialog>
  );
}
