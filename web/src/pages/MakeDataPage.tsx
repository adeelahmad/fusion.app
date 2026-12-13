// Make data (ADR-090): what the dataset nodes need from you, in one place. Chunks: see how a document is cut (by
// headings, paragraphs, a fixed size or code), then cut it by hand: a cut before any line, chunks merged; the flows
// use your cuts while the document's text is the same. Label trees: each dataset's domain labels, grown by data.labels
// and data.distill, changed here. Prompts: every prompt the nodes send, changed for this home (a node's own wins).
// Flows: the built-in ones that make datasets from documents, topics and pictures, run by hand.
import {useEffect, useMemo, useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {NumberField} from '@react-spectrum/s2/NumberField';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {SearchField} from '@react-spectrum/s2/SearchField';
import {Tab, TabList, TabPanel, Tabs} from '@react-spectrum/s2/Tabs';
import {Text} from '@react-spectrum/s2/Text';
import {TextArea} from '@react-spectrum/s2/TextArea';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import Delete from '@react-spectrum/s2/icons/Delete';
import Add from '@react-spectrum/s2/icons/Add';
import {del, get, post, put, qs, useApi} from '../api';
import {plural} from '../format';
import {navigate, useLocation} from '../router';
import {Empty, ErrorNote, Loading, Page, PageHeader, Section} from '../components/Page';

type Chunk = {n: number; start: number; end: number; chars: number; heading: string; text: string};
type Preview = {chars: number; strategy: string; saved: boolean; has_saved?: boolean; chunks: Chunk[]; resource?: number; name?: string};
type Found = {id: number; name: string; kind: string};

const STRATEGIES = [
  ['auto', 'Auto (by the text)'],
  ['markdown', 'At headings (markdown)'],
  ['recursive', 'Paragraphs, then sentences (recursive)'],
  ['fixed', 'Every so many characters (fixed)'],
  ['code', 'At functions and classes (code)']
] as const;

// ------------------------------------------------------------------------------------------------ chunks

function lineStarts(text: string, base: number): number[] {
  // where each line after the first starts, as an offset in the whole text
  let out: number[] = [];
  let at = 0;
  for (let line of text.split('\n').slice(0, -1)) {
    at += [...line].length + 1;
    out.push(base + at);
  }
  return out;
}

function ChunkCard({c, last, onCut, onMerge}: {c: Chunk; last: boolean; onCut: (at: number) => void; onMerge: () => void}) {
  let lines = c.text.split('\n');
  let starts = [c.start, ...lineStarts(c.text, c.start)];
  return (
    <div data-testid={`chunk-${c.n + 1}`} style={{padding: 12, borderRadius: 12, background: 'var(--fu-card, rgba(127,127,127,0.08))'}}>
      <div style={{display: 'flex', gap: 8, alignItems: 'baseline', marginBottom: 6}}>
        <b>{c.n + 1}</b>
        <span className="fu-muted" style={{fontSize: 13}}>{c.heading || 'no heading'} · {plural(c.chars, 'character')}</span>
      </div>
      <div style={{fontFamily: 'ui-monospace, monospace', fontSize: 13, lineHeight: 1.5}}>
        {lines.map((l, i) => (
          <div key={i} className="fu-cutline" style={{display: 'flex', gap: 6, alignItems: 'flex-start'}}>
            {i > 0 && l.trim() ? (
              <button title="Cut before this line" aria-label={`Cut before line ${i + 1} of chunk ${c.n + 1}`} onClick={() => onCut(starts[i])}
                style={{border: 'none', background: 'none', cursor: 'pointer', opacity: 0.45, padding: 0, width: 16}}>✂</button>
            ) : <span style={{width: 16}} />}
            <span style={{whiteSpace: 'pre-wrap', wordBreak: 'break-word'}}>{l || ' '}</span>
          </div>
        ))}
      </div>
      {!last && (
        <div style={{textAlign: 'center', marginTop: 6}}>
          <ActionButton isQuiet size="S" onPress={onMerge}><Text>Merge with the next</Text></ActionButton>
        </div>
      )}
    </div>
  );
}

function Chunks({initial}: {initial: number | null}) {
  let [q, setQ] = useState('');
  let [found, setFound] = useState<Found[]>([]);
  let [rid, setRid] = useState<number | null>(initial);
  let [strategy, setStrategy] = useState('auto');
  let [size, setSize] = useState(1500);
  let [overlap, setOverlap] = useState(150);
  let [view, setView] = useState<Preview | null>(null);
  let [cuts, setCuts] = useState<number[] | null>(null); // edited by hand, not saved yet
  let [busy, setBusy] = useState(false);
  let [error, setError] = useState<string | null>(null);

  let [docs, setDocs] = useState<Found[]>([]);
  useEffect(() => {
    let stop = new AbortController();
    get<{resources?: any[]}>(`/api/resources${qs({kind: 'document', limit: 200})}`, stop.signal)
      .then(r => setDocs(((r.resources || []) as any[]).map(x => {
        let id = Number(String(x.ref || x.id || '').replace(/^\D+/, ''));
        return {id, name: x.title || x.name || `#${id}`, kind: x.kind};
      }).filter(x => x.id > 0)))
      .catch(() => setDocs([]));
    return () => stop.abort();
  }, []);
  useEffect(() => {
    let needle = q.trim().toLowerCase();
    setFound(docs.filter(d => !needle || d.name.toLowerCase().includes(needle)).slice(0, 20));
  }, [q, docs]);

  let load = async (useSaved = true) => {
    if (!rid) {
      return;
    }
    setBusy(true);
    setError(null);
    try {
      let v = await post<Preview>('/api/chunks/preview', {resource: rid, strategy, size, overlap, use_saved: useSaved});
      setView(v);
      setCuts(null);
    } catch (e: any) {
      setError(e.message);
    } finally {
      setBusy(false);
    }
  };
  useEffect(() => { load(); }, [rid]); // eslint-disable-line react-hooks/exhaustive-deps

  let shown: Chunk[] = useMemo(() => {
    if (!view) {
      return [];
    }
    if (!cuts) {
      return view.chunks;
    }
    // the text again from the chunks, cut where asked (whitespace between chunks is lost: shown as it will be)
    let whole = view.chunks.map(c => ({...c}));
    let bounds = [0, ...cuts, view.chars];
    let out: Chunk[] = [];
    for (let i = 0; i + 1 < bounds.length; i++) {
      let [a, b] = [bounds[i], bounds[i + 1]];
      let parts = whole.filter(c => c.end > a && c.start < b).map(c => {
        let s = Math.max(a, c.start) - c.start;
        let e = Math.min(b, c.end) - c.start;
        return [...c.text].slice(s, e).join('');
      });
      let text = parts.join('\n\n').trim();
      if (text) {
        out.push({n: out.length, start: a, end: b, chars: [...text].length, heading: whole.find(c => c.end > a && c.start < b)?.heading || '', text});
      }
    }
    return out;
  }, [view, cuts]);

  let currentCuts = () => cuts ?? (view ? view.chunks.slice(1).map(c => c.start) : []);
  let cutAt = (at: number) => setCuts([...new Set([...currentCuts(), at])].sort((x, y) => x - y));
  let merge = (i: number) => {
    let cs = currentCuts();
    let boundary = shown[i + 1]?.start;
    setCuts(cs.filter(c => c !== boundary));
  };
  let save = async () => {
    if (!rid) {
      return;
    }
    setBusy(true);
    try {
      let v = await put<Preview>(`/api/chunks/${rid}`, {cuts: currentCuts(), strategy});
      setView({...v, saved: true, has_saved: true});
      setCuts(null);
      ToastQueue.positive('Your cuts are kept: the dataset flows use them while this text stays the same', {timeout: 5000});
    } catch (e: any) {
      ToastQueue.negative(e.message, {timeout: 9000});
    } finally {
      setBusy(false);
    }
  };
  let forget = async () => {
    if (!rid) {
      return;
    }
    await del(`/api/chunks/${rid}`);
    await load(false);
    ToastQueue.info('Back to the automatic chunks', {timeout: 4000});
  };

  return (
    <div style={{display: 'flex', flexDirection: 'column', gap: 16}}>
      <div style={{display: 'flex', gap: 12, flexWrap: 'wrap', alignItems: 'flex-end'}}>
        <SearchField label="Document" value={q} onChange={setQ} autoFocus />
        <Picker label="Cut" selectedKey={strategy} onSelectionChange={k => setStrategy(String(k))}>
          {STRATEGIES.map(([k, l]) => <PickerItem key={k} id={k}>{l}</PickerItem>)}
        </Picker>
        <NumberField label="Chunk size" minValue={100} maxValue={50000} step={100} value={size} onChange={setSize} />
        <NumberField label="Overlap" minValue={0} maxValue={5000} step={10} value={overlap} onChange={setOverlap} />
        <Button variant="accent" isDisabled={!rid} isPending={busy} onPress={() => load(false)}><Text>Cut again</Text></Button>
      </div>
      {found.length > 0 && (
        <div style={{display: 'flex', gap: 6, flexWrap: 'wrap'}}>
          {found.map(f => (
            <ActionButton key={f.id} size="S" isQuiet={f.id !== rid} onPress={() => { setRid(f.id); navigate(`/make-data${qs({tab: 'chunks', resource: f.id})}`); }}>
              <Text>{f.name}</Text>
            </ActionButton>
          ))}
        </div>
      )}
      <ErrorNote error={error} />
      {!rid ? <Empty title="Pick a document">Search for a document above to see how it is cut into chunks.</Empty> : !view ? <Loading /> : (
        <>
          <div style={{display: 'flex', gap: 12, alignItems: 'center', flexWrap: 'wrap'}}>
            <span className="fu-muted">
              {view.name ? <b>{view.name}</b> : null} {plural(shown.length, 'chunk')} of {plural(view.chars, 'character')},
              {' '}{cuts ? 'your changes, not kept yet' : view.saved ? 'your cuts' : `cut ${view.strategy}`}.
              {' '}Click ✂ to cut before a line; merge chunks between them.
            </span>
            <Button variant="accent" isDisabled={!cuts} isPending={busy} onPress={save}><Text>Keep my cuts</Text></Button>
            {cuts && <ActionButton onPress={() => setCuts(null)}><Text>Undo my changes</Text></ActionButton>}
            {view.has_saved && !cuts && <ActionButton onPress={forget}><Text>Forget my cuts</Text></ActionButton>}
          </div>
          <div style={{display: 'grid', gap: 12}}>
            {shown.map((c, i) => <ChunkCard key={`${c.start}-${c.end}`} c={c} last={i === shown.length - 1} onCut={cutAt} onMerge={() => merge(i)} />)}
          </div>
        </>
      )}
    </div>
  );
}

// ------------------------------------------------------------------------------------------------ label trees

type Label = {label: string; children: string[]};

function LabelTrees() {
  let list = useApi<{trees: {dataset: string; labels: number; children: number}[]}>('/api/labels');
  let [slug, setSlug] = useState<string>('');
  let [tree, setTree] = useState<Label[] | null>(null);
  let [dirty, setDirty] = useState(false);
  let [newSlug, setNewSlug] = useState('');

  useEffect(() => {
    if (!slug && list.data?.trees.length) {
      setSlug(list.data.trees[0].dataset);
    }
  }, [list.data, slug]);
  useEffect(() => {
    if (slug) {
      get<{labels: Label[]}>(`/api/labels/${encodeURIComponent(slug)}`).then(r => { setTree(r.labels); setDirty(false); });
    }
  }, [slug]);

  let change = (t: Label[]) => { setTree(t); setDirty(true); };
  let save = async () => {
    try {
      let r = await put<{labels: Label[]}>(`/api/labels/${encodeURIComponent(slug)}`, {labels: tree});
      setTree(r.labels);
      setDirty(false);
      list.reload();
      ToastQueue.positive('Label tree kept: data.tag and data.labels use it from now on', {timeout: 4000});
    } catch (e: any) {
      ToastQueue.negative(e.message, {timeout: 9000});
    }
  };

  return (
    <div style={{display: 'flex', flexDirection: 'column', gap: 16}}>
      <ErrorNote error={list.error} onRetry={list.reload} />
      <div style={{display: 'flex', gap: 12, alignItems: 'flex-end', flexWrap: 'wrap'}}>
        {!!list.data?.trees.length && (
          <Picker label="Dataset" selectedKey={slug} onSelectionChange={k => setSlug(String(k))}>
            {list.data.trees.map(t => <PickerItem key={t.dataset} id={t.dataset}>{`${t.dataset} (${t.labels} + ${t.children})`}</PickerItem>)}
          </Picker>
        )}
        <TextField label="Or a new one for dataset" value={newSlug} onChange={setNewSlug}
          onKeyDown={e => { if (e.key === 'Enter' && newSlug.trim()) { setSlug(newSlug.trim()); setTree([]); setNewSlug(''); } }} />
        <Button variant="accent" isDisabled={!dirty} onPress={save}><Text>Keep the tree</Text></Button>
      </div>
      {!slug ? <Empty title="No label trees yet">Run Dataset: questions and answers from documents (it grows one), or start one here.</Empty> : !tree ? <Loading /> : (
        <div style={{display: 'grid', gap: 10}}>
          {tree.map((l, i) => (
            <div key={i} style={{padding: 12, borderRadius: 12, background: 'var(--fu-card, rgba(127,127,127,0.08))'}}>
              <div style={{display: 'flex', gap: 8, alignItems: 'flex-end'}}>
                <TextField aria-label="Label" value={l.label} onChange={v => change(tree.map((x, j) => j === i ? {...x, label: v} : x))} />
                <ActionButton isQuiet aria-label="Remove label" onPress={() => change(tree.filter((_, j) => j !== i))}><Delete /></ActionButton>
              </div>
              <div style={{display: 'flex', gap: 6, flexWrap: 'wrap', marginTop: 8, paddingLeft: 16}}>
                {l.children.map((c, k) => (
                  <span key={k} style={{display: 'inline-flex', gap: 4, alignItems: 'center'}}>
                    <TextField aria-label="Child label" value={c}
                      onChange={v => change(tree.map((x, j) => j === i ? {...x, children: x.children.map((y, m) => m === k ? v : y)} : x))} />
                    <ActionButton isQuiet size="S" aria-label="Remove child" onPress={() => change(tree.map((x, j) => j === i ? {...x, children: x.children.filter((_, m) => m !== k)} : x))}><Delete /></ActionButton>
                  </span>
                ))}
                <ActionButton size="S" onPress={() => change(tree.map((x, j) => j === i ? {...x, children: [...x.children, 'New topic']} : x))}><Add /><Text>Child</Text></ActionButton>
              </div>
            </div>
          ))}
          <div><ActionButton onPress={() => change([...tree, {label: 'New area', children: []}])}><Add /><Text>Top-level label</Text></ActionButton></div>
        </div>
      )}
    </div>
  );
}

// ------------------------------------------------------------------------------------------------ prompts

type Template = {key: string; title: string; about: string; placeholders: string[]; default: {system: string; prompt: string};
  own: {system: string; prompt: string; updated: number}; changed: boolean};

function PromptCard({t, onSaved}: {t: Template; onSaved: () => void}) {
  let [system, setSystem] = useState(t.own.system || t.default.system);
  let [prompt, setPrompt] = useState(t.own.prompt || t.default.prompt);
  let dirty = system !== (t.own.system || t.default.system) || prompt !== (t.own.prompt || t.default.prompt);
  let save = async () => {
    try {
      await put(`/api/prompts/${t.key}`, {system: system === t.default.system ? '' : system, prompt: prompt === t.default.prompt ? '' : prompt});
      ToastQueue.positive(`${t.title}: kept for this home`, {timeout: 4000});
      onSaved();
    } catch (e: any) {
      ToastQueue.negative(e.message, {timeout: 9000});
    }
  };
  let reset = async () => {
    await del(`/api/prompts/${t.key}`);
    setSystem(t.default.system);
    setPrompt(t.default.prompt);
    ToastQueue.info(`${t.title}: back to the built-in prompt`, {timeout: 4000});
    onSaved();
  };
  return (
    <Section title={`${t.title}${t.changed ? ' · changed' : ''}`} label={t.key} attn="low" description={t.about}>
      <div style={{display: 'grid', gap: 8}}>
        <TextArea label="System" value={system} onChange={setSystem} />
        <TextArea label="Prompt" value={prompt} onChange={setPrompt} />
        <span className="fu-muted" style={{fontSize: 13}}>Placeholders: {t.placeholders.map(p => `{${p}}`).join(' ')}</span>
        <div style={{display: 'flex', gap: 8}}>
          <Button variant="accent" isDisabled={!dirty} onPress={save}><Text>Keep</Text></Button>
          {t.changed && <ActionButton onPress={reset}><Text>Back to the built-in one</Text></ActionButton>}
        </div>
      </div>
    </Section>
  );
}

function Prompts() {
  let all = useApi<{templates: Template[]}>('/api/prompts');
  if (all.error) {
    return <ErrorNote error={all.error} onRetry={all.reload} />;
  }
  if (!all.data) {
    return <Loading />;
  }
  return (
    <div>
      <p className="fu-muted">Every prompt the dataset nodes send. A change here holds for every flow in this home (each namespace has its own); a node's own Prompt or System, when set, wins.</p>
      {all.data.templates.map(t => <PromptCard key={`${t.key}-${t.own.updated}`} t={t} onSaved={all.reload} />)}
    </div>
  );
}

// ------------------------------------------------------------------------------------------------ flows

const FLOWS = [
  ['dataset-doc-qa', 'Questions and answers from documents', 'Tidy, chunk, mask, grow the label tree and tag, questions, answers with reasoning, score, filter, your review. Into doc-qa.'],
  ['dataset-doc-dialogue', 'Conversations from documents', 'Multi-turn chats between two roles, grounded in each chunk. Into doc-dialogue.'],
  ['dataset-doc-eval', 'Eval questions from documents', 'True or false, one or several choices, short and open questions with known answers. Into doc-eval; carve an eval set from it.'],
  ['dataset-distill', 'Distil a topic', 'No documents: a model lays out a topic as a label tree and writes and answers questions. Clone it and set the topic first. Into distilled.'],
  ['dataset-image-qa', 'Questions about pictures', 'A vision model asks and answers questions about each picture. Into image-qa.'],
  ['dataset-pdf-qa', 'Questions about a PDF\'s pages', 'Each page drawn, then questions about it from a vision model. Into image-qa.']
];

function Flows() {
  return (
    <div style={{display: 'grid', gap: 10}}>
      {FLOWS.map(([id, title, about]) => (
        <div key={id} style={{padding: 12, borderRadius: 12, background: 'var(--fu-card, rgba(127,127,127,0.08))', display: 'flex', gap: 12, alignItems: 'center', justifyContent: 'space-between', flexWrap: 'wrap'}}>
          <div>
            <b>{title}</b>
            <div className="fu-muted" style={{fontSize: 13}}>{about}</div>
          </div>
          <Button variant="secondary" onPress={() => navigate(`/workflows/${id}`)}><Text>Open</Text></Button>
        </div>
      ))}
      <p className="fu-muted">Also on the canvas as nodes: Genre and audience pairs (data.ga), Clean text (model), and every node above on its own. Compare models side by side in the <a href="/playground" onClick={e => { e.preventDefault(); navigate('/playground'); }}>Playground</a>; judge them blind in <a href="/prefer" onClick={e => { e.preventDefault(); navigate('/prefer'); }}>Better answer?</a>.</p>
    </div>
  );
}

export default function MakeDataPage() {
  let loc = useLocation();
  let params = new URLSearchParams(loc.search);
  let tab = params.get('tab') || 'flows';
  let resource = Number(params.get('resource')) || null;
  return (
    <Page width="wide">
      <PageHeader title="Make data"
        description="Datasets from your documents, topics and pictures: how documents are cut into chunks, each dataset's label tree, the prompts the nodes send, and the flows that put it together." />
      <Tabs aria-label="Make data" defaultSelectedKey={tab} onSelectionChange={k => navigate(`/make-data${qs({tab: String(k)})}`, {replace: true})}>
        <TabList>
          <Tab id="flows">Flows</Tab>
          <Tab id="chunks">Chunks</Tab>
          <Tab id="labels">Label trees</Tab>
          <Tab id="prompts">Prompts</Tab>
        </TabList>
        <TabPanel id="flows"><Flows /></TabPanel>
        <TabPanel id="chunks"><Chunks initial={resource} /></TabPanel>
        <TabPanel id="labels"><LabelTrees /></TabPanel>
        <TabPanel id="prompts"><Prompts /></TabPanel>
      </Tabs>
    </Page>
  );
}
