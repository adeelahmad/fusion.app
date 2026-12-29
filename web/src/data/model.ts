// What the Data page (ADR-189) talks to: /api/data….
import {qs} from '../api';

/** What a query over the graph has in a cell: a thing, or a link between two. */
export interface Thing {node: string; name: string; label: string | null}
export interface Tie {link: string; from: string; to: string}
export type Cell = string | number | null;
export type GraphCell = Cell | boolean | Thing | Tie | GraphCell[] | {[k: string]: GraphCell};
export type Test = 'is' | 'not' | 'has' | 'has_not' | 'starts' | 'more' | 'at_least' | 'less' | 'at_most' | 'empty' | 'filled';
export interface Filter {column: string; test: Test; value: Cell}
export interface Column {name: string; type: string; key: boolean; links?: [string, string]}
export interface Table {name: string; about?: string; columns: Column[]; rows: number | null; link?: boolean}
export interface Facet {column: string; values: [Cell, number][]; more: boolean}
export interface Rows {columns: string[]; rows: Cell[][]; total?: number; cut: boolean; facets: Facet[]; suggested: string[]}
export interface Answer {
  columns?: string[]; rows?: GraphCell[][]; cut?: boolean; blanks?: string[];
  nodes?: {id: string; name: string; labels: string[]}[]; links?: {from: string; to: string; type: string}[];
}
export interface Opened {id: string; name: string; path: string; sent?: boolean; here?: boolean; size: number | null}
export interface Saved {id: string; name: string; source: string; sql: string}
export interface Came {repos: number; issues: number; pull_requests: number; comments: number; commits: number; releases: number}
export interface Followed {id: string; what: string; every: number; checked: number | null; next: number | null; came: Came; error: string | null}
export interface All {
  files: Opened[]; library: Opened[]; queries: Saved[];
  github: {follow: Followed[]; counts: Record<string, number>; job: string | null; token: boolean};
}

/** What's asked of a table, as the address holds it. */
export interface Ask {table: string; q: string; filters: Filter[]; sort: string | null; desc: boolean; facets: string[]; offset: number}

export const PER = 100;

export const TESTS: [Test, string][] = [
  ['is', 'is'], ['not', 'isn’t'], ['has', 'contains'], ['has_not', 'doesn’t contain'], ['starts', 'starts with'],
  ['more', 'is more than'], ['at_least', 'is at least'], ['less', 'is less than'], ['at_most', 'is at most'], ['empty', 'is empty'], ['filled', 'isn’t empty']
];
export const alone = (t: Test) => t === 'empty' || t === 'filled';

export const said = (f: Filter) => {
  let test = f.test === 'is' && f.value == null ? 'is empty' : `${TESTS.find(t => t[0] === f.test)?.[1] || f.test}`;
  return `${f.column} ${test}${alone(f.test) || f.value == null ? '' : ` ${f.value}`}`;
};

export function askOf(p: URLSearchParams): Ask {
  let filters: Filter[] = [];
  try {
    let v = JSON.parse(p.get('where') || '[]');
    filters = Array.isArray(v) ? v.filter(f => f && typeof f.column === 'string' && typeof f.test === 'string') : [];
  } catch {
    // (an address cut short: the table without its filters)
  }
  return {
    table: p.get('table') || '', q: p.get('q') || '', filters, sort: p.get('sort'), desc: p.get('desc') === '1',
    facets: p.getAll('count'), offset: Math.max(0, Number(p.get('from')) || 0)
  };
}

export const hrefOf = (source: string, a: Partial<Ask>) => `/data${qs({
  source, table: a.table, q: a.q, where: a.filters?.length ? JSON.stringify(a.filters) : '', sort: a.sort, desc: a.desc ? 1 : '',
  count: a.facets, from: a.offset || ''
})}`;

export const sqlHref = (source: string, sql?: string, name?: string) => `/data${qs({source, sql: sql ?? ' ', name})}`;

/** Where a row of the library opens in Fusion. */
export function placeOf(source: string, table: string, id: Cell): string | null {
  if (source !== 'library' || id == null) {
    return null;
  }
  switch (table) {
    case 'recordings': return `/file/${id}`;
    case 'files': case 'notes': case 'emails': return `/resource/x${id}`;
    case 'collections': return `/collections/${id}`;
    case 'projects': return `/homes/${id}`;
    default: return null;
  }
}

/** Where a thing on the graph opens. */
export function thingHref(id: string): string | null {
  let of = id.slice(1);
  if (id.startsWith('tag:')) {
    return `/tags/${encodeURIComponent(id.slice(4))}`;
  }
  switch (id[0]) {
    case 'v': case 'e': return `/graph/node/${id}`;
    case 'm': return `/file/${of}`;
    case 'x': return `/resource/${id}`;
    case 'c': return `/collections/${of}`;
    case 'h': return `/homes/${of}`;
    default: return null;
  }
}

/** Questions to start from, in Cypher. */
export const GRAPH_ASKS: [string, string][] = [
  ['Who is heard with whom', 'MATCH (a:Person)-[:SPOKE_IN]->(r:Recording)<-[:SPOKE_IN]-(b:Person)\nWHERE a.name < b.name\nRETURN a, b, count(r) AS together\nORDER BY together DESC LIMIT 25'],
  ['How two people are connected', 'MATCH p = shortestPath((a:Person {name: $first})-[*..6]-(b:Person {name: $second}))\nRETURN p'],
  ['What matters most', 'CALL pagerank() YIELD node, score\nWHERE NOT node:Recording\nRETURN node, score\nORDER BY score DESC LIMIT 25'],
  ['What someone talks about', 'MATCH (p:Person {name: $name})-[:SPOKE_IN]->(r)<-[m:MENTIONED_IN]-(t:Topic)\nRETURN t, count(r) AS recordings, sum(m.times) AS times\nORDER BY recordings DESC LIMIT 25'],
  ['Who bridges the groups', 'CALL betweenness() YIELD node, score\nWHERE node:Person\nRETURN node, score\nORDER BY score DESC LIMIT 10']
];

export const nameOf = (source: string, all?: All) => source === 'graph' ? 'Your graph' : source === 'library' ? 'Your library' : source === 'github' ? 'GitHub'
  : all?.files.find(f => f.id === source)?.name || all?.library.find(f => f.id === source)?.name || 'File';
