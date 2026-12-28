// Benchmarks (ADR-083): trusted evaluation data for an agent, made in a loop.
// 1 Prepare: real conversations (imported, masked) and simulated ones (customers played from the agent's design, its
//   tools answering from mock data) plus risky cases. 2 Enrich: experts label each reply by a short guide and say what
//   was wrong; a good reply becomes the reference. 3 Use: a judge model applies the guide and is trusted only where it
//   agrees with the experts; the agent runs against the references. 4 Improve: weak replies are written again from the
//   feedback and go back for review. Everything here is /api/bench for agents, and bench.* nodes for workflows.
import {type ReactNode, useEffect, useMemo, useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {NumberField} from '@react-spectrum/s2/NumberField';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {SegmentedControl, SegmentedControlItem} from '@react-spectrum/s2/SegmentedControl';
import {StatusLight} from '@react-spectrum/s2/StatusLight';
import {Text} from '@react-spectrum/s2/Text';
import {TextArea} from '@react-spectrum/s2/TextArea';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {get, post, useApi} from '../api';
import {plural} from '../format';
import {navigate} from '../router';
import {Empty, ErrorNote, Loading, Page, PageHeader, Section} from '../components/Page';
import '../datasets/datasets.css';

type Criterion = {key: string; question: string; options: string[]; pass: string; definition: string; gate: boolean};
type Tool = {name: string; description: string; parameters?: unknown};
type Bench = {slug: string; title: string; agent: {system: string; tools: Tool[]; mock_data: string};
  agent_model: Record<string, string>; simulator_model: Record<string, string>; judge_model: Record<string, string>;
  guide: string; criteria: Criterion[]; categories: {key: string; title: string; description: string}[]; seed: string; trust_kappa: number};
type Summary = {items: number; sources: Record<string, number>; states: Record<string, number>; reviews: number;
  references: number; regenerated: number; pools: Record<string, number>};
type Row = {id: string; source: string; category: string; persona: string; goal: string; first: string; turns: number;
  state: string; reviews: number; candidates: number; pool: string; portion: string; masked: number; judged: boolean};
type Agreement = {n?: number; replies?: number; agreement: number | null; kappa: number | null; confusion?: Record<string, Record<string, number>>};
type Calibration = {model: string; compared: number; trusted: boolean; trust_kappa: number; criteria: Record<string, Agreement>};
type Run = {key: string; label: string; portion: string; items: number; agent: string; judge: string; judge_trusted: boolean;
  good: number; pass: Record<string, number>; matches_reference: number; trajectory: number; tokens: number; made: number};
type Job = {key: string; job: string; state: string; message: string; result?: any};
type Coverage = {real: number; far: number; model: string; sources: Record<string, {n: number; centre_cosine: number | null;
  nearest: {mean: number; median: number; p10: number} | null; far_share: number | null}>; points: {id: string; source: string; x: number; y: number}[]};
type Detail = {bench: Bench; summary: Summary; items: Row[]; agreement: {annotators: number; criteria: Record<string, Agreement>};
  calibrations: {model: string; calibration_dev: Calibration; calibration_heldout: Calibration; all: Calibration}[];
  coverage: Coverage | null; runs: Run[]; jobs: Job[]};
type Turn = {role: string; content: string; tool?: string; args?: unknown};
type Item = {id: string; source: string; category?: string; persona?: string; goal?: string; turns: Turn[];
  candidates: {turns: Turn[]; feedback: string; model: string}[]; reference?: {turns: Turn[]; target: number; by: string};
  reviews: {annotator: string; target: number; labels: Record<string, string>; feedback: string}[]; state: string; newest: number; prefix: number};

const pct = (x: number | null | undefined) => x == null ? '–' : `${Math.round(x * 100)}%`;
const num = (x: number | null | undefined) => x == null ? '–' : x.toFixed(2);
const COLOURS: Record<string, string> = {real: '#2680eb', simulated: '#e68619', targeted: '#d7373f'};
const STATE: Record<string, string> = {to_review: 'To review', to_improve: 'To improve', good: 'Good (reference set)'};

function useAct(reload: () => void) {
  let [busy, setBusy] = useState('');
  let act = async (what: string, f: () => Promise<any>, ok?: (r: any) => string) => {
    setBusy(what);
    try {
      let r = await f();
      if (ok) {
        ToastQueue.positive(ok(r), {timeout: 8000});
      }
      reload();
      return r;
    } catch (e: any) {
      ToastQueue.negative(e.message, {timeout: 10000});
    } finally {
      setBusy('');
    }
  };
  return {busy, act};
}

export default function BenchPage() {
  let list = useApi<{benchmarks: {slug: string; title: string; summary: Summary}[]}>('/api/bench');
  let fromUrl = new URLSearchParams(window.location.search).get('b') || '';
  let [slug, setSlug] = useState(fromUrl);
  let [title, setTitle] = useState('');
  let {busy, act} = useAct(list.reload);
  useEffect(() => {
    if (!slug && list.data?.benchmarks.length) {
      setSlug(list.data.benchmarks[0].slug);
    }
  }, [list.data, slug]);
  let choose = (s: string) => {
    setSlug(s);
    navigate(`/benchmarks?b=${encodeURIComponent(s)}`, {replace: true});
  };
  if (!list.data) {
    return <Page><PageHeader title="Benchmarks" />{list.loading ? <Loading /> : <ErrorNote error={list.error} onRetry={list.reload} />}</Page>;
  }
  let create = () => title.trim() && act('create', () => post<Detail>('/api/bench', {title}), r => {
    setTitle('');
    choose(r.bench.slug);
    return `Made ${r.bench.title}: describe your agent below, then simulate conversations`;
  });
  return (
    <Page width="wide">
      <PageHeader title="Benchmarks"
        description="Trusted evaluation data for an agent, in a loop: prepare real and simulated conversations, have experts label the replies, check the judge against them and run the agent, then write the weak replies again from the feedback."
        actions={
          <form style={{display: 'flex', gap: 8, alignItems: 'end'}} onSubmit={e => { e.preventDefault(); create(); }}>
            {list.data.benchmarks.length > 0 && (
              <Picker label="Benchmark" selectedKey={slug} onSelectionChange={k => choose(String(k))} styles={style({width: 220})}>
                {list.data.benchmarks.map(b => <PickerItem key={b.slug} id={b.slug}>{b.title}</PickerItem>)}
              </Picker>
            )}
            <TextField label="New benchmark" value={title} onChange={setTitle} placeholder="Such as Support agent" autoFocus={!list.data.benchmarks.length} />
            <Button type="submit" variant="secondary" isPending={busy === 'create'} isDisabled={!title.trim()}><Text>Make</Text></Button>
          </form>
        } />
      {slug ? <One key={slug} slug={slug} onChange={list.reload} /> : (
        <Empty title="No benchmark yet">Name one above (Enter makes it). You then describe the agent: its instructions, tools and mock data.</Empty>
      )}
    </Page>
  );
}

function One({slug, onChange}: {slug: string; onChange: () => void}) {
  let [state, setState] = useState('');
  let d = useApi<Detail>(`/api/bench/${slug}${state ? `?state=${state}` : ''}`);
  let reload = () => { d.reload(); onChange(); };
  let {busy, act} = useAct(reload);
  let running = (d.data?.jobs || []).some(j => j.state === 'running' || j.state === 'stopping');
  useEffect(() => {
    if (!running) {
      return;
    }
    let t = setInterval(d.reload, 3000);
    return () => clearInterval(t);
  }, [running, d.reload]);
  if (!d.data) {
    return d.loading ? <Loading /> : <ErrorNote error={d.error} onRetry={d.reload} />;
  }
  let x = d.data;
  let s = x.summary;
  let job = (j: string, body: object = {}, done?: string) => act(j, () => post(`/api/bench/${slug}/jobs`, {job: j, ...body}),
    () => done || 'Started: progress shows below (it costs model calls)');
  return (
    <>
      <div className="fu-benchloop" style={{display: 'grid', gridTemplateColumns: 'repeat(auto-fit, minmax(240px, 1fr))', gap: 12, marginBlockEnd: 16}}>
        <Step n="01" title="Prepare" text="Real and simulated conversations">
          <div className="fu-secdesc">{s.sources.real || 0} real · {s.sources.simulated || 0} simulated · {s.sources.targeted || 0} risky</div>
          <ButtonGroup>
            <Button variant="secondary" size="S" isPending={busy === 'simulate'} onPress={() => job('simulate', {count: 10})}><Text>Simulate 10</Text></Button>
            <Button variant="secondary" size="S" isPending={busy === 'targeted'} onPress={() => job('targeted', {count: 10})}><Text>10 risky cases</Text></Button>
          </ButtonGroup>
        </Step>
        <Step n="02" title="Enrich" text="Reference answers and expert judgement">
          <div className="fu-secdesc">{s.states.to_review || 0} to review · {s.reviews} reviews · {s.references} references</div>
        </Step>
        <Step n="03" title="Use" text="Evaluate the agent, calibrate the judge">
          <div className="fu-secdesc">{x.calibrations.length ? (x.calibrations.some(c => c.all.trusted) ? 'Judge trusted' : 'Judge not trusted yet') : 'Judge not checked yet'} · {plural(x.runs.length, 'run')}</div>
          <ButtonGroup>
            <Button variant="secondary" size="S" isPending={busy === 'judge'} onPress={() => job('judge')}><Text>Judge reviewed</Text></Button>
          </ButtonGroup>
        </Step>
        <Step n="04" title="Improve" text="Regenerate weak replies from feedback">
          <div className="fu-secdesc">{s.states.to_improve || 0} to improve · {s.regenerated} written again</div>
          <ButtonGroup>
            <Button variant="secondary" size="S" isPending={busy === 'improve'} isDisabled={!s.states.to_improve} onPress={() => job('improve')}><Text>Write again</Text></Button>
          </ButtonGroup>
        </Step>
      </div>
      {x.jobs.filter(j => j.state !== 'done').map(j => (
        <div key={j.key} className="fu-card" style={{padding: 12, marginBlockEnd: 8}}>
          <div style={{display: 'flex', gap: 12, alignItems: 'center'}}>
            <StatusLight variant={j.state === 'failed' ? 'negative' : j.state === 'done' ? 'positive' : 'informative'}>{j.job}: {j.message}</StatusLight>
            {j.state === 'running' && <Button variant="secondary" size="S" onPress={() => act('stop', () => post(`/api/bench/${slug}/jobs`, {job: j.job, stop: true}))}><Text>Stop</Text></Button>}
          </div>
        </div>
      ))}
      <Review slug={slug} b={x.bench} reload={reload} queue={x.summary.states.to_review || 0} />
      <UseSection slug={slug} x={x} act={act} busy={busy} job={job} />
      <PrepareSection slug={slug} x={x} act={act} busy={busy} job={job} />
      <Section title="Conversations" description="Every item and where it stands in the loop.">
        <SegmentedControl aria-label="Which" selectedKey={state || 'all'} onSelectionChange={k => setState(k === 'all' ? '' : String(k))}>
          <SegmentedControlItem id="all">All</SegmentedControlItem>
          <SegmentedControlItem id="to_review">To review</SegmentedControlItem>
          <SegmentedControlItem id="to_improve">To improve</SegmentedControlItem>
          <SegmentedControlItem id="good">Good</SegmentedControlItem>
        </SegmentedControl>
        <table className="fu-table" style={{width: '100%'}}>
          <thead><tr><th>First message</th><th>Source</th><th>State</th><th>Reviews</th><th>Rewrites</th><th>Pool</th></tr></thead>
          <tbody>
            {x.items.slice(0, 200).map(r => (
              <tr key={r.id}>
                <td style={{maxWidth: 520}}>{r.first}{r.goal && <div className="fu-secdesc">{r.persona}: {r.goal}</div>}</td>
                <td>{r.source}{r.category ? ` (${r.category})` : ''}</td>
                <td>{STATE[r.state] || r.state}</td><td>{r.reviews}</td><td>{r.candidates}</td>
                <td>{r.pool ? `${r.pool} ${r.portion}` : ''}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </Section>
      <Settings slug={slug} b={x.bench} act={act} busy={busy} />
    </>
  );
}

function Step({n, title, text, children}: {n: string; title: string; text: string; children?: ReactNode}) {
  return (
    <div className="fu-card" style={{padding: 16, gap: 6}}>
      <div className="fu-secdesc">{n}</div>
      <b style={{fontSize: 18}}>{title}</b>
      <div>{text}</div>
      {children}
    </div>
  );
}

function TurnView({t}: {t: Turn}) {
  let who = t.role === 'user' ? 'Customer' : t.role === 'assistant' ? 'Agent' : t.role === 'tool_call' ? `Calls ${t.tool}` : `${t.tool} returned`;
  let body = t.role === 'tool_call' ? JSON.stringify(t.args) : t.content;
  return (
    <div style={{display: 'grid', gridTemplateColumns: '120px 1fr', gap: 8, padding: '4px 0', opacity: t.role.startsWith('tool') ? 0.75 : 1}}>
      <b>{who}</b><div style={{whiteSpace: 'pre-wrap', fontFamily: t.role.startsWith('tool') ? 'monospace' : undefined, fontSize: t.role.startsWith('tool') ? 12 : undefined}}>{body}</div>
    </div>
  );
}

/// The review queue: one reply at a time, the guide's questions, feedback, Enter to send.
function Review({slug, b, reload, queue}: {slug: string; b: Bench; reload: () => void; queue: number}) {
  let [annotator, setAnnotator] = useState(() => localStorage.getItem('fusion.bench.annotator') || '');
  let [item, setItem] = useState<Item | null>(null);
  let [labels, setLabels] = useState<Record<string, string>>({});
  let [feedback, setFeedback] = useState('');
  let [edit, setEdit] = useState<string | null>(null);
  let [busy, setBusy] = useState(false);
  let next = async () => {
    let d = await get<Detail>(`/api/bench/${slug}?state=to_review`);
    let mine = d.items.find(() => true);
    setItem(mine ? await get<Item>(`/api/bench/${slug}/items/${mine.id}`) : null);
    setLabels({});
    setFeedback('');
    setEdit(null);
  };
  useEffect(() => { next().catch(() => setItem(null)); }, [slug]);
  let complete = b.criteria.every(c => labels[c.key]);
  let send = async () => {
    if (!item || !complete || !annotator.trim()) {
      return;
    }
    setBusy(true);
    try {
      localStorage.setItem('fusion.bench.annotator', annotator.trim());
      let r = await post<{state: string}>(`/api/bench/${slug}/review`, {item: item.id, annotator, labels, feedback, target: item.newest});
      ToastQueue.positive(r.state === 'good' ? 'Good: kept as the reference answer' : 'Sent to be written again from your feedback', {timeout: 4000});
      reload();
      await next();
    } catch (e: any) {
      ToastQueue.negative(e.message, {timeout: 8000});
    } finally {
      setBusy(false);
    }
  };
  let saveEdit = async () => {
    if (!item || !edit?.trim()) {
      return;
    }
    let it = await post<Item>(`/api/bench/${slug}/items/${item.id}`, {answer: edit, annotator});
    setItem(it);
    setEdit(null);
    setLabels({});
    ToastQueue.positive('Your reply is the newest one: label it to approve it', {timeout: 5000});
  };
  let reply = item ? (item.newest === 0 ? item.turns.slice(item.prefix) : item.candidates[item.newest - 1].turns) : [];
  return (
    <Section title={`Review${queue ? ` (${queue} waiting)` : ''}`}
      description="Answer each question about the agent's last reply, by the guide. Good replies become reference answers; for the others, say what a better reply would do: it is written again from your words and comes back here.">
      <TextField label="Your name" value={annotator} onChange={setAnnotator} description="Agreement between experts is worked out per name." styles={style({width: 220})} />
      {!item ? <div className="fu-secdesc" style={{marginBlockStart: 8}}>Nothing waiting for review.</div> : (
        <form onSubmit={e => { e.preventDefault(); send(); }} style={{display: 'grid', gap: 12, marginBlockStart: 12}}>
          <div className="fu-card" style={{padding: 12}}>
            <div className="fu-secdesc">{item.source}{item.category ? ` · ${item.category}` : ''}{item.persona ? ` · ${item.persona}` : ''}{item.goal ? `: ${item.goal}` : ''}</div>
            {item.turns.slice(0, item.prefix).map((t, i) => <TurnView key={i} t={t} />)}
            <div style={{borderBlockStart: '2px solid var(--fu-line)', marginBlockStart: 8, paddingBlockStart: 8}}>
              <div className="fu-secdesc">{item.newest === 0 ? 'The reply to review' : `Written again (${item.candidates[item.newest - 1].model}) from: “${item.candidates[item.newest - 1].feedback || 'the labels'}”`}</div>
              {reply.map((t, i) => <TurnView key={i} t={t} />)}
            </div>
          </div>
          {b.criteria.map(c => (
            <div key={c.key}>
              <div title={c.definition}><b>{c.question}</b> <span className="fu-secdesc">{c.definition}</span></div>
              <SegmentedControl aria-label={c.question} selectedKey={labels[c.key] || null} onSelectionChange={k => setLabels(l => ({...l, [c.key]: String(k)}))}>
                {c.options.map(o => <SegmentedControlItem key={o} id={o}>{o}</SegmentedControlItem>)}
              </SegmentedControl>
            </div>
          ))}
          <TextField label="Feedback" value={feedback} onChange={setFeedback} description="What a better reply would do differently (used to write one)." styles={style({width: '100%'})} />
          <ButtonGroup>
            <Button type="submit" variant="accent" isPending={busy} isDisabled={!complete || !annotator.trim()}><Text>Send</Text></Button>
            <Button variant="secondary" onPress={() => setEdit(edit == null ? (reply.filter(t => t.role === 'assistant').pop()?.content || '') : null)}><Text>{edit == null ? 'Write the reply myself' : 'Cancel edit'}</Text></Button>
            <Button variant="secondary" onPress={() => next()}><Text>Skip</Text></Button>
          </ButtonGroup>
          {edit != null && (
            <div style={{display: 'grid', gap: 8}}>
              <TextArea label="The reply as it should be" value={edit} onChange={setEdit} styles={style({width: '100%'})} />
              <Button variant="secondary" onPress={saveEdit} isDisabled={!edit.trim()}><Text>Use my reply</Text></Button>
            </div>
          )}
        </form>
      )}
    </Section>
  );
}

type Acts = {slug: string; x: Detail; act: (w: string, f: () => Promise<any>, ok?: (r: any) => string) => Promise<any>; busy: string;
  job: (j: string, body?: object, done?: string) => void};

function UseSection({slug, x, act, busy, job}: Acts) {
  let [portion, setPortion] = useState('heldout');
  let [model, setModel] = useState('');
  let [label, setLabel] = useState('');
  let [cal, setCal] = useState('0.5');
  let [held, setHeld] = useState('0.3');
  let crit = x.bench.criteria;
  return (
    <Section title="Use: the judge and the agent"
      description={`The judge (${x.bench.judge_model.model || 'Settings › Models'}) is trusted on a question when its Cohen's kappa with the experts is at least ${x.bench.trust_kappa}. Experts' agreement with each other is the ceiling.`}>
      <table className="fu-table">
        <thead><tr><th>Question</th><th>Experts agree</th><th>Experts' kappa</th>{x.calibrations.map(c => <th key={c.model}>Judge {c.model.split('/').pop()}: kappa (agree)</th>)}</tr></thead>
        <tbody>
          {crit.map(c => (
            <tr key={c.key}>
              <td>{c.question}</td>
              <td>{pct(x.agreement.criteria[c.key]?.agreement)}</td>
              <td>{num(x.agreement.criteria[c.key]?.kappa)}</td>
              {x.calibrations.map(k => <td key={k.model}>{num(k.all.criteria[c.key]?.kappa)} ({pct(k.all.criteria[c.key]?.agreement)})</td>)}
            </tr>
          ))}
        </tbody>
      </table>
      <div className="fu-secdesc">{x.agreement.annotators} experts. {x.calibrations.map(c => `${c.model}: ${c.all.compared} replies compared, ${c.all.trusted ? 'trusted' : 'not trusted yet'} (held-out calibration: ${c.calibration_heldout.compared} compared${c.calibration_heldout.compared ? `, ${c.calibration_heldout.trusted ? 'trusted' : 'not trusted'}` : ''})`).join('. ')}</div>
      <h3 className="fu-h3">Pools</h3>
      <div className="fu-secdesc">Calibration keeps the failures (to check the judge); the benchmark keeps reference answers and their tool calls. Each has a dev and a held-out portion. {Object.entries(x.summary.pools).map(([k, v]) => `${k.replace('_', ' ')}: ${v}`).join(' · ')}</div>
      <div style={{display: 'flex', gap: 12, alignItems: 'end', flexWrap: 'wrap'}}>
        <TextField label="Calibration share" value={cal} onChange={setCal} styles={style({width: 140})} />
        <TextField label="Held-out share" value={held} onChange={setHeld} styles={style({width: 140})} />
        <Button variant="secondary" isPending={busy === 'split'} onPress={() => act('split', () => post(`/api/bench/${slug}/split`, {calibration_share: Number(cal), heldout_share: Number(held)}),
          r => `Split: ${Object.entries(r.counts).map(([k, v]) => `${k.replace('_', ' ')} ${v}`).join(', ')}. Files in exports/; the benchmark is also an eval set on Datasets › Fine-tune › Evals`)}>
          <Text>Split and export</Text>
        </Button>
      </div>
      <h3 className="fu-h3">Run the agent against the references</h3>
      <div style={{display: 'flex', gap: 12, alignItems: 'end', flexWrap: 'wrap'}}>
        <Picker label="Portion" selectedKey={portion} onSelectionChange={k => setPortion(String(k))} styles={style({width: 140})}>
          <PickerItem id="heldout">Held out</PickerItem>
          <PickerItem id="dev">Dev</PickerItem>
          <PickerItem id="all">All</PickerItem>
        </Picker>
        <TextField label="Model to test" value={model} onChange={setModel} placeholder={x.bench.agent_model.model || 'the agent model'} styles={style({width: 220})} />
        <TextField label="Label" value={label} onChange={setLabel} placeholder="Such as prompt v2" styles={style({width: 160})} />
        <Button variant="accent" isPending={busy === 'run'} onPress={() => job('run', {portion, label, model: model.trim() ? {model: model.trim()} : {}})}><Text>Run</Text></Button>
      </div>
      {x.runs.length > 0 && (
        <table className="fu-table" style={{width: '100%'}}>
          <thead><tr><th>Run</th><th>Items</th><th>Good</th>{crit.map(c => <th key={c.key}>{c.key}</th>)}<th>Same outcome as reference</th><th>Tool calls match</th><th>Judge</th></tr></thead>
          <tbody>
            {x.runs.map(r => (
              <tr key={r.key}>
                <td>{r.label || r.agent} <span className="fu-secdesc">{r.portion}</span></td><td>{r.items}</td><td><b>{pct(r.good)}</b></td>
                {crit.map(c => <td key={c.key}>{pct(r.pass[c.key])}</td>)}
                <td>{pct(r.matches_reference)}</td><td>{pct(r.trajectory)}</td>
                <td>{r.judge_trusted ? 'trusted' : 'not trusted'}</td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
    </Section>
  );
}

function PrepareSection({slug, x, act, busy, job}: Acts) {
  let [jsonl, setJsonl] = useState('');
  let cov = x.coverage;
  let box = useMemo(() => {
    let p = cov?.points || [];
    let xs = p.map(q => q.x), ys = p.map(q => q.y);
    return {x0: Math.min(...xs, 0), x1: Math.max(...xs, 1e-6), y0: Math.min(...ys, 0), y1: Math.max(...ys, 1e-6)};
  }, [cov]);
  let W = 360, H = 240;
  return (
    <Section title="Prepare: conversations and coverage"
      description="Real conversations are masked on the way in (names from your people, emails, numbers). Simulated customers get goals from the agent's own instructions and tools; risky cases probe what should never happen. Tools answer from your mock data only.">
      <ButtonGroup>
        <Button variant="secondary" isPending={busy === 'ask'} onPress={() => act('ask', () => post(`/api/bench/${slug}/import`, {from: 'ask', limit: 50}),
          r => `Imported ${r.added} Ask conversations (masked)${r.skipped ? `; ${r.skipped} had no reply` : ''}`)}><Text>Import my Ask chats</Text></Button>
        <Button variant="secondary" isPending={busy === 'coverage'} onPress={() => job('coverage')}><Text>Compare synthetic with real</Text></Button>
      </ButtonGroup>
      <TextArea label="Or paste conversations (one JSON a line: {&quot;turns&quot;: [{&quot;role&quot;: &quot;user&quot;, &quot;content&quot;: …}, …]})" value={jsonl} onChange={setJsonl} styles={style({width: '100%'})} />
      <Button variant="secondary" isDisabled={!jsonl.trim()} isPending={busy === 'import'} onPress={() => act('import', () => post(`/api/bench/${slug}/import`, {jsonl}),
        r => { setJsonl(''); return `Imported ${r.added} (masked)${r.skipped ? `; ${r.skipped} had no reply` : ''}`; })}><Text>Import</Text></Button>
      {cov && (
        <div style={{display: 'flex', gap: 24, flexWrap: 'wrap', alignItems: 'start', marginBlockStart: 12}}>
          <svg width={W} height={H} role="img" aria-label="Customer messages on their two main directions of meaning" style={{border: '1px solid var(--fu-line)', borderRadius: 8}}>
            {cov.points.map(p => (
              <circle key={p.id + p.x} cx={10 + (p.x - box.x0) / (box.x1 - box.x0) * (W - 20)} cy={10 + (p.y - box.y0) / (box.y1 - box.y0) * (H - 20)}
                r={3} fill={COLOURS[p.source] || '#888'} fillOpacity={0.7}><title>{p.source}</title></circle>
            ))}
          </svg>
          <div>
            <div className="fu-secdesc">{Object.entries(COLOURS).map(([k, c]) => <span key={k} style={{marginInlineEnd: 12}}><span style={{color: c}}>●</span> {k}</span>)}</div>
            <table className="fu-table">
              <thead><tr><th>Source</th><th>Messages</th><th>Centre vs real (cosine)</th><th>Nearest real (median)</th><th>New ground</th></tr></thead>
              <tbody>
                <tr><td>real</td><td>{cov.real}</td><td></td><td></td><td></td></tr>
                {Object.entries(cov.sources).map(([k, v]) => (
                  <tr key={k}><td>{k}</td><td>{v.n}</td><td>{num(v.centre_cosine)}</td><td>{num(v.nearest?.median)}</td><td>{pct(v.far_share)}</td></tr>
                ))}
              </tbody>
            </table>
            <div className="fu-secdesc" style={{maxWidth: 420}}>New ground: synthetic messages with no real one closer than {cov.far}. Some distance is good: it is coverage real traffic hasn't produced yet. Embedded with {cov.model}.</div>
          </div>
        </div>
      )}
    </Section>
  );
}

function Settings({slug, b, act, busy}: {slug: string; b: Bench; act: Acts['act']; busy: string}) {
  let [system, setSystem] = useState(b.agent.system);
  let [tools, setTools] = useState(JSON.stringify(b.agent.tools, null, 2));
  let [mock, setMock] = useState(b.agent.mock_data);
  let [agentModel, setAgentModel] = useState(b.agent_model.model || '');
  let [simModel, setSimModel] = useState(b.simulator_model.model || '');
  let [judgeModel, setJudgeModel] = useState(b.judge_model.model || '');
  let [guide, setGuide] = useState(b.guide);
  let [criteria, setCriteria] = useState(JSON.stringify(b.criteria, null, 2));
  let [categories, setCategories] = useState(JSON.stringify(b.categories, null, 2));
  let [trust, setTrust] = useState(b.trust_kappa);
  let m = (name: string, old: Record<string, string>) => (name.trim() ? {...old, model: name.trim()} : Object.fromEntries(Object.entries(old).filter(([k]) => k !== 'model')));
  let save = () => act('save', async () => {
    let parse = (t: string, what: string) => { try { return JSON.parse(t); } catch { throw new Error(`${what} isn't JSON`); } };
    return post(`/api/bench/${slug}`, {agent: {system, tools: parse(tools, 'Tools'), mock_data: mock},
      agent_model: m(agentModel, b.agent_model), simulator_model: m(simModel, b.simulator_model), judge_model: m(judgeModel, b.judge_model),
      guide, criteria: parse(criteria, 'Questions'), categories: parse(categories, 'Risky categories'), trust_kappa: trust});
  }, () => 'Saved');
  return (
    <Section title="The agent and the guide" description="What the simulated customers' goals come from, what the tools answer from, and what experts and the judge label by. Models are Settings › Models' unless named.">
      <form onSubmit={e => { e.preventDefault(); save(); }} style={{display: 'grid', gap: 12}}>
        <TextArea label="The agent's instructions (its system prompt)" value={system} onChange={setSystem} styles={style({width: '100%'})} />
        <TextArea label="Its tools (JSON: name, description, parameters)" value={tools} onChange={setTools} styles={style({width: '100%'})} />
        <TextArea label="Mock data the tools answer from (nothing real is called)" value={mock} onChange={setMock} styles={style({width: '100%'})} />
        <div style={{display: 'flex', gap: 12, flexWrap: 'wrap'}}>
          <TextField label="Agent model" value={agentModel} onChange={setAgentModel} placeholder="Settings › Models'" />
          <TextField label="Customer and tool model" value={simModel} onChange={setSimModel} placeholder="Settings › Models'" />
          <TextField label="Judge model" value={judgeModel} onChange={setJudgeModel} placeholder="Settings › Models'" />
          <NumberField label="Trust the judge from kappa" value={trust} onChange={v => setTrust(Number.isFinite(v) ? v : 0.6)} minValue={0} maxValue={1} step={0.05} styles={style({width: 180})} />
        </div>
        <TextArea label="Annotation guide" value={guide} onChange={setGuide} styles={style({width: '100%'})} />
        <TextArea label="Questions (JSON: key, question, options (two or three), pass, definition, gate)" value={criteria} onChange={setCriteria} styles={style({width: '100%'})} />
        <TextArea label="Risky categories (JSON: key, title, description)" value={categories} onChange={setCategories} styles={style({width: '100%'})} />
        <ButtonGroup><Button type="submit" variant="accent" isPending={busy === 'save'}><Text>Save</Text></Button></ButtonGroup>
      </form>
    </Section>
  );
}
