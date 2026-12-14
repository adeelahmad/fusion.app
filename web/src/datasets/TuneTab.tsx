// Datasets › Fine-tune (ADR-034): teach search by meaning what "similar" means to you. You answer pairs in Label
// Studio (Fusion's own, in a sandbox, or one you run); Fusion pulls the answers, trains an adapter on this computer,
// shows how it does on answers it never saw, and switches search to it only when you pick it.
import {useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Text} from '@react-spectrum/s2/Text';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {del, post, put, useApi} from '../api';
import {useEvents} from '../events';
import {ErrorNote, Loading, Notice} from '../components/Page';
import SpeechTune from './SpeechTune';
import {RunOnPicker} from '../components/RunOn';
import ChatTune from './ChatTune';

type Side = {pairs: {auc: number; accuracy: number; pairs: number}; retrieval: {recall_at_1: number; recall_at_5: number; mrr: number; queries: number; candidates: number}};
type Adapter = {name: string; base: string; dim: number; created: number; answers: {train: number; test: number; graph: number}; report: {before: Side; after: Side; better: boolean}};
type Status = {
  model: string;
  problem: string;
  adapter: string | null;
  answers: {pairs: number; waiting: number; similar: number; not_similar: number; skipped: number; graph: number};
  least: {each: number; held_out: number};
  adapters: Adapter[];
};
type Hub = {token_set: boolean; user: string};
type Studio = {mode: 'sandbox' | 'address'; url: string; can_run: boolean; run_on?: string; state: string; message: string; login: {email: string; password: string} | null; token_set: boolean};

const pct = (x: number) => `${Math.round(x * 100)}%`;

export default function TuneTab() {
  let status = useApi<Status>('/api/tune');
  let studio = useApi<Studio>('/api/tune/labelstudio');
  useEvents(ev => {
    if (ev?.type === 'tune') {
      status.reload();
    }
  });
  if (!status.data || !studio.data) {
    return status.loading || studio.loading ? <Loading /> : <ErrorNote error={status.error || studio.error} onRetry={() => { status.reload(); studio.reload(); }} />;
  }
  let s = status.data;
  return (
    <>
      <ErrorNote error={status.error} onRetry={status.reload} />
      {s.problem && <Notice>{s.problem}</Notice>}
      <Answers s={s} studio={studio.data} reload={() => { status.reload(); studio.reload(); }} />
      <Train s={s} reload={status.reload} />
      {s.adapters.length > 0 && <Adapters s={s} reload={status.reload} />}
      <SpeechTune />
      <ChatTune />
    </>
  );
}

function Answers({s, studio, reload}: {s: Status; studio: Studio; reload: () => void}) {
  let [busy, setBusy] = useState('');
  let [url, setUrl] = useState(studio.mode === 'address' ? studio.url : '');
  let [token, setToken] = useState('');
  let [yours, setYours] = useState(studio.mode === 'address' || !studio.can_run);
  let a = s.answers;
  let run = async (what: string, f: () => Promise<any>, ok?: (r: any) => string) => {
    setBusy(what);
    try {
      let r = await f();
      if (ok) {
        ToastQueue.positive(ok(r), {timeout: 5000});
      }
      reload();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    } finally {
      setBusy('');
    }
  };
  let sync = () => run('sync', () => post('/api/tune/labelstudio/sync', {n: 20}),
    r => `${r.synced.pulled} new answers in; ${r.synced.pushed} pairs sent to Label Studio`);
  let ready = studio.url && (studio.mode === 'address' ? studio.token_set : studio.state === 'running');
  return (
    <section className="fu-section" data-attn="high" aria-label="Your answers">
      <div className="fu-sechead">
        <div>
          <h2 className="fu-h2">Your answers</h2>
          <span className="fu-secdesc">
            Fusion picks pairs from your recordings (or a passage and a topic) and you say whether they’re about the same thing:
            1 similar, 2 not similar, in Label Studio. It asks first about the pairs it’s least sure of.
          </span>
        </div>
      </div>
      <p className="fu-muted">
        {a.similar} similar, {a.not_similar} not similar, {a.skipped} skipped; {a.waiting} waiting for you; {a.graph} free answers from the graph.
      </p>
      {!yours && (
        <>
          <p className="fu-muted">
            {studio.state === 'running' ? <>Label Studio is running at <a href={studio.url} target="_blank" rel="noreferrer">{studio.url}</a>.</>
              : studio.state === 'starting' ? studio.message
              : studio.state === 'failed' ? `Label Studio didn’t start: ${studio.message}`
              : 'Label Studio runs in a sandbox on this computer, with no way out to the internet. The first start downloads it (about 1.5 GB).'}
          </p>
          {studio.can_run && (
            <RunOnPicker value={studio.run_on} description="A node's Label Studio opens here at the same address; it moves the next time it starts."
              onChange={on => run('run_on', () => put('/api/tune/labelstudio', {mode: 'sandbox', run_on: on}), () => 'Saved')} />
          )}
          {studio.login && studio.state === 'running' && (
            <p className="fu-muted">Sign in with <code>{studio.login.email}</code> and <code>{studio.login.password}</code> (only on this computer).</p>
          )}
        </>
      )}
      {yours && (
        <form className="fu-row" onSubmit={e => { e.preventDefault(); run('save', () => put('/api/tune/labelstudio', {url, token}), () => 'Label Studio saved'); }}>
          <TextField label="Label Studio’s address" value={url} onChange={setUrl} autoFocus={!url} description="One you run, for example http://localhost:8080" />
          <TextField label="Its access token" value={token} onChange={setToken} type="password"
            description={studio.token_set ? 'Saved; type a new one to change it' : 'Account & Settings › Legacy token'} />
          <Button type="submit" variant="secondary" isPending={busy === 'save'} isDisabled={!url || !token}>Save</Button>
        </form>
      )}
      <ButtonGroup>
        {!yours && studio.state !== 'running' && (
          <Button variant="accent" isPending={busy === 'start' || studio.state === 'starting'}
            onPress={() => run('start', () => post('/api/tune/labelstudio/start'), () => 'Starting Label Studio: this page says when it’s ready')}>
            <Text>Start Label Studio</Text>
          </Button>
        )}
        {ready && (
          <>
            <Button variant="accent" isPending={busy === 'sync'} onPress={sync}><Text>Get answers, send more pairs</Text></Button>
            <Button variant="secondary" onPress={() => window.open(studio.url, '_blank', 'noreferrer')}><Text>Open Label Studio</Text></Button>
          </>
        )}
        {!yours && studio.state === 'running' && (
          <Button variant="secondary" isPending={busy === 'stop'} onPress={() => run('stop', () => post('/api/tune/labelstudio/stop'))}><Text>Stop it</Text></Button>
        )}
        {studio.can_run && (
          <Button variant="secondary" onPress={() => {
            if (yours) {
              run('mode', () => put('/api/tune/labelstudio', {mode: 'sandbox'}));
            }
            setYours(!yours);
          }}>
            <Text>{yours ? 'Use Fusion’s own Label Studio' : 'Use one I run'}</Text>
          </Button>
        )}
      </ButtonGroup>
    </section>
  );
}

function Train({s, reload}: {s: Status; reload: () => void}) {
  let [busy, setBusy] = useState(false);
  let [last, setLast] = useState<Adapter | null>(null);
  let train = async () => {
    setBusy(true);
    try {
      let r = await post<{adapter: Adapter}>('/api/tune/train', {});
      setLast(r.adapter);
      reload();
    } catch (e: any) {
      ToastQueue.negative(e.message, {timeout: 8000});
    } finally {
      setBusy(false);
    }
  };
  return (
    <section className="fu-section" data-attn="low" aria-label="Train">
      <div className="fu-sechead">
        <div>
          <h2 className="fu-h2">Train</h2>
          <span className="fu-secdesc">
            An adapter for {s.model || 'the embedding model'}, made on this computer in seconds. A fifth of your answers are kept aside
            to judge it. Search doesn’t change until you choose it below.
          </span>
        </div>
      </div>
      <ButtonGroup>
        <Button variant="accent" isPending={busy} onPress={train}><Text>Train an adapter</Text></Button>
      </ButtonGroup>
      {last && <Report a={last} />}
    </section>
  );
}

function Report({a}: {a: Adapter}) {
  let {before, after} = a.report;
  let row = (label: string, f: (x: Side) => string) => (
    <tr><td>{label}</td><td>{f(before)}</td><td>{f(after)}</td></tr>
  );
  return (
    <table className="fu-table" style={{maxWidth: 520}}>
      <thead><tr><th>On {after.retrieval.queries} answers it never saw</th><th>Before</th><th>After</th></tr></thead>
      <tbody>
        {row('Found first', x => pct(x.retrieval.recall_at_1))}
        {row('Found in the top 5', x => pct(x.retrieval.recall_at_5))}
        {row('Mean reciprocal rank', x => x.retrieval.mrr.toFixed(3))}
        {row('Similar pairs scored above the rest (AUC)', x => x.pairs.auc.toFixed(3))}
        {row('Right with the best line', x => pct(x.pairs.accuracy))}
      </tbody>
    </table>
  );
}

function Adapters({s, reload}: {s: Status; reload: () => void}) {
  let [busy, setBusy] = useState('');
  let hub = useApi<Hub>('/api/tune/hub');
  let [token, setToken] = useState('');
  let [hubOpen, setHubOpen] = useState(false);
  let publish = async (name: string) => {
    if (!hub.data?.token_set) {
      setHubOpen(true);
      return;
    }
    setBusy(`pub-${name}`);
    try {
      let r = await post<{repo: string; url: string}>(`/api/tune/adapters/${encodeURIComponent(name)}/publish`, {});
      ToastQueue.positive(`${name} is on Hugging Face, private, at ${r.repo}`, {timeout: 8000});
    } catch (e: any) {
      ToastQueue.negative(e.message, {timeout: 8000});
    } finally {
      setBusy('');
    }
  };
  let act = async (what: string, f: () => Promise<any>, ok: string) => {
    setBusy(what);
    try {
      await f();
      ToastQueue.positive(ok, {timeout: 5000});
      reload();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    } finally {
      setBusy('');
    }
  };
  return (
    <section className="fu-section" data-attn="low" aria-label="Adapters">
      <div className="fu-sechead">
        <div>
          <h2 className="fu-h2">Adapters</h2>
          <span className="fu-secdesc">Search by meaning, Ask and collections use {s.adapter ? <b>{s.adapter}</b> : 'the model as it is'}.</span>
        </div>
        {s.adapter && (
          <Button variant="secondary" isPending={busy === 'none'}
            onPress={() => act('none', () => post('/api/tune/adapters/none/use'), 'Search uses the model as it is again')}>
            <Text>Use the model as it is</Text>
          </Button>
        )}
      </div>
      {hubOpen && (
        <form className="fu-row" onSubmit={e => {
          e.preventDefault();
          act('hub', () => put('/api/tune/hub', {token}), 'Hugging Face token saved: press Publish again').then(() => { hub.reload(); setHubOpen(false); setToken(''); });
        }}>
          <TextField label="Hugging Face write token" value={token} onChange={setToken} type="password" autoFocus
            description="huggingface.co › Settings › Access Tokens. Kept on this computer; adapters are published private." />
          <Button type="submit" variant="secondary" isPending={busy === 'hub'} isDisabled={!token}>Save</Button>
        </form>
      )}
      {s.adapters.map(a => (
        <div key={a.name} className="fu-card" style={{marginBlockEnd: 12}}>
          <div className="fu-sechead">
            <div>
              <b>{a.name}</b>{a.name === s.adapter && ' (in use)'}
              <span className="fu-secdesc"> {a.answers.train} answers to learn from, {a.answers.test} kept aside; {a.report.better ? 'better' : 'not better'} on those.</span>
            </div>
            <ButtonGroup>
              {a.name !== s.adapter && (
                <Button variant="accent" isPending={busy === a.name}
                  onPress={() => act(a.name, () => post(`/api/tune/adapters/${encodeURIComponent(a.name)}/use`), `Search uses ${a.name} now`)}>
                  <Text>Use it</Text>
                </Button>
              )}
              <Button variant="secondary" isPending={busy === `pub-${a.name}`} onPress={() => publish(a.name)}>
                <Text>Publish to Hugging Face</Text>
              </Button>
              <Button variant="secondary" isPending={busy === `del-${a.name}`}
                onPress={() => act(`del-${a.name}`, () => del(`/api/tune/adapters/${encodeURIComponent(a.name)}`), `${a.name} deleted`)}>
                <Text>Delete</Text>
              </Button>
            </ButtonGroup>
          </div>
          <Report a={a} />
        </div>
      ))}
    </section>
  );
}
