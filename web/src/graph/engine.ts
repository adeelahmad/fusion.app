// The map's renderer: WebGL through three.js, built to stay smooth with hundreds of thousands of nodes and links.
// All nodes are one draw (a Points cloud whose shader draws each shape), all links another (a quad per link, with
// a colour, width and pattern); positions come from the layout worker as one Float32Array. A 2D canvas on top draws only what
// must be few: names (where they're readable and don't collide), rings, halos, highlighted links with arrows. In
// 2D the camera is orthographic (pan and zoom); in 3D it's a perspective camera you orbit. Picking projects the
// nodes to the screen and buckets them in a grid, so hovering and clicking stay cheap however many nodes there are.
import * as THREE from 'three';
import {OrbitControls} from 'three/addons/controls/OrbitControls.js';
import type {LayoutParams} from './layout.worker';

export type Dims = 2 | 3;

export interface EngineEvents {
  click: (i: number | null, ev: PointerEvent) => void;
  context: (i: number | null, x: number, y: number) => void;
  hover: (i: number | null, x: number, y: number) => void;
  linkHover: (li: number | null, x: number, y: number) => void;
  dragEnd: (i: number) => void;
  tick: (alpha: number, ticks: number) => void;
  settled: () => void;
  view: () => void;
  /** the wheel turned over the map without Ctrl/⌘ (the page scrolled): say how to zoom */
  wheelHint: () => void;
}

export interface OverlayApi {
  ctx: CanvasRenderingContext2D;
  width: number;
  height: number;
  dims: Dims;
  /** Pixels per world unit at the centre of the view (2D: the zoom). */
  scale: number;
  /** Screen position of node i, and whether it's in front of the camera. */
  at: (i: number) => [number, number, boolean];
  /** Screen radius of node i (pixels). */
  radius: (i: number) => number;
  /** Screen position of a world point. */
  point: (x: number, y: number, z?: number) => [number, number, boolean];
}

const VERT = `
attribute float size;
attribute vec3 color;
attribute float alpha;
attribute float shape;
uniform float scale;
uniform float persp;
uniform float ratio;
varying vec3 vColor;
varying float vAlpha;
varying float vShape;
varying float vPx;
void main() {
  vec4 mv = modelViewMatrix * vec4(position, 1.0);
  gl_Position = projectionMatrix * mv;
  float px = persp > 0.5 ? size * scale / max(0.001, -mv.z) : size * scale;
  px = clamp(px, 2.0, 90.0) * 2.0;
  gl_PointSize = px * ratio;
  vPx = gl_PointSize;
  vColor = color;
  vAlpha = alpha;
  vShape = shape;
}`;

// shapes: 0 circle, 1 square, 2 triangle, 3 diamond, 4 pentagon, 5 hexagon, 6 ring, 7 dot, 8 rect, 9 person (a
// voice: a circle), 10 person not named yet (dashed edge), 11 page (a sheet with a corner cut), 12 plus.
// Each is drawn as Fusion draws it: an outline in the type's colour round a pale tint of it.
const FRAG = `
precision highp float;
uniform vec3 surface;
uniform float tint;
varying vec3 vColor;
varying float vAlpha;
varying float vShape;
varying float vPx;
float poly(vec2 p, float n, float r, float rot) {
  float a = atan(p.x, -p.y) + rot;
  float s = 6.28318530718 / n;
  return cos(floor(0.5 + a / s) * s - a) * length(p) - r;
}
void main() {
  vec2 p = gl_PointCoord * 2.0 - 1.0;
  p.y = -p.y;
  float d;
  int s = int(vShape + 0.5);
  if (s == 1) { d = max(abs(p.x), abs(p.y)) - 0.78; }
  else if (s == 2) { d = poly(p + vec2(0.0, 0.2), 3.0, 0.52, 0.0); }
  else if (s == 3) { d = (abs(p.x) + abs(p.y)) * 0.7071 - 0.66; }
  else if (s == 4) { d = poly(p, 5.0, 0.76, 0.0); }
  else if (s == 5) { d = poly(p, 6.0, 0.8, 0.5236); }
  else if (s == 6) { d = abs(length(p) - 0.7) - 0.24; }
  else if (s == 7) { d = length(p) - 0.7; }
  else if (s == 8) { d = max(abs(p.x) - 0.92, abs(p.y) - 0.6); }
  else if (s == 11) { d = max(max(abs(p.x) - 0.66, abs(p.y) - 0.86), (p.x + p.y - 1.12) * 0.7071); }
  else if (s == 12) { d = min(max(abs(p.x) - 0.88, abs(p.y) - 0.3), max(abs(p.x) - 0.3, abs(p.y) - 0.88)); }
  else { d = length(p) - 0.9; }
  float px = 2.0 / max(vPx, 1.0);
  float a = smoothstep(px, -px, d);
  if (a * vAlpha < 0.02) discard;
  // the edge: about 1.6 px of the type's colour, the inside a tint of it (dashed for a voice not named yet)
  float edge = 1.6 * px * 1.25;
  float onEdge = smoothstep(-edge - px, -edge + px, d);
  if (s == 10) {
    float ang = atan(p.y, p.x);
    onEdge *= step(0.0, sin(ang * 7.0));
  }
  if (vPx < 7.0) { onEdge = 1.0; }
  vec3 inside = mix(surface, vColor, tint);
  vec3 col = mix(inside, vColor, onEdge);
  gl_FragColor = vec4(col, a * vAlpha);
}`;

// Links don't carry positions: each is a quad whose two ends carry their nodes' indices, and the shader reads
// where those nodes are from a texture of every node's position, so a layout tick uploads n positions, not 4 per
// link. Each link has a width and a pattern, as Fusion draws them: 0 a line, 1 round dots, 2 dashes, 3 two lines.
const LVERT = `
uniform sampler2D posTex;
uniform vec2 texSize;
uniform vec2 viewport;
uniform float ratio;
attribute vec2 corner;
attribute vec2 ends;
attribute vec4 rgba;
attribute vec2 look;
varying vec4 vRgba;
varying float vAlong;
varying float vAcross;
varying float vWidth;
varying float vPattern;
vec3 at(float i) {
  vec2 uv = (vec2(mod(i, texSize.x), floor(i / texSize.x)) + 0.5) / texSize;
  return texture2D(posTex, uv).xyz;
}
void main() {
  vec4 a = projectionMatrix * modelViewMatrix * vec4(at(ends.x), 1.0);
  vec4 b = projectionMatrix * modelViewMatrix * vec4(at(ends.y), 1.0);
  vRgba = rgba;
  if (a.w <= 0.0 || b.w <= 0.0 || rgba.a < 0.004) {
    gl_Position = vec4(2.0, 2.0, 2.0, 1.0);
    return;
  }
  vec2 hv = 0.5 * viewport;
  vec2 sa = a.xy / a.w * hv;
  vec2 sb = b.xy / b.w * hv;
  vec2 d = sb - sa;
  float len = length(d);
  vec2 dir = len > 0.0001 ? d / len : vec2(1.0, 0.0);
  vec2 nrm = vec2(-dir.y, dir.x);
  float w = (look.x + 2.0) * ratio;
  vec4 p = mix(a, b, corner.x);
  p.xy += nrm * corner.y * w * 0.5 / hv * p.w;
  gl_Position = p;
  vAlong = corner.x * len / ratio;
  vAcross = corner.y * (look.x + 2.0) * 0.5;
  vWidth = look.x;
  vPattern = look.y;
}`;
const LFRAG = `
precision mediump float;
varying vec4 vRgba;
varying float vAlong;
varying float vAcross;
varying float vWidth;
varying float vPattern;
void main() {
  float hw = vWidth * 0.5;
  float d = abs(vAcross);
  int pat = int(vPattern + 0.5);
  float a;
  if (pat == 3) {
    float line = 0.55;
    float off = max(hw - line, line + 0.6);
    a = clamp(0.5 - (abs(d - off) - line), 0.0, 1.0);
  } else if (pat == 1) {
    float gap = 5.6;
    float t = mod(vAlong, gap) - gap * 0.5;
    a = clamp(hw + 0.5 - length(vec2(t, vAcross)), 0.0, 1.0);
  } else {
    a = clamp(hw + 0.5 - d, 0.0, 1.0);
    if (pat == 2) {
      float t = mod(vAlong, 12.0);
      a *= clamp(min(t, 7.0 - t) + 0.5, 0.0, 1.0);
    }
  }
  if (a * vRgba.a < 0.01) discard;
  gl_FragColor = vec4(vRgba.rgb, vRgba.a * a);
}`;

export function webglAvailable(): boolean {
  try {
    let c = document.createElement('canvas');
    return !!(c.getContext('webgl2') || c.getContext('webgl'));
  } catch {
    return false;
  }
}

export class MapEngine {
  readonly box: HTMLDivElement;
  private renderer: THREE.WebGLRenderer;
  private overlay: HTMLCanvasElement;
  private scene = new THREE.Scene();
  private ortho: THREE.OrthographicCamera;
  private persp: THREE.PerspectiveCamera;
  private controls: OrbitControls | null = null;
  private nodeGeom = new THREE.BufferGeometry();
  private linkGeom = new THREE.InstancedBufferGeometry();
  private posTex: THREE.DataTexture = new THREE.DataTexture(new Float32Array(4), 1, 1, THREE.RGBAFormat, THREE.FloatType);
  private lastFit = 0;
  /** Links sit in the GPU buffer in a shuffled order (slot[j] is link j's place), so drawing the first k of them
   * draws an even sample: while a very big map moves on a slow GPU, fewer links are drawn, all of them when it stops. */
  private slot: Int32Array = new Int32Array(0);
  private linkBudget = 150000;
  private drawnLinks = 0;
  private busyUntil = 0;
  private lastFrame = 0;
  private frameGap = 16;
  private nodeMat: THREE.ShaderMaterial;
  private linkMat: THREE.ShaderMaterial;
  private points: THREE.Points;
  private lines: THREE.Mesh;
  private worker: Worker | null = null;
  private raf = 0;
  private dirty = true;
  private w = 800;
  private h = 560;
  private ro: ResizeObserver;

  dims: Dims = 2;
  n = 0;
  m = 0;
  /** World positions, x y z per node (y grows downwards, as the layout has it). */
  pos: Float32Array = new Float32Array(0);
  links: Int32Array = new Int32Array(0);
  radii: Float32Array = new Float32Array(0);
  view = {cx: 0, cy: 0, k: 1};
  /** The person moved the view: the layout no longer refits it. */
  moved = false;
  /** What the view follows while the map settles (one item and what it links to), or null for everything. */
  home: number[] | null = null;
  fitted = false;
  paused = false;
  settled = false;
  alpha = 0;
  ticks = 0;
  pinned = new Map<number, [number, number, number]>();
  /** Positions held still by a tree layout (the worker is paused meanwhile). */
  holding = false;
  drawOverlay: ((o: OverlayApi) => void) | null = null;
  pickable: ((i: number) => boolean) | null = null;
  events: Partial<EngineEvents> = {};
  /** In a page (not full screen): the wheel scrolls the page, Ctrl or ⌘ with it (a trackpad pinch) zooms. */
  wheelNeedsKey = true;
  stats = {frameMs: 0, fps: 0, frames: 0, last: performance.now(), uploads: 0, picks: 0};

  private screen: Float32Array = new Float32Array(0);
  private screenOk = false;
  private grid = new Map<number, number[]>();
  private cell = 28;
  private hoverI: number | null = null;
  private hoverL: number | null = null;
  private pointer: {x: number; y: number; id: number; down: boolean; sx: number; sy: number; t: number; node: number | null; moved: boolean; button: number} | null = null;
  private dragPlane = new THREE.Plane();
  private tmp = new THREE.Vector3();
  private anim = 0;

  constructor(box: HTMLDivElement, dark: boolean) {
    this.box = box;
    this.renderer = new THREE.WebGLRenderer({antialias: true, alpha: true, powerPreference: 'high-performance'});
    this.renderer.setPixelRatio(Math.min(2, window.devicePixelRatio || 1));
    this.renderer.setClearColor(0x000000, 0);
    let c = this.renderer.domElement;
    c.style.display = 'block';
    c.style.touchAction = 'none';
    c.style.cursor = 'grab';
    c.setAttribute('aria-hidden', 'true');
    box.appendChild(c);
    this.overlay = document.createElement('canvas');
    Object.assign(this.overlay.style, {position: 'absolute', inset: '0', pointerEvents: 'none'});
    box.appendChild(this.overlay);
    this.ortho = new THREE.OrthographicCamera(-400, 400, 280, -280, -10000, 10000);
    this.ortho.position.set(0, 0, 1000);
    this.persp = new THREE.PerspectiveCamera(50, 800 / 560, 1, 200000);
    this.persp.position.set(0, 0, 900);
    this.nodeMat = new THREE.ShaderMaterial({
      vertexShader: VERT, fragmentShader: FRAG, transparent: true, depthWrite: false,
      uniforms: {scale: {value: 1}, persp: {value: 0}, ratio: {value: this.renderer.getPixelRatio()},
        surface: {value: new THREE.Color(dark ? '#1F1F1F' : '#ffffff')}, tint: {value: dark ? 0.3 : 0.15}}
    });
    this.linkMat = new THREE.ShaderMaterial({vertexShader: LVERT, fragmentShader: LFRAG, transparent: true, depthWrite: false,
      uniforms: {posTex: {value: this.posTex}, texSize: {value: new THREE.Vector2(1, 1)}, viewport: {value: new THREE.Vector2(800, 560)},
        ratio: {value: this.renderer.getPixelRatio()}}});
    // one quad (0..1 along the link, -1..1 across it) drawn once per link
    this.linkGeom.setAttribute('corner', new THREE.BufferAttribute(new Float32Array([0, -1, 0, 1, 1, -1, 1, 1]), 2));
    this.linkGeom.setIndex([0, 2, 1, 1, 2, 3]);
    this.linkGeom.instanceCount = 0;
    this.points = new THREE.Points(this.nodeGeom, this.nodeMat);
    this.lines = new THREE.Mesh(this.linkGeom, this.linkMat);
    this.points.frustumCulled = false;
    this.lines.frustumCulled = false;
    this.lines.renderOrder = 0;
    this.points.renderOrder = 1;
    this.scene.add(this.lines, this.points);
    this.ro = new ResizeObserver(() => this.resize());
    this.ro.observe(box);
    this.resize();
    this.listen();
    this.loop();
  }

  setDark(dark: boolean) {
    (this.nodeMat.uniforms.surface.value as THREE.Color).set(dark ? '#1F1F1F' : '#ffffff');
    this.nodeMat.uniforms.tint.value = dark ? 0.3 : 0.15;
    this.dirty = true;
  }

  // ------------------------------------------------------------------ data
  /**
   * New nodes and links. `keep` gives positions to carry over (by node index), `pinned` nodes held where they are.
   * The layout worker starts from there.
   */
  setData(n: number, links: Int32Array, weights: Float32Array, radii: Float32Array, keep: Float32Array | null,
    pinned: Map<number, [number, number, number]>, params: LayoutParams, startAlpha = 1) {
    this.n = n;
    this.m = links.length / 2;
    this.links = links;
    this.radii = radii;
    this.pos = keep && keep.length === n * 3 ? keep.slice() : new Float32Array(n * 3).fill(NaN);
    this.pinned = pinned;
    this.holding = false;
    let nodePos = new Float32Array(n * 3);
    this.nodeGeom.setAttribute('position', new THREE.BufferAttribute(nodePos, 3).setUsage(THREE.DynamicDrawUsage));
    this.nodeGeom.setAttribute('color', new THREE.BufferAttribute(new Float32Array(n * 3).fill(0.5), 3));
    this.nodeGeom.setAttribute('size', new THREE.BufferAttribute(radii.slice(), 1));
    this.nodeGeom.setAttribute('alpha', new THREE.BufferAttribute(new Float32Array(n).fill(1), 1));
    this.nodeGeom.setAttribute('shape', new THREE.BufferAttribute(new Float32Array(n), 1));
    this.nodeGeom.setDrawRange(0, n);
    let order = new Int32Array(this.m);
    for (let j = 0; j < this.m; j++) {
      order[j] = j;
    }
    let seed = 12345;
    for (let j = this.m - 1; j > 0; j--) {
      seed = (seed * 1103515245 + 12345) & 0x7fffffff;
      let k = seed % (j + 1);
      let tmp = order[j];
      order[j] = order[k];
      order[k] = tmp;
    }
    this.slot = new Int32Array(this.m);
    let ends = new Float32Array(this.m * 2);
    let looks = new Float32Array(this.m * 2);
    for (let q = 0; q < this.m; q++) {
      let j = order[q];
      this.slot[j] = q;
      ends[q * 2] = links[j * 2];
      ends[q * 2 + 1] = links[j * 2 + 1];
      looks[q * 2] = 1.2;
    }
    this.drawnLinks = this.m;
    this.linkGeom.setAttribute('ends', new THREE.InstancedBufferAttribute(ends, 2));
    this.linkGeom.setAttribute('rgba', new THREE.InstancedBufferAttribute(new Uint8Array(this.m * 4).fill(128), 4, true));
    this.linkGeom.setAttribute('look', new THREE.InstancedBufferAttribute(looks, 2));
    this.linkGeom.instanceCount = this.m;
    let tw = Math.max(1, Math.min(2048, n));
    let th = Math.max(1, Math.ceil(n / tw));
    this.posTex.dispose();
    this.posTex = new THREE.DataTexture(new Float32Array(tw * th * 4), tw, th, THREE.RGBAFormat, THREE.FloatType);
    this.posTex.minFilter = THREE.NearestFilter;
    this.posTex.magFilter = THREE.NearestFilter;
    this.posTex.generateMipmaps = false;
    this.linkMat.uniforms.posTex.value = this.posTex;
    (this.linkMat.uniforms.texSize.value as THREE.Vector2).set(tw, th);
    this.screen = new Float32Array(n * 3);
    this.screenOk = false;
    this.hoverI = null;
    this.settled = false;
    this.startWorker(weights, params, startAlpha);
    this.upload();
  }

  private startWorker(weights: Float32Array, params: LayoutParams, alpha: number) {
    if (!this.worker) {
      this.worker = new Worker(new URL('./layout.worker.ts', import.meta.url), {type: 'module'});
      this.worker.onmessage = (ev: MessageEvent) => this.onWorker(ev.data);
    }
    let pinned = new Float32Array(this.n * 3).fill(NaN);
    for (let [i, p] of this.pinned) {
      if (i < this.n) {
        pinned.set(p, i * 3);
      }
    }
    let pos = this.pos.slice();
    this.worker.postMessage({type: 'init', n: this.n, links: this.links, weights, dims: this.dims, positions: pos, pinned,
      radii: this.radii, params, paused: this.paused || this.holding, alpha});
  }

  private onWorker(d: any) {
    if (d.type === 'tick') {
      if (this.holding) {
        return;
      }
      let p = d.positions as Float32Array;
      if (p.length !== this.n * 3) {
        return;
      }
      this.pos = p;
      this.alpha = d.alpha;
      this.ticks = d.ticks;
      this.upload();
      let now = performance.now();
      if (!this.moved && (!this.fitted || (this.ticks < 400 && now - this.lastFit > (this.n > 20000 ? 600 : 200)))) {
        this.lastFit = now;
        this.fit(this.home ?? undefined, 0, false);
      }
      this.events.tick?.(d.alpha, d.ticks);
    } else if (d.type === 'end') {
      this.settled = true;
      if (!this.moved) {
        this.fit(this.home ?? undefined, 300, false);
      }
      this.events.settled?.();
    }
  }

  setParams(params: LayoutParams, clear: string[] = [], alpha = 0.6) {
    this.worker?.postMessage({type: 'params', params, clear, alpha});
    this.settled = false;
  }

  pause() {
    this.paused = true;
    this.worker?.postMessage({type: 'pause'});
  }

  resume() {
    this.paused = false;
    if (!this.holding) {
      this.worker?.postMessage({type: 'resume'});
    }
  }

  reheat(alpha = 0.8) {
    this.settled = false;
    this.worker?.postMessage({type: 'reheat', alpha});
  }

  unpin(i: number | 'all') {
    if (i === 'all') {
      this.pinned.clear();
    } else {
      this.pinned.delete(i);
    }
    this.worker?.postMessage({type: 'unpin', i: i === 'all' ? -1 : i, all: i === 'all'});
    this.dirty = true;
  }

  /** Copy positions into the GPU: the nodes' buffer and the texture the links read their ends from. */
  upload() {
    let n = this.n;
    let pos = this.pos;
    let np = this.nodeGeom.getAttribute('position') as THREE.BufferAttribute;
    if (!np) {
      return;
    }
    let a = np.array as Float32Array;
    let t = this.posTex.image.data as Float32Array;
    let three = this.dims === 3;
    for (let i = 0; i < n; i++) {
      let x = pos[i * 3];
      let y = pos[i * 3 + 1];
      let px = Number.isNaN(x) ? 0 : x;
      let py = Number.isNaN(y) ? 0 : -y;
      let pz = three ? pos[i * 3 + 2] || 0 : 0;
      a[i * 3] = px;
      a[i * 3 + 1] = py;
      a[i * 3 + 2] = pz;
      t[i * 4] = px;
      t[i * 4 + 1] = py;
      t[i * 4 + 2] = pz;
    }
    np.needsUpdate = true;
    this.posTex.needsUpdate = true;
    this.stats.uploads++;
    this.screenOk = false;
    this.dirty = true;
  }

  /** Colours (r g b, 0-1, per node), opacity, world radius and shape per node. */
  setNodeStyle(colors: Float32Array, alphas: Float32Array, sizes: Float32Array, shapes: Float32Array) {
    if (colors.length !== this.n * 3) {
      return;
    }
    let set = (name: string, arr: Float32Array, size: number) => {
      let attr = this.nodeGeom.getAttribute(name) as THREE.BufferAttribute;
      if (attr && attr.array.length === arr.length) {
        (attr.array as Float32Array).set(arr);
        attr.needsUpdate = true;
      } else {
        this.nodeGeom.setAttribute(name, new THREE.BufferAttribute(arr.slice(), size));
      }
    };
    set('color', colors, 3);
    set('alpha', alphas, 1);
    set('size', sizes, 1);
    set('shape', shapes, 1);
    this.radii = sizes;
    this.dirty = true;
  }

  /** A colour with opacity (r g b a, 0-1) per link (kept as bytes: a quarter of the memory), and its width (px)
   * and pattern (0 line, 1 dots, 2 dashes, 3 two lines) when given. */
  setLinkStyle(rgba: Float32Array, looks?: Float32Array) {
    if (rgba.length !== this.m * 4) {
      return;
    }
    let attr = this.linkGeom.getAttribute('rgba') as THREE.BufferAttribute;
    let arr = attr.array as Uint8Array;
    let slot = this.slot;
    for (let j = 0; j < this.m; j++) {
      let o = j * 4;
      let p = slot[j] * 4;
      arr[p] = rgba[o] * 255;
      arr[p + 1] = rgba[o + 1] * 255;
      arr[p + 2] = rgba[o + 2] * 255;
      arr[p + 3] = rgba[o + 3] * 255;
    }
    attr.needsUpdate = true;
    if (looks && looks.length === this.m * 2) {
      let la = this.linkGeom.getAttribute('look') as THREE.BufferAttribute;
      let l = la.array as Float32Array;
      for (let j = 0; j < this.m; j++) {
        let p = slot[j] * 2;
        l[p] = looks[j * 2];
        l[p + 1] = looks[j * 2 + 1];
      }
      la.needsUpdate = true;
    }
    this.dirty = true;
  }

  redraw() {
    this.dirty = true;
  }

  // ------------------------------------------------------------------ 2D / 3D
  setDims(dims: Dims, weights: Float32Array, params: LayoutParams) {
    if (dims === this.dims) {
      return;
    }
    this.dims = dims;
    this.nodeMat.uniforms.persp.value = dims === 3 ? 1 : 0;
    if (dims === 3) {
      this.controls = new OrbitControls(this.persp, this.renderer.domElement);
      this.controls.enableDamping = true;
      this.controls.dampingFactor = 0.12;
      this.controls.screenSpacePanning = true;
      this.controls.addEventListener('change', () => {
        this.moved = true;
        this.screenOk = false;
        this.dirty = true;
        this.viewChanged();
      });
      // a flat layout gets some depth to start from
      for (let i = 0; i < this.n; i++) {
        if (!this.pos[i * 3 + 2]) {
          this.pos[i * 3 + 2] = (Math.random() - 0.5) * 60;
        }
      }
    } else {
      this.controls?.dispose();
      this.controls = null;
    }
    this.moved = false;
    this.fitted = false;
    this.startWorker(weights, params, 0.8);
    this.upload();
    this.resize();
  }

  private get camera(): THREE.Camera {
    return this.dims === 3 ? this.persp : this.ortho;
  }

  // ------------------------------------------------------------------ view
  private resize() {
    let w = Math.max(50, this.box.clientWidth);
    let h = Math.max(50, this.box.clientHeight);
    this.w = w;
    this.h = h;
    this.renderer.setSize(w, h, false);
    this.renderer.domElement.style.width = `${w}px`;
    this.renderer.domElement.style.height = `${h}px`;
    let dpr = this.renderer.getPixelRatio();
    (this.linkMat.uniforms.viewport.value as THREE.Vector2).set(w * dpr, h * dpr);
    this.linkMat.uniforms.ratio.value = dpr;
    this.overlay.width = Math.round(w * dpr);
    this.overlay.height = Math.round(h * dpr);
    this.overlay.style.width = `${w}px`;
    this.overlay.style.height = `${h}px`;
    this.persp.aspect = w / h;
    this.persp.updateProjectionMatrix();
    this.apply2d();
    if (!this.moved) {
      this.fit(this.home ?? undefined, 0, false);
    }
    this.screenOk = false;
    this.dirty = true;
  }

  private apply2d() {
    let {cx, cy, k} = this.view;
    let o = this.ortho;
    o.left = -this.w / 2 / k;
    o.right = this.w / 2 / k;
    o.top = this.h / 2 / k;
    o.bottom = -this.h / 2 / k;
    o.position.set(cx, -cy, 1000);
    o.updateProjectionMatrix();
    o.updateMatrixWorld();
    this.nodeMat.uniforms.scale.value = this.dims === 3 ? this.h / (2 * Math.tan((this.persp.fov * Math.PI) / 360)) : k;
  }

  /** Fit the view to these nodes (all of them by default), with a margin; animated over `ms`. */
  fit(ids?: number[], ms = 400, user = true) {
    if (!this.n) {
      return;
    }
    let idx = ids && ids.length ? ids : null;
    let xs: number[] = [];
    let ys: number[] = [];
    let zs: number[] = [];
    let count = idx ? idx.length : this.n;
    let every = Math.max(1, Math.floor(count / 6000));
    for (let j = 0; j < count; j += every) {
      let i = idx ? idx[j] : j;
      let x = this.pos[i * 3];
      if (Number.isNaN(x)) {
        continue;
      }
      xs.push(x);
      ys.push(this.pos[i * 3 + 1]);
      zs.push(this.pos[i * 3 + 2] || 0);
    }
    if (!xs.length) {
      return;
    }
    // the middle 98% (a few far-flung loners don't shrink everything else)
    let trim = (a: number[]) => {
      let s = [...a].sort((p, q) => p - q);
      let cut = s.length > 200 ? Math.floor(s.length * 0.01) : 0;
      return [s[cut], s[s.length - 1 - cut]];
    };
    let [x0, x1] = trim(xs);
    let [y0, y1] = trim(ys);
    let [z0, z1] = trim(zs);
    let pad = 40;
    if (this.dims === 2) {
      let k = Math.min(2.5, Math.min((this.w - pad * 2) / Math.max(1, x1 - x0), (this.h - pad * 2) / Math.max(1, y1 - y0)));
      this.animateView({cx: (x0 + x1) / 2, cy: (y0 + y1) / 2, k}, ms);
    } else {
      let cx = (x0 + x1) / 2;
      let cy = -(y0 + y1) / 2;
      let cz = (z0 + z1) / 2;
      // the sphere holding nearly all of them (a few far-flung loners aside), seen whole whichever way is narrower
      let d2 = xs.map((x, k) => (x - cx) ** 2 + (-ys[k] - cy) ** 2 + (zs[k] - cz) ** 2).sort((p, q) => p - q);
      let r = Math.max(30, Math.sqrt(d2[Math.min(d2.length - 1, Math.floor(d2.length * 0.98))]));
      let vfov = (this.persp.fov * Math.PI) / 180;
      let hfov = 2 * Math.atan(Math.tan(vfov / 2) * (this.w / Math.max(1, this.h)));
      let dist = r / Math.sin(Math.min(vfov, hfov) / 2) * 1.04;
      let dir = this.persp.position.clone().sub(this.controls?.target ?? new THREE.Vector3()).normalize();
      if (!dir.lengthSq()) {
        dir.set(0, 0, 1);
      }
      this.persp.position.set(cx + dir.x * dist, cy + dir.y * dist, cz + dir.z * dist);
      this.controls?.target.set(cx, cy, cz);
      this.controls?.update();
      this.persp.near = Math.max(0.5, dist / 1000);
      this.persp.far = dist * 20;
      this.persp.updateProjectionMatrix();
    }
    this.fitted = true;
    if (user) {
      this.moved = false;
    }
    this.screenOk = false;
    this.dirty = true;
    this.viewChanged();
  }

  private animateView(to: {cx: number; cy: number; k: number}, ms: number) {
    cancelAnimationFrame(this.anim);
    if (ms <= 0) {
      this.view = {...to};
      this.apply2d();
      this.dirty = true;
      return;
    }
    let from = {...this.view};
    let t0 = performance.now();
    let step = (now: number) => {
      let p = Math.min(1, (now - t0) / ms);
      let e = p < 0.5 ? 2 * p * p : 1 - Math.pow(-2 * p + 2, 2) / 2;
      let lk = Math.log(from.k) + (Math.log(to.k) - Math.log(from.k)) * e;
      this.view = {cx: from.cx + (to.cx - from.cx) * e, cy: from.cy + (to.cy - from.cy) * e, k: Math.exp(lk)};
      this.apply2d();
      this.screenOk = false;
      this.dirty = true;
      this.viewChanged();
      if (p < 1) {
        this.anim = requestAnimationFrame(step);
      }
    };
    this.anim = requestAnimationFrame(step);
  }

  /** Centre the view on a node (shifted left by `shiftPx`, to leave room for a panel on the right). */
  centerOn(i: number, ms = 400, shiftPx = 0) {
    if (i < 0 || i >= this.n || Number.isNaN(this.pos[i * 3])) {
      return;
    }
    if (this.dims === 2) {
      this.animateView({cx: this.pos[i * 3] + shiftPx / this.view.k, cy: this.pos[i * 3 + 1], k: this.view.k}, ms);
    } else if (this.controls) {
      let target = new THREE.Vector3(this.pos[i * 3], -this.pos[i * 3 + 1], this.pos[i * 3 + 2]);
      let delta = target.clone().sub(this.controls.target);
      this.controls.target.add(delta);
      this.persp.position.add(delta);
      this.controls.update();
    }
    this.dirty = true;
  }

  zoomBy(f: number) {
    this.moved = true;
    if (this.dims === 2) {
      this.animateView({...this.view, k: Math.min(40, Math.max(0.005, this.view.k * f))}, 200);
    } else if (this.controls) {
      let dir = this.persp.position.clone().sub(this.controls.target);
      dir.multiplyScalar(1 / f);
      this.persp.position.copy(this.controls.target).add(dir);
      this.controls.update();
    }
    this.dirty = true;
  }

  /** Pixels per world unit at the view's centre. */
  get scale(): number {
    if (this.dims === 2) {
      return this.view.k;
    }
    let d = this.controls ? this.persp.position.distanceTo(this.controls.target) : 900;
    return this.h / (2 * Math.tan((this.persp.fov * Math.PI) / 360)) / Math.max(1, d);
  }

  // ------------------------------------------------------------------ projection and picking
  project(x: number, y: number, z = 0): [number, number, boolean] {
    if (this.dims === 2) {
      let {cx, cy, k} = this.view;
      return [(x - cx) * k + this.w / 2, (y - cy) * k + this.h / 2, true];
    }
    this.tmp.set(x, -y, z).project(this.persp);
    return [(this.tmp.x + 1) / 2 * this.w, (1 - this.tmp.y) / 2 * this.h, this.tmp.z < 1 && this.tmp.z > -1];
  }

  /** Screen positions of every node (x, y, and 1 when in front of the camera), worked out once per view change. */
  screenPositions(): Float32Array {
    if (this.screenOk) {
      return this.screen;
    }
    let n = this.n;
    if (this.screen.length !== n * 3) {
      this.screen = new Float32Array(n * 3);
    }
    let s = this.screen;
    if (this.dims === 2) {
      let {cx, cy, k} = this.view;
      let hw = this.w / 2;
      let hh = this.h / 2;
      for (let i = 0; i < n; i++) {
        s[i * 3] = (this.pos[i * 3] - cx) * k + hw;
        s[i * 3 + 1] = (this.pos[i * 3 + 1] - cy) * k + hh;
        s[i * 3 + 2] = 1;
      }
    } else {
      this.persp.updateMatrixWorld();
      let e = new THREE.Matrix4().multiplyMatrices(this.persp.projectionMatrix, this.persp.matrixWorldInverse).elements;
      for (let i = 0; i < n; i++) {
        let x = this.pos[i * 3];
        let y = -this.pos[i * 3 + 1];
        let z = this.pos[i * 3 + 2] || 0;
        let w = e[3] * x + e[7] * y + e[11] * z + e[15];
        let px = (e[0] * x + e[4] * y + e[8] * z + e[12]) / w;
        let py = (e[1] * x + e[5] * y + e[9] * z + e[13]) / w;
        let pz = (e[2] * x + e[6] * y + e[10] * z + e[14]) / w;
        s[i * 3] = (px + 1) / 2 * this.w;
        s[i * 3 + 1] = (1 - py) / 2 * this.h;
        s[i * 3 + 2] = w > 0 && pz < 1 ? w : 0;   // the depth (0 = behind the camera)
      }
    }
    this.grid.clear();
    let c = this.cell;
    for (let i = 0; i < n; i++) {
      if (!s[i * 3 + 2]) {
        continue;
      }
      let gx = Math.floor(s[i * 3] / c);
      let gy = Math.floor(s[i * 3 + 1] / c);
      if (gx < -2 || gy < -2 || gx * c > this.w + 2 * c || gy * c > this.h + 2 * c) {
        continue;
      }
      let key = gx * 100003 + gy;
      let b = this.grid.get(key);
      if (b) {
        b.push(i);
      } else {
        this.grid.set(key, [i]);
      }
    }
    this.screenOk = true;
    this.stats.picks++;
    return s;
  }

  /** Screen radius of node i, in pixels. */
  screenRadius(i: number): number {
    let r = this.radii[i] ?? 4;
    if (this.dims === 2) {
      return Math.min(90, Math.max(2, r * this.view.k));
    }
    let s = this.screenPositions();
    let depth = s[i * 3 + 2] || 1;
    return Math.min(90, Math.max(2, r * (this.h / (2 * Math.tan((this.persp.fov * Math.PI) / 360))) / depth));
  }

  /** The node under a screen point (the nearest within its radius plus a few pixels), or null. */
  pick(x: number, y: number): number | null {
    let s = this.screenPositions();
    let c = this.cell;
    let gx = Math.floor(x / c);
    let gy = Math.floor(y / c);
    let best: number | null = null;
    let bestD = Infinity;
    let span = 3;  // cells around the pointer: big circles (up to ~90 px) are found from their edge
    for (let dx = -span; dx <= span; dx++) {
      for (let dy = -span; dy <= span; dy++) {
        for (let i of this.grid.get((gx + dx) * 100003 + gy + dy) ?? []) {
          if (this.pickable && !this.pickable(i)) {
            continue;
          }
          let d = Math.hypot(s[i * 3] - x, s[i * 3 + 1] - y);
          let r = this.screenRadius(i) + 4;
          if (d <= r && (d < bestD || (this.dims === 3 && Math.abs(d - bestD) < 2 && s[i * 3 + 2] < s[(best ?? i) * 3 + 2]))) {
            best = i;
            bestD = d;
          }
        }
      }
    }
    return best;
  }

  /** The link nearest a screen point (within 5 px), for its tooltip; only on maps small enough to check quickly. */
  pickLink(x: number, y: number): number | null {
    if (this.m > 60000) {
      return null;
    }
    let s = this.screenPositions();
    let best: number | null = null;
    let bestD = 5;
    let rgba = (this.linkGeom.getAttribute('rgba') as THREE.BufferAttribute).array as Uint8Array;
    for (let j = 0; j < this.m; j++) {
      if (rgba[this.slot[j] * 4 + 3] < 20) {
        continue;
      }
      let a = this.links[j * 2] * 3;
      let b = this.links[j * 2 + 1] * 3;
      if (!s[a + 2] || !s[b + 2]) {
        continue;
      }
      let ax = s[a];
      let ay = s[a + 1];
      let bx = s[b];
      let by = s[b + 1];
      let vx = bx - ax;
      let vy = by - ay;
      let len = vx * vx + vy * vy;
      let t = len ? Math.max(0, Math.min(1, ((x - ax) * vx + (y - ay) * vy) / len)) : 0;
      let d = Math.hypot(ax + vx * t - x, ay + vy * t - y);
      if (d < bestD) {
        bestD = d;
        best = j;
      }
    }
    return best;
  }

  // ------------------------------------------------------------------ pointer
  private listen() {
    let c = this.renderer.domElement;
    let local = (ev: {clientX: number; clientY: number}) => {
      let r = c.getBoundingClientRect();
      return [ev.clientX - r.left, ev.clientY - r.top];
    };
    c.addEventListener('pointerdown', ev => {
      let [x, y] = local(ev);
      let node = ev.button === 0 ? this.pick(x, y) : null;
      this.pointer = {x, y, sx: x, sy: y, id: ev.pointerId, down: true, t: performance.now(), node, moved: false, button: ev.button};
      if (node !== null && this.controls) {
        this.controls.enabled = false;  // dragging a node, not turning the view
      }
      if (this.dims === 2 || node !== null) {
        c.setPointerCapture(ev.pointerId);
      }
    });
    c.addEventListener('pointermove', ev => {
      let [x, y] = local(ev);
      let p = this.pointer;
      if (p && p.down) {
        if (!p.moved && Math.hypot(x - p.sx, y - p.sy) > 3) {
          p.moved = true;
        }
        if (p.moved && p.node !== null) {
          this.dragTo(p.node, x, y);
        } else if (p.moved && this.dims === 2 && p.button === 0) {
          this.view.cx -= (x - p.x) / this.view.k;
          this.view.cy -= (y - p.y) / this.view.k;
          this.moved = true;
          this.apply2d();
          this.screenOk = false;
          this.dirty = true;
          this.viewChanged();
        }
        p.x = x;
        p.y = y;
        return;
      }
      this.hoverAt(x, y);
    });
    let up = (ev: PointerEvent) => {
      let p = this.pointer;
      this.pointer = null;
      if (this.controls) {
        this.controls.enabled = true;
      }
      try {
        c.releasePointerCapture(ev.pointerId);
      } catch {
        // not captured
      }
      if (!p) {
        return;
      }
      if (p.node !== null && p.moved) {
        let i = p.node;
        this.pinned.set(i, [this.pos[i * 3], this.pos[i * 3 + 1], this.pos[i * 3 + 2]]);
        this.worker?.postMessage({type: 'release', i, keep: true});
        this.events.dragEnd?.(i);
        return;
      }
      if (!p.moved && p.button === 0) {
        this.events.click?.(p.node, ev);
      }
    };
    c.addEventListener('pointerup', up);
    c.addEventListener('pointercancel', up);
    c.addEventListener('pointerleave', () => {
      if (!this.pointer?.down) {
        this.setHover(null, 0, 0);
        this.events.linkHover?.(null, 0, 0);
      }
    });
    c.addEventListener('contextmenu', ev => {
      ev.preventDefault();
      let [x, y] = local(ev);
      this.events.context?.(this.pick(x, y), x, y);
    });
    c.addEventListener('wheel', ev => {
      let zoom = !this.wheelNeedsKey || ev.ctrlKey || ev.metaKey;
      if (this.controls) {
        this.controls.enableZoom = zoom;  // (OrbitControls, in 3D, listens after this)
      }
      if (!zoom) {
        this.events.wheelHint?.();
        return;  // the page scrolls
      }
      if (this.dims !== 2) {
        return;  // OrbitControls zooms in 3D
      }
      ev.preventDefault();
      let [x, y] = local(ev);
      let v = this.view;
      let k = Math.min(40, Math.max(0.005, v.k * Math.exp(-ev.deltaY * 0.0015)));
      // keep the world point under the cursor where it is
      let wx = v.cx + (x - this.w / 2) / v.k;
      let wy = v.cy + (y - this.h / 2) / v.k;
      v.cx = wx - (x - this.w / 2) / k;
      v.cy = wy - (y - this.h / 2) / k;
      v.k = k;
      this.moved = true;
      this.apply2d();
      this.screenOk = false;
      this.dirty = true;
      this.viewChanged();
    }, {passive: false});
  }

  /** How many links the last frame drew (fewer than all while a huge map moves on a slow GPU). */
  get linksDrawn(): number {
    return this.drawnLinks;
  }

  private viewChanged() {
    this.busyUntil = performance.now() + 300;
    this.events.view?.();
  }

  private hoverPending: [number, number] | null = null;

  private hoverAt(x: number, y: number) {
    let first = !this.hoverPending;
    this.hoverPending = [x, y];
    if (!first) {
      return;
    }
    requestAnimationFrame(() => {
      let at = this.hoverPending;
      this.hoverPending = null;
      if (!at) {
        return;
      }
      let i = this.pick(at[0], at[1]);
      this.setHover(i, at[0], at[1]);
      if (i === null) {
        let l = this.pickLink(at[0], at[1]);
        if (l !== this.hoverL || l !== null) {
          this.hoverL = l;
          this.events.linkHover?.(l, at[0], at[1]);
        }
      } else if (this.hoverL !== null) {
        this.hoverL = null;
        this.events.linkHover?.(null, 0, 0);
      }
    });
  }

  private setHover(i: number | null, x: number, y: number) {
    let c = this.renderer.domElement;
    if (i !== this.hoverI) {
      this.hoverI = i;
      c.style.cursor = i !== null ? 'pointer' : this.dims === 2 ? 'grab' : 'default';
      this.dirty = true;
    }
    this.events.hover?.(i, x, y);
  }

  get hovered(): number | null {
    return this.hoverI;
  }

  private dragTo(i: number, x: number, y: number) {
    let wx: number;
    let wy: number;
    let wz = 0;
    if (this.dims === 2) {
      wx = this.view.cx + (x - this.w / 2) / this.view.k;
      wy = this.view.cy + (y - this.h / 2) / this.view.k;
    } else {
      // along the plane facing the camera through the node
      let p = new THREE.Vector3(this.pos[i * 3], -this.pos[i * 3 + 1], this.pos[i * 3 + 2] || 0);
      let normal = new THREE.Vector3();
      this.persp.getWorldDirection(normal);
      this.dragPlane.setFromNormalAndCoplanarPoint(normal, p);
      let ray = new THREE.Raycaster();
      ray.setFromCamera(new THREE.Vector2(x / this.w * 2 - 1, -(y / this.h) * 2 + 1), this.persp);
      let hit = new THREE.Vector3();
      if (!ray.ray.intersectPlane(this.dragPlane, hit)) {
        return;
      }
      wx = hit.x;
      wy = -hit.y;
      wz = hit.z;
    }
    this.pos[i * 3] = wx;
    this.pos[i * 3 + 1] = wy;
    this.pos[i * 3 + 2] = wz;
    this.moved = true;
    this.worker?.postMessage({type: 'drag', i, x: wx, y: wy, z: wz});
    if (this.paused || this.holding) {
      this.upload();
    }
  }

  // ------------------------------------------------------------------ held positions (tree layouts)
  /** Ease every node to these positions (NaN: leave it) and hold them there; the force layout waits meanwhile. */
  holdAt(target: Float32Array, ms = 700, then?: () => void) {
    this.holding = true;
    this.worker?.postMessage({type: 'pause'});
    let from = this.pos.slice();
    let t0 = performance.now();
    let step = (now: number) => {
      let p = Math.min(1, (now - t0) / ms);
      let e = p < 0.5 ? 4 * p * p * p : 1 - Math.pow(-2 * p + 2, 3) / 2;
      for (let i = 0; i < this.n; i++) {
        for (let d = 0; d < 3; d++) {
          let to = target[i * 3 + d];
          let fr = from[i * 3 + d];
          if (Number.isNaN(to)) {
            continue;
          }
          this.pos[i * 3 + d] = Number.isNaN(fr) ? to : fr + (to - fr) * e;
        }
      }
      this.upload();
      if (p < 1) {
        requestAnimationFrame(step);
      } else {
        then?.();
      }
    };
    requestAnimationFrame(step);
  }

  /** Back to the force layout, from where the nodes are now. */
  release() {
    if (!this.holding) {
      return;
    }
    this.holding = false;
    this.worker?.postMessage({type: 'positions', positions: this.pos.slice()});
    if (!this.paused) {
      this.worker?.postMessage({type: 'resume', alpha: 0.5});
    }
  }

  // ------------------------------------------------------------------ drawing
  private loop = () => {
    this.raf = requestAnimationFrame(this.loop);
    if (this.controls) {
      this.controls.update();
    }
    let t = performance.now();
    let st = this.stats;
    if (t - st.last > 1000) {
      st.fps = Math.round(st.frames * 1000 / (t - st.last));
      st.frames = 0;
      st.last = t;
    }
    // while it moves (the layout running, the view turning), a slow GPU draws an even sample of a huge map's links
    let lively = (!this.settled && !this.paused && !this.holding) || t < this.busyUntil || !!this.pointer?.down;
    let want = lively ? Math.min(this.m, Math.round(this.linkBudget)) : this.m;
    if (want !== this.drawnLinks) {
      this.drawnLinks = want;
      this.linkGeom.instanceCount = want;
      this.dirty = true;
    }
    if (!this.dirty) {
      return;
    }
    this.dirty = false;
    if (lively && this.lastFrame && t - this.lastFrame < 500) {
      this.frameGap = this.frameGap * 0.8 + (t - this.lastFrame) * 0.2;
      if (this.frameGap > 45 && this.linkBudget > 20000) {
        this.linkBudget *= 0.8;
      } else if (this.frameGap < 22 && this.linkBudget < this.m) {
        this.linkBudget = Math.min(this.m, this.linkBudget * 1.1 + 1000);
      }
    }
    this.lastFrame = t;
    if (this.dims === 2) {
      this.apply2d();
    } else {
      this.nodeMat.uniforms.scale.value = this.h / (2 * Math.tan((this.persp.fov * Math.PI) / 360));
    }
    this.renderer.render(this.scene, this.camera);
    this.paint();
    let ms = performance.now() - t;
    st.frameMs = st.frameMs * 0.9 + ms * 0.1;
    st.frames++;
  };

  private paint() {
    let ctx = this.overlay.getContext('2d');
    if (!ctx) {
      return;
    }
    let dpr = this.renderer.getPixelRatio();
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, this.w, this.h);
    if (!this.drawOverlay || !this.n) {
      return;
    }
    let s = this.screenPositions();
    this.drawOverlay({
      ctx, width: this.w, height: this.h, dims: this.dims, scale: this.scale,
      at: i => [s[i * 3], s[i * 3 + 1], s[i * 3 + 2] > 0],
      radius: i => this.screenRadius(i),
      point: (x, y, z = 0) => this.project(x, y, z)
    });
  }

  /** The picture as it is now (the map and what's drawn over it), as a PNG data URL. */
  toPNG(background: string): string {
    this.renderer.render(this.scene, this.camera);
    this.paint();
    let dpr = this.renderer.getPixelRatio();
    let out = document.createElement('canvas');
    out.width = Math.round(this.w * dpr);
    out.height = Math.round(this.h * dpr);
    let ctx = out.getContext('2d')!;
    ctx.fillStyle = background;
    ctx.fillRect(0, 0, out.width, out.height);
    ctx.drawImage(this.renderer.domElement, 0, 0);
    ctx.drawImage(this.overlay, 0, 0);
    return out.toDataURL('image/png');
  }

  destroy() {
    cancelAnimationFrame(this.raf);
    cancelAnimationFrame(this.anim);
    this.ro.disconnect();
    this.worker?.terminate();
    this.worker = null;
    this.controls?.dispose();
    this.nodeGeom.dispose();
    this.linkGeom.dispose();
    this.posTex.dispose();
    this.nodeMat.dispose();
    this.linkMat.dispose();
    this.renderer.dispose();
    this.renderer.forceContextLoss();
    this.box.innerHTML = '';
  }
}
