// Datasets › Fine-tune › Chat model and Evals (ADR-041 amended, ADR-081): send a frozen dataset version to a
// fine-tuning plugin (OpenAI's API or any server that speaks it, set up in Settings › Plugins), follow the job, then
// carve a held-out eval set and compare the fine-tuned model with its base on it. Everything here is also
// /api/tune/chat and /api/evals for agents.
import {useEffect, useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {NumberField} from '@react-spectrum/s2/NumberField';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {Switch} from '@react-spectrum/s2/Switch';
import {Text} from '@react-spectrum/s2/Text';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {post, useApi} from '../api';
import {navigate} from '../router';
import {ErrorNote, Loading} from '../components/Page';
import {Confirm, KeyFields, Place, PriceConfirm, useKeys} from './PluginKeys';

type Frozen = {dataset: string; title: string; version: number};
type ChatRun = {name: string; dataset: string; version: number; state: string; message: string; model: string | null;
  base: string; train: number; validation: number; tokens: number; spent: number; plugin: string;
  quote: {max_usd: number | null; estimated: boolean; what: string} | null};
type Chat = {places: Place[]; runs: ChatRun[]};
type EvalSet = {id: string; dataset: string; title: string; version: number; split: string; size: number; rows: number;
  left_out: {in_train: number}; digest: string};
type Side = {model: string; exact: number; f1: number};
type Score = {exact: number; f1: number};
type Report = {by_type?: {type: string; rows: number; base: Score; tuned: Score}[]; key: string; set: string; dataset: string; version: number; rows: number; base: Side; tuned: Side;
  judge: {model: string; tuned_wins: number; base_wins: number; ties: number} | null; better: string; tokens: number; made: number;
  examples?: {id: string; input: string; reference: string; base: string; tuned: string; base_f1: number; tuned_f1: number;
    base_right?: boolean; tuned_right?: boolean;
    judge: {better: string; reason: string} | null}[]};
type Running = {key: string; set: string; state: string; message: string};
type Evals = {sets: EvalSet[]; reports: Report[]; running: Running[]; tuned: {model: string; dataset: string; version: number; name: string}[];
  frozen: Frozen[]};

const KINDS: Record<string, string> = {true_false: 'True or false', single_choice: 'One right choice', multiple_choice: 'Several right choices',
  short_answer: 'Short answer', open: 'Open'};
const pct = (x: number) => `${(x * 100).toFixed(1)}%`;
const usd = (x: number) => x < 0.1 ? `$${x.toFixed(4)}` : `$${x.toFixed(2)}`;
const key = (f: Frozen) => `${f.dataset}@${f.version}`;

export default function ChatTune() {
  let evals = useApi<Evals>('/api/evals');
  let chat = useApi<Chat>('/api/tune/chat');
  let busyRuns = chat.data?.runs.some(r => r.state === 'running') || (evals.data?.running || []).some(r => r.state === 'running');
  useEffect(() => {
    if (!busyRuns) {
      return;
    }
    let t = setInterval(() => { chat.reload(); evals.reload(); }, 4000);
    return () => clearInterval(t);
  }, [busyRuns, chat.reload, evals.reload]);
  if (!evals.data || !chat.data) {
    return evals.loading || chat.loading ? <Loading />
      : <ErrorNote error={evals.error || chat.error} onRetry={() => { evals.reload(); chat.reload(); }} />;
  }
  let reload = () => { evals.reload(); chat.reload(); };
  return (
    <>
      <FineTune e={evals.data} c={chat.data} reload={reload} />
      <EvalsSection e={evals.data} reload={reload} />
    </>
  );
}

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

function FineTune({e, c, reload}: {e: Evals; c: Chat; reload: () => void}) {
  let {busy, act} = useAct(reload);
  let [pick, setPick] = useState<string>(e.frozen[0] ? key(e.frozen[0]) : '');
  let [where, setWhere] = useState<string>(c.places[0]?.where || '');
  let [model, setModel] = useState('');
  let [epochs, setEpochs] = useState<number>(NaN);
  let [quote, setQuote] = useState<string>('');
  let keys = useKeys();
  let [confirm, setConfirm] = useState<Confirm>(null);
  let f = e.frozen.find(x => key(x) === pick);
  let place = c.places.find(p => p.where === where);
  let needsKey = (place?.needs || []).length > 0;
  let body = () => ({dataset: f?.dataset, version: f?.version, where, model: model.trim() || undefined,
    epochs: Number.isFinite(epochs) ? epochs : 'auto'});
  type Q = {quote: {max_usd: number | null; estimated: boolean; what: string} | null; why?: string; train: number; tokens: number};
  let quoteText = (r: Q) => r.quote && r.quote.max_usd != null
    ? `${r.train} examples, about ${r.tokens.toLocaleString()} tokens: ${r.quote.estimated ? 'about ' : ''}${usd(r.quote.max_usd)} (${r.quote.what})`
    : `${r.train} examples; no price (${r.why || 'the plugin gave none'})`;
  // the key saved if it was asked for here, the price asked again, then confirmed before the job starts
  let start = async () => {
    if (!place) {
      return;
    }
    try {
      await keys.save(place);
      let r = await post<Q>('/api/tune/chat/train', {...body(), quote: true});
      setQuote(quoteText(r));
      setConfirm({title: `Fine-tune on ${place.name || place.id}?`, price: `${quoteText(r)}.`,
        go: () => act('train', () => post<ChatRun>('/api/tune/chat/train', {...body(), confirmed: true}),
          r => `Fine-tuning ${r.name}: it uploads ${r.train} examples, and the job costs money until it ends`)});
    } catch (x: any) {
      ToastQueue.negative(x.message, {timeout: 10000});
    } finally {
      reload();
    }
  };
  useEffect(() => {
    setQuote('');
    if (!f || !where || needsKey) {
      return;
    }
    post<{quote: {max_usd: number | null; estimated: boolean; what: string} | null; why?: string; train: number; tokens: number}>(
      '/api/tune/chat/train', {...body(), quote: true})
      .then(r => setQuote(quoteText(r)))
      .catch((x: any) => setQuote(x.message));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [pick, where, model, epochs, needsKey]);
  return (
    <section className="fu-section" data-attn="low" aria-label="Chat model">
      <div className="fu-sechead">
        <div>
          <h2 className="fu-h2">Chat model</h2>
          <span className="fu-secdesc">
            Fine-tune a chat model on a frozen dataset version, through OpenAI's fine-tuning API or any server that
            speaks it. Its train and validation rows are sent; its test rows never are, so the eval below can ask them.
          </span>
        </div>
      </div>
      {c.places.length === 0 ? (
        <div className="fu-secdesc">
          No fine-tuning plugin found. Released builds have it built in; a build from source gets it with{' '}
          <code>make plugins</code> and a restart. Then set its key and server in{' '}
          <Button variant="secondary" size="S" onPress={() => navigate('/settings/plugins')}><Text>Automate › Plugins</Text></Button>
        </div>
      ) : e.frozen.length === 0 ? (
        <div className="fu-secdesc">No frozen dataset version yet: freeze one on the Datasets tab first.</div>
      ) : (
        <>
          <div style={{display: 'flex', gap: 12, flexWrap: 'wrap', alignItems: 'end'}}>
            <Picker label="Dataset version" selectedKey={pick} onSelectionChange={k => setPick(String(k))} styles={style({width: 260})}>
              {e.frozen.map(x => <PickerItem key={key(x)} id={key(x)}>{`${x.title || x.dataset} v${x.version}`}</PickerItem>)}
            </Picker>
            <Picker label="Where" selectedKey={where} onSelectionChange={k => setWhere(String(k))} styles={style({width: 260})}>
              {c.places.map(p => <PickerItem key={p.where} id={p.where}>{p.name || p.id}</PickerItem>)}
            </Picker>
            <TextField label="Base model" value={model} onChange={setModel} placeholder="the plugin's" styles={style({width: 240})} />
            <NumberField label="Epochs" value={epochs} onChange={setEpochs} minValue={1} maxValue={50} styles={style({width: 120})}
              description="Empty: the server picks" />
          </div>
          {place && <KeyFields place={place} keys={keys} />}
          <div className="fu-secdesc" style={{marginBlock: 6}}>{quote || (needsKey ? 'Paste the key to see the price.' : 'asking its price…')}</div>
          <ButtonGroup>
            <Button variant="accent" isPending={busy === 'train'} isDisabled={!f || !where}
              onPress={start}>
              <Text>Fine-tune</Text>
            </Button>
            <Button variant="secondary" onPress={() => navigate('/settings/plugins')}><Text>Plugin settings</Text></Button>
          </ButtonGroup>
          <div className="fu-secdesc" style={{marginBlockStart: 4}}>
            It starts only if the price fits your AI budget (Settings › Costs), where what it cost is counted.
          </div>
          <PriceConfirm confirm={confirm} onClose={() => setConfirm(null)} />
        </>
      )}
      {c.runs.map(r => (
        <div key={r.name} className="fu-card" style={{marginBlockStart: 12}}>
          <div className="fu-sechead">
            <div>
              <b>{r.name}</b> <span className="fu-secdesc">{r.state}{r.message && r.message !== r.state ? `: ${r.message}` : ''}</span>
              <div className="fu-secdesc">
                {r.dataset} v{r.version}, {r.train} train and {r.validation} validation examples on {r.plugin}
                {r.model ? <>; model <code>{r.model}</code></> : ''}
                {r.spent > 0 ? `; cost ${usd(r.spent)}` : r.quote?.max_usd != null ? `; at most ${usd(r.quote.max_usd)}` : ''}.
              </div>
            </div>
            {r.state === 'running' && (
              <Button variant="secondary" isPending={busy === `stop-${r.name}`}
                onPress={() => act(`stop-${r.name}`, () => post(`/api/tune/chat/runs/${encodeURIComponent(r.name)}/stop`), () => `${r.name} stopped`)}>
                <Text>Stop</Text>
              </Button>
            )}
          </div>
        </div>
      ))}
    </section>
  );
}

function EvalsSection({e, reload}: {e: Evals; reload: () => void}) {
  let {busy, act} = useAct(reload);
  let [pick, setPick] = useState<string>(e.frozen[0] ? key(e.frozen[0]) : '');
  let [split, setSplit] = useState('test');
  let [size, setSize] = useState(100);
  let [set, setSet] = useState<string>(e.sets[0]?.id || '');
  let [tuned, setTuned] = useState('');
  let [base, setBase] = useState('');
  let [provider, setProvider] = useState('');
  let [server, setServer] = useState('');
  let [rows, setRows] = useState(50);
  let [judge, setJudge] = useState(false);
  let [open, setOpen] = useState<string>('');
  let f = e.frozen.find(x => key(x) === pick);
  let chosen = e.sets.find(s => s.id === set);
  let forSet = e.tuned.filter(t => !chosen || t.dataset === chosen.dataset);
  return (
    <section className="fu-section" data-attn="low" aria-label="Evals">
      <div className="fu-sechead">
        <div>
          <h2 className="fu-h2">Evals</h2>
          <span className="fu-secdesc">
            Is the fine-tuned model better? Carve a fixed eval set from a frozen version's held-out rows, then ask it
            and its base every question and score both against your answers.
          </span>
        </div>
      </div>
      <h3 className="fu-h3">1. Eval set</h3>
      {e.frozen.length === 0 ? (
        <div className="fu-secdesc">No frozen dataset version yet: freeze one on the Datasets tab first.</div>
      ) : (
        <div style={{display: 'flex', gap: 12, flexWrap: 'wrap', alignItems: 'end'}}>
          <Picker label="Dataset version" selectedKey={pick} onSelectionChange={k => setPick(String(k))} styles={style({width: 260})}>
            {e.frozen.map(x => <PickerItem key={key(x)} id={key(x)}>{`${x.title || x.dataset} v${x.version}`}</PickerItem>)}
          </Picker>
          <Picker label="Held-out rows" selectedKey={split} onSelectionChange={k => setSplit(String(k))} styles={style({width: 160})}>
            <PickerItem id="test">Test</PickerItem>
            <PickerItem id="validation">Validation</PickerItem>
          </Picker>
          <NumberField label="At most" value={size} onChange={v => setSize(Number.isFinite(v) ? v : 100)} minValue={1} maxValue={5000} styles={style({width: 120})} />
          <Button variant="secondary" isPending={busy === 'set'} isDisabled={!f}
            onPress={() => act('set', () => post<EvalSet>('/api/evals/sets', {dataset: f?.dataset, version: f?.version, split, size}),
              r => { setSet(r.id); return `Eval set ${r.id}: ${r.rows} rows${r.left_out.in_train ? ` (${r.left_out.in_train} left out: also in train)` : ''}`; })}>
            <Text>Carve eval set</Text>
          </Button>
        </div>
      )}
      <h3 className="fu-h3">2. Compare</h3>
      {e.sets.length === 0 ? (
        <div className="fu-secdesc">Carve an eval set first.</div>
      ) : (
        <>
          <div style={{display: 'flex', gap: 12, flexWrap: 'wrap', alignItems: 'end'}}>
            <Picker label="Eval set" selectedKey={set} onSelectionChange={k => setSet(String(k))} styles={style({width: 320})}>
              {e.sets.map(s => <PickerItem key={s.id} id={s.id}>{`${s.title || s.dataset} v${s.version} ${s.split}: ${s.rows} rows`}</PickerItem>)}
            </Picker>
            <TextField label="Fine-tuned model" value={tuned} onChange={setTuned} styles={style({width: 260})}
              placeholder={forSet[0]?.model || 'newest fine-tuned from this dataset'}
              description={forSet.length > 1 ? `Others: ${forSet.slice(1, 4).map(t => t.model).join(', ')}` : undefined} />
            <TextField label="Fine-tuned model's provider" value={provider} onChange={setProvider} placeholder="same as the base's"
              description="For example, openai" styles={style({width: 200})} />
            <TextField label="Fine-tuned model's server" value={server} onChange={setServer} placeholder="same as the base's"
              description="For example, your Azure OpenAI v1 address" styles={style({width: 260})} />
            <TextField label="Base model" value={base} onChange={setBase} placeholder="Settings › Models'" styles={style({width: 220})} />
            <NumberField label="Rows" value={rows} onChange={v => setRows(Number.isFinite(v) ? v : 50)} minValue={1} maxValue={5000} styles={style({width: 100})} />
            <Switch isSelected={judge} onChange={setJudge}>Judge with a model</Switch>
          </div>
          <ButtonGroup>
            <Button variant="accent" isPending={busy === 'compare'} isDisabled={!set}
              onPress={() => act('compare', () => post<{key: string; state: string}>('/api/evals/compare',
                {set, tuned_model: tuned.trim() || undefined, tuned_provider: provider.trim() || undefined,
                  tuned_base_url: server.trim() || undefined, model: base.trim() || undefined, max_rows: rows, judge}),
                r => r.state === 'done' ? 'Already compared: the report is below' : 'Comparing: the models are asked every question (it costs model calls)')}>
              <Text>Compare base and fine-tuned</Text>
            </Button>
          </ButtonGroup>
          <div className="fu-secdesc" style={{marginBlockStart: 4}}>
            The base model is asked through Settings › Models; the fine-tuned one too, unless you name its provider and
            server (its key is the provider's, as in Settings › Models). Calls count against your AI budgets.
          </div>
        </>
      )}
      {e.running.map(r => (
        <div key={r.key} className="fu-card" style={{marginBlockStart: 12}}>
          <b>{r.set}</b> <span className="fu-secdesc">{r.state}: {r.message}</span>
        </div>
      ))}
      {e.reports.map(r => (
        <div key={r.key} className="fu-card" style={{marginBlockStart: 12}}>
          <div className="fu-sechead">
            <div>
              <b>{r.dataset} v{r.version}</b>{' '}
              <span className="fu-secdesc">
                {r.rows} questions: {r.better === 'tuned' ? 'the fine-tuned model is better' : r.better === 'base' ? 'the base model is better' : 'no clear difference'}.
              </span>
            </div>
            <Button variant="secondary" onPress={() => setOpen(open === r.key ? '' : r.key)}>
              <Text>{open === r.key ? 'Hide answers' : 'Show answers'}</Text>
            </Button>
          </div>
          <table className="fu-table" style={{maxWidth: 640}}>
            <thead><tr><th>Model</th><th>Right</th><th>Word overlap (F1)</th>{r.judge && <th>Judge's pick</th>}</tr></thead>
            <tbody>
              <tr><td>Base: {r.base.model}</td><td>{pct(r.base.exact)}</td><td>{pct(r.base.f1)}</td>{r.judge && <td>{r.judge.base_wins}</td>}</tr>
              <tr><td>Fine-tuned: {r.tuned.model}</td><td>{pct(r.tuned.exact)}</td><td>{pct(r.tuned.f1)}</td>{r.judge && <td>{r.judge.tuned_wins}</td>}</tr>
            </tbody>
          </table>
          {r.judge && <div className="fu-secdesc">Judge {r.judge.model}: {r.judge.ties} ties.</div>}
          {!!r.by_type?.length && (
            <table className="fu-table" style={{maxWidth: 640}} aria-label="Scores by kind of question">
              <thead><tr><th>Kind of question</th><th>Questions</th><th>Base: right</th><th>Base: F1</th><th>Fine-tuned: right</th><th>Fine-tuned: F1</th></tr></thead>
              <tbody>
                {r.by_type.map(t => (
                  <tr key={t.type}>
                    <td>{KINDS[t.type] || t.type}</td><td>{t.rows}</td><td>{pct(t.base.exact)}</td><td>{pct(t.base.f1)}</td>
                    <td>{pct(t.tuned.exact)}</td><td>{pct(t.tuned.f1)}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          )}
          {open === r.key && <Answers k={r.key} />}
        </div>
      ))}
    </section>
  );
}

function Answers({k}: {k: string}) {
  let r = useApi<Report>(`/api/evals/reports/${k}`);
  if (!r.data) {
    return r.loading ? <Loading /> : <ErrorNote error={r.error} onRetry={r.reload} />;
  }
  return (
    <table className="fu-table">
      <thead><tr><th>Question</th><th>Your answer</th><th>Base</th><th>Fine-tuned</th><th>Judge</th></tr></thead>
      <tbody>
        {(r.data.examples || []).map(x => (
          <tr key={x.id}>
            <td>{x.input}</td><td>{x.reference}</td>
            <td>{x.base} <span className="fu-secdesc">({x.base_right ? 'right, ' : ''}{pct(x.base_f1)})</span></td>
            <td>{x.tuned} <span className="fu-secdesc">({x.tuned_right ? 'right, ' : ''}{pct(x.tuned_f1)})</span></td>
            <td>{x.judge ? x.judge.better : ''}</td>
          </tr>
        ))}
      </tbody>
    </table>
  );
}
