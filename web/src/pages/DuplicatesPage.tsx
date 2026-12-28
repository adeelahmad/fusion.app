// Duplicates: files, pictures and videos alike across the whole library (LibraryDuplicates, ADR-078); and recordings that are the same file, the same sound, or whose transcripts say the same - looked for in
// the whole library, a search's results, or some collections. Duplicates (alike from the threshold up) are grouped,
// one staying in each; pairs a little less alike are shown side by side for you, or the AI, to say. A hidden copy
// stays in the catalogue, out of the library; Undo puts it back.
import {useEffect, useMemo, useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Button} from '@react-spectrum/s2/Button';
import {Checkbox} from '@react-spectrum/s2/Checkbox';
import {ComboBox, ComboBoxItem} from '@react-spectrum/s2/ComboBox';
import {NumberField} from '@react-spectrum/s2/NumberField';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {Tag, TagGroup} from '@react-spectrum/s2/TagGroup';
import {Text} from '@react-spectrum/s2/Text';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {get, post, useApi, Collection} from '../api';
import {ago, date, duration} from '../format';
import {useJob} from '../jobs';
import {navigate, setParams, useLocation} from '../router';
import {JobProgress} from '../components/bits';
import {Page, PageHeader, Section} from '../components/Page';
import {collectionsChanged} from '../App';
import {keep, kept} from '../kept';
import {LibraryDuplicates} from '../components/LibraryDuplicates';

interface Item {id: number; name: string; title: string | null; dir: string; dated: number | null; duration: number | null; kind: string; reused_from: number | null; edited: number | null}
interface Group {keep: number; copies: number[]; items: Item[]; scores: Record<string, {score: number; how: string}>}
interface Pair {a: number; b: number; score: number; how: string; keep: number; items: Item[]}
interface ScanResult {groups: Group[]; maybe: Pair[]; copies: number; recordings: number; compared: number; same: number; review: number; seconds: number; scope: string}
interface Verdict {a: number; b: number; same: boolean; confidence: number; keep: number; why: string}
interface Side extends Item {language: string | null; class: string | null; speakers: string[]; words: number}
interface Compared {a: Side; b: Side; score: number; keep: number; parts: {op: 'equal' | 'replace' | 'delete' | 'insert'; a: string; b: string}[]}
interface Hidden {id: number; name: string; title: string | null; dated: number | null; duration: number | null; of_id: number | null; of_name: string | null; of_title: string | null; how: string; score: number | null; by: string; at: number}

const pct = (x: number) => `${Math.round(x * 1000) / 10}%`;
const nameOf = (r: {title?: string | null; name?: string | null}) => r.title || (r.name || '').replace(/\.[^.]+$/, '');
const pairKey = (a: number, b: number) => `${Math.min(a, b)}-${Math.max(a, b)}`;

export default function DuplicatesPage() {
  let {params} = useLocation();
  let collections = useApi<Collection[]>('/api/collections');
  let settings = useApi<{values?: Record<string, any>; settings?: Record<string, any>}>('/api/settings');
  let [scope, setScope] = useState(params.get('scope') || 'library');
  let [chosen, setChosen] = useState<number[]>(() => params.getAll('c').map(Number).filter(Boolean));
  let [pick, setPick] = useState('');
  let [query, setQuery] = useState(params.get('q') || '');
  let [same, setSame] = useState<number | null>(null);
  let [review, setReview] = useState<number | null>(null);
  let [result, setResult] = useState<ScanResult | null>(null);
  let [verdicts, setVerdicts] = useState<Record<string, Verdict>>({});
  let [open, setOpen] = useState<string | null>(null);
  let [done, setDone] = useState<Set<string>>(new Set());
  let hidden = useApi<{hidden: Hidden[]}>('/api/dedup/hidden');
  let scan = useJob(j => {
    if (j.status === 'done') {
      setResult(j.result);
      setDone(new Set());
      keep('dedup.last', j.id, 'session');  // (refused: not kept)
    }
  });
  let ai = useJob(j => {
    if (j.status === 'done') {
      setVerdicts(v => ({...v, ...Object.fromEntries((j.result?.verdicts || []).map((x: Verdict) => [pairKey(x.a, x.b), x]))}));
      if (j.result?.failed?.length) {
        ToastQueue.negative(`The AI couldn't say about ${j.result.failed.length}: ${j.result.failed[0].error}`);
      }
    }
  });
  // the last look this session comes back with the page
  useEffect(() => {
    let id = kept('dedup.last', 'session');
    if (id) {
      get<any>(`/api/jobs/${id}`).then(j => j.status === 'done' && setResult(j.result)).catch(() => {});
    }
  }, []);
  let values = (settings.data as any)?.values || (settings.data as any)?.settings || settings.data || {};
  let sameV = same ?? Math.round(100 * Number(values.dedup_same ?? 0.97));
  let reviewV = review ?? Math.round(100 * Number(values.dedup_review ?? 0.8));
  let names = useMemo(() => new Map((collections.data || []).map(c => [c.id, c.name])), [collections.data]);
  let searchQuery = useMemo(() => {
    let q: Record<string, string[]> = {};
    for (let [k, v] of params.entries()) {
      if (k === 'q' || k.startsWith('f.') || k === 'from' || k === 'to') {
        (q[k] ||= []).push(v);
      }
    }
    if (query) {
      q.q = [query];
    }
    return q;
  }, [params, query]);
  let start = () => scan.start(() => post('/api/dedup/scan', {
    scope, collections: chosen, query: searchQuery, same: sameV / 100, review: reviewV / 100
  }));
  let hideCopies = async (pairs: {copy: number; keep: number; how?: string; score?: number}[], by = 'you') => {
    try {
      let r = await post<{hidden: number}>('/api/dedup/hide', {pairs, by});
      ToastQueue.positive(`${r.hidden} hidden as duplicate${r.hidden === 1 ? '' : 's'} (Undo below)`, {timeout: 5000});
      hidden.reload();
      collectionsChanged();
      return true;
    } catch (e: any) {
      ToastQueue.negative(e.message);
      return false;
    }
  };
  let settle = (p: Pair) => setDone(d => new Set(d).add(pairKey(p.a, p.b)));
  let left = (result?.maybe || []).filter(p => !done.has(pairKey(p.a, p.b)));
  let groupsLeft = (result?.groups || []).filter(g => !done.has(`g${g.keep}`));
  let sure = left.filter(p => verdicts[pairKey(p.a, p.b)] && verdicts[pairKey(p.a, p.b)].confidence >= 0.7);
  return (
    <Page>
      <PageHeader title="Duplicates"
        description="Recordings that are the same file, the same sound, or whose transcripts say the same. One of each stays; the others can be hidden - kept in the catalogue, out of the library, and put back with Undo." />
      <Section title="Files, pictures and videos" description="The same file twice anywhere in the library, pictures that look alike, the same video (same frames, same order, same length), and similar videos listed apart with a score. The last look shows at once. Open them to compare; Not duplicates is remembered. Nothing is hidden or deleted here.">
        <LibraryDuplicates />
      </Section>
      <Section title="Recordings: look for them">
        <div className={style({display: 'flex', flexDirection: 'column', gap: 16})}>
          <div className={style({display: 'flex', gap: 16, flexWrap: 'wrap', alignItems: 'end'})}>
            <Picker label="In" selectedKey={scope} onSelectionChange={k => {
              setScope(String(k));
              setParams({scope: String(k)});
            }} styles={style({width: 240})}>
              <PickerItem id="library">The whole library</PickerItem>
              <PickerItem id="search">A search's results</PickerItem>
              <PickerItem id="collections">Collections</PickerItem>
            </Picker>
            {scope === 'search' && <TextField label="Search" value={query} onChange={setQuery} placeholder="budget lahore" description={Object.keys(searchQuery).some(k => k.startsWith('f.')) ? 'With the filters from Search' : undefined} styles={style({width: 320})} />}
            {scope === 'collections' && (
              <ComboBox label="Add a collection" inputValue={pick} onInputChange={setPick} styles={style({width: 280})}
                onSelectionChange={k => {
                  if (k != null && !chosen.includes(Number(k))) {
                    setChosen(c => [...c, Number(k)]);
                  }
                  setPick('');
                }}>
                {(collections.data || []).filter(c => !chosen.includes(c.id)).map(c => <ComboBoxItem key={c.id} id={c.id}>{c.name}</ComboBoxItem>)}
              </ComboBox>
            )}
            <NumberField label="Duplicates from (% alike)" minValue={50} maxValue={100} value={sameV} onChange={v => setSame(v)} styles={style({width: 200})} />
            <NumberField label="Ask me from (% alike)" minValue={30} maxValue={sameV} value={reviewV} onChange={v => setReview(v)} styles={style({width: 200})} />
          </div>
          {scope === 'collections' && (
            <TagGroup aria-label="Collections to look in" onRemove={keys => setChosen(c => c.filter(id => !keys.has(id)))} renderEmptyState={() => 'Add one or more'}>
              {chosen.map(id => <Tag key={id} id={id}>{names.get(id) || `#${id}`}</Tag>)}
            </TagGroup>
          )}
          <div className={style({display: 'flex', gap: 12, alignItems: 'center'})}>
            <Button variant="accent" isPending={scan.running} isDisabled={scope === 'collections' && !chosen.length} onPress={start}>Look for duplicates</Button>
            <span className={style({font: 'body-sm', color: 'neutral-subdued'})}>The defaults are in Settings › Files Fusion reads › Archive.</span>
          </div>
          <JobProgress job={scan} title="Looking for duplicates" onCancel={scan.cancel}
            done={result ? `${result.recordings.toLocaleString()} recordings, ${result.compared.toLocaleString()} pairs compared: ${result.copies} copies, ${result.maybe.length} to look at` : undefined} />
        </div>
      </Section>
      {result && (
        <Section title={`Duplicates (${groupsLeft.length})`} description={groupsLeft.length ? `At least ${pct(result.same)} alike, the same file or the same sound. The first of each stays.` : 'None left.'}
          actions={groupsLeft.length ? (
            <Button variant="secondary" onPress={async () => {
              let pairs = groupsLeft.flatMap(g => g.copies.map(c => ({copy: c, keep: g.keep, how: g.scores[c]?.how, score: g.scores[c]?.score})));
              if (await hideCopies(pairs)) {
                setDone(d => new Set([...d, ...groupsLeft.map(g => `g${g.keep}`)]));
              }
            }}>{`Hide all ${groupsLeft.reduce((n, g) => n + g.copies.length, 0)} copies`}</Button>
          ) : undefined}>
          <ul className="fu-dupes">
            {groupsLeft.map(g => <GroupRow key={g.keep} g={g} onHide={async pairs => {
              if (await hideCopies(pairs)) {
                setDone(d => new Set(d).add(`g${g.keep}`));
              }
            }} />)}
          </ul>
        </Section>
      )}
      {result && (
        <Section title={`To look at (${left.length})`} description={left.length ? `${pct(result.review)} to ${pct(result.same)} alike: you say, or the AI.` : 'None left.'}
          actions={left.length ? (
            <div className={style({display: 'flex', gap: 8})}>
              <Button variant="secondary" isPending={ai.running} onPress={() => ai.start(() => post('/api/dedup/judge', {pairs: left.slice(0, 100).map(p => [p.a, p.b])}))}>
                {left.length > 100 ? 'Ask the AI about the first 100' : `Ask the AI about all ${left.length}`}
              </Button>
              {sure.length > 0 && <Button variant="accent" onPress={async () => {
                let hides = sure.filter(p => verdicts[pairKey(p.a, p.b)].same).map(p => {
                  let v = verdicts[pairKey(p.a, p.b)];
                  return {copy: v.keep === p.a ? p.b : p.a, keep: v.keep, how: 'the AI', score: p.score};
                });
                let apart = sure.filter(p => !verdicts[pairKey(p.a, p.b)].same).map(p => [p.a, p.b]);
                if (hides.length && !(await hideCopies(hides, 'ai'))) {
                  return;
                }
                if (apart.length) {
                  await post('/api/dedup/distinct', {pairs: apart});
                }
                setDone(d => new Set([...d, ...sure.map(p => pairKey(p.a, p.b))]));
              }}>{`Do as the AI says (${sure.length})`}</Button>}
            </div>
          ) : undefined}>
          <JobProgress job={ai} title="The AI is reading them" onCancel={ai.cancel} done="The AI has said" />
          <ul className="fu-dupes">
            {left.map(p => {
              let k = pairKey(p.a, p.b);
              let v = verdicts[k];
              return (
                <li key={k}>
                  <button type="button" className="fu-dupepair" aria-expanded={open === k} onClick={() => setOpen(open === k ? null : k)}>
                    <span className="fu-dupenames">{`${nameOf(p.items[0])}  ↔  ${nameOf(p.items[1])}`}</span>
                    <span className="fu-dupescore">{`${pct(p.score)} alike`}</span>
                    {v && <span className="fu-dupeai" data-same={v.same || undefined}>{`AI: ${v.same ? 'the same' : 'different'} (${Math.round(v.confidence * 100)}%)`}</span>}
                  </button>
                  {open === k && <PairView p={p} verdict={v} onAsk={() => ai.start(() => post('/api/dedup/judge', {pairs: [[p.a, p.b]]}))} onDecide={async (keep: number | null) => {
                    if (keep == null) {
                      await post('/api/dedup/distinct', {pairs: [[p.a, p.b]]});
                      ToastQueue.positive('Not duplicates: they won’t be asked about again', {timeout: 3000});
                    } else if (!(await hideCopies([{copy: keep === p.a ? p.b : p.a, keep, how: 'you', score: p.score}]))) {
                      return;
                    }
                    settle(p);
                    setOpen(null);
                  }} />}
                </li>
              );
            })}
          </ul>
        </Section>
      )}
      <Section title={`Hidden as duplicates (${hidden.data?.hidden.length ?? 0})`}
        description={hidden.data?.hidden.length ? 'Kept in the catalogue, out of the library. Undo puts one back as it was.' : 'None hidden.'}
        actions={hidden.data?.hidden.length ? (
          <>
            <ActionButton onPress={() => navigate('/search?f.class=duplicate')}><Text>In Search</Text></ActionButton>
            <ActionButton onPress={async () => {
              await post('/api/dedup/undo', {all: true});
              hidden.reload();
              collectionsChanged();
            }}><Text>Undo all</Text></ActionButton>
          </>
        ) : undefined}>
        <ul className="fu-dupes">
          {(hidden.data?.hidden || []).map(h => (
            <li key={h.id} className="fu-dupehidden">
              <span>
                <a href={`/file/${h.id}`} onClick={e => {
                  e.preventDefault();
                  navigate(`/file/${h.id}`);
                }}>{nameOf(h)}</a>
                {' is a duplicate of '}
                {h.of_id ? <a href={`/file/${h.of_id}`} onClick={e => {
                  e.preventDefault();
                  navigate(`/file/${h.of_id}`);
                }}>{nameOf({title: h.of_title, name: h.of_name})}</a> : 'a recording that’s gone'}
              </span>
              <span className={style({font: 'body-xs', color: 'neutral-subdued'})}>
                {`${h.how}${h.score != null ? `, ${pct(h.score)} alike` : ''} - hidden by ${h.by === 'ai' ? 'the AI’s say' : 'you'} ${ago(h.at)}`}
              </span>
              <ActionButton size="S" onPress={async () => {
                await post('/api/dedup/undo', {ids: [h.id]});
                hidden.reload();
                collectionsChanged();
              }}><Text>Undo</Text></ActionButton>
            </li>
          ))}
        </ul>
      </Section>
    </Page>
  );
}

function GroupRow({g, onHide}: {g: Group; onHide: (pairs: {copy: number; keep: number; how?: string; score?: number}[]) => void}) {
  let [off, setOff] = useState<Set<number>>(new Set());
  let keep = g.items.find(i => i.id === g.keep)!;
  return (
    <li className="fu-dupegroup">
      <div className="fu-dupekeep">
        <span className="fu-dupetag">Stays</span>
        <a href={`/file/${keep.id}`} onClick={e => {
          e.preventDefault();
          navigate(`/file/${keep.id}`);
        }}>{nameOf(keep)}</a>
        <span className={style({font: 'body-xs', color: 'neutral-subdued'})}>{[date(keep.dated), duration(keep.duration), keep.dir].filter(Boolean).join(' · ')}</span>
      </div>
      {g.items.filter(i => i.id !== g.keep).map(i => (
        <Checkbox key={i.id} isSelected={!off.has(i.id)} onChange={v => setOff(o => {
          let n = new Set(o);
          if (v) {
            n.delete(i.id);
          } else {
            n.add(i.id);
          }
          return n;
        })}>
          <span>{`${nameOf(i)} - ${g.scores[i.id]?.how || 'alike'}${g.scores[i.id] ? `, ${pct(g.scores[i.id].score)}` : ''}`}</span>
          <span className="fu-checkhelp">{[date(i.dated), duration(i.duration), i.dir].filter(Boolean).join(' · ')}</span>
        </Checkbox>
      ))}
      <div>
        <Button size="S" variant="secondary" isDisabled={off.size === g.copies.length}
          onPress={() => onHide(g.copies.filter(c => !off.has(c)).map(c => ({copy: c, keep: g.keep, how: g.scores[c]?.how, score: g.scores[c]?.score})))}>
          {`Hide ${g.copies.length - off.size === 1 ? 'the copy' : `the ${g.copies.length - off.size} copies`}`}
        </Button>
      </div>
    </li>
  );
}

function PairView({p, verdict, onAsk, onDecide}: {p: Pair; verdict?: Verdict; onAsk: () => void; onDecide: (keep: number | null) => void}) {
  let cmp = useApi<Compared>(`/api/dedup/compare?a=${p.a}&b=${p.b}`);
  let c = cmp.data;
  if (cmp.error) {
    return <div className="fu-dupeview">{cmp.error.message}</div>;
  }
  if (!c) {
    return <div className="fu-dupeview">Lining them up…</div>;
  }
  let label = (s: Side) => nameOf(s);
  return (
    <div className="fu-dupeview">
      {verdict && (
        <div className="fu-dupeverdict" data-same={verdict.same || undefined}>
          <strong>{`The AI: ${verdict.same ? `the same conversation; keep ${verdict.keep === c.a.id ? 'the left' : 'the right'}` : 'not the same'} (${Math.round(verdict.confidence * 100)}% sure).`}</strong>
          {' '}{verdict.why}
        </div>
      )}
      <div className="fu-diffhead">
        {[c.a, c.b].map(s => (
          <div key={s.id}>
            <a href={`/file/${s.id}`} onClick={e => {
              e.preventDefault();
              navigate(`/file/${s.id}`);
            }}>{label(s)}</a>
            <span className={style({font: 'body-xs', color: 'neutral-subdued'})}>
              {[date(s.dated), duration(s.duration), `${s.words.toLocaleString()} words`, s.speakers.slice(0, 4).join(', ')].filter(Boolean).join(' · ')}
            </span>
          </div>
        ))}
      </div>
      <Diff parts={c.parts} />
      <div className={style({display: 'flex', gap: 8, flexWrap: 'wrap', marginTop: 8})}>
        <Button size="S" variant={c.keep === c.a.id ? 'accent' : 'secondary'} onPress={() => onDecide(c.a.id)}>Keep the left, hide the right</Button>
        <Button size="S" variant={c.keep === c.b.id ? 'accent' : 'secondary'} onPress={() => onDecide(c.b.id)}>Keep the right, hide the left</Button>
        <Button size="S" variant="secondary" onPress={() => onDecide(null)}>Not duplicates</Button>
        {!verdict && <ActionButton size="S" onPress={onAsk}><Text>Ask the AI</Text></ActionButton>}
      </div>
    </div>
  );
}

/** Rows of the side-by-side view: long stretches that are the same on their own (folded when very long); the
 * differences, with the few words the same between them, run together in one row, marked where they differ. Two
 * transcriptions of one conversation differ every few words, so a row per difference would be most of the page. */
type DiffRow = {same: true; text: string; at: number} | {same: false; parts: Compared['parts']};
const RUN = 12;

function diffRows(parts: Compared['parts']): DiffRow[] {
  let rows: DiffRow[] = [];
  let mixed: Compared['parts'] = [];
  let flush = () => {
    if (mixed.length) {
      rows.push({same: false, parts: mixed});
      mixed = [];
    }
  };
  parts.forEach((p, i) => {
    if (p.op === 'equal' && p.a.split(' ').length > RUN) {
      flush();
      rows.push({same: true, text: p.a, at: i});
    } else {
      mixed.push(p);
    }
  });
  flush();
  return rows;
}

function Diff({parts}: {parts: Compared['parts']}) {
  let [openRuns, setOpenRuns] = useState<Set<number>>(new Set());
  let rows = useMemo(() => diffRows(parts), [parts]);
  return (
    <div className="fu-diff" role="table" aria-label="The two transcripts side by side">
      {rows.map((r, i) => {
        if (r.same) {
          let ws = r.text.split(' ');
          let fold = ws.length > 40 && !openRuns.has(r.at);
          let text = fold ? `${ws.slice(0, 12).join(' ')} … ${ws.slice(-12).join(' ')}` : r.text;
          return (
            <div key={i} className="fu-diffrow" role="row" data-op="equal">
              <div role="cell">{text}</div>
              <div role="cell">{text}</div>
              {fold && <button type="button" className="fu-difffold" onClick={() => setOpenRuns(s => new Set(s).add(r.at))}>{`${ws.length - 24} more words the same`}</button>}
            </div>
          );
        }
        let side = (which: 'a' | 'b') => r.parts.map((p, j) => {
          let text = p[which];
          if (!text) {
            return null;
          }
          let el = p.op === 'equal' ? <span key={j}>{text}</span> : which === 'a' ? <del key={j}>{text}</del> : <ins key={j}>{text}</ins>;
          return j > 0 ? [' ', el] : el;
        });
        return (
          <div key={i} className="fu-diffrow" role="row" data-op="replace">
            <div role="cell">{side('a')}</div>
            <div role="cell">{side('b')}</div>
          </div>
        );
      })}
    </div>
  );
}
