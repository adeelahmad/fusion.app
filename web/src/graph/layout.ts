// Pure graph helpers for the map (ported from KnowledgeEngine's graphLayout.ts and fitted to Fusion's links):
// traversal (BFS / DFS) with depth and direction, tidy-tree and radial positions, next steps for walking the graph,
// Louvain clustering with small groups dissolved into "Loose ends", shortest paths and PageRank.
import {hierarchy, pack, stratify, tree} from 'd3-hierarchy';

export type Direction = 'any' | 'out' | 'in';
export type Traversal = 'bfs' | 'dfs';
export type TreeOrientation = 'td' | 'lr' | 'radial';

export interface Link {
  id: string;
  source: string;
  target: string;
  kind: string;
  label: string;
  weight: number;
  relation_id?: number;
  /** A two-way kind of link ("is married to"): it has no direction. */
  both?: boolean;
  valid_from?: string | null;
  valid_to?: string | null;
  confidence?: number | null;
}

/** Talked with, "mentioned with", "maybe the same" and the kinds of link marked two-way have no direction: walks
 * follow them either way. */
export const undirected = (l: Link) => !!l.both || l.kind === 'talk' || l.kind === 'same' || l.label === 'mentioned with';

/** A node's size grows with the square root of its links, so a circle's area tracks them. */
export const nodeRadius = (degree: number): number => Math.min(3 + 2 * Math.sqrt(degree), 36);

export interface Hop {to: string; link: Link}

/** Neighbours per node, one entry per neighbour (the first link wins), sorted by `order`. Self-loops are skipped. */
export function adjacency(links: Link[], direction: Direction, order: (a: string, b: string) => number): Map<string, Hop[]> {
  let adj = new Map<string, Hop[]>();
  let seen = new Map<string, Set<string>>();
  let add = (a: string, b: string, link: Link) => {
    if (a === b) {
      return;
    }
    let s = seen.get(a) ?? seen.set(a, new Set()).get(a)!;
    if (s.has(b)) {
      return;
    }
    s.add(b);
    (adj.get(a) ?? adj.set(a, []).get(a)!).push({to: b, link});
  };
  for (let l of links) {
    let both = undirected(l);
    if (direction !== 'in' || both) {
      add(l.source, l.target, l);
    }
    if (direction !== 'out' || both) {
      add(l.target, l.source, l);
    }
  }
  for (let list of adj.values()) {
    list.sort((x, y) => order(x.to, y.to));
  }
  return adj;
}

/** Every node reachable from `start`. */
export function reach(start: string, adj: Map<string, Hop[]>): Set<string> {
  let seen = new Set([start]);
  let queue = [start];
  for (let head = 0; head < queue.length; head++) {
    for (let {to} of adj.get(queue[head]) ?? []) {
      if (!seen.has(to)) {
        seen.add(to);
        queue.push(to);
      }
    }
  }
  return seen;
}

/** Every link between each pair of nodes, both directions, self-loops skipped. */
export function linksByPair(links: Link[]): Map<string, Map<string, Link[]>> {
  let out = new Map<string, Map<string, Link[]>>();
  let add = (a: string, b: string, l: Link) => {
    let m = out.get(a) ?? out.set(a, new Map()).get(a)!;
    (m.get(b) ?? m.set(b, []).get(b)!).push(l);
  };
  for (let l of links) {
    if (l.source === l.target) {
      continue;
    }
    add(l.source, l.target, l);
    add(l.target, l.source, l);
  }
  return out;
}

export const HUB_NEIGHBOURS = 25;
export const NEXT_STEPS_SHOWN = 7;

export interface NextStep {
  id: string;
  /** Every link between the current node and this one, heaviest first. */
  links: Link[];
  /** Recordings both are in. */
  shared: number;
  /** The links' weights summed (a link's weight grows each time it's said). */
  weight: number;
  /** How many nodes this one links to in the view. */
  neighbours: number;
  hub: boolean;
}

/**
 * Next steps from `current`: neighbours ranked by shared recordings, then link weight, then name. Nodes linked to
 * more than HUB_NEIGHBOURS others are hubs and go last, in `more`, after the others beyond the first seven. Nodes
 * in `exclude` (the trail) are left out.
 */
export function nextSteps(current: string, pairs: Map<string, Map<string, Link[]>>, recsOf: (id: string) => number[] | undefined,
  nameOf: (id: string) => string, exclude: Set<string>): {choices: NextStep[]; more: NextStep[]} {
  let mine = new Set(recsOf(current) ?? []);
  let steps: NextStep[] = [];
  for (let [id, pairLinks] of pairs.get(current) ?? []) {
    if (exclude.has(id)) {
      continue;
    }
    let neighbours = pairs.get(id)?.size ?? 0;
    let links = [...pairLinks].sort((a, b) => (b.weight ?? 1) - (a.weight ?? 1));
    steps.push({
      id, links,
      shared: (recsOf(id) ?? []).filter(d => mine.has(d)).length,
      weight: links.reduce((t, l) => t + (l.weight ?? 1), 0),
      neighbours,
      hub: neighbours > HUB_NEIGHBOURS
    });
  }
  steps.sort((a, b) => b.shared - a.shared || b.weight - a.weight || nameOf(a.id).localeCompare(nameOf(b.id)));
  let plain = steps.filter(s => !s.hub);
  return {choices: plain.slice(0, NEXT_STEPS_SHOWN), more: [...plain.slice(NEXT_STEPS_SHOWN), ...steps.filter(s => s.hub)]};
}

export interface Step {
  id: string;
  parent: string | null;
  /** The link used to reach this node from its parent. */
  link: Link | null;
  depth: number;
}

export interface Walk {
  kind: Traversal;
  steps: Step[];
  /** Node id -> its position in `steps`. */
  order: Map<string, number>;
  /** BFS only: discoveredAt[i] is the step during which steps[i] joined the queue (non-decreasing). */
  discoveredAt: number[];
}

/** Breadth-first: visits nodes in the order they joined the queue, up to `maxDepth` hops from the root. */
export function bfs(root: string, adj: Map<string, Hop[]>, maxDepth: number): Walk {
  let steps: Step[] = [{id: root, parent: null, link: null, depth: 0}];
  let discoveredAt = [-1];
  let order = new Map([[root, 0]]);
  for (let head = 0; head < steps.length; head++) {
    let s = steps[head];
    if (s.depth >= maxDepth) {
      continue;
    }
    for (let {to, link} of adj.get(s.id) ?? []) {
      if (order.has(to)) {
        continue;
      }
      order.set(to, steps.length);
      steps.push({id: to, parent: s.id, link, depth: s.depth + 1});
      discoveredAt.push(head);
    }
  }
  return {kind: 'bfs', steps, order, discoveredAt};
}

/** Depth-first preorder: goes as deep as it can (up to `maxDepth`) before backtracking. */
export function dfs(root: string, adj: Map<string, Hop[]>, maxDepth: number): Walk {
  let steps: Step[] = [{id: root, parent: null, link: null, depth: 0}];
  let order = new Map([[root, 0]]);
  let stack: {step: Step; next: number}[] = [{step: steps[0], next: 0}];
  while (stack.length) {
    let top = stack[stack.length - 1];
    let hops = top.step.depth < maxDepth ? adj.get(top.step.id) ?? [] : [];
    let child: Step | null = null;
    while (top.next < hops.length && !child) {
      let {to, link} = hops[top.next++];
      if (!order.has(to)) {
        child = {id: to, parent: top.step.id, link, depth: top.step.depth + 1};
      }
    }
    if (!child) {
      stack.pop();
      continue;
    }
    order.set(child.id, steps.length);
    steps.push(child);
    stack.push({step: child, next: 0});
  }
  return {kind: 'dfs', steps, order, discoveredAt: []};
}

/** BFS queue after step `k`: nodes already discovered but not yet visited, in visit order. */
export function bfsQueue(walk: Walk, k: number): Step[] {
  let out: Step[] = [];
  for (let i = k + 1; i < walk.steps.length && walk.discoveredAt[i] <= k; i++) {
    out.push(walk.steps[i]);
  }
  return out;
}

/** Root-to-node path through the traversal tree. */
export function pathTo(walk: Walk, id: string): Step[] {
  let path: Step[] = [];
  for (let i = walk.order.get(id); i !== undefined;) {
    let s = walk.steps[i];
    path.push(s);
    i = s.parent === null ? undefined : walk.order.get(s.parent);
  }
  return path.reverse();
}

export interface Point {x: number; y: number}

/**
 * Tidy-tree positions for a traversal tree, with sibling gaps sized to the node circles. Top-down puts depth on y,
 * left-right on x (labels sit to the right, so levels are wider), radial on rings.
 */
export function treePositions(walk: Walk, orientation: TreeOrientation, radiusOf: (id: string) => number): Map<string, Point> {
  let root = stratify<Step>().id(s => s.id).parentId(s => s.parent)(walk.steps);
  let out = new Map<string, Point>();
  if (orientation === 'radial') {
    let gap = (a: string, b: string) => radiusOf(a) + radiusOf(b) + 8;
    tree<Step>().nodeSize([1, 1]).separation((a, b) => gap(a.data.id, b.data.id) * (a.parent === b.parent ? 1 : 1.3) / Math.max(1, a.depth))(root);
    let all = root.descendants();
    let xs = all.map(n => n.x ?? 0);
    let minX = Math.min(...xs);
    let wrap = all.length > 1 ? 16 : 0;
    let width = Math.max(...xs) - minX + wrap;
    let maxR = Math.max(...walk.steps.map(s => radiusOf(s.id)));
    let level = Math.max(90, width / (2 * Math.PI), 2 * maxR + 24);
    for (let n of all) {
      let r = n.depth * level;
      let a = width ? (((n.x ?? 0) - minX) / width) * 2 * Math.PI - Math.PI / 2 : 0;
      out.set(n.data.id, {x: r * Math.cos(a), y: r * Math.sin(a)});
    }
    return out;
  }
  let level = orientation === 'lr' ? 200 : 90;
  tree<Step>()
    .nodeSize([1, level])
    .separation((a, b) => (radiusOf(a.data.id) + radiusOf(b.data.id) + (orientation === 'lr' ? 6 : 10)) * (a.parent === b.parent ? 1 : 1.5))(root);
  for (let n of root.descendants()) {
    let breadth = n.x ?? 0;
    let depth = n.y ?? 0;
    out.set(n.data.id, orientation === 'lr' ? {x: depth, y: breadth} : {x: breadth, y: depth});
  }
  return out;
}

export const LOOSE_ENDS = -1;
const MIN_CLUSTER = 3;

export interface ClusterNode {id: string; name: string; type: string; kind: string; degree: number; rec_ids?: number[]}

export interface Cluster {
  id: number;
  name: string;
  members: string[];
  people: string[];
  /** The most connected things that aren't people, for the name. */
  top: string[];
}

export interface Clustering {
  clusters: Cluster[];
  of: Map<string, number>;
  centers: Map<number, Point>;
  modularity: number;
}

/**
 * Louvain modularity clustering (undirected, links weighted by how many join the pair). Deterministic for the same
 * nodes and links in any order: nodes are visited in id order and ties go to the lowest community.
 */
export function louvain(ids: string[], links: Link[]): Map<string, number> {
  let sorted = [...new Set(ids)].sort();
  let index = new Map(sorted.map((id, i) => [id, i]));
  let n = sorted.length;
  let edges = new Map<number, number>();
  let loops = new Float64Array(n);
  for (let l of links) {
    let a = index.get(l.source);
    let b = index.get(l.target);
    if (a === undefined || b === undefined) {
      continue;
    }
    if (a === b) {
      loops[a] += 1;
      continue;
    }
    let key = a < b ? a * n + b : b * n + a;
    edges.set(key, (edges.get(key) ?? 0) + 1);
  }
  let member = sorted.map((_, i) => i);
  for (let level = 0; level < 20; level++) {
    let deg = new Int32Array(n + 1);
    for (let key of edges.keys()) {
      deg[Math.floor(key / n)]++;
      deg[key % n]++;
    }
    let start = new Int32Array(n + 1);
    for (let i = 0; i < n; i++) {
      start[i + 1] = start[i] + deg[i];
    }
    let fill = start.slice(0, n);
    let nbr = new Int32Array(start[n]);
    let wt = new Float64Array(start[n]);
    for (let [key, w] of edges) {
      let a = Math.floor(key / n);
      let b = key % n;
      nbr[fill[a]] = b;
      wt[fill[a]++] = w;
      nbr[fill[b]] = a;
      wt[fill[b]++] = w;
    }
    let k = new Float64Array(n);
    let m2 = 0;
    for (let i = 0; i < n; i++) {
      let s = 2 * loops[i];
      for (let e = start[i]; e < start[i + 1]; e++) {
        s += wt[e];
      }
      k[i] = s;
      m2 += s;
    }
    if (m2 === 0) {
      break;
    }
    let com = Int32Array.from({length: n}, (_, i) => i);
    let tot = Float64Array.from(k);
    let wTo = new Float64Array(n);
    let touched: number[] = [];
    let moved = false;
    for (let pass = 0; pass < 50; pass++) {
      let changed = 0;
      for (let i = 0; i < n; i++) {
        let own = com[i];
        touched.length = 0;
        for (let e = start[i]; e < start[i + 1]; e++) {
          let c = com[nbr[e]];
          if (wTo[c] === 0) {
            touched.push(c);
          }
          wTo[c] += wt[e];
        }
        tot[own] -= k[i];
        let stay = wTo[own] - (tot[own] * k[i]) / m2;
        let best = own;
        let bestGain = stay;
        for (let c of touched) {
          if (c === own) {
            continue;
          }
          let gain = wTo[c] - (tot[c] * k[i]) / m2;
          if (gain <= stay + 1e-9) {
            continue;
          }
          if (best === own || gain > bestGain + 1e-9 || (gain > bestGain - 1e-9 && c < best)) {
            best = c;
            bestGain = gain;
          }
        }
        tot[best] += k[i];
        for (let c of touched) {
          wTo[c] = 0;
        }
        if (best !== own) {
          com[i] = best;
          changed++;
        }
      }
      if (!changed) {
        break;
      }
      moved = true;
    }
    if (!moved) {
      break;
    }
    let renum = new Int32Array(n).fill(-1);
    let nn = 0;
    for (let i = 0; i < n; i++) {
      if (renum[com[i]] < 0) {
        renum[com[i]] = nn++;
      }
    }
    let nloops = new Float64Array(nn);
    let nedges = new Map<number, number>();
    for (let i = 0; i < n; i++) {
      nloops[renum[com[i]]] += loops[i];
    }
    for (let [key, w] of edges) {
      let a = renum[com[Math.floor(key / n)]];
      let b = renum[com[key % n]];
      if (a === b) {
        nloops[a] += w;
        continue;
      }
      let nk = a < b ? a * nn + b : b * nn + a;
      nedges.set(nk, (nedges.get(nk) ?? 0) + w);
    }
    member = member.map(m => renum[com[m]]);
    edges = nedges;
    loops = nloops;
    n = nn;
  }
  return new Map(sorted.map((id, i) => [id, member[i]]));
}

/** Modularity of a partition (undirected, links counted), 0-1: how much more the clusters link inside than chance. */
export function modularity(of: Map<string, number>, links: Link[]): number {
  let m = 0;
  let inner = new Map<number, number>();
  let tot = new Map<number, number>();
  for (let l of links) {
    let a = of.get(l.source);
    let b = of.get(l.target);
    if (a === undefined || b === undefined || l.source === l.target) {
      continue;
    }
    m++;
    tot.set(a, (tot.get(a) ?? 0) + 1);
    tot.set(b, (tot.get(b) ?? 0) + 1);
    if (a === b) {
      inner.set(a, (inner.get(a) ?? 0) + 1);
    }
  }
  if (!m) {
    return 0;
  }
  let q = 0;
  for (let [c, t] of tot) {
    q += (inner.get(c) ?? 0) / m - (t / (2 * m)) ** 2;
  }
  return q;
}

const isPerson = (n: ClusterNode) => n.kind === 'voice' || n.kind === 'speaker' || n.type === 'Person';

/**
 * Clusters for the map. Clusters with fewer than three members are dissolved: each of their nodes joins the cluster
 * it shares the most recordings with, or else "Loose ends". Names come from the best-linked things that aren't
 * people (then people).
 */
export function clusterGraph(nodes: ClusterNode[], links: Link[]): Clustering {
  let byId = new Map(nodes.map(n => [n.id, n]));
  let raw = louvain(nodes.map(n => n.id), links);
  let groups = new Map<number, string[]>();
  for (let [id, c] of raw) {
    (groups.get(c) ?? groups.set(c, []).get(c)!).push(id);
  }
  let kept = [...groups.values()].filter(g => g.length >= MIN_CLUSTER).sort((a, b) => b.length - a.length);
  let of = new Map<string, number>();
  kept.forEach((g, i) => g.forEach(id => of.set(id, i)));
  let recCounts = new Map<number, Map<number, number>>();
  for (let [id, c] of of) {
    for (let r of byId.get(id)?.rec_ids ?? []) {
      let m = recCounts.get(r) ?? recCounts.set(r, new Map()).get(r)!;
      m.set(c, (m.get(c) ?? 0) + 1);
    }
  }
  for (let n of nodes) {
    if (of.has(n.id)) {
      continue;
    }
    let score = new Map<number, number>();
    for (let r of n.rec_ids ?? []) {
      for (let [c, k] of recCounts.get(r) ?? []) {
        score.set(c, (score.get(c) ?? 0) + k);
      }
    }
    let best = LOOSE_ENDS;
    let bestScore = 0;
    for (let [c, s] of score) {
      if (s > bestScore || (s === bestScore && c < best)) {
        best = c;
        bestScore = s;
      }
    }
    of.set(n.id, best);
  }
  let build = (id: number, members: string[]): Cluster => {
    let ms = members.map(m => byId.get(m)!).sort((a, b) => b.degree - a.degree || a.name.localeCompare(b.name));
    let things = ms.filter(m => !isPerson(m) && m.kind !== 'recording');
    let people = ms.filter(isPerson).map(m => m.name);
    let top = things.slice(0, 8).map(m => m.name);
    let name = id === LOOSE_ENDS ? 'Loose ends' : (top.length ? top.slice(0, 3) : people.slice(0, 3)).join(' · ') || 'Unnamed';
    return {id, name, members: ms.map(m => m.id), people, top};
  };
  let byCluster = new Map<number, string[]>();
  for (let [id, c] of of) {
    (byCluster.get(c) ?? byCluster.set(c, []).get(c)!).push(id);
  }
  let clusters = kept.map((_, i) => build(i, byCluster.get(i) ?? []));
  let loose = byCluster.get(LOOSE_ENDS) ?? [];
  if (loose.length) {
    clusters.push(build(LOOSE_ENDS, loose));
  }
  type PackDatum = {c?: Cluster; children?: {c: Cluster}[]};
  let packed = pack<PackDatum>()
    .radius(d => 14 * Math.sqrt(d.data.c?.members.length ?? 1))
    .padding(40)(hierarchy<PackDatum>({children: clusters.map(c => ({c}))}).sum(() => 1));
  let centers = new Map<number, Point>();
  for (let leaf of packed.leaves()) {
    if (leaf.data.c) {
      centers.set(leaf.data.c.id, {x: leaf.x - packed.x, y: leaf.y - packed.y});
    }
  }
  return {clusters, of, centers, modularity: modularity(of, links)};
}

/** The fewest hops from a to b over the drawn links (either direction): node ids and the links taken, or null. */
export function shortestPath(links: Link[], a: string, b: string): {nodes: string[]; links: Link[]} | null {
  if (a === b) {
    return {nodes: [a], links: []};
  }
  let adj = adjacency(links, 'any', () => 0);
  let prev = new Map<string, Hop & {from: string}>();
  let seen = new Set([a]);
  let queue = [a];
  for (let head = 0; head < queue.length; head++) {
    let cur = queue[head];
    for (let h of adj.get(cur) ?? []) {
      if (seen.has(h.to)) {
        continue;
      }
      seen.add(h.to);
      prev.set(h.to, {...h, from: cur});
      if (h.to === b) {
        let nodes = [b];
        let taken: Link[] = [];
        while (nodes[nodes.length - 1] !== a) {
          let p = prev.get(nodes[nodes.length - 1])!;
          taken.push(p.link);
          nodes.push(p.from);
        }
        return {nodes: nodes.reverse(), links: taken.reverse()};
      }
      queue.push(h.to);
    }
  }
  return null;
}

/** PageRank over the drawn links, both ways, normalised to sum to 1. */
export function pagerank(ids: string[], links: Link[], damping = 0.85, rounds = 50): Map<string, number> {
  let at = new Map(ids.map((id, i) => [id, i]));
  let n = ids.length;
  if (!n) {
    return new Map();
  }
  let out = new Float64Array(n);
  let into: [number, number][][] = ids.map(() => []);
  for (let l of links) {
    let a = at.get(l.source);
    let b = at.get(l.target);
    if (a === undefined || b === undefined || a === b) {
      continue;
    }
    let w = l.weight || 1;
    into[b].push([a, w]);
    into[a].push([b, w]);
    out[a] += w;
    out[b] += w;
  }
  let rank = new Float64Array(n).fill(1 / n);
  for (let r = 0; r < rounds; r++) {
    let dangling = 0;
    for (let i = 0; i < n; i++) {
      if (!out[i]) {
        dangling += rank[i];
      }
    }
    let next = new Float64Array(n).fill((1 - damping) / n + damping * dangling / n);
    for (let i = 0; i < n; i++) {
      let s = 0;
      for (let [j, w] of into[i]) {
        s += rank[j] * w / out[j];
      }
      next[i] += damping * s;
    }
    rank = next;
  }
  let total = rank.reduce((a, b) => a + b, 0) || 1;
  return new Map(ids.map((id, i) => [id, rank[i] / total]));
}

/** Connected components (any direction), largest first. */
export function components(ids: string[], links: Link[]): string[][] {
  let adj = adjacency(links, 'any', () => 0);
  let seen = new Set<string>();
  let out: string[][] = [];
  for (let id of ids) {
    if (seen.has(id)) {
      continue;
    }
    let comp = [...reach(id, adj)];
    comp.forEach(c => seen.add(c));
    out.push(comp);
  }
  return out.sort((a, b) => b.length - a.length);
}
