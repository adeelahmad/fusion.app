// The grid of recordings used by search, collections and people: sortable columns, a selection that spans the
// pages (or every match, less any left out) with batch actions on it (export, collections, re-process, forget),
// and for search hits the matching lines - each plays from its own moment - over a waveform with a tick per match.
// A plain table with every row laid out (a page holds at most 100): the page's own scroll moves it exactly, rows of
// any height (wrapped names, matching lines) never jump or leave blank stretches, and its header stays under the bar.
import {MouseEvent, ReactNode, useEffect, useLayoutEffect, useRef, useState} from 'react';
import type {Selection, SortDescriptor} from '@react-spectrum/s2/TableView';
import {Link} from '@react-spectrum/s2/Link';
import {Badge} from '@react-spectrum/s2/Badge';
import {Checkbox} from '@react-spectrum/s2/Checkbox';
import {ProgressCircle} from '@react-spectrum/s2/ProgressCircle';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Menu, MenuItem, MenuTrigger} from '@react-spectrum/s2/Menu';
import {Text} from '@react-spectrum/s2/Text';
import LayoutIcon from '@react-spectrum/s2/icons/Layout';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import Download from '@react-spectrum/s2/icons/Download';
import CollectionIcon from '@react-spectrum/s2/icons/Collection';
import Refresh from '@react-spectrum/s2/icons/Refresh';
import SocialNetwork from '@react-spectrum/s2/icons/SocialNetwork';
import Delete from '@react-spectrum/s2/icons/Delete';
import Edit from '@react-spectrum/s2/icons/Edit';
import SortUp from '@react-spectrum/s2/icons/SortUp';
import SortDown from '@react-spectrum/s2/icons/SortDown';
import {get, post, SearchHit} from '../api';
import {date, dateTime, duration, language, plural, size, stem} from '../format';
import {navigate} from '../router';
import {Marked, PlayFrom} from './bits';
import {usePlayer, usePlayList} from '../player';
import {MiniWave} from './Waveform';
import {Target, useBatch} from './Batch';
import {Empty} from './Page';
import {useTheme} from '../theme';
import {ClassBadge} from './ClassBadge';
import {KnownOnlyBadge, Prep, PrepMarks, prepMarks} from './PrepSteps';

/** A column a list of recordings can show: its header, its width (fixed, or a share of what's left, not under
 * `min`), and its sorts in the API's terms, [ascending, descending]. */
interface ColSpec {
  name: string;
  w?: number;
  fr?: number;
  min?: number;
  sort?: [string, string];
  /** in the column chooser */
  hint?: string;
}

export const COLUMNS: Record<string, ColSpec> = {
  name: {name: 'Recording', fr: 2, min: 200, sort: ['name', 'name_desc']},
  dated: {name: 'Date', w: 130, sort: ['oldest', 'newest'], hint: 'When it was recorded (or the date you set)'},
  duration: {name: 'Length', w: 100, sort: ['shortest', 'longest']},
  voices: {name: 'Speakers', w: 180, sort: ['speakers_asc', 'speakers']},
  language: {name: 'Language', w: 130, sort: ['language', 'language_desc']},
  size: {name: 'Size', w: 100, sort: ['size_asc', 'size']},
  type: {name: 'Type', w: 90, sort: ['type', 'type_desc']},
  folder: {name: 'Folder', w: 240, sort: ['folder', 'folder_desc']},
  modified: {name: 'Modified', w: 130, sort: ['modified_asc', 'modified'], hint: 'The file last changed'},
  created: {name: 'Created', w: 130, sort: ['created_asc', 'created'], hint: 'The file was made'},
  added: {name: 'Added', w: 130, sort: ['added_asc', 'added'], hint: 'Fusion first saw it'},
  transcribed: {name: 'Transcribed', w: 130, sort: ['updated_asc', 'updated']},
  edited: {name: 'Edited', w: 130, sort: ['edited_asc', 'edited'], hint: 'Its transcript last edited by hand'},
  matches: {name: 'Where it matches', fr: 3, min: 320}
};
const LIST_DEFAULT = ['name', 'dated', 'duration', 'voices', 'language'];
const MATCH_DEFAULT = ['name', 'dated', 'duration', 'matches'];
// shown from this table width while you haven't chosen the columns yourself (a narrow window drops the least needed)
const FROM: Record<'list' | 'matches', Record<string, number>> = {
  list: {duration: 560, voices: 720, language: 880},
  matches: {dated: 560, duration: 760}
};
// text columns sort A-Z first; dates, sizes and counts newest or largest first
const ASC_FIRST = new Set(['name', 'type', 'folder', 'language']);

export function sortDescriptor(sort: string): SortDescriptor | undefined {
  for (let [column, spec] of Object.entries(COLUMNS)) {
    if (spec.sort && sort === spec.sort[1]) {
      return {column, direction: 'descending'};
    }
    if (spec.sort && sort === spec.sort[0]) {
      return {column, direction: 'ascending'};
    }
  }
  return undefined;
}

export function sortKey(d: SortDescriptor): string {
  let pair = COLUMNS[String(d.column)]?.sort;
  if (!pair) {
    return 'relevance';
  }
  return d.direction === 'descending' ? pair[1] : pair[0];
}

/** The columns you chose for a kind of list and their widths, kept in this browser (none: the defaults). */
interface Prefs {
  cols: string[];
  widths: Record<string, number>;
}

function readPrefs(key: string): Prefs | null {
  try {
    let v = JSON.parse(localStorage.getItem(key) || 'null');
    if (v && Array.isArray(v.cols)) {
      let widths: Record<string, number> = {};
      for (let [k, w] of Object.entries(v.widths || {})) {
        if (k in COLUMNS && typeof w === 'number' && w >= 48) {
          widths[k] = Math.min(1600, w);
        }
      }
      return {cols: v.cols.filter((c: string) => c in COLUMNS), widths};
    }
  } catch {
    // (no storage here, or something else in it: the defaults)
  }
  return null;
}

function savePrefs(key: string, p: Prefs | null) {
  try {
    if (p) {
      localStorage.setItem(key, JSON.stringify(p));
    } else {
      localStorage.removeItem(key);
    }
  } catch {
    // (kept for this page only)
  }
}

const peakCache = new Map<number, number[] | null>();
const prepCache = new Map<number, Prep | null>();
const prepAsked = new Set<number>();

/** What was done before transcribing, for the rows shown: one request for those not asked about yet. */
function usePrep(rows: SearchHit[]) {
  let [, setTick] = useState(0);
  useEffect(() => {
    let want = rows.filter(r => r && r.kind === 'ok' && !prepCache.has(r.id) && !prepAsked.has(r.id)).map(r => r.id);
    if (!want.length) {
      return;
    }
    want.forEach(id => prepAsked.add(id));
    post<{items: Record<string, Prep>} | null>('/api/files/prep', {ids: want})
      .then(d => {
        for (let id of want) {
          prepCache.set(id, d?.items?.[String(id)] ?? null);
        }
        setTick(t => t + 1);
      }, () => {})
      .finally(() => want.forEach(id => prepAsked.delete(id)));
  }, [rows]);
  return (id: number) => prepCache.get(id) ?? null;
}

function usePeaks(rows: SearchHit[]) {
  let [, setTick] = useState(0);
  useEffect(() => {
    let ctl = new AbortController();
    let want = rows.filter(r => r?.peaks && !peakCache.has(r.id));
    Promise.all(want.map(r => get<{peaks: number[]} | null>(`/api/files/${r.id}/peaks?n=120&cached=1`, ctl.signal)
      .then(d => {
        if (!ctl.signal.aborted) {
          peakCache.set(r.id, d?.peaks?.length ? d.peaks : null);
        }
      }, () => {})))
      .then(() => !ctl.signal.aborted && want.length && setTick(t => t + 1), () => {});
    return () => ctl.abort();
  }, [rows]);
  return (id: number) => peakCache.get(id) ?? null;
}

interface Props {
  label: string;
  rows: SearchHit[];
  loading?: boolean;
  sort?: string;
  onSort?: (sort: string) => void;
  /** what "all" means when everything is selected (a search, a collection) */
  everything: Target;
  total: number;
  showMatches?: boolean;
  onChanged?: () => void;
  extraActions?: (target: Target, count: number, clear: () => void) => BarAction[];
  emptyTitle?: string;
  emptyText?: ReactNode;
  height?: number;
  query?: string;
  /** beside Columns, above the table (a collection's page: what's new since you last opened it) */
  tools?: ReactNode;
  /** a box beside each matching line, to pick lines (Search: for the speech dataset) */
  lines?: LinePicks;
}

/** Lines picked in the matches: whether one is, and picking or dropping it. */
export interface LinePicks {
  has: (media: number, idx: number) => boolean;
  toggle: (r: SearchHit, idx: number, t0: number, on: boolean) => void;
}

export interface BarAction {
  label: string;
  icon?: ReactNode;
  onPress: () => void;
}

/** The search or collection a selection belongs to, without the page and the order: picks stay as those change. */
function scopeOf(t: Target): string {
  if ('query' in t) {
    let {page, per, sort, ...rest} = t.query as Record<string, any>;
    void page, per, sort;
    return JSON.stringify({query: rest});
  }
  return JSON.stringify(t);
}

/** Recordings picked across the pages of a search or collection: some by hand, or all of them less a few. */
function useAcross(everything: Target, total: number, pageIds: number[]) {
  let [picked, setPicked] = useState<Set<number>>(() => new Set());
  let [all, setAll] = useState(false);
  let [except, setExcept] = useState<Set<number>>(() => new Set());
  let scope = scopeOf(everything);
  let clear = () => {
    setPicked(new Set());
    setExcept(new Set());
    setAll(false);
  };
  useEffect(clear, [scope]);
  let count = all ? Math.max(0, total - except.size) : picked.size;
  useEffect(() => {
    if (all && count === 0) {
      clear();  // every one left out again: nothing is picked
    }
  }, [all, count]);
  let onPage: Set<number> = new Set(pageIds.filter(id => (all ? !except.has(id) : picked.has(id))));
  let change = (keys: Selection) => {
    let on = keys === 'all' ? new Set(pageIds) : new Set([...keys].map(Number));
    let flip = (prev: Set<number>, add: boolean) => {
      let next = new Set(prev);
      for (let id of pageIds) {
        if (on.has(id) === add) {
          next.add(id);
        } else {
          next.delete(id);
        }
      }
      return next;
    };
    if (all) {
      setExcept(prev => flip(prev, false));
    } else {
      setPicked(prev => flip(prev, true));
    }
  };
  let target: Target = all
    ? ('ids' in everything ? everything : {...everything, except: [...except]})
    : {ids: [...picked]};
  let elsewhere = all ? 0 : [...picked].filter(id => !pageIds.includes(id)).length;
  return {count, all, except, onPage, change, clear, target, elsewhere, selectAll: () => {
    setAll(true);
    setExcept(new Set());
    setPicked(new Set());
  }};
}

export function RecordingsTable({label, rows, loading, sort, onSort, everything, total, showMatches, onChanged, extraActions, emptyTitle, emptyText, query, tools, lines}: Props) {
  // (rows from another namespace aren't this one's to pick)
  let pageIds = rows.filter(r => !r.namespace).map(r => r.id);
  let sel = useAcross(everything, total, pageIds);
  let batch = useBatch(() => {
    sel.clear();
    onChanged?.();
  });
  let peaksOf = usePeaks(rows);
  usePlayList(rows.map(r => ({id: r.id, name: r.name, duration: r.duration})));
  let prepOf = usePrep(rows);
  let {look} = useTheme();
  let wholePage = pageIds.length > 0 && pageIds.every(id => sel.onPage.has(id));

  // the columns that fit the table's width (a narrow window drops the least needed: no sideways scrolling)
  let box = useRef<HTMLDivElement>(null);
  let [width, setWidth] = useState(1200);
  useLayoutEffect(() => {
    let el = box.current;
    if (!el) {
      return;
    }
    setWidth(el.getBoundingClientRect().width);
    let ro = new ResizeObserver(([e]) => setWidth(e.contentRect.width));
    ro.observe(el);
    return () => ro.disconnect();
  }, []);
  let tiny = width < 560;
  // the columns: yours (kept in this browser), else the defaults that fit the width
  let mode: 'list' | 'matches' = showMatches ? 'matches' : 'list';
  let prefsKey = `fu-columns:${mode}`;
  let [prefs, setPrefs] = useState<Prefs | null>(() => readPrefs(prefsKey));
  useEffect(() => setPrefs(readPrefs(prefsKey)), [prefsKey]);
  let change = (p: Prefs | null) => {
    setPrefs(p);
    savePrefs(prefsKey, p);
  };
  let chosen = prefs?.cols.length ? prefs.cols : mode === 'matches' ? MATCH_DEFAULT : LIST_DEFAULT;
  let ids = ['name', ...chosen.filter(c => c !== 'name' && c !== 'matches'), ...(mode === 'matches' ? ['matches'] : [])];
  let columns: Col[] = ids
    .filter(id => prefs?.cols.length || !(FROM[mode][id] > width))
    .map(id => ({id, ...COLUMNS[id], min: id === 'name' ? (tiny ? 150 : 200) : id === 'matches' ? (tiny ? 180 : 320) : COLUMNS[id].min}));
  let own = prefs?.widths || {};
  let fixed = CHECK + columns.reduce((a, c) => a + (own[c.id] || c.w || 0), 0);
  let frs = columns.reduce((a, c) => a + (own[c.id] ? 0 : c.fr || 0), 0);
  let widthOf = (c: Col) => own[c.id] || c.w || Math.max(c.min || 0, Math.floor((width - fixed) * (c.fr || 1) / (frs || 1)));
  let tableWidth = CHECK + columns.reduce((a, c) => a + widthOf(c), 0);
  let wide = tableWidth > width + 1;  // wider than the page: it scrolls sideways (and its header scrolls away)
  let resize = (id: string, w: number | null) => {
    let widths = {...own};
    if (w == null) {
      delete widths[id];
    } else {
      widths[id] = Math.round(Math.min(1600, Math.max(64, w)));
    }
    change({cols: prefs?.cols.length ? prefs.cols : chosen, widths});
  };
  let {count, target} = sel;
  let actions: BarAction[] = [
    {label: 'Export', icon: <Download />, onPress: () => batch.open('export', target, count)},
    {label: 'Add to collection', icon: <CollectionIcon />, onPress: () => batch.open('collection', target, count)},
    {label: 'Set details', icon: <Edit />, onPress: () => batch.open('edit', target, count)},
    {label: 'Re-process', icon: <Refresh />, onPress: () => batch.open('reprocess', target, count)},
    {label: 'Transcribe the rest', icon: <Refresh />, onPress: () => batch.open('rest', target, count)},
    {label: 'Graph', icon: <SocialNetwork />, onPress: () => batch.open('graph', target, count)},
    ...(extraActions?.(target, count, sel.clear) || []),
    {label: 'Forget', icon: <Delete />, onPress: () => batch.open('forget', target, count)}
  ];

  // picking: a box per row, the header's for the whole page; shift picks the run from the last one picked
  let shift = useRef(false);
  let last = useRef<number | null>(null);
  useEffect(() => {
    last.current = null;
  }, [rows]);
  let pick = (i: number, on: boolean) => {
    let next = new Set(sel.onPage);
    let [from, to] = shift.current && last.current != null && last.current < rows.length
      ? [Math.min(last.current, i), Math.max(last.current, i)] : [i, i];
    for (let k = from; k <= to; k++) {
      if (rows[k].namespace) {
        continue;
      }
      if (on) {
        next.add(rows[k].id);
      } else {
        next.delete(rows[k].id);
      }
    }
    last.current = i;
    shift.current = false;
    sel.change(next);
  };
  let some = pageIds.some(id => sel.onPage.has(id));
  let order = sort ? sortDescriptor(sort) : undefined;
  let sortBy = (column: string) => onSort?.(sortKey({
    column, direction: order?.column === column ? (order.direction === 'ascending' ? 'descending' : 'ascending')
      : ASC_FIRST.has(column) ? 'ascending' : 'descending'
  }));

  return (
    <div ref={box} className={style({display: 'flex', flexDirection: 'column', gap: 8, minWidth: 0})}>
      {sel.all ? (
        <div className="fu-selhint" role="status">
          <span>{`All ${total.toLocaleString()} ${total === 1 ? 'recording is' : 'recordings are'} selected, on every page`}{sel.except.size ? ` (${sel.except.size.toLocaleString()} left out)` : ''}.</span>
          <button type="button" className="fu-link" onClick={sel.clear}>Clear the selection</button>
        </div>
      ) : wholePage && total > pageIds.length ? (
        <div className="fu-selhint" role="status">
          <span>{`All ${pageIds.length} on this page are selected.`}</span>
          <button type="button" className="fu-link" onClick={sel.selectAll}>{`Select all ${total.toLocaleString()}`}</button>
        </div>
      ) : null}
      <div className="fu-rtools">
        {tools && <div className="fu-rtoolsstart">{tools}</div>}
        <MenuTrigger>
          <ActionButton size="S" isQuiet aria-label="Columns"><LayoutIcon /><Text>Columns</Text></ActionButton>
          <Menu aria-label="Columns to show" selectionMode="multiple" disabledKeys={['name', 'matches']}
            selectedKeys={new Set(ids)}
            onSelectionChange={keys => {
              let on = keys === 'all' ? Object.keys(COLUMNS) : [...keys].map(String);
              let order = Object.keys(COLUMNS).filter(k => k !== 'matches' && on.includes(k));
              change({cols: order.length ? order : ['name'], widths: own});
            }}>
            {Object.entries(COLUMNS).filter(([k]) => k !== 'matches' || mode === 'matches').map(([k, c]) => (
              <MenuItem key={k} id={k} textValue={c.name}>
                <Text slot="label">{c.name}</Text>
                {c.hint && <Text slot="description">{c.hint}</Text>}
              </MenuItem>
            ))}
          </Menu>
        </MenuTrigger>
        {prefs && <ActionButton size="S" isQuiet onPress={() => change(null)}><Text>Reset columns</Text></ActionButton>}
      </div>
      <div className={wide ? 'fu-rscroll' : undefined}>
      <table className="fu-rtable" aria-label={label} aria-busy={loading || undefined} data-density={look.density === 'compact' ? 'compact' : undefined}
        style={wide ? {width: tableWidth} : undefined}>
        <colgroup>
          <col style={{width: CHECK}} />
          {columns.map(c => <col key={c.id} style={{width: widthOf(c)}} />)}
        </colgroup>
        <thead>
          <tr>
            <th scope="col" className="fu-rcheck">
              {rows.length === 0 && <span className="fu-sr-only">Select</span>}
              {rows.length > 0 && (
                <Checkbox aria-label="Select every recording on this page" isSelected={wholePage} isIndeterminate={some && !wholePage}
                  onChange={on => sel.change(on ? 'all' : new Set())} />
              )}
            </th>
            {columns.map(c => {
              let sortable = !!onSort && !!c.sort;
              let dir = order?.column === c.id ? order.direction : undefined;
              return (
                <th key={c.id} scope="col" aria-sort={dir || (sortable ? 'none' : undefined)}>
                  {sortable ? (
                    <button type="button" className="fu-rsort" onClick={() => sortBy(c.id)}>
                      {c.name}{dir === 'ascending' ? <SortUp /> : dir === 'descending' ? <SortDown /> : null}
                    </button>
                  ) : c.name}
                  <Grip name={c.name} width={widthOf(c)} onResize={w => resize(c.id, w)} />
                </th>
              );
            })}
          </tr>
        </thead>
        <tbody data-loading={loading && rows.length > 0 || undefined}>
          {rows.length === 0 ? (
            <tr className="fu-rnone">
              <td colSpan={columns.length + 1}>
                {loading ? <ProgressCircle aria-label="Loading" isIndeterminate /> : <Empty title={emptyTitle || 'Nothing here'}>{emptyText}</Empty>}
              </td>
            </tr>
          ) : rows.map((r, i) => {
            // a row from another namespace opens there (the app switches to it); it can't be picked for what acts here
            let elsewhere = r.namespace;
            let href = elsewhere ? `/file/${r.id}?ns=${encodeURIComponent(elsewhere)}` : `/file/${r.id}`;
            let on = !elsewhere && sel.onPage.has(r.id);
            return (
              <tr key={elsewhere ? `${elsewhere}/${r.id}` : r.id} data-selected={on || undefined} data-new={r.new || undefined} data-read={r.new === false || undefined}
                onClick={e => openRow(e, href)}>
                <td className="fu-rcheck" onPointerDownCapture={e => (shift.current = e.shiftKey)} onKeyDownCapture={e => (shift.current = e.shiftKey)}>
                  {!elsewhere && <Checkbox aria-label={`Select ${r.title || stem(r.name)}`} isSelected={on} onChange={v => pick(i, v)} />}
                </td>
                {columns.map(c => <td key={c.id}>{cell(r, c.id, elsewhere ? null : peaksOf(r.id), query, href, elsewhere ? null : prepOf(r.id), elsewhere ? undefined : lines)}</td>)}
              </tr>
            );
          })}
        </tbody>
      </table>
      </div>
      {count > 0 && (
        <div className="fu-selbar" role="region" aria-label="Selected recordings">
          <span className="fu-selcount" aria-live="polite">{`${count.toLocaleString()} selected`}</span>
          {sel.elsewhere > 0 && <span className="fu-selnote">{`${sel.elsewhere} on other pages`}</span>}
          {!sel.all && total > count && <button type="button" className="fu-sellink" onClick={sel.selectAll}>{`Select all ${total.toLocaleString()}`}</button>}
          <span className="fu-selsep" />
          {actions.map(a => <button key={a.label} type="button" onClick={a.onPress}>{a.icon}{a.label}</button>)}
          <button type="button" onClick={sel.clear} aria-label="Clear the selection">Clear</button>
        </div>
      )}
      {batch.dialogs}
    </div>
  );
}

interface Col extends ColSpec {
  id: string;
}

/** A column's right edge: drag it (or arrow keys) to make the column wider or narrower; a double click puts it back. */
function Grip({name, width, onResize}: {name: string; width: number; onResize: (w: number | null) => void}) {
  let start = useRef<{x: number; w: number} | null>(null);
  return (
    <span className="fu-rgrip" role="separator" aria-orientation="vertical" aria-label={`Resize ${name}`} tabIndex={0}
      aria-valuenow={Math.round(width)} aria-valuemin={64} aria-valuemax={1600}
      onClick={e => e.stopPropagation()}
      onDoubleClick={e => {
        e.stopPropagation();
        onResize(null);
      }}
      onKeyDown={e => {
        if (e.key === 'ArrowLeft' || e.key === 'ArrowRight') {
          e.preventDefault();
          onResize(width + (e.key === 'ArrowRight' ? 16 : -16));
        }
      }}
      onPointerDown={e => {
        e.preventDefault();
        e.stopPropagation();
        (e.target as Element).setPointerCapture(e.pointerId);
        start.current = {x: e.clientX, w: width};
      }}
      onPointerMove={e => {
        if (start.current) {
          onResize(start.current.w + e.clientX - start.current.x);
        }
      }}
      onPointerUp={e => {
        start.current = null;
        (e.target as Element).releasePointerCapture?.(e.pointerId);
      }} />
  );
}

/** the selection column */
const CHECK = 52;

function go(e: MouseEvent, href: string) {
  if (e.button === 0 && !e.metaKey && !e.ctrlKey && !e.shiftKey && !e.altKey) {
    e.preventDefault();
    navigate(href);
  }
}

/** A click on a row opens its recording, unless it was on one of the row's own controls or picked out some text. */
function openRow(e: MouseEvent, href: string) {
  let t = e.target as Element;
  if (e.defaultPrevented || e.button !== 0 || t.closest('a, button, input, label, select, textarea, canvas, [role="button"], [role="checkbox"], [role="slider"]')) {
    return;
  }
  if (window.getSelection()?.toString()) {
    return;
  }
  if (e.metaKey || e.ctrlKey) {
    window.open(href, '_blank');
  } else {
    navigate(href);
  }
}

/** A date in a cell, its time on hover. */
function when(epoch: number | null | undefined) {
  return epoch ? <span title={dateTime(epoch)} className={style({whiteSpace: 'nowrap'})}>{date(epoch)}</span> : null;
}

function cell(r: SearchHit, column: string, peaks: number[] | null, query: string | undefined, href: string, prep: Prep | null, lines?: LinePicks): ReactNode {
  let showMeta = !!query;
  switch (column) {
    case 'name':
      return (
        <div className={style({display: 'flex', flexDirection: 'column', gap: 2, minWidth: 0})}>
          <a href={href} onClick={e => go(e, href)} className={'fu-rtitle ' + style({font: 'ui', fontWeight: 'bold', overflowWrap: 'anywhere'})}>{r.title || stem(r.name)}</a>
          <span className={style({font: 'body-xs', color: 'neutral-subdued', overflowWrap: 'anywhere'})}>{showMeta ? [(r.voices || []).join(', '), language(r.language)].filter(Boolean).join('; ') : r.dir}</span>
          <span className={style({display: 'flex', gap: 4, flexWrap: 'wrap'})}>
            {r.namespace && <Badge variant="neutral" size="S">{`In ${r.namespace_name || r.namespace}`}</Badge>}
            {r.new && <Badge variant="accent" size="S">New</Badge>}
            {(r.class === 'mixed' || r.class === 'music' || r.class === 'duplicate') && <ClassBadge value={r.class} />}
            {r.kind !== 'ok' && <Badge variant="notice" size="S">{r.status || r.kind || 'not transcribed yet'}</Badge>}
            {!!r.edited && <Badge variant="informative" size="S">edited</Badge>}
            {!!r.has_video && <Badge variant="neutral" size="S">video</Badge>}
            <KnownOnlyBadge voices={prep?.voices} />
            <PrepMarks marks={prepMarks(prep)} />
          </span>
        </div>
      );
    case 'dated':
      return when(r.dated);
    case 'duration':
      return <span className={style({whiteSpace: 'nowrap'})}>{duration(r.duration)}</span>;
    case 'voices': {
      let names = r.voices || [];
      let unnamed = Math.max(0, (r.speakers || 0) - names.length);
      return <span className={style({font: 'body-sm'})}>{names.join(', ')}{unnamed ? `${names.length ? ' ' : ''}(${plural(unnamed, 'unnamed speaker')})` : ''}</span>;
    }
    case 'language':
      return language(r.language);
    case 'size':
      return <span className={style({whiteSpace: 'nowrap'})}>{size(r.size)}</span>;
    case 'type':
      return <span className={style({whiteSpace: 'nowrap'})}>{(r.ext || '').replace(/^\./, '').toUpperCase()}{r.has_video ? ' video' : ''}</span>;
    case 'folder':
      return <span title={r.dir} className={style({font: 'body-sm', overflowWrap: 'anywhere'})}>{r.dir}</span>;
    case 'modified':
      return when(r.mtime_ns != null ? r.mtime_ns / 1e9 : null);
    case 'created':
      return when(r.birthtime);
    case 'added':
      return when(r.first_seen);
    case 'transcribed':
      return when(r.kind === 'ok' || r.kind === 'no speech' ? r.transcribed : null);
    case 'edited':
      return when(r.edited);
    case 'wave':
      return <MiniWave peaks={peaks} duration={r.duration} marks={[]} onPlay={() => {}} label={r.name} />;
    case 'matches':
      return <Matches r={r} peaks={peaks} query={query} lines={lines} />;
  }
  return null;
}

function Matches({r, peaks, query, lines}: {r: SearchHit; peaks: number[] | null; query?: string; lines?: LinePicks}) {
  let player = usePlayer();
  let track = {id: r.id, name: r.name, duration: r.duration};
  let more = (r.hits || 0) - (r.snippets?.length || 0);
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 8, minWidth: 0})}>
      <MiniWave peaks={peaks} duration={r.duration} marks={(r.snippets || []).map(s => s.t0)} label={r.name}
        onPlay={t => player.play(track, Math.max(0, t - 0.5))} />
      {(r.snippets || []).map(s => (
        <div key={s.idx} className={style({display: 'flex', gap: 8, alignItems: 'start', minWidth: 0})}>
          {lines && (
            <span onClick={e => e.stopPropagation()} style={{paddingTop: 4}}>
              <Checkbox size="S" aria-label={`Pick the line at ${Math.floor(s.t0 / 60)}:${String(Math.floor(s.t0 % 60)).padStart(2, '0')} of ${r.name}`}
                isSelected={lines.has(r.id, s.idx)} onChange={on => lines.toggle(r, s.idx, s.t0, on)} />
            </span>
          )}
          <PlayFrom track={track} at={s.t0} />
          <span className={style({font: 'body-sm', minWidth: 0, paddingTop: 4})}>
            {s.speaker && <strong>{s.speaker}: </strong>}
            <Marked html={s.html} />
          </span>
        </div>
      ))}
      {more > 0 && <Link href={`/file/${r.id}${query ? '?q=' + encodeURIComponent(query) : ''}`} isQuiet>{plural(more, 'more line')}</Link>}
      {(r.elsewhere || []).map((e, i) => (
        <span key={i} className={style({font: 'body-sm', minWidth: 0})}>
          <strong>{e.kind === 'version' ? `${e.label} (earlier wording)` : e.label}: </strong>
          <Marked html={e.html} />
        </span>
      ))}
    </div>
  );
}
