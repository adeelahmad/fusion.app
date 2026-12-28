// The collections, down the side like a chat app's channels: # family-dinners. Starred ones first, then the
// rest; a collection with recordings that came in since you last opened it is bold with how many, and on top (New
// ones on top, on unless you turn it off; the one you open keeps its place while it's open); the one open is
// filled. Sections fold, sort by name, newest recording or size; + makes one, Browse lists them all. Under the
// Library's sections, and from Collections in the rail on every page (a phone has them in More). Alt+↑/↓ moves between
// them from anywhere.
import {useCallback, useEffect, useId, useMemo, useRef, useState} from 'react';
import {MenuTrigger, Menu, MenuItem, MenuSection, Header as MenuHeader} from '@react-spectrum/s2/Menu';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {DialogContainer, DialogTrigger} from '@react-spectrum/s2/Dialog';
import {Popover} from '@react-spectrum/s2/Popover';
import {Text} from '@react-spectrum/s2/Text';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import More from '@react-spectrum/s2/icons/More';
import Add from '@react-spectrum/s2/icons/Add';
import {get, patch, Collection} from '../api';
import {navigate, useLocation} from '../router';
import {useEvents} from '../events';
import {NewCollectionDialog} from '../pages/CollectionsPage';
import {channel} from '../channel';
import {keep, kept} from '../kept';
import {Line} from '../shell/icons';
import {RailButton} from '../shell/RailButton';

type Row = Collection & {starred?: number | null; new?: number; last?: number | null};
type Sort = 'name' | 'recent' | 'size';

function stored<T>(name: string, fallback: T): T {
  try {
    let v = kept(name);
    return v === null ? fallback : (JSON.parse(v) as T);
  } catch {
    return fallback;
  }
}

function keepJson(name: string, v: unknown) {
  keep(name, JSON.stringify(v));  // (private mode: not remembered)
}

/** The collections, kept current from the event stream (and anything on the page that changes one). */
export function useSidebarCollections() {
  let [rows, setRows] = useState<Row[] | null>(null);
  let last = useRef(0);
  let load = useCallback(() => {
    last.current = Date.now();
    get<Row[]>('/api/collections').then(setRows).catch(() => {});
  }, []);
  useEffect(() => {
    load();
    let on = () => load();
    window.addEventListener('fusion:collections', on);
    return () => window.removeEventListener('fusion:collections', on);
  }, [load]);
  useEvents(ev => {
    if (ev?.type === 'collections' || ev?.type === 'watch.done') {
      load();
    } else if (ev?.type === 'watch.file' && Date.now() - last.current > 15000) {
      load();  // recordings coming in: their counts, now and then (not each file)
    }
  });
  return {rows, setRows, reload: load};
}

/** The collections as the bar lists them. The one open (and `held`) stays with the new ones. */
function inOrder(rows: Row[], sort: Sort, newTop: boolean, openId: number, held: number | null) {
  let by: Record<Sort, (a: Row, b: Row) => number> = {
    name: (a, b) => channel(a.name).localeCompare(channel(b.name)),
    recent: (a, b) => (b.last || 0) - (a.last || 0) || channel(a.name).localeCompare(channel(b.name)),
    size: (a, b) => b.members - a.members || channel(a.name).localeCompare(channel(b.name))
  };
  let list = [...rows].sort(by[sort]);
  if (newTop) {
    let fresh = (c: Row) => ((c.new || 0) > 0 && c.id !== openId) || c.id === held;
    list.sort((a, b) => Number(fresh(b)) - Number(fresh(a)));  // (a stable sort: the chosen order among each)
  }
  return list;
}

const openIn = (pathname: string) => Number((pathname.match(/^\/collections\/(\d+)/) || [])[1] || 0);

function Item({c, current, onStar}: {c: Row; current: boolean; onStar: (c: Row) => void}) {
  let fresh = (c.new || 0) > 0 && !current;
  return (
    <li>
      <a href={`/collections/${c.id}`} className="fu-chan" aria-current={current ? 'page' : undefined} data-new={fresh || undefined}
        title={`${c.name}${c.description ? ` - ${c.description}` : ''} (${c.members.toLocaleString()} recording${c.members === 1 ? '' : 's'})`}
        onClick={e => {
          if (e.button === 0 && !e.metaKey && !e.ctrlKey && !e.shiftKey && !e.altKey) {
            e.preventDefault();
            navigate(`/collections/${c.id}`);
          }
        }}
>
        <span className="fu-hash" aria-hidden>#</span>
        <span className="fu-channame">{channel(c.name)}</span>
        {fresh && <span className="fu-chanbadge" aria-label={`${c.new} new`}>{(c.new || 0) > 99 ? '99+' : c.new}</span>}
      </a>
      <button type="button" className="fu-chanstar" aria-pressed={!!c.starred} aria-label={c.starred ? `Unstar ${c.name}` : `Star ${c.name}`}
        title={c.starred ? 'Unstar' : 'Star: keep it at the top'} onClick={() => onStar(c)}>
        <svg viewBox="0 0 20 20" width="16" height="16" aria-hidden>
          <path d="M10 2.6l2.2 4.6 5 .7-3.6 3.5.9 5-4.5-2.4-4.5 2.4.9-5L2.8 7.9l5-.7z" fill={c.starred ? 'currentColor' : 'none'} stroke="currentColor" strokeWidth="1.5" strokeLinejoin="round" />
        </svg>
      </button>
    </li>
  );
}

function SectionHead({id, label, open, onToggle, count, children}: {id: string; label: string; open: boolean; onToggle: () => void; count?: number; children?: React.ReactNode}) {
  return (
    <div className="fu-sidehead">
      <button type="button" className="fu-sidetoggle" aria-expanded={open} aria-controls={id} onClick={onToggle}>
        <svg viewBox="0 0 12 12" width="12" height="12" aria-hidden style={{transform: open ? 'none' : 'rotate(-90deg)', transition: 'transform .12s'}}>
          <path d="M2.5 4.5L6 8l3.5-3.5" fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
        <span>{label}</span>
        {!open && count ? <span className="fu-muted">{count}</span> : null}
      </button>
      {children}
    </div>
  );
}

/** `embedded`: under the Library's sections, which already link to the whole list. */
export function CollectionsSidebar({onNavigate, embedded}: {onNavigate?: () => void; embedded?: boolean}) {
  let {pathname} = useLocation();
  let {rows, setRows} = useSidebarCollections();
  let [sort, setSort] = useState<Sort>(() => stored('side.sort', 'name'));
  let [newTop, setNewTop] = useState<boolean>(() => stored('side.newtop', true));
  // the collection you open stays where it was (with the new ones) until you open another
  let [held, setHeld] = useState<number | null>(null);
  let [shut, setShut] = useState<Record<string, boolean>>(() => stored('side.shut', {}));
  let [making, setMaking] = useState(false);
  let id = useId();
  let openId = openIn(pathname);
  let rowsRef = useRef(rows);
  rowsRef.current = rows;
  useEffect(() => {
    let row = (rowsRef.current || []).find(c => c.id === openId);
    setHeld(row && (row.new || 0) > 0 ? openId : null);
  }, [openId]);

  let sorted = useMemo(() => inOrder(rows || [], sort, newTop, openId, held), [rows, sort, newTop, openId, held]);
  let starred = sorted.filter(c => c.starred);
  let rest = sorted.filter(c => !c.starred);

  let toggle = (k: string) => setShut(s => {
    let n = {...s, [k]: !s[k]};
    keepJson('side.shut', n);
    return n;
  });
  let star = async (c: Row) => {
    let on = !c.starred;
    setRows(r => (r || []).map(x => (x.id === c.id ? {...x, starred: on ? Date.now() / 1000 : null} : x)));
    try {
      await patch(`/api/collections/${c.id}`, {starred: on});
    } catch (e: any) {
      ToastQueue.negative(e.message);
      setRows(r => (r || []).map(x => (x.id === c.id ? {...x, starred: c.starred} : x)));
    }
  };
  let pickSort = (s: Sort) => {
    setSort(s);
    keepJson('side.sort', s);
  };
  let unread = (rows || []).filter(c => (c.new || 0) > 0 && c.id !== openId).length;

  return (
    <nav className="fu-side" aria-label="Collections">
      <div className="fu-sidescroll">
        {starred.length > 0 && (
          <section>
            <SectionHead id={`${id}-starred`} label="Starred" open={!shut.starred} onToggle={() => toggle('starred')} count={starred.length} />
            {!shut.starred && (
              <ul id={`${id}-starred`} className="fu-chans">
                {starred.map(c => <Item key={c.id} c={c} current={c.id === openId} onStar={star} />)}
              </ul>
            )}
          </section>
        )}
        <section>
          <SectionHead id={`${id}-all`} label="Collections" open={!shut.all} onToggle={() => toggle('all')} count={unread || rest.length}>
            <span className="fu-sideacts">
              <MenuTrigger>
                <ActionButton isQuiet size="XS" aria-label="Collections: sort and more"><More /></ActionButton>
                <Menu onAction={k => {
                  let key = String(k);
                  if (key === 'browse') {
                    navigate('/collections');
                    onNavigate?.();
                  } else if (key === 'new') {
                    setMaking(true);
                  } else if (key === 'newtop') {
                    setNewTop(v => {
                      keepJson('side.newtop', !v);
                      return !v;
                    });
                  } else {
                    pickSort(key as Sort);
                  }
                }}>
                  <MenuSection>
                    <MenuHeader>Sort</MenuHeader>
                    <MenuItem id="name" textValue="By name"><Text>{`${sort === 'name' ? '✓ ' : ''}By name`}</Text></MenuItem>
                    <MenuItem id="recent" textValue="Newest recording first"><Text>{`${sort === 'recent' ? '✓ ' : ''}Newest recording first`}</Text></MenuItem>
                    <MenuItem id="size" textValue="Most recordings first"><Text>{`${sort === 'size' ? '✓ ' : ''}Most recordings first`}</Text></MenuItem>
                    <MenuItem id="newtop" textValue="New ones on top"><Text>{`${newTop ? '✓ ' : ''}New ones on top`}</Text></MenuItem>
                  </MenuSection>
                  <MenuSection>
                    <MenuItem id="new" textValue="New collection"><Text>New collection…</Text></MenuItem>
                    <MenuItem id="browse" textValue="Browse collections"><Text>Browse collections</Text></MenuItem>
                  </MenuSection>
                </Menu>
              </MenuTrigger>
              <ActionButton isQuiet size="XS" aria-label="New collection" onPress={() => setMaking(true)}><Add /></ActionButton>
            </span>
          </SectionHead>
          {!shut.all && (
            <ul id={`${id}-all`} className="fu-chans">
              {rest.map(c => <Item key={c.id} c={c} current={c.id === openId} onStar={star} />)}
              {rows && !rows.length && <li className="fu-sideempty">No collections yet: group recordings by hand or by rules.</li>}
            </ul>
          )}
        </section>
        <div className="fu-sidefoot">
          <button type="button" className="fu-chan fu-chanadd" onClick={() => setMaking(true)}>
            <span className="fu-hash" aria-hidden>+</span><span className="fu-channame">Add a collection</span>
          </button>
          {!embedded && <a href="/collections" className="fu-chan" aria-current={pathname === '/collections' ? 'page' : undefined} onClick={e => {
            e.preventDefault();
            navigate('/collections');
            onNavigate?.();
          }}>
            <span className="fu-hash" aria-hidden>≡</span><span className="fu-channame">Browse collections</span>
          </a>}
        </div>
      </div>
      <DialogContainer onDismiss={() => setMaking(false)}>
        {making && <NewCollectionDialog />}
      </DialogContainer>
    </nav>
  );
}

/** Collections in the rail: the bar on any page, with how many have something new, and Alt+↑/↓ from anywhere. */
export function CollectionsButton() {
  let {pathname} = useLocation();
  let {rows} = useSidebarCollections();
  let [open, setOpen] = useState(false);
  let openId = openIn(pathname);
  let unread = (rows || []).filter(c => (c.new || 0) > 0 && c.id !== openId).length;
  useEffect(() => {
    let key = (e: KeyboardEvent) => {
      if (!e.altKey || (e.key !== 'ArrowUp' && e.key !== 'ArrowDown') || !rows?.length) {
        return;
      }
      let shut = stored<Record<string, boolean>>('side.shut', {});
      let list = inOrder(rows, stored('side.sort', 'name'), stored('side.newtop', true), openId, null);
      let order = [...(shut.starred ? [] : list.filter(c => c.starred)), ...(shut.all ? [] : list.filter(c => !c.starred))];
      if (!order.length) {
        return;
      }
      let at = order.findIndex(c => c.id === openId);
      let down = e.key === 'ArrowDown';
      let next = order[at < 0 ? (down ? 0 : order.length - 1) : (at + (down ? 1 : -1) + order.length) % order.length];
      e.preventDefault();
      navigate(`/collections/${next.id}`);
    };
    window.addEventListener('keydown', key);
    return () => window.removeEventListener('keydown', key);
  }, [rows, openId]);
  useEffect(() => setOpen(false), [pathname]);
  return (
    <DialogTrigger isOpen={open} onOpenChange={setOpen}>
      <RailButton icon={<Line name="folder" />} label={`Collections${unread ? `, ${unread} with something new` : ''}`} count={unread}>Collections</RailButton>
      <Popover placement="right bottom"><div className="fu-collpop"><CollectionsSidebar onNavigate={() => setOpen(false)} /></div></Popover>
    </DialogTrigger>
  );
}
