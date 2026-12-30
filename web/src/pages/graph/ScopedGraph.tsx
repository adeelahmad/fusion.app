// The graph of one scope - a recording, a collection, a person, a group, or everything - drawn by the WebGL map
// (GraphMap, loaded when first shown) with what decides what's on it: how many recordings something must be in, the
// rules that leave out noise (and how much each left out, one click to bring it back), the types in the legend, a
// word to look for (it dims the rest), what one recording added, how many nodes a big map draws, colour by type or
// group, the data in every format, a list view of the same nodes, and the selected node in full beside the map.
import {ReactNode, Suspense, lazy, useEffect, useMemo, useRef, useState} from 'react';
import {ProgressCircle} from '@react-spectrum/s2/ProgressCircle';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {get, post, put, qs, useApi} from '../../api';
import {useEvents} from '../../events';
import {navigate} from '../../router';
import {plural} from '../../format';
import {GraphView, ShapeIcon, TYPE_LABEL} from '../../components/GraphView';
import {LINK_LOOK, LinkLookKey, TYPE_ONE, TYPE_ORDER, linkLookOf} from '../../graph/look';
import {Btn, Check, Icon, Pills, PopButton, Spacer} from '../../ui/fusion';
import {useTheme} from '../../theme';
import type {MapData} from '../../graph/data';
import {legendType, readMap} from '../../graph/data';
import {NodePanel} from './NodePanel';
import {ReadingPanel, ReadingPill, useReading} from './Reading';
import {download} from '../../download';
import {useRoom} from '../../graph/useRoom';

const GraphMap = lazy(() => import('../../graph/GraphMap').then(m => ({default: m.GraphMap})));

type Scope = 'all' | 'file' | 'collection' | 'voice' | 'group';
type RuleKey = 'owner' | 'listed' | 'type_words' | 'calendar' | 'short';
const RULES: [RuleKey, string, string][] = [
  ['owner', 'Your own names', 'The names in Settings › Map and fields › Your names: you’re in every recording, so you’d link to everything'],
  ['listed', 'Names you ticked', 'Names said in so many recordings that they link to everything: you pick them in “Names said everywhere…”'],
  ['type_words', 'Type words used as names', '“person”, “place”, “company” and the like, picked up as if they were names'],
  ['calendar', 'Days and months', 'Monday, March, Jumma… taken for names'],
  ['short', 'Names of one or two letters', 'Initials and stray letters']
];
const SIZES: [number, string][] = [[2000, 'Up to 2,000'], [10000, 'Up to 10,000'], [50000, 'Up to 50,000'], [200000, 'Up to 200,000'], [500000, 'Everything']];
const BIG = 4000;   // a map this big doesn't reload by itself when the graph changes: it offers to

function hasWebGL() {
  try {
    let c = document.createElement('canvas');
    return !!(c.getContext('webgl2') || c.getContext('webgl'));
  } catch {
    return false;
  }
}

export function ScopedGraph({scope, refId, height: tall = 520, fill, title, hint, compact, lead, at, find}: {
  scope: Scope;
  refId?: string | number;
  /** As tall as the window leaves room for, instead of `height`. */
  fill?: boolean;
  /** The item to open on (e12, v3): selected, with the view on it and what it links to. */
  at?: string;
  /** A word to look for from the start. */
  find?: string;
  height?: number;
  title?: string;
  hint?: string;
  compact?: boolean;   // a side panel: one column, the node below the map
  lead?: ReactNode;    // first in the row of controls (the Graph page's "Of")
}) {
  let root = useRef<HTMLDivElement>(null);
  let height = useRoom(root, !!fill, tall);
  let [q, setQ] = useState(find || '');
  let [hideTypes, setHideTypes] = useState<Set<string>>(new Set());
  let [recordings, setRecordings] = useState<boolean | null>(null);
  let [minRecs, setMinRecs] = useState<number | null>(null);
  let [rules, setRules] = useState<Record<RuleKey, boolean>>({owner: true, listed: true, type_words: true, calendar: true, short: true});
  let [limit, setLimit] = useState(scope === 'all' ? 10000 : 500000);
  let [selected, setSelected] = useState<string | null>(at || null);
  let [view, setView] = useState<string>('map');
  let [colorBy, setColorBy] = useState('type');
  let [oneRec, setOneRec] = useState<number | null>(null);
  let [oneRecNodes, setOneRecNodes] = useState<Set<string> | null>(null);
  let [stale, setStale] = useState(false);
  let reading = useReading();
  let [readingOpen, setReadingOpen] = useState(false);
  let [tools, setTools] = useState(false);
  let [gl] = useState(hasWebGL);
  let groupLevel = colorBy.startsWith('group:') ? Number(colorBy.slice(6)) : 0;
  let ref = refId == null ? undefined : String(refId);
  let url = `/api/graph${qs({scope, ref, format: 'compact', rules: 1, min_recs: minRecs ?? undefined,
    recordings: recordings == null ? undefined : recordings ? '1' : '0', limit, group_level: groupLevel || undefined,
    ...Object.fromEntries(RULES.map(([k]) => [`hide_${k}`, rules[k] ? undefined : '0']))})}`;
  let res = useApi<any>(url);
  let data = useMemo<MapData | null>(() => (res.data ? readMap(res.data) : null), [res.data]);
  let size = data?.nodes.length ?? 0;
  let timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  useEvents(ev => {
    if (ev?.type !== 'graph') {
      return;
    }
    if (size > BIG) {
      setStale(true);
      return;
    }
    if (timer.current) {
      clearTimeout(timer.current);
    }
    timer.current = setTimeout(() => res.reload(), 1500);
  });
  useEffect(() => () => {
    if (timer.current) {
      clearTimeout(timer.current);
    }
  }, []);
  useEffect(() => setStale(false), [res.data]);

  // what one recording added: from the nodes' recordings, or asked for (a big map leaves them out)
  useEffect(() => {
    if (oneRec == null || !data) {
      setOneRecNodes(null);
      return;
    }
    if (data.has_recs !== false) {
      setOneRecNodes(new Set(data.nodes.filter(n => n.rec_ids?.includes(oneRec)).map(n => n.id)));
      return;
    }
    let live = true;
    get<string[]>(`/api/graph/in-recording?media_id=${oneRec}`).then(ids => live && setOneRecNodes(new Set(ids))).catch(() => {});
    return () => {
      live = false;
    };
  }, [oneRec, data]);

  // an item to open on that the rules leave out (said in one recording, say): bring back what they hide, once
  let widened = useRef(false);
  let missing = !!at && !!data && !data.nodes.some(n => n.id === at);
  useEffect(() => {
    if (missing && !widened.current) {
      widened.current = true;
      setMinRecs(1);
      setRules({owner: false, listed: false, type_words: false, calendar: false, short: false});
    }
  }, [missing]);

  let stats = data?.stats || {};
  let hidden = data?.hidden;
  let effMinRecs = data?.view?.min_recs ?? stats.min_recs ?? (scope === 'all' ? 2 : 1);
  let hasGroups = useMemo(() => !!data?.nodes.some(n => n.group != null), [data]);
  let rulesOff = RULES.filter(([k]) => !rules[k]).length;
  let build = async () => {
    try {
      await post('/api/graph/build', scope === 'file' ? {ids: [Number(refId)]} : scope === 'collection' ? {collection: refId} : {all: true});
      ToastQueue.info('Building the graph…', {timeout: 3000});
    } catch (e: any) {
      ToastQueue.negative(e.message);
    }
  };
  let exportUrl = (format: string) => `/api/graph/export${qs({scope, ref, format, recordings: recordings ? '1' : undefined})}`;
  let leftOut = hidden ? Object.entries(hidden).filter(([, n]) => n > 0) : [];
  let fetchRecs = (ids: string[]) => get<Record<string, number[]>>(`/api/graph/recs?ids=${encodeURIComponent(ids.join(','))}`);
  let recItems = useMemo(() => (data?.recordings || []).map(r => ({id: r.id, name: r.title})), [data]);
  let onOpen = (id: string) => navigate(`/graph/node/${encodeURIComponent(id)}`);

  let showAll = () => {
    setRecordings(true);
    setMinRecs(1);
    setRules({owner: false, listed: false, type_words: false, calendar: false, short: false});
  };
  let recsOn = recordings ?? !!data?.view?.recordings;
  let picked = oneRec == null ? null : recItems.find(r => r.id === oneRec);
  let maxRecs = Math.max(2, Math.min(20, Number(stats.recordings) || 10));
  let viewPills = compact ? null : (
    <Pills label="View" value={view} onChange={setView} options={[['map', 'Map'], ['list', 'List'], ['table', 'Table']]} />
  );
  let filters = (
    <>
      {!compact && (
        <span className="fu-slider">
          <b>Show items seen in</b>
          <input type="range" min={1} max={maxRecs} step={1} value={Math.min(effMinRecs, maxRecs)} aria-label="Seen in at least this many recordings"
            onChange={e => setMinRecs(Number(e.target.value))} />
          <b className={style({minWidth: 100})}>{effMinRecs <= 1 ? 'Any recording' : `${effMinRecs}+ recordings`}</b>
        </span>
      )}
      {!compact && <Spacer />}
      <input className="fu-input" style={{width: compact ? 150 : 190}} placeholder="Find on the map" aria-label="Find on the map" value={q} onChange={e => setQ(e.target.value)} />
      {!compact && (
        <PopButton label="Rules" width={380} align="end" pressed={rulesOff > 0}>
          {() => (
            <>
              {scope !== 'file' && <Check checked={recsOn} onChange={setRecordings}>Show recordings as items</Check>}
              {RULES.map(([k, label, help]) => (
                <Check key={k} checked={rules[k]} onChange={v => setRules(r => ({...r, [k]: v}))} title={help}>{RULE_LABEL[k] || label}</Check>
              ))}
              <hr />
              <FrequentItems onDone={() => {
                setRules(r => ({...r, listed: true}));
                res.reload();
              }} />
              {scope === 'all' && (
                <>
                  <hr />
                  <label className={style({display: 'flex', alignItems: 'center', gap: 8, justifyContent: 'space-between'})}>
                    <b>Most to draw</b>
                    <select className="fu-select" value={limit} onChange={e => setLimit(Number(e.target.value))}>
                      {SIZES.map(([n, label]) => <option key={n} value={n}>{label}</option>)}
                    </select>
                  </label>
                </>
              )}
            </>
          )}
        </PopButton>
      )}
      {!compact && scope === 'all' && <ReadingPill r={reading.data} open={readingOpen} onOpen={() => setReadingOpen(o => !o)} />}
      {!compact && recItems.length > 1 && (
        <PopButton label={`Recordings: ${picked ? picked.name : 'All'}`} width={360} align="end" pressed={!!picked}>
          {close => <RecordingPick items={recItems} value={oneRec} onPick={v => {
            setOneRec(v);
            close();
          }} />}
        </PopButton>
      )}
    </>
  );
  let savedGroups = !compact && (hasGroups || colorBy !== 'type') ? (
    <>
      <Check checked={colorBy !== 'type'} onChange={v => setColorBy(v ? 'group:0' : 'type')}
        title="Colour the items by the groups the graph keeps (People › Graph › Groups)">Saved groups</Check>
      {colorBy !== 'type' && (
        <Pills label="Level" small value={colorBy} onChange={setColorBy}
          options={[0, 1, 2, 3].map(l => [`group:${l}`, l === 0 ? 'Top' : `Level ${l + 1}`])} />
      )}
    </>
  ) : null;
  let legend = data ? (
    <MapLegend data={data} hiddenTypes={hideTypes} onToggle={t => setHideTypes(h => {
      let n = new Set(h);
      if (n.has(t)) {
        n.delete(t);
      } else {
        n.add(t);
      }
      return n;
    })} leftOut={leftOut} minRecs={effMinRecs} onShowAll={showAll} />
  ) : null;
  let readingPanel = readingOpen && reading.data && !selected ? (
    <ReadingPanel r={reading.data} onAll={fill ? build : undefined} onClose={() => setReadingOpen(false)} onChanged={() => {
      reading.reload();
      res.reload();
    }} />
  ) : null;
  let sidePanel = selected ? (
    <>
      <div className={style({display: 'flex', justifyContent: 'end', gap: 8})}>
        {!selected.startsWith('s') && <Btn small onPress={() => onOpen(selected)}>Open its page</Btn>}
        <button type="button" className="fu-iconbtn" aria-label="Close" title="Close" onClick={() => setSelected(null)}><Icon name="close" /></button>
      </div>
      <NodePanel key={selected} id={selected} onSelect={setSelected} onChanged={res.reload} />
    </>
  ) : null;
  let empty = data && data.nodes.length === 0;

  return (
    <div ref={root} className={style({display: 'flex', flexDirection: 'column', gap: 12, minWidth: 0})} data-tools={fill ? (tools ? 'open' : 'shut') : undefined}>
      {title && <h2 className="fu-h2">{title}</h2>}
      {lead && <div className={style({display: 'flex', flexWrap: 'wrap', gap: 12, alignItems: 'center'})}>{lead}</div>}
      {(stats.waiting > 0 && stats.built > 0) && !(fill && reading.data?.waiting_n) && (
        <div className="fu-note fu-row">
          <span>{`${plural(stats.waiting, 'recording')} ${stats.waiting === 1 ? 'isn’t' : 'aren’t'} in the graph yet: they’re added as they’re done.`}</span>
          <Btn small onPress={build}>Read them now</Btn>
        </div>
      )}
      {stale && (
        <div className="fu-note fu-row">
          <span>The graph has changed since this map was drawn.</span>
          <Btn small onPress={res.reload}>Draw it again</Btn>
        </div>
      )}
      {hint && <p className="fu-muted" style={{margin: 0}}>{hint}</p>}
      {res.error && <p className={style({font: 'body', color: 'negative'})}>{res.error.message}</p>}
      {fill && view === 'map' && !empty && (
        <button type="button" className="fu-drop fu-maptools" aria-expanded={tools} onClick={() => setTools(o => !o)}>{tools ? 'Hide the map’s tools' : 'Find, filter and lay out'}</button>
      )}
      {!data && !res.error && <ProgressCircle aria-label="Loading the graph" isIndeterminate />}
      {data && view === 'map' && !empty && gl && (
        <Suspense fallback={<div className={style({display: 'flex', alignItems: 'center', justifyContent: 'center'})} style={{height}}><ProgressCircle aria-label="Loading the map" isIndeterminate /></div>}>
          <GraphMap data={data} height={height} selected={selected} startAt={at} onSelect={setSelected} onOpen={onOpen}
            colorBy={colorBy === 'type' ? 'type' : 'group'} query={q} lit={oneRecNodes} hiddenTypes={hideTypes}
            onChanged={res.reload} fetchRecs={fetchRecs} exportName={`fusion-graph-${scope}${ref ? `-${ref}` : ''}`}
            view={viewPills} filters={filters} extraRow={savedGroups} sidePanel={compact ? null : sidePanel || readingPanel} legend={legend}
            exports={compact ? undefined : DATA_EXPORTS} onExport={k => download(exportUrl(k))} compact={compact} />
        </Suspense>
      )}
      {data && (view !== 'map' || empty || !gl) && (
        <div className="fu-card">
          <div className="fu-bar">{viewPills}</div>
          <div className="fu-bar fu-thin">{filters}{savedGroups}</div>
          <div className={style({display: 'flex', minHeight: 0})} style={{minHeight: Math.min(height, 520)}}>
            <div className={style({flexGrow: 1, minWidth: 0, padding: 16})}>
              {empty ? (
                <div className="fu-empty">
                  <svg width="120" height="40" viewBox="0 0 120 40" aria-hidden="true">
                    <circle cx="18" cy="20" r="12" fill="none" stroke="#C4C4C4" strokeWidth="2" />
                    <rect x="48" y="9" width="22" height="22" fill="none" stroke="#C4C4C4" strokeWidth="2" />
                    <path d="M101 8l13 24H88z" fill="none" stroke="#C4C4C4" strokeWidth="2" strokeLinejoin="round" />
                  </svg>
                  {leftOut.length ? (
                    <>
                      <h2>Everything here is hidden</h2>
                      <p>The rules leave out everything there is. Show them to see it all.</p>
                      <Btn primary onPress={showAll}>Show them</Btn>
                    </>
                  ) : (
                    <>
                      <h2>The graph is empty</h2>
                      <p>{stats.built === 0
                        ? 'It fills as Fusion reads your recordings: the people, places and things they mention, and how they link.'
                        : 'Nothing is said here yet.'}{stats.waiting > 0 ? ` ${plural(stats.waiting, 'recording')} ${stats.waiting === 1 ? 'is' : 'are'} waiting.` : ''}</p>
                      {scope !== 'voice' && <Btn primary onPress={build}>Read the recordings now</Btn>}
                    </>
                  )}
                </div>
              ) : view === 'table' ? (
                <NodeList data={data} onSelect={setSelected} selected={selected} q={q} hiddenTypes={hideTypes} />
              ) : view === 'list' ? (
                <NodeCards data={data} onSelect={setSelected} selected={selected} q={q} hiddenTypes={hideTypes} />
              ) : (
                <>
                  <p className="fu-muted">This browser has WebGL off, so the simpler map is shown (fine for a few hundred items).</p>
                  <GraphView data={{...data, nodes: data.nodes.filter(n => !hideTypes.has(legendType(n))).slice(0, 1500)} as any} height={height}
                    selected={selected} onSelect={setSelected} colorBy={colorBy === 'type' ? 'type' : 'group'} />
                </>
              )}
            </div>
            {selected && !compact && !empty && <div className="fu-sidecol">{sidePanel}</div>}
          </div>
          {legend && !empty && <div className="fu-foot">{legend}</div>}
        </div>
      )}
      {data && !empty && (
        <p className="fu-muted" style={{margin: 0, fontSize: 14}}>
          {plural(data.nodes.length, 'item')} and {plural(data.edges.length, 'link')} shown
          {data.capped ? ` (the ${data.capped.shown.toLocaleString()} most linked of ${data.capped.total.toLocaleString()}: Rules › Most to draw shows more)` : ''}
          {stats.recordings != null ? ` · from ${plural(stats.recordings, 'recording')}` : ''}
          {res.loading ? ' · updating…' : ''}
        </p>
      )}
      {compact && selected && (
        <div className="fu-card" style={{padding: 16}}>{sidePanel}</div>
      )}
    </div>
  );
}

const DATA_EXPORTS: [string, string][] = [['json', 'The data (JSON)'], ['graphml', 'GraphML (Gephi, yEd, Cytoscape)'],
  ['nodes.csv', 'Items (CSV)'], ['edges.csv', 'Links (CSV)'], ['mermaid', 'Mermaid']];

const RULE_LABEL: Record<string, string> = {
  owner: 'Hide your own names', listed: 'Hide ticked frequent items', type_words: 'Hide type words used as names',
  calendar: 'Hide day and month names', short: 'Hide names of 1 or 2 letters'
};

/** Pick one recording: the map then shows what it added. */
function RecordingPick({items, value, onPick}: {items: {id: number; name: string}[]; value: number | null; onPick: (v: number | null) => void}) {
  let [q, setQ] = useState('');
  let needle = q.trim().toLowerCase();
  let list = items.filter(r => !needle || r.name.toLowerCase().includes(needle)).slice(0, 60);
  return (
    <>
      <span className="fu-muted">Light up what one recording added to the map.</span>
      <input autoFocus className="fu-input" placeholder="Find a recording" aria-label="Find a recording" value={q} onChange={e => setQ(e.target.value)} />
      <div className={style({display: 'flex', flexDirection: 'column', maxHeight: 300, overflowY: 'auto'})}>
        <button type="button" className="fu-menuitem" aria-current={value == null} onClick={() => onPick(null)}><b>All recordings</b></button>
        {list.map(r => (
          <button key={r.id} type="button" className="fu-menuitem" aria-current={value === r.id} onClick={() => onPick(r.id)}>
            <span className={style({truncate: true})}>{r.name}</span>{value === r.id ? ' ✓' : ''}
          </button>
        ))}
      </div>
    </>
  );
}

/** The legend under the map: the types (tick to show or hide), the kinds of line, the size, and what the rules hide. */
function MapLegend({data, hiddenTypes, onToggle, leftOut, minRecs, onShowAll}: {
  data: MapData; hiddenTypes: Set<string>; onToggle: (t: string) => void; leftOut: [string, number][]; minRecs: number; onShowAll: () => void
}) {
  let counts = useMemo(() => {
    let c = new Map<string, number>();
    for (let n of data.nodes) {
      let t = legendType(n);
      c.set(t, (c.get(t) || 0) + 1);
    }
    return c;
  }, [data]);
  let lines = useMemo(() => {
    let c = new Map<LinkLookKey, number>();
    for (let e of data.edges) {
      let k = linkLookOf(e.kind, e.label);
      c.set(k, (c.get(k) || 0) + 1);
    }
    return c;
  }, [data]);
  let types = [...TYPE_ORDER.filter(t => counts.has(t)), ...[...counts.keys()].filter(t => !TYPE_ORDER.includes(t))];
  return (
    <>
      <div className="fu-legend" role="group" aria-label="Types">
        <span className="fu-legend-head">Types</span>
        {types.map(t => (
          <Check key={t} checked={!hiddenTypes.has(t)} onChange={() => onToggle(t)} count={counts.get(t)}>
            <ShapeIcon type={t} size={16} />{TYPE_LABEL[t] || t}
          </Check>
        ))}
      </div>
      <div className="fu-legend" aria-label="Links">
        <span className="fu-legend-head">Links</span>
        {(Object.keys(LINK_LOOK) as LinkLookKey[]).filter(k => lines.has(k)).map(k => (
          <span key={k} className={style({display: 'inline-flex', alignItems: 'center', gap: 8})} title={LINK_LOOK[k].help}>
            <LineSample k={k} />{LINK_LOOK[k].label}
          </span>
        ))}
      </div>
      <div className="fu-legend">
        <span className="fu-muted">Size: number of links</span>
        <svg width="44" height="18" viewBox="0 0 44 18" aria-hidden="true">
          <circle cx="5" cy="12" r="4" fill="none" stroke="currentColor" strokeWidth="1.5" />
          <circle cx="17" cy="10.5" r="6" fill="none" stroke="currentColor" strokeWidth="1.5" />
          <circle cx="34" cy="9" r="8" fill="none" stroke="currentColor" strokeWidth="1.5" />
        </svg>
      </div>
      {leftOut.length > 0 && (
        <div className="fu-legend">
          <span className="fu-legend-head">Hidden</span>
          {leftOut.map(([k, n]) => (
            <span key={k}><b>{n}</b> {HIDDEN_WORDS[k] ? HIDDEN_WORDS[k](n, minRecs) : k}</span>
          ))}
          <button type="button" className="fu-link" onClick={onShowAll}>Show them</button>
        </div>
      )}
    </>
  );
}

const HIDDEN_WORDS: Record<string, (n: number, minRecs: number) => string> = {
  recordings: n => (n === 1 ? 'recording' : 'recordings'),
  owner: n => `your own name${n === 1 ? '' : 's'}`,
  listed: n => `ticked frequent item${n === 1 ? '' : 's'}`,
  type_words: n => `type word${n === 1 ? '' : 's'} used as a name`,
  calendar: n => `day and month name${n === 1 ? '' : 's'}`,
  short: n => `name${n === 1 ? '' : 's'} of 1 or 2 letters`,
  min_recs: (_n, m) => `seen in fewer than ${plural(m, 'recording')}`
};

function LineSample({k}: {k: LinkLookKey}) {
  let {dark} = useTheme();
  let l = LINK_LOOK[k];
  let c = l.color[dark ? 1 : 0];
  return (
    <svg width="34" height="10" viewBox="0 0 34 10" aria-hidden="true">
      {l.pattern === 3 ? (
        <>
          <line x1="1" y1="3.5" x2="33" y2="3.5" stroke={c} strokeWidth="1.2" />
          <line x1="1" y1="6.5" x2="33" y2="6.5" stroke={c} strokeWidth="1.2" />
        </>
      ) : (
        <line x1="2" y1="5" x2="32" y2="5" stroke={c} strokeWidth={l.width} strokeLinecap={l.pattern === 1 ? 'round' : 'butt'}
          strokeDasharray={l.pattern === 1 ? '0.1 5.5' : l.pattern === 2 ? '7 5' : undefined} />
      )}
    </svg>
  );
}

/** The Rules popover's frequent items: names said in a big share of the recordings, ticked to hide them. */
function FrequentItems({onDone}: {onDone: () => void}) {
  let res = useApi<Frequent>('/api/graph/frequent');
  let [ticked, setTicked] = useState<Set<string> | null>(null);
  let [busy, setBusy] = useState(false);
  let list = res.data?.entities || [];
  let on = ticked ?? new Set(list.filter(e => e.hidden).map(e => e.name.trim().toLowerCase()));
  let changed = ticked !== null;
  let save = async () => {
    setBusy(true);
    try {
      let shown = new Set(list.map(e => e.name.trim().toLowerCase()));
      let keep = (res.data?.hidden_names || []).filter(n => !shown.has(n));
      await put('/api/graph/hidden-names', {names: [...keep, ...on]});
      ToastQueue.positive(on.size ? `${plural(on.size, 'frequent item')} hidden` : 'No frequent items hidden', {timeout: 3000});
      setTicked(null);
      res.reload();
      onDone();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    } finally {
      setBusy(false);
    }
  };
  return (
    <>
      <h3>Frequent items</h3>
      <span className="fu-muted">
        {res.data ? `In more than ${Math.round(res.data.share * 100)}% of your ${plural(res.data.recordings, 'recording')}. Tick what to hide.` : 'Looking…'}
      </span>
      {res.data && !list.length && <span className="fu-muted">No name is said that often.</span>}
      <div className={style({display: 'flex', flexDirection: 'column', gap: 4, maxHeight: 220, overflowY: 'auto'})}>
        {list.map(e => {
          let key = e.name.trim().toLowerCase();
          return (
            <span key={e.id} className={style({display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 8})}>
              <Check checked={on.has(key)} onChange={v => {
                let next = new Set(on);
                if (v) {
                  next.add(key);
                } else {
                  next.delete(key);
                }
                setTicked(next);
              }}><ShapeIcon type={e.type} size={16} />{e.name}</Check>
              <span className="fu-muted">in {plural(e.recs, 'recording')}</span>
            </span>
          );
        })}
      </div>
      {list.length > 0 && (
        <Btn primary small disabled={busy || !changed} onPress={save}>
          {changed ? (on.size ? `Hide ${plural(on.size, 'ticked item')}` : 'Hide none of them') : 'Tick what to hide'}
        </Btn>
      )}
      <span className="fu-muted" style={{fontSize: 14}}>Your own names are set in Settings › Map and fields.</span>
    </>
  );
}

/** The List view: the items as short cards, most linked first. */
function NodeCards({data, selected, onSelect, q, hiddenTypes}: {data: MapData; selected: string | null; onSelect: (id: string) => void; q: string; hiddenTypes: Set<string>}) {
  let needle = q.trim().toLowerCase();
  let rows = data.nodes.filter(n => !hiddenTypes.has(legendType(n)) && (!needle || n.name.toLowerCase().includes(needle)))
    .sort((a, b) => b.links - a.links || b.weight - a.weight).slice(0, 400);
  return (
    <div className={style({display: 'grid', gridTemplateColumns: 'repeat(auto-fill, minmax(260px, 1fr))', gap: 12})}>
      {rows.map(n => (
        <button key={n.id} type="button" className="fu-item fu-step" aria-current={n.id === selected} onClick={() => onSelect(n.id)}>
          <span className={style({display: 'flex', gap: 8, alignItems: 'center'})}>
            <ShapeIcon type={legendType(n)} size={18} /><span className="fu-title">{n.name}</span>
          </span>
          <span className="fu-muted">
            {TYPE_ONE[legendType(n)] || legendType(n)} · {plural(n.links, 'link')}{n.recs ? ` · in ${plural(n.recs, 'recording')}` : ''}
          </span>
        </button>
      ))}
    </div>
  );
}

interface Frequent {recordings: number; share: number; entities: {id: string; name: string; type: string; recs: number; hidden: boolean}[]; hidden_names: string[]}

function NodeList({data, selected, onSelect, q, hiddenTypes}: {data: MapData; selected: string | null; onSelect: (id: string) => void; q: string; hiddenTypes: Set<string>}) {
  let needle = q.trim().toLowerCase();
  let rows = data.nodes.filter(n => !hiddenTypes.has(legendType(n)) && (!needle || n.name.toLowerCase().includes(needle)))
    .sort((a, b) => b.links - a.links || b.weight - a.weight).slice(0, 1000);
  return (
    <table className={style({width: 'full', borderCollapse: 'collapse', font: 'body-sm'})}>
      <thead>
        <tr className={style({textAlign: 'start', color: 'neutral-subdued', font: 'ui-sm'})}>
          <th className={cell}>Name</th><th className={cell}>Type</th><th className={cell}>Connections</th><th className={cell}>Recordings</th><th className={cell}>Said</th>
        </tr>
      </thead>
      <tbody>
        {rows.map(n => {
          let t = legendType(n);
          return (
            <tr key={n.id} className={style({backgroundColor: {default: 'transparent', isOn: 'gray-100'}})({isOn: n.id === selected})}>
              <td className={cell}>
                <button type="button" onClick={() => onSelect(n.id)} className={style({font: 'body-sm', color: 'accent', backgroundColor: 'transparent', borderWidth: 0, padding: 0, cursor: 'pointer', textAlign: 'start'})}>
                  {n.name}
                </button>
              </td>
              <td className={cell}>
                <span className={style({display: 'flex', gap: 4, alignItems: 'center'})}>
                  <ShapeIcon type={t} size={16} />
                  {n.kind === 'voice' ? (n.named ? 'Person (voice)' : 'Voice, not named') : n.kind === 'speaker' ? 'Speaker' : (TYPE_LABEL[t] || t).replace(/s$/, '')}
                </span>
              </td>
              <td className={cell}>{n.links}</td>
              <td className={cell}>{n.recs || ''}</td>
              <td className={cell}>{n.mentions || ''}</td>
            </tr>
          );
        })}
      </tbody>
    </table>
  );
}

const cell = style({paddingY: 4, paddingEnd: 12, textAlign: 'start', borderBottomWidth: 1, borderStyle: 'solid', borderColor: 'gray-200', borderTopWidth: 0, borderStartWidth: 0, borderEndWidth: 0});
