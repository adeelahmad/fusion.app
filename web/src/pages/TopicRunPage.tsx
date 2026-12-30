// Making a dataset about topics (ADR-092). 1: the topics' data from your library, to look over quickly (leave a
// passage out, or open it all in OpenRefine or Label Studio: Fusion brings your changes back when you close it).
// 2: pick the models (or add one), how many samples, grounded in your data or the general topic, and the prompt.
// The samples go in a dataset of their own, shown on every chosen topic's page.
import {useEffect, useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Checkbox} from '@react-spectrum/s2/Checkbox';
import {CheckboxGroup} from '@react-spectrum/s2/CheckboxGroup';
import {Content} from '@react-spectrum/s2/Content';
import {Dialog, DialogContainer} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {NumberField} from '@react-spectrum/s2/NumberField';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {ProgressBar} from '@react-spectrum/s2/ProgressBar';
import {Radio, RadioGroup} from '@react-spectrum/s2/RadioGroup';
import {Text} from '@react-spectrum/s2/Text';
import {TextArea} from '@react-spectrum/s2/TextArea';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import Add from '@react-spectrum/s2/icons/Add';
import Sparkle from '@react-spectrum/s2/icons/MagicWand';
import {get, post, useApi} from '../api';
import {saveAskSettings} from '../ask';
import {plural} from '../format';
import {useEvents} from '../events';
import {navigate} from '../router';
import {ErrorNote, Loading} from '../components/Page';
import {RefineBar} from '../datasets/RefineTab';
import {RunInfo, topicHref} from '../datasets/Topics';
import {DatasetLine, RUN_STATES} from './TopicPage';
import '../flows/flows.css';
import '../datasets/datasets.css';

type Passage = {n: number; ref: string | null; resource: number | null; text: string; row: string; state: string};
type Run = RunInfo & {grounding: Record<string, Passage[]>};
type Job = {id: number; what: string; state: string; done: number; total: number; error: string; result: any};
type Model = {id: string; label: string; provider: string; model: string; local: boolean; problem: string};
type Setup = {models: Model[]; jobs: Job[]; defaults: {samples: number; passages: number; prompt: string; grounded: boolean}};

const enc = encodeURIComponent;

function go(href: string) {
  return (e: React.MouseEvent) => {
    e.preventDefault();
    navigate(href);
  };
}

export default function TopicRunPage({id}: {id: string}) {
  let res = useApi<{run: Run; jobs: Job[]}>(`/api/topic-data/runs/${enc(id)}`);
  let setup = useApi<Setup>('/api/topic-data');
  let [job, setJob] = useState<number | null>(null);
  useEvents(ev => {
    if (ev?.type === 'topic-data' && String(ev.run) === id) {
      res.reload();
      if (ev.what === 'job' && ev.job?.state && ev.job.state !== 'running') {
        setJob(null);
        if (ev.job.state === 'failed') {
          ToastQueue.negative(`Generating stopped: ${ev.job.error}`, {timeout: 12000});
        } else {
          ToastQueue.positive('The samples are made: look them over in their dataset', {timeout: 8000});
        }
      }
    }
    if (ev?.type === 'dataset' && res.data && ev.dataset === res.data.run.sources.slug) {
      res.reload();
    }
  });
  let r = res.data?.run;
  if (!r) {
    return <div className="fu-page">{res.loading ? <Loading /> : <ErrorNote error={res.error} onRetry={res.reload} />}</div>;
  }
  let [label, tone] = RUN_STATES[r.state] || [r.state, 'info'];
  return (
    <div className="fu-page">
      <div className="fu-head">
        <div>
          <div className="fu-crumbs">
            <a href="/datasets" onClick={go('/datasets')}>Datasets</a><span aria-hidden>›</span>
            <a href="/datasets/topics" onClick={go('/datasets/topics')}>Topics</a><span aria-hidden>›</span>
            <span aria-current="page">Generate</span>
          </div>
          <h1 className="fu-h1">A dataset about {r.topics.map((t, i) => (
            <span key={t.ref}>{i > 0 && ', '}<a href={topicHref(t.ref)} onClick={go(topicHref(t.ref))}>{t.name}</a></span>
          ))}</h1>
          <p className="fu-sub"><span className="fu-status" data-tone={tone}>{label}</span>{r.error ? ` ${r.error}` : ''}</p>
        </div>
      </div>
      <Review r={r} onChanged={res.reload} />
      {setup.data ? <Generate r={r} s={setup.data} job={job} setJob={setJob} reloadModels={setup.reload} />
        : <ErrorNote error={setup.error} onRetry={setup.reload} />}
      {r.dataset && (
        <section className="fu-section" data-attn="medium" aria-label="What was made">
          <h2 className="fu-h2">3. The samples</h2>
          <DatasetLine d={r.dataset} what="Samples" />
          <span className="fu-muted">They wait for you on the dataset’s page (keep or drop each, or open them in OpenRefine or Label Studio too), then freeze and export.
            The dataset shows on {r.topics.length > 1 ? 'every chosen topic’s page' : 'the topic’s page'}.</span>
          <ButtonGroup>
            <Button variant="accent" onPress={() => navigate(`/datasets/${enc(r!.dataset!.slug)}`)}>Look them over</Button>
          </ButtonGroup>
        </section>
      )}
    </div>
  );
}

function Review({r, onChanged}: {r: Run; onChanged: () => void}) {
  let [busy, setBusy] = useState('');
  let total = Object.values(r.grounding).reduce((n, ps) => n + ps.length, 0);
  let leave = async (p: Passage) => {
    setBusy(p.row);
    try {
      await post(`/api/datasets/${enc(r.sources.slug)}/review`, {decisions: [{row: p.row, keep: false, note: 'left out before generating'}]});
      ToastQueue.info('Left out: the models won’t see it (it’s still in the dataset, dropped)', {timeout: 4000});
      onChanged();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    } finally {
      setBusy('');
    }
  };
  return (
    <section className="fu-section" data-attn="high" aria-label="Look over the data">
      <div className="fu-sechead">
        <div>
          <h2 className="fu-h2">1. Look over the data</h2>
          <span className="fu-secdesc">
            What your library says about {r.topics.length > 1 ? 'these topics' : 'this topic'}: the passages the models are grounded in, names and numbers already masked.
            Leave out anything wrong, or open it all in OpenRefine or Label Studio: when you close it there, Fusion brings your changes back here.
          </span>
        </div>
      </div>
      {r.sources.version != null && (
        <RefineBar slug={r.sources.slug} version={r.sources.version} onBack={onChanged} />
      )}
      <DatasetLine d={r.sources} what="All of it" />
      {total === 0 && (
        <p className="fu-muted">Nothing in your library about {r.topics.length > 1 ? 'these topics' : 'this topic'} was found (or every passage was left out).
          You can still generate from the general topic below.</p>
      )}
      {r.topics.map(t => {
        let ps = r.grounding[t.ref] || [];
        return (
          <details key={t.ref} open={r.topics.length <= 3}>
            <summary><b>{t.name}</b> <span className="fu-muted">{plural(ps.length, 'passage')}</span></summary>
            <div className="fu-dslist" style={{marginTop: 8}}>
              {ps.map(p => (
                <div key={p.row} className="fu-card fu-pad" style={{display: 'flex', gap: 12, alignItems: 'flex-start'}}>
                  <span className="fu-muted" style={{minWidth: 28, fontVariantNumeric: 'tabular-nums'}}>{`[${p.n}]`}</span>
                  <div style={{flex: 1, minWidth: 0, whiteSpace: 'pre-wrap'}}>
                    {p.text}
                    {p.ref && <div className="fu-muted fu-mono" style={{fontSize: '.75rem', marginTop: 4}}>{p.ref}</div>}
                  </div>
                  <ActionButton size="S" isQuiet isPending={busy === p.row} onPress={() => leave(p)}><Text>Leave out</Text></ActionButton>
                </div>
              ))}
            </div>
          </details>
        );
      })}
    </section>
  );
}

function Generate({r, s, job, setJob, reloadModels}: {
  r: Run; s: Setup; job: number | null; setJob: (j: number | null) => void; reloadModels: () => void;
}) {
  let usable = s.models.filter(m => !m.problem);
  let last = r.settings;
  let [models, setModels] = useState<string[]>(last?.models?.length ? last.models : usable.slice(0, 1).map(m => m.id));
  let [samples, setSamples] = useState(last?.samples || s.defaults.samples);
  let [grounded, setGrounded] = useState(last ? (last.grounded ? 'yes' : 'no') : 'yes');
  let [prompt, setPrompt] = useState(last?.prompt || s.defaults.prompt);
  let [busy, setBusy] = useState(false);
  let [adding, setAdding] = useState(false);
  let [progress, setProgress] = useState<Job | null>(null);
  useEffect(() => {
    if (job == null) {
      setProgress(null);
      return;
    }
    let t = setInterval(async () => {
      try {
        let j = (await get<Setup>('/api/topic-data')).jobs.find(x => x.id === job) || null;
        setProgress(j);
        if (j && j.state !== 'running') {
          setJob(null);
        }
      } catch {
        // (the next tick asks again)
      }
    }, 1500);
    return () => clearInterval(t);
  }, [job]);
  let topics = r.topics.length;
  let calls = models.length * topics * samples;
  let run = async () => {
    setBusy(true);
    try {
      let out = await post<{job: number}>(`/api/topic-data/runs/${r.id}/generate`, {models, samples, grounded: grounded === 'yes', prompt});
      setJob(out.job);
      ToastQueue.info(`Generating ${plural(calls, 'sample')}: this page follows it`, {timeout: 5000});
    } catch (e: any) {
      ToastQueue.negative(e.message, {timeout: 10000});
    } finally {
      setBusy(false);
    }
  };
  return (
    <section className="fu-section" data-attn="high" aria-label="Generate">
      <div className="fu-sechead">
        <div>
          <h2 className="fu-h2">2. Generate</h2>
          <span className="fu-secdesc">Each model you pick writes question-and-answer samples about each topic. Model calls count in AI spend and keep to your budgets.</span>
        </div>
      </div>
      <form style={{display: 'flex', flexDirection: 'column', gap: 16}} onSubmit={e => { e.preventDefault(); run(); }}>
        <div className="fu-row" style={{gap: 8, alignItems: 'flex-end', flexWrap: 'wrap'}}>
          <CheckboxGroup label="Models" value={models} onChange={setModels} isRequired>
            {s.models.map(m => (
              <Checkbox key={m.id} value={m.id} isDisabled={!!m.problem}>
                {`${m.label}${m.model ? ` (${m.model})` : ''}${m.local ? ', on this computer' : ''}${m.problem ? `: ${m.problem}` : ''}`}
              </Checkbox>
            ))}
          </CheckboxGroup>
          <ActionButton onPress={() => setAdding(true)}><Add /><Text>Add a model</Text></ActionButton>
        </div>
        <NumberField label="Samples about each topic, from each model" value={samples} onChange={v => setSamples(Math.max(1, Math.min(500, v || 1)))}
          minValue={1} maxValue={500} UNSAFE_style={{maxWidth: 320}}
          description={`${plural(calls, 'sample')} in all (${topics} × ${models.length} × ${samples})`} />
        <RadioGroup label="Grounded in" value={grounded} onChange={setGrounded} orientation="horizontal">
          <Radio value="yes">My data (the passages above)</Radio>
          <Radio value="no">The general topic</Radio>
        </RadioGroup>
        <TextArea label="Prompt" value={prompt} onChange={setPrompt} UNSAFE_style={{fontFamily: 'var(--fu-mono, monospace)', minHeight: 180}}
          description="{n}: how many samples a call asks for; {topic}: the topic; {grounding}: the passages and how to use them (or, for the general topic, to use what’s generally known); {passages}: the passages alone. Grounded, a prompt without either gets the passages at its end." />
        {prompt !== s.defaults.prompt && (
          <div><ActionButton isQuiet onPress={() => setPrompt(s.defaults.prompt)}><Text>Back to the usual prompt</Text></ActionButton></div>
        )}
        {progress && progress.state === 'running' && (
          <ProgressBar label="Generating" value={progress.total ? (100 * progress.done) / progress.total : 0}
            valueLabel={progress.total ? `${progress.done} of ${progress.total} calls` : 'starting…'} />
        )}
        <ButtonGroup>
          <Button type="submit" variant="accent" isDisabled={!models.length || job != null} isPending={busy || job != null}>
            <Sparkle /><Text>{r.dataset ? 'Generate more' : 'Generate'}</Text>
          </Button>
        </ButtonGroup>
      </form>
      <DialogContainer onDismiss={() => setAdding(false)}>
        {adding && <AddModel onAdded={id => { reloadModels(); setModels(m => [...m, id]); }} />}
      </DialogContainer>
    </section>
  );
}

const PROVIDERS = ['fusion', 'ollama', 'lmstudio', 'openai', 'openrouter', 'anthropic', 'azure', 'custom'];

/** A model added to Settings › Ask › Models (where every page that picks models finds it). */
function AddModel({onAdded}: {onAdded: (id: string) => void}) {
  let [label, setLabel] = useState('');
  let [provider, setProvider] = useState('ollama');
  let [model, setModel] = useState('');
  let [base, setBase] = useState('');
  let [key, setKey] = useState('');
  let [busy, setBusy] = useState(false);
  return (
    <Dialog>
      {({close}) => (
        <>
          <Heading>Add a model</Heading>
          <Content>
            <form id="add-model" style={{display: 'flex', flexDirection: 'column', gap: 12}} onSubmit={async e => {
              e.preventDefault();
              setBusy(true);
              try {
                let now = await get<any>('/api/ask/settings');
                let settings = now.settings;
                let ids = new Set((settings.models?.endpoints || []).map((x: any) => x.id));
                let base_id = (label || model).toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-|-$/g, '') || 'model';
                let id = base_id;
                for (let i = 2; ids.has(id) || id === 'main'; i++) {
                  id = `${base_id}-${i}`;
                }
                settings.models ??= {};
                settings.models.endpoints = [...(settings.models.endpoints || []), {id, label: label || model, provider, base_url: base, model}];
                await saveAskSettings({settings, secrets: {endpoint_keys: key ? {[id]: key} : {}}});
                ToastQueue.positive(`${label || model} added (Settings › Search and chats › Models)`, {timeout: 4000});
                close();
                onAdded(id);
              } catch (x: any) {
                ToastQueue.negative(x.message, {timeout: 10000});
              } finally {
                setBusy(false);
              }
            }}>
              <Picker label="Provider" value={provider} onChange={k => setProvider(String(k))}>
                {PROVIDERS.map(p => <PickerItem key={p} id={p}>{p}</PickerItem>)}
              </Picker>
              <TextField label="Model" value={model} onChange={setModel} autoFocus isRequired description="Like llama3.2, gpt-4.1-mini, qwen2.5:7b" />
              <TextField label="Name" value={label} onChange={setLabel} description="What it’s called here (the model’s name if empty)" />
              <TextField label="Server address" value={base} onChange={setBase} description="Empty: the provider’s usual" />
              <TextField label="API key" type="password" value={key} onChange={setKey} description="If it needs one: kept in Fusion’s secret store" />
            </form>
          </Content>
          <ButtonGroup>
            <Button variant="secondary" onPress={close}>Cancel</Button>
            <Button variant="accent" type="submit" form="add-model" isPending={busy} isDisabled={!model.trim()}>Add it</Button>
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}
