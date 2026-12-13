// Flows (advanced): what Fusion does with what it takes in, step by step. The built-in flow is today's transcription
// (read-only, as the watcher runs it); your own flows are files in Fusion's home. From here: open one on the canvas,
// run it over a scope (with a dry run first), make a copy, turn it on or off, delete it; the runs, live; and the
// engine's settings (flows.json). The canvas itself is FlowEditorPage, a run FlowRunPage.
import {useEffect, useMemo, useRef, useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {ActionMenu} from '@react-spectrum/s2/ActionMenu';
import {AlertDialog} from '@react-spectrum/s2/AlertDialog';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Content} from '@react-spectrum/s2/Content';
import {Dialog, DialogContainer} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {MenuItem} from '@react-spectrum/s2/Menu';
import {NumberField} from '@react-spectrum/s2/NumberField';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {Radio, RadioGroup} from '@react-spectrum/s2/RadioGroup';
import {Switch} from '@react-spectrum/s2/Switch';
import {Text} from '@react-spectrum/s2/Text';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import Add from '@react-spectrum/s2/icons/Add';
import Copy from '@react-spectrum/s2/icons/Copy';
import Delete from '@react-spectrum/s2/icons/Delete';
import Lock from '@react-spectrum/s2/icons/Lock';
import Play from '@react-spectrum/s2/icons/Play';
import Prototyping from '@react-spectrum/s2/icons/Prototyping';
import Settings from '@react-spectrum/s2/icons/Settings';
import {ApiError, Collection, del, patch, post, put, qs, useApi} from '../api';
import {ago, dateTime, plural} from '../format';
import {useEvents} from '../events';
import {navigate, setParams, useLocation} from '../router';
import {ErrorNote, Loading} from '../components/Page';
import {PageHead} from '../ui/fusion';
import {EngineOff, RunMeter, RunPill, took} from '../flows/bits';
import {
  flowIdFrom, flowIdProblem, FlowSettings, flowName, FlowSummary, Live, plainWords, RUN_STATES, RunInfo, scopeWords, startsWords,
  takesWords, triggerWords
} from '../flows/model';
import {RunDialog} from '../flows/RunDialog';
import {SpendBadge} from '../flows/Spend';
import {HooksPanel} from '../flows/Hooks';
import {DashboardTab, EventsTab} from '../flows/Dashboard';
import {CompareTab} from '../flows/Compare';
import {EngineLimitFields, LIMIT_KEYS} from '../flows/EngineLimits';
import '../flows/flows.css';

interface FlowList {
  flows: FlowSummary[];
  runner: boolean;
}

const TABS: [string, string][] = [['flows', 'Workflows'], ['runs', 'Runs'], ['dashboard', 'Dashboard'], ['compare', 'Compare'], ['events', 'Events'], ['hooks', 'Webhooks']];

export default function FlowsPage() {
  let {pathname, params} = useLocation();
  let tab = pathname.endsWith('/runs') || params.get('tab') === 'runs' ? 'runs' : pathname.endsWith('/hooks') ? 'hooks'
    : pathname.endsWith('/dashboard') ? 'dashboard' : pathname.endsWith('/compare') ? 'compare' : pathname.endsWith('/events') ? 'events' : 'flows';
  let list = useApi<FlowList>('/api/flows');
  let [making, setMaking] = useState(false);
  // (?engine opens Engine settings: the System page's Workflow engine links here)
  let [engine, setEngine] = useState(() => new URLSearchParams(window.location.search).has('engine'));
  let flows = list.data?.flows || [];
  return (
    <div className="fu-page">
      <PageHead title="Workflows"
        sub="What Fusion does with what it takes in, step by step. Transcription is built in: make a copy to change it, or start a flow of your own. A step that has done its work for a file never does it again for the same bytes."
        tabs={TABS} tab={tab} onTab={k => navigate(k === 'flows' ? '/workflows' : `/workflows/${k}`)}
        actions={<>
          <Button variant="secondary" onPress={() => setEngine(true)}><Settings /><Text>Engine settings</Text></Button>
          <Button variant="accent" onPress={() => setMaking(true)}><Add /><Text>New workflow</Text></Button>
        </>} />
      {list.data && !list.data.runner && <EngineOff />}
      <ErrorNote error={list.error} onRetry={list.reload} />
      {tab === 'flows' ? <FlowsTab list={list.data} loading={list.loading} reload={list.reload} />
        : tab === 'runs' ? <RunsTab flows={flows} /> : tab === 'dashboard' ? <DashboardTab flows={flows} />
        : tab === 'compare' ? <CompareTab flows={flows} /> : tab === 'events' ? <EventsTab /> : <HooksPanel flows={flows} />}
      <DialogContainer onDismiss={() => setMaking(false)}>
        {making && <NewFlowDialog flows={flows} />}
      </DialogContainer>
      <DialogContainer onDismiss={() => setEngine(false)}>
        {engine && <EngineDialog />}
      </DialogContainer>
    </div>
  );
}

// --------------------------------------------------------------------------------------------- the flows

function FlowsTab({list, loading, reload}: {list: FlowList | undefined; loading: boolean; reload: () => void}) {
  // (a flow's last run, kept current as runs start and end)
  let timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  useEvents(ev => {
    if (ev?.type === 'flow.run' && !timer.current) {
      timer.current = setTimeout(() => {
        timer.current = null;
        reload();
      }, 800);
    }
  });
  useEffect(() => () => {
    timer.current && clearTimeout(timer.current);
  }, []);
  if (!list) {
    return loading ? <Loading /> : null;
  }
  let builtin = list.flows.filter(f => f.builtin);
  let own = list.flows.filter(f => !f.builtin);
  return (
    <>
      <section className="fu-section" data-attn="low" aria-label="Built in">
        <div className="fu-flows">{builtin.map(f => <FlowCard key={f.id} f={f} runner={list.runner} onChanged={reload} />)}</div>
      </section>
      <section className="fu-section" data-attn="low" aria-label="Your flows">
        <div className="fu-sechead"><div><h2 className="fu-h2">Your flows</h2>
          <span className="fu-secdesc">Each is a file in Fusion’s home (flows/), every earlier version kept. A flow that’s on runs by itself as its triggers say; any flow runs by hand.</span></div></div>
        <div className="fu-flows">
          {own.map(f => <FlowCard key={f.id} f={f} runner={list.runner} onChanged={reload} />)}
          {!own.length && (
            <div className="fu-card fu-pad" style={{alignItems: 'flex-start'}}>
              <b>None yet</b>
              <span className="fu-muted">Make a copy of Transcription to change how recordings are handled, or start a new flow: probe every file, look at what
                arrived, send what’s done somewhere.</span>
            </div>
          )}
        </div>
      </section>
    </>
  );
}

function liveChips(live: Live | undefined) {
  if (!live) {
    return null;
  }
  if (!live.watching) {
    return [<span key="w" className="fu-status">The watcher isn’t running</span>];
  }
  let w = live.nodes?.watched_folders || {};
  let t = live.nodes?.transcribe || {};
  let out = [<span key="w" className="fu-status" data-tone={live.paused ? 'warn' : 'good'}>{live.paused ? 'Watching (paused)' : 'Watching'}</span>];
  out.push(<span key="f" className="fu-status">{plural(Number(w.folders || 0), 'folder')}</span>);
  if (Number(t.queued || 0)) {
    out.push(<span key="q" className="fu-status" data-tone="info">{`${Number(t.queued).toLocaleString()} queued`}</span>);
  }
  if (t.running) {
    out.push(<span key="r" className="fu-status" data-tone="info">Transcribing now</span>);
  }
  return out;
}

function FlowCard({f, runner, onChanged}: {f: FlowSummary; runner: boolean; onChanged: () => void}) {
  let [running, setRunning] = useState(false);
  let [deleting, setDeleting] = useState(false);
  let open = `/workflows/${encodeURIComponent(f.id)}`;
  let name = flowName(f);
  let copy = async () => {
    try {
      let r = await post<{flow: {id: string}}>(`/api/flows/${encodeURIComponent(f.id)}/clone`, {title: `${name} (copy)`});
      ToastQueue.positive(`Made a copy: ${r.flow.id} (off until you turn it on)`, {timeout: 4000});
      navigate(`/workflows/${encodeURIComponent(r.flow.id)}/edit`);
    } catch (e: any) {
      ToastQueue.negative(`The copy wasn’t made: ${e.message}`);
    }
  };
  let turn = async (on: boolean) => {
    try {
      await patch(`/api/flows/${encodeURIComponent(f.id)}`, {enabled: on});
      ToastQueue.positive(on ? `${name} is on: it runs by itself as its triggers say` : `${name} is off: it runs only when you start it`, {timeout: 3500});
      onChanged();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    }
  };
  let broken = !!f.broken || f.problems.length > 0;
  let last = f.last_run;
  return (
    <div className="fu-card fu-flowrow" data-off={f.enabled === false && !f.builtin ? '' : undefined}>
      <div className="fu-flowicon" data-builtin={f.builtin || undefined} aria-hidden>{f.builtin ? <Lock /> : <Prototyping />}</div>
      <div style={{minWidth: 0}}>
        <div className="fu-flowname">
          <a href={open} onClick={e => {
            if (e.button === 0 && !e.metaKey && !e.ctrlKey) {
              e.preventDefault();
              navigate(open);
            }
          }}>{name}</a>
          {f.builtin && <span className="fu-status" data-tone="info">Built in · read-only</span>}
          {!f.builtin && <span className="fu-status" data-tone={f.enabled ? 'good' : undefined}>{f.enabled ? 'On' : 'Off'}</span>}
          {f.version != null && <span className="fu-mono">{`${f.id} · version ${f.version}`}</span>}
          <SpendBadge flow={f.id} />
        </div>
        <div className="fu-flowmeta">
          {f.nodes != null && <span>{`${plural(f.nodes, 'step')}, ${plural(f.edges || 0, 'connection')}`}</span>}
          {f.runs_by === 'watcher' ? <span>The watcher runs it by itself</span> : <span>{startsWords(f.triggers)}</span>}
          {f.takes !== undefined || f.nodes != null ? <span>{takesWords(f.takes)}</span> : null}
          {last && (
            <span>
              {'Last run '}
              <a className="fu-link" style={{fontSize: 'inherit'}} href={`/workflows/runs/${encodeURIComponent(last.id)}`} onClick={e => {
                e.preventDefault();
                navigate(`/workflows/runs/${encodeURIComponent(last.id)}`);
              }}>{ago(last.created)}</a>
              {`: ${({running: 'running', paused: 'paused', cancelling: 'stopping', done: 'done', cancelled: 'cancelled', failed: 'failed'} as Record<string, string>)[last.state] || last.state}`}
            </span>
          )}
        </div>
        {f.live && <div className="fu-flowlive">{liveChips(f.live)}</div>}
        {broken && (
          <div className="fu-flowbad">
            {f.broken ? `Its file doesn’t read: ${f.problems.map(p => p.message).join('; ')}. Fix it in ${f.path || 'the file'}, or open it and save it again.`
              : `${plural(f.problems.length, 'problem')}: ${f.problems[0].message}. Open it to fix ${f.problems.length > 1 ? 'them' : 'it'}.`}
          </div>
        )}
      </div>
      <div className="fu-flowacts">
        <Button variant="secondary" size="S" onPress={() => navigate(open)}>Open</Button>
        {!f.broken && (
          <Button variant="secondary" size="S" isDisabled={!runner || broken} onPress={() => setRunning(true)}><Play /><Text>Run…</Text></Button>
        )}
        {(f.builtin || !f.broken) && <Button variant="secondary" size="S" onPress={copy}><Copy /><Text>Make a copy</Text></Button>}
        {!f.builtin && (
          <ActionMenu isQuiet aria-label={`More for ${name}`} align="end" onAction={k => {
            if (k === 'on' || k === 'off') {
              turn(k === 'on');
            } else if (k === 'delete') {
              setDeleting(true);
            }
          }}>
            {[
              ...(!f.broken ? [<MenuItem key={f.enabled ? 'off' : 'on'} id={f.enabled ? 'off' : 'on'}>{f.enabled ? 'Turn off' : 'Turn on'}</MenuItem>] : []),
              <MenuItem key="delete" id="delete"><Delete /><Text>Delete…</Text></MenuItem>
            ]}
          </ActionMenu>
        )}
      </div>
      <DialogContainer onDismiss={() => setRunning(false)}>
        {running && <RunDialog flow={f.id} name={name} builtin={f.builtin} />}
      </DialogContainer>
      <DialogContainer onDismiss={() => setDeleting(false)}>
        {deleting && (
          <AlertDialog variant="destructive" title={`Delete ${name}?`} primaryActionLabel="Delete" cancelLabel="Keep it"
            onPrimaryAction={async () => {
              try {
                await del(`/api/flows/${encodeURIComponent(f.id)}`);
                ToastQueue.positive(`${name} deleted (its file is kept in the flows’ history)`, {timeout: 4000});
                onChanged();
              } catch (e: any) {
                ToastQueue.negative(e.message);
              }
            }}>
            It stops running and its file moves into the history (flows/.history/{f.id}/), so nothing is lost. Its runs stay listed.
          </AlertDialog>
        )}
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

function NewFlowDialog({flows}: {flows: FlowSummary[]}) {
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

function EngineDialog() {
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
