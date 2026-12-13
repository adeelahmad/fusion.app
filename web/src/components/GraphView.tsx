// The knowledge graph drawn: people (voices; not-yet-named ones with a dashed ring) and what they mention, laid out
// by a force simulation on a canvas. Colour and shape both say the type (colour alone never does), a legend sits
// above, the most connected are labelled (all of them when zoomed in), hovering tells a node, clicking selects it
// and dims the rest, the wheel zooms, dragging the background pans and dragging a node moves it.
import {useEffect, useMemo, useRef, useState} from 'react';
import {shapePath, tintOf, typeColor as lookColor, typeLook} from '../graph/look';
import {forceCenter, forceCollide, forceLink, forceManyBody, forceSimulation, forceX, forceY} from 'd3-force';
import type {Simulation, SimulationLinkDatum, SimulationNodeDatum} from 'd3-force';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {usePalette, useTheme} from '../theme';

export interface GNode {
  id: string;
  kind: 'voice' | 'speaker' | 'entity' | 'recording';
  name: string;
  type: string;
  named?: boolean;
  weight: number;
  links: number;
  group?: number | null;
  entity_id?: number;
  voice_id?: number;
  media_id?: number;
  uri?: string | null;
  value?: string | null;
  mentions?: number;
  dated?: number | null;
}
export interface GEdge {
  source: string;
  target: string;
  kind: 'talk' | 'mention' | 'relation' | 'meta' | 'spoke';
  label: string;
  weight: number;
  relation_id?: number;
  origin?: string;
}
export interface GraphData {
  nodes: GNode[];
  edges: GEdge[];
  focus?: string | null;
  stats?: Record<string, any>;
}

// type -> categorical slot (the palette's fixed order); Other and recordings are the neutral grey
export const TYPES = ['Person', 'Location', 'Organization', 'Event', 'Date', 'Product', 'Concept', 'Other'] as const;
export const TYPE_LABEL: Record<string, string> = {
  Person: 'People', Location: 'Places', Organization: 'Organisations', Event: 'Occasions', Date: 'Dates',
  Product: 'Products', Concept: 'Ideas', Other: 'Other', Recording: 'Recordings'
};

export function useTypeColor() {
  let pal = usePalette();
  return (type: string) => lookColor(type, pal.dark);
}

type Shape = 'circle' | 'square' | 'triangle' | 'diamond' | 'pentagon' | 'hexagon' | 'ring' | 'dot' | 'rect';
const SHAPE: Record<string, Shape> = {
  Person: 'circle', Organization: 'square', Location: 'triangle', Event: 'diamond', Date: 'pentagon',
  Product: 'hexagon', Concept: 'ring', Other: 'dot', Recording: 'rect'
};

/** A type's shape as Fusion draws it: an outline in its colour round a pale tint (the legend's, the lists' icon). */
export function ShapeIcon({type, color, size = 14}: {type: string; color?: string; size?: number}) {
  let {dark} = useTheme();
  let stroke = color || lookColor(type, dark);
  let sh = shapePath(typeLook(type).shape, size);
  let fill = tintOf(stroke.startsWith('#') ? stroke : lookColor(type, dark), dark);
  return (
    <svg width={size} height={size} viewBox={`0 0 ${size} ${size}`} aria-hidden="true" style={{flexShrink: 0}}>
      {sh.circle ? <circle cx={sh.circle[0]} cy={sh.circle[1]} r={sh.circle[2]} fill={fill} stroke={stroke} strokeWidth={1.4} />
        : <path d={sh.d} fill={fill} stroke={stroke} strokeWidth={1.4} strokeLinejoin="round" fillRule="evenodd" />}
    </svg>
  );
}

interface SimNode extends SimulationNodeDatum {
  n: GNode;
  r: number;
}
interface SimLink extends SimulationLinkDatum<SimNode> {
  e: GEdge;
}

function radius(n: GNode) {
  let base = n.kind === 'voice' ? 7 : n.kind === 'recording' ? 6 : 4;
  return Math.min(22, base + Math.sqrt(Math.max(0, n.weight)) * 1.4);
}

function drawShape(ctx: CanvasRenderingContext2D, shape: Shape, x: number, y: number, r: number) {
  ctx.beginPath();
  let poly = (count: number, rot = -Math.PI / 2) => {
    for (let i = 0; i < count; i++) {
      let a = rot + (i * 2 * Math.PI) / count;
      let px = x + r * Math.cos(a);
      let py = y + r * Math.sin(a);
      if (i === 0) {
        ctx.moveTo(px, py);
      } else {
        ctx.lineTo(px, py);
      }
    }
    ctx.closePath();
  };
  switch (shape) {
    case 'square':
      ctx.rect(x - r * 0.85, y - r * 0.85, r * 1.7, r * 1.7);
      break;
    case 'rect':
      ctx.roundRect(x - r * 1.3, y - r * 0.75, r * 2.6, r * 1.5, 3);
      break;
    case 'triangle':
      poly(3);
      break;
    case 'diamond':
      poly(4);
      break;
    case 'pentagon':
      poly(5);
      break;
    case 'hexagon':
      poly(6, 0);
      break;
    default:
      ctx.arc(x, y, shape === 'dot' ? r * 0.75 : r, 0, Math.PI * 2);
  }
}

export function GraphView({data, height = 560, selected, onSelect, colorBy = 'type', groupColors}: {
  data: GraphData;
  height?: number | string;
  selected?: string | null;
  onSelect?: (id: string | null) => void;
  colorBy?: 'type' | 'group';
  groupColors?: Map<number, number>;
}) {
  let pal = usePalette();
  let typeColor = useTypeColor();
  let box = useRef<HTMLDivElement>(null);
  let canvas = useRef<HTMLCanvasElement>(null);
  let sim = useRef<Simulation<SimNode, SimLink> | null>(null);
  let nodesRef = useRef<SimNode[]>([]);
  let linksRef = useRef<SimLink[]>([]);
  let view = useRef({k: 1, x: 0, y: 0, fitted: false});
  let moved = useRef(false);   // the person zoomed or panned: the view stays where they put it
  let size = useRef({w: 800, h: 560});
  let hoverRef = useRef<SimNode | null>(null);
  let selRef = useRef<string | null>(selected ?? null);
  let frame = useRef(0);
  let [hover, setHover] = useState<{n: GNode; x: number; y: number} | null>(null);
  selRef.current = selected ?? null;

  let neighbours = useMemo(() => {
    let m = new Map<string, Set<string>>();
    for (let e of data.edges) {
      (m.get(e.source) || m.set(e.source, new Set()).get(e.source)!).add(e.target);
      (m.get(e.target) || m.set(e.target, new Set()).get(e.target)!).add(e.source);
    }
    return m;
  }, [data]);
  let labelled = useMemo(() => {
    let top = [...data.nodes].sort((a, b) => b.weight - a.weight).slice(0, data.nodes.length > 200 ? 18 : 40);
    return new Set(top.map(n => n.id));
  }, [data]);

  let colorOf = (n: GNode) => {
    if (n.kind === 'recording') {
      return pal.dark ? '#8a8a8a' : '#6d6d6d';
    }
    if (colorBy === 'group' && n.group != null && groupColors) {
      return pal.slot(groupColors.get(n.group) ?? -1);
    }
    return typeColor(n.kind === 'voice' || n.kind === 'speaker' ? 'Person' : n.type);
  };

  let draw = () => {
    frame.current = 0;
    let c = canvas.current;
    if (!c) {
      return;
    }
    let ctx = c.getContext('2d');
    if (!ctx) {
      return;
    }
    let dpr = window.devicePixelRatio || 1;
    let {w, h} = size.current;
    let {k, x: tx, y: ty} = view.current;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, w, h);
    ctx.translate(tx, ty);
    ctx.scale(k, k);
    let sel = selRef.current;
    let near = sel ? neighbours.get(sel) || new Set<string>() : null;
    let lit = (id: string) => !near || id === sel || near.has(id);
    // edges
    for (let l of linksRef.current) {
      let s = l.source as SimNode;
      let t = l.target as SimNode;
      if (s.x == null || t.x == null) {
        continue;
      }
      let on = !near || ((s.n.id === sel || t.n.id === sel));
      ctx.globalAlpha = on ? (l.e.kind === 'talk' ? 0.55 : 0.35) : 0.06;
      ctx.strokeStyle = l.e.kind === 'relation' && l.e.label !== 'mentioned with' ? pal.ink.primary : pal.ink.secondary;
      ctx.lineWidth = (l.e.kind === 'talk' ? 1.2 + Math.min(4, Math.log2(1 + l.e.weight)) : 0.8 + Math.min(2.5, Math.log2(1 + l.e.weight) * 0.6)) / k;
      ctx.setLineDash(l.e.kind === 'meta' || l.e.kind === 'spoke' ? [4 / k, 3 / k] : []);
      ctx.beginPath();
      ctx.moveTo(s.x!, s.y!);
      ctx.lineTo(t.x!, t.y!);
      ctx.stroke();
    }
    ctx.setLineDash([]);
    // nodes
    for (let p of nodesRef.current) {
      if (p.x == null) {
        continue;
      }
      let n = p.n;
      ctx.globalAlpha = lit(n.id) ? 1 : 0.18;
      let col = colorOf(n);
      let shape: Shape = n.kind === 'recording' ? 'rect' : n.kind === 'voice' || n.kind === 'speaker' ? 'circle' : (SHAPE[n.type] || 'dot');
      drawShape(ctx, shape, p.x, p.y!, p.r);
      if (shape === 'ring') {
        ctx.lineWidth = Math.max(1.5, p.r / 2.5);
        ctx.strokeStyle = col;
        ctx.stroke();
      } else {
        ctx.fillStyle = col;
        ctx.fill();
      }
      if (n.kind === 'voice' || n.kind === 'speaker') {  // people: a ring in the surface colour; dashed when not named
        ctx.lineWidth = 2 / k;
        ctx.strokeStyle = pal.ink.surface;
        ctx.setLineDash(n.named ? [] : [3, 2]);
        ctx.beginPath();
        ctx.arc(p.x, p.y!, p.r * 0.62, 0, Math.PI * 2);
        ctx.stroke();
        ctx.setLineDash([]);
      }
      if (n.id === sel || hoverRef.current === p) {
        ctx.lineWidth = 2.5 / k;
        ctx.strokeStyle = pal.ink.primary;
        drawShape(ctx, 'circle', p.x, p.y!, p.r + 4 / k);
        ctx.stroke();
      }
    }
    // labels
    ctx.globalAlpha = 1;
    ctx.font = `${12 / k}px system-ui, sans-serif`;
    ctx.textAlign = 'center';
    ctx.textBaseline = 'top';
    for (let p of nodesRef.current) {
      if (p.x == null) {
        continue;
      }
      let n = p.n;
      let show = n.id === sel || hoverRef.current === p || (near ? near.has(n.id) : (labelled.has(n.id) || k > 1.6));
      if (!show) {
        continue;
      }
      let label = n.name.length > 28 ? n.name.slice(0, 26) + '…' : n.name;
      let yy = p.y! + p.r + 3 / k;
      ctx.lineWidth = 3 / k;
      ctx.strokeStyle = pal.ink.surface;
      ctx.strokeText(label, p.x, yy);
      ctx.fillStyle = lit(n.id) ? pal.ink.primary : pal.ink.secondary;
      ctx.fillText(label, p.x, yy);
    }
  };
  let redraw = () => {
    if (!frame.current) {
      frame.current = requestAnimationFrame(draw);
    }
  };

  let fit = () => {
    let ns = nodesRef.current.filter(p => p.x != null);
    if (!ns.length) {
      return;
    }
    let x0 = Math.min(...ns.map(p => p.x! - p.r));
    let x1 = Math.max(...ns.map(p => p.x! + p.r));
    let y0 = Math.min(...ns.map(p => p.y! - p.r));
    let y1 = Math.max(...ns.map(p => p.y! + p.r + 14));
    let {w, h} = size.current;
    let k = Math.min(1.5, 0.9 * Math.min(w / Math.max(1, x1 - x0), h / Math.max(1, y1 - y0)));
    view.current = {k, x: w / 2 - k * (x0 + x1) / 2, y: h / 2 - k * (y0 + y1) / 2, fitted: true};
    redraw();
  };

  // the layout: kept positions for nodes still there, new ones near their neighbours
  useEffect(() => {
    let old = new Map(nodesRef.current.map(p => [p.n.id, p]));
    let ns: SimNode[] = data.nodes.map(n => {
      let o = old.get(n.id);
      return {n, r: radius(n), x: o?.x, y: o?.y, vx: o?.vx, vy: o?.vy};
    });
    let byId = new Map(ns.map(p => [p.n.id, p]));
    let ls: SimLink[] = data.edges.filter(e => byId.has(e.source) && byId.has(e.target))
      .map(e => ({source: byId.get(e.source)!, target: byId.get(e.target)!, e}));
    nodesRef.current = ns;
    linksRef.current = ls;
    view.current.fitted = false;
    moved.current = false;
    sim.current?.stop();
    let big = ns.length > 600;
    let s = forceSimulation<SimNode, SimLink>(ns)
      .force('link', forceLink<SimNode, SimLink>(ls).id(d => d.n.id)
        .distance(l => ({talk: 70, mention: 85, relation: 80, meta: 95, spoke: 55}[l.e.kind] || 80))
        .strength(l => Math.min(1, 0.25 + Math.log2(1 + l.e.weight) * 0.12)))
      .force('charge', forceManyBody<SimNode>().strength(d => -60 - d.r * 9).distanceMax(big ? 260 : 420))
      .force('collide', forceCollide<SimNode>(d => d.r + 3))
      .force('center', forceCenter(0, 0))
      .force('x', forceX(0).strength(0.03))
      .force('y', forceY(0).strength(0.03))
      .alphaDecay(big ? 0.05 : 0.03);
    let ticks = 0;
    s.on('tick', () => {
      ticks++;
      if (!moved.current && (ticks % 3 === 0 || !view.current.fitted)) {
        fit();  // follow the layout as it settles, until the person moves the view
      }
      redraw();
    });
    s.on('end', () => {
      if (!moved.current) {
        fit();
      }
    });
    sim.current = s;
    return () => {
      s.stop();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [data]);

  useEffect(redraw, [selected, colorBy, pal.dark]);  // eslint-disable-line react-hooks/exhaustive-deps

  // size
  useEffect(() => {
    let el = box.current;
    let c = canvas.current;
    if (!el || !c) {
      return;
    }
    let ro = new ResizeObserver(() => {
      let w = el.clientWidth;
      let h = el.clientHeight;
      let dpr = window.devicePixelRatio || 1;
      c.width = Math.round(w * dpr);
      c.height = Math.round(h * dpr);
      c.style.width = `${w}px`;
      c.style.height = `${h}px`;
      let first = size.current.w === 800 && size.current.h === 560;
      size.current = {w, h};
      if (first || !view.current.fitted) {
        fit();
      }
      redraw();
    });
    ro.observe(el);
    return () => ro.disconnect();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // pointer: hover, select, drag a node, pan, zoom
  useEffect(() => {
    let c = canvas.current;
    if (!c) {
      return;
    }
    let toWorld = (ev: {clientX: number; clientY: number}) => {
      let rect = c!.getBoundingClientRect();
      let {k, x, y} = view.current;
      return {sx: ev.clientX - rect.left, sy: ev.clientY - rect.top, wx: (ev.clientX - rect.left - x) / k, wy: (ev.clientY - rect.top - y) / k};
    };
    let hit = (wx: number, wy: number) => {
      let best: SimNode | null = null;
      let bestD = Infinity;
      for (let p of nodesRef.current) {
        if (p.x == null) {
          continue;
        }
        let d = Math.hypot(p.x - wx, p.y! - wy);
        if (d < p.r + 4 / view.current.k && d < bestD) {
          best = p;
          bestD = d;
        }
      }
      return best;
    };
    let drag: {node: SimNode | null; sx: number; sy: number; vx: number; vy: number; moved: boolean} | null = null;
    let down = (ev: PointerEvent) => {
      let {sx, sy, wx, wy} = toWorld(ev);
      drag = {node: hit(wx, wy), sx, sy, vx: view.current.x, vy: view.current.y, moved: false};
      c!.setPointerCapture(ev.pointerId);
    };
    let move = (ev: PointerEvent) => {
      let {sx, sy, wx, wy} = toWorld(ev);
      if (drag) {
        if (Math.hypot(sx - drag.sx, sy - drag.sy) > 3) {
          drag.moved = true;
        }
        if (drag.moved) {
          moved.current = true;
        }
        if (drag.node && drag.moved) {
          drag.node.fx = wx;
          drag.node.fy = wy;
          sim.current?.alphaTarget(0.2).restart();
        } else if (!drag.node) {
          view.current.x = drag.vx + sx - drag.sx;
          view.current.y = drag.vy + sy - drag.sy;
          redraw();
        }
        return;
      }
      let h = hit(wx, wy);
      if (h !== hoverRef.current) {
        hoverRef.current = h;
        c!.style.cursor = h ? 'pointer' : 'grab';
        setHover(h ? {n: h.n, x: sx, y: sy} : null);
        redraw();
      } else if (h) {
        setHover({n: h.n, x: sx, y: sy});
      }
    };
    let up = (ev: PointerEvent) => {
      if (drag) {
        if (drag.node) {
          if (drag.moved) {
            sim.current?.alphaTarget(0);
            drag.node.fx = null;
            drag.node.fy = null;
          } else {
            onSelect?.(drag.node.n.id === selRef.current ? null : drag.node.n.id);
          }
        } else if (!drag.moved) {
          onSelect?.(null);
        }
      }
      drag = null;
      try {
        c!.releasePointerCapture(ev.pointerId);
      } catch {
        // already released
      }
    };
    let wheel = (ev: WheelEvent) => {
      if (!ev.ctrlKey && !ev.metaKey) {
        return;  // in the page the wheel scrolls it; Ctrl/⌘ + wheel (or a pinch) zooms the picture
      }
      ev.preventDefault();
      moved.current = true;
      let {sx, sy} = toWorld(ev);
      let v = view.current;
      let k = Math.min(8, Math.max(0.08, v.k * Math.exp(-ev.deltaY * 0.0015)));
      v.x = sx - (sx - v.x) * (k / v.k);
      v.y = sy - (sy - v.y) * (k / v.k);
      v.k = k;
      redraw();
    };
    let leave = () => {
      hoverRef.current = null;
      setHover(null);
      redraw();
    };
    c.addEventListener('pointerdown', down);
    c.addEventListener('pointermove', move);
    c.addEventListener('pointerup', up);
    c.addEventListener('wheel', wheel, {passive: false});
    c.addEventListener('pointerleave', leave);
    return () => {
      c!.removeEventListener('pointerdown', down);
      c!.removeEventListener('pointermove', move);
      c!.removeEventListener('pointerup', up);
      c!.removeEventListener('wheel', wheel);
      c!.removeEventListener('pointerleave', leave);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [onSelect]);

  let zoom = (f: number) => {
    moved.current = true;
    let v = view.current;
    let {w, h} = size.current;
    let k = Math.min(8, Math.max(0.08, v.k * f));
    v.x = w / 2 - (w / 2 - v.x) * (k / v.k);
    v.y = h / 2 - (h / 2 - v.y) * (k / v.k);
    v.k = k;
    redraw();
  };

  let hoverEdges = hover ? data.edges.filter(e => e.source === hover.n.id || e.target === hover.n.id) : [];
  return (
    <div ref={box} className={style({position: 'relative', width: 'full', overflow: 'hidden', borderRadius: 'lg', backgroundColor: 'layer-1'})}
      style={{height}}>
      <canvas ref={canvas} role="img" aria-label={`A graph of ${data.nodes.length} people and things, ${data.edges.length} connections`}
        className={style({display: 'block', touchAction: 'none'})} style={{cursor: 'grab'}} />
      <div className={style({position: 'absolute', top: 8, right: 8, display: 'flex', gap: 4})}>
        <button type="button" className={mapButton} onClick={() => zoom(1.3)} aria-label="Zoom in">+</button>
        <button type="button" className={mapButton} onClick={() => zoom(1 / 1.3)} aria-label="Zoom out">−</button>
        <button type="button" className={mapButton} onClick={() => {
          moved.current = false;
          fit();
        }} aria-label="Fit to view">⤢</button>
      </div>
      {hover && (
        <div className={tip} style={{left: Math.min(hover.x + 14, size.current.w - 240), top: Math.min(hover.y + 14, size.current.h - 90)}}>
          <div className={style({font: 'ui', fontWeight: 'bold'})}>{hover.n.name}</div>
          <div className={style({font: 'ui-xs', color: 'neutral-subdued'})}>
            {hover.n.kind === 'voice' ? (hover.n.named ? 'Person' : 'A voice not named yet') : hover.n.kind === 'speaker' ? 'A speaker with no voice yet' :
              hover.n.kind === 'recording' ? 'Recording' : (TYPE_LABEL[hover.n.type] || hover.n.type).replace(/s$/, '')}
            {` · ${hover.n.links} connection${hover.n.links === 1 ? '' : 's'}`}
            {hover.n.mentions ? ` · said ${hover.n.mentions}×` : ''}
          </div>
          {hoverEdges.slice(0, 4).map((e, i) => {
            let other = data.nodes.find(n => n.id === (e.source === hover.n.id ? e.target : e.source));
            return <div key={i} className={style({font: 'ui-xs'})}>{e.source === hover.n.id ? '' : '← '}{e.label} {other?.name}</div>;
          })}
        </div>
      )}
    </div>
  );
}

export function Legend({data, hidden, onToggle}: {data: GraphData; hidden?: Set<string>; onToggle?: (type: string) => void}) {
  let typeColor = useTypeColor();
  let counts = new Map<string, number>();
  let unnamed = 0;
  for (let n of data.nodes) {
    let t = n.kind === 'recording' ? 'Recording' : n.kind === 'voice' || n.kind === 'speaker' ? 'Person' : n.type;
    counts.set(t, (counts.get(t) || 0) + 1);
    if ((n.kind === 'voice' || n.kind === 'speaker') && !n.named) {
      unnamed++;
    }
  }
  let order = [...TYPES, 'Recording'].filter(t => counts.has(t));
  return (
    <div role="group" aria-label="Types" className={style({display: 'flex', flexWrap: 'wrap', gap: 8, alignItems: 'center'})}>
      {order.map(t => {
        let off = hidden?.has(t);
        return (
          <button key={t} type="button" aria-pressed={!off} onClick={() => onToggle?.(t)} className={legendItem}
            style={{opacity: off ? 0.45 : 1}} disabled={!onToggle}>
            <ShapeIcon type={t} color={t === 'Recording' ? '#6d6d6d' : typeColor(t)} />
            {TYPE_LABEL[t] || t} <span className={style({color: 'neutral-subdued'})}>{counts.get(t)}</span>
          </button>
        );
      })}
      {unnamed > 0 && <span className={style({font: 'ui-xs', color: 'neutral-subdued'})}>dashed ring: not named yet ({unnamed})</span>}
    </div>
  );
}

const mapButton = style({
  size: 28,
  font: 'ui',
  borderRadius: 'default',
  borderWidth: 1,
  borderStyle: 'solid',
  borderColor: 'gray-300',
  backgroundColor: 'layer-2',
  color: 'neutral',
  cursor: 'pointer',
  padding: 0
});
const tip = style({
  position: 'absolute',
  zIndex: 2,
  padding: 8,
  borderRadius: 'default',
  backgroundColor: 'layer-2',
  boxShadow: 'elevated',
  pointerEvents: 'none',
  maxWidth: 240
});
const legendItem = style({
  display: 'flex',
  alignItems: 'center',
  gap: 4,
  font: 'ui-sm',
  color: 'neutral',
  backgroundColor: 'transparent',
  borderWidth: 0,
  padding: 0,
  cursor: 'pointer'
});
