// The map: the knowledge graph drawn with WebGL (three.js), in 2D or 3D, fast enough for very large graphs (one
// draw for every node, one for every link, the layout in a worker). On top of it, KnowledgeEngine's tools, ported:
// layouts (force, three trees from a breadth- or depth-first walk with its depth, direction and root, and clusters),
// walking the graph (Explore, Auto tour), selecting (click, Shift-click, box, lasso, clusters as units) and what to
// do with a selection (rename, merge, the path between two, rebuild, refine with AI, export), focus on what's
// reachable from one node, dragging and pinning, right-click menus, labels that don't collide, PNG and SVG, full
// view, and stats for nerds.
import {ReactNode, useCallback, useEffect, useMemo, useRef, useState} from 'react';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {Btn, Check, Drop, Icon, MenuButton, Pills, Spacer, Tool, Tools} from '../ui/fusion';
import {ShapeIcon} from '../components/GraphView';
import {patch, post} from '../api';
import {navigate} from '../router';
import {usePalette} from '../theme';
import {MapEngine, OverlayApi, webglAvailable} from './engine';
import type {LayoutParams} from './layout.worker';
import {
  Clustering, Direction, LOOSE_ENDS, Link, Traversal, TreeOrientation, adjacency, bfs, bfsQueue, clusterGraph,
  components, dfs, linksByPair, nextSteps, nodeRadius, pagerank, pathTo, reach, shortestPath, treePositions, undirected
} from './layout';
import type {GNode, MapData} from './data';
import {kindLabel, legendType} from './data';
import {LINK_LOOK, SHAPE_CODE, linkLookOf, typeColor as lookColor, typeLook} from './look';
import {ClusterPanel, ContextMenu, DateSpan, ExplorePanel, MenuItem as CtxItem, NerdStats, SelectionBox, TourPanel, WalkMode} from './panels';
import {downloadBlob, downloadText} from '../download';

// ------------------------------------------------------------------ looks
export const TYPE_LABEL: Record<string, string> = {
  Person: 'People', Location: 'Places', Organization: 'Organisations', Event: 'Occasions', Date: 'Dates',
  Product: 'Products', Concept: 'Ideas', Other: 'Other', Recording: 'Recordings'
};
const GROUP_SLOTS = 8;
const ACCENT = ['#3B63FB', '#5B82FF'];

type Layout = 'force' | TreeOrientation | 'clusters';
const isTree = (l: Layout): l is TreeOrientation => l === 'td' || l === 'lr' || l === 'radial';
/** "All depths": deeper than any graph here goes. */
const ALL_DEPTHS_VALUE = 1000;
const FOLLOW: [Direction, string][] = [['any', 'Any direction'], ['out', 'Outgoing only'], ['in', 'Incoming only']];
const EXPLORE_PX = 396;

type Unit = {kind: 'node'; id: string} | {kind: 'cluster'; key: string; name: string; members: string[]; rep: string};
const unitKey = (u: Unit) => (u.kind === 'node' ? u.id : u.key);
const membersOf = (u: Unit) => (u.kind === 'node' ? [u.id] : u.members);

type Mark = 'current' | 'visited' | 'queued' | 'path' | 'unvisited' | 'trail' | 'choice' | 'option';
type LinkMark = 'hop' | 'tree' | 'trail' | 'choice' | 'option';
interface Guide {centre: string; mark: (id: string) => Mark; labelled: Set<string>; link: (l: Link) => LinkMark | undefined}

function hexRgb(hex: string): [number, number, number] {
  let h = hex.replace('#', '');
  if (h.length === 3) {
    h = h.split('').map(c => c + c).join('');
  }
  let v = parseInt(h.slice(0, 6), 16);
  return [((v >> 16) & 255) / 255, ((v >> 8) & 255) / 255, (v & 255) / 255];
}

const esc = (s: string) => s.replace(/[&<>"]/g, c => ({'&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;'}[c]!));

export interface GraphMapProps {
  data: MapData;
  height: number;
  selected: string | null;
  /** The map opens on this item and what it links to, instead of on everything. */
  startAt?: string | null;
  onSelect: (id: string | null) => void;
  onOpen?: (id: string) => void;
  colorBy?: 'type' | 'group';
  /** Dim what doesn't match (name or type). */
  query?: string;
  /** Only these stay bright (what one recording contributed), or null. */
  lit?: Set<string> | null;
  hiddenTypes?: Set<string>;
  onChanged?: () => void;
  exportName?: string;
  /** Ask the API for these nodes' recordings (big maps leave them out). */
  fetchRecs?: (ids: string[]) => Promise<Record<string, number[]>>;
  /** The card round the map: the view switch first in its top row, the filters' row (and what follows its checks), what sits
   * beside the map when the map has nothing of its own there (the selected item), and the legend below. */
  view?: ReactNode;
  filters?: ReactNode;
  extraRow?: ReactNode;
  sidePanel?: ReactNode;
  legend?: ReactNode;
  /** More to export than the picture (the data in other formats). */
  exports?: [string, string][];
  onExport?: (id: string) => void;
  /** In a narrow panel: the layouts and export only, no walk, no select tools, no 3D. */
  compact?: boolean;
}

export function GraphMap(props: GraphMapProps) {
  let [gl] = useState(webglAvailable);
  if (!gl) {
    return <p className={style({font: 'body', color: 'negative'})}>This browser can’t draw the map: WebGL is off or not available.</p>;
  }
  return <MapInner {...props} />;
}

function MapInner({data, height, selected, startAt, onSelect, onOpen, colorBy = 'type', query = '', lit = null, hiddenTypes, onChanged,
  exportName = 'graph', fetchRecs, view, filters, extraRow, sidePanel, legend, exports, onExport, compact = false}: GraphMapProps) {
  let pal = usePalette();
  let box = useRef<HTMLDivElement>(null);
  let wrap = useRef<HTMLDivElement>(null);
  let eng = useRef<MapEngine | null>(null);
  let [dims, setDims] = useState<2 | 3>(2);
  let [layout, setLayout] = useState<Layout>('force');
  let [traversal, setTraversal] = useState<Traversal>('bfs');
  let [maxDepth, setMaxDepth] = useState(3);
  let [direction, setDirection] = useState<Direction>('any');
  let [rootId, setRootId] = useState<string | null>(null);
  let [crossLinks, setCrossLinks] = useState(false);
  let [walkOpen, setWalkOpen] = useState(false);
  let [walkMode, setWalkMode] = useState<WalkMode>('explore');
  let [walkStep, setWalkStep] = useState(0);
  let [playing, setPlaying] = useState(false);
  let [speed, setSpeed] = useState(1200);
  let [follow, setFollow] = useState(true);
  let [trail, setTrail] = useState<string[]>([]);
  let [selection, setSelection] = useState<Unit[]>([]);
  let [tool, setTool] = useState<'pointer' | 'add' | 'box' | 'lasso'>('pointer');
  let selectMode = tool === 'box' || tool === 'lasso';
  let [focusId, setFocusId] = useState<string | null>(null);
  let [labels, setLabels] = useState(true);
  let [paused, setPaused] = useState(false);
  let [nerd, setNerd] = useState(false);
  let [full, setFull] = useState(false);
  let [menu, setMenu] = useState<{x: number; y: number; id: string | null} | null>(null);
  let [hover, setHover] = useState<{id: string; x: number; y: number} | null>(null);
  let [linkTip, setLinkTip] = useState<{l: Link; x: number; y: number} | null>(null);
  let [activeClusterKey, setActiveClusterKey] = useState<string | null>(null);
  let [pathSel, setPathSel] = useState<{nodes: string[]; links: Set<string>} | null>(null);
  let [renaming, setRenaming] = useState<{id: string; value: string} | null>(null);
  let [busy, setBusy] = useState(false);
  let [recs, setRecs] = useState<Record<string, number[]>>({});
  let [, setTick] = useState(0);
  let pinnedIds = useRef(new Set<string>());
  let halos = useRef<{id: number; x: number; y: number; r: number}[]>([]);

  // ---------------------------------------------------------------- what's drawn
  let base = useMemo(() => {
    let nodes = hiddenTypes?.size ? data.nodes.filter(n => !hiddenTypes.has(n.kind === 'recording' ? 'Recording' : n.kind === 'voice' || n.kind === 'speaker' ? 'Person' : n.type)) : data.nodes;
    let ids = new Set(nodes.map(n => n.id));
    let links: Link[] = data.edges.filter(e => ids.has(e.source) && ids.has(e.target));
    if (focusId && ids.has(focusId)) {
      let keep = new Set([...reach(focusId, adjacency(links, 'out', () => 0)), ...reach(focusId, adjacency(links, 'in', () => 0))]);
      nodes = nodes.filter(n => keep.has(n.id));
      links = links.filter(l => keep.has(l.source) && keep.has(l.target));
    }
    let index = new Map(nodes.map((n, i) => [n.id, i]));
    let degree = new Float32Array(nodes.length);
    for (let l of links) {
      degree[index.get(l.source)!]++;
      degree[index.get(l.target)!]++;
    }
    return {nodes, links, index, degree};
  }, [data, hiddenTypes, focusId]);
  let nodeById = useMemo(() => new Map(base.nodes.map(n => [n.id, n])), [base]);
  let nameOf = useCallback((id: string) => nodeById.get(id)?.name ?? id, [nodeById]);
  let typeOf = useCallback((id: string) => {
    let n = nodeById.get(id);
    return n ? kindLabel(n, t => TYPE_LABEL[t] || t) : '';
  }, [nodeById]);
  let degreeOf = useCallback((id: string) => base.degree[base.index.get(id) ?? -1] ?? 0, [base]);
  let recIdsOf = useCallback((id: string) => nodeById.get(id)?.rec_ids ?? recs[id], [nodeById, recs]);

  // the engine: made once, fed whenever what's drawn changes (positions carried over by id)
  useEffect(() => {
    if (!box.current) {
      return;
    }
    let e = new MapEngine(box.current, pal.dark);
    eng.current = e;
    return () => {
      e.destroy();
      eng.current = null;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  useEffect(() => eng.current?.setDark(pal.dark), [pal.dark]);
  // in the page the wheel scrolls it (Ctrl/⌘ + wheel or a pinch zooms the map); full screen, the wheel zooms
  let [zoomHint, setZoomHint] = useState(false);
  useEffect(() => {
    let e = eng.current;
    if (!e) {
      return;
    }
    e.wheelNeedsKey = !full;
    let t = 0;
    e.events.wheelHint = () => {
      setZoomHint(true);
      clearTimeout(t);
      t = window.setTimeout(() => setZoomHint(false), 1400);
    };
    return () => clearTimeout(t);
  }, [full]);
  let prevIds = useRef<string[]>([]);
  let weights = useMemo(() => Float32Array.from(base.links.map(l => l.weight || 1)), [base]);
  useEffect(() => {
    let e = eng.current;
    if (!e) {
      return;
    }
    let n = base.nodes.length;
    let keep = new Float32Array(n * 3).fill(NaN);
    let old = new Map(prevIds.current.map((id, i) => [id, i]));
    for (let i = 0; i < n; i++) {
      let j = old.get(base.nodes[i].id);
      if (j !== undefined && j * 3 + 2 < e.pos.length) {
        keep[i * 3] = e.pos[j * 3];
        keep[i * 3 + 1] = e.pos[j * 3 + 1];
        keep[i * 3 + 2] = e.pos[j * 3 + 2];
      }
    }
    prevIds.current = base.nodes.map(x => x.id);
    let links = new Int32Array(base.links.length * 2);
    base.links.forEach((l, j) => {
      links[j * 2] = base.index.get(l.source)!;
      links[j * 2 + 1] = base.index.get(l.target)!;
    });
    let radii = Float32Array.from(base.nodes.map((_, i) => nodeRadius(base.degree[i])));
    let pinned = new Map<number, [number, number, number]>();
    for (let id of pinnedIds.current) {
      let i = base.index.get(id);
      if (i !== undefined && !Number.isNaN(keep[i * 3])) {
        pinned.set(i, [keep[i * 3], keep[i * 3 + 1], keep[i * 3 + 2]]);
      }
    }
    let carried = keep.some(v => !Number.isNaN(v));
    e.moved = carried && e.moved;
    let start = startAt ? base.index.get(startAt) : undefined;
    e.home = start === undefined ? null : [start, ...base.links.flatMap(l => (l.source === startAt ? [base.index.get(l.target)!] : l.target === startAt ? [base.index.get(l.source)!] : []))];
    e.setData(n, links, weights, radii, keep, pinned, layoutParams(), carried ? 0.4 : 1);
    if (focusId) {
      setTimeout(() => e.fit(undefined, 500), 600);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [base]);
  useEffect(() => {
    let e = eng.current;
    if (!e) {
      return;
    }
    e.events.dragEnd = i => {
      let id = base.nodes[i]?.id;
      if (id) {
        pinnedIds.current.add(id);
      }
    };
  });

  // ---------------------------------------------------------------- walking: tree layouts and the tour
  let touring = walkOpen && walkMode === 'tour';
  let exploring = walkOpen && walkMode === 'explore';
  let needsWalk = isTree(layout) || touring;
  let bestLinked = useMemo(() => {
    let best: GNode | null = null;
    let bd = -1;
    for (let n of base.nodes) {
      let d = degreeOf(n.id);
      if (n.kind !== 'recording' && d > bd) {
        best = n;
        bd = d;
      }
    }
    return best?.id ?? base.nodes[0]?.id ?? null;
  }, [base, degreeOf]);
  let effectiveRoot = needsWalk ? (rootId && nodeById.has(rootId) ? rootId : bestLinked) : null;
  let walk = useMemo(() => {
    if (!effectiveRoot) {
      return null;
    }
    let order = (a: string, b: string) => degreeOf(b) - degreeOf(a) || nameOf(a).localeCompare(nameOf(b));
    let adj = adjacency(base.links, direction, order);
    return traversal === 'bfs' ? bfs(effectiveRoot, adj, maxDepth) : dfs(effectiveRoot, adj, maxDepth);
  }, [effectiveRoot, base, direction, traversal, maxDepth, degreeOf, nameOf]);
  useEffect(() => {
    setWalkStep(0);
    setPlaying(false);
  }, [effectiveRoot, traversal, direction, maxDepth]);
  let treeLinks = useMemo(() => (isTree(layout) && walk ? new Set(walk.steps.map(s => s.link).filter((l): l is Link => !!l)) : null), [layout, walk]);

  // tree layouts: every node the walk reached eased to its place and held; the rest hidden
  useEffect(() => {
    let e = eng.current;
    if (!e || !base.nodes.length) {
      return;
    }
    if (!isTree(layout) || !walk) {
      e.release();
      return;
    }
    let target = treePositions(walk, layout, id => nodeRadius(degreeOf(id)));
    let arr = new Float32Array(base.nodes.length * 3).fill(NaN);
    for (let [id, p] of target) {
      let i = base.index.get(id);
      if (i !== undefined) {
        arr[i * 3] = p.x;
        arr[i * 3 + 1] = p.y;
        arr[i * 3 + 2] = 0;
      }
    }
    e.holdAt(arr, 700, () => {
      if (!follow || !walkOpen) {
        e.fit([...walk.order.keys()].map(id => base.index.get(id)!).filter(i => i !== undefined), 400);
      }
    });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [layout, walk, base]);

  // ---------------------------------------------------------------- clusters
  let clustering: Clustering | null = useMemo(() => {
    if (layout !== 'clusters') {
      return null;
    }
    return clusterGraph(base.nodes.map(n => ({id: n.id, name: n.name, type: n.type, kind: n.kind, degree: degreeOf(n.id), rec_ids: recIdsOf(n.id)})), base.links);
  }, [layout, base, degreeOf, recIdsOf]);
  let activeCluster = clustering?.clusters.find(c => c.members[0] === activeClusterKey)?.id ?? null;
  let pickCluster = (id: number | null) => setActiveClusterKey(clustering?.clusters.find(c => c.id === id)?.members[0] ?? null);
  let layoutParams = (): LayoutParams => {
    if (!clustering) {
      return {};
    }
    let n = base.nodes.length;
    let cc = new Float32Array(n * 2).fill(NaN);
    let of = new Int32Array(n).fill(-1);
    for (let i = 0; i < n; i++) {
      let c = clustering.of.get(base.nodes[i].id) ?? LOOSE_ENDS;
      let ctr = clustering.centers.get(c);
      of[i] = c;
      if (ctr) {
        cc[i * 2] = ctr.x;
        cc[i * 2 + 1] = ctr.y;
      }
    }
    return {clusterCenters: cc, clusterOf: of, clusterPull: 0.2};
  };
  useEffect(() => {
    let e = eng.current;
    if (!e || isTree(layout)) {
      return;
    }
    if (clustering) {
      e.setParams(layoutParams(), [], 0.8);
    } else {
      e.setParams({}, ['clusterCenters', 'clusterOf', 'clusterPull'], 0.3);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [clustering]);

  // ---------------------------------------------------------------- 2D / 3D, pause
  useEffect(() => {
    let e = eng.current;
    if (e) {
      e.setDims(dims, weights, layoutParams());
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [dims]);
  useEffect(() => {
    if (paused) {
      eng.current?.pause();
    } else {
      eng.current?.resume();
    }
  }, [paused]);

  // ---------------------------------------------------------------- Explore
  let pairs = useMemo(() => {
    if (!exploring) {
      return null;
    }
    if (!isTree(layout) || !walk) {
      return linksByPair(base.links);
    }
    return linksByPair(base.links.filter(l => walk.order.has(l.source) && walk.order.has(l.target)));
  }, [exploring, layout, base, walk]);
  let liveTrail = useMemo(() => trail.filter(id => nodeById.has(id)), [trail, nodeById]);
  useEffect(() => {
    if (!exploring || liveTrail.length === trail.length) {
      return;
    }
    setTrail(liveTrail.length ? liveTrail : bestLinked ? [bestLinked] : []);
  }, [exploring, liveTrail, trail.length, bestLinked]);
  let explore = useMemo(() => {
    if (!exploring || !pairs || !liveTrail.length) {
      return null;
    }
    let current = liveTrail[liveTrail.length - 1];
    let {choices, more} = nextSteps(current, pairs, recIdsOf, nameOf, new Set(liveTrail));
    return {current, choices, more, allOnTrail: !choices.length && !more.length && (pairs.get(current)?.size ?? 0) > 0};
  }, [exploring, pairs, liveTrail, recIdsOf, nameOf]);
  // a big map leaves recordings out: ask for the current one's and its neighbours' when walking
  useEffect(() => {
    if (!explore || data.has_recs || !fetchRecs) {
      return;
    }
    let want = [explore.current, ...(pairs?.get(explore.current)?.keys() ?? [])].filter(id => !recs[id]).slice(0, 200);
    if (want.length) {
      fetchRecs(want).then(r => setRecs(old => ({...old, ...r}))).catch(() => {});
    }
  }, [explore?.current]); // eslint-disable-line react-hooks/exhaustive-deps

  // ---------------------------------------------------------------- marks
  let walkView = useMemo(() => {
    if (!touring || !walk) {
      return null;
    }
    let k = Math.min(walkStep, walk.steps.length - 1);
    let current = walk.steps[k];
    let marked = new Set((walk.kind === 'bfs' ? bfsQueue(walk, k) : pathTo(walk, current.id)).map(s => s.id));
    let childStep = new Map(walk.steps.flatMap((s, i) => (s.link ? [[s.link, i] as const] : [])));
    return {k, current, marked, childStep};
  }, [touring, walk, walkStep]);
  let guide = useMemo((): Guide | null => {
    if (walkView && walk) {
      let {k, current, marked, childStep} = walkView;
      return {
        centre: current.id,
        mark: id => {
          let i = walk.order.get(id);
          if (i === undefined) {
            return 'unvisited';
          }
          if (i === k) {
            return 'current';
          }
          if (marked.has(id)) {
            return walk.kind === 'bfs' ? 'queued' : 'path';
          }
          return i < k ? 'visited' : 'unvisited';
        },
        labelled: new Set([current.id, ...(current.parent ? [current.parent] : [])]),
        link: l => (l === current.link ? 'hop' : (childStep.get(l) ?? Infinity) <= k ? 'tree' : undefined)
      };
    }
    if (explore && pairs) {
      let {current, choices, more} = explore;
      let marks = new Map<string, Mark>();
      let links = new Map<Link, LinkMark>();
      for (let s of more) {
        marks.set(s.id, 'option');
        s.links.forEach(l => links.set(l, 'option'));
      }
      for (let s of choices) {
        marks.set(s.id, 'choice');
        s.links.forEach(l => links.set(l, 'choice'));
      }
      liveTrail.forEach((id, i) => {
        marks.set(id, 'trail');
        if (i > 0) {
          for (let l of pairs.get(liveTrail[i - 1])?.get(id) ?? []) {
            links.set(l, i === liveTrail.length - 1 ? 'hop' : 'trail');
          }
        }
      });
      marks.set(current, 'current');
      return {centre: current, mark: id => marks.get(id) ?? 'unvisited', labelled: new Set([...liveTrail, ...choices.map(s => s.id)]), link: l => links.get(l)};
    }
    return null;
  }, [walkView, walk, explore, pairs, liveTrail]);

  // follow the walk
  useEffect(() => {
    let e = eng.current;
    if (!guide || !follow || !e) {
      return;
    }
    let i = base.index.get(guide.centre);
    if (i !== undefined) {
      setTimeout(() => e.centerOn(i!, 400, exploring && (box.current?.clientWidth ?? 0) > EXPLORE_PX * 1.8 ? EXPLORE_PX / 2 : 0), isTree(layout) ? 720 : 0);
    }
  }, [guide?.centre, follow]); // eslint-disable-line react-hooks/exhaustive-deps

  let selectedSet = useMemo(() => new Set(selection.flatMap(membersOf)), [selection]);
  // a selected node: it and its neighbours stay bright (not its whole connected part, which dims nothing)
  let near = useMemo(() => {
    if (!selected || !nodeById.has(selected) || guide) {
      return null;
    }
    let s = new Set([selected]);
    for (let l of base.links) {
      if (l.source === selected) {
        s.add(l.target);
      } else if (l.target === selected) {
        s.add(l.source);
      }
    }
    return s;
  }, [selected, base, nodeById, guide]);
  let q = query.trim().toLowerCase();

  // colours
  let typeColor = useCallback((n: GNode) => lookColor(legendType(n), pal.dark), [pal]);
  let groupSlot = useMemo(() => {
    let sizes = new Map<number, number>();
    for (let n of base.nodes) {
      if (n.group != null) {
        sizes.set(n.group, (sizes.get(n.group) || 0) + 1);
      }
    }
    return new Map([...sizes.entries()].sort((a, b) => b[1] - a[1]).slice(0, GROUP_SLOTS).map(([g], i) => [g, i]));
  }, [base]);
  let clusterColor = useCallback((id: number) => (id === LOOSE_ENDS ? (pal.dark ? '#6d6d6d' : '#a8a8a8') : pal.slot(id < GROUP_SLOTS ? id : -1)), [pal]);
  let baseColor = useCallback((n: GNode) => {
    // groups are the grey halos round their members; each member keeps its type's colour (saved groups colour them)
    if (colorBy === 'group' && n.kind !== 'recording') {
      return pal.slot(n.group != null ? groupSlot.get(n.group) ?? -1 : -1);
    }
    return typeColor(n);
  }, [colorBy, groupSlot, typeColor, pal]);
  let isLit = useCallback((n: GNode) => (!near || near.has(n.id)) && (!lit || lit.has(n.id))
    && (!q || n.name.toLowerCase().includes(q) || n.type.toLowerCase().includes(q))
    && (activeCluster === null || clustering?.of.get(n.id) === activeCluster)
    && (!pathSel || pathSel.nodes.includes(n.id)), [near, lit, q, activeCluster, clustering, pathSel]);
  let reachedByTree = useCallback((id: string) => !isTree(layout) || !walk || walk.order.has(id), [layout, walk]);

  // node styles into the engine
  useEffect(() => {
    let e = eng.current;
    let n = base.nodes.length;
    if (!e || e.n !== n) {
      return;
    }
    let colors = new Float32Array(n * 3);
    let alphas = new Float32Array(n);
    let sizes = new Float32Array(n);
    let shapes = new Float32Array(n);
    let ghost = pal.dark ? 0.16 : 0.13;
    let queued = hexRgb('#f2a600');
    for (let i = 0; i < n; i++) {
      let node = base.nodes[i];
      let [r, g, b] = hexRgb(baseColor(node));
      let a = 1;
      let w = guide?.mark(node.id);
      if (!reachedByTree(node.id)) {
        a = 0;
      } else if (w === 'queued') {
        [r, g, b] = queued;
      } else if (w === 'unvisited') {
        a = ghost;
      } else if (!w || w === 'visited' || w === 'path') {
        a = isLit(node) ? 1 : ghost;
      }
      colors[i * 3] = r;
      colors[i * 3 + 1] = g;
      colors[i * 3 + 2] = b;
      alphas[i] = a;
      sizes[i] = nodeRadius(base.degree[i]);
      shapes[i] = node.kind === 'voice' ? (node.named ? 9 : 10) : node.kind === 'speaker' ? 10 : SHAPE_CODE[typeLook(legendType(node)).shape];
    }
    e.setNodeStyle(colors, alphas, sizes, shapes);
    e.pickable = i => alphas[i] > 0.05 || !!guide;
    // links
    let m = base.links.length;
    let rgba = new Float32Array(m * 4);
    let looks = new Float32Array(m * 2);
    let accent = hexRgb(ACCENT[pal.dark ? 1 : 0]);
    let amber = hexRgb('#f2a600');
    let lineColor = Object.fromEntries(Object.entries(LINK_LOOK).map(([k, v]) => [k, hexRgb(v.color[pal.dark ? 1 : 0])]));
    let big = m > 20000;
    for (let j = 0; j < m; j++) {
      let l = base.links[j];
      let look = LINK_LOOK[linkLookOf(l.kind, l.label)];
      looks[j * 2] = big ? Math.min(look.width, 1.4) : look.width;
      looks[j * 2 + 1] = look.pattern;
      let c = lineColor[linkLookOf(l.kind, l.label)];
      let a = big ? 0.22 : look.pattern === 2 ? 0.9 : 0.75;
      let sa = base.nodes[base.index.get(l.source)!];
      let ta = base.nodes[base.index.get(l.target)!];
      if (treeLinks && !treeLinks.has(l) && !(crossLinks && reachedByTree(l.source) && reachedByTree(l.target))) {
        a = 0;
      } else if (guide) {
        let mk = guide.link(l);
        if (mk === 'hop') {
          c = accent;
          a = 1;
        } else if (mk === 'tree' || mk === 'trail') {
          c = accent;
          a = 0.6;
        } else if (mk === 'choice') {
          c = amber;
          a = 0.8;
        } else if (mk === 'option') {
          a = 0.4;
        } else {
          a = 0.05;
        }
      } else if (pathSel) {
        if (pathSel.links.has(l.id)) {
          c = accent;
          a = 1;
        } else {
          a = 0.04;
        }
      } else if (!(isLit(sa) && isLit(ta))) {
        a = 0.04;
      } else if (near && (l.source === selected || l.target === selected)) {
        c = accent;
        a = 0.9;
      }
      rgba[j * 4] = c[0];
      rgba[j * 4 + 1] = c[1];
      rgba[j * 4 + 2] = c[2];
      rgba[j * 4 + 3] = a;
    }
    e.setLinkStyle(rgba, looks);
  }, [base, baseColor, guide, isLit, reachedByTree, treeLinks, crossLinks, pathSel, near, selected, pal]);

  // ---------------------------------------------------------------- what's drawn over the map
  let overlayState = useRef<any>({});
  overlayState.current = {base, guide, selected, selectedSet, labels, layout, walk, clustering, activeCluster, clusterColor, pal,
    isLit, reachedByTree, treeLinks, pathSel, focusId, hover: hover?.id ?? null, near};
  useEffect(() => {
    let e = eng.current;
    if (!e) {
      return;
    }
    e.drawOverlay = (o: OverlayApi) => drawOverlay(o, overlayState.current, e!, halos);
    e.redraw();
  });

  // ---------------------------------------------------------------- events
  let toggleUnits = useCallback((units: Unit[], additive: boolean) => setSelection(prev => {
    if (!additive) {
      return units;
    }
    let keys = new Set(prev.map(unitKey));
    let adding = units.filter(u => !keys.has(unitKey(u)));
    if (units.length === 1 && !adding.length) {
      return prev.filter(u => unitKey(u) !== unitKey(units[0]));
    }
    return [...prev, ...adding];
  }), []);
  useEffect(() => {
    setSelection(prev => {
      let next = prev.filter(u => nodeById.has(u.kind === 'node' ? u.id : u.rep));
      return next.length === prev.length ? prev : next;
    });
    setPathSel(p => (p && p.nodes.every(id => nodeById.has(id)) ? p : null));
  }, [nodeById]);
  let clusterUnit = (id: number): Unit | null => {
    let c = clustering?.clusters.find(x => x.id === id);
    if (!c) {
      return null;
    }
    let rep = c.members.find(m => nodeById.get(m)?.kind !== 'recording') ?? c.members[0];
    return {kind: 'cluster', key: `cluster:${c.members[0]}`, name: c.name, members: c.members, rep};
  };
  useEffect(() => {
    let e = eng.current;
    if (!e) {
      return;
    }
    e.events.click = (i, ev) => {
      setMenu(null);
      let additive = tool === 'add' || ev.shiftKey || ev.metaKey || ev.ctrlKey;
      if (i === null) {
        if (!additive) {
          onSelect(null);
          setSelection([]);
          setPathSel(null);
        }
        if (clustering) {
          let r = box.current!.getBoundingClientRect();
          let x = ev.clientX - r.left;
          let y = ev.clientY - r.top;
          let hit = halos.current.filter(h => Math.hypot(h.x - x, h.y - y) <= h.r).sort((a, b) => a.r - b.r)[0];
          let unit = hit ? clusterUnit(hit.id) : null;
          if (unit) {
            toggleUnits([unit], additive);
          }
          if (!additive) {
            pickCluster(hit ? hit.id : null);
          }
        }
        return;
      }
      let id = base.nodes[i]?.id;
      if (!id) {
        return;
      }
      toggleUnits([{kind: 'node', id}], additive);
      if (additive) {
        return;
      }
      onSelect(id);
      let mk = guide?.mark(id);
      if (exploring && (mk === 'choice' || mk === 'option')) {
        setTrail([...liveTrail, id]);
      }
      let k = walk?.order.get(id);
      if (touring && k !== undefined) {
        setPlaying(false);
        setWalkStep(k);
      }
    };
    e.events.context = (i, x, y) => setMenu({x, y, id: i === null ? null : base.nodes[i]?.id ?? null});
    e.events.hover = (i, x, y) => setHover(i === null ? null : {id: base.nodes[i]?.id, x, y});
    e.events.linkHover = (j, x, y) => setLinkTip(j === null ? null : {l: base.links[j], x, y});
    e.events.tick = () => nerd && setTick(t => (t + 1) % 1000000);
  });

  // ---------------------------------------------------------------- actions
  let openWalk = (start?: string) => {
    let explicit = start ?? (selected && nodeById.has(selected) ? selected : null);
    let from = explicit ?? (rootId && nodeById.has(rootId) ? rootId : bestLinked);
    if (!from) {
      return;
    }
    setTrail([from]);
    if (explicit) {
      setRootId(explicit);
    }
    setWalkStep(0);
    setWalkOpen(true);
  };
  let switchMode = (m: WalkMode) => {
    if (m === walkMode) {
      return;
    }
    if (m === 'tour' && explore) {
      setRootId(explore.current);
    }
    if (m === 'explore' && walkView && walkView.current.id !== liveTrail[liveTrail.length - 1]) {
      setTrail([walkView.current.id]);
    }
    setPlaying(false);
    setWalkStep(0);
    setWalkMode(m);
  };
  let closeWalk = useCallback(() => {
    setWalkOpen(false);
    setPlaying(false);
  }, []);
  let fit = () => eng.current?.fit(undefined, 500);
  useEffect(() => {
    let onKey = (ev: KeyboardEvent) => {
      if (ev.key === 'Escape') {
        if (menu) {
          setMenu(null);
        } else if (full) {
          setFull(false);
        } else if (selectMode) {
          setTool('pointer');
        }
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [menu, full, selectMode]);
  useEffect(() => {
    setTimeout(() => eng.current?.fit(undefined, 300), 60);
  }, [full]);

  let reps = selection.map(u => nodeById.get(u.kind === 'node' ? u.id : u.rep)).filter((n): n is GNode => !!n);
  let members = [...new Set(selection.flatMap(membersOf))].map(id => nodeById.get(id)).filter((n): n is GNode => !!n);
  let clustersSelected = selection.filter(u => u.kind === 'cluster').length;
  let mergeBlock = (() => {
    if (reps.length < 2) {
      return 'Select two or more to merge';
    }
    if (clustersSelected) {
      return 'A cluster has no stored name: merge the people and things in it instead';
    }
    if (reps.some(n => n.kind !== 'entity')) {
      return 'Only names and things merge here (voices merge on the People page; recordings don’t)';
    }
    let types = [...new Set(reps.map(n => n.type))];
    if (types.length > 1) {
      return `All must be the same type (picked: ${types.join(', ')})`;
    }
    return null;
  })();
  let run = async (fn: () => Promise<void>) => {
    setBusy(true);
    try {
      await fn();
    } catch (err: any) {
      ToastQueue.negative(err.message || String(err));
    } finally {
      setBusy(false);
    }
  };
  let recordingsBehind = async (): Promise<number[]> => {
    let ids = members.map(n => n.id);
    let missing = ids.filter(id => !recIdsOf(id));
    let got: Record<string, number[]> = {};
    if (missing.length && fetchRecs) {
      got = await fetchRecs(missing);
      setRecs(o => ({...o, ...got}));
    }
    return [...new Set(ids.flatMap(id => recIdsOf(id) ?? got[id] ?? []))];
  };
  let rename = (id: string, name: string) => run(async () => {
    let n = nodeById.get(id);
    if (!n || !name.trim() || name.trim() === n.name) {
      setRenaming(null);
      return;
    }
    if (n.kind === 'entity' && n.entity_id) {
      await patch(`/api/graph/entities/${n.entity_id}`, {name: name.trim()});
    } else if (n.kind === 'voice') {
      await post(`/api/voices/${encodeURIComponent(n.name)}/rename`, {to: name.trim()});
    } else {
      throw new Error('That one can’t be renamed here');
    }
    setRenaming(null);
    ToastQueue.positive(`Renamed “${n.name}” to “${name.trim()}”; the old name stays as another name for it`, {timeout: 5000});
    onChanged?.();
  });
  let merge = () => run(async () => {
    if (mergeBlock) {
      return;
    }
    let keep = [...reps].sort((a, b) => (b.mentions ?? 0) - (a.mentions ?? 0))[0];
    if (!window.confirm(`Merge ${reps.length} (${reps.map(n => n.name).join(', ')}) into “${keep.name}”? What’s said about each moves to it and the other names stay as names for it. Changes to undo can take it back.`)) {
      return;
    }
    await post('/api/graph/merge', {keep: keep.entity_id, ids: reps.filter(n => n !== keep).map(n => n.entity_id)});
    ToastQueue.positive(`Merged into “${keep.name}”`, {timeout: 4000});
    setSelection([]);
    onChanged?.();
  });
  let rebuild = (refine: boolean) => run(async () => {
    let ids = await recordingsBehind();
    if (!ids.length) {
      throw new Error('No recordings behind what’s selected');
    }
    await post(refine ? '/api/graph/refine' : '/api/graph/build', {ids});
    ToastQueue.info(`${refine ? 'Refining with AI' : 'Building again'}: ${ids.length} recording${ids.length === 1 ? '' : 's'} (Jobs shows how it goes)`, {timeout: 5000});
  });
  let exportZip = () => run(async () => {
    let res = await fetch('/api/graph/export-selection', {method: 'POST', credentials: 'same-origin', headers: {'Content-Type': 'application/json', 'X-Fusion': '1', 'X-Pytts': '1'},
      body: JSON.stringify({nodes: members.map(n => n.id)})});
    if (!res.ok) {
      throw new Error((await res.json().catch(() => null))?.error || `Export failed (HTTP ${res.status})`);
    }
    let blob = await res.blob();
    let name = /filename="([^"]+)"/.exec(res.headers.get('Content-Disposition') || '')?.[1] || 'fusion-graph-selection.zip';
    await downloadBlob(blob, name);
  });
  let showPath = (a: string, b: string) => {
    let p = shortestPath(base.links, a, b);
    if (!p) {
      ToastQueue.info(`No chain of links joins ${nameOf(a)} and ${nameOf(b)} on this map`, {timeout: 4000});
      return;
    }
    setPathSel({nodes: p.nodes, links: new Set(p.links.map(l => l.id))});
    eng.current?.fit(p.nodes.map(id => base.index.get(id)!), 500);
    ToastQueue.info(`${p.links.length} step${p.links.length === 1 ? '' : 's'}: ${p.nodes.map(nameOf).join(' › ')}`, {timeout: 8000});
  };
  let exportPng = () => {
    let url = eng.current?.toPNG(pal.ink.surface);
    if (url) {
      fetch(url).then(r => r.blob()).then(b => downloadBlob(b, `${exportName}.png`));  // (a data: URL)
    }
  };
  let exportSvg = () => {
    let e = eng.current;
    if (!e || !e.n) {
      return;
    }
    let s = e.screenPositions();
    let parts: string[] = [];
    let w = box.current!.clientWidth;
    let h = box.current!.clientHeight;
    for (let j = 0; j < base.links.length; j++) {
      let a = base.index.get(base.links[j].source)! * 3;
      let b = base.index.get(base.links[j].target)! * 3;
      if (s[a + 2] && s[b + 2]) {
        parts.push(`<line x1="${s[a].toFixed(1)}" y1="${s[a + 1].toFixed(1)}" x2="${s[b].toFixed(1)}" y2="${s[b + 1].toFixed(1)}" stroke="${pal.ink.axis}" stroke-width="0.6"/>`);
      }
    }
    for (let i = 0; i < base.nodes.length; i++) {
      if (!s[i * 3 + 2] || !reachedByTree(base.nodes[i].id)) {
        continue;
      }
      let r = e.screenRadius(i);
      let n = base.nodes[i];
      parts.push(`<g transform="translate(${s[i * 3].toFixed(1)},${s[i * 3 + 1].toFixed(1)})"><circle r="${r.toFixed(1)}" fill="${baseColor(n)}"/>` +
        (labels && (degreeOf(n.id) * e.scale * e.scale >= 6 || i < 60) ? `<text x="${(r + 2).toFixed(1)}" y="3" font-size="9" font-family="sans-serif" fill="${pal.ink.primary}">${esc(n.name)}</text>` : '') + '</g>');
    }
    let svg = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${w} ${h}" width="${w}" height="${h}"><rect width="${w}" height="${h}" fill="${pal.ink.surface}"/>${parts.join('')}</svg>`;
    downloadText(svg, `${exportName}.svg`, 'image/svg+xml');
  };

  // ---------------------------------------------------------------- the menu for a node or the background
  let menuItems = (): CtxItem[] => {
    if (!menu) {
      return [];
    }
    if (!menu.id) {
      return [
        {label: nerd ? 'Hide stats for nerds' : 'Stats for nerds', onPress: () => setNerd(v => !v)},
        {label: 'Fit to view', onPress: fit},
        {label: 'Unpin everything', onPress: () => {
          pinnedIds.current.clear();
          eng.current?.unpin('all');
        }, disabled: !pinnedIds.current.size},
        {label: paused ? 'Resume the layout' : 'Freeze the layout', onPress: () => setPaused(p => !p)},
        {label: 'Shake the layout up', onPress: () => eng.current?.reheat(0.9)}
      ];
    }
    let id = menu.id;
    let other = selected && selected !== id && nodeById.has(selected) ? selected : null;
    let items: CtxItem[] = [
      {label: 'Walk from here', onPress: () => openWalk(id)},
      {label: 'Use as tree root', onPress: () => setRootId(id)},
      {label: 'Start from here (only what it reaches)', onPress: () => setFocusId(id)}
    ];
    if (other) {
      items.push({label: `Path from ${nameOf(other)}`, onPress: () => showPath(other!, id)});
    }
    items.push({label: selectedSet.has(id) ? 'Take out of the selection' : 'Add to the selection', onPress: () => toggleUnits([{kind: 'node', id}], true)});
    if (onOpen && nodeById.get(id)?.kind !== 'speaker') {
      items.push({label: 'Open its page', onPress: () => onOpen(id)});
    }
    items.push({label: 'Ask about it', onPress: () => navigate(`/chats?q=${encodeURIComponent(`Tell me about ${nameOf(id)}: who or what it is, what is said about it, and how it connects to others.`)}`)});
    if (pinnedIds.current.has(id)) {
      items.push({label: 'Unpin', onPress: () => {
        pinnedIds.current.delete(id);
        eng.current?.unpin(base.index.get(id)!);
      }});
    }
    return items;
  };

  // ---------------------------------------------------------------- stats for nerds
  // what holds the map together, worked out once per map (not on every refresh of the numbers)
  let nerdGraph = useMemo(() => {
    if (!nerd || !base.nodes.length) {
      return null;
    }
    let ids = base.nodes.map(x => x.id);
    let comps = base.links.length <= 2000000 ? components(ids, base.links) : null;
    let top = base.links.length <= 600000 ? [...pagerank(ids, base.links, 0.85, 30).entries()].reduce((a, b) => (b[1] > a[1] ? b : a)) : null;
    return {comps, top};
  }, [nerd, base]);
  let nerdRows = (): [string, React.ReactNode][] => {
    let e = eng.current;
    if (!e) {
      return [];
    }
    let comps = nerdGraph?.comps ?? null;
    let n = base.nodes.length;
    let m = base.links.length;
    let top = nerdGraph?.top ?? null;
    return [
      ['renderer', `WebGL · ${dims}D`],
      ['nodes / links', `${n.toLocaleString()} / ${m.toLocaleString()}`],
      ...(e.linksDrawn < m ? [['links drawn', `${e.linksDrawn.toLocaleString()} while it moves (all when it stops)`] as [string, string]] : []),
      ['of all in view', `${data.nodes.length.toLocaleString()} / ${data.edges.length.toLocaleString()}`],
      ['density', n > 1 ? (2 * m / (n * (n - 1))).toFixed(5) : '0'],
      ['average links', n ? (2 * m / n).toFixed(2) : '0'],
      ['components', comps ? `${comps.length} (largest ${comps[0]?.length ?? 0})` : 'many'],
      ['most central', top ? `${nameOf(top[0])} (PageRank ${(top[1] * 100).toFixed(2)}%)` : '–'],
      ['clusters', clustering ? `${clustering.clusters.length} · modularity ${clustering.modularity.toFixed(3)}` : '–'],
      ['layout', e.holding ? 'held (tree)' : paused ? 'frozen' : e.settled ? 'settled' : `running · alpha ${e.alpha.toFixed(3)}`],
      ['ticks', e.ticks.toLocaleString()],
      ['drawing', e.stats.fps ? `${e.stats.fps} frames a second · ${e.stats.frameMs.toFixed(1)} ms each` : `idle (draws when something moves) · ${e.stats.frameMs.toFixed(1)} ms a frame`],
      ['zoom', e.scale.toFixed(3)],
      ['pinned', String(pinnedIds.current.size)]
    ];
  };
  useEffect(() => {
    if (!nerd) {
      return;
    }
    let t = setInterval(() => setTick(x => (x + 1) % 1000000), 500);
    return () => clearInterval(t);
  }, [nerd]);

  // ---------------------------------------------------------------- the page
  let hn = hover ? nodeById.get(hover.id) : null;
  let rootName = walk ? nameOf(walk.steps[0].id) : '';
  let iconOf = useCallback((id: string) => {
    let n = nodeById.get(id);
    return n ? <ShapeIcon type={legendType(n)} size={16} /> : null;
  }, [nodeById]);
  // in a tree: how many more the next depth would show, and how many are deeper still or not reached from here
  let nextDepth = useMemo(() => {
    if (!isTree(layout) || !effectiveRoot || !walk || maxDepth >= ALL_DEPTHS_VALUE || base.nodes.length > 60000) {
      return null;
    }
    let order = (a: string, b: string) => degreeOf(b) - degreeOf(a);
    let adj = adjacency(base.links, direction, order);
    let more = (traversal === 'bfs' ? bfs(effectiveRoot, adj, maxDepth + 1) : dfs(effectiveRoot, adj, maxDepth + 1)).steps.length;
    return {next: more - walk.steps.length, rest: base.nodes.length - more};
  }, [layout, effectiveRoot, walk, maxDepth, base, direction, traversal, degreeOf]);
  let renamePos = renaming ? (() => {
    let e = eng.current;
    let i = base.index.get(renaming.id);
    if (!e || i === undefined) {
      return null;
    }
    let s = e.screenPositions();
    return {x: s[i * 3], y: s[i * 3 + 1]};
  })() : null;
  let layoutGroup = isTree(layout) ? 'tree' : layout === 'clusters' ? 'clusters' : 'force';
  let setLayoutGroup = (g: string) => {
    if (g === 'tree') {
      if (!isTree(layout)) {
        if (selected && nodeById.has(selected)) {
          setRootId(selected);
        }
        setLayout('td');
      }
    } else {
      setLayout(g as Layout);
    }
  };
  let reached = walk ? walk.steps.length : 0;
  let side: ReactNode = null;
  if (exploring && explore) {
    side = (
      <ExplorePanel trail={liveTrail} onTrail={setTrail} choices={explore.choices} more={explore.more} allOnTrail={explore.allOnTrail}
        nameOf={nameOf} typeOf={typeOf} linksOf={id => pairs?.get(id)?.size ?? 0} recsOf={id => nodeById.get(id)?.recs}
        follow={follow} onFollow={setFollow} mode={walkMode} onMode={switchMode} onClose={closeWalk} onOpen={id => (onOpen ? onOpen(id) : onSelect(id))}
        iconOf={iconOf} />
    );
  } else if (selection.length > 0) {
    side = (
      <div className="fu-sidecol" onClick={e => e.stopPropagation()} onPointerDown={e => e.stopPropagation()}>
        <div className={style({display: 'flex', alignItems: 'center', gap: 8})}>
          <h2 className={style({flexGrow: 1})}>{selection.length} selected</h2>
          <button type="button" className="fu-iconbtn" aria-label="Clear the selection" title="Clear the selection" onClick={() => {
            setSelection([]);
            setPathSel(null);
          }}><Icon name="close" /></button>
        </div>
        <div className={style({display: 'flex', flexDirection: 'column', gap: 4, overflowY: 'auto', maxHeight: 260})}>
          {selection.slice(0, 60).map(u => {
            let n = nodeById.get(u.kind === 'node' ? u.id : u.rep);
            return (
              <div key={unitKey(u)} className="fu-selrow">
                {u.kind === 'node' && n ? iconOf(n.id) : <span className="fu-num" style={{width: 20, height: 20, fontSize: 12}}>{u.kind === 'cluster' ? u.members.length : ''}</span>}
                <b className={style({flexGrow: 1, truncate: true})}>{u.kind === 'node' ? nameOf(u.id) : u.name}</b>
                <span className="fu-muted">{u.kind === 'node' ? typeOf(u.id) : 'Group'}</span>
              </div>
            );
          })}
          {selection.length > 60 && <span className="fu-muted">and {selection.length - 60} more</span>}
        </div>
        <div className={style({display: 'flex', flexWrap: 'wrap', gap: 8})}>
          <Btn small disabled={busy || reps.length !== 1 || clustersSelected > 0 || !['entity', 'voice'].includes(reps[0]?.kind)}
            onPress={() => reps[0] && setRenaming({id: reps[0].id, value: reps[0].name})}>Rename</Btn>
          <MenuButton small disabled={busy} items={[['build', 'Read their recordings again'], ['refine', 'Refine their recordings with AI']]}
            onPick={k => rebuild(k === 'refine')}>Reprocess</MenuButton>
          <Btn small disabled={busy} onPress={exportZip}>Export</Btn>
          <Btn small disabled={members.length !== 2} onPress={() => showPath(members[0].id, members[1].id)}
            title="The shortest way between the two">Path</Btn>
          <Btn small disabled={busy || !!mergeBlock} onPress={merge}
            title={mergeBlock ?? 'Into the one said most; the others’ names stay as names for it'}>Merge</Btn>
        </div>
        {mergeBlock && reps.length >= 2 && <div className="fu-note"><b>Merge is off.</b> {mergeBlock}.</div>}
        <p className="fu-muted" style={{margin: 0, fontSize: 15}}>
          Shift-click adds to the selection. Box and Lasso take everything inside the line. Right-click an item for more.
        </p>
      </div>
    );
  } else if (clustering) {
    side = (
      <ClusterPanel clustering={clustering} active={activeCluster} colorOf={clusterColor} onPick={id => {
        pickCluster(id);
        let unit = id === null ? null : clusterUnit(id);
        setSelection(unit ? [unit] : []);
        let c = clustering.clusters.find(x => x.id === id);
        if (c) {
          eng.current?.fit(c.members.map(mid => base.index.get(mid)!).filter(i => i !== undefined), 500);
        }
      }} />
    );
  } else if (sidePanel) {
    side = <div className="fu-sidecol">{sidePanel}</div>;
  }
  let deeper = isTree(layout) && walk && walk.steps.length && maxDepth < ALL_DEPTHS_VALUE ? nextDepth : null;
  return (
    <div className={'fu-card fu-mapcard' + (full ? ' gm-full' : '') + (compact ? ' fu-compact' : '')} data-graph-map data-attn={compact ? 'medium' : 'high'}>
      {zoomHint && <div className="fu-zoomhint" role="status">{`Hold ${/Mac|iPhone|iPad/.test(navigator.platform) ? '⌘' : 'Ctrl'} and scroll to zoom the map, or pinch`}</div>}
      <div role="toolbar" aria-label="Map" className="fu-bar">
        {view}
        <Pills label="Layout" small={compact} value={layoutGroup} onChange={setLayoutGroup}
          options={[['force', 'Force', {title: 'Linked things pull together, the rest push apart'}],
            ['clusters', 'Groups', {title: 'Each group of closely linked things on its own'}],
            ['tree', 'Tree', {title: 'Everything reached from one item, step by step'}]]} />
        {!compact && <Btn pressed={walkOpen} onPress={() => (walkOpen ? closeWalk() : openWalk())} title="Go from item to item along the links">Walk through</Btn>}
        {!compact && <Check checked={dims === 3} onChange={v => setDims(v ? 3 : 2)} title="Turn it in three dimensions">3D</Check>}
        {!compact && <Check checked={labels} onChange={setLabels} title="Names beside the items">Labels</Check>}
        <Spacer />
        {!compact && (
          <Tools label="Select">
            <Tool label="Click to select" pressed={tool === 'pointer'} onPress={() => setTool('pointer')}><Icon name="pointer" /></Tool>
            <Tool label="Add to selection" pressed={tool === 'add'} onPress={() => setTool('add')}><Icon name="add" /></Tool>
            <Tool label="Box select" pressed={tool === 'box'} onPress={() => setTool('box')}><Icon name="box" /></Tool>
            <Tool label="Lasso" pressed={tool === 'lasso'} onPress={() => setTool('lasso')}><Icon name="lasso" /></Tool>
          </Tools>
        )}
        <MenuButton small={compact} items={[['png', 'Picture (PNG)'], ['svg', 'Drawing (SVG)'], ...(exports || [])]} align="end"
          onPick={k => (k === 'png' ? exportPng() : k === 'svg' ? exportSvg() : onExport?.(k))}>
          <Icon name="download" />{compact ? 'Export' : exports?.length ? 'Export' : 'Export picture'}
        </MenuButton>
      </div>
      <div className="fu-bar fu-thin">
        {filters}
        {compact && <Check checked={labels} onChange={setLabels} title="Names beside the items">Labels</Check>}
        {extraRow}
      </div>
      {isTree(layout) && walk && (
        <div className="fu-bar fu-thin" aria-label="Tree">
          <StartFrom name={rootName} nodes={base.nodes} degreeOf={degreeOf} onPick={setRootId} selected={selected && nodeById.has(selected) ? selected : null}
            iconOf={iconOf} />
          <Pills label="Direction" small value={layout} onChange={k => setLayout(k as Layout)}
            options={[['td', 'Top-down'], ['lr', 'Left-right'], ['radial', 'Radial']]} />
          <Pills label="Order" small value={traversal} onChange={k => setTraversal(k as Traversal)}
            options={[['bfs', 'Nearest first', {title: 'Breadth first: everything one step away, then two steps…'}],
              ['dfs', 'Deepest first', {title: 'Depth first: as far as one path goes, then back'}]]} />
          <span className={style({display: 'inline-flex', alignItems: 'center', gap: 8})}>
            <b>Depth</b>
            <span className="fu-stepper" role="group" aria-label="Depth">
              <button type="button" aria-label="Less deep" disabled={maxDepth <= 1} onClick={() => setMaxDepth(d => (d >= ALL_DEPTHS_VALUE ? 10 : Math.max(1, d - 1)))}><Icon name="minus" size={16} /></button>
              <output>{maxDepth >= ALL_DEPTHS_VALUE ? 'All' : maxDepth}</output>
              <button type="button" aria-label="Deeper" disabled={maxDepth >= ALL_DEPTHS_VALUE} onClick={() => setMaxDepth(d => (d >= 10 ? ALL_DEPTHS_VALUE : d + 1))}><Icon name="plus" size={16} /></button>
            </span>
          </span>
          <label className="fu-drop fu-sm">
            <span>Links:</span>
            <select className="fu-select" aria-label="Which links to follow" value={direction} onChange={e => setDirection(e.target.value as Direction)}>
              {FOLLOW.map(([id, label]) => <option key={id} value={id}>{label.toLowerCase()}</option>)}
            </select>
          </label>
          <Check checked={crossLinks} onChange={setCrossLinks} title="Also draw the links that aren't part of the tree">Other links</Check>
          <span className="fu-muted">{reached} of {base.nodes.length} reached</span>
        </div>
      )}
      <div className="fu-mapbody" style={{height: full ? undefined : height}}>
        <div ref={wrap} className="fu-mapwrap">
          <div ref={box} className={style({position: 'absolute', inset: 0})} role="img"
            aria-label={`A ${dims === 3 ? '3D' : ''} map of ${base.nodes.length} people and things and ${base.links.length} links`} />
          {(tool === 'box' || tool === 'lasso') && (
            <SelectionBox tool={tool} points={() => {
              let e = eng.current;
              if (!e) {
                return [];
              }
              let s = e.screenPositions();
              let out = [];
              for (let i = 0; i < e.n; i++) {
                if (s[i * 3 + 2] && reachedByTree(base.nodes[i].id)) {
                  out.push({i, x: s[i * 3], y: s[i * 3 + 1], r: e.screenRadius(i)});
                }
              }
              return out;
            }} onSelect={(idx, additive) => {
              let ids = idx.map(i => base.nodes[i].id);
              toggleUnits(ids.map(id => ({kind: 'node' as const, id})), additive);
              if (ids.length === 1 && !additive) {
                onSelect(ids[0]);
              }
            }} />
          )}
          {hn && hover && !menu && (
            <div className="fu-tip" style={{left: Math.min(hover.x + 14, (box.current?.clientWidth ?? 600) - 280), top: Math.min(hover.y + 14, (box.current?.clientHeight ?? 400) - 110)}}>
              <b>{hn.name}</b>
              <span>
                {kindLabel(hn, t => TYPE_LABEL[t] || t)} · {degreeOf(hn.id)} link{degreeOf(hn.id) === 1 ? '' : 's'}
                {hn.recs ? ` · in ${hn.recs} recording${hn.recs === 1 ? '' : 's'}` : ''}{hn.mentions ? ` · said ${hn.mentions}×` : ''}
                {pinnedIds.current.has(hn.id) ? ' · pinned' : ''}
              </span>
              {hn.first ? <span><DateSpan first={hn.first} last={hn.last} /></span> : null}
            </div>
          )}
          {linkTip && !hover && !menu && (
            <div className="fu-tip" style={{left: Math.min(linkTip.x + 14, (box.current?.clientWidth ?? 600) - 280), top: linkTip.y + 14}}>
              <span>{nameOf(linkTip.l.source)} <b>{undirected(linkTip.l) ? '↔' : '→'} {linkTip.l.label} {undirected(linkTip.l) ? '↔' : '→'}</b> {nameOf(linkTip.l.target)}</span>
              <span>{LINK_LOOK[linkLookOf(linkTip.l.kind, linkTip.l.label)].label} · {Math.round(linkTip.l.weight)}× · {undirected(linkTip.l) ? 'both ways' : 'one way'}</span>
              {(linkTip.l.valid_from || linkTip.l.valid_to) && <span>{`From ${linkTip.l.valid_from || 'an unknown date'} to ${linkTip.l.valid_to || 'now'}`}</span>}
              {linkTip.l.confidence != null && <span>{`${Math.round(linkTip.l.confidence * 100)}% sure`}</span>}
            </div>
          )}
          {menu && (
            <ContextMenu x={Math.min(menu.x, (box.current?.clientWidth ?? 600) - 240)} y={Math.min(menu.y, (box.current?.clientHeight ?? 400) - 220)}
              title={menu.id ? nameOf(menu.id) : undefined} items={menuItems()} onClose={() => setMenu(null)} />
          )}
          {touring && walk && (
            <TourPanel walk={walk} step={walkStep} onStep={setWalkStep} playing={playing} onPlaying={setPlaying} speedMs={speed} onSpeed={setSpeed}
              follow={follow} onFollow={setFollow} nameOf={nameOf} typeOf={typeOf} onClose={closeWalk} mode={walkMode} onMode={switchMode}
              order={traversal} onOrder={setTraversal} />
          )}
          {renaming && (
            <form className={style({position: 'absolute', zIndex: 6})} style={renamePos ? {left: renamePos.x + 10, top: renamePos.y - 14} : {left: '40%', top: 60}}
              onSubmit={e => {
                e.preventDefault();
                void rename(renaming.id, renaming.value);
              }}>
              <input autoFocus aria-label="New name" value={renaming.value} disabled={busy} className={renameInput}
                onChange={e => setRenaming({...renaming, value: e.target.value})}
                onKeyDown={e => e.key === 'Escape' && setRenaming(null)}
                onBlur={() => !busy && setRenaming(null)} />
            </form>
          )}
          {nerd && <NerdStats rows={nerdRows()} onClose={() => setNerd(false)} />}
          {deeper && !touring && (deeper.next > 0 || deeper.rest > 0) && (
            <div className="fu-mapmsg">
              {deeper.next > 0 ? `Depth ${maxDepth + 1} has ${deeper.next} more item${deeper.next === 1 ? '' : 's'}. ` : ''}
              {deeper.rest > 0 ? `${deeper.rest} more ${deeper.rest === 1 ? 'is' : 'are'} deeper or not linked from here. ` : ''}
              {deeper.next > 0 && <button type="button" className="fu-link" onClick={() => setMaxDepth(d => d + 1)}>Show depth {maxDepth + 1}</button>}
            </div>
          )}
          {focusId && (
            <div className="fu-mapmsg">
              Only what {nameOf(focusId)} reaches is shown. <button type="button" className="fu-link" onClick={() => setFocusId(null)}>Show everything again</button>
            </div>
          )}
          <div className="fu-zoom" role="group" aria-label="View">
            {!isTree(layout) && (
              <button type="button" onClick={() => setPaused(p => !p)} aria-label={paused ? 'Let it move again' : 'Hold it still'}
                title={paused ? 'Let it move again' : 'Hold it still'}><Icon name={paused ? 'play' : 'pause'} size={16} /></button>
            )}
            <button type="button" onClick={() => eng.current?.zoomBy(1.4)} aria-label="Zoom in" title="Zoom in"><Icon name="plus" size={16} /></button>
            <button type="button" onClick={() => eng.current?.zoomBy(1 / 1.4)} aria-label="Zoom out" title="Zoom out"><Icon name="minus" size={16} /></button>
            <button type="button" onClick={full ? () => setFull(false) : fit} onDoubleClick={() => setFull(f => !f)}
              aria-label={full ? 'Leave full view (Esc)' : 'Fit to view'} title={full ? 'Leave full view (Esc)' : 'Fit to view (double-click: full view)'}><Icon name="fit" size={16} /></button>
          </div>
        </div>
        {side}
      </div>
      {legend && <div className="fu-foot">{legend}</div>}
    </div>
  );
}

/** "Start from: …": the item the tree grows from, picked from the best-linked ones or by name. */
function StartFrom({name, nodes, degreeOf, onPick, selected, iconOf}: {
  name: string; nodes: GNode[]; degreeOf: (id: string) => number; onPick: (id: string) => void; selected: string | null;
  iconOf: (id: string) => ReactNode;
}) {
  let [open, setOpen] = useState(false);
  let [q, setQ] = useState('');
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
    window.addEventListener('mousedown', close);
    return () => window.removeEventListener('mousedown', close);
  }, [open]);
  let needle = q.trim().toLowerCase();
  let list = useMemo(() => (open ? nodes.filter(n => !needle || n.name.toLowerCase().includes(needle))
    .sort((a, b) => degreeOf(b.id) - degreeOf(a.id)).slice(0, 40) : []), [open, nodes, needle, degreeOf]);
  return (
    <div ref={ref} className={style({position: 'relative'})}>
      <Drop open={open} onPress={() => setOpen(o => !o)}>{`Start from: ${name}`}</Drop>
      {open && (
        <div className="fu-pop" style={{top: 50, left: 0, width: 320}}>
          <input autoFocus className="fu-input" placeholder="Find an item" aria-label="Find an item" value={q} onChange={e => setQ(e.target.value)} />
          {selected && (
            <button type="button" className="fu-menuitem" onClick={() => {
              onPick(selected);
              setOpen(false);
            }}>The selected one</button>
          )}
          <div className={style({display: 'flex', flexDirection: 'column', maxHeight: 280, overflowY: 'auto'})}>
            {list.map(n => (
              <button key={n.id} type="button" className="fu-menuitem" onClick={() => {
                onPick(n.id);
                setOpen(false);
              }}>
                {iconOf(n.id)}<span className={style({flexGrow: 1, truncate: true})}>{n.name}</span>
                <span className="fu-muted">{degreeOf(n.id)}</span>
              </button>
            ))}
          </div>
        </div>
      )}
    </div>
  );
}

/** The dozen best-linked items: named however far out the map is, so it says who it's about at first sight. */
let bestOf = new WeakMap<ArrayLike<number>, Set<number>>();
function bestLinked(degree: ArrayLike<number>) {
  let best = bestOf.get(degree);
  if (!best) {
    best = new Set(Array.from(degree, (_, i) => i).sort((a, b) => degree[b] - degree[a]).slice(0, 12));
    bestOf.set(degree, best);
  }
  return best;
}

// ------------------------------------------------------------------ the overlay: halos, highlighted links, rings, names
function drawOverlay(o: OverlayApi, st: any, e: MapEngine, halos: {current: {id: number; x: number; y: number; r: number}[]}) {
  let {ctx, width, height} = o;
  let base = st.base as {nodes: GNode[]; links: Link[]; index: Map<string, number>; degree: Float32Array};
  let pal = st.pal;
  let guide = st.guide as Guide | null;
  let n = base.nodes.length;
  let accent = ACCENT[pal.dark ? 1 : 0];
  // halos around clusters, in screen space, names inside the top of the halo (so a toolbar never covers them)
  let hs: {id: number; x: number; y: number; r: number}[] = [];
  let clustering = st.clustering as Clustering | null;
  if (clustering) {
    for (let c of clustering.clusters) {
      let xs: number[] = [];
      let ys: number[] = [];
      for (let id of c.members) {
        let i = base.index.get(id);
        if (i === undefined) {
          continue;
        }
        let [x, y, ok] = o.at(i);
        if (ok) {
          xs.push(x);
          ys.push(y);
        }
      }
      if (!xs.length) {
        continue;
      }
      let cx = xs.reduce((a, b) => a + b, 0) / xs.length;
      let cy = ys.reduce((a, b) => a + b, 0) / ys.length;
      let rms = Math.sqrt(xs.reduce((t, x, k) => t + (x - cx) ** 2 + (ys[k] - cy) ** 2, 0) / xs.length);
      let r = rms * 1.5 + 18;
      hs.push({id: c.id, x: cx, y: cy, r});
      let active = st.activeCluster === c.id;
      ctx.beginPath();
      ctx.arc(cx, cy, r, 0, Math.PI * 2);
      ctx.fillStyle = active ? (pal.dark ? 'rgba(91,130,255,0.14)' : 'rgba(59,99,251,0.08)') : (pal.dark ? 'rgba(255,255,255,0.06)' : 'rgba(19,19,19,0.06)');
      ctx.fill();
      if (active) {
        ctx.strokeStyle = accent;
        ctx.lineWidth = 2;
        ctx.stroke();
      }
    }
    // a plate with each group's number and name at the top of its halo: the chosen one first, then the biggest,
    // none over another
    let taken: [number, number, number, number][] = [];
    let rank = new Map(clustering.clusters.filter(c => c.id !== LOOSE_ENDS).map((c, k) => [c.id, k + 1]));
    let byName = [...hs].sort((a, b) => Number(b.id === st.activeCluster) - Number(a.id === st.activeCluster) || b.r - a.r);
    let font = "-apple-system, BlinkMacSystemFont, 'Segoe UI', system-ui, sans-serif";
    for (let h of byName) {
      let active = st.activeCluster === h.id;
      if (h.r < 30 && !active) {
        continue;
      }
      let c = clustering.clusters.find(x => x.id === h.id)!;
      let title = h.id === LOOSE_ENDS ? 'Loose ends' : `${rank.get(h.id)} ${c.name.length > 44 ? `${c.name.slice(0, 43)}…` : c.name}`;
      let sub = h.id === LOOSE_ENDS ? `${c.members.length} items` : 'Suggested name';
      ctx.font = `700 14px ${font}`;
      let w = Math.max(ctx.measureText(title).width, 90) + 20;
      let ph = h.id === LOOSE_ENDS ? 28 : 44;
      let x0 = h.x - w / 2;
      let y0 = h.y - h.r - ph / 2;
      let b: [number, number, number, number] = [x0, y0, x0 + w, y0 + ph];
      if (!active && taken.some(p => b[0] < p[2] && b[2] > p[0] && b[1] < p[3] && b[3] > p[1])) {
        continue;
      }
      taken.push(b);
      ctx.beginPath();
      ctx.roundRect(x0, y0, w, ph, 6);
      ctx.fillStyle = pal.ink.surface;
      ctx.fill();
      ctx.strokeStyle = active ? accent : (pal.dark ? '#363636' : '#E1E1E1');
      ctx.lineWidth = active ? 2 : 1;
      ctx.stroke();
      ctx.fillStyle = pal.ink.primary;
      ctx.fillText(title, x0 + 10, y0 + 18);
      if (h.id !== LOOSE_ENDS) {
        ctx.font = `500 12px ${font}`;
        ctx.fillStyle = pal.ink.secondary;
        ctx.fillText(sub, x0 + 10, y0 + 35);
      }
    }
  }
  halos.current = hs;
  // highlighted links, with arrows: the walk's, the path's, the selected node's (when few), or all on small maps
  let arrowsAll = base.links.length <= 1500 && (st.layout !== 'force' || st.focusId || guide);
  let strong: [Link, string, number][] = [];
  for (let l of base.links) {
    let mk = guide?.link(l);
    if (mk === 'hop') {
      strong.push([l, accent, 3]);
    } else if (mk === 'choice') {
      strong.push([l, '#f2a600', 1.8]);
    } else if (mk === 'trail' || mk === 'tree') {
      strong.push([l, accent + 'aa', 1.6]);
    } else if (st.pathSel?.links.has(l.id)) {
      strong.push([l, accent, 3]);
    } else if (!guide && st.near && (l.source === st.selected || l.target === st.selected) && strong.length < 400) {
      strong.push([l, accent, 1.6]);
    } else if (arrowsAll && !(st.treeLinks && !st.treeLinks.has(l))) {
      strong.push([l, pal.ink.axis, 0]);
    }
  }
  for (let [l, color, width2] of strong) {
    let a = base.index.get(l.source)!;
    let b = base.index.get(l.target)!;
    let [ax, ay, aok] = o.at(a);
    let [bx, by, bok] = o.at(b);
    if (!aok || !bok) {
      continue;
    }
    ctx.strokeStyle = color;
    ctx.fillStyle = color;
    if (width2) {
      ctx.lineWidth = width2;
      ctx.beginPath();
      ctx.moveTo(ax, ay);
      ctx.lineTo(bx, by);
      ctx.stroke();
    }
    if (!undirected(l)) {
      let rb = o.radius(b);
      let ang = Math.atan2(by - ay, bx - ax);
      let tx = bx - Math.cos(ang) * (rb + 1);
      let ty = by - Math.sin(ang) * (rb + 1);
      let s = width2 ? 6 + width2 : 5;
      ctx.beginPath();
      ctx.moveTo(tx, ty);
      ctx.lineTo(tx - Math.cos(ang - 0.4) * s, ty - Math.sin(ang - 0.4) * s);
      ctx.lineTo(tx - Math.cos(ang + 0.4) * s, ty - Math.sin(ang + 0.4) * s);
      ctx.closePath();
      ctx.fill();
    }
  }
  // rings: walk marks, the selection, the selected node, pinned ones
  let ring = (i: number, color: string, w: number, gap: number, dash: number[] = []) => {
    let [x, y, ok] = o.at(i);
    if (!ok) {
      return;
    }
    ctx.beginPath();
    ctx.setLineDash(dash);
    ctx.arc(x, y, o.radius(i) + gap, 0, Math.PI * 2);
    ctx.strokeStyle = color;
    ctx.lineWidth = w;
    ctx.stroke();
    ctx.setLineDash([]);
  };
  let marked: number[] = [];
  if (guide) {
    for (let i = 0; i < n; i++) {
      let w = guide.mark(base.nodes[i].id);
      if (w === 'current') {
        ring(i, accent, 3, 4);
        ring(i, accent, 1.5, 9);
      } else if (w === 'trail' || w === 'path') {
        ring(i, accent, 1.5, 3);
      } else if (w === 'queued' || w === 'choice') {
        ring(i, '#f2a600', w === 'choice' ? 2 : 1.5, 3);
      } else {
        continue;
      }
      marked.push(i);
    }
  }
  for (let id of st.selectedSet as Set<string>) {
    let i = base.index.get(id);
    if (i !== undefined) {
      ring(i, '#f2a600', 2.5, 3);
    }
  }
  let sel = st.selected ? base.index.get(st.selected) : undefined;
  if (sel !== undefined) {
    ring(sel, pal.ink.primary, 2.5, 5);
  }
  let hov = st.hover ? base.index.get(st.hover) : undefined;
  if (hov !== undefined) {
    ring(hov, pal.ink.primary, 1.5, 3);
  }
  for (let id of st.pathSel?.nodes ?? []) {
    let i = base.index.get(id);
    if (i !== undefined) {
      ring(i, accent, 2.5, 3);
    }
  }
  // names: the forced ones first (walk, selection, path), then the best-linked that are readable, none overlapping
  if (!n) {
    return;
  }
  let forced = new Set<number>();
  guide?.labelled.forEach(id => {
    let i = base.index.get(id);
    if (i !== undefined) {
      forced.add(i);
    }
  });
  if (sel !== undefined) {
    forced.add(sel);
  }
  if (hov !== undefined) {
    forced.add(hov);
  }
  if ((st.selectedSet as Set<string>).size <= 30) {
    for (let id of st.selectedSet as Set<string>) {
      let i = base.index.get(id);
      if (i !== undefined) {
        forced.add(i);
      }
    }
  }
  for (let id of st.pathSel?.nodes ?? []) {
    forced.add(base.index.get(id)!);
  }
  let k = o.scale;
  let tree = st.layout === 'td' || st.layout === 'lr' || st.layout === 'radial';
  let rootI = st.walk ? base.index.get(st.walk.steps[0].id) : undefined;
  let cand: number[] = [];
  if (st.labels) {
    let best = bestLinked(base.degree);
    for (let i = 0; i < n; i++) {
      if (forced.has(i)) {
        continue;
      }
      let d = base.degree[i];
      let readable = best.has(i) || d * k * k >= 6 || (tree && (k >= 0.85 || i === rootI)) || (o.dims === 3 && o.radius(i) >= 7);
      if (!readable) {
        continue;
      }
      let node = base.nodes[i];
      if (!st.reachedByTree(node.id) || !(guide ? guide.mark(node.id) !== 'unvisited' : st.isLit(node))) {
        continue;
      }
      let [x, y, ok] = o.at(i);
      if (!ok || x < -50 || y < -20 || x > width + 50 || y > height + 20) {
        continue;
      }
      cand.push(i);
    }
    cand.sort((a, b) => base.degree[b] - base.degree[a]);
    cand = cand.slice(0, 600);
  }
  let placed: [number, number, number, number][] = [];
  let budget = 260;
  // the shapes a name mustn't cover: the named ones and the best linked in view
  let discs: [number, number, number, number][] = [];
  for (let i of [...forced, ...cand]) {
    let [x, y, ok] = o.at(i);
    if (ok) {
      discs.push([x, y, o.radius(i) + 2, i]);
    }
  }
  let hits = (b: [number, number, number, number], self: number) => {
    for (let p of placed) {
      if (b[0] < p[2] && b[2] > p[0] && b[1] < p[3] && b[3] > p[1]) {
        return true;
      }
    }
    for (let [cx, cy, r, i] of discs) {
      if (i === self) {
        continue;
      }
      let nx = Math.max(b[0], Math.min(cx, b[2]));
      let ny = Math.max(b[1], Math.min(cy, b[3]));
      if ((nx - cx) ** 2 + (ny - cy) ** 2 < r * r) {
        return true;
      }
    }
    return false;
  };
  // each name takes the first free side of its shape (right, left, below, above), drawn over the shapes
  let draw = (i: number, strongName: boolean) => {
    let [x, y, ok] = o.at(i);
    if (!ok) {
      return;
    }
    let name = base.nodes[i].name;
    if (name.length > 32) {
      name = `${name.slice(0, 30)}…`;
    }
    ctx.font = `${strongName ? 700 : 600} ${strongName ? 15 : 14}px -apple-system, BlinkMacSystemFont, 'Segoe UI', system-ui, sans-serif`;
    let w = ctx.measureText(name).width;
    let r = o.radius(i);
    let sides: [number, number][] = [[x + r + 4, y + 5], [x - r - 4 - w, y + 5], [x - w / 2, y + r + 16], [x - w / 2, y - r - 6]];
    let at: [number, number] | null = null;
    let box: [number, number, number, number] = [0, 0, 0, 0];
    for (let [lx, ly] of sides) {
      box = [lx - 1, ly - 13, lx + w + 1, ly + 4];
      if (!hits(box, i)) {
        at = [lx, ly];
        break;
      }
    }
    if (!at) {
      if (!strongName) {
        return;
      }
      at = sides[0];
      box = [at[0] - 1, at[1] - 13, at[0] + w + 1, at[1] + 4];
    }
    placed.push(box);
    ctx.lineWidth = 4;
    ctx.lineJoin = 'round';
    ctx.strokeStyle = pal.ink.surface;
    ctx.strokeText(name, at[0], at[1]);
    ctx.fillStyle = strongName ? accent : pal.ink.primary;
    ctx.fillText(name, at[0], at[1]);
  };
  for (let i of forced) {
    draw(i, true);
  }
  for (let i of cand) {
    if (placed.length >= budget) {
      break;
    }
    draw(i, false);
  }
  // pinned: a small dot on the node's edge
  if (e.pinned.size && e.pinned.size < 2000) {
    ctx.fillStyle = pal.ink.primary;
    for (let i of e.pinned.keys()) {
      let [x, y, ok] = o.at(i);
      if (ok && i < n) {
        let r = o.radius(i);
        ctx.beginPath();
        ctx.arc(x + r * 0.7, y - r * 0.7, 2.2, 0, Math.PI * 2);
        ctx.fill();
      }
    }
  }
}

const renameInput = style({font: 'ui-sm', paddingX: 8, paddingY: 4, borderRadius: 'default', borderWidth: 2, borderStyle: 'solid', borderColor: 'blue-800', backgroundColor: 'layer-2', color: 'neutral', width: 220});
