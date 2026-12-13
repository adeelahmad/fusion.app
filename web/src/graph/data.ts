// What the map is drawn from: the API's view of the graph, read from its compact form (columns per field, links as
// node positions) or the older list of objects.
import type {Link} from './layout';
import {TYPE_ONE} from './look';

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
  recs?: number;
  rec_ids?: number[];
  first?: number | null;
  last?: number | null;
}

export interface GEdge extends Link {
  origin?: string;
}

export interface Hidden {recordings: number; owner: number; listed: number; type_words: number; calendar: number; short: number; min_recs: number}

export interface MapData {
  nodes: GNode[];
  edges: GEdge[];
  focus?: string | null;
  stats?: Record<string, any>;
  hidden?: Hidden;
  view?: Record<string, any>;
  recordings?: {id: number; title: string; dated: number | null}[];
  capped?: {shown: number; total: number};
  has_recs?: boolean;
  owner_names?: string[];
}

export const edgeId = (s: string, t: string, kind: string, label: string) => `${s}|${t}|${kind}|${label}`;

/** The API's answer as nodes and links (either form). */
export function readMap(raw: any): MapData {
  if (!raw) {
    return {nodes: [], edges: []};
  }
  if (!raw.compact) {
    return {
      ...raw,
      has_recs: true,
      edges: (raw.edges || []).map((e: any) => ({...e, id: edgeId(e.source, e.target, e.kind, e.label)}))
    };
  }
  let c = raw.nodes;
  let n = (c.id || []).length;
  let nodes: GNode[] = new Array(n);
  for (let i = 0; i < n; i++) {
    nodes[i] = {
      id: c.id[i], name: c.name[i] ?? '', type: c.type[i], kind: c.kind[i], links: c.links[i] ?? 0, weight: c.weight[i] ?? 0,
      recs: c.recs[i] ?? 0, first: c.first[i], last: c.last[i], group: c.group[i], named: c.named[i] ?? undefined,
      mentions: c.mentions[i] ?? undefined, entity_id: c.entity_id[i] ?? undefined, voice_id: c.voice_id[i] ?? undefined,
      media_id: c.media_id[i] ?? undefined, uri: c.uri[i], value: c.value[i], dated: c.dated[i],
      rec_ids: c.rec_ids ? c.rec_ids[i] : undefined
    };
  }
  let e = raw.edges;
  let m = (e.s || []).length;
  let edges: GEdge[] = new Array(m);
  for (let j = 0; j < m; j++) {
    let s = nodes[e.s[j]].id;
    let t = nodes[e.t[j]].id;
    let kind = raw.kinds[e.k[j]];
    let label = raw.labels[e.l[j]];
    edges[j] = {id: edgeId(s, t, kind, label), source: s, target: t, kind, label, weight: e.w[j], relation_id: e.r[j] || undefined};
    if (e.b && e.b[j]) {
      edges[j].both = true;
    }
    let x = e.x && e.x[String(j)];
    if (x) {
      edges[j].valid_from = x[0];
      edges[j].valid_to = x[1];
      edges[j].confidence = x[2];
    }
  }
  let rest = {...raw};
  delete rest.nodes;
  delete rest.edges;
  delete rest.kinds;
  delete rest.labels;
  return {...rest, nodes, edges};
}

/** What a node is, in words. */
export function kindLabel(n: GNode, typeLabel: (t: string) => string): string {
  if (n.kind === 'voice') {
    return n.named ? 'Person' : 'A voice not named yet';
  }
  if (n.kind === 'speaker') {
    return 'A speaker with no voice yet';
  }
  if (n.kind === 'recording') {
    return 'Recording';
  }
  return TYPE_ONE[n.type] || typeLabel(n.type).replace(/s$/, '');
}

/** The type a node shows as in the legend: people (voices and speakers), recordings, or its own type. */
export const legendType = (n: GNode) => (n.kind === 'recording' ? 'Recording' : n.kind === 'voice' || n.kind === 'speaker' ? 'Person' : n.type);
