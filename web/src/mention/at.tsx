// The @ of every box a person types in (ADR-197): what's typed after an @ is looked up in everything Fusion has, listed
// under the box, and picked with the arrows and Enter or a click; Esc keeps the @ as typed. The box itself is whatever it
// is: `MentionArea` for a text box, or anything that can say what's before the cursor (an email being written).
import {KeyboardEvent, ReactNode, useEffect, useId, useRef, useState} from 'react';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {post} from '../api';
import {Line, type LineIcon} from '../shell/icons';
import type {Item} from '../spotlight/model';
import {byName, Found, FoundGroup, inFiles, inGroups} from './find';
import './mention.css';

/** An @ that starts a word, and what's typed after it. (Not the one in an email address.) */
const TYPING = /(?:^|[^\p{L}\p{N}._-])@([^@\n]{0,40})$/u;

/** What @ can make when it isn't there yet, from the words typed. A new kind is a line here. */
interface Make {kind: string; name: string; icon: LineIcon; make: (words: string) => Promise<Found>}
const MAKES: Make[] = [
  {kind: 'todo', name: 'New to-do', icon: 'check', make: async words => {
    let t = await post('/api/todos', {text: words}) as {id: number; text: string};
    return {ref: `todo:${t.id}`, kind: 'todo', group: 'To-dos', name: t.text, detail: 'To-do', icon: 'check', href: `/todos/${t.id}`, path: `/todos/${t.id}`};
  }},
  {kind: 'event', name: 'New event', icon: 'calendar', make: async words => {
    let {event: e} = await post('/api/calendar/events', {words}) as {event: {id: string; ref: string}};
    let page = `/calendar?event=${e.id}`;
    return {ref: e.ref, kind: 'event', group: 'Events', name: words, detail: 'Event', icon: 'calendar', href: page, path: page};
  }},
  {kind: 'note', name: 'New note', icon: 'note', make: async words => {
    let n = await post('/api/my-notes', {title: words}) as {ref: string; title: string; href: string};
    return {ref: n.ref, kind: 'note', group: 'Notes', name: n.title, detail: 'Note', icon: 'note', href: n.href, path: n.href};
  }}
];

/** What's found for some words, best first; a moment later, the files with those words in them. null: nothing's asked. */
export function useFound(q: string | null, each = 4): FoundGroup[] {
  let [found, setFound] = useState<{q: string; groups: FoundGroup[]} | null>(null);
  useEffect(() => {
    if (q == null) {
      setFound(null);
      return;
    }
    let stop = new AbortController();
    let lists: (Item[] | undefined)[] = [];
    let put = (n: number, items: Item[]) => {
      if (!stop.signal.aborted) {
        lists[n] = items;
        setFound({q, groups: inGroups(lists, each)});
      }
    };
    byName(q, stop.signal).then(l => put(0, l)).catch(() => {});
    let later = setTimeout(() => inFiles(q, stop.signal).then(l => put(1, l)).catch(() => {}), 250);
    return () => {
      stop.abort();
      clearTimeout(later);
    };
  }, [q, each]);
  return found?.groups ?? [];
}

type Choice = {found: Found} | {make: Make; words: string};

/** The list under a box: which line is picked, the keys that move it, and what a screen reader is told. `q` null: shut. */
export function usePicker({q, onPick, onShut, makes = true, without}: {
  q: string | null; onPick: (f: Found) => void; onShut: () => void; makes?: boolean; without?: string;
}) {
  let id = useId();
  let groups = useFound(q).map(g => ({...g, items: g.items.filter(f => f.ref !== without)})).filter(g => g.items.length);
  let words = (q || '').trim();
  let [picked, setPicked] = useState(0);
  useEffect(() => setPicked(0), [q]);
  let things = groups.flatMap(g => g.items);
  let new_ = makes && words.length > 1 ? MAKES.map(make => ({make, words})) : [];
  let all: Choice[] = [...things.map(found => ({found})), ...new_];
  let open = q != null && all.length > 0;
  // (something new is made only when it's asked for: with nothing found, Enter goes on as it would without the list)
  let on = things.length ? Math.min(picked, all.length - 1) : picked - 1;

  useEffect(() => {
    if (open && on >= 0) {
      document.getElementById(`${id}-${on}`)?.scrollIntoView({block: 'nearest'});
    }
  }, [open, on, id]);

  let take = (c: Choice) => {
    if ('found' in c) {
      onPick(c.found);
    } else {
      c.make.make(c.words).then(onPick, e => ToastQueue.negative(e instanceof Error ? e.message : String(e)));
    }
  };
  /** Whether the key was the list's. */
  let onKey = (e: KeyboardEvent): boolean => {
    if (!open || e.nativeEvent.isComposing) {
      return false;
    }
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      let next = ((on + (e.key === 'ArrowDown' ? 1 : -1)) + all.length) % all.length;
      setPicked(things.length ? next : next + 1);
    } else if ((e.key === 'Enter' || e.key === 'Tab') && !e.shiftKey && !e.metaKey && !e.ctrlKey && on >= 0) {
      take(all[on]);
    } else if (e.key === 'Escape') {
      onShut();
    } else {
      return false;
    }
    e.preventDefault();
    e.stopPropagation();
    return true;
  };
  let option = (c: Choice, i: number, icon: LineIcon, name: string, detail: string) => (
    <div key={i} id={`${id}-${i}`} role="option" aria-selected={i === on} onMouseMove={() => i !== on && setPicked(things.length ? i : i + 1)} onClick={e => {
      e.stopPropagation();
      take(c);
    }}>
      <Line name={icon} size={18} /><span>{name}</span>{detail && <span>{detail}</span>}
    </div>
  );
  let n = 0;
  let list: ReactNode = <>
    {open && (
      <div className="fu-atmenu" role="listbox" id={`${id}-list`} aria-label="Things to link" onMouseDown={e => e.preventDefault()}>
        {groups.map(g => (
          <div key={g.name} role="group" aria-label={g.name}>
            <h4 aria-hidden="true">{g.name}</h4>
            {g.items.map(f => option({found: f}, n++, f.icon, f.name, f.detail))}
          </div>
        ))}
        {new_.length > 0 && (
          <div role="group" aria-label="Not there yet">
            {things.length > 0 && <hr aria-hidden="true" />}
            {new_.map(m => option(m, n++, 'add', `${m.make.name} “${words}”`, ''))}
          </div>
        )}
      </div>
    )}
    <span className="fu-atcount" role="status">{open ? things.length ? `${things.length} found` : 'Nothing found' : ''}</span>
  </>;
  return {
    open, list, onKey,
    /** For the box, which keeps the focus and says which line is picked. */
    aria: {'aria-autocomplete': 'list' as const, 'aria-controls': open ? `${id}-list` : undefined, 'aria-activedescendant': open && on >= 0 ? `${id}-${on}` : undefined}
  };
}

/** @ in any box. `before`: the words before the cursor, null when some are selected. `put`: what was picked goes in place
 * of the last `typed` characters (the @ and what follows it). `has`: whether these words, from an @, are a mention
 * already. Call `look` whenever the words or the cursor may have changed. */
export function useAt({before, put, has, makes}: {before: () => string | null; put: (f: Found, typed: number) => void; has?: (from: string) => boolean; makes?: boolean}) {
  let [at, setAt] = useState<{from: number; q: string} | null>(null);
  let done = useRef(-1);
  let look = () => {
    let text = before() ?? '';
    let m = TYPING.exec(text);
    let from = m ? text.length - m[1].length - 1 : -1;
    if (!m) {
      done.current = -1;
    }
    if (!m || from === done.current || /^\s/.test(m[1]) || has?.(text.slice(from))) {
      setAt(null);
      return;
    }
    setAt(now => (now?.from === from && now.q === m[1] ? now : {from, q: m[1]}));
  };
  let picker = usePicker({
    q: at?.q ?? null, makes,
    onPick: f => {
      if (at) {
        setAt(null);
        put(f, at.q.length + 1);
      }
    },
    onShut: () => {
      done.current = at?.from ?? -1;
      setAt(null);
    }
  });
  return {...picker, look, close: () => setAt(null)};
}
