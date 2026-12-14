// The flow canvas (React Flow, @xyflow/react): each step a card with one dot per port (inputs left, outputs right,
// coloured by the type's family and named with its type), connections checked against the engine's type table as
// they're drawn (a wrong one can't be made, and the hint under the pointer says why), the watcher's numbers on the
// built-in flow's steps and a run's counts on a run's. Only the flow pages import this (their chunk carries the library).
import {createContext, ReactNode, useCallback, useContext, useEffect, useMemo, useRef} from 'react';
import {
  Background, BackgroundVariant, Handle, Position, ReactFlow, useConnection, useNodesInitialized, useReactFlow, useViewportStore,
  type Connection, type Edge, type EdgeChangeset, type Node, type NodeChangeset, type NodeProps
} from '@xyflow/react';
import '@xyflow/react/dist/style.css';
import './flows.css';
import {Icon} from '../ui/fusion';
import {useTheme} from '../theme';
import {
  arrange, Counts, endOf, FlowDef, FlowEdgeDef, FlowNodeDef, groupWords, itemState, listOf, Live, missingSpec, Problem, roleOf,
  problemPlace, refuse, StepSpec, stepTitle, typeFamily, Types, Wire, withControls
} from './model';

export type StepData = {def: FlowNodeDef; spec: StepSpec};
export type StepNode = Node<StepData, 'step'>;
export type WireData = {def: FlowEdgeDef};
export type WireEdge = Edge<WireData>;

export function edgeId(source: string, sourceHandle: string, target: string, targetHandle: string) {
  return `${source}.${sourceHandle}->${target}.${targetHandle}`;
}

/** The canvas's steps and connections for a flow (its positions, else laid out left to right). */
export function toCanvas(f: FlowDef, specs: Map<string, StepSpec>): {nodes: StepNode[]; edges: WireEdge[]} {
  let given = (f.layout?.nodes || {}) as Record<string, {x: number; y: number}>;
  let pairs = f.edges.map(e => [endOf(e.from)[0], endOf(e.to)[0]] as [string, string]);
  let ok = (at: {x: number; y: number} | undefined) => !!at && Number.isFinite(at.x) && Number.isFinite(at.y);
  let auto = f.nodes.some(n => !ok(given[n.id])) ? arrange(f.nodes.map(n => n.id), pairs) : {};
  let specOf = (n: FlowNodeDef) => specs.get(n.step) || missingSpec(n, f.edges);
  let at: Record<string, {x: number; y: number}> = {};
  f.nodes.forEach(n => {
    at[n.id] = ok(given[n.id]) ? {x: given[n.id].x, y: given[n.id].y} : auto[n.id] || {x: 0, y: 0};
  });
  at = spread(at, Object.fromEntries(f.nodes.map(n => [n.id, cardHeight(specOf(n))])), f.nodes.map(n => n.id), pairs);
  let nodes: StepNode[] = f.nodes.map(n => ({id: n.id, type: 'step', position: at[n.id], data: {def: n, spec: specOf(n)}}));
  let edges: WireEdge[] = f.edges.map(e => {
    let [fn, fp] = endOf(e.from);
    let [tn, tp] = endOf(e.to);
    return {id: edgeId(fn, fp, tn, tp), source: fn, sourceHandle: fp, target: tn, targetHandle: tp, data: {def: e}};
  });
  return {nodes, edges};
}

/** About how tall a step's card is (its ports, and room for the line under it). */
function cardHeight(spec: StepSpec): number {
  return 54 + 27 * (spec.inputs.length + spec.outputs.length) + 12 + 38;
}

const CARD_W = 240;

/** Places too close for the cards (a flow laid out for smaller boxes, the built-in one's) spread apart, keeping their
 * arrangement; places on top of each other are laid out again. */
function spread(at: Record<string, {x: number; y: number}>, h: Record<string, number>, ids: string[], pairs: [string, string][]) {
  let sx = 1;
  let sy = 1;
  for (let i = 0; i < ids.length; i++) {
    for (let j = i + 1; j < ids.length; j++) {
      let a = at[ids[i]];
      let b = at[ids[j]];
      let dx = Math.abs(a.x - b.x);
      let dy = Math.abs(a.y - b.y);
      let needX = CARD_W + 48;
      let needY = (a.y <= b.y ? h[ids[i]] : h[ids[j]]) + 24;
      if (dx >= needX || dy >= needY) {
        continue;
      }
      if (dx < 1 && dy < 1) {
        return arrange(ids, pairs);
      }
      let fx = dx >= 1 ? needX / dx : Infinity;
      let fy = dy >= 1 ? needY / dy : Infinity;
      if (fx <= fy) {
        sx = Math.max(sx, fx);
      } else {
        sy = Math.max(sy, fy);
      }
    }
  }
  if (sx === 1 && sy === 1) {
    return at;
  }
  sx = Math.min(sx, 4);
  sy = Math.min(sy, 4);
  return Object.fromEntries(ids.map(i => [i, {x: Math.round(at[i].x * sx), y: Math.round(at[i].y * sy)}]));
}

/** The flow as the canvas has it: the flow's own fields from `meta`, its steps, connections and their places. */
export function fromCanvas(meta: FlowDef, nodes: StepNode[], edges: WireEdge[]): FlowDef {
  let places: Record<string, {x: number; y: number}> = {};
  for (let n of nodes) {
    places[n.id] = {x: Math.round(n.position.x), y: Math.round(n.position.y)};
  }
  let out: FlowDef = {
    ...meta,
    nodes: nodes.map(n => {
      let d: FlowNodeDef = {...n.data.def, id: n.id};
      if (!d.params || typeof d.params !== 'object') {
        d.params = {};
      }
      return d;
    }),
    edges: edges.map(e => {
      let d: FlowEdgeDef = {...(e.data?.def || {}), from: `${e.source}.${e.sourceHandle}`, to: `${e.target}.${e.targetHandle}`};
      return d;
    }),
    layout: {...(meta.layout || {}), nodes: places}
  };
  return out;
}

export interface CanvasInfo {
  types: Types | null;
  readOnly: boolean;
  live?: Live | null;
  counts?: Counts | null;
  problems?: Problem[];
  /** the run view: the step its items are shown for */
  active?: string | null;
  clickable?: boolean;
}

interface Ctx extends CanvasInfo {
  wires: Wire[];
  specOf: (id: string) => StepSpec | undefined;
  nameOf: (id: string) => string;
}

const CanvasContext = createContext<Ctx>({types: null, readOnly: true, wires: [], specOf: () => undefined, nameOf: id => id});

// --------------------------------------------------------------------------------------------- a step

const DONE_STATES = ['done', 'cached', 'skipped'];
const BAR: [string, string][] = [
  ['done', 'var(--fu-good)'], ['cached', 'color-mix(in srgb, var(--fu-good) 55%, var(--fu-surface))'], ['skipped', 'var(--fu-ink-3)'],
  ['running', 'var(--fu-accent)'], ['sharded', 'var(--fu-accent)'], ['waiting', 'var(--fu-warn)'], ['retry', 'var(--fu-warn)'],
  ['blocked', 'var(--fu-warn)'], ['failed', 'var(--fu-negative)'], ['cancelled', 'var(--fu-fill-2)'], ['ready', 'var(--fu-line)'],
  ['pending', 'var(--fu-line)']
];

/** A step's items by state, as a bar and the numbers that matter. */
export function NodeCounts({counts}: {counts: Record<string, number> | undefined}) {
  let c = counts || {};
  let total = Object.values(c).reduce((s, n) => s + Math.max(0, n), 0);
  if (!total) {
    return <span className="fu-liveline">No items yet</span>;
  }
  let finished = DONE_STATES.reduce((s, k) => s + Math.max(0, c[k] || 0), 0);
  let notable = ['running', 'waiting', 'failed', 'blocked', 'retry', 'cancelled'].filter(k => (c[k] || 0) > 0);
  return (
    <>
      <div className="fu-nodebar" role="img" aria-label={`${finished} of ${total} finished`}>
        {BAR.filter(([k]) => (c[k] || 0) > 0).map(([k, color]) => <span key={k} style={{flex: c[k], background: color}} />)}
      </div>
      <div className="fu-nodecounts">
        <span><b>{finished.toLocaleString()}</b>{` of ${total.toLocaleString()} done`}</span>
        {notable.map(k => <span key={k}><b>{(c[k] || 0).toLocaleString()}</b>{` ${itemState(k).toLowerCase()}`}</span>)}
      </div>
    </>
  );
}

const BY_ITSELF = ['archive_store', 'index_extra', 'spelling', 'graph', 'notify'];

/** The watcher's numbers for a step of the built-in flow (none while it isn't running: the banner says so). */
function liveLine(id: string, live: Live | null | undefined): string {
  if (!live) {
    return '';
  }
  let n = (live.nodes || {})[id] || {};
  if (n.runs_by_itself || (!live.watching && BY_ITSELF.includes(id))) {
    return 'Runs by itself after each transcription';
  }
  if (!live.watching) {
    return '';
  }
  let num = (k: string) => Number(n[k] || 0);
  if ('folders' in n) {
    let bits = [`${num('folders')} folder${num('folders') === 1 ? '' : 's'}`];
    num('settling') && bits.push(`${num('settling')} settling`);
    num('waiting') && bits.push(`${num('waiting')} waiting`);
    return bits.join(' · ');
  }
  if ('queued' in n) {
    let bits = [`${num('queued')} queued`];
    n.running && bits.push('transcribing now');
    return bits.join(' · ');
  }
  return '';
}

function PortRow({nodeId, port, side, spec, can, wired, bad}: {
  nodeId: string; port: {name: string; type: string; optional?: boolean; doc?: string}; side: 'in' | 'out'; spec: StepSpec;
  can: 'yes' | 'no' | undefined; wired: boolean; bad: boolean;
}) {
  let ctx = useContext(CanvasContext);
  let fed = side === 'in' && !wired && !!ctx.types?.fedByResource(port.type);
  let tip = [
    `${port.name} (${port.type})${port.doc ? `: ${port.doc}` : ''}`,
    side === 'in' && ctx.types && port.type !== '?' ? `Takes ${ctx.types.takes(port.type)}.` : '',
    fed ? 'Nothing connected: the resource itself goes in.' : '',
    side === 'in' && port.optional ? 'Optional.' : '',
    spec.map_over === port.name ? 'The step goes through it in parts.' : '',
    spec.each === port.name ? 'For each: the step runs once per element.' : ''
  ].filter(Boolean).join(' ');
  let handle = (
    <Handle type={side === 'in' ? 'target' : 'source'} position={side === 'in' ? Position.Left : Position.Right} id={port.name}
      isConnectable={!ctx.readOnly} role="img" aria-label={`${side === 'in' ? 'Input' : 'Output'} ${port.name} (${port.type}) of ${ctx.nameOf(nodeId)}`} />
  );
  return (
    <div className={'fu-port fu-' + side} data-family={typeFamily(port.type)} data-list={listOf(port.type) ? '' : undefined}
      data-fed={fed || undefined} data-can={can} data-bad={bad || undefined} title={tip}>
      {handle}
      {side === 'in'
        ? <><span className="fu-pname">{port.name}</span><span className="fu-ptype">{port.type}</span></>
        : <><span className="fu-ptype">{port.type}</span><span className="fu-pname">{port.name}</span></>}
    </div>
  );
}

function StepNodeView({id, data}: NodeProps<StepNode>) {
  let ctx = useContext(CanvasContext);
  let def = data.def;
  let spec = withControls(data.spec, def);
  // (only when a connection starts or ends: a key, not the whole state, so a drag doesn't redraw every step)
  let from = useConnection(c => (c.inProgress ? `${c.fromNode.id}\u0000${c.fromHandle.id ?? ''}\u0000${c.fromHandle.type}` : ''));
  let [fromNode, fromPort, fromType] = from ? from.split('\u0000') : ['', '', ''];
  let canOf = (port: string, side: 'in' | 'out'): 'yes' | 'no' | undefined => {
    if (!from) {
      return undefined;
    }
    if (fromNode === id && fromPort === port) {
      return undefined;
    }
    let mine = side === 'in' ? 'target' : 'source';
    if (fromType === mine) {
      return 'no';
    }
    let wire: Wire = fromType === 'source'
      ? {source: fromNode, sourceHandle: fromPort, target: id, targetHandle: port}
      : {source: id, sourceHandle: port, target: fromNode, targetHandle: fromPort};
    return refuse(wire, ctx) ? 'no' : 'yes';
  };
  let mine = (ctx.problems || []).filter(p => problemPlace(p).node === id);
  let badPorts = new Set(mine.map(p => problemPlace(p).port).filter(Boolean));
  let wiredIn = new Set(ctx.wires.filter(w => w.target === id).map(w => w.targetHandle));
  let [group, sub] = groupWords(spec.group);
  let live = ctx.live ? liveLine(id, ctx.live) : '';
  let counts = ctx.counts ? ctx.counts[id] : undefined;
  let notReady = !spec.missing && !spec.ready && spec.needs;
  let foot = spec.missing || notReady || mine.length || live || ctx.counts;
  return (
    <div className="fu-stepnode" data-role={roleOf(spec.role)} data-bad={mine.length ? '' : undefined} data-missing={spec.missing ? '' : undefined}
      data-clickable={ctx.clickable || undefined} data-active={ctx.active === id || undefined}>
      <div className="fu-stephead">
        <span className="fu-stepmark" aria-hidden />
        <span className="fu-stepname">
          <span className="fu-stepgroup">{spec.missing ? 'Not available here' : sub ? `${group} › ${sub}` : group}</span>
          <span className="fu-steptitle">{stepTitle(spec, def)}</span>
        </span>
      </div>
      {(spec.inputs.length > 0 || spec.outputs.length > 0) && (
        <div className="fu-ports">
          {spec.inputs.map(p => <PortRow key={`i.${p.name}`} nodeId={id} port={p} side="in" spec={spec} can={canOf(p.name, 'in')}
            wired={wiredIn.has(p.name)} bad={badPorts.has(p.name)} />)}
          {spec.outputs.map(p => <PortRow key={`o.${p.name}`} nodeId={id} port={p} side="out" spec={spec} can={canOf(p.name, 'out')}
            wired bad={false} />)}
        </div>
      )}
      {foot && (
        <div className="fu-stepfoot">
          {spec.missing && <span className="fu-warnline">{`This Fusion has no step “${def.step}”`}</span>}
          {notReady && <span className="fu-warnline">{`Needs ${spec.needs}: its items wait until it’s here`}</span>}
          {mine.length > 0 && <span className="fu-badline" title={mine.map(p => p.message).join('\n')}>
            {mine.length === 1 ? mine[0].message : `${mine.length} problems: ${mine[0].message}`}</span>}
          {live && <span className="fu-liveline">{live}</span>}
          {ctx.counts && <NodeCounts counts={counts} />}
        </div>
      )}
    </div>
  );
}

const NODE_TYPES = {step: StepNodeView};

// --------------------------------------------------------------------------------------------- around the steps

/** While a connection is drawn: what's being carried, and over an input or output, whether it fits and why not. */
function ConnectHint() {
  let ctx = useContext(CanvasContext);
  let c = useConnection();
  let width = useViewportStore(v => v.width);
  if (!c.inProgress) {
    return null;
  }
  let fromSpec = ctx.specOf(c.fromNode.id);
  let fromIsOut = c.fromHandle.type === 'source';
  let fromPort = (fromIsOut ? fromSpec?.outputs : fromSpec?.inputs)?.find(p => p.name === c.fromHandle.id);
  let text: ReactNode;
  let tone: 'bad' | 'good' | undefined;
  if (c.toHandle && !(c.toHandle.nodeId === c.fromNode.id && c.toHandle.id === c.fromHandle.id)) {
    let wire: Wire = fromIsOut
      ? {source: c.fromNode.id, sourceHandle: c.fromHandle.id, target: c.toHandle.nodeId, targetHandle: c.toHandle.id}
      : {source: c.toHandle.nodeId, sourceHandle: c.toHandle.id, target: c.fromNode.id, targetHandle: c.fromHandle.id};
    let sameSide = (c.toHandle.type === 'source') === fromIsOut;
    let why = sameSide ? (fromIsOut ? 'An output goes to an input (the dots on the left of a step).' : 'An input takes an output (the dots on the right of a step).')
      : refuse(wire, ctx);
    if (why) {
      tone = 'bad';
      text = <><b>Can’t connect.</b> {why}</>;
    } else {
      tone = 'good';
      text = `Connect “${wire.sourceHandle}” of ${ctx.nameOf(wire.source)} to “${wire.targetHandle}” of ${ctx.nameOf(wire.target)}`;
    }
  } else if (fromPort) {
    text = fromIsOut ? `${fromPort.type}: drop it on an input that takes it (they’re marked)` : `“${fromPort.name}” takes ${fromPort.type}: drop it on an output of that type`;
  } else {
    return null;
  }
  // (on the pointer's left near the right edge, so it isn't squeezed or cut)
  let left = c.pointer.x > width - 380;
  return (
    <div className="fu-connhint" role="status" data-tone={tone} data-testid="connect-hint"
      style={left ? {right: width - c.pointer.x + 16, top: c.pointer.y + 18} : {left: c.pointer.x + 16, top: c.pointer.y + 18}}>
      {text}
    </div>
  );
}

/** How a flow is fitted into view: never so far out that its words can't be read (pan to see the rest). */
export const FIT = {padding: 0.12, minZoom: 0.6, maxZoom: 1};

/** Fits the flow into view once its steps are measured, again for each new `fitKey` (a flow loaded). */
function FitOnLoad({fitKey}: {fitKey?: string}) {
  let ready = useNodesInitialized();
  let rf = useReactFlow();
  let done = useRef('');
  useEffect(() => {
    if (ready && fitKey && done.current !== fitKey) {
      done.current = fitKey;
      rf.fitView(FIT);
    }
  }, [ready, fitKey]);
  return null;
}

function Zoom() {
  let rf = useReactFlow();
  return (
    <div className="fu-zoom" role="group" aria-label="View">
      <button type="button" aria-label="Zoom in" title="Zoom in" onClick={() => rf.zoomIn({duration: 150})}><Icon name="plus" /></button>
      <button type="button" aria-label="Zoom out" title="Zoom out" onClick={() => rf.zoomOut({duration: 150})}><Icon name="minus" /></button>
      <button type="button" aria-label="Fit the flow in view" title="Fit the flow in view" onClick={() => rf.fitView({...FIT, duration: 200})}>
        <Icon name="fit" />
      </button>
    </div>
  );
}

export interface FlowCanvasProps {
  nodes: StepNode[];
  edges: WireEdge[];
  info: CanvasInfo;
  onNodesChange?: (changes: NodeChangeset<StepNode>) => void;
  onEdgesChange?: (changes: EdgeChangeset<WireEdge>) => void;
  onConnect?: (c: Connection) => void;
  onNodeClick?: (id: string) => void;
  onEdgeClick?: (id: string) => void;
  onPaneClick?: () => void;
  onNodeDragStop?: () => void;
  onDropStep?: (kind: string, at: {x: number; y: number}) => void;
  /** pan with the scroll wheel (the editor) or leave the wheel to the page (a run's page) */
  scrollPans?: boolean;
  /** fit the flow into view when this changes (a flow loaded) */
  fitKey?: string;
  label: string;
  children?: ReactNode;
}

export function FlowCanvas({nodes, edges, info, onNodesChange, onEdgesChange, onConnect, onNodeClick, onEdgeClick, onPaneClick, onNodeDragStop,
  onDropStep, scrollPans, fitKey, label, children}: FlowCanvasProps) {
  let {dark} = useTheme();
  let rf = useReactFlow();
  let latest = useRef({nodes, edges});
  latest.current = {nodes, edges};
  let wires: Wire[] = useMemo(() => edges.map(e => ({source: e.source, sourceHandle: e.sourceHandle, target: e.target, targetHandle: e.targetHandle})), [edges]);
  let specOf = useCallback((id: string) => {
    let n = latest.current.nodes.find(n => n.id === id);
    return n ? withControls(n.data.spec, n.data.def) : undefined;
  }, []);
  let nameOf = useCallback((id: string) => {
    let n = latest.current.nodes.find(x => x.id === id);
    return n ? stepTitle(n.data.spec, n.data.def) : id;
  }, []);
  let ctx: Ctx = useMemo(() => ({...info, wires, specOf, nameOf}), [info, wires, specOf, nameOf]);
  let isValidConnection = useCallback((c: Edge | Connection) => {
    let w = latest.current.edges.map(e => ({source: e.source, sourceHandle: e.sourceHandle, target: e.target, targetHandle: e.targetHandle}));
    return refuse(c, {...info, wires: w, specOf, nameOf}) == null;
  }, [info, specOf, nameOf]);
  let badEdges = useMemo(() => {
    let out = new Set<number>();
    (info.problems || []).forEach(p => {
      let at = problemPlace(p);
      at.edge != null && out.add(at.edge);
    });
    return out;
  }, [info.problems]);
  let shownEdges = useMemo(() => edges.map((e, i) => {
    let live = info.counts && ((info.counts[e.target]?.running || 0) > 0);
    let cls = badEdges.has(i) ? 'fu-edgebad' : live ? 'fu-edgelive' : undefined;
    return cls || live ? {...e, className: cls, animated: !!live} : e;
  }), [edges, badEdges, info.counts]);
  let readOnly = info.readOnly;
  return (
    <CanvasContext.Provider value={ctx}>
      <div className="fu-flowcanvas"
        onDragOver={e => {
          if (!readOnly && e.dataTransfer.types.includes('application/x-fusion-step')) {
            e.preventDefault();
            e.dataTransfer.dropEffect = 'copy';
          }
        }}
        onDrop={e => {
          let kind = e.dataTransfer.getData('application/x-fusion-step');
          if (!readOnly && kind && onDropStep) {
            e.preventDefault();
            onDropStep(kind, rf.screenToFlowPosition({x: e.clientX, y: e.clientY}));
          }
        }}>
        <ReactFlow<StepNode, WireEdge>
          nodes={nodes} edges={shownEdges} nodeTypes={NODE_TYPES}
          onNodesChange={onNodesChange} onEdgesChange={onEdgesChange} onConnect={readOnly ? undefined : onConnect}
          isValidConnection={isValidConnection}
          onNodeClick={(_, n) => onNodeClick?.(n.id)} onEdgeClick={(_, e) => onEdgeClick?.(e.id)} onPaneClick={() => onPaneClick?.()}
          onNodeDragStop={() => onNodeDragStop?.()}
          nodesDraggable={!readOnly} nodesConnectable={!readOnly} elementsSelectable edgesFocusable={!readOnly}
          deleteKeyCode={readOnly ? null : ['Backspace', 'Delete']} multiSelectionKeyCode={['Meta', 'Control', 'Shift']}
          selectionOnDrag={false} panOnScroll={!!scrollPans} zoomOnScroll={false} preventScrolling={!!scrollPans}
          zoomOnDoubleClick={false} connectionRadius={28} minZoom={0.2} maxZoom={2}
          fitView fitViewOptions={FIT} forceColorMode={dark ? 'dark' : 'light'}
          attributionPosition="bottom-left" aria-label={label}
          ariaLabelConfig={{'node.a11yDescription.default': 'Press Enter or Space to select the step; with it selected, the arrow keys move it.',
            'node.a11yDescription.keyboardDisabled': 'Press Enter or Space to select the step.'}}>
          <Background variant={BackgroundVariant.Dots} gap={20} size={1.4} />
          <Zoom />
          <FitOnLoad fitKey={fitKey} />
          <ConnectHint />
          {children}
        </ReactFlow>
      </div>
    </CanvasContext.Provider>
  );
}
