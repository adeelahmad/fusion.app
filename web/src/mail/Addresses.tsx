// The people a message goes to: each one a chip, those you write to offered as you type.
import {KeyboardEvent, useEffect, useId, useRef, useState} from 'react';
import {get, qs} from '../api';
import {Line} from '../shell/icons';
import {addressIn, looksRight, nameIn, people, said} from './model';

interface Contact {address: string; name: string}

export function Addresses({label, value, onChange, autoFocus, children}: {label: string; value: string; onChange: (v: string) => void; autoFocus?: boolean; children?: React.ReactNode}) {
  let list = people(value);
  let [typed, setTyped] = useState('');
  let [found, setFound] = useState<Contact[]>([]);
  let [on, setOn] = useState(0);
  let id = useId();
  let input = useRef<HTMLInputElement>(null);
  let have = new Set(list.map(addressIn));
  useEffect(() => {
    let q = typed.trim();
    if (!q) {
      setFound([]);
      return;
    }
    let stop = new AbortController();
    let t = setTimeout(() => get<{people: Contact[]}>(`/api/mail/contacts${qs({q})}`, stop.signal).then(r => {
      setFound(r.people);
      setOn(0);
    }, () => {}), 120);
    return () => {
      clearTimeout(t);
      stop.abort();
    };
  }, [typed]);
  let shown = found.filter(f => !have.has(f.address)).slice(0, 6);
  let open = !!typed.trim() && shown.length > 0;
  let add = (more: string[]) => {
    let next = [...list];
    for (let m of more) {
      if (!next.some(n => addressIn(n) === addressIn(m))) {
        next.push(m);
      }
    }
    onChange(next.join(', '));
    setTyped('');
    setFound([]);
  };
  let keys = (e: KeyboardEvent) => {
    if (e.nativeEvent.isComposing) {
      return;
    }
    if (open && (e.key === 'ArrowDown' || e.key === 'ArrowUp')) {
      e.preventDefault();
      setOn((on + (e.key === 'ArrowDown' ? 1 : shown.length - 1)) % shown.length);
    } else if (['Enter', 'Tab', ',', ';'].includes(e.key) && !e.metaKey && !e.ctrlKey && !e.shiftKey && typed.trim()) {
      e.preventDefault();
      add(open && !looksRight(typed) ? [said(shown[on].name, shown[on].address)] : people(typed));
    } else if (e.key === 'Escape' && open) {
      e.preventDefault();
      e.stopPropagation();
      setFound([]);
    } else if (e.key === 'Backspace' && !typed && list.length) {
      onChange(list.slice(0, -1).join(', '));
    }
  };
  return (
    <div className="fu-mailto" onClick={e => e.target === e.currentTarget && input.current?.focus()}>
      <label htmlFor={id}>{label}</label>
      <div className="fu-mailchips">
        {list.map((p, i) => (
          <span key={p + i} className="fu-mailchip" data-wrong={!looksRight(p) || undefined} title={looksRight(p) ? addressIn(p) : `${p} isn’t an email address`}>
            {nameIn(p)}
            <button type="button" aria-label={`Take ${nameIn(p)} off`} onClick={() => {
              onChange(list.filter((_, j) => j !== i).join(', '));
              input.current?.focus();
            }}><Line name="close" size={14} /></button>
          </span>
        ))}
        <input id={id} ref={input} value={typed} autoFocus={autoFocus} autoComplete="off" autoCapitalize="off" spellCheck={false} inputMode="email" role="combobox"
          aria-expanded={open} aria-controls={`${id}-list`} aria-autocomplete="list" aria-activedescendant={open ? `${id}-${on}` : undefined}
          onChange={e => setTyped(e.target.value)} onKeyDown={keys}
          onPaste={e => {
            let t = e.clipboardData.getData('text');
            if (/[,;\n]/.test(t) && t.includes('@')) {
              e.preventDefault();
              add(people(t));
            }
          }}
          onBlur={() => typed.trim() && add(people(typed))} />
        {open && (
          <div id={`${id}-list`} role="listbox" aria-label="People you write to" className="fu-atmenu fu-mailfound">
            {shown.map((f, i) => (
              <div key={f.address} id={`${id}-${i}`} role="option" aria-selected={i === on} onMouseDown={e => {
                e.preventDefault();
                add([said(f.name, f.address)]);
              }}>
                <span>{f.name || f.address}</span>{f.name && <span>{f.address}</span>}
              </div>
            ))}
          </div>
        )}
      </div>
      {children}
    </div>
  );
}
