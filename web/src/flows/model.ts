// Flows (the engine's API, /api/flows…): the shapes it answers with, the port-type rules the canvas refuses wrong
// connections with (the table GET /api/flows/types serves, as PortType::accepts reads it), the words the pages use
// for steps, states, triggers and scopes, and turning a flow's JSON into the canvas's steps and connections and back.
// No React Flow here: the list page uses this without loading the canvas.
import {nowNames} from '../names';
import {get} from '../api';
import {timeOfDay} from '../format';

// --------------------------------------------------------------------------------------------- shapes

export interface Port {
  name: string;
  type: string;
  optional?: boolean;
  doc?: string;
}

/** What a node is for (unit RL): the core keeps each role's output its own way. */
export type Role = 'source' | 'meta' | 'derive' | 'extract' | 'make' | 'dataset' | 'output' | 'control' | 'query';

/** The roles in the palette's order, with their words. */
export const ROLES: [Role, string, string][] = [
  ['source', 'Sources', 'Bring things in'],
  ['meta', 'Metadata', 'What a file says about itself'],
  ['derive', 'Derive', 'Change the form: frames, thumbnails, parts'],
  ['extract', 'Extract', 'Read the meaning: speech, text, people, things'],
  ['make', 'Make', 'Make something new, kept with how it was made'],
  ['dataset', 'Datasets', 'Build data to train models'],
  ['output', 'Outputs', 'Send things out of Fusion'],
  ['control', 'Control', 'Steer the run'],
  ['query', 'Search and ask', 'Read what Fusion has; writes nothing'],
];

/** A role from the API (the names before RL too: step is derive, sink is output). */
export function roleOf(r: string | null | undefined): Role {
  if (r === 'step') return 'derive';
  if (r === 'sink') return 'output';
  return (ROLES.find(([id]) => id === r)?.[0]) || 'derive';
}

/** A step as GET /api/flows/steps describes it. */
export interface StepSpec {
  kind: string;
  version: number;
  title: string;
  doc: string;
  group: string;
  role: Role;
  inputs: Port[];
  outputs: Port[];
  params: JsonSchema;
  class: 'gpu' | 'cpu' | 'io' | 'remote';
  remote?: string | null;
  map_over?: string | null;
  /** made up here: the node's `each`, the input it is run on one element at a time (withControls) */
  each?: string | null;
  memo: boolean;
  gate: boolean;
  lane: string;
  ready: boolean;
  needs: string | null;
  /** made up here: the flow names a step this Fusion doesn't have (or the engine isn't running) */
  missing?: boolean;
}

export interface ToolGroup {
  group: string;
  title: string;
  doc: string;
  tools: {name: string; doc: string}[];
}

export interface JsonSchema {
  /** a list's usual values, offered as checkboxes (others typed in stay valid: the agent's tool groups) */
  'x-choices'?: string[];
  /** What each value of an `enum` is called in the form. */
  'x-names'?: Record<string, string>;
  /** With the format `step-place`: the step whose machines are listed. */
  'x-step'?: string;
  /** picked from a list the app knows ('flow': one of the workflows, for flow.call and the loops' body) */
  'x-pick'?: 'flow' | 'condition' | 'test' | 'ports';
  /** the types a port may have (`x-pick: 'ports'`) */
  'x-types'?: string[];
  /** the agent's tools by group, for its tool list */
  'x-tools'?: ToolGroup[];
  type?: string | string[];
  title?: string;
  description?: string;
  properties?: Record<string, JsonSchema>;
  required?: string[];
  enum?: unknown[];
  default?: unknown;
  minimum?: number;
  maximum?: number;
  exclusiveMinimum?: number;
  exclusiveMaximum?: number;
  minLength?: number;
  maxLength?: number;
  items?: JsonSchema;
  format?: string;
  [k: string]: unknown;
}

export interface TypeRow {
  name: string;
  resource: boolean;
  accepts: string[];
  element: string | null;
}

export interface TypeTable {
  types: TypeRow[];
  list?: string;
  mapped?: string;
}

export interface FlowNodeDef {
  id: string;
  step: string;
  version?: number;
  params?: Record<string, unknown>;
  when?: unknown;
  retry?: unknown;
  title?: string;
  [k: string]: unknown;
}

export interface FlowEdgeDef {
  from: string;
  to: string;
  when?: unknown;
  [k: string]: unknown;
}

export interface Position {
  x: number;
  y: number;
}

/** A flow, format 1 (rust/flow/README.md, "The flow format"). Unknown fields are kept as they are. */
export interface FlowDef {
  format: number;
  id: string;
  version: number;
  title: string;
  enabled: boolean;
  triggers: string[];
  takes?: unknown;
  nodes: FlowNodeDef[];
  edges: FlowEdgeDef[];
  limits?: {max_running?: number; priority?: number};
  budget?: {max_cost?: number; currency?: string};
  layout?: {nodes?: Record<string, Position>; [k: string]: unknown};
  [k: string]: unknown;
}

export interface Problem {
  at: string;
  code: string;
  message: string;
}

export interface RunSummary {
  id: string;
  state: string;
  trigger: string;
  created: number;
  finished: number | null;
}

/** A flow as GET /api/flows lists it. */
export interface FlowSummary {
  id: string;
  title?: string;
  version?: number;
  enabled?: boolean;
  triggers?: string[];
  takes?: unknown;
  nodes?: number;
  edges?: number;
  builtin?: boolean;
  read_only?: boolean;
  runs_by?: string | null;
  source: string;
  loaded: boolean;
  problems: Problem[];
  last_run?: RunSummary | null;
  live?: Live;
  path?: string;
  broken?: boolean;
}

/** The watcher's numbers for the built-in flow, by step. */
export interface Live {
  watching: boolean;
  paused?: boolean;
  nodes: Record<string, Record<string, unknown>>;
}

export interface Version {
  version: number;
  at: number;
  title: string;
  file: string;
}

/** GET /api/flows/{id} */
export interface FlowOne {
  flow: FlowDef;
  builtin: boolean;
  read_only: boolean;
  runs_by: string | null;
  source: string;
  history: Version[];
  problems: Problem[];
  runs: RunInfo[];
  live?: Live;
  path?: string;
}

export type Counts = Record<string, Record<string, number>>;

export interface RunInfo {
  id: string;
  flow: string;
  flow_version: number;
  trigger: string;
  scope: Scope | null;
  state: string;
  priority: number;
  counts: Counts;
  cursor?: unknown;
  budget?: unknown;
  spent?: number;
  created: number;
  started: number | null;
  finished: number | null;
  updated: number;
  error: string | null;
}

export interface Failure {
  class: string;
  needs?: string;
  retry_after_s?: number;
}

export interface ItemInfo {
  id: number;
  run: string;
  resource: number;
  node: string;
  shard: string;
  parent: number | null;
  state: string;
  lane: string;
  attempt: number;
  crashes: number;
  next_at: number | null;
  failure: Failure | null;
  error: string | null;
  progress: number | null;
  memo: string | null;
  created: number;
  updated: number;
  /** When its last try started (none before it ran, or on runs older than this build). */
  started?: number | null;
}

/** One node of a run, its items taken together (GET /api/flows/runs/{run}/steps). */
export interface StepStats {
  node: string;
  items: number;
  states: Record<string, number>;
  tries: number;
  retried: number;
  crashes: number;
  timed: number;
  mean_s: number | null;
  max_s: number | null;
  total_s: number | null;
  first_start: number | null;
  last_end: number | null;
  error: string | null;
  error_item: number | null;
}

/** A webhook's call, as kept with it. */
export interface HookCall {
  at: number;
  via: 'local' | 'tunnel' | 'test' | string;
  status: number;
  message: string;
  run?: string;
  items?: number[];
  bytes: number;
  peek?: string;
}

/** A webhook (GET /api/hooks): a call to its path starts its workflow, or lets items waiting at hook.wait go on. */
export interface Hook {
  id: string;
  flow: string;
  title: string;
  action: 'start' | 'resume' | 'event';
  scope?: Scope | null;
  enabled: boolean;
  /** the most calls taken in a minute; none: no limit */
  per_minute?: number | null;
  created: number;
  recent: HookCall[];
  path: string;
  last: HookCall | null;
  waiting?: number;
}

/** How long, in a few words, from seconds. */
export function seconds(s: number | null | undefined): string {
  if (s == null || !isFinite(s)) {
    return '—';
  }
  if (s < 1) {
    return `${Math.max(1, Math.round(s * 1000))} ms`;
  }
  if (s < 60) {
    return `${s < 10 ? s.toFixed(1) : Math.round(s)} s`;
  }
  if (s < 3600) {
    return `${Math.floor(s / 60)} min ${Math.round(s % 60)} s`;
  }
  return `${Math.floor(s / 3600)} h ${Math.round((s % 3600) / 60)} min`;
}

export type Scope =
  | {by: 'all'}
  | {by: 'collection'; id: number | string}
  | {by: 'search'; q: string}
  | {by: 'ids'; ids: string[]};

export interface NodePreview {
  entry: boolean;
  items: number;
  cached: number;
  lane: string;
}

export interface PlanPreview {
  flow: string;
  version: number;
  resources: number;
  taken: number;
  nodes: Record<string, NodePreview>;
  truncated: boolean;
}

export interface FlowSettings {
  enabled: boolean;
  classes: {gpu: number; cpu: number | null; io: number; remote: Record<string, number>; remote_default: number};
  gpu_with_whisper: boolean;
  keep_done_days: number;
  derived_dir: string;
  made_dir: string;
  /** The engine's limits (taken at once by a running engine). */
  max_parallel_runs: number;
  max_retries: number;
  retry_waits_s: number[];
  max_steps: number;
  [k: string]: unknown;
}

// --------------------------------------------------------------------------------------------- what the API knows

let stepsCache: Promise<StepSpec[]> | null = null;
let typesCache: Promise<Types> | null = null;

/** The steps this Fusion has (asked once a page load; `fresh` asks again). */
export function loadSteps(fresh?: boolean): Promise<StepSpec[]> {
  if (!stepsCache || fresh) {
    stepsCache = get<{steps: StepSpec[]}>('/api/flows/steps').then(d => d.steps || []);
    stepsCache.catch(() => {
      stepsCache = null;
    });
  }
  return stepsCache;
}

export function loadTypes(): Promise<Types> {
  if (!typesCache) {
    typesCache = get<TypeTable>('/api/flows/types').then(t => new Types(t));
    typesCache.catch(() => {
      typesCache = null;
    });
  }
  return typesCache;
}

// --------------------------------------------------------------------------------------------- port types

/** The input every step has besides its own (ADR-061): connected, the step runs only when a value comes to it. */
export const GO = 'go';

/** A node's step as the canvas shows it: with the `go` input, and with its outputs as lists when it is run for each
 * element of an input (its `each`), as the engine reads them. */
export function withControls(from: StepSpec, def?: FlowNodeDef): StepSpec {
  let spec = withOwnPorts(from, def);
  let each = def && typeof def.each === 'string' && def.each ? def.each : null;
  let inputs = spec.inputs.some(p => p.name === GO) ? spec.inputs
    : [...spec.inputs, {name: GO, type: 'Signal', optional: true, doc: 'connect a branch here: the step runs only when a value comes'}];
  let outputs = each ? spec.outputs.map(p => ({...p, type: listOf(p.type) ? p.type : `List<${p.type}>`})) : spec.outputs;
  return {...spec, inputs, outputs, each};
}

/** The ports a node names itself, when its step lets it (the Python node's `inputs` and `outputs`), in place of the
 * step's; the item's own port stays. The engine reads them the same way (`Step::fitted`). */
export function withOwnPorts(spec: StepSpec, def?: FlowNodeDef): StepSpec {
  let props = (spec.params as JsonSchema | undefined)?.properties;
  let mine = (key: 'inputs' | 'outputs') => {
    let v = props?.[key]?.['x-pick'] === 'ports' ? (def?.params as Record<string, unknown> | undefined)?.[key] : null;
    let ports = Array.isArray(v) ? v.filter(p => p && typeof p === 'object' && typeof p.name === 'string' && p.name) : [];
    return ports.length ? ports.map(p => ({name: p.name, type: p.type || 'Any', optional: !!p.optional, doc: ''})) : null;
  };
  let inputs = mine('inputs');
  let outputs = mine('outputs');
  if (!inputs && !outputs) {
    return spec;
  }
  return {
    ...spec,
    inputs: inputs ? [...inputs, ...spec.inputs.filter(p => p.name === 'resource')] : spec.inputs,
    outputs: outputs ?? spec.outputs
  };
}

/** `List<T>` → `T` (null: not a list). */
export function listOf(t: string): string | null {
  let m = /^List<(.*)>$/i.exec(t.trim());
  return m ? m[1].trim() : null;
}

/** Which input takes which output: GET /api/flows/types for single types, and the list rule it states (`List<T>`
 * takes `List<U>`, or a single `U`, when `T` takes `U`). The same answers as PortType::accepts. */
export class Types {
  rows: Map<string, TypeRow>;

  constructor(t: TypeTable) {
    this.rows = new Map((t.types || []).map(r => [r.name, r]));
  }

  accepts(to: string, from: string): boolean {
    if (to === from || to === 'Any' || from === 'Any') {
      return true;
    }
    let ti = listOf(to);
    let fi = listOf(from);
    if (ti != null) {
      return this.accepts(ti, fi ?? from);
    }
    if (fi != null) {
      return to === 'Signal' || to === 'Json';  // (only these take a whole list into a single input)
    }
    return !!this.rows.get(to)?.accepts.includes(from);
  }

  /** One element of a type a step can map over: a list's items, a frame set's frames, a mailbox's messages. */
  element(t: string): string | null {
    return listOf(t) ?? this.rows.get(t)?.element ?? null;
  }

  /** An input a step maps over (in parts) also takes a type whose element it takes. */
  acceptsMapped(to: string, from: string): boolean {
    let el = this.element(from);
    return this.accepts(to, from) || (el != null && this.accepts(to, el));
  }

  isResource(t: string): boolean {
    return !!this.rows.get(t)?.resource;
  }

  /** An input the resource itself fills when nothing is connected to it. */
  fedByResource(t: string): boolean {
    return this.isResource(t) || t === 'File';
  }

  /** What an input of this type takes, in a few words. */
  takes(t: string): string {
    let inner = listOf(t);
    if (inner != null) {
      return `a list of ${this.takes(inner)} (or one at a time)`;
    }
    if (t === 'Any' || t === 'Signal' || t === 'Json') {
      return 'anything';
    }
    let names = (this.rows.get(t)?.accepts || [t]).filter(n => n !== 'Any');
    if (names.length <= 1) {
      return names[0] || t;
    }
    let shown = names.slice(0, 4);
    return names.length > 4 ? `${shown.join(', ')} and ${names.length - 4} more` : `${shown.slice(0, -1).join(', ')} or ${shown[shown.length - 1]}`;
  }
}

/** The colour family of a type (the handle's colour; the type's name is always written beside it too). */
export function typeFamily(t: string): string {
  let inner = listOf(t) ?? t;
  if (['Resource', 'File', 'Audio', 'Video', 'Image', 'Sequence', 'Document', 'Email', 'Mailbox', 'WebPage'].includes(inner)) {
    return 'resource';
  }
  if (['Pcm', 'Spans', 'Scenes', 'FrameSet', 'Pages', 'Voiceprints', 'Embedding', 'Detections'].includes(inner)) {
    return 'signal-data';
  }
  if (['Transcript', 'Text', 'TextBlocks', 'Passages', 'Prompt', 'Answer'].includes(inner)) {
    return 'text';
  }
  if (['Facts', 'Tags', 'Speakers', 'Entities', 'Json'].includes(inner)) {
    return 'facts';
  }
  if (['Selection', 'Collection', 'Examples', 'DatasetVersion'].includes(inner)) {
    return 'set';
  }
  if (inner === 'Signal') {
    return 'pulse';
  }
  return 'any';
}

// --------------------------------------------------------------------------------------------- connections

export interface Wire {
  source: string;
  sourceHandle?: string | null;
  target: string;
  targetHandle?: string | null;
}

export interface WireContext {
  specOf: (nodeId: string) => StepSpec | undefined;
  nameOf: (nodeId: string) => string;
  wires: Wire[];
  types: Types | null;
}

/** Why a connection can't be made (null: it can): the type the input takes, a second connection into an input that
 * isn't a list, a loop, the same connection twice. The engine refuses the same when a flow is saved. */
export function refuse(c: Wire, ctx: WireContext): string | null {
  if (!c.sourceHandle || !c.targetHandle) {
    return 'Connect an output (right side of a step) to an input (left side).';
  }
  if (c.source === c.target) {
    return "A step can't feed itself.";
  }
  let from = ctx.specOf(c.source)?.outputs.find(p => p.name === c.sourceHandle);
  let toSpec = ctx.specOf(c.target);
  let to = toSpec?.inputs.find(p => p.name === c.targetHandle);
  if (!from || !to || !toSpec) {
    return "That isn't one of the steps' ports.";
  }
  if (ctx.types && from.type !== '?' && to.type !== '?') {
    let mapped = toSpec.map_over === to.name || toSpec.each === to.name;
    let ok = mapped ? ctx.types.acceptsMapped(to.type, from.type) : ctx.types.accepts(to.type, from.type);
    if (!ok) {
      return `“${to.name}” takes ${to.type}, not ${from.type} (it takes ${ctx.types.takes(to.type)}).`;
    }
  }
  if (ctx.wires.some(w => w.source === c.source && w.sourceHandle === c.sourceHandle && w.target === c.target && w.targetHandle === c.targetHandle)) {
    return 'These two are connected already.';
  }
  if (!listOf(to.type) && to.name !== GO && ctx.wires.some(w => w.target === c.target && w.targetHandle === c.targetHandle)) {
    return `“${to.name}” takes one connection and has one: remove it first (only a List input takes several).`;
  }
  let loop = pathBetween(c.target, c.source, ctx.wires);
  if (loop) {
    return `That would make a loop: ${[c.source, ...loop].map(ctx.nameOf).join(' → ')}.`;
  }
  return null;
}

/** The steps from `from` to `to` along the connections (null: `to` can't be reached). */
function pathBetween(from: string, to: string, wires: Wire[]): string[] | null {
  let next = new Map<string, string[]>();
  for (let w of wires) {
    next.set(w.source, [...(next.get(w.source) || []), w.target]);
  }
  let seen = new Set<string>();
  let walk = (at: string): string[] | null => {
    if (at === to) {
      return [at];
    }
    if (seen.has(at)) {
      return null;
    }
    seen.add(at);
    for (let n of next.get(at) || []) {
      let p = walk(n);
      if (p) {
        return [at, ...p];
      }
    }
    return null;
  };
  return walk(from);
}

// --------------------------------------------------------------------------------------------- the flow and the canvas

/** `"node.port"` → [node, port]. */
export function endOf(s: unknown): [string, string] {
  if (s && typeof s === 'object') {
    let o = s as {node?: string; port?: string};
    return [String(o.node || ''), String(o.port || '')];
  }
  let t = String(s || '');
  let i = t.indexOf('.');
  return i < 0 ? [t, ''] : [t.slice(0, i), t.slice(i + 1)];
}

/** Places for steps the flow doesn't place (layers left to right by how far along they are). */
export function arrange(ids: string[], edges: [string, string][]): Record<string, Position> {
  let into = new Map<string, number>(ids.map(i => [i, 0]));
  let next = new Map<string, string[]>();
  for (let [a, b] of edges) {
    if (into.has(a) && into.has(b)) {
      into.set(b, (into.get(b) || 0) + 1);
      next.set(a, [...(next.get(a) || []), b]);
    }
  }
  let depth = new Map<string, number>();
  let queue = ids.filter(i => !into.get(i));
  queue.forEach(i => depth.set(i, 0));
  while (queue.length) {
    let at = queue.shift()!;
    for (let b of next.get(at) || []) {
      depth.set(b, Math.max(depth.get(b) || 0, (depth.get(at) || 0) + 1));
      into.set(b, (into.get(b) || 0) - 1);
      if (!into.get(b)) {
        queue.push(b);
      }
    }
  }
  let deepest = Math.max(0, ...depth.values());
  ids.forEach(i => !depth.has(i) && depth.set(i, deepest + 1));  // (in a loop)
  let layers = new Map<number, string[]>();
  ids.forEach(i => layers.set(depth.get(i)!, [...(layers.get(depth.get(i)!) || []), i]));
  let out: Record<string, Position> = {};
  let prevY = new Map<string, number>();
  for (let d of [...layers.keys()].sort((a, b) => a - b)) {
    let layer = layers.get(d)!;
    // (each under the steps that feed it, as far as it can be)
    let want = (i: string) => {
      let ys = edges.filter(([, b]) => b === i).map(([a]) => prevY.get(a)).filter((y): y is number => y != null);
      return ys.length ? ys.reduce((s, y) => s + y, 0) / ys.length : 0;
    };
    layer.sort((a, b) => want(a) - want(b));
    let gap = 150;
    let top = -((layer.length - 1) * gap) / 2;
    layer.forEach((i, k) => {
      out[i] = {x: d * 340, y: Math.round(top + k * gap)};
      prevY.set(i, out[i].y);
    });
  }
  return out;
}

/** A flow written out the way the engine writes it, to tell whether two are the same (its version aside). */
export function sameness(f: FlowDef): string {
  let g: any = normalize(f);
  delete g.version;
  return canonical(g);
}

export function normalize(f: FlowDef): FlowDef {
  return {
    ...f,
    nodes: f.nodes.map(n => ({...n, params: n.params && typeof n.params === 'object' ? n.params : {}})),
    edges: f.edges.map(e => ({...e}))
  };
}

export function canonical(v: unknown): string {
  if (Array.isArray(v)) {
    return '[' + v.map(canonical).join(',') + ']';
  }
  if (v && typeof v === 'object') {
    let o = v as Record<string, unknown>;
    return '{' + Object.keys(o).filter(k => o[k] !== undefined).sort().map(k => JSON.stringify(k) + ':' + canonical(o[k])).join(',') + '}';
  }
  return JSON.stringify(v ?? null);
}

/** An id for a new step of a kind: its last word (`meta.probe` → `probe`), numbered when taken. */
export function newNodeId(kind: string, taken: Set<string>): string {
  let base = (kind.split('.').pop() || 'step').replace(/[^A-Za-z0-9_-]/g, '_').slice(0, 56) || 'step';
  if (!taken.has(base)) {
    return base;
  }
  for (let n = 2; ; n++) {
    if (!taken.has(`${base}-${n}`)) {
      return `${base}-${n}`;
    }
  }
}

/** A flow id from a name: lower case, digits, - and _ (at most 64). */
export function flowIdFrom(name: string): string {
  return name.toLowerCase().normalize('NFKD').replace(/[̀-ͯ]/g, '').replace(/[^a-z0-9_-]+/g, '-')
    .replace(/^-+|-+$/g, '').replace(/^[_-]+/, '').slice(0, 64) || '';
}

export const RESERVED = ['transcription', 'runs', 'steps', 'types', 'settings', 'validate', 'comfyui', 'new', 'engine', 'hooks'];

export function flowIdProblem(id: string, taken: string[]): string | null {
  if (!id) {
    return 'Give it a name.';
  }
  if (!/^[a-z0-9][a-z0-9_-]{0,63}$/.test(id)) {
    return 'Lower-case letters, digits, - and _ only (up to 64), starting with a letter or digit.';
  }
  if (RESERVED.includes(id)) {
    return `“${id}” is a word the app uses: choose another.`;
  }
  if (taken.includes(id)) {
    return `There's a flow “${id}” already: choose another name or open that one.`;
  }
  return null;
}

/** A step this Fusion doesn't have, made up from the connections the flow draws to and from it. */
export function missingSpec(node: FlowNodeDef, edges: FlowEdgeDef[]): StepSpec {
  let ins = new Set<string>();
  let outs = new Set<string>();
  for (let e of edges) {
    let [fn, fp] = endOf(e.from);
    let [tn, tp] = endOf(e.to);
    if (fn === node.id) {
      outs.add(fp);
    }
    if (tn === node.id) {
      ins.add(tp);
    }
  }
  return {
    kind: node.step, version: node.version || 1, title: node.step, doc: '', group: '', role: 'derive',
    inputs: [...ins].map(name => ({name, type: '?'})), outputs: [...outs].map(name => ({name, type: '?'})),
    params: {type: 'object', properties: {}}, class: 'io', memo: false, gate: false, lane: '', ready: false, needs: null, missing: true
  };
}

// --------------------------------------------------------------------------------------------- words

const GROUP_WORDS: Record<string, string> = {
  'take-in': 'Take in', outputs: 'Outputs', organise: 'Organise', organize: 'Organise', ask: 'Ask', make: 'Make',
  datasets: 'Datasets', external: 'Outside services', plugins: 'Plugins', control: 'Control',
  sources: 'Sources', pipeline: 'Transcription', metadata: 'Metadata', files: 'Files', audio: 'Sound', video: 'Video',
  image: 'Pictures', document: 'Documents', email: 'Mail', web: 'Web', text: 'Text', index: 'Search index',
  graph: 'Knowledge graph', people: 'People'
};

/** `take-in/metadata` → ['Take in', 'Metadata']. */
export function groupWords(group: string): [string, string] {
  let [top, sub] = (group || 'other').split('/');
  let say = (w: string) => GROUP_WORDS[w] || (w ? w[0].toUpperCase() + w.slice(1).replace(/[-_]/g, ' ') : 'Other');
  return [say(top), sub ? say(sub) : ''];
}

/** API text, in the app's words (it says "pipeline" where the app says "transcription"). */
export function plainWords(s: string | null | undefined): string {
  return nowNames(String(s || ''))
    .replace(/\(today's pipeline\)/gi, '')
    .replace(/today's pipeline/gi, "today's transcription")
    .replace(/\bthe pipeline\b/gi, 'transcription')
    .replace(/\bpipeline\b/gi, 'transcription')
    .replace(/\s+\)/g, ')')
    .replace(/\s{2,}/g, ' ')
    .trim();
}

/** A flow's name as shown. */
export function flowName(f: {id: string; title?: string; builtin?: boolean} | null | undefined): string {
  if (!f) {
    return '';
  }
  return plainWords(f.title) || f.id;
}

export function stepTitle(spec: StepSpec | undefined, node?: FlowNodeDef): string {
  return plainWords(node?.title) || plainWords(spec?.title) || node?.step || spec?.kind || 'Step';
}

export const ITEM_STATES: [string, string][] = [
  ['running', 'Running'], ['waiting', 'Waiting for you'], ['failed', 'Failed'], ['blocked', 'Blocked'],
  ['retry', 'Trying again soon'], ['ready', 'Ready'], ['pending', 'Waiting for earlier steps'], ['sharded', 'In parts'],
  ['done', 'Done'], ['cached', 'Done before'], ['skipped', 'Skipped'], ['cancelled', 'Cancelled']
];

const ITEM_WORDS = Object.fromEntries(ITEM_STATES);

export function itemState(s: string): string {
  return ITEM_WORDS[s] || s;
}

/** The tone of an item's state: good, warn, bad, info or plain. */
export function itemTone(s: string): string {
  return ({done: 'good', cached: 'good', skipped: '', running: 'info', ready: '', pending: '', sharded: 'info', waiting: 'warn',
    retry: 'warn', blocked: 'warn', failed: 'bad', cancelled: ''} as Record<string, string>)[s] ?? '';
}

export const RUN_STATES: [string, string][] = [
  ['running', 'Running'], ['paused', 'Paused'], ['cancelling', 'Stopping'], ['done', 'Done'], ['cancelled', 'Cancelled'], ['failed', 'Failed']
];

export function runState(s: string): string {
  return Object.fromEntries(RUN_STATES)[s] || s;
}

export function runTone(s: string): string {
  return ({running: 'info', paused: 'warn', cancelling: 'warn', done: 'good', cancelled: '', failed: 'bad'} as Record<string, string>)[s] ?? '';
}

export function runActive(s: string): boolean {
  return s === 'running' || s === 'paused' || s === 'cancelling';
}

export interface Tally {
  total: number;
  /** done, done before, skipped */
  finished: number;
  states: Record<string, number>;
}

/** A run's items over all its steps, by state. */
export function tally(counts: Counts | null | undefined): Tally {
  let states: Record<string, number> = {};
  for (let row of Object.values(counts || {})) {
    for (let [s, n] of Object.entries(row || {})) {
      states[s] = (states[s] || 0) + Math.max(0, Number(n) || 0);
    }
  }
  let total = Object.values(states).reduce((a, b) => a + b, 0);
  let finished = (states.done || 0) + (states.cached || 0) + (states.skipped || 0);
  return {total, finished, states};
}

/** Items that a retry takes again (failed, cancelled, trying again, blocked). */
export function retryable(t: Tally): number {
  return (t.states.failed || 0) + (t.states.cancelled || 0) + (t.states.retry || 0) + (t.states.blocked || 0);
}

const EVERY_UNITS: Record<string, [string, string]> = {s: ['second', 'seconds'], m: ['minute', 'minutes'], h: ['hour', 'hours'], d: ['day', 'days']};

export const DAYS: [string, string][] = [['mon', 'Monday'], ['tue', 'Tuesday'], ['wed', 'Wednesday'], ['thu', 'Thursday'], ['fri', 'Friday'], ['sat', 'Saturday'], ['sun', 'Sunday']];

/** The days in `at 08:00 on mon,fri`: every day when it names none. */
export function atParts(spec: string): {time: string; days: string[]; none: boolean} | null {
  let m = /^\s*at\s+(\d\d:\d\d)(?:\s+on\s+([a-z,\s]+?))?(\s+none)?\s*$/.exec(spec);
  return m && {time: m[1], days: m[2] ? m[2].split(',').map(d => d.trim()) : DAYS.map(([k]) => k), none: !!m[3]};
}

export function atSpec(time: string, days: string[], none: boolean): string {
  let on = DAYS.map(([k]) => k).filter(k => days.includes(k));
  return `at ${time}${on.length && on.length < 7 ? ` on ${on.join(',')}` : ''}${none ? ' none' : ''}`;
}

/** Days in words: "every day", "on weekdays", "on Monday and Friday". */
export function daysWords(days: string[]): string {
  let on = DAYS.filter(([k]) => days.includes(k));
  if (!on.length || on.length === 7) {
    return 'every day';
  }
  let keys = on.map(([k]) => k).join();
  if (keys === 'mon,tue,wed,thu,fri') {
    return 'on weekdays';
  }
  let names = on.map(([, l]) => l);
  return `on ${names.length === 1 ? names[0] : `${names.slice(0, -1).join(', ')} and ${names[names.length - 1]}`}`;
}

/** `every 6h` → "Every 6 hours"; `at 08:00 on mon` → "At 08:00 on Monday". */
export function everyWords(spec: string): string {
  let at = atParts(spec);
  if (at) {
    return `At ${at.time} ${daysWords(at.days)}${at.none ? ', with no item' : ''}`;
  }
  let m = /^\s*every\s*(\d+)\s*([smhd])\s*(none)?\s*$/.exec(spec);
  if (!m) {
    return spec;
  }
  let n = Number(m[1]);
  let [one, many] = EVERY_UNITS[m[2]];
  let every = n === 1 ? `Every ${one}` : `Every ${n} ${many}`;
  // `every 5m none`: once with no item each time (ADR-113)
  return m[3] ? `${every}, with no item` : every;
}

export function triggerWords(t: string, stepName?: (kind: string) => string): string {
  if (t === 'manual') {
    return 'By hand';
  }
  if (t === 'media.added') {
    return 'As recordings are added';
  }
  if (t === 'media.transcribed') {
    return 'As recordings are transcribed';
  }
  if (t === 'resource.added') {
    return 'As other files are added';
  }
  if (t.startsWith('step.done:')) {
    let kind = t.slice('step.done:'.length);
    return `After “${stepName ? stepName(kind) : kind}” runs in another flow`;
  }
  if (t.startsWith('schedule:')) {
    return everyWords(t.slice('schedule:'.length));
  }
  if (t === 'tag.added') {
    return 'When a file gets any tag';
  }
  if (t.startsWith('tag.added:')) {
    return `When a file is tagged “${t.slice('tag.added:'.length)}”`;
  }
  if (t.startsWith('event:')) {
    return `On the event “${t.slice('event:'.length)}”`;
  }
  if (t === 'hook' || t.startsWith('hook:')) {
    return t === 'hook' ? 'By a webhook' : `By webhook ${t.slice('hook:'.length)}`;
  }
  return t;
}

/** How a flow starts, in a few words. */
export function startsWords(triggers: string[] | undefined): string {
  let t = triggers || [];
  let own = t.filter(x => x !== 'manual');
  if (!own.length) {
    return 'Runs when you start it';
  }
  return own.map(x => triggerWords(x)).join('; ');
}

export function scopeWords(s: Scope | null | undefined, collectionName?: (id: number | string) => string): string {
  if (!s) {
    return 'as they come';
  }
  if (s.by === 'all') {
    return 'everything';
  }
  if (s.by === 'collection') {
    return `the collection ${collectionName ? collectionName(s.id) : s.id}`;
  }
  if (s.by === 'search') {
    return `the search “${s.q}”`;
  }
  if (s.by === 'ids') {
    return s.ids.length === 1 ? '1 chosen' : `${s.ids.length} chosen`;
  }
  return 'some';
}

const KINDS: Record<string, string> = {audio: 'audio', video: 'video', image: 'pictures', sequence: 'picture sequences',
  document: 'documents', email: 'mail', mailbox: 'mailboxes', webpage: 'web pages', archive: 'archives', other: 'other files'};

/** What a flow takes (its `takes`), in a few words. */
export function takesWords(t: unknown): string {
  if (!t || (t as any).op === 'always') {
    return 'Takes everything';
  }
  let p = t as {op?: string; any?: string[]};
  if (p.op === 'kind' && Array.isArray(p.any) && p.any.length) {
    let names = p.any.map(k => KINDS[k] || k);
    let said = names.length === 1 ? names[0] : `${names.slice(0, -1).join(', ')} and ${names[names.length - 1]}`;
    return `Takes ${said}`;
  }
  return 'Takes some (its rule is in the flow’s JSON)';
}

export const TAKE_KINDS: [string, string][] = [['audio', 'Audio'], ['video', 'Video'], ['image', 'Pictures'], ['sequence', 'Picture sequences'],
  ['document', 'Documents'], ['email', 'Mail'], ['webpage', 'Web pages']];

export function laneWords(lane: string): string {
  if (lane === 'gpu') {
    return 'the GPU (one at a time; waits while transcribing)';
  }
  if (lane === 'cpu') {
    return 'the CPU';
  }
  if (lane === 'io') {
    return 'files and the network';
  }
  if (lane.startsWith('remote:')) {
    let server = lane.slice('remote:'.length);
    return server === 'watcher' ? 'the watcher’s queue' : `the service ${server}`;
  }
  return lane;
}

const MODEL_PROVIDERS = ['fusion', 'openai', 'azure', 'anthropic', 'openrouter', 'ollama', 'lmstudio', 'custom'];

/** The server a blocked item waits for when it isn't answering at all (`<server>:down`, ADR-029), else null. */
export function downServer(it: Pick<ItemInfo, 'failure' | 'state'>): string | null {
  let needs = it.state === 'blocked' && it.failure?.class === 'blocked' ? it.failure.needs || '' : '';
  return needs.endsWith(':down') && needs.length > ':down'.length ? needs.slice(0, -':down'.length) : null;
}

/** A server that isn't answering, in plain words, and where it's set. */
export function serverWords(server: string): {name: string; where: string} {
  if (server === 'llm:main') {
    return {name: 'the AI model server', where: 'Settings › Models'};
  }
  if (server.startsWith('llm:')) {
    let rest = server.slice('llm:'.length);
    let at = rest.indexOf('@');
    if (at > 0) {
      return {name: `the ${rest.slice(0, at)} server at ${rest.slice(at + 1)}`, where: 'the step’s settings'};
    }
    return MODEL_PROVIDERS.includes(rest) ? {name: `the ${rest} server`, where: 'the step’s settings'}
      : {name: `the model endpoint “${rest}”`, where: 'Settings › Search and chats › Models'};
  }
  return {name: `the service ${server}`, where: ''};
}

/** Why an item stopped, and what to do about it. */
export function failureWords(it: Pick<ItemInfo, 'failure' | 'error' | 'state' | 'next_at'>): string {
  let f = it.failure;
  let err = (it.error || '').trim();
  if (it.state === 'waiting') {
    return 'A review step: approve it to go on, or reject it.';
  }
  if (!f) {
    return err;
  }
  let down = downServer(it);
  if (down) {
    let {name, where} = serverWords(down);
    return `Waiting for ${name} to answer: it isn’t running, or can’t be reached. Start it${where ? ` or check it in ${where}` : ''}; `
      + 'these items go on by themselves once it answers (no retry needed).';
  }
  if (f.class === 'blocked') {
    let needs = f.needs || 'something';
    let todo = needs === 'ffprobe' || needs === 'ffmpeg' ? 'Install ffmpeg (it brings ffprobe); it goes on by itself.'
      : needs === 'budget' ? "The run has spent its budget: raise it in the flow's settings, then retry."
      : `It goes on by itself once ${needs} is back (looked at every 10 minutes).`;
    return `Needs ${needs}. ${todo}`;
  }
  if (f.class === 'transient' || f.class === 'rate_limited') {
    let when = it.next_at ? timeOfDay(it.next_at) : '';
    return `${err || 'A passing problem'}${when && it.state === 'retry' ? ` (trying again at ${when})` : ''}`;
  }
  if (f.class === 'crash') {
    return `The step crashed${err ? `: ${err}` : ''}. Retry it; after two crashes it's left failed.`;
  }
  if (f.class === 'cancelled') {
    return err || 'Cancelled';
  }
  return err || 'Failed';
}

/** What to do about a problem the engine found in a flow. */
export function problemTodo(p: Problem): string {
  switch (p.code) {
    case 'unconnected': return "Connect an output to it, or remove the step.";
    case 'type': return 'Remove the connection and connect an output of a type it takes.';
    case 'second_edge': return 'Remove one of the connections into that input.';
    case 'cycle': return 'Remove a connection so the steps don’t go round in a loop.';
    case 'unknown_step': return 'This Fusion doesn’t have that step (a plugin may be missing): remove the step, or add what it needs.';
    case 'unknown_port': return 'The step’s ports changed: remove the connection and connect it again.';
    case 'unknown_node': return 'The connection names a step that isn’t there: remove it.';
    case 'version': return 'The step changed since the flow was made: choose “Use this version” in its panel, then save.';
    case 'params': return 'Change that setting in the step’s panel.';
    case 'nodes': return 'Add a step from the list on the left.';
    case 'id': return 'Use lower-case letters, digits, - and _.';
    case 'duplicate_node': return 'Rename one of the steps.';
    case 'duplicate_edge': return 'Remove one of the two connections.';
    case 'predicate': return 'Fix the rule in “Only when” (or the JSON).';
    case 'trigger': return 'Fix the schedule: every and a number with s, m, h or d (every 6h), or at and a time (at 08:00 on mon,fri).';
    case 'json': case 'format': return 'Fix the JSON.';
    default: return '';
  }
}

/** The step (and port) a problem is about, from its `at` (`nodes.ocr.params.x`, `nodes.ocr.file`, `edges[2] a.b -> c.d`). */
export function problemPlace(p: Problem): {node?: string; port?: string; edge?: number} {
  let m = /^nodes\.([A-Za-z0-9_-]+)(?:\.([A-Za-z0-9_]+))?/.exec(p.at);
  if (m) {
    let rest = m[2];
    return {node: m[1], port: rest && !['params', 'when', 'retry', 'version'].includes(rest) ? rest : undefined};
  }
  let e = /^edges\[(\d+)\]/.exec(p.at);
  if (e) {
    return {edge: Number(e[1])};
  }
  return {};
}
