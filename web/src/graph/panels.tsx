// The panels over the map: walking it (Explore: you pick each step; Auto tour: a breadth- or depth-first tour that
// plays), its clusters, what's selected and what to do with it, the box and lasso for picking, right-click menus,
// and the numbers for nerds. Ported from KnowledgeEngine's GraphExplorePanel, GraphWalkPanel, GraphClusterPanel,
// SelectionActions, SelectionBox and NerdOverlay, in Fusion's look.
import {ReactNode, useCallback, useEffect, useReducer, useRef, useState} from 'react';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {Btn, Check, Icon, Num, Pills} from '../ui/fusion';
import {get, qs} from '../api';
import {clock, date as fmtDate} from '../format';
import {Link, NextStep, Walk, bfsQueue, pathTo, Clustering, LOOSE_ENDS} from './layout';
import './graph.css';

export type WalkMode = 'explore' | 'tour';

// ------------------------------------------------------------------ evidence for a link
interface Evidence {quote: string; title: string; said_by?: string | null; media_id?: number; t?: number | null; total?: number}
type EvidenceState = Evidence | 'none' | 'error';

/** The first line behind each link, fetched once (a failure is tried again next time). */
export function useLinkEvidence() {
  let cache = useRef(new Map<string, EvidenceState>());
  let pending = useRef(new Set<string>());
  let [, bump] = useReducer((x: number) => x + 1, 0);
  let load = useCallback((l: Link) => {
    let known = cache.current.get(l.id);
    if ((known && known !== 'error') || pending.current.has(l.id)) {
      return;
    }
    pending.current.add(l.id);
    get<any>(`/api/graph/link-evidence${qs({source: l.source, target: l.target, kind: l.kind, label: l.label,
      relation_id: l.relation_id || undefined, limit: 1})}`)
      .then(d => {
        let it = d.items?.[0];
        return it ? {quote: String(it.line || it.quote || it.title || ''), title: String(it.title || ''), said_by: it.said_by,
          media_id: it.media_id, t: it.t, total: d.total} : 'none' as const;
      })
      .catch(() => 'error' as const)
      .then(ev => {
        cache.current.set(l.id, ev);
        pending.current.delete(l.id);
        bump();
      });
  }, []);
  return {load, get: (id: string) => cache.current.get(id)};
}

function EvidenceLine({state, long = 220}: {state: EvidenceState | undefined; long?: number}) {
  if (state === undefined) {
    return <span className={dim}>Loading what it rests on…</span>;
  }
  if (state === 'error') {
    return <span className={style({color: 'negative'})}>Couldn’t load what it rests on.</span>;
  }
  if (state === 'none') {
    return <span className={dim}>No line says it (it comes from the recording’s details).</span>;
  }
  let q = state.quote.length > long ? `${state.quote.slice(0, long)}…` : state.quote;
  return (
    <span>
      {state.said_by ? <b>{state.said_by}: </b> : null}“{q}”
      <span className={dim}> · {state.title}{state.t != null ? ` · ${clock(state.t)}` : ''}{state.total && state.total > 1 ? ` · ${state.total} lines` : ''}</span>
    </span>
  );
}

/** Keys act only when focus is on the page or the map, never while typing or choosing in a field. */
export const keysApply = (t: EventTarget | null) => {
  if (t === document.body) {
    return true;
  }
  if (!(t instanceof HTMLElement) || !t.closest('[data-graph-map]') || t.isContentEditable) {
    return false;
  }
  if (t instanceof HTMLInputElement) {
    return ['checkbox', 'radio', 'button', 'range'].includes(t.type);
  }
  return !['TEXTAREA', 'SELECT'].includes(t.tagName);
};

export function ModeSwitch({mode, onMode}: {mode: WalkMode; onMode: (m: WalkMode) => void}) {
  return (
    <Pills label="Walk mode" small value={mode} onChange={m => onMode(m as WalkMode)}
      options={[['explore', 'Explore', {title: 'Pick each next step yourself'}], ['tour', 'Auto tour', {title: 'Play a tour from here'}]]} />
  );
}

// ------------------------------------------------------------------ Explore
export function ExplorePanel({trail, onTrail, choices, more, allOnTrail, nameOf, typeOf, linksOf, recsOf, follow, onFollow,
  mode, onMode, onClose, onOpen, iconOf}: {
  trail: string[];
  onTrail: (t: string[]) => void;
  choices: NextStep[];
  more: NextStep[];
  allOnTrail: boolean;
  nameOf: (id: string) => string;
  typeOf: (id: string) => string;
  linksOf: (id: string) => number;
  recsOf: (id: string) => number | undefined;
  follow: boolean;
  onFollow: (f: boolean) => void;
  mode: WalkMode;
  onMode: (m: WalkMode) => void;
  onClose: () => void;
  onOpen: (id: string) => void;
  iconOf?: (id: string) => ReactNode;
}) {
  let current = trail[trail.length - 1];
  let [moreOpen, setMoreOpen] = useState(false);
  let list = useRef<HTMLDivElement>(null);
  let evidence = useLinkEvidence();
  useEffect(() => {
    setMoreOpen(false);
    list.current?.scrollTo({top: 0});
  }, [current]);
  useEffect(() => {
    for (let c of choices) {
      for (let l of c.links.slice(0, 3)) {
        evidence.load(l);
      }
    }
  }, [choices, evidence.load]);
  useEffect(() => {
    let onKey = (e: KeyboardEvent) => {
      if (!keysApply(e.target) || e.metaKey || e.ctrlKey || e.altKey) {
        return;
      }
      if (e.key === 'ArrowLeft' && trail.length > 1) {
        e.preventDefault();
        onTrail(trail.slice(0, -1));
      }
      let n = Number(e.key);
      if (Number.isInteger(n) && n >= 1 && n <= choices.length) {
        e.preventDefault();
        onTrail([...trail, choices[n - 1].id]);
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [trail, choices, onTrail]);

  let relation = (s: NextStep) => {
    let l = s.links[0];
    let out = l.source === current;
    let extra = s.links.length > 1 ? ` +${s.links.length - 1} more` : '';
    return (
      <span title={s.links.map(x => x.label).join(', ')}>
        {out ? nameOf(current) : nameOf(s.id)} <b>→ {l.label} →</b> {out ? nameOf(s.id) : nameOf(current)}
        {extra && <span className={dim}>{extra}</span>}
      </span>
    );
  };
  let evidenceOf = (s: NextStep) => {
    let states = s.links.slice(0, 3).map(l => evidence.get(l.id));
    let at = states.findIndex(x => typeof x === 'object' && x !== null);
    if (at >= 0) {
      return <>{at > 0 && <span className={dim}>for {s.links[at].label}: </span>}<EvidenceLine state={states[at]} /></>;
    }
    return <EvidenceLine state={states.some(x => x === undefined) ? undefined : states.every(x => x === 'error') ? 'error' : 'none'} />;
  };
  let recs = recsOf(current);
  return (
    <div className={panelRight} onClick={e => e.stopPropagation()} onPointerDown={e => e.stopPropagation()}>
      <div className={style({display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap'})}>
        <ModeSwitch mode={mode} onMode={onMode} />
        <span className={style({flexGrow: 1})} />
        <Btn small disabled={trail.length < 2} onPress={() => onTrail(trail.slice(0, -1))} title="Back (left arrow)">‹ Back</Btn>
        <button type="button" className="fu-iconbtn" onClick={onClose} aria-label="Close the walk" title="Close the walk"><Icon name="close" /></button>
      </div>
      <Check checked={follow} onChange={onFollow} title="Keep the current one in the middle of the view">Follow</Check>
      <div aria-label="Trail" className={style({display: 'flex', flexDirection: 'column', alignItems: 'start', gap: 8})}>
        {trail.map((id, i) => (
          <button key={`${id}-${i}`} type="button" disabled={i === trail.length - 1} onClick={() => onTrail(trail.slice(0, i + 1))}
            className={'fu-trail' + (i === trail.length - 1 ? ' fu-here' : '')}>
            {iconOf?.(id)}<span>{nameOf(id)}</span>{i < trail.length - 1 && <span aria-hidden="true" className="fu-muted">›</span>}
          </button>
        ))}
      </div>
      <div className="fu-muted">
        <button type="button" className="fu-link" onClick={() => onOpen(current)}>{nameOf(current)}</button> · {typeOf(current)} · links to {linksOf(current)} in view
        {recs !== undefined && <> · in {recs} recording{recs === 1 ? '' : 's'}</>}
      </div>
      {(choices.length > 0 || more.length > 0) && <b>Next steps, most related first</b>}
      <div ref={list} className={style({overflowY: 'auto', minHeight: 0, display: 'flex', flexDirection: 'column', gap: 8})}>
        {choices.length === 0 && more.length === 0 && (
          <p className={style({font: 'body-sm', color: 'neutral-subdued', margin: 4})}>
            {allOnTrail ? 'Everything linked to this one is already on your trail. Go back, or pick an earlier step.'
              : 'Nothing is linked to it here. Lowering “Seen in” shows more links.'}
          </p>
        )}
        {choices.map((s, i) => (
          <button key={s.id} type="button" onClick={() => onTrail([...trail, s.id])} className="fu-item fu-step">
            <span className={style({display: 'flex', gap: 8, alignItems: 'center'})}>
              <Num n={i + 1} />
              {iconOf?.(s.id)}
              <span className="fu-title">{nameOf(s.id)}</span>
            </span>
            <span className="fu-muted">
              {typeOf(s.id)} · in {s.shared} shared recording{s.shared === 1 ? '' : 's'}{s.weight > 1 ? ` · ${Math.round(s.weight)} links` : ''}
            </span>
            <b>{relation(s)}</b>
            <span>{evidenceOf(s)}</span>
          </button>
        ))}
        {more.length > 0 && (
          <div>
            <button type="button" className="fu-morerow" onClick={() => setMoreOpen(o => !o)} aria-expanded={moreOpen}>
              <span>More: {more.length} {more.length === 1 ? 'item' : 'items'}{more.some(m => m.hub) ? `, ${more.filter(m => m.hub).slice(0, 2).map(m => nameOf(m.id)).join(', ')}` : ''}</span>
              <span aria-hidden="true">{moreOpen ? '▾' : '›'}</span>
            </button>
            {moreOpen && more.map(s => (
              <button key={s.id} type="button" onClick={() => onTrail([...trail, s.id])} className={moreRow}>
                <b className={style({truncate: true})}>{nameOf(s.id)}</b>
                {s.hub && <span className={tag} title="Linked to many">links to {s.neighbours}</span>}
                <span className={style({truncate: true, flexGrow: 1, color: 'neutral-subdued'})}>{s.links[0].label}</span>
                <span className={dim}>{s.shared} shared</span>
              </button>
            ))}
          </div>
        )}
      </div>
    </div>
  );
}

// ------------------------------------------------------------------ Auto tour
const SPEEDS = [{ms: 2500, label: 'Slow'}, {ms: 1200, label: 'Normal'}, {ms: 500, label: 'Fast'}, {ms: 150, label: 'Fastest'}];
const QUEUE_SHOWN = 8;

export function TourPanel({walk, step, onStep, playing, onPlaying, speedMs, onSpeed, follow, onFollow, nameOf, typeOf, onClose,
  mode, onMode, order, onOrder}: {
  walk: Walk;
  step: number;
  onStep: (k: number) => void;
  playing: boolean;
  onPlaying: (p: boolean) => void;
  speedMs: number;
  onSpeed: (ms: number) => void;
  follow: boolean;
  onFollow: (f: boolean) => void;
  nameOf: (id: string) => string;
  typeOf: (id: string) => string;
  onClose: () => void;
  mode: WalkMode;
  onMode: (m: WalkMode) => void;
  order?: 'bfs' | 'dfs';
  onOrder?: (o: 'bfs' | 'dfs') => void;
}) {
  let last = walk.steps.length - 1;
  let k = Math.min(step, last);
  let cur = walk.steps[k];
  let link = cur.link;
  let evidence = useLinkEvidence();
  useEffect(() => {
    if (!playing) {
      return;
    }
    if (k >= last) {
      onPlaying(false);
      return;
    }
    let t = setTimeout(() => onStep(k + 1), speedMs);
    return () => clearTimeout(t);
  }, [playing, k, last, speedMs, onStep, onPlaying]);
  useEffect(() => {
    if (!link) {
      return;
    }
    let t = setTimeout(() => evidence.load(link!), playing && speedMs < 500 ? 300 : 0);
    return () => clearTimeout(t);
  }, [link, playing, speedMs, evidence.load]);
  useEffect(() => {
    let onKey = (e: KeyboardEvent) => {
      if (!keysApply(e.target) || e.metaKey || e.ctrlKey || e.altKey) {
        return;
      }
      if (e.key === 'ArrowRight') {
        e.preventDefault();
        onPlaying(false);
        onStep(Math.min(last, k + 1));
      } else if (e.key === 'ArrowLeft') {
        e.preventDefault();
        onPlaying(false);
        onStep(Math.max(0, k - 1));
      } else if (e.key === ' ' && !(e.target instanceof HTMLButtonElement || e.target instanceof HTMLInputElement)) {
        e.preventDefault();
        onPlaying(!playing);
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [k, last, playing, onStep, onPlaying]);
  let queue = walk.kind === 'bfs' ? bfsQueue(walk, k) : [];
  let path = walk.kind === 'dfs' ? pathTo(walk, cur.id) : [];
  let backtracked = walk.kind === 'dfs' && k > 0 && cur.parent !== walk.steps[k - 1].id;
  let forward = link && cur.parent ? link.source === cur.parent : true;
  let go = (n: number) => {
    onPlaying(false);
    onStep(Math.max(0, Math.min(last, n)));
  };
  return (
    <div className={panelBottom} onClick={e => e.stopPropagation()} onPointerDown={e => e.stopPropagation()}>
      <div className={style({display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap'})}>
        <ModeSwitch mode={mode} onMode={onMode} />
        {onOrder && (
          <Pills label="Order" small value={order || walk.kind} onChange={o => onOrder(o as 'bfs' | 'dfs')}
            options={[['bfs', 'Nearest first', {title: 'Everything one step away, then two steps, and on (breadth first)'}],
              ['dfs', 'Deepest first', {title: 'As far as one path goes, then back (depth first)'}]]} />
        )}
        <div role="group" aria-label="Steps" className={style({display: 'flex', alignItems: 'center', gap: 2})}>
          <button type="button" className="fu-iconbtn" onClick={() => go(0)} disabled={k === 0} aria-label="First step" title="First step">⏮</button>
          <button type="button" className="fu-iconbtn" onClick={() => go(k - 1)} disabled={k === 0} aria-label="Previous step" title="Previous step">◀</button>
          <button type="button" className="fu-play fu-play-sm" onClick={() => onPlaying(!playing)} disabled={k >= last && !playing} aria-label={playing ? 'Pause' : 'Play'}>
            <Icon name={playing ? 'pause' : 'play'} size={16} />
          </button>
          <button type="button" className="fu-iconbtn" onClick={() => go(k + 1)} disabled={k >= last} aria-label="Next step" title="Next step">▶</button>
          <button type="button" className="fu-iconbtn" onClick={() => go(last)} disabled={k >= last} aria-label="Last step" title="Last step">⏭</button>
        </div>
        <b>Step {k + 1} of {last + 1}</b>
        <span className={style({flexGrow: 1})} />
        <button type="button" className="fu-iconbtn" onClick={onClose} aria-label="Close the tour" title="Close the tour"><Icon name="close" /></button>
      </div>
      <div className={style({display: 'flex', alignItems: 'center', gap: 12, flexWrap: 'wrap'})}>
        <label className="fu-drop fu-sm">
          <span>Speed:</span>
          <select value={speedMs} onChange={e => onSpeed(Number(e.target.value))} aria-label="Speed" className="fu-select">
            {SPEEDS.map(s => <option key={s.ms} value={s.ms}>{s.label}</option>)}
          </select>
        </label>
        <Check checked={follow} onChange={onFollow}>Follow</Check>
        <input type="range" min={0} max={last} value={k} onChange={e => go(Number(e.target.value))} aria-label="Step" className={style({flexGrow: 1, minWidth: 120})} />
      </div>
      <div className={style({display: 'flex', flexDirection: 'column', gap: 4, font: 'ui-sm'})}>
        <div>
          <b>{k === 0 ? 'Starting at ' : 'Visiting '}{nameOf(cur.id)}</b>
          <span className={dim}> · {typeOf(cur.id)} · {cur.depth} step{cur.depth === 1 ? '' : 's'} from {nameOf(walk.steps[0].id)}</span>
          {backtracked && cur.parent && <span className={dim}> · back to {nameOf(cur.parent)}</span>}
        </div>
        {link && cur.parent && (
          <div>
            {forward ? <>{nameOf(cur.parent)} <b>→ {link.label} →</b> {nameOf(cur.id)}</> : <>{nameOf(cur.id)} <b>→ {link.label} →</b> {nameOf(cur.parent)}</>}
          </div>
        )}
        {link && <div className={quoteBox}><EvidenceLine state={evidence.get(link.id)} long={260} /></div>}
        {walk.kind === 'bfs' ? (
          <div className={dim}>
            <b>Queue ({queue.length})</b>{queue.length ? ': ' : ' is empty'}
            {queue.slice(0, QUEUE_SHOWN).map(s => nameOf(s.id)).join(', ')}{queue.length > QUEUE_SHOWN && ` +${queue.length - QUEUE_SHOWN} more`}
          </div>
        ) : (
          <div className={style({color: 'neutral-subdued', truncate: true})} title={path.map(s => nameOf(s.id)).join(' › ')}>
            <b>Path</b>: {path.map(s => nameOf(s.id)).join(' › ')}
          </div>
        )}
      </div>
    </div>
  );
}

// ------------------------------------------------------------------ clusters
export function ClusterPanel({clustering, active, onPick, colorOf}: {
  clustering: Clustering;
  active: number | null;
  onPick: (id: number | null) => void;
  colorOf: (id: number) => string;
}) {
  void colorOf;
  let groups = clustering.clusters.filter(c => c.id !== LOOSE_ENDS);
  let loose = clustering.clusters.find(c => c.id === LOOSE_ENDS);
  let card = (c: typeof groups[number], n: ReactNode) => {
    let on = c.id === active;
    return (
      <button key={c.id} type="button" aria-current={on} onClick={() => onPick(on ? null : c.id)} className="fu-item fu-step">
        <span className={style({display: 'flex', gap: 8, alignItems: 'start'})}>
          {n}
          <span className="fu-title">{c.id === LOOSE_ENDS ? 'Loose ends' : c.name}</span>
        </span>
        <span className="fu-muted">
          {c.id === LOOSE_ENDS ? `${c.members.length} item${c.members.length === 1 ? '' : 's'}, too few to make a group`
            : `${c.members.length} items · Suggested name`}
        </span>
        {on && c.id !== LOOSE_ENDS && (
          <>
            <span><b>Top items: </b>{c.top.join(', ') || 'none'}</span>
            <span><b>People ({c.people.length}): </b>{c.people.slice(0, 12).join(', ') || 'none'}{c.people.length > 12 && ` and ${c.people.length - 12} more`}</span>
          </>
        )}
      </button>
    );
  };
  return (
    <div className={panelCluster} onClick={e => e.stopPropagation()} onPointerDown={e => e.stopPropagation()}>
      <h2>Groups</h2>
      <p className={style({margin: 0})}>
        Grouped by the links drawn in this view. Each is named after its top items that are not people. Small groups
        join the group they share most recordings with, or go to Loose ends.
      </p>
      <div className={style({display: 'flex', flexDirection: 'column', gap: 8, overflowY: 'auto', minHeight: 0})}>
        {groups.map((c, i) => card(c, <Num n={i + 1} />))}
        {loose && card(loose, <span className="fu-num" aria-hidden="true">–</span>)}
      </div>
      <p className="fu-muted" style={{margin: 0, fontSize: 14}}>Fit {Math.round(clustering.modularity * 100)}% (how well the links split into groups).</p>
    </div>
  );
}

// ------------------------------------------------------------------ box and lasso
interface Pt {x: number; y: number}
const DRAG_PX = 4;

function inPolygon(p: Pt, poly: Pt[]) {
  let inside = false;
  for (let i = 0, j = poly.length - 1; i < poly.length; j = i++) {
    let a = poly[i];
    let b = poly[j];
    if ((a.y > p.y) !== (b.y > p.y) && p.x < ((b.x - a.x) * (p.y - a.y)) / (b.y - a.y) + a.x) {
      inside = !inside;
    }
  }
  return inside;
}

/** Select mode: drag for a box, Alt+drag for a lasso, click to pick one. Shift, Cmd or Ctrl adds to what's picked. */
export function SelectionBox({points, onSelect, tool}: {
  points: () => {i: number; x: number; y: number; r: number}[];
  onSelect: (idx: number[], additive: boolean) => void;
  /** Lasso, or a box (Alt still swaps). */
  tool?: 'box' | 'lasso';
}) {
  let ref = useRef<HTMLDivElement>(null);
  let [path, setPath] = useState<Pt[] | null>(null);
  let [lasso, setLasso] = useState(false);
  let local = (e: React.PointerEvent) => {
    let r = ref.current!.getBoundingClientRect();
    return {x: e.clientX - r.left, y: e.clientY - r.top};
  };
  let finish = (e: React.PointerEvent) => {
    if (!path) {
      return;
    }
    let end = local(e);
    let start = path[0];
    let additive = e.shiftKey || e.metaKey || e.ctrlKey;
    setPath(null);
    let pts = points();
    // the furthest the pointer got: a loop ends where it began, and isn't a click
    let far = Math.max(...(lasso ? [...path, end] : [end]).map(p => Math.hypot(p.x - start.x, p.y - start.y)));
    if (far < DRAG_PX) {
      let hit = pts.filter(p => Math.hypot(p.x - end.x, p.y - end.y) <= p.r + 4)
        .sort((a, b) => Math.hypot(a.x - end.x, a.y - end.y) - Math.hypot(b.x - end.x, b.y - end.y))[0];
      onSelect(hit ? [hit.i] : [], additive);
      return;
    }
    let poly = lasso ? [...path, end] : null;
    let [x0, x1] = [Math.min(start.x, end.x), Math.max(start.x, end.x)];
    let [y0, y1] = [Math.min(start.y, end.y), Math.max(start.y, end.y)];
    onSelect(pts.filter(p => (poly ? inPolygon(p, poly) : p.x >= x0 && p.x <= x1 && p.y >= y0 && p.y <= y1)).map(p => p.i), additive);
  };
  let d = path && lasso ? `M${path.map(p => `${p.x},${p.y}`).join('L')}Z` : null;
  let box = path && !lasso && path.length > 1 ? {
    x: Math.min(path[0].x, path[path.length - 1].x), y: Math.min(path[0].y, path[path.length - 1].y),
    w: Math.abs(path[path.length - 1].x - path[0].x), h: Math.abs(path[path.length - 1].y - path[0].y)
  } : null;
  return (
    <div ref={ref} className={style({position: 'absolute', inset: 0, zIndex: 3, cursor: 'crosshair', touchAction: 'none'})}
      onPointerDown={e => {
        if (e.button !== 0) {
          return;
        }
        e.stopPropagation();
        (e.target as HTMLElement).setPointerCapture(e.pointerId);
        setLasso(tool === 'lasso' ? !e.altKey : e.altKey);
        setPath([local(e)]);
      }}
      onPointerMove={e => {
        if (!path) {
          return;
        }
        let p = local(e);
        setPath(lasso ? [...path, p] : [path[0], p]);
      }}
      onPointerUp={finish}
      onClick={e => e.stopPropagation()}>
      <svg className={style({position: 'absolute', inset: 0, width: 'full', height: 'full', pointerEvents: 'none'})}>
        {d && <path d={d} fill="rgba(59,99,251,0.08)" stroke="#3B63FB" strokeWidth={1.5} strokeDasharray="6 4" />}
        {box && <rect x={box.x} y={box.y} width={box.w} height={box.h} fill="rgba(59,99,251,0.08)" stroke="#3B63FB" strokeWidth={1.5} strokeDasharray="6 4" />}
      </svg>
    </div>
  );
}

// ------------------------------------------------------------------ menus
export interface MenuItem {label: string; onPress: () => void; disabled?: boolean; title?: string}

export function ContextMenu({x, y, title, items, onClose}: {x: number; y: number; title?: string; items: MenuItem[]; onClose: () => void}) {
  let ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    ref.current?.querySelector<HTMLButtonElement>('button:not([disabled])')?.focus();
    let away = (e: PointerEvent) => {
      if (!ref.current?.contains(e.target as Node)) {
        onClose();
      }
    };
    let esc = (e: KeyboardEvent) => e.key === 'Escape' && onClose();
    window.addEventListener('pointerdown', away, true);
    window.addEventListener('keydown', esc);
    return () => {
      window.removeEventListener('pointerdown', away, true);
      window.removeEventListener('keydown', esc);
    };
  }, [onClose]);
  return (
    <div ref={ref} role="menu" className={menuBox} style={{left: x, top: y}} onClick={e => e.stopPropagation()}>
      {title && <div className={style({paddingX: 12, paddingY: 4, font: 'ui-sm', fontWeight: 'bold', color: 'neutral-subdued', truncate: true, maxWidth: 260})}>{title}</div>}
      {items.map(it => (
        <button key={it.label} role="menuitem" type="button" disabled={it.disabled} title={it.title} className={menuItem}
          onClick={() => {
            it.onPress();
            onClose();
          }}>{it.label}</button>
      ))}
    </div>
  );
}

// ------------------------------------------------------------------ for nerds
export function NerdStats({rows, onClose}: {rows: [string, ReactNode][]; onClose: () => void}) {
  let [at, setAt] = useState({x: 12, y: 12});
  let drag = useRef<{x: number; y: number; ax: number; ay: number} | null>(null);
  return (
    <div className={nerdBox} style={{left: at.x, top: at.y, color: '#f2f2f2', background: 'rgba(20, 20, 20, 0.88)'}} onClick={e => e.stopPropagation()}
      onPointerDown={e => {
        e.stopPropagation();
        drag.current = {x: e.clientX, y: e.clientY, ax: at.x, ay: at.y};
        (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
      }}
      onPointerMove={e => drag.current && setAt({x: drag.current.ax + e.clientX - drag.current.x, y: drag.current.ay + e.clientY - drag.current.y})}
      onPointerUp={() => {
        drag.current = null;
      }}>
      <div className={style({display: 'flex', justifyContent: 'space-between', gap: 12, marginBottom: 4})}>
        <b>Stats for nerds</b>
        <button type="button" className={nerdClose} style={{color: '#f2f2f2'}} onClick={onClose} onPointerDown={e => e.stopPropagation()} aria-label="Close">✕</button>
      </div>
      <table className={style({borderCollapse: 'collapse'})}>
        <tbody>
          {rows.map(([k, v]) => (
            <tr key={k}><td className={style({paddingEnd: 12, verticalAlign: 'top'})} style={{color: '#a8a8a8'}}>{k}</td><td>{v}</td></tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

export function DateSpan({first, last}: {first?: number | null; last?: number | null}) {
  if (!first) {
    return null;
  }
  let a = fmtDate(first);
  let b = last ? fmtDate(last) : a;
  return <>{a}{b !== a ? ` – ${b}` : ''}</>;
}

// ------------------------------------------------------------------ styles
const dim = style({color: 'neutral-subdued'});
const moreRow = style({display: 'flex', gap: 8, alignItems: 'baseline', width: 'full', textAlign: 'start', padding: 4, borderWidth: 0, backgroundColor: 'transparent', cursor: 'pointer', color: 'neutral', font: 'ui-sm'});
const tag = style({font: 'ui-xs', paddingX: 4, borderRadius: 'sm', backgroundColor: 'gray-100', color: 'neutral-subdued', whiteSpace: 'nowrap'});
const quoteBox = style({borderStartWidth: 2, borderStyle: 'solid', borderColor: 'gray-300', borderTopWidth: 0, borderEndWidth: 0, borderBottomWidth: 0, paddingStart: 8, fontStyle: 'italic'});
// the walk and the groups sit beside the map (in its card's side column); the tour floats over the map's foot
const panelRight = 'fu-sidecol';
const panelBottom = 'fu-float';
const panelCluster = 'fu-sidecol';
const menuBox = 'fu-menu';
const menuItem = 'fu-menuitem gm-item';
const nerdBox = style({position: 'absolute', zIndex: 5, padding: 8, borderRadius: 'default', font: 'code-xs', cursor: 'move', userSelect: 'none', minWidth: 220});
const nerdClose = style({backgroundColor: 'transparent', borderWidth: 0, cursor: 'pointer', padding: 0});
