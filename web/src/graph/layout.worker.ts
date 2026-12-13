// The map's force layout, off the page's thread: the page stays responsive however big the graph is. It runs the
// simulation in steps and sends the positions back (a Float32Array, x y z per node, transferred, not copied) about
// thirty times a second until the layout settles. 2D and 3D both use d3-force-3d.
//
// In: init {n, links, weights, dims, positions?, pinned?, radii?, params}, params {...}, drag {i, x, y, z},
//     release {i, keep}, unpin {i | all}, pause, resume, reheat, stop.
// Out: tick {positions, alpha, ticks, ms}, end {ticks}.
import {forceCenter, forceCollide, forceLink, forceManyBody, forceSimulation, forceX, forceY, forceZ} from 'd3-force-3d';
import type {SimNode, Simulation} from 'd3-force-3d';

export interface LayoutParams {
  charge?: number;          // repulsion per node (negative)
  distance?: number;        // link rest length
  gravity?: number;         // pull to the centre (keeps loose nodes from drifting away)
  collide?: boolean;        // keep circles apart (costly past a few thousand nodes)
  theta?: number;           // Barnes-Hut accuracy: higher is faster, rougher
  /** Clusters layout: each node pulled to its cluster's centre (x, y per node; NaN = none), links inside a cluster
   *  strong and between clusters weak. */
  clusterCenters?: Float32Array;
  clusterOf?: Int32Array;
  clusterPull?: number;
}

interface Msg {
  type: string;
  [k: string]: any;
}

let sim: Simulation | null = null;
let nodes: SimNode[] = [];
let dims = 2;
let paused = false;
let running = false;
let ticks = 0;
let lastPost = 0;
let params: LayoutParams = {};
let links: {source: number; target: number; w: number}[] = [];
let radii: Float32Array | null = null;

function post(force = false) {
  let now = performance.now();
  if (!force && now - lastPost < 33) {
    return;
  }
  lastPost = now;
  let buf = new Float32Array(nodes.length * 3);
  for (let i = 0; i < nodes.length; i++) {
    let n = nodes[i];
    buf[i * 3] = n.x ?? 0;
    buf[i * 3 + 1] = n.y ?? 0;
    buf[i * 3 + 2] = dims === 3 ? n.z ?? 0 : 0;
  }
  (self as any).postMessage({type: 'tick', positions: buf, alpha: sim?.alpha() ?? 0, ticks}, [buf.buffer]);
}

function loop() {
  if (!sim || paused) {
    running = false;
    return;
  }
  running = true;
  let start = performance.now();
  // as many steps as fit in ~12 ms, so messages (drags, pauses) are handled between slices
  let big = nodes.length > 20000;
  do {
    sim.tick();
    ticks++;
  } while (performance.now() - start < (big ? 30 : 12) && sim.alpha() > 0.001);
  post();
  if (sim.alpha() <= 0.001 && sim.alphaTarget() === 0) {
    post(true);
    (self as any).postMessage({type: 'end', ticks});
    running = false;
    return;
  }
  setTimeout(loop, 0);
}

function forces() {
  if (!sim) {
    return;
  }
  let n = nodes.length;
  let charge = params.charge ?? (n > 20000 ? -18 : n > 5000 ? -30 : n > 1000 ? -60 : -120);
  sim.force('charge', forceManyBody().strength(charge).theta(params.theta ?? (n > 5000 ? 1.2 : 0.9))
    .distanceMax(n > 5000 ? 400 : 800));
  let cl = params.clusterOf;
  let link = forceLink(links).distance(params.distance ?? (cl ? 30 : 50));
  if (cl) {
    link.strength((l: any) => (cl[l.source.index] >= 0 && cl[l.source.index] === cl[l.target.index] ? 0.4 : 0.005));
  } else {
    link.strength((l: any) => Math.min(1, 0.3 + Math.log2(1 + (l.w || 1)) * 0.1) / Math.min(
      Math.max(1, counts[l.source.index]), Math.max(1, counts[l.target.index])));
  }
  sim.force('link', link);
  let g = params.gravity ?? (n > 1000 ? 0.05 : 0.03);
  let cc = params.clusterCenters;
  let pull = params.clusterPull ?? 0.2;
  if (cc && cl) {
    let has = (i: number) => cl[i] >= 0 && !Number.isNaN(cc[i * 2]);
    sim.force('x', forceX((_: SimNode, i: number) => (has(i) ? cc[i * 2] : 0)).strength((_: SimNode, i: number) => (has(i) ? pull : g)));
    sim.force('y', forceY((_: SimNode, i: number) => (has(i) ? cc[i * 2 + 1] : 0)).strength((_: SimNode, i: number) => (has(i) ? pull : g)));
  } else {
    sim.force('x', forceX(0).strength(g));
    sim.force('y', forceY(0).strength(g));
  }
  sim.force('z', dims === 3 ? forceZ(0).strength(g) : null);
  sim.force('center', forceCenter(0, 0, 0));
  let collide = params.collide ?? n <= 3000;
  sim.force('collide', collide && radii ? forceCollide((_: SimNode, i: number) => (radii![i] ?? 4) + 1.5).strength(0.7) : null);
}

let counts = new Int32Array(0);

function init(m: Msg) {
  sim?.stop();
  dims = m.dims === 3 ? 3 : 2;
  let n = m.n as number;
  let pos = m.positions as Float32Array | undefined;
  let pinned = m.pinned as Float32Array | undefined;
  radii = (m.radii as Float32Array) ?? null;
  params = m.params ?? {};
  nodes = new Array(n);
  let spread = Math.sqrt(n) * 12 + 20;
  for (let i = 0; i < n; i++) {
    let x = pos ? pos[i * 3] : NaN;
    let y = pos ? pos[i * 3 + 1] : NaN;
    let z = pos ? pos[i * 3 + 2] : NaN;
    if (Number.isNaN(x) || Number.isNaN(y)) {
      // a new node: on a disc (sphere in 3D), the layout pulls it in
      let a = Math.random() * Math.PI * 2;
      let r = spread * Math.sqrt(Math.random());
      x = r * Math.cos(a);
      y = r * Math.sin(a);
      z = dims === 3 ? (Math.random() - 0.5) * spread : 0;
    }
    if (dims === 3 && (Number.isNaN(z) || z === 0)) {
      z = (Math.random() - 0.5) * spread * 0.5;
    }
    let node: SimNode = {index: i, x, y, z: dims === 3 ? z : 0};
    if (pinned && !Number.isNaN(pinned[i * 3])) {
      node.fx = pinned[i * 3];
      node.fy = pinned[i * 3 + 1];
      if (dims === 3) {
        node.fz = pinned[i * 3 + 2];
      }
    }
    nodes[i] = node;
  }
  let l = m.links as Int32Array;
  let w = m.weights as Float32Array;
  links = [];
  counts = new Int32Array(n);
  for (let i = 0; i < l.length / 2; i++) {
    let s = l[i * 2];
    let t = l[i * 2 + 1];
    if (s === t || s >= n || t >= n) {
      continue;
    }
    links.push({source: s, target: t, w: w ? w[i] : 1});
    counts[s]++;
    counts[t]++;
  }
  sim = forceSimulation(nodes, dims).stop();
  sim.alphaDecay(n > 20000 ? 0.045 : n > 5000 ? 0.03 : 0.0228).velocityDecay(n > 20000 ? 0.5 : 0.4);
  forces();
  sim.alpha(m.alpha ?? 1);
  ticks = 0;
  post(true);
  if (!paused && !running) {
    loop();
  }
}

self.onmessage = (ev: MessageEvent<Msg>) => {
  let m = ev.data;
  switch (m.type) {
    case 'init':
      paused = !!m.paused;
      init(m);
      break;
    case 'params':
      params = {...params, ...m.params};
      if (m.clear) {
        for (let k of m.clear as string[]) {
          delete (params as any)[k];
        }
      }
      forces();
      sim?.alpha(Math.max(sim.alpha(), m.alpha ?? 0.6));
      if (!paused && !running) {
        loop();
      }
      break;
    case 'drag': {
      let node = nodes[m.i];
      if (!node || !sim) {
        break;
      }
      node.fx = m.x;
      node.fy = m.y;
      if (dims === 3) {
        node.fz = m.z;
      }
      node.x = m.x;
      node.y = m.y;
      if (dims === 3) {
        node.z = m.z;
      }
      sim.alphaTarget(0.25);
      if (sim.alpha() < 0.25) {
        sim.alpha(0.25);
      }
      if (!running && !paused) {
        loop();
      } else if (paused) {
        post(true);
      }
      break;
    }
    case 'release': {
      let node = nodes[m.i];
      if (node && !m.keep) {
        node.fx = node.fy = node.fz = null;
      }
      sim?.alphaTarget(0);
      break;
    }
    case 'pin': {
      let node = nodes[m.i];
      if (node) {
        node.fx = m.x;
        node.fy = m.y;
        if (dims === 3) {
          node.fz = m.z;
        }
      }
      break;
    }
    case 'unpin':
      for (let i = 0; i < nodes.length; i++) {
        if (m.all || i === m.i) {
          nodes[i].fx = nodes[i].fy = nodes[i].fz = null;
        }
      }
      sim?.alpha(Math.max(sim.alpha(), 0.3));
      if (!paused && !running) {
        loop();
      }
      break;
    case 'positions': {
      // positions set from outside (a tree layout eased in, then released): the simulation starts from there
      let p = m.positions as Float32Array;
      for (let i = 0; i < nodes.length && i * 3 + 1 < p.length; i++) {
        nodes[i].x = p[i * 3];
        nodes[i].y = p[i * 3 + 1];
        if (dims === 3) {
          nodes[i].z = p[i * 3 + 2];
        }
        nodes[i].vx = nodes[i].vy = nodes[i].vz = 0;
      }
      break;
    }
    case 'pause':
      paused = true;
      break;
    case 'resume':
      paused = false;
      if (!running) {
        sim?.alpha(Math.max(sim.alpha(), m.alpha ?? 0.3));
        loop();
      }
      break;
    case 'reheat':
      sim?.alpha(m.alpha ?? 0.8);
      if (!paused && !running) {
        loop();
      }
      break;
    case 'stop':
      sim?.stop();
      sim = null;
      break;
  }
};
