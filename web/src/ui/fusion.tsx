// The pieces of the Fusion look as React components (their styles are fusion.css): page header with tabs, pill groups,
// outline and primary buttons, chips, the tool group, the checkbox the legend uses, cards with bars, numbered items.
import {ReactNode, useEffect, useRef, useState} from 'react';
import './fusion.css';

type Opt = [string, ReactNode] | [string, ReactNode, {disabled?: boolean; title?: string}];

export function PageHead({title, sub, tabs, tab, onTab, actions}: {
  title: ReactNode;
  sub?: ReactNode;
  tabs?: [string, ReactNode][];
  tab?: string;
  onTab?: (id: string) => void;
  actions?: ReactNode;
}) {
  return (
    <div className="fu-head">
      <div>
        <h1 className="fu-h1">{title}</h1>
        {sub && <p className="fu-sub">{sub}</p>}
        {tabs && (
          <div role="tablist" className="fu-tabs">
            {tabs.map(([id, label]) => (
              <button key={id} type="button" role="tab" aria-selected={id === tab} className="fu-tab" onClick={() => onTab?.(id)}>
                {label}
              </button>
            ))}
          </div>
        )}
      </div>
      {actions && <div className="fu-actions">{actions}</div>}
    </div>
  );
}

/** A group of pills, one pressed (a segmented control). */
export function Pills({label, value, onChange, options, small}: {
  label: string;
  value: string;
  onChange: (id: string) => void;
  options: Opt[];
  small?: boolean;
}) {
  return (
    <div role="group" aria-label={label} className={'fu-pills' + (small ? ' fu-sm' : '')}>
      {options.map(([id, text, more]) => (
        <button key={id} type="button" className="fu-pill" aria-pressed={id === value} disabled={more?.disabled}
          title={more?.title} onClick={() => onChange(id)}>
          {text}
        </button>
      ))}
    </div>
  );
}

export function Btn({children, onPress, pressed, primary, quiet, small, disabled, title, label, type = 'button'}: {
  children: ReactNode;
  onPress?: () => void;
  pressed?: boolean;
  primary?: boolean;
  quiet?: boolean;
  small?: boolean;
  disabled?: boolean;
  title?: string;
  label?: string;
  type?: 'button' | 'submit';
}) {
  let cls = 'fu-btn' + (primary ? ' fu-primary' : '') + (quiet ? ' fu-quiet' : '') + (small ? ' fu-sm' : '');
  return (
    <button type={type} className={cls} aria-pressed={pressed} disabled={disabled} title={title} aria-label={label} onClick={onPress}>
      {children}
    </button>
  );
}

/** A button that opens something (a menu, a popover): rounded, with ▾. */
export function Drop({children, open, onPress, label}: {children: ReactNode; open?: boolean; onPress?: () => void; label?: string}) {
  return (
    <button type="button" className="fu-drop" aria-expanded={!!open} aria-label={label} onClick={onPress}>
      {children} <span aria-hidden="true">▾</span>
    </button>
  );
}

export function Chip({children, tone, title}: {children: ReactNode; tone?: 'positive' | 'negative' | 'notice' | 'info'; title?: string}) {
  return <span className={'fu-chip' + (tone ? ` fu-${tone}` : '')} title={title}>{children}</span>;
}

/** The legend's checkbox: a 22px box with a tick, then whatever it labels. */
export function Check({checked, onChange, children, count, disabled, title}: {
  checked: boolean;
  onChange?: (v: boolean) => void;
  children: ReactNode;
  count?: ReactNode;
  disabled?: boolean;
  title?: string;
}) {
  return (
    <button type="button" className="fu-check" aria-pressed={checked} disabled={disabled} title={title} onClick={() => onChange?.(!checked)}>
      <span aria-hidden="true" className="fu-box">{checked ? '✓' : ''}</span>
      {children}
      {count != null && <span className="fu-count">{count}</span>}
    </button>
  );
}

export function Tools({label, children}: {label: string; children: ReactNode}) {
  return <div role="group" aria-label={label} className="fu-tools">{children}</div>;
}

export function Tool({label, pressed, onPress, children}: {label: string; pressed?: boolean; onPress?: () => void; children: ReactNode}) {
  return (
    <button type="button" className="fu-tool" title={label} aria-label={label} aria-pressed={!!pressed} onClick={onPress}>
      {children}
    </button>
  );
}

export function Card({children, className, style}: {children: ReactNode; className?: string; style?: React.CSSProperties}) {
  return <div className={'fu-card' + (className ? ` ${className}` : '')} style={style}>{children}</div>;
}

export function Bar({children, thin}: {children: ReactNode; thin?: boolean}) {
  return <div className={'fu-bar' + (thin ? ' fu-thin' : '')}>{children}</div>;
}

export function Num({n}: {n: ReactNode}) {
  return <span className="fu-num">{n}</span>;
}

export function Spacer() {
  return <span style={{flex: 1}} />;
}

/** The design's small line icons (20px, 1.8px strokes). */
export const ICONS: Record<string, ReactNode> = {
  pointer: <path d="M6 3l10 6-4.5 1.5L10 15z" fill="currentColor" stroke="currentColor" strokeWidth="1.8" strokeLinejoin="round" />,
  add: <path d="M4 3l9 5.5-4 1.3L7.6 14zM15 11v6M12 14h6" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinejoin="round" strokeLinecap="round" />,
  box: <path d="M3.5 3.5h13v13h-13z" fill="none" stroke="currentColor" strokeWidth="1.8" strokeDasharray="2.5 2" />,
  lasso: <path d="M10 3.5c4.4 0 7 2 7 4.6s-2.6 4.6-7 4.6-7-2-7-4.6 2.6-4.6 7-4.6zM6 12.5c-1 2-.2 3.8 2 4" fill="none" stroke="currentColor" strokeWidth="1.8" strokeDasharray="2.5 2" strokeLinecap="round" />,
  download: <path d="M10 3v9m-4-4l4 4 4-4M4 16h12" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />,
  plus: <path d="M10 4v12M4 10h12" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" />,
  minus: <path d="M4 10h12" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" />,
  fit: <path d="M3 7V3h4M13 3h4v4M17 13v4h-4M7 17H3v-4" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" />,
  play: <path d="M7 4.5v11l9-5.5z" fill="currentColor" />,
  pause: <path d="M6.5 4.5v11M13.5 4.5v11" stroke="currentColor" strokeWidth="2.4" strokeLinecap="round" />,
  back: <path d="M9 5L4 10l5 5M16 5l-5 5 5 5" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" />,
  forward: <path d="M11 5l5 5-5 5M4 5l5 5-5 5" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" />,
  next: <path d="M5 4.500v11l8-5.500zM15 4.500v11" fill="currentColor" stroke="currentColor" strokeWidth="1.6" strokeLinejoin="round" strokeLinecap="round" />,
  previous: <path d="M15 4.500v11L7 10zM5 4.500v11" fill="currentColor" stroke="currentColor" strokeWidth="1.6" strokeLinejoin="round" strokeLinecap="round" />,
  pop: <path d="M17 9V4.500H3v11h5.500M10.500 11.500H17v4h-6.500z" fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinejoin="round" strokeLinecap="round" />,
  close: <path d="M5 5l10 10M15 5L5 15" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" />,
  panel: <path d="M3.5 4.5h13v11h-13zM8 4.5v11" fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinejoin="round" />,
  more: <path d="M5 10h.01M10 10h.01M15 10h.01" fill="none" stroke="currentColor" strokeWidth="2.6" strokeLinecap="round" />
};

export function Icon({name, size = 20}: {name: keyof typeof ICONS | string; size?: number}) {
  return <svg aria-hidden="true" width={size} height={size} viewBox="0 0 20 20">{ICONS[name]}</svg>;
}

/** A button that opens a short list of choices (Export picture: PNG or SVG; Reprocess: …). */
export function MenuButton({children, items, onPick, small, drop, disabled, title, align = 'start'}: {
  children: ReactNode;
  items: [string, ReactNode][];
  onPick: (id: string) => void;
  small?: boolean;
  drop?: boolean;
  disabled?: boolean;
  title?: string;
  align?: 'start' | 'end';
}) {
  let [open, setOpen] = useState(false);
  let ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!open) {
      return;
    }
    let close = (e: MouseEvent) => {
      if (ref.current && !ref.current.contains(e.target as Node)) {
        setOpen(false);
      }
    };
    let key = (e: KeyboardEvent) => e.key === 'Escape' && setOpen(false);
    window.addEventListener('mousedown', close);
    window.addEventListener('keydown', key);
    return () => {
      window.removeEventListener('mousedown', close);
      window.removeEventListener('keydown', key);
    };
  }, [open]);
  return (
    <div ref={ref} style={{position: 'relative', display: 'inline-flex'}}>
      <button type="button" className={(drop ? 'fu-drop' : 'fu-btn') + (small ? ' fu-sm' : '')} aria-haspopup="menu" aria-expanded={open}
        disabled={disabled} title={title} onClick={() => setOpen(o => !o)}>
        {children}{drop && <span aria-hidden="true">▾</span>}
      </button>
      {open && (
        <div role="menu" className="fu-menu" style={{top: '100%', marginTop: 6, [align === 'end' ? 'right' : 'left']: 0}}>
          {items.map(([id, label]) => (
            <button key={id} type="button" role="menuitem" className="fu-menuitem" onClick={() => {
              setOpen(false);
              onPick(id);
            }}>{label}</button>
          ))}
        </div>
      )}
    </div>
  );
}

/** A button that opens a panel of its own (Rules, Recordings: All): closes on a click outside or Escape. */
export function PopButton({label, children, drop = true, width = 360, align = 'start', pressed}: {
  label: ReactNode;
  children: (close: () => void) => ReactNode;
  drop?: boolean;
  width?: number;
  align?: 'start' | 'end';
  pressed?: boolean;
}) {
  let [open, setOpen] = useState(false);
  let ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!open) {
      return;
    }
    let close = (e: MouseEvent) => {
      if (ref.current && !ref.current.contains(e.target as Node)) {
        setOpen(false);
      }
    };
    let key = (e: KeyboardEvent) => e.key === 'Escape' && setOpen(false);
    window.addEventListener('mousedown', close);
    window.addEventListener('keydown', key);
    return () => {
      window.removeEventListener('mousedown', close);
      window.removeEventListener('keydown', key);
    };
  }, [open]);
  return (
    <div ref={ref} style={{position: 'relative', display: 'inline-flex'}}>
      <button type="button" className={drop ? 'fu-drop' : 'fu-btn'} aria-expanded={open} data-on={pressed || undefined} onClick={() => setOpen(o => !o)}>
        {label}{drop && <span aria-hidden="true">▾</span>}
      </button>
      {open && (
        <div className="fu-pop" style={{top: '100%', marginTop: 6, width, [align === 'end' ? 'right' : 'left']: 0}}>
          {children(() => setOpen(false))}
        </div>
      )}
    </div>
  );
}
