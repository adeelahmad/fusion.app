// Small pieces of the mail page: an icon button with its name and key, a menu of choices, the times to come back at.
import {ReactNode, useEffect, useRef, useState} from 'react';
import {Line, LineIcon} from '../shell/icons';
import {copy} from '../components/CopyLine';
import {laters, soon} from './model';

export function Tap({icon, label, hint, onPress, pressed, disabled, filled, children}: {
  icon: LineIcon; label: string; hint?: string; onPress: () => void; pressed?: boolean; disabled?: boolean; filled?: boolean; children?: ReactNode;
}) {
  return (
    <button type="button" className="fu-mailtap" aria-label={label} title={hint ? `${label} (${hint})` : label} aria-pressed={pressed} disabled={disabled}
      data-filled={filled || undefined} data-words={children ? true : undefined} onClick={e => {
        e.preventDefault();
        e.stopPropagation();
        onPress();
      }}>
      <Line name={icon} size={20} />{children}
    </button>
  );
}

export interface Choice {id: string; label: ReactNode; note?: string; icon?: LineIcon; onPick: () => void; line?: boolean}

/** A button that opens a menu: arrows move, Esc closes, and the focus comes back to the button. */
export function Menu({icon, label, hint, choices, children, words, disabled, foot, up, start}: {
  icon: LineIcon; label: string; hint?: string; choices: Choice[]; children?: ReactNode; words?: string; disabled?: boolean; foot?: (close: () => void) => ReactNode; up?: boolean; start?: boolean;
}) {
  let [open, setOpen] = useState(false);
  let box = useRef<HTMLSpanElement>(null);
  let button = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    if (!open) {
      return;
    }
    let close = (e: MouseEvent) => !box.current?.contains(e.target as Node) && setOpen(false);
    window.addEventListener('mousedown', close);
    box.current?.querySelector<HTMLElement>('[role=menuitem]')?.focus();
    return () => window.removeEventListener('mousedown', close);
  }, [open]);
  let shut = () => {
    setOpen(false);
    button.current?.focus();
  };
  return (
    <span ref={box} className="fu-mailmenu" onKeyDown={e => {
      if (!open) {
        return;
      }
      e.stopPropagation();
      if (e.key === 'Escape') {
        e.preventDefault();
        shut();
      } else if ((e.key === 'ArrowDown' || e.key === 'ArrowUp') && (e.target as HTMLElement).role === 'menuitem') {
        e.preventDefault();
        let all = [...box.current!.querySelectorAll<HTMLElement>('[role=menuitem]')];
        let at = all.indexOf(document.activeElement as HTMLElement);
        all[(at + (e.key === 'ArrowDown' ? 1 : all.length - 1)) % all.length]?.focus();
      }
    }}>
      <button ref={button} type="button" className="fu-mailtap" aria-haspopup="menu" aria-expanded={open} aria-label={label} title={hint ? `${label} (${hint})` : label} disabled={disabled}
        data-words={words ? true : undefined} data-menu={label} onClick={e => {
          e.preventDefault();
          e.stopPropagation();
          setOpen(o => !o);
        }}>
        <Line name={icon} size={20} />{words}{children}
      </button>
      {open && (
        <div className="fu-menu fu-mailchoices" data-up={up || undefined} data-start={start || undefined}>
          <div role="menu" aria-label={label}>
            {choices.map(c => (
              <button key={c.id} type="button" role="menuitem" tabIndex={-1} className="fu-menuitem" data-line={c.line || undefined} onClick={e => {
                e.preventDefault();
                e.stopPropagation();
                shut();
                c.onPick();
              }}>
                {c.icon && <Line name={c.icon} size={18} />}<span>{c.label}</span>{c.note && <small>{c.note}</small>}
              </button>
            ))}
          </div>
          {foot?.(shut)}
        </div>
      )}
    </span>
  );
}

/** A menu of times: this evening, tomorrow, or one picked. */
export function When({icon, label, hint, words, onPick, back, up, disabled, start}: {
  icon: LineIcon; label: string; hint?: string; words?: string; onPick: (at: Date) => void; back?: () => void; up?: boolean; disabled?: boolean; start?: boolean;
}) {
  let [own, setOwn] = useState('');
  let least = new Date(Date.now() + 60000 - new Date().getTimezoneOffset() * 60000).toISOString().slice(0, 16);
  return (
    <Menu icon={icon} label={label} hint={hint} words={words} up={up} disabled={disabled} start={start}
      choices={[...(back ? [{id: 'back', label: 'Back to the inbox now', onPick: back}] : []), ...laters().map(l => ({id: l.id, label: l.label, note: soon(l.at), onPick: () => onPick(l.at)}))]}
      foot={close => (
        <form className="fu-mailown" onSubmit={e => {
          e.preventDefault();
          let at = new Date(own);
          if (own && at.getTime() > Date.now()) {
            close();
            onPick(at);
          }
        }}>
          <label>Another time<input type="datetime-local" value={own} min={least} onChange={e => setOwn(e.target.value)} /></label>
          <button type="submit" className="fu-btn fu-sm" disabled={!own || new Date(own).getTime() <= Date.now()}>Set</button>
        </form>
      )} />
  );
}

const TINTS = ['conv', 'mixed', 'music', 'good', 'warn', 'bad'];
/** Someone's first letter on a colour of their own. */
export function Face({name, address}: {name: string; address: string}) {
  let n = [...(address || name)].reduce((a, c) => (a * 31 + c.charCodeAt(0)) >>> 0, 7) % TINTS.length;
  return <span className="fu-mailface" aria-hidden="true" style={{background: `var(--fu-${TINTS[n]}-bg)`, color: `var(--fu-${TINTS[n]})`}}>{([...(name || address || '?').replace(/^\W+/, '')][0] || '?').toUpperCase()}</span>;
}

/** The code an email brought to type somewhere, copied with a press. */
export function Code({code}: {code: string}) {
  return (
    <button type="button" className="fu-mailcode" title="Copy the code" onClick={e => {
      e.preventDefault();
      e.stopPropagation();
      copy(code);
    }}><Line name="clipboard" size={16} />Copy <b>{code}</b></button>
  );
}
