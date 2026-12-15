// Datasets › Fine-tune › Speech (ADR-038): teach whisper the words you corrected. Fusion cuts a clip for every line you
// fixed (by hand or with the chat), trains a LoRA adapter on your own whisper model (in a VM on this computer, or on
// a GPU computer from a folder it writes, or on a rented GPU through a compute plugin such as RunPod or AWS SageMaker,
// ADR-041), merges it into a copy of the model, and shows the word error rate
// before and after on recordings it never trained on. Transcription switches to it only when you pick it. Passages
// picked in Search (their words checked here) join the corrected lines (PickedPassages).
import {useEffect, useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Text} from '@react-spectrum/s2/Text';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {del, post, useApi} from '../api';
import {useEvents} from '../events';
import {ErrorNote, Loading, Notice} from '../components/Page';
import {RunOnPicker} from '../components/RunOn';
import {Passage, PickedList} from './PickedPassages';
import {Confirm, KeyFields, Place, PriceConfirm, useKeys} from './PluginKeys';

type Score = {wer: number; cer: number; drift: number; lines: number; failed: number};
type Model = {
  name: string;
  base: string;
  created: number;
  better: boolean;
  before: Score;
  after: Score;
  data: Record<'train' | 'validation' | 'test', {corrected: number; picked?: number; as_heard: number; seconds: number}>;
  lora: {rank: number; targets: string};
  examples: {text: string; before: string; after: string}[];
};
type Cost = {usd_per_hour: number | null; max_hours: number | null; max_usd: number | null; estimated: boolean; what: string | null; spent: number};
type Quote = {usd_per_hour: number; max_hours: number; max_usd: number | null; estimated: boolean; what: string};
type Run = {name: string; state: string; message: string; folder: string; cost?: Cost | null; progress: {phase?: string; step?: number; of?: number; loss?: number; val_loss?: number; done?: number}[]};
type Status = {
  base: {file: string; processor_repo: string} | null;
  problem: string;
  corrected: number;
  picked?: number;
  recordings: number;
  least: {train: number; test: number};
  can_run: boolean;
  places?: Place[];
  runs: Run[];
  models: Model[];
  in_use: string | null;
};

const pct = (x: number) => `${(x * 100).toFixed(1)}%`;
const usd = (x: number) => x < 0.1 ? `$${x.toFixed(4)}` : `$${x.toFixed(2)}`;

/** What a plugin's run costs: "about $0.69 an hour, at most $2.76 (4 h)". */
function priceText(q: {usd_per_hour: number | null; max_hours: number | null; max_usd: number | null; estimated: boolean}) {
  if (q.usd_per_hour == null) {
    return '';
  }
  let most = q.max_usd != null && q.max_hours != null ? `, at most ${usd(q.max_usd)} (${q.max_hours} h)` : '';
  return `${q.estimated ? 'about ' : ''}${usd(q.usd_per_hour)} an hour${most}`;
}
const fileName = (p: string) => p.split(/[\\/]/).pop() || p;

function progressText(r: Run) {
  let p = r.progress[r.progress.length - 1];
  if (!p) {
    return r.message;
  }
  if (p.phase === 'training') {
    return `training: step ${p.step} of ${p.of}, loss ${p.loss?.toFixed(3)}`;
  }
  if (p.phase === 'encoding') {
    return `hearing the clips once: ${p.done} of ${p.of}`;
  }
  return r.message || p.phase || '';
}

export default function SpeechTune() {
  let status = useApi<Status>('/api/tune/speech');
  let [on, setOn] = useState('');
  let picked = useApi<{passages: Passage[]}>('/api/tune/speech/picked');
  let [busy, setBusy] = useState('');
  // each compute plugin's price, asked once (nothing is made): shown under its button
  let [quotes, setQuotes] = useState<Record<string, Quote | string>>({});
  let keys = useKeys();
  let [confirm, setConfirm] = useState<Confirm>(null);
  // asked only of the plugins whose keys are set: the others answer after their key is pasted and Train pressed
  let placeKeys = (status.data?.places || []).filter(p => !(p.needs || []).length).map(p => p.where).join(',');
  useEffect(() => {
    for (let w of placeKeys ? placeKeys.split(',') : []) {
      post<{quote: Quote}>('/api/tune/speech/train', {where: w, quote: true})
        .then(r => setQuotes(q => ({...q, [w]: r.quote})))
        .catch((e: any) => setQuotes(q => ({...q, [w]: e.message})));
    }
  }, [placeKeys]);
  useEvents(ev => {
    if (ev?.type === 'tune') {
      status.reload();
      if (ev.what === 'speech-picked') {
        picked.reload();
      }
    }
  });
  let running = status.data?.runs.some(r => r.state === 'running');
  useEffect(() => {
    if (!running) {
      return;
    }
    let t = setInterval(status.reload, 3000);
    return () => clearInterval(t);
  }, [running, status.reload]);
  if (!status.data) {
    return status.loading ? <Loading /> : <ErrorNote error={status.error} onRetry={status.reload} />;
  }
  let s = status.data;
  let need = s.least.train + s.least.test;
  // lines the owner vouched for: corrected on the recording pages, or picked in Search
  let checked = s.corrected + (s.picked || 0);
  let act = async (what: string, f: () => Promise<any>, ok?: (r: any) => string) => {
    setBusy(what);
    try {
      let r = await f();
      if (ok) {
        ToastQueue.positive(ok(r), {timeout: 8000});
      }
      status.reload();
    } catch (e: any) {
      ToastQueue.negative(e.message, {timeout: 10000});
    } finally {
      setBusy('');
    }
  };
  let train = (where: string, label = '') => act(where, () => post<{run: Run}>('/api/tune/speech/train', {where, ...(where === 'sandbox' ? {run_on: on} : {}), ...(where.startsWith('plugin:') ? {confirmed: true} : {})}),
    r => where === 'bundle' ? `The folder is ready: ${r.run.folder} (its README says what to do)`
      : where === 'sandbox' ? `Training ${r.run.name} in a VM on this computer`
      : `Training ${r.run.name} on ${label}: it uploads your clips there, and the GPU costs money until it ends${r.run.cost?.max_usd != null ? ` (at most ${usd(r.run.cost.max_usd)})` : ''}`);
  // a rented GPU: the key saved if it was asked for here, the price asked, then confirmed before the run starts
  let trainOn = async (p: Place) => {
    let label = p.name || p.id;
    setBusy(p.where);
    try {
      await keys.save(p);
      let q = (await post<{quote: Quote}>('/api/tune/speech/train', {where: p.where, quote: true})).quote;
      setQuotes(qs => ({...qs, [p.where]: q}));
      setConfirm({title: `Train on ${label}?`, price: `${q.what}: ${priceText(q)}.`, go: () => train(p.where, label)});
    } catch (e: any) {
      ToastQueue.negative(e.message, {timeout: 10000});
    } finally {
      setBusy('');
      status.reload();
    }
  };
  return (
    <section className="fu-section" data-attn="low" aria-label="Speech">
      <div className="fu-sechead">
        <div>
          <h2 className="fu-h2">Speech</h2>
          <span className="fu-secdesc">
            Teach whisper the words you corrected. {s.corrected} corrected lines and {s.picked || 0} picked passages in{' '}
            {s.recordings} recordings so far{checked < need ? ` (at least ${need} to start)` : ''}. Transcription uses{' '}
            {s.in_use ? <b>{s.in_use}</b> : <b>{s.base ? fileName(s.base.file) : 'your whisper model'}</b>}.
          </span>
        </div>
        {s.in_use && (
          <Button variant="secondary" isPending={busy === 'none'}
            onPress={() => act('none', () => post('/api/tune/speech/models/none/use'), () => 'Transcription uses your model as it was again')}>
            <Text>Go back to {s.base ? fileName(s.base.file) : 'the model as it was'}</Text>
          </Button>
        )}
      </div>
      {s.problem && <Notice>{s.problem}</Notice>}
      {s.can_run && <RunOnPicker label="Train in a VM on" value={on} onChange={setOn} />}
      <ButtonGroup>
        {s.can_run && (
          <Button variant="accent" isPending={busy === 'sandbox'} isDisabled={!s.base || checked < need || running} onPress={() => train('sandbox')}>
            <Text>{on.startsWith('node:') ? 'Train on that node' : 'Train in a VM'}</Text>
          </Button>
        )}
        {(s.places || []).map(p => (
          <Button key={p.where} variant="secondary" isPending={busy === p.where} isDisabled={!s.base || checked < need || running}
            onPress={() => trainOn(p)}>
            <Text>Train on {p.name || p.id}</Text>
          </Button>
        ))}
        <Button variant={s.can_run ? 'secondary' : 'accent'} isPending={busy === 'bundle'} isDisabled={!s.base || checked < need} onPress={() => train('bundle')}>
          <Text>Make a folder for a GPU computer</Text>
        </Button>
      </ButtonGroup>
      {(s.places || []).length > 0 && (
        <div className="fu-secdesc" style={{marginBlockStart: 4}}>
          {(s.places || []).map(p => {
            let q = quotes[p.where];
            let text = (p.needs || []).length && !q ? 'paste its key below to see the price'
              : !q ? 'asking its price…' : typeof q === 'string' ? `no price (${q})` : `${q.what}: ${priceText(q)}`;
            return <div key={p.where}>{p.name || p.id}: {text}<KeyFields place={p} keys={keys} /></div>;
          })}
          <div>A run stops itself after its hours, and starts only if that fits your AI budget (Settings › AI spend). What it cost is counted there.</div>
        </div>
      )}
      <PriceConfirm confirm={confirm} onClose={() => setConfirm(null)} />
      <div style={{marginBlockStart: 16}}>
        <h3 className="fu-h3">Passages you picked ({picked.data?.passages.length ?? 0})</h3>
        <span className="fu-secdesc">Each is a line's audio and the words whisper should hear in it. Change any it got wrong.</span>
        {picked.data ? <PickedList passages={picked.data.passages} onChanged={() => {
          picked.reload();
          status.reload();
        }} /> : <ErrorNote error={picked.error} onRetry={picked.reload} />}
      </div>
      {s.runs.filter(r => r.state !== 'imported').map(r => (
        <div key={r.name} className="fu-card" style={{marginBlockStart: 12}}>
          <div className="fu-sechead">
            <div>
              <b>{r.name}</b> <span className="fu-secdesc">{r.state}{r.state === 'running' || r.state === 'failed' ? `: ${progressText(r)}` : ''}</span>
              {r.cost && r.cost.usd_per_hour != null && (
                <div className="fu-secdesc">
                  {r.cost.what ? `${r.cost.what}, ` : ''}{priceText(r.cost)}. {r.state === 'running' ? 'So far' : 'Cost'}: {r.cost.estimated || r.state === 'running' ? 'about ' : ''}{usd(r.cost.spent)}.
                </div>
              )}
              {r.state === 'prepared' && <div className="fu-secdesc">Folder: {r.folder}. Train it there (README.txt), copy its out/ folder back, then import.</div>}
            </div>
            <ButtonGroup>
              {r.state === 'running' && (
                <Button variant="secondary" isPending={busy === `stop-${r.name}`} onPress={() => act(`stop-${r.name}`, () => post(`/api/tune/speech/runs/${encodeURIComponent(r.name)}/stop`))}>
                  <Text>Stop</Text>
                </Button>
              )}
              {r.state !== 'running' && (
                <Button variant="accent" isPending={busy === `imp-${r.name}`}
                  onPress={() => act(`imp-${r.name}`, () => post(`/api/tune/speech/runs/${encodeURIComponent(r.name)}/import`), () => `${r.name} is ready: see its numbers below`)}>
                  <Text>Import</Text>
                </Button>
              )}
              <Button variant="secondary" isPending={busy === `del-${r.name}`}
                onPress={() => act(`del-${r.name}`, () => del(`/api/tune/speech/models/${encodeURIComponent(r.name)}`), () => `${r.name} deleted`)}>
                <Text>Delete</Text>
              </Button>
            </ButtonGroup>
          </div>
        </div>
      ))}
      {s.models.map(m => (
        <div key={m.name} className="fu-card" style={{marginBlockStart: 12}}>
          <div className="fu-sechead">
            <div>
              <b>{m.name}</b>{m.name === s.in_use && ' (in use)'}
              <span className="fu-secdesc"> learnt from {m.data.train.corrected + (m.data.train.picked || 0)} corrected or picked lines; judged on {m.data.test.corrected + (m.data.test.picked || 0)} from recordings it never saw: {m.better ? 'better' : 'not better'}.</span>
            </div>
            <ButtonGroup>
              {m.name !== s.in_use && (
                <Button variant="accent" isPending={busy === m.name}
                  onPress={() => act(m.name, () => post(`/api/tune/speech/models/${encodeURIComponent(m.name)}/use`), () => `New transcriptions use ${m.name}`)}>
                  <Text>Use it</Text>
                </Button>
              )}
              <Button variant="secondary" isPending={busy === `pub-${m.name}`}
                onPress={() => act(`pub-${m.name}`, () => post<{repo: string}>(`/api/tune/speech/models/${encodeURIComponent(m.name)}/publish`, {}), r => `${m.name}'s adapter is on Hugging Face, private, at ${r.repo}`)}>
                <Text>Publish to Hugging Face</Text>
              </Button>
              <Button variant="secondary" isPending={busy === `del-${m.name}`}
                onPress={() => act(`del-${m.name}`, () => del(`/api/tune/speech/models/${encodeURIComponent(m.name)}`), () => `${m.name} deleted`)}>
                <Text>Delete</Text>
              </Button>
            </ButtonGroup>
          </div>
          <table className="fu-table" style={{maxWidth: 560}}>
            <thead><tr><th>On {m.after.lines} lines it never saw</th><th>Before</th><th>After</th></tr></thead>
            <tbody>
              <tr><td>Words wrong on corrected and picked lines (WER)</td><td>{pct(m.before.wer)}</td><td>{pct(m.after.wer)}</td></tr>
              <tr><td>Characters wrong (CER)</td><td>{pct(m.before.cer)}</td><td>{pct(m.after.cer)}</td></tr>
              <tr><td>Changed on lines that were right</td><td>{pct(m.before.drift)}</td><td>{pct(m.after.drift)}</td></tr>
            </tbody>
          </table>
          {m.examples.length > 0 && (
            <details>
              <summary>What changed ({m.examples.length} lines)</summary>
              <table className="fu-table">
                <thead><tr><th>Your words</th><th>Before</th><th>After</th></tr></thead>
                <tbody>{m.examples.map((e, i) => <tr key={i}><td>{e.text}</td><td>{e.before}</td><td>{e.after}</td></tr>)}</tbody>
              </table>
            </details>
          )}
        </div>
      ))}
    </section>
  );
}
