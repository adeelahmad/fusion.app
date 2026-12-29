// A text box where @ tags anything Fusion knows: what it finds is listed under the box, the arrows and Enter pick one, Esc
// keeps the @ as typed. The text is kept with each mention as a link (refs.ts); the box shows only its name.
import {KeyboardEvent, useEffect, useId, useRef, useState} from 'react';
import {flushSync} from 'react-dom';
import {TextArea} from '@react-spectrum/s2/TextArea';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {Line} from '../shell/icons';
import type {Item} from '../spotlight/model';
import {byName, Found, FoundGroup, inFiles, inGroups} from './find';
import {read, write} from './refs';
import './mention.css';

export interface MentionAreaProps {
  value: string;
  onChange: (value: string) => void;
  label?: string;
  'aria-label'?: string;
  description?: string;
  autoFocus?: boolean;
  size?: 'S' | 'M';
}

const TYPING = /(?:^|[^\p{L}\p{N}._-])@([^@\n]{0,40})$/u;

export function MentionArea({value, onChange, description, ...rest}: MentionAreaProps) {
  let box = useRef<HTMLDivElement>(null);
  let id = useId();
  let known = useRef(new Map<string, string>());
  let {shown, pages} = read(value);
  pages.forEach((path, label) => known.current.set(label, path));
  // where the @ being typed is, and what's after it
  let [at, setAt] = useState<{from: number; q: string} | null>(null);
  let done = useRef(-1);
  let [groups, setGroups] = useState<FoundGroup[]>([]);
  let [picked, setPicked] = useState(0);
  let field = () => box.current?.querySelector('textarea') ?? null;

  let look = () => {
    let el = field();
    let before = el && el.selectionStart === el.selectionEnd ? el.value.slice(0, el.selectionStart) : '';
    let m = TYPING.exec(before);
    let from = m ? before.length - m[1].length - 1 : -1;
    if (!m || from === done.current || /^\s/.test(m[1]) || [...known.current.keys()].some(l => before.slice(from).startsWith(l))) {
      if (!m) {
        done.current = -1;
      }
      setAt(null);
      return;
    }
    setAt(now => (now?.from === from && now.q === m[1] ? now : {from, q: m[1]}));
  };

  useEffect(() => {
    if (!at) {
      setGroups([]);
      return;
    }
    let stop = new AbortController();
    let lists: (Item[] | undefined)[] = [];
    let put = (n: number, items: Item[]) => {
      if (!stop.signal.aborted) {
        lists[n] = items;
        setGroups(inGroups(lists, 4));
        if (!n) {
          setPicked(0);
        }
      }
    };
    byName(at.q, stop.signal).then(l => put(0, l)).catch(() => {});
    let later = setTimeout(() => inFiles(at.q, stop.signal).then(l => put(1, l)).catch(() => {}), 250);
    return () => {
      stop.abort();
      clearTimeout(later);
    };
  }, [at]);

  let all = groups.flatMap(g => g.items);
  let open = !!at && all.length > 0;
  let on = Math.min(picked, all.length - 1);

  // the box keeps the focus, so it says which one is picked
  useEffect(() => {
    let el = field();
    if (!el) {
      return;
    }
    el.setAttribute('aria-autocomplete', 'list');
    if (open) {
      el.setAttribute('aria-controls', `${id}-list`);
      el.setAttribute('aria-activedescendant', `${id}-${on}`);
      document.getElementById(`${id}-${on}`)?.scrollIntoView({block: 'nearest'});
    } else {
      el.removeAttribute('aria-controls');
      el.removeAttribute('aria-activedescendant');
    }
  }, [open, on, id, groups]);

  let pick = (f: Found) => {
    let el = field();
    if (!el || !at) {
      return;
    }
    let label = `@${f.name.replace(/[[\]\n]/g, ' ')}`;
    known.current.set(label, f.path);
    let caret = at.from + label.length + 1;
    let after = shown.slice(at.from + 1 + at.q.length);
    // at once: what's typed next goes after the name, however busy the computer is
    flushSync(() => {
      onChange(write(`${shown.slice(0, at.from)}${label} ${after.replace(/^ /, '')}`, known.current));
      setAt(null);
    });
    el.focus();
    el.setSelectionRange(caret, caret);
  };

  let keys = (e: KeyboardEvent) => {
    if (!open || e.nativeEvent.isComposing) {
      return;
    }
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      setPicked((on + (e.key === 'ArrowDown' ? 1 : all.length - 1)) % all.length);
    } else if ((e.key === 'Enter' || e.key === 'Tab') && !e.shiftKey) {
      pick(all[on]);
    } else if (e.key === 'Escape') {
      done.current = at!.from;
      setAt(null);
    } else {
      return;
    }
    e.preventDefault();
    e.stopPropagation();
  };

  let n = -1;
  return (
    <div ref={box} className="fu-atbox" onKeyDownCapture={keys} onKeyUp={look} onClick={look} onBlur={e => {
      if (!e.currentTarget.contains(e.relatedTarget)) {
        setAt(null);
      }
    }}>
      <TextArea {...rest} value={shown} onChange={v => {
        onChange(write(v, known.current));
        requestAnimationFrame(look);
      }} description={description ?? 'Type @ to tag a person, a file or anything else in Fusion.'} styles={style({width: 'full'})} />
      {open && (
        <div className="fu-atmenu" role="listbox" id={`${id}-list`} aria-label="Things to tag" onMouseDown={e => e.preventDefault()}>
          {groups.map(g => (
            <div key={g.name} role="group" aria-label={g.name}>
              <h4 aria-hidden="true">{g.name}</h4>
              {g.items.map(f => {
                n++;
                let i = n;
                return (
                  <div key={`${f.kind}${f.ref}`} id={`${id}-${i}`} role="option" aria-selected={i === on} onMouseMove={() => i !== on && setPicked(i)} onClick={e => {
                    e.stopPropagation();
                    pick(f);
                  }}>
                    <Line name={f.icon} size={18} /><span>{f.name}</span>{f.detail && <span>{f.detail}</span>}
                  </div>
                );
              })}
            </div>
          ))}
        </div>
      )}
      <span className="fu-atcount" role="status">{open ? `${all.length} found` : ''}</span>
    </div>
  );
}
