// Where everyone stands in the family picture: a generation a row (parents above their children), partners side by
// side, children under their parents. Nothing here is guessed: only the relationships the person said are drawn.
export interface Tie {id: number; relation: string; family: boolean; up: number | null; src: number; src_name: string; src_word: string; dst: number; dst_name: string; dst_word: string}
export interface Placed {id: number; x: number; y: number}
export interface Edge {key: string; d: string; kind: 'child' | 'partner' | 'sibling' | 'far'; at?: [number, number]; word?: string}

export const WIDTH = 156;
export const HEIGHT = 68;
const GAP = 28;
const ROW = 146;

/** Each person's generation, 0 at the top, worked out from tie to tie. */
function generations(ids: number[], ties: Tie[], me: number | null): {gen: Map<number, number>; groups: number[][]} {
  let gen = new Map<number, number>();
  let groups: number[][] = [];
  for (let start of [...ids].sort((a, b) => Number(b === me) - Number(a === me))) {
    if (gen.has(start)) {
      continue;
    }
    let group = [start];
    gen.set(start, 0);
    for (let i = 0; i < group.length; i++) {
      let at = gen.get(group[i])!;
      for (let t of ties) {
        let up = t.up || 0;
        let to: [number, number] | null = t.src === group[i] ? [t.dst, at + up] : t.dst === group[i] ? [t.src, at - up] : null;
        if (to && !gen.has(to[0])) {
          gen.set(...to);
          group.push(to[0]);
        }
      }
    }
    let top = Math.min(...group.map(g => gen.get(g)!));
    group.forEach(g => gen.set(g, gen.get(g)! - top));
    groups.push(group);
  }
  return {gen, groups};
}

export function layout(people: number[], all: Tie[], me: number | null): {placed: Placed[]; edges: Edge[]; width: number; height: number} {
  let ties = all.filter(t => t.family && people.includes(t.src) && people.includes(t.dst));
  let ids = people.filter(p => ties.some(t => t.src === p || t.dst === p));
  let {gen, groups} = generations(ids, ties, me);
  let step = WIDTH + GAP;
  let x = new Map<number, number>();
  let left = 0;
  for (let group of groups) {
    let of = ties.filter(t => group.includes(t.src));
    let partners = of.filter(t => t.relation === 'partner_of');
    // partners in one generation move as one
    let unit = new Map<number, number[]>();
    group.forEach(g => unit.set(g, [g]));
    for (let t of partners) {
      let [a, b] = [unit.get(t.src)!, unit.get(t.dst)!];
      if (a !== b && gen.get(t.src) === gen.get(t.dst)) {
        // who both of them are partners of stands between them
        let joined = a[0] === t.src && a.length > 1 ? [...b, ...a] : [...a, ...b];
        joined.forEach(g => unit.set(g, joined));
      }
    }
    let rows: number[][][] = [];
    for (let u of new Set(unit.values())) {
      (rows[gen.get(u[0])!] ||= []).push(u);
    }
    for (let k = 0; k < rows.length; k++) {
      let at = 0;
      for (let u of rows[k] ||= []) {
        u.forEach(g => x.set(g, step * at++));
      }
    }
    // a unit goes where those it's tied to are: over its children, under its parents, beside its siblings
    let pull = (u: number[], weight: (t: Tie) => number) => {
      let sum = 0;
      let n = 0;
      for (let t of of) {
        for (let [a, b] of [[t.src, t.dst], [t.dst, t.src]]) {
          if (u.includes(a) && !u.includes(b)) {
            let w = weight(t);
            // (the member itself should line up, not the unit's middle)
            let off = (u.indexOf(a) - (u.length - 1) / 2) * step;
            sum += w * (x.get(b)! - off);
            n += w;
          }
        }
      }
      return n ? sum / n : null;
    };
    let middle = (u: number[]) => (x.get(u[0])! + x.get(u[u.length - 1])!) / 2;
    for (let turn = 0; turn < 24; turn++) {
      let order = turn % 2 ? [...rows].reverse() : rows;
      for (let row of order) {
        let want = row.map(u => ({u, at: pull(u, t => (t.relation === 'parent_of' ? 3 : t.relation === 'sibling_of' ? 1 : 0.5)) ?? middle(u)}));
        want.sort((a, b) => a.at - b.at || a.u[0] - b.u[0]);
        let end = -Infinity;
        let shift = 0;
        let starts = want.map(({u, at}) => {
          let from = Math.max(at - ((u.length - 1) / 2) * step, end);
          end = from + u.length * step;
          shift += (at - ((u.length - 1) / 2) * step) - from;
          return from;
        });
        shift /= want.length || 1;
        want.forEach(({u}, i) => u.forEach((g, k) => x.set(g, starts[i] + shift + k * step)));
      }
    }
    let low = Math.min(...group.map(g => x.get(g)!));
    group.forEach(g => x.set(g, Math.round(x.get(g)! - low + left)));
    left = Math.max(...group.map(g => x.get(g)!)) + step + GAP;
  }
  let placed = ids.map(id => ({id, x: x.get(id)!, y: gen.get(id)! * ROW + 14}));
  let where = new Map(placed.map(p => [p.id, p]));
  let edges: Edge[] = [];
  let mid = (p: Placed) => p.x + WIDTH / 2;
  let partnerOf = (a: number, b: number) => ties.find(t => t.relation === 'partner_of' && ((t.src === a && t.dst === b) || (t.src === b && t.dst === a)));
  let done = new Set<string>();
  for (let t of ties) {
    let [a, b] = [where.get(t.src)!, where.get(t.dst)!];
    if (t.relation === 'partner_of' && a.y === b.y) {
      let [l, r] = a.x < b.x ? [a, b] : [b, a];
      let y = l.y + HEIGHT / 2;
      edges.push({key: `t${t.id}`, kind: 'partner', d: r.x - l.x <= step + 1 ? `M${l.x + WIDTH} ${y}H${r.x}` : `M${mid(l)} ${l.y + HEIGHT}V${l.y + HEIGHT + 12}H${mid(r)}V${r.y + HEIGHT}`});
    } else if (t.relation === 'parent_of') {
      // two parents who are partners share one line down
      let other = ties.find(o => o.relation === 'parent_of' && o.dst === t.dst && o.src !== t.src && partnerOf(o.src, t.src));
      let o = other && where.get(other.src);
      let pair = o && o.y === a.y && Math.abs(o.x - a.x) <= step + 1 ? o : null;
      let key = pair ? `c${[t.src, other!.src].sort().join('-')}-${t.dst}` : `t${t.id}`;
      if (done.has(key)) {
        continue;
      }
      done.add(key);
      let fx = pair ? (mid(a) + mid(pair)) / 2 : mid(a);
      let fy = pair ? a.y + HEIGHT / 2 : a.y + HEIGHT;
      let turn = b.y - 30;
      edges.push({key, kind: 'child', d: `M${fx} ${fy}V${turn}H${mid(b)}V${b.y}`});
    } else if (t.relation === 'sibling_of') {
      // (a parent of both says it already)
      let shared = ties.some(p => p.relation === 'parent_of' && p.dst === t.src && ties.some(q => q.relation === 'parent_of' && q.dst === t.dst && q.src === p.src));
      if (!shared) {
        edges.push({key: `t${t.id}`, kind: 'sibling', d: `M${mid(a)} ${a.y}V${a.y - 12}H${mid(b)}V${b.y}`});
      }
    } else {
      // an aunt, a cousin, a grandparent whose child isn't here: a dashed line with its word
      let [u, d] = a.y <= b.y ? [a, b] : [b, a];
      let same = u.y === d.y;
      let far = ties.some(p => p.relation === 'parent_of' && p.src === t.src && ties.some(q => q.relation === 'parent_of' && q.src === p.dst && q.dst === t.dst));
      if (!(t.relation === 'grandparent_of' && far)) {
        let from: [number, number] = [mid(u), u.y + HEIGHT];
        let to: [number, number] = [mid(d), same ? d.y + HEIGHT : d.y];
        let bend = same ? from[1] + 26 : (from[1] + to[1]) / 2;
        edges.push({key: `t${t.id}`, kind: 'far', d: `M${from.join(' ')}C${from[0]} ${bend} ${to[0]} ${bend} ${to.join(' ')}`});
      }
    }
  }
  return {placed, edges, width: Math.max(0, ...placed.map(p => p.x + WIDTH)) + 2, height: Math.max(0, ...placed.map(p => p.y + HEIGHT)) + 34};
}
