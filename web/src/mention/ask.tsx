// @ in the Ask boxes: what's picked is a token in the box, and in the question its name with its id, `“Anna Lee” [v5]`,
// the ids the AI's own tools take, so it reads that very thing instead of searching for its name.
import {ReactNode} from 'react';
import {InsertTokenMenuItem, type PromptFieldValue} from '@react-spectrum/ai';
import {Text} from '@react-spectrum/s2/Menu';
import {byName, inFiles, inGroups} from './find';
import {MentionLink} from './Said';

/** An @ that starts a word: not the one in an email address. */
export const AT = /(?<![\p{L}\p{N}._-])@/u;

/** The id as the AI's tools and its citations write it: a recording is #12. */
const cited = (ref: string) => (ref.startsWith('m') ? `#${ref.slice(1)}` : ref);

/** What @ finds, for PromptTokenField. */
export async function completions(typed: string): Promise<ReactNode[] | null> {
  let q = typed.replace(/^@/, '');
  if (q.length > 40 || /^\s|\n/.test(q)) {
    return null;
  }
  try {
    // (the names first: the words inside files take longer, so they're looked for only when no name fits)
    let groups = inGroups([await byName(q)], 5);
    if (!groups.length) {
      groups = inGroups([await inFiles(q)], 5);
    }
    return groups.flatMap(g => g.items).slice(0, 10).map(f => (
      <InsertTokenMenuItem key={`${f.kind}${f.ref}`} textValue={f.name}
        token={{type: 'token', text: `@${f.name}`, value: {type: 'custom', anchor: '@', valueType: f.kind, data: {ref: f.ref, name: f.name}}}}>
        <Text slot="label">{f.name}</Text>
        <Text slot="description">{f.group}</Text>
      </InsertTokenMenuItem>
    ));
  } catch {
    return null;
  }
}

/** The question as it's asked. */
export const question = (v: PromptFieldValue) => v.segments.map(s => (s.type === 'token' && s.value?.type === 'custom' && s.value.data?.ref
  ? `“${String(s.value.data.name).replace(/[“”[\]]/g, '')}” [${cited(s.value.data.ref)}]`
  : s.type === 'token' && s.value?.type === 'url' ? s.value.url : s.text)).join('').trim();

const TAGGED = /“([^“”\n]+)” \[(#\d+|[xvecdh]\d+|(?:tag|flow|day):[^\]\n]+)\]/g;

function pageOf(id: string): string {
  let n = id.slice(1);
  let named = /^(tag|flow|day):(.+)$/.exec(id);
  if (named) {
    return `/${{tag: 'tags', flow: 'workflows', day: 'day'}[named[1]]}/${encodeURIComponent(named[2])}`;
  }
  return {'#': `/file/${n}`, x: `/resource/x${n}`, v: `/graph/node/v${n}`, e: `/graph/node/e${n}`, c: `/collections/${n}`, d: `/datasets/${n}`, h: `/homes/${n}`}[id[0]]!;
}

/** A question as it's shown: what was tagged as a link to its page. */
export function Asked({text}: {text: string}) {
  let out: ReactNode[] = [];
  let from = 0;
  for (let m of text.matchAll(TAGGED)) {
    out.push(text.slice(from, m.index), <MentionLink key={m.index} href={pageOf(m[2])} className="fu-mention">{`@${m[1]}`}</MentionLink>);
    from = m.index + m[0].length;
  }
  return <>{out}{text.slice(from)}</>;
}

/** The same as words alone (a list of conversations). */
export const plainly = (text: string) => text.replace(TAGGED, '$1');
