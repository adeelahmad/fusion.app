// What every place of the app is made of: a heading with its main button, a list of rows, and beside it a card about
// the row that's picked (over the page on a phone or a narrow window).
import {ReactNode, useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Content, DialogContainer, Heading} from '@react-spectrum/s2/Dialog';
import {FullscreenDialog} from '@react-spectrum/s2/FullscreenDialog';
import {keep, kept} from '../kept';
import {go, useMedia} from '../shell/Shell';
import {Line, LineIcon} from '../shell/icons';
import '../search/search.css';
import './place.css';

const WIDE = '(min-width: 1240px)';

/** What's picked in a list. On a wide window the first row is, until another one is. */
export function usePicked<T>(rows: T[], key: (t: T) => string) {
  let wide = useMedia(WIDE);
  let [picked, setPicked] = useState<string | null>(null);
  let found = picked == null ? undefined : rows.find(r => key(r) === picked);
  return {
    wide,
    current: found ?? (wide ? rows[0] : undefined) ?? null,
    pick: (t: T) => setPicked(key(t)),
    /** Whether a row is the one the card is about. */
    is: (t: T) => wide && key(t) === key(found ?? rows[0]),
    clear: () => setPicked(null)
  };
}

/** The card beside a list; over the page on a phone or a narrow window. */
export function Beside({about, onClose, children}: {about?: string; onClose?: () => void; children?: ReactNode}) {
  let wide = useMedia(WIDE);
  if (wide) {
    return children ? <aside className="fu-details" aria-label={about ? `About ${about}` : undefined}>{children}</aside> : null;
  }
  return (
    <DialogContainer onDismiss={() => onClose?.()}>
      {children ? (
        <FullscreenDialog>
          {({close}) => (
            <>
              <Heading slot="title">{about || 'Details'}</Heading>
              <ButtonGroup><Button variant="secondary" onPress={close}>Close</Button></ButtonGroup>
              <Content><div className="fu-details fu-detailsover">{children}</div></Content>
            </>
          )}
        </FullscreenDialog>
      ) : null}
    </DialogContainer>
  );
}

/** A place's page: its heading, what it's for, its list, and the card about what's picked. */
export function PlacePage({title, lead, actions, children, details, about, onClose, roomy}: {
  title: ReactNode; lead?: ReactNode; actions?: ReactNode; children: ReactNode;
  /** The card, and what it's about (its name to a screen reader). */
  details?: ReactNode; about?: string; onClose?: () => void;
  /** Half the page for the card: it holds something to read. */
  roomy?: boolean;
}) {
  let wide = useMedia(WIDE);
  return (
    <div className="fu-place" data-side={wide && !!details || undefined} data-roomy={roomy || undefined}>
      <div className="fu-placemain">
        <header className="fu-placehead">
          <div><h1>{title}</h1>{lead && <p>{lead}</p>}</div>
          {actions && <div className="fu-placeacts">{actions}</div>}
        </header>
        {children}
      </div>
      <Beside about={about} onClose={onClose}>{details}</Beside>
    </div>
  );
}

/** A list with its heading, and what can be done with all of it. */
export function List({title, note, actions, children, empty}: {title?: ReactNode; note?: ReactNode; actions?: ReactNode; children?: ReactNode; empty?: ReactNode}) {
  return (
    <section className="fu-placelist">
      {(title || actions) && <div className="fu-placelisthead"><h2>{title}</h2>{note && <span>{note}</span>}{actions}</div>}
      {empty ? <div className="fu-placeempty">{empty}</div> : <ul>{children}</ul>}
    </section>
  );
}

/** One line of a list. Pressing it picks it; its name opens it. */
export function Row({icon, lead, title, href, meta, tags, end, current, onPick, children}: {
  icon?: LineIcon; lead?: ReactNode; title: string; href?: string; meta?: ReactNode; tags?: (string | {name: string; href: string})[];
  end?: ReactNode; current?: boolean; onPick?: () => void; children?: ReactNode;
}) {
  return (
    <li className="fu-row" data-current={current || undefined}>
      <div className="fu-rowlead">{lead ?? (icon && <span className="fu-rowicon" aria-hidden><Line name={icon} size={22} /></span>)}</div>
      <div className="fu-rowbody" onClick={onPick}>
        <h3>{href && !onPick ? <a href={href} onClick={e => go(e, href)}>{title}</a>
          : onPick ? <button type="button" aria-current={current || undefined} onClick={e => {
            e.stopPropagation();
            onPick();
          }}>{title}</button> : title}</h3>
        {meta && <p>{meta}</p>}
        {!!tags?.length && (
          <div className="fu-resultchips">
            {tags.map(t => (typeof t === 'string' ? <span key={t}>{t}</span> : <a key={t.href} href={t.href} onClick={e => {
              e.stopPropagation();
              go(e, t.href);
            }}>{t.name}</a>))}
          </div>
        )}
        {children}
      </div>
      {end && <div className="fu-rowend">{end}</div>}
    </li>
  );
}

/** On, waiting, off or in trouble, in a word. */
export function State({tone, children}: {tone: 'good' | 'wait' | 'bad' | 'off'; children: ReactNode}) {
  return <span className="fu-state" data-tone={tone}>{children}</span>;
}

/** The top of a card: what it is, its name, a line about it, and what can be done with it (the first is the main one). */
export function CardHead({type, title, meta, children}: {type?: ReactNode; title: ReactNode; meta?: ReactNode; children?: ReactNode}) {
  return (
    <div className="fu-dethead">
      {type && <span className="fu-dettype">{type}</span>}
      <h2>{title}</h2>
      {meta && <p>{meta}</p>}
      {children && <div className="fu-detacts">{children}</div>}
    </div>
  );
}

export function Act({icon, children, href, onPress, main, disabled, label}: {icon?: LineIcon; children: ReactNode; href?: string; onPress?: () => void; main?: boolean; disabled?: boolean; /** Said by a screen reader in place of a short word many rows share. */ label?: string}) {
  let inside = <>{icon && <Line name={icon} size={18} />}{children}</>;
  let cls = `fu-btn fu-sm${main ? ' fu-on' : ''}`;
  return href ? <a className={cls} href={href} aria-label={label} onClick={e => go(e, href)}>{inside}</a>
    : <button type="button" className={cls} disabled={disabled} aria-label={label} onClick={onPress}>{inside}</button>;
}

/** One part of a card, folded: its name and a word on what's in it. What's inside is made the first time it opens,
 * and which parts are open is kept (under `store`), so the next one opens the same way. */
export function Fold({id, title, note, children, store = 'details.open', first = []}: {
  id: string; title: string; note?: ReactNode; children: () => ReactNode; store?: string;
  /** What's open before anything was opened or closed. */
  first?: string[];
}) {
  let openNow = (): string[] => {
    try {
      return JSON.parse(kept(store) || 'null') || first;
    } catch {
      return first;
    }
  };
  let [open, setOpen] = useState(() => openNow().includes(id));
  return (
    <div className="fu-fold" data-open={open || undefined}>
      <h3>
        <button type="button" aria-expanded={open} onClick={() => {
          let rest = openNow().filter(x => x !== id);
          keep(store, JSON.stringify(open ? rest : [...rest, id]));
          setOpen(!open);
        }}><b>{title}</b><span>{note}</span><Line name="down" size={18} /></button>
      </h3>
      {open && <div className="fu-foldbody">{children()}</div>}
    </div>
  );
}

/** Names and values, one a line. */
export function Facts({rows}: {rows: [string, ReactNode][]}) {
  return <dl className="fu-detfacts">{rows.filter(([, v]) => v != null && v !== '' && v !== false).map(([k, v]) => <div key={k}><dt>{k}</dt><dd>{v}</dd></div>)}</dl>;
}
