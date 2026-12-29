// A text box where @ links anything Fusion knows (at.tsx). The text is kept with each mention as a link (refs.ts); the box
// shows only its name. `line`: one line, where Enter does what it does without the @. `bare`: the browser's own box, for
// a page that styles its own; else React Spectrum's.
import {ReactNode, useEffect, useRef} from 'react';
import {flushSync} from 'react-dom';
import {TextArea} from '@react-spectrum/s2/TextArea';
import {TextField} from '@react-spectrum/s2/TextField';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {useAt} from './at';
import {read, write} from './refs';

export interface MentionAreaProps {
  value: string;
  onChange: (value: string) => void;
  /** When the box is left, not when something is picked from its list. */
  onBlur?: () => void;
  label?: string;
  'aria-label'?: string;
  description?: string;
  placeholder?: string;
  autoFocus?: boolean;
  size?: 'S' | 'M';
  line?: boolean;
  bare?: boolean;
  id?: string;
  rows?: number;
  maxLength?: number;
  /** Whether @ can make a to-do of words that find nothing. */
  makes?: boolean;
  /** After the box, in its line. */
  children?: ReactNode;
}

export function MentionArea({value, onChange, onBlur, description, line, bare, id, rows, maxLength, makes, children, ...rest}: MentionAreaProps) {
  let box = useRef<HTMLDivElement>(null);
  let known = useRef(new Map<string, string>());
  let {shown, pages} = read(value);
  pages.forEach((path, label) => known.current.set(label, path));
  let field = () => box.current?.querySelector<HTMLInputElement | HTMLTextAreaElement>('textarea, input') ?? null;

  let at = useAt({
    makes,
    before: () => {
      let el = field();
      return el && el.selectionStart === el.selectionEnd ? el.value.slice(0, el.selectionStart ?? 0) : null;
    },
    has: from => [...known.current.keys()].some(l => from.startsWith(l)),
    put: (f, typed) => {
      let el = field();
      if (!el) {
        return;
      }
      let label = `@${f.name.replace(/[[\]\n]/g, ' ')}`;
      known.current.set(label, f.path);
      let end = el.selectionStart ?? el.value.length;
      let from = end - typed;
      let caret = from + label.length + 1;
      // at once: what's typed next goes after the name, however busy the computer is
      flushSync(() => onChange(write(`${el.value.slice(0, from)}${label} ${el.value.slice(end).replace(/^ /, '')}`, known.current)));
      el.focus();
      el.setSelectionRange(caret, caret);
    }
  });

  // the box keeps the focus, so it says which one is picked (React Spectrum's takes no aria of ours)
  let aria = JSON.stringify(at.aria);
  useEffect(() => {
    let el = field();
    for (let k of ['aria-autocomplete', 'aria-controls', 'aria-activedescendant']) {
      let v = JSON.parse(aria)[k];
      if (v) {
        el?.setAttribute(k, v);
      } else {
        el?.removeAttribute(k);
      }
    }
  }, [aria]);

  let typed = (v: string) => {
    onChange(write(v, known.current));
    requestAnimationFrame(at.look);
  };
  // (an address in a mention counts for nothing: the box is as long as what's seen)
  let own = {id, placeholder: rest.placeholder, autoFocus: rest.autoFocus, 'aria-label': rest['aria-label'], maxLength, value: shown};
  let hint = description ?? 'Type @ to link a person, a file, a to-do or anything else in Fusion.';
  return (
    <div ref={box} className="fu-atbox" data-line={line || undefined} onKeyDownCapture={at.onKey} onKeyUp={at.look} onClick={at.look} onBlur={e => {
      if (!e.currentTarget.contains(e.relatedTarget)) {
        at.close();
        onBlur?.();
      }
    }}>
      {bare
        ? line ? <input type="text" autoComplete="off" {...own} onChange={e => typed(e.target.value)} /> : <textarea rows={rows} {...own} onChange={e => typed(e.target.value)} />
        : line ? <TextField {...rest} autoComplete="off" maxLength={maxLength} value={shown} onChange={typed} description={description} styles={style({width: 'full'})} />
          : <TextArea {...rest} maxLength={maxLength} value={shown} onChange={typed} description={hint} styles={style({width: 'full'})} />}
      {children}
      {at.list}
    </div>
  );
}
