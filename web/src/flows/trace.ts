// One resource's path through a run, as Rivet's workflow history (vendor/rivet-workflow), so Rivet's layout draws it:
// the flow's steps in order, steps that run side by side as a join with a branch each, each with its item's state,
// tries and error. A step the resource never reached shows as waiting ("not reached"). No times: an item's
// made/changed times include its wait in the queue, so a duration would mislead (they're in the detail panel).
import type {EntryStatus, HistoryItem, WorkflowHistory, WorkflowState} from '../vendor/rivet-workflow/workflow-types';
import type {FlowDef, ItemInfo} from './model';
import {failureWords, itemState, plainWords} from './model';

/** The node a port reference (`node.port`) belongs to. */
const nodeOf = (ref: string) => ref.split('.')[0];

/** The flow's nodes in levels: each node one past the deepest node before it. */
export function levels(def: FlowDef): string[][] {
  let ids = def.nodes.map(n => n.id);
  let preds = new Map<string, string[]>(ids.map(id => [id, []]));
  for (let e of def.edges) {
    let from = nodeOf(e.from);
    let to = nodeOf(e.to);
    if (preds.has(to) && preds.has(from) && from !== to) {
      preds.get(to)!.push(from);
    }
  }
  let depth = new Map<string, number>();
  let visiting = new Set<string>();
  let at = (id: string): number => {
    let d = depth.get(id);
    if (d !== undefined) {
      return d;
    }
    if (visiting.has(id)) {
      return 0; // (a cycle: flows can't have one, but don't loop)
    }
    visiting.add(id);
    let mine = Math.max(-1, ...(preds.get(id) || []).map(at)) + 1;
    visiting.delete(id);
    depth.set(id, mine);
    return mine;
  };
  let out: string[][] = [];
  for (let id of ids) {
    (out[at(id)] ||= []).push(id);
  }
  return out.filter(Boolean);
}

export function entryStatus(state: string | undefined): EntryStatus {
  switch (state) {
    case 'done':
    case 'cached':
    case 'skipped':
      return 'completed';
    case 'running':
    case 'sharded':
      return 'running';
    case 'retry':
    case 'blocked':
      return 'retrying';
    case 'failed':
    case 'cancelled':
      return 'failed';
    default:
      return 'pending';
  }
}

/** What the run as a whole is, for this resource. */
function pathState(items: ItemInfo[]): WorkflowState {
  let s = items.map(i => entryStatus(i.state));
  // a failure first: Rivet marks failures in a workflow that isn't failed as handled
  if (s.includes('failed')) {
    return 'failed';
  }
  if (s.includes('running') || s.includes('retrying')) {
    return 'running';
  }
  if (items.length && s.every(x => x === 'completed')) {
    return 'completed';
  }
  return 'pending';
}

export interface TraceStep {
  node: string;
  item: ItemInfo | null;
}

/** The whole items of one resource (shards left out), by node. */
export function byNode(items: ItemInfo[]): Map<string, ItemInfo> {
  let m = new Map<string, ItemInfo>();
  for (let it of items) {
    if (!it.shard) {
      m.set(it.node, it);
    }
  }
  return m;
}

/** The entry id Rivet's nodes carry: the item's id, or `none:<node>` for a step not reached. */
export const entryId = (node: string, item: ItemInfo | null | undefined) => (item ? String(item.id) : `none:${node}`);

/** One resource's items in `def` as Rivet's history. `names` gives each node's title; `resource` the resource's name. */
export function toHistory(def: FlowDef, items: ItemInfo[], names: Record<string, string>, resource: string): WorkflowHistory {
  let registry: string[] = [];
  let reg = (name: string) => {
    let i = registry.indexOf(name);
    if (i < 0) {
      i = registry.push(name) - 1;
    }
    return i;
  };
  let found = byNode(items);
  let history: HistoryItem[] = [];
  let entry = (node: string, location: number[], key: string): HistoryItem => {
    let it = found.get(node) || null;
    let status = entryStatus(it?.state);
    let why = it ? plainWords(failureWords(it)) : '';
    return {
      key,
      entry: {
        id: entryId(node, it),
        location,
        kind: {type: 'step', data: {
          output: it ? (it.state === 'cached' ? 'done before' : it.state === 'skipped' ? 'skipped' : itemState(it.state).toLowerCase()) : 'not reached',
          ...(status === 'failed' && why ? {error: why} : {})
        }},
        dirty: false,
        status,
        retryCount: it && it.attempt > 1 ? it.attempt - 1 : undefined,
        error: status === 'failed' && why ? why : undefined
      }
    };
  };
  levels(def).forEach((level, i) => {
    if (level.length === 1) {
      let node = level[0];
      let at = reg(names[node] || node);
      history.push(entry(node, [at], names[node] || node));
      return;
    }
    let label = `Side by side (${level.length})`;
    let at = reg(label);
    let branches: Record<string, {status: 'pending' | 'running' | 'completed' | 'failed' | 'cancelled'; error?: string}> = {};
    let kids: HistoryItem[] = [];
    for (let node of level) {
      let name = names[node] || node;
      let h = entry(node, [at, reg(`${name} `), reg(name)], `${label}/${name} /${name}`);
      let st = h.entry.status;
      branches[`${name} `] = {status: st === 'completed' ? 'completed' : st === 'failed' ? 'failed' : st === 'pending' ? 'pending' : 'running',
        error: h.entry.error};
      kids.push(h);
    }
    let all = Object.values(branches).map(b => b.status);
    history.push({
      key: label,
      entry: {
        id: `level:${i}`,
        location: [at],
        kind: {type: 'join', data: {branches}},
        dirty: false,
        status: all.includes('failed') ? 'failed' : all.every(s => s === 'completed') ? 'completed' : all.includes('running') ? 'running' : 'pending'
      }
    }, ...kids);
  });
  return {workflowId: resource, state: pathState(items), nameRegistry: registry, history, input: resource};
}
