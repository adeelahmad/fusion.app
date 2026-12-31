// The notes as a tree, down the side of every page of the Notes place (and on its front page where there's no room
// for a side): starred ones, the ones changed last, then all of them, each opening onto what's inside. A note is dragged
// onto another to go in it, or to the line between two; "Move to…" does the same without dragging.
import {ReactNode, useEffect, useId, useRef, useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Content} from '@react-spectrum/s2/Content';
import {Dialog, DialogContainer} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {Menu, MenuItem, MenuSection, MenuTrigger} from '@react-spectrum/s2/Menu';
import {Text} from '@react-spectrum/s2/Text';
import {TextField} from '@react-spectrum/s2/TextField';
import Add from '@react-spectrum/s2/icons/Add';
import More from '@react-spectrum/s2/icons/More';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {AddTo} from '../collections/AddTo';
import {useApi} from '../api';
import {ErrorNote} from '../components/Page';
import {download} from '../download';
import {useEvents} from '../events';
import {keep, kept} from '../kept';
import {navigate, useLocation} from '../router';
import {go} from '../shell/Shell';
import {Line} from '../shell/icons';
import {countsChanged} from '../shell/counts';
import {openBeside} from './openBeside';
import {IconPicker} from './IconPicker';
import {change, duplicate, newNote, type Note, type Notes, toTrash, UNTITLED} from './model';
import './notes.css';

/** A read of the notes, asked for again when any of them changes. */
export function useNotes<T = Notes>(path: string | null = '/api/my-notes') {
  let res = useApi<T>(path);
  useEvents(ev => {
    if (path && ['my-notes', 'files', 'watch.done'].includes(ev?.type)) {
      res.reload();
    }
  });
  return res;
}

/** Its own icon, or a page's or a folder's. */
export const Face = ({n, size = 18}: {n: Pick<Note, 'icon' | 'folder'>; size?: number}) => (
  <span className="fu-noteface" aria-hidden style={{fontSize: size}}>{n.icon || <Line name={n.folder ? 'folder' : 'doc'} size={size} />}</span>
);

type Asked = {what: 'move' | 'icon' | 'rename' | 'collect'; n: Note} | null;

/** What can be done with a note, wherever it's listed. */
export function useNoteDoing(after?: (n: Note, what: string) => void) {
  let [asked, setAsked] = useState<Asked>(null);
  let act = async (n: Note, k: string) => {
    if (k === 'open') {
      navigate(n.href);
    } else if (k === 'aside') {
      openBeside(n.href);
    } else if (k === 'inside') {
      await newNote({parent: n.ref});
    } else if (k === 'star') {
      await change(n.ref, {starred: !n.starred});
    } else if (k === 'copy') {
      await duplicate(n.ref);
    } else if (k === 'template') {
      await change(n.ref, {template: n.template ? '' : 'page'}, n.template ? 'It’s an ordinary note again' : 'It’s with your templates now');
    } else if (k === 'daily') {
      await change(n.ref, {template: n.template === 'day' ? 'page' : 'day'}, n.template === 'day' ? 'Today’s note starts empty again' : 'Every new day’s note starts like this one');
    } else if (k === 'download' || k === 'all') {
      await download(`/api/my-notes/${n.ref}/download${k === 'all' ? '?under=1' : ''}`);
    } else if (k === 'trash') {
      if (!await toTrash(n)) {
        return;
      }
    } else {
      setAsked({what: k as 'move', n});
      return;
    }
    after?.(n, k);
  };
  let dialogs = (
    <DialogContainer onDismiss={() => setAsked(null)}>
      {asked?.what === 'move' ? <MoveNotes notes={[asked.n.ref]} title={`Move “${asked.n.title}”`} /> : asked?.what === 'icon' ? <IconPicker value={asked.n.icon} onPick={icon => void change(asked!.n.ref, {icon})} />
        : asked?.what === 'rename' ? <RenameNote n={asked.n} /> : asked?.what === 'collect' ? <AddTo refs={async () => [asked!.n.ref]} title={asked.n.title} onDone={() => after?.(asked!.n, 'collect')} /> : null}
    </DialogContainer>
  );
  return {act, dialogs};
}

export function NoteMenu({n, act, size = 'XS', extra, aside}: {n: Note; act: (n: Note, k: string) => void; size?: 'XS' | 'S' | 'M'; extra?: ReactNode; /** Another note is open, and this one can go beside it. */ aside?: boolean}) {
  return (
    <MenuTrigger>
      <ActionButton isQuiet size={size} aria-label={`More for ${n.title}`}><More /></ActionButton>
      <Menu onAction={k => act(n, String(k))}>
        <MenuSection>
          {aside && !n.folder ? <MenuItem id="aside" textValue="Open beside this note"><Text>Open beside this note</Text></MenuItem> : null}
          <MenuItem id="inside" textValue="New page inside"><Text>New page inside</Text></MenuItem>
          <MenuItem id="star" textValue={n.starred ? 'Unstar' : 'Star'}><Text>{n.starred ? 'Unstar' : 'Star'}</Text></MenuItem>
          <MenuItem id="rename" textValue="Rename"><Text>Rename…</Text></MenuItem>
          <MenuItem id="icon" textValue="Change the icon"><Text>Change the icon…</Text></MenuItem>
          <MenuItem id="move" textValue="Move to"><Text>Move to…</Text></MenuItem>
        </MenuSection>
        {!n.folder ? (
          <MenuSection>
            <MenuItem id="collect" textValue="Add to a collection"><Text>Add to a collection…</Text></MenuItem>
            <MenuItem id="copy" textValue="Duplicate"><Text>Duplicate</Text></MenuItem>
            <MenuItem id="template" textValue="Template"><Text>{n.template ? 'Stop using as a template' : 'Use as a template'}</Text></MenuItem>
            <MenuItem id="daily" textValue="Daily note"><Text>{n.template === 'day' ? 'Stop starting each day’s note with it' : 'Start each day’s note with it'}</Text></MenuItem>
          </MenuSection>
        ) : null}
        <MenuSection>
          {extra as any}
          {!n.folder ? <MenuItem id="download" textValue="Download as Markdown"><Text>Download as Markdown</Text></MenuItem> : null}
          {n.kids ? <MenuItem id="all" textValue="Download with the pages inside"><Text>Download with the pages inside</Text></MenuItem> : null}
          <MenuItem id="trash" textValue="Move to the trash"><Text>Move to the trash</Text></MenuItem>
        </MenuSection>
      </Menu>
    </MenuTrigger>
  );
}

function RenameNote({n}: {n: Note}) {
  let [title, setTitle] = useState(n.title === UNTITLED ? '' : n.title);
  return (
    <Dialog size="S">
      {({close}) => {
        let save = async () => {
          if (title.trim() && await change(n.ref, {title: title.trim()})) {
            close();
          }
        };
        return (
          <>
            <Heading slot="title">Rename</Heading>
            <Content><form onSubmit={e => {
              e.preventDefault();
              void save();
            }}><TextField label="Name" value={title} onChange={setTitle} autoFocus /></form></Content>
            <ButtonGroup>
              <Button variant="secondary" onPress={close}>Cancel</Button>
              <Button variant="accent" isDisabled={!title.trim()} onPress={save}>Rename</Button>
            </ButtonGroup>
          </>
        );
      }}
    </Dialog>
  );
}

/** One of the notes, found by its name; `top` offers the place above them all (null). */
export function PickNote({title, label, not, top, onPick}: {title: string; label: string; not: string[]; top?: string; onPick: (n: Note | null, close: () => void) => void}) {
  let [q, setQ] = useState('');
  let found = useApi<{items: (Note & {where: string})[]}>(`/api/my-notes/find?q=${encodeURIComponent(q)}`);
  let to = (found.data?.items || []).filter(x => !not.includes(x.ref));
  return (
    <Dialog size="M">
      {({close}) => (
        <>
          <Heading slot="title">{title}</Heading>
          <Content>
            <input type="search" className="fu-input fu-notefind" aria-label={label} placeholder={label} value={q} onChange={e => setQ(e.target.value)} autoFocus />
            <ErrorNote error={found.error} />
            <ul className="fu-notepick">
              {!q && top && <li><button type="button" onClick={() => onPick(null, close)}><Line name="home" size={18} /><span>{top}</span></button></li>}
              {to.map(x => <li key={x.ref}><button type="button" onClick={() => onPick(x, close)}><Face n={x} /><span>{x.title}</span><i>{x.where}</i></button></li>)}
            </ul>
            {found.data && !to.length && <p className="fu-muted">No note is called that.</p>}
          </Content>
          <ButtonGroup><Button variant="secondary" onPress={close}>Cancel</Button></ButtonGroup>
        </>
      )}
    </Dialog>
  );
}

/** Notes put in another, or at the top. */
export function MoveNotes({notes, title, onDone}: {notes: string[]; title: string; onDone?: () => void}) {
  return <PickNote title={title} label="Find the note to put it in" not={notes} top="The top, in nothing" onPick={async (to, close) => {
    let done = 0;
    for (let ref of notes) {
      if (!await change(ref, {parent: to?.ref || ''})) {
        break;
      }
      done++;
    }
    if (done === notes.length) {
      close();
      ToastQueue.positive(to ? `Moved into “${to.title}”` : 'Moved to the top', {timeout: 3000});
    }
    onDone?.();
  }} />;
}

/** Which are open, kept between visits. */
function useOpen(): [Set<string>, (ref: string, on?: boolean) => void] {
  let [open, setOpen] = useState<Set<string>>(() => {
    try {
      return new Set(JSON.parse(kept('notes.open') || '[]'));
    } catch {
      return new Set();
    }
  });
  return [open, (ref, on) => setOpen(o => {
    let n = new Set(o);
    if (on ?? !n.has(ref)) {
      n.add(ref);
    } else {
      n.delete(ref);
    }
    keep('notes.open', JSON.stringify([...n].slice(-200)));
    return n;
  })];
}

const DRAG = 'application/x-fusion-note';
let dragged = '';

interface Way {open: Set<string>; toggle: (ref: string, on?: boolean) => void; act: (n: Note, k: string) => void; current: string}

function Branch({n, way, deep, up}: {n: Note; way: Way; deep: number; up: string}) {
  let open = way.open.has(n.ref) && n.kids > 0;
  let [over, setOver] = useState<'' | 'in' | 'before'>('');
  let id = useId();
  let where = (e: React.DragEvent) => (e.clientY - e.currentTarget.getBoundingClientRect().top < 9 ? 'before' as const : 'in' as const);
  return (
    <li>
      <div className="fu-noterow" data-over={over || undefined} data-current={n.ref === way.current || undefined} style={{paddingInlineStart: Math.min(deep, 8) * 14}} draggable
        onDragStart={e => {
          dragged = n.ref;
          e.dataTransfer.setData(DRAG, n.ref);
          e.dataTransfer.setData('text/uri-list', window.location.origin + n.href);
          e.dataTransfer.effectAllowed = 'copyMove';
        }}
        onDragEnd={() => {
          dragged = '';
        }}
        onDragOver={e => {
          if (dragged && dragged !== n.ref) {
            e.preventDefault();
            setOver(where(e));
          }
        }}
        onDragLeave={() => setOver('')}
        onDrop={e => {
          let what = dragged;
          let to = where(e);
          setOver('');
          if (!what || what === n.ref) {
            return;
          }
          e.preventDefault();
          void change(what, to === 'in' ? {parent: n.ref} : {parent: up, before: n.ref}).then(ok => ok && to === 'in' && way.toggle(n.ref, true));
        }}>
        {n.kids ? <button type="button" className="fu-noteopen" aria-expanded={open} aria-controls={id} aria-label={`Pages inside ${n.title}`} onClick={() => way.toggle(n.ref)}>
          <span data-shut={!open || undefined}><Line name="down" size={16} width={2.2} /></span></button> : <span className="fu-noteopen" />}
        <a href={n.href} aria-current={n.ref === way.current ? 'page' : undefined} title={n.title} draggable={false} onClick={e => go(e, n.href)}><Face n={n} /><span>{n.title}</span></a>
        <span className="fu-noteacts">
          <ActionButton isQuiet size="XS" aria-label={`New page inside ${n.title}`} onPress={() => {
            way.toggle(n.ref, true);
            way.act(n, 'inside');
          }}><Add /></ActionButton>
          <NoteMenu n={n} act={way.act} aside={!!way.current && way.current !== n.ref} />
        </span>
      </div>
      {open && <Under id={id} n={n} way={way} deep={deep + 1} />}
    </li>
  );
}

const FEW = 80;

/** Notes in the tree, a few at a time as it's scrolled: thousands drawn at once hold the whole page up for seconds.
 * The note that's open is always there. */
function Branches({id, notes, way, deep, up}: {id?: string; notes: Note[]; way: Way; deep: number; up: string}) {
  let [upTo, setUpTo] = useState(FEW);
  let end = useRef<HTMLLIElement>(null);
  let left = notes.length - upTo;
  useEffect(() => {
    if (left <= 0 || !end.current) {
      return;
    }
    let seen = new IntersectionObserver(es => es.some(e => e.isIntersecting) && setUpTo(n => n + FEW), {rootMargin: '300px'});
    seen.observe(end.current);
    return () => seen.disconnect();
  }, [upTo, left > 0]);
  let here = left > 0 ? notes.slice(upTo).find(n => n.ref === way.current) : undefined;
  return (
    <ul id={id}>
      {notes.slice(0, upTo).map(n => <Branch key={n.ref} n={n} way={way} deep={deep} up={up} />)}
      {here && <Branch key={here.ref} n={here} way={way} deep={deep} up={up} />}
      {left > 0 && <li ref={end}><button type="button" className="fu-link fu-treemore" onClick={() => setUpTo(n => n + FEW)}>{`Show more (${left.toLocaleString()})`}</button></li>}
    </ul>
  );
}

function Under({id, n, way, deep}: {id: string; n: Note; way: Way; deep: number}) {
  let res = useNotes<{notes: Note[]}>(`/api/my-notes?under=${n.ref}`);
  return <Branches id={id} notes={res.data?.notes || []} way={way} deep={deep} up={n.ref} />;
}

function Part({id, label, children, first = true, end}: {id: string; label: string; children: ReactNode; first?: boolean; end?: ReactNode}) {
  let key = `notes.part.${id}`;
  let [open, setOpen] = useState(() => (kept(key) ?? (first ? '1' : '0')) === '1');
  let at = useId();
  return (
    <section>
      <div className="fu-sidehead">
        <button type="button" className="fu-sidetoggle" aria-expanded={open} aria-controls={at} onClick={() => {
          keep(key, open ? '0' : '1');
          setOpen(!open);
        }}><span className="fu-notechev" data-shut={!open || undefined}><Line name="down" size={14} width={2.4} /></span><span>{label}</span></button>
        {end}
      </div>
      {open && <div id={at}>{children}</div>}
    </section>
  );
}

/** `whole`: on the front page, without what's shown there already. */
export function NoteTree({whole}: {whole?: boolean}) {
  let {pathname} = useLocation();
  let res = useNotes();
  let [open, toggle] = useOpen();
  let current = /^\/notes\/([xn]\d+)$/.exec(pathname)?.[1] || '';
  let {act, dialogs} = useNoteDoing((n, k) => k === 'trash' && n.ref === current && navigate('/notes'));
  let way: Way = {open, toggle, act, current};
  // the way down to the note that's open is open too
  let above = useApi<{above?: Note[]}>(current ? `/api/my-notes/${current}` : null).data?.above;
  useEffect(() => above?.forEach(n => toggle(n.ref, true)), [above]);
  useEffect(() => {
    if (res.data) {
      countsChanged();
    }
  }, [res.data?.count]);
  let d = res.data;
  let flat = (l: Note[]) => <ul>{l.map(n => (
    <li key={n.ref}><div className="fu-noterow" data-current={n.ref === current || undefined}>
      <a href={n.href} title={n.title} onClick={e => go(e, n.href)}><Face n={n} /><span>{n.title}</span></a><span className="fu-noteacts"><NoteMenu n={n} act={act} aside={!!current && current !== n.ref} /></span></div></li>
  ))}</ul>;
  return (
    <nav className="fu-notetree" aria-label="Your notes">
      <ErrorNote error={res.error} onRetry={res.reload} />
      {!!d?.starred.length && !whole && <Part id="starred" label="Starred">{flat(d.starred)}</Part>}
      {!!d?.recent.length && !whole && d.count > 6 && <Part id="recent" label="Changed last" first={false}>{flat(d.recent.slice(0, 6))}</Part>}
      <Part id="all" label="Notes" end={<ActionButton isQuiet size="XS" aria-label="New note" onPress={() => void newNote()}><Add /></ActionButton>}>
        <Branches notes={d?.notes || []} way={way} deep={0} up="" />
        {d && !d.notes.length && <p className="fu-sideempty">Nothing here yet. Press + to write your first note.</p>}
      </Part>
      {dialogs}
    </nav>
  );
}
