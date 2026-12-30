// What /api/resources/results and /api/resources/{id}/analysis answer (plan P16, ADR-041): every node's results, so
// a node (a plugin's too) shows up in search and the analysis view with no code of its own here.

export interface ResultHit {
  source: 'derivative' | 'text' | 'facts' | 'line';
  ref?: string;
  resource_id?: number;
  media_id?: number | null;
  resource_kind?: string;
  name?: string | null;
  title?: string | null;
  node?: string | null;
  producer?: string | null;
  role?: string | null;
  kind?: string;
  label?: string | null;
  confidence?: number | null;
  below?: boolean;
  t0?: number | null;
  t1?: number | null;
  page?: number | null;
  box?: [number, number, number, number] | null;
  parent_id?: number | null;
  derivative_id?: number | null;
  text_id?: number | null;
  snippet?: string;
  data?: unknown;
  url?: string | null;
  line?: number;
}

export interface Results {
  query: string;
  threshold: number;
  hits: ResultHit[];
  more: boolean;
  fields: string[];
}

export interface Lane {
  node: string;
  role: string | null;
  producer: string;
  kinds: string[];
  count: number;
  items: ResultHit[];
}

export interface Frame {
  id: number;
  kind: string;
  t0: number | null;
  page: number | null;
  mime: string | null;
  url: string | null;
}

export interface Analysis {
  resource: string;
  duration: number | null;
  threshold: number;
  lanes: Lane[];
  frames: Frame[];
  facts: {node: string; role: string | null; producer: string; facts: {source: string; data: unknown; confidence: number | null}[]}[];
  more: boolean;
}

/** Where a resource's page is: a recording's is its own page. */
export function resourceHref(ref: string): string {
  let m = /^m(\d+)$/.exec(ref);
  return m ? `/file/${m[1]}` : `/resource/${ref}`;
}

/** A role's colour (the canvas's own, for the same nine names). */
export const ROLE_COLOUR: Record<string, string> = {
  source: 'var(--fu-fam-resource)', meta: 'var(--fu-fam-facts)', derive: 'var(--fu-fam-any)', extract: 'var(--fu-fam-text)',
  make: 'var(--fu-fam-signal)', dataset: 'var(--fu-fam-set)', output: 'var(--fu-fam-pulse)', control: 'var(--fu-fam-set)',
  query: 'var(--fu-fam-text)',
};

/** One colour per kind of result, so boxes of the same kind match (`light` 25 or less carries white words). */
export function kindColour(kind: string, light = 45): string {
  let h = 0;
  for (let c of kind) {
    h = (h * 31 + c.charCodeAt(0)) >>> 0;
  }
  return `hsl(${h % 360} 75% ${light}%)`;
}

export function pct(c: number | null | undefined): string {
  return c == null ? '' : `${Math.round(c * 100)}%`;
}
