// Everything in a collection, whatever it is, arranged as you like: a list, a gallery, a table or a board; sorted by
// anything or in your own order; with columns of your own; and each way of looking at it kept under a name.
import {DragEvent, ReactNode, useEffect, useMemo, useRef, useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {DialogContainer} from '@react-spectrum/s2/Dialog';
import {Menu, MenuItem, MenuSection, MenuTrigger, SubmenuTrigger} from '@react-spectrum/s2/Menu';
import {Text} from '@react-spectrum/s2/Text';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import More from '@react-spectrum/s2/icons/More';
import {collectionsChanged} from '../App';
import {del, get, patch, post, put, qs, useApi} from '../api';
import {ErrorNote, Loading} from '../components/Page';
import {pageNumbers} from '../components/Pager';
import {useEvents} from '../events';
import {FieldInput, Ref} from '../fields/fields';
import {clock, date, plural, size} from '../format';
import {keep, kept} from '../kept';
import {Act, Beside, CardHead, Facts} from '../place/parts';
import {Track, usePlayer} from '../player';
import {navigate, setParams, useLocation} from '../router';
import {DetailsPanel} from '../search/DetailsPanel';
import {metaOf, TYPE} from '../search/model';
import {Thumb} from '../search/ResultRow';
import {RunOnFiles} from '../search/RunOnFiles';
import {TagFiles} from '../search/TagFiles';
import {go, useMedia} from '../shell/Shell';
import {nameNext, type Note} from '../notes/model';
import {Line} from '../shell/icons';
import {MenuButton, Pills, PopButton} from '../ui/fusion';
import {AddThings} from './AddThings';
import {AddTo} from './AddTo';
import {clipTrack, lengthOf} from './clips';
import {ColumnForm} from './ColumnForm';
import {asField, attempt, Column, countWords, Filter, groupWords, KINDS, Look, PLAIN, SHOWS, SORTS, Thing, Things as Data, valueWords, View} from './model';
import '../library/library.css';
import './collections.css';

const PER = {list: 50, gallery: 60, table: 100, board: 500};
const isFile = (t: Thing) => /^[mx]/.test(t.ref);
const canHave = (t: Thing, c: Column) => c.from !== 'recordings' || t.ref.startsWith('m');
const howWords = (t: Thing) => (t.how === 'added' ? 'Added by hand' : t.how === 'rule' ? 'Picked by the rules' : t.how.startsWith('flow:') ? 'Added by a workflow' : t.how);

function lookOf(v: View): Look {
  return {...PLAIN, ...v.settings, show: v.kind};
}
function keptLook(id: number): Look {
  try {
    return {...PLAIN, ...JSON.parse(kept(`collection.${id}.look`) || '{}')};
  } catch {
    return PLAIN;
  }
}
const same = (a: Look, b: Look) => JSON.stringify({...PLAIN, ...a}) === JSON.stringify({...PLAIN, ...b});

/** What can be done with one thing, from its row, its card or its cell. */
interface Doing {
  open: (t: Thing) => void;
  move: ((t: Thing, where: 'up' | 'down' | 'first' | 'last') => void) | null;
  set: (refs: string[], c: Column, v: any) => Promise<void>;
  out: (refs: string[]) => Promise<void>;
  to: (what: 'collect' | 'tag' | 'run', refs: string[], title: string) => void;
}

/** What it is, as a picture of it with its kind's icon in the corner, or that icon alone. */
function Look1({t}: {t: Thing}) {
  let icon = TYPE[t.type]?.icon || 'doc';
  return (
    <span className="fu-kindpic" data-picture={!!t.image || undefined} title={TYPE[t.type]?.label}>
      {t.image ? <><Thumb c={t} quiet /><i><Line name={icon} size={14} width={2.2} /></i></> : <Line name={icon} size={22} />}
      <span className="fu-sr">{TYPE[t.type]?.label}</span>
    </span>
  );
}

function Open({t}: {t: Thing}) {
  return <a href={t.href} onClick={e => {
    e.stopPropagation();
    go(e, t.href);
  }}>{t.title}</a>;
}

function ThingMenu({t, columns, on}: {t: Thing; columns: Column[]; on: Doing}) {
  let lists = columns.filter(c => c.type === 'choice' && c.options.choices?.length && canHave(t, c));
  return (
    <span onClick={e => e.stopPropagation()}>
      <MenuTrigger>
        <ActionButton isQuiet size="S" aria-label={`More for ${t.title}`}><More /></ActionButton>
        <Menu onAction={k => {
          let key = String(k);
          if (key === 'details') {
            on.open(t);
          } else if (key === 'open') {
            navigate(t.href);
          } else if (key === 'out') {
            void on.out([t.ref]);
          } else if (key.startsWith('move:')) {
            on.move?.(t, key.slice(5) as 'up');
          } else {
            on.to(key as 'tag', [t.ref], t.title);
          }
        }}>
          <MenuSection>
            <MenuItem id="open"><Text>Open</Text></MenuItem>
            <MenuItem id="details"><Text>Show everything about it</Text></MenuItem>
          </MenuSection>
          {on.move ? (
            <MenuSection>
              <MenuItem id="move:up"><Text>Move up</Text></MenuItem>
              <MenuItem id="move:down"><Text>Move down</Text></MenuItem>
              <MenuItem id="move:first"><Text>Move to the top</Text></MenuItem>
              <MenuItem id="move:last"><Text>Move to the bottom</Text></MenuItem>
            </MenuSection>
          ) : null}
          {lists.length ? (
            <MenuSection>
              {lists.map(c => (
                <SubmenuTrigger key={c.name}>
                  <MenuItem id={`set:${c.name}`}><Text>{c.label}</Text></MenuItem>
                  <Menu selectionMode="single" selectedKeys={t.values[c.name] ? [String(t.values[c.name])] : []} onAction={k => void on.set([t.ref], c, k === '' ? null : k)}>
                    {[...c.options.choices!.map(x => <MenuItem key={x} id={x}><Text>{x}</Text></MenuItem>), <MenuItem key="" id=""><Text>None</Text></MenuItem>]}
                  </Menu>
                </SubmenuTrigger>
              ))}
            </MenuSection>
          ) : null}
          <MenuSection>
            <MenuItem id="collect"><Text>Add to another collection…</Text></MenuItem>
            {isFile(t) ? <MenuItem id="tag"><Text>Tag it…</Text></MenuItem> : null}
            {isFile(t) ? <MenuItem id="run"><Text>Run a workflow on it…</Text></MenuItem> : null}
            <MenuItem id="out"><Text>Take out</Text></MenuItem>
          </MenuSection>
        </Menu>
      </MenuTrigger>
    </span>
  );
}

/** One value in the table: its words, and its editor once it's pressed. */
function Cell({t, c, links, onSet}: {t: Thing; c: Column; links: Record<string, Ref>; onSet: (v: any) => Promise<void>}) {
  let [editing, setEditing] = useState(false);
  let box = useRef<HTMLDivElement>(null);
  let button = useRef<HTMLButtonElement>(null);
  let v = t.values[c.name];
  let words = valueWords(c, v, links);
  useEffect(() => {
    if (editing) {
      (box.current?.querySelector('input, select, textarea, button') as HTMLElement | null)?.focus();
    }
  }, [editing]);
  if (!canHave(t, c)) {
    return <span className="fu-cellnone">–</span>;
  }
  if (!editing) {
    return (
      <button ref={button} type="button" className="fu-cell" aria-label={`${c.label} of ${t.title}: ${words || 'empty'}`} onClick={() => setEditing(true)}>
        {c.type === 'choice' && words ? <span className="fu-tag">{words}</span> : (c.type === 'tags' || c.type === 'multichoice') && Array.isArray(v) ? v.map((x: any) => <span key={String(x)} className="fu-tag">{String(x)}</span>) : words}
      </button>
    );
  }
  let done = () => {
    setEditing(false);
    requestAnimationFrame(() => button.current?.focus());
  };
  return (
    <div ref={box} className="fu-celledit" onBlur={e => !box.current?.contains(e.relatedTarget as Node) && setEditing(false)}
      onKeyDown={e => (e.key === 'Escape' || (e.key === 'Enter' && c.type !== 'longtext')) && setTimeout(done)}>
      <FieldInput field={asField(c, v, links)} onSave={x => void onSet(x)} />
    </div>
  );
}

/** Drag a thing to another place in the order, or another lane of the board. */
function useDrag(onDrop: (ref: string, onto: string, after: boolean) => void) {
  let [drag, setDrag] = useState<{ref: string; onto: string; after: boolean} | null>(null);
  return {
    drag,
    item: (t: Thing) => ({
      draggable: true,
      'data-dragging': drag?.ref === t.ref || undefined,
      'data-drop': drag && drag.onto === t.ref && drag.ref !== t.ref ? (drag.after ? 'after' : 'before') : undefined,
      onDragStart: (e: DragEvent<HTMLElement>) => {
        e.dataTransfer.effectAllowed = 'move';
        e.dataTransfer.setData('text/plain', t.title);
        setDrag({ref: t.ref, onto: '', after: false});
      },
      onDragOver: (e: DragEvent<HTMLElement>) => {
        if (!drag) {
          return;
        }
        e.preventDefault();
        let box = e.currentTarget.getBoundingClientRect();
        // (cards beside each other: before and after are left and right)
        let across = e.currentTarget.dataset.across != null;
        let after = across ? e.clientX > box.left + box.width / 2 : e.clientY > box.top + box.height / 2;
        if (drag.onto !== t.ref || drag.after !== after) {
          setDrag({...drag, onto: t.ref, after});
        }
      },
      onDrop: (e: DragEvent<HTMLElement>) => {
        if (drag) {
          e.preventDefault();
          e.stopPropagation();
          if (drag.ref !== t.ref) {
            onDrop(drag.ref, t.ref, drag.after);
          }
          setDrag(null);
        }
      },
      onDragEnd: () => setDrag(null)
    }),
    lane: (key: string, drop: (ref: string) => void) => ({
      'data-over': drag?.onto === key || undefined,
      onDragOver: (e: DragEvent<HTMLElement>) => {
        if (drag) {
          e.preventDefault();
          if (drag.onto !== key) {
            setDrag({...drag, onto: key, after: false});
          }
        }
      },
      onDrop: (e: DragEvent<HTMLElement>) => {
        if (drag) {
          e.preventDefault();
          drop(drag.ref);
          setDrag(null);
        }
      }
    })
  };
}

const OPS: [string, string][] = [['is', 'is'], ['isnt', 'isn’t'], ['has', 'contains'], ['lacks', 'doesn’t contain'], ['over', 'is at least'], ['under', 'is at most'], ['set', 'has something'], ['unset', 'is empty']];

function Filters({value, columns, folders, onChange}: {value: Filter[]; columns: Column[]; folders: boolean; onChange: (f: Filter[]) => void}) {
  let [rows, setRows] = useState<Filter[]>(value.length ? value : [{by: columns[0] ? `field:${columns[0].name}` : 'title', op: columns[0] ? 'is' : 'has', value: ''}]);
  let put1 = (i: number, f: Partial<Filter>) => {
    let next = rows.map((r, j) => (j === i ? {...r, ...f} : r));
    setRows(next);
    onChange(next.filter(r => r.value || r.op === 'set' || r.op === 'unset'));
  };
  let by: [string, string][] = [...columns.map((c): [string, string] => [`field:${c.name}`, c.label]), ...SORTS.filter(([k]) => k !== 'order' && k !== 'type'), ...(folders ? [['folder', 'Folder'] as [string, string]] : [])];
  return (
    <div className="fu-filters">
      {rows.map((r, i) => {
        let c = columns.find(x => `field:${x.name}` === r.by);
        let label = by.find(([k]) => k === r.by)?.[1] || r.by;
        return (
          <div key={i} role="group" aria-label={`Filter ${i + 1}`}>
            <select className="fu-input" aria-label="What" value={r.by} onChange={e => put1(i, {by: e.target.value, value: ''})}>{by.map(([k, l]) => <option key={k} value={k}>{l}</option>)}</select>
            <select className="fu-input" aria-label="How" value={r.op} onChange={e => put1(i, {op: e.target.value})}>{OPS.map(([k, l]) => <option key={k} value={k}>{l}</option>)}</select>
            {r.op !== 'set' && r.op !== 'unset' && (c?.options.choices?.length || c?.type === 'boolean' ? (
              <select className="fu-input" aria-label={label} value={r.value || ''} onChange={e => put1(i, {value: e.target.value})}>
                <option value="">Choose</option>
                {(c.type === 'boolean' ? [['true', 'Yes'], ['false', 'No']] : c.options.choices!.map(x => [x, x])).map(([k, l]) => <option key={k} value={k}>{l}</option>)}
              </select>
            ) : <input className="fu-input" aria-label={r.by === 'duration' ? 'Minutes' : r.by === 'size' ? 'MB' : label} placeholder={r.by === 'duration' ? 'Minutes' : r.by === 'size' ? 'MB' : ''}
              type={r.by === 'dated' || r.by === 'added' || c?.type === 'date' ? 'date' : c?.type === 'number' || r.by === 'duration' || r.by === 'size' ? 'number' : 'text'}
              value={r.value || ''} onChange={e => put1(i, {value: e.target.value})} />)}
            <button type="button" className="fu-iconbtn" aria-label={`Remove filter ${i + 1}`} onClick={() => {
              let next = rows.filter((_, j) => j !== i);
              setRows(next);
              onChange(next.filter(x => x.value || x.op === 'set' || x.op === 'unset'));
            }}><Line name="close" size={18} /></button>
          </div>
        );
      })}
      <button type="button" className="fu-link" onClick={() => setRows([...rows, {by: by[0][0], op: 'is', value: ''}])}>Add a filter</button>
    </div>
  );
}

/** A name to give a view. */
function NameIt({start, label, onDone}: {start: string; label: string; onDone: (name: string) => void}) {
  let [name, setName] = useState(start);
  return (
    <form className="fu-nameit" onSubmit={e => {
      e.preventDefault();
      if (name.trim()) {
        onDone(name.trim());
      }
    }}>
      <input className="fu-input" aria-label="The view’s name" autoFocus value={name} onChange={e => setName(e.target.value)} placeholder="To read, By trip…" maxLength={60} />
      <button type="submit" className="fu-btn fu-sm fu-primary" disabled={!name.trim()}>{label}</button>
    </form>
  );
}

export function Things({id, name, since, onChanged}: {id: number; name: string; /** What came in after this is new. */ since: number | null; onChanged: () => void}) {
  let {params} = useLocation();
  let viewId = Number(params.get('view')) || 0;
  let [look, setLook] = useState<Look>(() => keptLook(id));
  let [q, setQ] = useState('');
  let [typed, setTyped] = useState('');
  let [page, setPage] = useState(1);
  let show = look.show;
  // a board needs groups: a list column of yours, else the kinds
  let [first, setFirst] = useState('type');
  let group = look.group || (show === 'board' ? first : '');
  let ask = `/api/collections/${id}/things${qs({sort: look.sort === 'order' ? undefined : look.sort, dir: look.dir === 'desc' ? 'desc' : undefined, group: group || undefined, type: look.type || undefined,
    filter: look.filter.length ? JSON.stringify(look.filter) : undefined, q: q || undefined, page: page > 1 && show !== 'board' ? page : undefined, per: PER[show]})}`;
  let res = useApi<Data>(ask);
  let d = res.data;
  let view = d?.views.find(v => v.id === viewId);
  let opened = useRef(0);
  useEffect(() => {
    // (a view that's opened, once: what's changed after that is yours until you save it)
    if (view && opened.current !== view.id) {
      opened.current = view.id;
      setLook(lookOf(view));
    }
  }, [view]);
  useEffect(() => {
    let c = d?.columns.find(x => x.type === 'choice');
    setFirst(c ? `field:${c.name}` : 'type');
  }, [d?.columns]);
  useEffect(() => {
    let t = setTimeout(() => {
      setQ(typed.trim());
      setPage(1);
    }, 200);
    return () => clearTimeout(t);
  }, [typed]);
  useEvents(ev => {
    if (ev?.type === 'collections' || ev?.type === 'watch.done') {
      res.reload();
    }
  });
  let change = (l: Partial<Look>) => {
    let next = {...look, ...l};
    setLook(next);
    setPage(1);
    setPicked(new Set());
    if (!viewId) {
      keep(`collection.${id}.look`, JSON.stringify(next));
    }
  };

  let player = usePlayer();
  let [picked, setPicked] = useState<Set<string>>(new Set());
  let [about, setAbout] = useState<string | null>(null);
  let [dialog, setDialog] = useState<{what: 'add'} | {what: 'column'; column: Column | null} | {what: 'collect' | 'tag' | 'run'; refs: string[]; title: string} | null>(null);
  let wide = useMedia('(min-width: 1240px)');
  let items = d?.items || [];
  let columns = d?.columns || [];
  let shown = columns.filter(c => !look.hide.includes(c.name));
  let links = d?.links || {};
  let t = about ? items.find(x => x.ref === about) : undefined;
  let changed = () => {
    res.reload();
    onChanged();
    collectionsChanged();
  };

  let place = async (ref: string, body: Record<string, any>, next?: Thing[]) => {
    if (d && next) {
      res.setData({...d, items: next});
    }
    await attempt(() => put(`/api/collections/${id}/order`, {refs: [ref], ...body}));
    res.reload();
  };
  let mine = look.sort === 'order' && look.dir === 'asc';
  let doing: Doing = {
    open: x => setAbout(x.ref),
    move: mine ? (x, where) => {
      // within its group, where there are groups
      let list = group ? items.filter(i => i.group === x.group) : items;
      let at = list.findIndex(i => i.ref === x.ref);
      if (where === 'first' || where === 'last') {
        void place(x.ref, where === 'first' ? {first: true} : {});
        return;
      }
      let other = list[at + (where === 'up' ? -1 : 1)];
      if (other) {
        void place(x.ref, where === 'up' ? {before: other.ref} : {after: other.ref});
      }
    } : null,
    set: async (refs, c, v) => {
      if (await attempt(() => put(`/api/collections/${id}/values`, {refs, values: {[c.name]: v}}))) {
        res.reload();
      }
    },
    out: async refs => {
      if (await attempt(() => post(`/api/collections/${id}/things`, {action: 'remove', refs}))) {
        setPicked(new Set());
        if (about && refs.includes(about)) {
          setAbout(null);
        }
        changed();
        ToastQueue.positive(`${plural(refs.length, 'thing')} taken out`, {timeout: 8000, actionLabel: 'Undo', shouldCloseOnAction: true,
          onAction: () => void attempt(() => post(`/api/collections/${id}/things`, {action: 'add', refs})).then(changed)});
      }
    },
    to: (what, refs, title) => setDialog({what, refs, title})
  };
  let laneColumn = columns.find(c => `field:${c.name}` === group);
  let canLane = !!laneColumn && ['choice', 'text', 'boolean'].includes(laneColumn.type);
  // a row that's a page: a note made in here, in this lane if it's one
  let write = async (lane?: string | null) => {
    let made = await attempt(async () => {
      let n = await post<Note>('/api/my-notes', {});
      await post(`/api/collections/${id}/things`, {action: 'add', refs: [n.ref]});
      if (lane != null && canLane) {
        await put(`/api/collections/${id}/values`, {refs: [n.ref], values: {[laneColumn!.name]: laneColumn!.type === 'boolean' ? lane === 'true' : lane}});
      }
      return n;
    });
    if (made) {
      collectionsChanged();
      nameNext(made.ref);
      navigate(made.href);
    }
  };
  let dnd = useDrag((ref, onto, after) => {
    let moving = items.find(x => x.ref === ref);
    let other = items.find(x => x.ref === onto);
    if (!moving || !other) {
      return;
    }
    if (group && moving.group !== other.group) {
      if (canLane && canHave(moving, laneColumn!)) {
        void toLane(ref, other.group ?? null);
      }
      return;
    }
    if (mine) {
      let rest = items.filter(x => x.ref !== ref);
      let at = rest.findIndex(x => x.ref === onto) + (after ? 1 : 0);
      void place(ref, after ? {after: onto} : {before: onto}, [...rest.slice(0, at), moving, ...rest.slice(at)]);
    }
  });
  let toLane = async (ref: string, value: string | null) => {
    let moving = items.find(x => x.ref === ref);
    if (d && moving && moving.group !== value) {
      res.setData({...d, items: items.map(x => (x.ref === ref ? {...x, group: value} : x))});
      await doing.set([ref], laneColumn!, value === null ? null : laneColumn!.type === 'boolean' ? value === 'true' : value);
    }
  };
  let handle = (x: Thing) => (mine || (show === 'board' && canLane) ? dnd.item(x) : {});
  let pick = (ref: string, on: boolean) => setPicked(p => {
    let n = new Set(p);
    if (on) {
      n.add(ref);
    } else {
      n.delete(ref);
    }
    return n;
  });
  let tick = (x: Thing) => <input type="checkbox" className="fu-tick" aria-label={`Pick ${x.title}`} checked={picked.has(x.ref)} onClick={e => e.stopPropagation()} onChange={e => pick(x.ref, e.target.checked)} />;
  let fresh = (x: Thing) => x.how !== 'added' && since != null && (x.at || 0) > since;
  let chips = (x: Thing) => shown.map(c => ({c, w: valueWords(c, x.values[c.name], links)})).filter(v => v.w && `field:${v.c.name}` !== group).slice(0, 4);
  let current = (x: Thing) => (x.ref === about ? true : undefined);
  let meta = (x: Thing) => (isFile(x) ? metaOf(x) : [TYPE[x.type]?.label, x.description].filter(Boolean).join(', '));

  // what's shown that plays, one after the other: recordings and clips, in this order
  let plays: Track[] = items.flatMap(x => (x.clip ? [clipTrack(x.clip)]
    : x.ref[0] === 'm' && (x.type === 'recording' || x.type === 'video') ? [{id: Number(x.ref.slice(1)), name: x.name || x.title, duration: x.duration}] : []));

  let list = (l: Thing[]) => (
    <ul className="fu-things">
      {l.map(x => (
        <li key={x.ref} data-current={current(x)} data-mine={mine || undefined} {...handle(x)} onClick={() => setAbout(x.ref)}>
          {tick(x)}
          <Look1 t={x} />
          <div>
            <h3><Open t={x} />{fresh(x) && <span className="fu-newmark">New</span>}</h3>
            <p>{meta(x)}</p>
            {chips(x).length > 0 && <div className="fu-resultchips">{chips(x).map(({c, w}) => <span key={c.name} title={c.label}>{c.type === 'boolean' || c.type === 'number' ? `${c.label}: ${w}` : w}</span>)}</div>}
          </div>
          <ThingMenu t={x} columns={columns} on={doing} />
        </li>
      ))}
    </ul>
  );
  let gallery = (l: Thing[]) => (
    <ul className="fu-gallery">
      {l.map(x => (
        <li key={x.ref} data-current={current(x)} data-across {...handle(x)} onClick={() => setAbout(x.ref)}>
          <div className="fu-galpic">{x.image ? <Thumb c={x} quiet /> : <Line name={TYPE[x.type]?.icon || 'doc'} size={40} width={1.4} />}</div>
          <div className="fu-galtext">
            <span className="fu-galkind"><Line name={TYPE[x.type]?.icon || 'doc'} size={16} width={2} />{TYPE[x.type]?.label}{fresh(x) && <span className="fu-newmark">New</span>}</span>
            <h3><Open t={x} /></h3>
            {x.dated ? <p>{date(x.dated)}{x.duration ? `, ${clock(x.duration)}` : ''}</p> : null}
            {chips(x).length > 0 && <div className="fu-resultchips">{chips(x).map(({c, w}) => <span key={c.name} title={c.label}>{c.type === 'boolean' || c.type === 'number' ? `${c.label}: ${w}` : w}</span>)}</div>}
          </div>
          <div className="fu-galacts">{tick(x)}<ThingMenu t={x} columns={columns} on={doing} /></div>
        </li>
      ))}
    </ul>
  );
  let sortTo = (by: string) => change({sort: by, dir: look.sort === by && look.dir === 'asc' ? 'desc' : 'asc'});
  let ariaSort = (by: string) => (look.sort === by ? (look.dir === 'asc' ? 'ascending' as const : 'descending' as const) : undefined);
  let headButton = (by: string, label: string) => <button type="button" className="fu-colhead" onClick={() => sortTo(by)}>{label}{look.sort === by && <span aria-hidden data-up={look.dir === 'asc' || undefined}><Line name="down" size={16} width={2.4} /></span>}</button>;
  let table = (l: Thing[]) => (
    <div className="fu-libtable fu-coltable" tabIndex={0} role="region" aria-label={`Table of ${name}`}>
      <table>
        <thead><tr>
          <th scope="col"><input type="checkbox" className="fu-tick" aria-label="Pick all on this page" checked={l.length > 0 && l.every(x => picked.has(x.ref))} onChange={e => setPicked(new Set(e.target.checked ? [...picked, ...l.map(x => x.ref)] : [...picked].filter(r => !l.some(x => x.ref === r))))} /></th>
          <th scope="col" aria-sort={ariaSort('title')}>{headButton('title', 'Name')}</th>
          <th scope="col" aria-sort={ariaSort('type')}>{headButton('type', 'Kind')}</th>
          {shown.map(c => (
            <th key={c.name} scope="col" aria-sort={ariaSort(`field:${c.name}`)}>
              <span className="fu-colth">{headButton(`field:${c.name}`, c.label)}<ColumnMenu c={c} onAction={k => void columnDo(c, k)} /></span>
            </th>
          ))}
          <th scope="col" aria-sort={ariaSort('dated')}>{headButton('dated', 'Date')}</th>
          <th scope="col" aria-sort={ariaSort('size')}>{headButton('size', 'Size')}</th>
          <th scope="col"><button type="button" className="fu-iconbtn" aria-label="New column" title="New column" onClick={() => setDialog({what: 'column', column: null})}><Line name="add" size={20} /></button></th>
        </tr></thead>
        <tbody>
          {l.map(x => (
            <tr key={x.ref} data-current={current(x)} {...handle(x)}>
              <td>{tick(x)}</td>
              <th scope="row"><span className="fu-colname"><Look1 t={x} /><span><Open t={x} />{fresh(x) && <span className="fu-newmark">New</span>}</span></span></th>
              <td>{TYPE[x.type]?.label}</td>
              {shown.map(c => <td key={c.name} className="fu-coltd"><Cell t={x} c={c} links={links} onSet={v => doing.set([x.ref], c, v)} /></td>)}
              <td>{x.dated ? date(x.dated) : ''}</td>
              <td>{x.duration ? clock(x.duration) : x.pages ? plural(x.pages, 'page') : x.size ? size(x.size) : ''}</td>
              <td><ThingMenu t={x} columns={columns} on={doing} /></td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
  let columnDo = async (c: Column, k: string) => {
    let by = `field:${c.name}`;
    if (k === 'asc' || k === 'desc') {
      change({sort: by, dir: k});
    } else if (k === 'group') {
      change({group: by});
    } else if (k === 'hide') {
      change({hide: [...look.hide, c.name]});
    } else if (k === 'edit') {
      setDialog({what: 'column', column: c});
    } else if (k === 'delete' && await attempt(() => del(`/api/collections/${id}/columns/${encodeURIComponent(c.name)}`), `Deleted ${c.label}`)) {
      change({sort: look.sort === by ? 'order' : look.sort, group: look.group === by ? '' : look.group, filter: look.filter.filter(f => f.by !== by)});
      res.reload();
    }
  };
  let board = () => (
    <div className="fu-board" tabIndex={0} role="region" aria-label={`Board of ${name}`}>
      {(d?.groups || []).map(g => {
        let key = `lane:${g.group}`;
        let here = items.filter(x => (x.group ?? null) === g.group);
        return (
          <section key={key} aria-label={groupWords(group, g.group, columns)} {...(canLane ? dnd.lane(key, ref => void toLane(ref, g.group)) : {})}>
            <h3>{groupWords(group, g.group, columns)}<span>{here.length}</span></h3>
            <ul>
              {here.map(x => (
                <li key={x.ref} data-current={current(x)} {...handle(x)} onClick={() => setAbout(x.ref)}>
                  {x.image && <div className="fu-galpic"><Thumb c={x} quiet /></div>}
                  <div className="fu-lanetext">
                    <span className="fu-galkind"><Line name={TYPE[x.type]?.icon || 'doc'} size={16} width={2} />{TYPE[x.type]?.label}</span>
                    <ThingMenu t={x} columns={columns} on={doing} />
                    <h4><Open t={x} /></h4>
                    {chips(x).length > 0 && <div className="fu-resultchips">{chips(x).map(({c, w}) => <span key={c.name} title={c.label}>{c.type === 'boolean' || c.type === 'number' ? `${c.label}: ${w}` : w}</span>)}</div>}
                  </div>
                </li>
              ))}
            </ul>
            {canLane && <button type="button" className="fu-lanenew" onClick={() => void write(g.group)}><Line name="add" size={18} />New note</button>}
          </section>
        );
      })}
    </div>
  );
  let one = (l: Thing[]) => (show === 'table' ? table(l) : show === 'gallery' ? gallery(l) : list(l));
  let body = (): ReactNode => {
    if (show === 'board') {
      return board();
    }
    if (!group) {
      return one(items);
    }
    return (d?.groups || []).filter(g => items.some(x => (x.group ?? null) === g.group)).map(g => (
      <section key={String(g.group)} aria-label={groupWords(group, g.group, columns)}>
        <div className="fu-placelisthead"><h2>{groupWords(group, g.group, columns)}</h2><span>{plural(g.count, 'thing')}</span></div>
        {one(items.filter(x => (x.group ?? null) === g.group))}
      </section>
    ));
  };

  let bys = useMemo((): [string, string][] => [...columns.map((c): [string, string] => [`field:${c.name}`, c.label]), ...(d?.folders ? [['folder', 'Folder'] as [string, string]] : [])], [d?.columns, d?.folders]);
  let kinds = look.type ? look.type.split(',') : [];
  let narrowed = !!(q || look.type || look.filter.length);
  let refs = [...picked];
  let edited = !!view && !same(look, lookOf(view));
  let settings = () => {
    let {show: _, ...rest} = look;
    return rest;
  };
  let openView = (v: View | null) => {
    opened.current = v?.id || 0;
    setLook(v ? lookOf(v) : keptLook(id));
    setPage(1);
    setParams({view: v ? String(v.id) : null});
  };
  let pages = d ? Math.ceil(d.total / d.per) : 0;
  return (
    <div className="fu-things-in" data-side={wide && !!t || undefined}>
      <div className="fu-things-main">
        {!!d?.views.length && (
          <div className="fu-views" role="group" aria-label="Views">
            <button type="button" aria-pressed={!viewId} onClick={() => openView(null)}>All</button>
            {d.views.map(v => <button key={v.id} type="button" aria-pressed={v.id === viewId} onClick={() => openView(v)}>{v.name}</button>)}
          </div>
        )}
        <div className="fu-libbar">
          <Pills label="Show as" small value={show} onChange={v => change({show: v as Look['show']})} options={SHOWS} />
          <input type="search" className="fu-input fu-thingsq" aria-label={`Find in ${name}`} placeholder="Find in here" value={typed} onChange={e => setTyped(e.target.value)} />
          <span className="fu-libsort">
            <label>Order<select value={look.sort} onChange={e => change({sort: e.target.value, dir: ['dated', 'added', 'size', 'duration'].includes(e.target.value) ? 'desc' : 'asc'})}>
              {[...SORTS, ...bys].map(([v, l]) => <option key={v} value={v}>{l}</option>)}</select></label>
            {look.sort !== 'order' && <button type="button" className="fu-iconbtn fu-updown" data-up={look.dir === 'asc' || undefined} aria-label={look.dir === 'asc' ? 'Smallest or first first. Turn it round' : 'Largest or last first. Turn it round'} title="Turn it round" onClick={() => change({dir: look.dir === 'asc' ? 'desc' : 'asc'})}><Line name="down" size={20} /></button>}
            <label>Group<select value={group} onChange={e => change({group: e.target.value})}>
              {show !== 'board' && <option value="">None</option>}<option value="type">Kind</option>{bys.map(([v, l]) => <option key={v} value={v}>{l}</option>)}<option value="dated">Month</option></select></label>
          </span>
          <PopButton label={look.filter.length ? `Filter, ${look.filter.length}` : 'Filter'} width={520} align="end" pressed={look.filter.length > 0}>
            {() => <Filters value={look.filter} columns={columns} folders={!!d?.folders} onChange={filter => change({filter})} />}
          </PopButton>
          <PopButton label="Columns" width={280} align="end">
            {close => (
              <div className="fu-filters">
                {columns.map(c => (
                  <label key={c.name} className="fu-colshow"><input type="checkbox" className="fu-tick" checked={!look.hide.includes(c.name)}
                    onChange={() => change({hide: look.hide.includes(c.name) ? look.hide.filter(h => h !== c.name) : [...look.hide, c.name]})} />{c.label}</label>
                ))}
                <button type="button" className="fu-link" onClick={() => {
                  close();
                  setDialog({what: 'column', column: null});
                }}>New column…</button>
              </div>
            )}
          </PopButton>
          <PopButton label={view ? 'This view' : 'Save view'} width={320} align="end">
            {close => <div className="fu-filters">
              {view && edited && <button type="button" className="fu-btn fu-sm fu-primary" onClick={() => void attempt(() => patch(`/api/collections/${id}/views/${view!.id}`, {kind: show, settings: settings()}), `Saved ${view!.name}`).then(res.reload)}>Save the changes to {view.name}</button>}
              <NameIt start="" label={view ? 'Save as a new view' : 'Save this view'} onDone={async n => {
                let v = await attempt(() => post<View>(`/api/collections/${id}/views`, {name: n, kind: show, settings: settings()}), `Saved ${n}`);
                if (v) {
                  opened.current = v.id;
                  setParams({view: String(v.id)});
                  res.reload();
                }
              }} />
              {view && <NameIt key={view.id} start={view.name} label="Rename" onDone={n => void attempt(() => patch(`/api/collections/${id}/views/${view!.id}`, {name: n}), 'Renamed').then(res.reload)} />}
              {view && <button type="button" className="fu-link" onClick={() => void attempt(() => del(`/api/collections/${id}/views/${view!.id}`), `Deleted ${view!.name}`).then(() => {
                openView(null);
                res.reload();
              })}>Delete this view</button>}
              {mine ? null : <button type="button" className="fu-link" onClick={() => void attempt(() => put(`/api/collections/${id}/order`, {sort: look.sort, dir: look.dir}), 'This is your order now').then(ok => ok && change({sort: 'order', dir: 'asc'}))}>Make this order my order</button>}
            </div>}
          </PopButton>
        </div>
        <div className="fu-kindrow">
          <Act icon="add" main onPress={() => setDialog({what: 'add'})}>Add</Act>
          {plays.length > 0 && <Act icon="play" onPress={() => player.playAll(plays)}>Play all</Act>}
          <Act icon="note" onPress={() => void write()}>New note</Act>
          {d && Object.keys(d.counts).length > 1 && <div className="fu-kinds" role="group" aria-label="Kinds">
            {KINDS.filter(([k]) => d!.counts[k]).map(([k, label]) => (
              <button key={k} type="button" aria-pressed={kinds.includes(k)} onClick={() => change({type: (kinds.includes(k) ? kinds.filter(x => x !== k) : [...kinds, k]).join(',')})}>
                <Line name={TYPE[k].icon} size={18} />{label}<b>{d!.counts[k]!.toLocaleString()}</b>
              </button>
            ))}
          </div>}
        </div>
        {refs.length > 0 && (
          <div className="fu-pickedbar" role="region" aria-label="Picked">
            <b>{plural(refs.length, 'thing')} picked</b>
            <Act onPress={() => doing.to('collect', refs, plural(refs.length, 'thing'))}>Add to another collection…</Act>
            {refs.some(r => /^[mx]/.test(r)) && <Act onPress={() => doing.to('tag', refs.filter(r => /^[mx]/.test(r)), plural(refs.length, 'thing'))}>Tag…</Act>}
            {refs.some(r => /^[mx]/.test(r)) && <Act onPress={() => doing.to('run', refs.filter(r => /^[mx]/.test(r)), plural(refs.length, 'thing'))}>Run a workflow…</Act>}
            {columns.filter(c => c.type === 'choice' && c.options.choices?.length && refs.every(r => canHave({ref: r} as Thing, c))).slice(0, 3).map(c => (
              <MenuButton key={c.name} small drop items={[...c.options.choices!.map((x): [string, string] => [x, x]), ['', 'None']]} onPick={v => void doing.set(refs, c, v || null)}>{c.label}</MenuButton>
            ))}
            <Act onPress={() => void doing.out(refs)}>Take out</Act>
            <button type="button" className="fu-link" onClick={() => setPicked(new Set())}>Clear</button>
          </div>
        )}
        <ErrorNote error={res.error} onRetry={res.reload} />
        {!d && res.loading && <Loading label="Reading the collection" />}
        {d && !d.total && (
          <div className="fu-placeempty">
            {narrowed ? <><p>Nothing here fits that.</p><Act onPress={() => {
              setTyped('');
              change({type: '', filter: []});
            }}>Show everything</Act></> : <><p>Nothing in it yet. Add recordings, videos, pictures, documents, web pages, emails, people or other collections, or give it rules that pick them.</p>
              <Act icon="add" onPress={() => setDialog({what: 'add'})}>Add something</Act></>}
          </div>
        )}
        {d && d.total > 0 && <div className="fu-libbody" aria-busy={res.loading}>{body()}</div>}
        {show !== 'board' && pages > 1 && (
          <nav className="fu-findpager" aria-label="Pages">
            {pageNumbers(page, pages).map((n, i) => (n == null ? <span key={`g${i}`} aria-hidden>…</span> : (
              <a key={n} href={`?page=${n}`} aria-current={n === page ? 'page' : undefined} aria-label={`Page ${n}`} onClick={e => {
                e.preventDefault();
                setPage(n);
                window.scrollTo({top: 0});
              }}>{n}</a>
            )))}
          </nav>
        )}
        {show === 'board' && d?.more && <p className="fu-muted">The first {d.per} are on the board. Narrow it to see the rest.</p>}
        {d && d.total > 0 && <p className="fu-muted">{narrowed ? `${d.total.toLocaleString()} of ${plural(d.count, 'thing')}` : countWords(d.counts)}{mine && !group && d.total > 1 ? '. Drag things to put them in your own order.' : '.'}</p>}
      </div>
      <Beside about={t?.title} onClose={() => setAbout(null)}>
        {t ? (
          <>
            <div className="fu-inhere">
              <div className="fu-inherehead"><h2>In {name}</h2><button type="button" className="fu-iconbtn" aria-label="Close" onClick={() => setAbout(null)}><Line name="close" size={20} /></button></div>
              <p>{howWords(t)}{t.at ? `, ${date(t.at)}` : ''}{t.folder ? `, in ${t.folder}` : ''}</p>
              {columns.filter(c => canHave(t!, c)).map(c => <label key={c.name} className="fu-inherefield"><span>{c.label}</span><FieldInput field={asField(c, t!.values[c.name], links)} onSave={v => void doing.set([t!.ref], c, v)} /></label>)}
              <div className="fu-detacts"><Act onPress={() => setDialog({what: 'column', column: null})}>New column…</Act><Act onPress={() => void doing.out([t!.ref])}>Take out</Act></div>
            </div>
            {isFile(t) ? <DetailsPanel key={t.ref} c={t} /> : <OtherThing key={t.ref} t={t} />}
          </>
        ) : null}
      </Beside>
      <DialogContainer onDismiss={() => setDialog(null)}>
        {dialog?.what === 'add' ? <AddThings id={id} name={name} onChanged={changed} />
          : dialog?.what === 'column' ? <ColumnForm id={id} column={dialog.column} onDone={res.reload} />
            : dialog?.what === 'collect' ? <AddTo refs={async () => dialog.refs} title={dialog.title} not={id} />
              : dialog?.what === 'tag' ? <TagFiles refs={async () => dialog.refs} title={dialog.title} onDone={res.reload} />
                : dialog?.what === 'run' ? <RunOnFiles refs={async () => dialog.refs} title={dialog.title} /> : null}
      </DialogContainer>
    </div>
  );
}

function ColumnMenu({c, onAction}: {c: Column; onAction: (k: string) => void}) {
  return (
    <MenuTrigger>
      <ActionButton isQuiet size="XS" aria-label={`Column ${c.label}`}><More /></ActionButton>
      <Menu onAction={k => onAction(String(k))}>
        <MenuSection>
          <MenuItem id="asc"><Text>Sort first to last</Text></MenuItem>
          <MenuItem id="desc"><Text>Sort last to first</Text></MenuItem>
          <MenuItem id="group"><Text>Group by it</Text></MenuItem>
          <MenuItem id="hide"><Text>Hide it here</Text></MenuItem>
        </MenuSection>
        {c.from !== 'recordings' ? (
          <MenuSection>
            <MenuItem id="edit"><Text>Change it…</Text></MenuItem>
            {c.from === 'own' ? <MenuItem id="delete"><Text>Delete it and what’s in it</Text></MenuItem> : null}
          </MenuSection>
        ) : null}
      </Menu>
    </MenuTrigger>
  );
}

/** What isn't a file: what it is, and for a collection what's inside. */
function OtherThing({t}: {t: Thing}) {
  let inside = useApi<Data>(t.type === 'collection' ? `/api/collections/${t.ref.slice(1)}/things?per=8` : null);
  let player = usePlayer();
  if (t.clip) {
    let on = player.track?.clip?.id === t.clip.id;
    let playing = on && player.playing;
    return (
      <>
        <CardHead type="Clip" title={t.title} meta={t.clip.note}>
          <Act icon={playing ? 'pause' : 'play'} main onPress={() => (on ? player.toggle() : player.play(clipTrack(t.clip!)))}>{playing ? 'Pause' : 'Play'}</Act>
          <Act icon="go" href={t.href}>Open the recording</Act>
        </CardHead>
        <Facts rows={[['Length', lengthOf(t.clip)], ['From', t.clip.recording], ['At', clock(t.clip.t0)], ['Added', t.at ? date(t.at) : '']]} />
      </>
    );
  }
  return (
    <>
      <CardHead type={TYPE[t.type]?.label} title={t.title} meta={t.description || (inside.data ? countWords(inside.data.counts) || 'Nothing in it yet' : '')}>
        <Act icon="go" href={t.href} main>Open</Act>
      </CardHead>
      {!!inside.data?.items.length && <ul className="fu-plainlist fu-insidelist">{inside.data.items.map(x => <li key={x.ref}><Line name={TYPE[x.type]?.icon || 'doc'} size={18} /><Open t={x} /></li>)}</ul>}
      <Facts rows={[['Added', t.at ? date(t.at) : '']]} />
    </>
  );
}

/** Whether the rules pick files too, beside the rules themselves. */
export function RulesPickFiles({id, onChanged}: {id: number; onChanged: () => void}) {
  let [on, setOn] = useState<boolean | null>(null);
  useEffect(() => void get<Data>(`/api/collections/${id}/things?per=1`).then(d => setOn(d.rules.files), () => {}), [id]);
  return (
    <label className="fu-rulefiles">
      <input type="checkbox" className="fu-tick" checked={!!on} disabled={on === null} onChange={async e => {
        let r = await attempt(() => post<{files: boolean}>(`/api/collections/${id}/things`, {action: 'rules', files: e.target.checked}));
        if (r) {
          setOn(r.files);
          onChanged();
        }
      }} />
      <span><b>Pick files too, not only recordings</b><i>Pictures, documents, web pages and emails that match the rules join as well.</i></span>
    </label>
  );
}
