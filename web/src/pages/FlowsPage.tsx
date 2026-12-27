// Flows (advanced): what Fusion does with what it takes in, step by step. The built-in flow is today's transcription
// (read-only, as the watcher runs it); your own flows are files in Fusion's home. From here: open one on the canvas,
// run it over a scope (with a dry run first), make a copy, turn it on or off, delete it; the runs, live; and the
// engine's settings (flows.json). The canvas itself is FlowEditorPage, a run FlowRunPage.
import {useEffect, useMemo, useRef, useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Content} from '@react-spectrum/s2/Content';
import {Dialog, DialogContainer} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {NumberField} from '@react-spectrum/s2/NumberField';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {Radio, RadioGroup} from '@react-spectrum/s2/RadioGroup';
import {Switch} from '@react-spectrum/s2/Switch';
import {Text} from '@react-spectrum/s2/Text';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import Settings from '@react-spectrum/s2/icons/Settings';
import {ApiError, Collection, post, put, qs, useApi} from '../api';
import {ago, dateTime} from '../format';
import {useEvents} from '../events';
import {navigate, setParams, useLocation} from '../router';
import {ErrorNote, Loading} from '../components/Page';
import {PageHead} from '../ui/fusion';
import {EngineOff, RunMeter, RunPill, took} from '../flows/bits';
import {
  flowIdFrom, flowIdProblem, FlowSettings, flowName, FlowSummary, plainWords, RUN_STATES, RunInfo, scopeWords,
  triggerWords
} from '../flows/model';
import {HooksPanel} from '../flows/Hooks';
import {DashboardTab, EventsTab} from '../flows/Dashboard';
import {CompareTab} from '../flows/Compare';
import {EngineLimitFields, LIMIT_KEYS} from '../flows/EngineLimits';
import '../flows/flows.css';

interface FlowList {
  flows: FlowSummary[];
  runner: boolean;
}

/** Each page's name and what it's for (the sections beside it lead from one to the next). */
const TABS: Record<string, [string, string]> = {
  runs: ['Runs', 'Every time a workflow ran: what it did for each file, and what failed. A step that has done its work for a file never does it again for the same bytes.'],
  dashboard: ['How runs went', 'How many runs finished, failed or are still going, and how long they took.'],
  compare: ['Compare workflows', ''],
  events: ['Events', ''],
  hooks: ['Webhooks', 'Addresses that start a workflow from outside Fusion.'],
};

export default function FlowsPage() {
  let {pathname} = useLocation();
  let tab = pathname.endsWith('/hooks') ? 'hooks'
    : pathname.endsWith('/dashboard') ? 'dashboard' : pathname.endsWith('/compare') ? 'compare' : pathname.endsWith('/events') ? 'events' : 'runs';
  let list = useApi<FlowList>('/api/flows');
  let [engine, setEngine] = useState(false);
  let flows = list.data?.flows || [];
  return (
    <div className="fu-page">
      <PageHead title={TABS[tab][0]} sub={TABS[tab][1] || undefined}
        actions={<Button variant="secondary" onPress={() => setEngine(true)}><Settings /><Text>Engine settings</Text></Button>} />
      {list.data && !list.data.runner && <EngineOff />}
      <ErrorNote error={list.error} onRetry={list.reload} />
      {tab === 'runs' ? <RunsTab flows={flows} /> : tab === 'dashboard' ? <DashboardTab flows={flows} />
        : tab === 'compare' ? <CompareTab flows={flows} /> : tab === 'events' ? <EventsTab /> : <HooksPanel flows={flows} />}
      <DialogContainer onDismiss={() => setEngine(false)}>
        {engine && <EngineDialog />}
      </DialogContainer>
    </div>
  );
}

// --------------------------------------------------------------------------------------------- the runs

export function RunsTab({flows, only}: {flows: FlowSummary[]; only?: string}) {
  let {params} = useLocation();
  let flow = only || params.get('flow') || '';
  let state = params.get('state') || '';
  let res = useApi<{runs: RunInfo[]}>(`/api/flows/runs${qs({flow, state, limit: 200})}`);
  let [runs, setRuns] = useState<RunInfo[] | null>(null);
  let collections = useApi<Collection[]>('/api/collections');
  useEffect(() => setRuns(res.data?.runs || null), [res.data]);
  let timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  useEvents(ev => {
    if (ev?.type !== 'flow.run' && ev?.type !== 'flow.progress') {
      return;
    }
    let known = runs?.some(r => r.id === ev.run);
    if (known) {
      setRuns(rs => (rs || []).map(r => r.id === ev.run ? {...r, counts: ev.counts || r.counts, state: ev.type === 'flow.run' ? ev.state : r.state,
        finished: ev.type === 'flow.run' && !['running', 'paused', 'cancelling'].includes(ev.state) ? ev.at : r.finished} : r));
    } else if (ev.type === 'flow.run' && !timer.current) {
      timer.current = setTimeout(() => {
        timer.current = null;
        res.reload();
      }, 600);
    }
  });
  let nameOf = useMemo(() => {
    let m = new Map(flows.map(f => [f.id, flowName(f)]));
    return (id: string) => m.get(id) || id;
  }, [flows]);
  let collectionName = (id: number | string) => (collections.data || []).find(c => String(c.id) === String(id))?.name || `#${id}`;
  if (res.error?.status === 503) {
    return <EngineOff />;
  }
  return (
    <section className="fu-section" data-attn="high" data-flush aria-label="Runs">
      <div className="fu-itemsbar">
        {!only && (
          <Picker label="Workflow" labelPosition="side" size="S" value={flow || 'all'} onChange={k => setParams({flow: k === 'all' ? null : String(k)})}
            styles={style({width: 280})}>
            {[<PickerItem key="all" id="all">Every workflow</PickerItem>, ...flows.map(f => <PickerItem key={f.id} id={f.id}>{flowName(f)}</PickerItem>)]}
          </Picker>
        )}
        <Picker label="State" labelPosition="side" size="S" value={state || 'all'} onChange={k => setParams({state: k === 'all' ? null : String(k)})}
          styles={style({width: 220})}>
          {[<PickerItem key="all" id="all">Any</PickerItem>, ...RUN_STATES.map(([id, label]) => <PickerItem key={id} id={id}>{label}</PickerItem>)]}
        </Picker>
        <span style={{flex: 1}} />
        <ActionButton size="S" isQuiet onPress={res.reload}>Refresh</ActionButton>
      </div>
      <ErrorNote error={res.error && res.error.status !== 503 ? res.error : null} onRetry={res.reload} />
      {!runs ? <Loading /> : !runs.length ? (
        <div className="fu-empty">
          <h2>{flow || state ? 'No runs like that' : 'No runs yet'}</h2>
          <p>{flow || state ? 'Choose another flow or state above.' : 'Start one with Run… on a flow. Flows that are on also run by themselves as their triggers say.'}</p>
        </div>
      ) : (
        <div className="fu-rscroll">
          <table className="fu-items fu-runtable">
            <colgroup><col style={{width: '26%'}} /><col style={{width: 120}} /><col /><col style={{width: '24%'}} /><col style={{width: 150}} /></colgroup>
            <thead><tr><th>{only ? 'Run' : 'Workflow'}</th><th>State</th><th>Progress</th><th>Started</th><th>Took</th></tr></thead>
            <tbody>
              {runs.map(r => (
                <tr key={r.id} onClick={() => navigate(`/workflows/runs/${encodeURIComponent(r.id)}`)} style={{cursor: 'pointer'}}>
                  <td>
                    <a href={`/workflows/runs/${encodeURIComponent(r.id)}`} onClick={e => {
                      e.preventDefault();
                      e.stopPropagation();
                      navigate(`/workflows/runs/${encodeURIComponent(r.id)}`);
                    }}>{only ? `Run ${r.id.slice(0, 8)}` : nameOf(r.flow)}</a>
                    <div className="fu-why">{`${triggerWords(r.trigger)} · over ${scopeWords(r.scope, collectionName)}`}</div>
                  </td>
                  <td><RunPill state={r.state} /></td>
                  <td><RunMeter counts={r.counts} compact /></td>
                  <td title={dateTime(r.created)}>{ago(r.created)}<div className="fu-why">{`version ${r.flow_version}`}</div></td>
                  <td>{took(r.started, r.finished)}{r.error && <div className="fu-why" style={{color: 'var(--fu-bad)'}}>{plainWords(r.error)}</div>}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </section>
  );
}

// --------------------------------------------------------------------------------------------- a new flow

export function NewFlowDialog({flows}: {flows: FlowSummary[]}) {
  let [name, setName] = useState('');
  let [id, setId] = useState('');
  let [idEdited, setIdEdited] = useState(false);
  let [from, setFrom] = useState<'empty' | 'copy'>('empty');
  let [source, setSource] = useState<string>(flows.find(f => f.builtin)?.id || flows[0]?.id || '');
  let [busy, setBusy] = useState(false);
  let theId = idEdited ? id : flowIdFrom(name);
  let problem = flowIdProblem(theId, flows.map(f => f.id));
  let make = async (close: () => void) => {
    if (problem) {
      return;
    }
    if (from === 'empty') {
      close();
      navigate(`/workflows/${encodeURIComponent(theId)}/edit${qs({new: 1, title: name.trim()})}`);
      return;
    }
    setBusy(true);
    try {
      let r = await post<{flow: {id: string}}>(`/api/flows/${encodeURIComponent(source)}/clone`, {id: theId, title: name.trim()});
      close();
      ToastQueue.positive(`${name.trim()}: made from a copy (off until you turn it on)`, {timeout: 4000});
      navigate(`/workflows/${encodeURIComponent(r.flow.id)}/edit`);
    } catch (e: any) {
      ToastQueue.negative(`It wasn’t made: ${e.message}`);
    } finally {
      setBusy(false);
    }
  };
  return (
    <Dialog size="M">
      {({close}) => (
        <>
          <Heading slot="title">New flow</Heading>
          <Content>
            <form className={style({display: 'flex', flexDirection: 'column', gap: 16})} onSubmit={e => {
              e.preventDefault();
              make(close);
            }}>
              <TextField label="Name" value={name} onChange={setName} autoFocus isRequired />
              <TextField label="Its id" value={theId} onChange={v => {
                setIdEdited(true);
                setId(v);
              }} description={`Its file: flows/${theId || '…'}.json. The id can’t change later.`}
                isInvalid={!!name.trim() && !!problem} errorMessage={problem || undefined} />
              <RadioGroup label="Start with" value={from} onChange={v => setFrom(v as 'empty' | 'copy')}>
                <Radio value="empty">Nothing: add the steps yourself</Radio>
                <Radio value="copy">A copy of a flow</Radio>
              </RadioGroup>
              {from === 'copy' && (
                <Picker label="Copy of" value={source} onChange={k => setSource(String(k))}>
                  {flows.filter(f => !f.broken).map(f => <PickerItem key={f.id} id={f.id}>{flowName(f)}</PickerItem>)}
                </Picker>
              )}
              <button type="submit" hidden />
            </form>
          </Content>
          <ButtonGroup>
            <Button variant="secondary" onPress={close}>Cancel</Button>
            <Button variant="accent" isDisabled={!name.trim() || !!problem} isPending={busy} onPress={() => make(close)}>
              {from === 'empty' ? 'Open the canvas' : 'Make the copy'}
            </Button>
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}

// --------------------------------------------------------------------------------------------- the engine's settings

export function EngineDialog() {
  let res = useApi<{settings: FlowSettings; file: string; running: boolean; note: string}>('/api/flows/settings');
  let [s, setS] = useState<FlowSettings | null>(null);
  let [busy, setBusy] = useState(false);
  useEffect(() => {
    res.data && setS(res.data.settings);
  }, [res.data]);
  let lanes = s?.classes;
  let setLane = (k: string, v: number | null) => s && setS({...s, classes: {...s.classes, [k]: v}});
  let save = async (close: () => void) => {
    if (!s || !res.data) {
      return;
    }
    let changes: Record<string, unknown> = {};
    for (let k of Object.keys(s) as (keyof FlowSettings)[]) {
      if (JSON.stringify(s[k]) !== JSON.stringify(res.data.settings[k])) {
        changes[k as string] = s[k];
      }
    }
    if (!Object.keys(changes).length) {
      close();
      return;
    }
    setBusy(true);
    try {
      await put('/api/flows/settings', changes);
      let live = Object.keys(changes).every(k => (LIMIT_KEYS as string[]).includes(k));
      ToastQueue.positive(live ? 'Saved: the engine took them at once.' : 'Saved. Restart Fusion for the engine to take them (the limits apply at once).', {timeout: 5000});
      close();
    } catch (e: any) {
      ToastQueue.negative(`Not saved: ${e instanceof ApiError ? e.message : String(e)}`);
    } finally {
      setBusy(false);
    }
  };
  return (
    <Dialog size="L">
      {({close}) => (
        <>
          <Heading slot="title">Engine settings</Heading>
          <Content>
            {!s || !lanes ? (res.error ? <ErrorNote error={res.error} onRetry={res.reload} /> : <Loading />) : (
              <div className={style({display: 'flex', flexDirection: 'column', gap: 16})}>
                <span className={style({font: 'body-sm', color: 'neutral-subdued'})}>
                  {`The limits apply at once; the rest when Fusion starts again. They’re kept in ${res.data?.file || 'flows.json'}.`}
                  {res.data?.running ? ' It’s running now.' : ' It isn’t running now.'}
                </span>
                <Switch isSelected={s.enabled} onChange={v => setS({...s, enabled: v})}>The flow engine runs (off: no flow runs, and your flows wait)</Switch>
                <span className={style({font: 'heading-xs'})}>Limits</span>
                <EngineLimitFields s={s} setS={l => setS({...s, ...l})} />
                <span className={style({font: 'heading-xs'})}>Steps at once, and where files go</span>
                <div className={style({display: 'flex', gap: 16, flexWrap: 'wrap'})}>
                  <NumberField label="GPU steps at once" value={lanes.gpu} minValue={0} maxValue={16} onChange={v => setLane('gpu', Number.isNaN(v) ? 1 : v)} styles={style({width: 180})} />
                  <NumberField label="CPU steps at once" value={lanes.cpu ?? NaN} minValue={1} maxValue={256}
                    description="Empty: one per CPU" onChange={v => setLane('cpu', Number.isNaN(v) ? null : v)} styles={style({width: 180})} />
                  <NumberField label="File and network steps at once" value={lanes.io} minValue={1} maxValue={256} onChange={v => setLane('io', Number.isNaN(v) ? 8 : v)} styles={style({width: 240})} />
                  <NumberField label="Recordings handed to the watcher at once" value={lanes.remote?.watcher ?? 64} minValue={1} maxValue={10000}
                    onChange={v => s && setS({...s, classes: {...s.classes, remote: {...(s.classes.remote || {}), watcher: Number.isNaN(v) ? 64 : v}}})} styles={style({width: 300})} />
                </div>
                <Switch isSelected={s.gpu_with_whisper} onChange={v => setS({...s, gpu_with_whisper: v})}>GPU steps run while a transcription runs (off: they wait for it)</Switch>
                <NumberField label="Keep finished items’ rows for (days)" value={s.keep_done_days} minValue={0} maxValue={3650}
                  description="Their numbers stay with the run; failed ones are kept until retried." onChange={v => setS({...s, keep_done_days: Number.isNaN(v) ? 7 : v})} styles={style({width: 300})} />
                <TextField label="Where steps’ files go" value={s.derived_dir} onChange={v => setS({...s, derived_dir: v})} placeholder="derived (in Fusion’s home)" />
                <TextField label="Where made things go" value={s.made_dir} onChange={v => setS({...s, made_dir: v})} placeholder="made (in Fusion’s home)" />
              </div>
            )}
          </Content>
          <ButtonGroup>
            <Button variant="secondary" onPress={close}>Cancel</Button>
            <Button variant="accent" isDisabled={!s} isPending={busy} onPress={() => save(close)}>Save</Button>
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}
