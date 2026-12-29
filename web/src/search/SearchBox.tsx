// The one search box (Home, the row on top of every page, the results page): type, or press the microphone and speak;
// suggestions come from the archive itself as you type. Enter opens the results. "/" puts the cursor in it.
import {useCallback, useEffect, useId, useRef, useState} from 'react';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {get} from '../api';
import {navigate, useLocation} from '../router';
import {Line, LineIcon} from '../shell/icons';
import {Mic, Saying, warmUp} from '../voice/voice';
import {useFound} from '../mention/at';
import {findFeatures} from '../shell/places';
import {openSpotlight, SPOTLIGHT_KEY} from '../spotlight/Spotlight';
import {askedOf, findHref, Suggestion} from './model';
import './search.css';

const ICON: Record<Suggestion['kind'], LineIcon> = {value: 'tune', operator: 'tune', recent: 'clock', person: 'people', collection: 'folder', title: 'doc'};
const LONGEST_MS = 60_000;

export function SearchBox({big, autoFocus}: {big?: boolean; autoFocus?: boolean}) {
  let {pathname, params} = useLocation();
  let here = pathname === '/find' ? params.get('q') || '' : '';
  let [q, setQ] = useState(here);
  let [open, setOpen] = useState(false);
  let [list, setList] = useState<Suggestion[]>([]);
  let [at, setAt] = useState(-1);
  let [hearing, setHearing] = useState<'off' | 'listening' | 'reading'>('off');
  let input = useRef<HTMLInputElement>(null);
  let mic = useRef<Mic | null>(null);
  let saying = useRef<Saying | null>(null);
  let id = useId();
  useEffect(() => setQ(here), [here]);

  // (Home's box has the cursor from the start: its list waits for a click or a key, so the page stays clear)
  // suggestions a moment after the last key; an old answer never replaces a newer one
  useEffect(() => {
    if (!open || q.startsWith('@')) {
      setList(l => (l.length ? [] : l));
      return;
    }
    let ctl = new AbortController();
    let t = setTimeout(() => {
      get<{suggestions: Suggestion[]}>(`/api/search/complete?q=${encodeURIComponent(q)}&limit=8`, ctl.signal)
        .then(r => {
          setList(r.suggestions);
          setAt(-1);
        }, () => {});
    }, 120);
    return () => {
      clearTimeout(t);
      ctl.abort();
    };
  }, [q, open]);

  let go = useCallback((text: string) => {
    if (!text.trim()) {
      input.current?.focus();
      return;
    }
    setOpen(false);
    // on the results page the tab and the tools stay as they are
    let kept: Record<string, string> = {};
    if (window.location.pathname === '/find') {
      kept = askedOf(new URLSearchParams(window.location.search));
      delete kept.q;
    }
    navigate(findHref(text, kept));
    input.current?.blur();
  }, []);

  let take = (s: Suggestion) => {
    setQ(s.q);
    if (s.kind === 'operator' || s.kind === 'value') {
      input.current?.focus();  // (an operator waits for its value, a value for the words)
    } else {
      go(s.q);
    }
  };

  let visit = (href: string) => {
    setOpen(false);
    if (q.startsWith('@')) {
      setQ('');
    }
    navigate(href);
    input.current?.blur();
  };

  // "/" as on Google; a recording's page keeps it for finding in the transcript
  useEffect(() => {
    let onKey = (e: KeyboardEvent) => {
      let el = e.target as HTMLElement;
      if (e.key !== '/' || e.metaKey || e.ctrlKey || e.altKey || /^\/(file|resource)\//.test(window.location.pathname)) {
        return;
      }
      if (['INPUT', 'TEXTAREA', 'SELECT'].includes(el.tagName) || el.isContentEditable || el.closest('[role=dialog]')) {
        return;
      }
      e.preventDefault();
      input.current?.focus();
      input.current?.select();
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, []);
  useEffect(() => () => {
    saying.current?.drop();
    mic.current?.close();
  }, []);

  let stop = async () => {
    let m = mic.current;
    if (!m) {
      return;
    }
    let said = saying.current;
    mic.current = null;
    saying.current = null;
    if (!said) {
      m.close();
      setHearing('off');
      return;
    }
    setHearing('reading');
    try {
      let words = said.finish();       // (takes the last of the sound at once)
      m.close();
      let text = await words;
      if (text) {
        setQ(text);
        go(text);
      } else {
        ToastQueue.info('Nothing was heard. Speak a little closer to the microphone.', {timeout: 4000});
      }
    } catch (e: any) {
      ToastQueue.negative(e?.message || 'What you said couldn’t be heard.', {timeout: 8000});
    } finally {
      setHearing('off');
    }
  };
  let speak = async () => {
    if (hearing === 'listening') {
      stop();
      return;
    }
    if (hearing === 'reading') {
      return;
    }
    warmUp();
    let m = new Mic();
    try {
      await m.open();
    } catch (e: any) {
      ToastQueue.negative(e?.name === 'NotAllowedError' ? 'The microphone is blocked. Allow it for this page in your browser, then try again.' : e?.message || 'The microphone didn’t open.', {timeout: 8000});
      return;
    }
    mic.current = m;
    m.begin();
    saying.current = new Saying(m, words => words && setQ(words));
    setHearing('listening');
    setTimeout(() => mic.current === m && stop(), LONGEST_MS);
  };

  // the app's own pages by name, old names too ("duplicates", "graph"): under what the archive has, two at most
  let pages = open && q.trim().length > 2 ? findFeatures(q).slice(0, 2).map(f => (
    {href: f.href, icon: f.icon || f.place.icon, name: `Open ${f.label}`, about: f.why || (f.place.label === f.label ? 'Page' : f.place.label)}
  )) : [];
  // an @ first, as anywhere else: the thing itself, opened (ADR-197)
  let things = useFound(open && q.startsWith('@') ? q.slice(1) : null, 3).flatMap(g => g.items.map(f => ({href: f.path, icon: f.icon, name: f.name, about: f.detail || g.name})));
  if (q.startsWith('@')) {
    pages = things.slice(0, 10);
  }
  let all = list.length + pages.length;
  let shown = open && all > 0;
  return (
    <form role="search" className="fu-search" data-big={big || undefined} data-open={shown || undefined} onSubmit={e => {
      e.preventDefault();
      if (shown && at >= list.length) {
        visit(pages[at - list.length].href);
      } else if (shown && at >= 0) {
        take(list[at]);
      } else if (shown && q.startsWith('@')) {
        visit(pages[0].href);
      } else {
        go(q);
      }
    }} onBlur={e => {
      if (!e.currentTarget.contains(e.relatedTarget as Node | null)) {
        setOpen(false);
      }
    }}>
      <div className="fu-searchbar">
        <span className="fu-searchlens" aria-hidden><Line name="search" size={20} /></span>
        <input ref={input} type="text" role="combobox" aria-label="Search your files" aria-expanded={shown} aria-controls={`${id}-list`} aria-autocomplete="list"
          aria-activedescendant={shown && at >= 0 ? `${id}-${at}` : undefined} autoComplete="off" autoCapitalize="off" enterKeyHint="search" spellCheck={false}
          autoFocus={autoFocus} value={q} placeholder={hearing === 'listening' ? 'Listening…' : hearing === 'reading' ? 'Writing down what you said…' : big ? 'Search or ask anything' : 'Search or ask'}
          onFocus={() => !big && setOpen(true)} onClick={() => setOpen(true)} onChange={e => {
            setQ(e.target.value);
            setOpen(true);
          }} onKeyDown={e => {
            if (e.key === 'ArrowDown') {
              e.preventDefault();
              setOpen(true);
              if (all) {
                setAt(x => (x + 1) % all);
              }
            } else if (e.key === 'ArrowUp' && shown) {
              e.preventDefault();
              setAt(x => (x <= 0 ? all - 1 : x - 1));
            } else if (e.key === 'Escape' && shown) {
              e.preventDefault();
              e.stopPropagation();
              setOpen(false);
            }
          }} />
        {q && (
          <button type="button" className="fu-searchbtn" aria-label="Clear the search" onClick={() => {
            setQ('');
            input.current?.focus();
          }}><Line name="close" size={20} /></button>
        )}
        <button type="button" className="fu-searchbtn" aria-label={hearing === 'listening' ? 'Stop and search' : 'Search by voice'} aria-pressed={hearing === 'listening'} disabled={hearing === 'reading'} onClick={speak}>
          <Line name="mic" size={22} />
        </button>
        {!big && (
          <button type="button" className="fu-keybtn" title="Find pages, people, settings and things to do" onClick={() => {
            setOpen(false);
            openSpotlight(q);
          }}><span className="fu-sr-only">Find anything </span>{SPOTLIGHT_KEY}</button>
        )}
        {big && <button type="submit" className="fu-searchgo" aria-label="Search"><Line name="go" size={22} /></button>}
      </div>
      {shown && (
        <ul id={`${id}-list`} role="listbox" aria-label="Suggestions" className="fu-suggest">
          {list.map((s, i) => (
            <li key={`${s.kind}${s.q}`} id={`${id}-${i}`} role="option" aria-selected={i === at} onMouseDown={e => e.preventDefault()} onClick={() => take(s)}>
              <Line name={ICON[s.kind] || 'search'} size={20} />
              <span className="fu-suggesttext">{s.text}</span>
              {s.about && <span className="fu-suggestabout">{s.about}</span>}
            </li>
          ))}
          {pages.map((f, i) => (
            <li key={`${f.href} ${f.name}`} id={`${id}-${list.length + i}`} role="option" aria-selected={list.length + i === at} onMouseDown={e => e.preventDefault()} onClick={() => visit(f.href)}>
              <Line name={f.icon} size={20} />
              <span className="fu-suggesttext">{f.name}</span>
              <span className="fu-suggestabout">{f.about}</span>
            </li>
          ))}
        </ul>
      )}
    </form>
  );
}
