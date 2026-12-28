// A dataset row as a person reads it, not as a model is trained on it (owner, Dec 2026: "don't show JSON, show
// data"). An answer that is a tool call, a list of calls, a plan of steps, a hand-off, a "check with me first" or
// a guardrail's decision becomes words and fields; anything else stays text. The raw text is only one click away in
// the Advanced view. Nothing here changes a row: it's how it's shown.

/** Fusion's own tools (its MCP server's) by name, in words. Others are made readable from their names. */
export const TOOL_WORDS: Record<string, string> = {
  list_collections: 'List collections',
  list_namespaces: 'List spaces',
  list_homes: 'List homes',
  get_home: 'Open a home',
  list_kinds: 'List kinds of things',
  get_day: 'Look at a day',
  catch_up: 'Catch up with someone',
  list_documents: 'Look up documents',
  list_family: 'Look up family',
  get_kind: 'Look up what a thing is',
  get_person: 'Look up a person',
  graph_ask: 'Ask the graph',
  graph_find: 'Find in the graph',
  graph_walk: 'Walk the graph',
  job_status: 'Check a job',
  search_results: 'Show search results',
  search_words: 'Search the words said',
  search_meaning: 'Search by meaning',
  resource_info: 'Open a file',
  search_faces: 'Find faces',
  search_pictures: 'Find pictures',
  search_scenes: 'Find scenes in videos',
  search_everything: 'Search everything by meaning',
  decide: 'Decide about a text',
  similar_pictures: 'Find look-alike pictures',
  nearby_pictures: 'Find pictures taken nearby',
  find_duplicates: 'Find duplicates',
  search_sounds: 'Find sounds',
  video_frames: 'Find moments in a video',
  mesh_status: 'Check your devices'
};

/** Argument names in words. */
const ARG_WORDS: Record<string, string> = {
  q: 'about', query: 'about', text: 'about', person: 'person', people: 'people', place: 'place', resource: 'of',
  limit: 'show up to', top_k: 'show up to', k: 'show up to', since: 'from', until: 'until', after: 'after',
  before: 'before', collection: 'in collection', namespace: 'in space', scope: 'in', id: 'which', name: 'name',
  tag: 'tag', tags: 'tags', year: 'year', speaker: 'said by', language: 'language', kind: 'kind', type: 'kind'
};

export function words(name: string): string {
  let s = name.replace(/[_-]+/g, ' ').replace(/([a-z])([A-Z])/g, '$1 $2').trim().toLowerCase();
  return s ? s[0].toUpperCase() + s.slice(1) : name;
}

export function toolWords(name: string): string {
  return TOOL_WORDS[name] || words(name);
}

export function argWords(name: string): string {
  return ARG_WORDS[name] || words(name).toLowerCase();
}

/** A value in words: a list joined, an object's fields, a masked name as it is. */
export function valueWords(v: unknown): string {
  if (v == null) {
    return '';
  }
  if (Array.isArray(v)) {
    return v.map(valueWords).join(', ');
  }
  if (typeof v === 'object') {
    return Object.entries(v as Record<string, unknown>).map(([k, x]) => `${argWords(k)} ${valueWords(x)}`).join(', ');
  }
  return String(v);
}

export type Field = {label: string; value: string};
export type Call = {tool: string; title: string; known: boolean; fields: Field[]};
export type Readable =
  | {kind: 'text'; text: string}
  | {kind: 'calls'; calls: Call[]}
  | {kind: 'steps'; title?: string; steps: {title: string; detail: string}[]}
  | {kind: 'ask'; title: string; detail: string}
  | {kind: 'fields'; fields: Field[]}
  | {kind: 'broken'; text: string};

function fields(o: Record<string, unknown>, skip: string[] = []): Field[] {
  return Object.entries(o)
    .filter(([k, v]) => !skip.includes(k) && v != null && v !== '')
    .map(([k, v]) => ({label: argWords(k), value: valueWords(v)}));
}

function argsOf(a: unknown): Record<string, unknown> {
  if (typeof a === 'string') {
    try {
      let p = JSON.parse(a);
      return p && typeof p === 'object' ? p : {value: a};
    } catch {
      return a ? {value: a} : {};
    }
  }
  return a && typeof a === 'object' ? (a as Record<string, unknown>) : {};
}

function asCall(x: any, known?: Set<string>): Call | null {
  if (!x || typeof x !== 'object' || Array.isArray(x)) {
    return null;
  }
  let fn = x.function && typeof x.function === 'object' ? x.function : x;
  let name = fn.name ?? fn.tool;
  if (typeof name !== 'string' || !name) {
    return null;
  }
  if (!('arguments' in fn) && !('args' in fn) && !('parameters' in fn) && !('input' in fn) && Object.keys(fn).length > 1 && !fn.tool) {
    return null;
  }
  let args = argsOf(fn.arguments ?? fn.args ?? fn.parameters ?? fn.input);
  return {
    tool: name, title: toolWords(name),
    known: known ? known.has(name) : name in TOOL_WORDS,
    fields: fields(args)
  };
}

/** The answer of a row, readable. `known`: the tools there are (else Fusion's own). */
export function readable(output: string, known?: Set<string>): Readable {
  let s = (output || '').trim();
  if (!(s.startsWith('{') || s.startsWith('['))) {
    return {kind: 'text', text: output};
  }
  let v: any;
  try {
    v = JSON.parse(s);
  } catch {
    return {kind: 'broken', text: output};
  }
  if (Array.isArray(v)) {
    let calls = v.map(x => asCall(x, known));
    if (calls.length && calls.every(Boolean)) {
      return {kind: 'calls', calls: calls as Call[]};
    }
    return {kind: 'fields', fields: v.map((x, i) => ({label: `${i + 1}`, value: valueWords(x)}))};
  }
  if (v && typeof v === 'object') {
    let one = asCall(v, known);
    if (one) {
      return {kind: 'calls', calls: [one]};
    }
    if (Array.isArray(v.tool_calls)) {
      let calls = v.tool_calls.map((x: any) => asCall(x, known)).filter(Boolean) as Call[];
      if (calls.length) {
        return {kind: 'calls', calls};
      }
    }
    if (Array.isArray(v.steps)) {
      return {
        kind: 'steps', title: v.flow ? `Runs the ${v.flow} workflow` : undefined,
        steps: v.steps.map((x: any) => {
          if (typeof x !== 'object' || !x) {
            return {title: String(x), detail: ''};
          }
          let tool = x.tool || x.name;
          let title = tool ? toolWords(String(tool)) : words(String(x.action || 'step'));
          let rest = fields(x, ['step', 'tool', 'name', 'action']);
          return {title, detail: rest.map(f => `${f.label} ${f.value}`).join(' · ')};
        })
      };
    }
    let action = typeof v.action === 'string' ? v.action : '';
    if (action === 'escalate' || action === 'ask_user' || v.escalate) {
      return {kind: 'ask', title: 'Ask you first', detail: valueWords(v.reason || v.context || '')};
    }
    if (action === 'sub_agent' || v.agent) {
      return {kind: 'ask', title: `Hand it to ${v.agent || 'another helper'}`, detail: valueWords(v.reasoning || v.input || '')};
    }
    if (v.guardrail || ['block', 'warn', 'modify'].includes(action)) {
      let what = ({block: 'Say no', warn: 'Go ahead, with a warning', modify: 'Change it first', escalate: 'Ask you first', log: 'Go ahead, noting it'} as Record<string, string>)[String(action)] || words(action || 'check');
      return {kind: 'ask', title: what, detail: valueWords(v.reason || v.message || v.guardrail || '')};
    }
    if (action === 'knowledge_query' || v.source) {
      return {kind: 'ask', title: `Look it up in ${v.source || 'your library'}`, detail: valueWords(v.query || '')};
    }
    return {kind: 'fields', fields: fields(v)};
  }
  return {kind: 'text', text: String(v)};
}

/** What a row's input is called, by kind. */
export function inputLabel(kind: string): string {
  return ({passage: 'Passage', image_text: 'About the picture', eval: 'Question', conversation: 'It starts'} as Record<string, string>)[kind] || 'Someone asks';
}

/** What a row's output is called: a call or plan is what Fusion should do; text is a good answer. */
export function outputLabel(r: Readable, steps: number): string {
  if (r.kind === 'calls') {
    return r.calls.length > 1 ? `Fusion should, in ${r.calls.length} steps` : 'Fusion should';
  }
  if (r.kind === 'steps') {
    return `Fusion should, in ${steps} steps`;
  }
  if (r.kind === 'ask') {
    return 'Fusion should';
  }
  return 'A good answer';
}

/** Kinds in words, for filters and chips. */
export const KIND_WORDS: Record<string, string> = {
  pair: 'Question and answer', passage: 'Passage', conversation: 'Conversation', chat_sft: 'Answer to copy',
  chat_dpo: 'Better or worse answer', eval: 'Test question', image_text: 'Picture question', tool_call: 'Finding things',
  tool_calls: 'Finding things', workflow: 'Jobs in steps', sub_agent: 'Hand-off', sub_agent_call: 'Hand-off',
  guardrail: 'Saying no', knowledge: 'Answer from documents', knowledge_query: 'Answer from documents',
  adversarial: 'Tricky asks', escalation: 'Check with me first', custom: 'Your own'
};

export function kindWords(kind: string): string {
  return KIND_WORDS[kind] || words(kind);
}

/** A check a person understands: is this something Fusion can do? */
export function check(r: Readable): {ok: boolean; text: string} | null {
  if (r.kind === 'broken') {
    return {ok: false, text: 'This answer is cut off or broken: fix it or throw it out'};
  }
  if (r.kind === 'calls') {
    let unknown = r.calls.filter(c => !c.known);
    if (unknown.length) {
      let c = unknown[0];
      let near = closest(c.tool);
      return {ok: false, text: `Fusion can't “${c.title.toLowerCase()}”${near ? `. Did it mean ${toolWords(near)}?` : ''}`};
    }
    return {ok: true, text: 'Fusion can do this'};
  }
  return null;
}

/** The known tool whose name is nearest (shared words, then edit distance), if any is near. */
export function closest(name: string, known: string[] = Object.keys(TOOL_WORDS)): string | null {
  let one = (w: string) => w.replace(/s$/, '');
  let parts = new Set(name.toLowerCase().split(/[_\s-]+/).map(one));
  let best: [number, string] | null = null;
  for (let k of known) {
    // its name's parts and its words on the page ("search_videos" is nearest "Find scenes in videos")
    let own = new Set([...k.split('_'), ...(TOOL_WORDS[k] || '').toLowerCase().split(/\s+/)].map(one));
    let shared = [...own].filter(p => p.length > 2 && parts.has(p)).length;
    let d = distance(name.toLowerCase(), k);
    let score = shared * 10 - d;
    if (shared > 0 && (!best || score > best[0])) {
      best = [score, k];
    }
  }
  return best ? best[1] : null;
}

function distance(a: string, b: string): number {
  let prev = Array.from({length: b.length + 1}, (_, i) => i);
  for (let i = 1; i <= a.length; i++) {
    let cur = [i];
    for (let j = 1; j <= b.length; j++) {
      cur[j] = Math.min(prev[j] + 1, cur[j - 1] + 1, prev[j - 1] + (a[i - 1] === b[j - 1] ? 0 : 1));
    }
    prev = cur;
  }
  return prev[b.length];
}

/** A call put back as the answer text a model is trained on (Fix it writes this). */
export function callText(calls: {tool: string; args: Record<string, unknown>}[]): string {
  let one = (c: {tool: string; args: Record<string, unknown>}) => ({name: c.tool, arguments: c.args});
  return JSON.stringify(calls.length === 1 ? one(calls[0]) : calls.map(one));
}
