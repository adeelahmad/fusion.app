// One run of a flow (advanced): how far it is (live, from /api/events), the flow as the run started drawn with each
// step's counts, its items (keyset pages, by state and step) with why each stopped, and what happened. Pause, resume,
// cancel and retry the run (retry: every item that failed, was cancelled, waits to try again or is blocked; or the
// ones chosen); approve or reject the items a review step holds for you.
import {useCallback, useEffect, useMemo, useRef, useState} from 'react';
import {ReactFlowProvider, useNodesState} from '@xyflow/react';
import {AlertDialog} from '@react-spectrum/s2/AlertDialog';
import {Button} from '@react-spectrum/s2/Button';
import {Content} from '@react-spectrum/s2/Content';
import {DialogContainer} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {InlineAlert} from '@react-spectrum/s2/InlineAlert';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {Text} from '@react-spectrum/s2/Text';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import Pause from '@react-spectrum/s2/icons/Pause';
import Play from '@react-spectrum/s2/icons/Play';
import Refresh from '@react-spectrum/s2/icons/Refresh';
import StopProcessing from '@react-spectrum/s2/icons/StopProcessing';
import {ApiError, Collection, get, post, qs, useApi} from '../api';
import {ago, dateTime, plural, timeOfDay} from '../format';
import {useEvents} from '../events';
import {navigate, setParams, useLocation} from '../router';
import {ErrorNote, Loading} from '../components/Page';
import {FlowCanvas, StepNode, toCanvas, WireEdge} from '../flows/FlowCanvas';
import {RunTrace} from '../flows/RunTrace';
import {Timeline} from '../flows/Timeline';
import {InspectDialog, itemTook, StepsTable} from '../flows/StepInspect';
import {EngineOff, ItemPill, RunMeter, RunPill, took} from '../flows/bits';
import {
  downServer, failureWords, FlowDef, flowName, ITEM_STATES, itemState, ItemInfo, loadSteps, loadTypes, plainWords, retryable, runActive,
  RunInfo, runState, scopeWords, serverWords, StepSpec, StepStats, stepTitle, tally, triggerWords, Types
} from '../flows/model';
import {RunSpend} from '../flows/Spend';
import '../flows/flows.css';

const PAGE = 50;

export default function FlowRunPage({run}: {run: string}) {
  return (
    <ReactFlowProvider>
      <RunView key={run} run={run} />
    </ReactFlowProvider>
  );
}

interface Named {
  name: string;
  media?: number;
}

const resourceNames = new Map<number, Named | null>();

/** The names of resources (and the recording each is, to link to), asked for a few at a time and kept. */
function useNames(ids: number[]) {
  let [, bump] = useState(0);
  let key = ids.join(',');
  useEffect(() => {
    let want = [...new Set(ids)].filter(id => !resourceNames.has(id)).slice(0, 300);
    if (!want.length) {
      return;
    }
    want.forEach(id => resourceNames.set(id, null));
    let alive = true;
    (async () => {
      for (let i = 0; i < want.length; i += 8) {
        await Promise.all(want.slice(i, i + 8).map(async id => {
          try {
            let r = await get<any>(`/api/resources/x${id}`);
            resourceNames.set(id, {name: r.title || r.name || `Resource x${id}`, media: r.media_id ?? undefined});
          } catch {
            resourceNames.set(id, {name: `Resource x${id}`});
          }
        }));
        alive && bump(t => t + 1);
      }
    })();
    return () => {
      alive = false;
    };
  }, [key]);
  return resourceNames;
}

function RunView({run}: {run: string}) {
  let {params} = useLocation();
  let state = params.get('state') || '';
  let step = params.get('step') || '';
  let traced = Number(params.get('trace') || 0) || null;
  let [tick, setTick] = useState(0);
  let res = useApi<{run: RunInfo; flow: FlowDef | null}>(`/api/flows/runs/${encodeURIComponent(run)}`);
  let collections = useApi<Collection[]>('/api/collections');
  let [info, setInfo] = useState<RunInfo | null>(null);
  let [steps, setSteps] = useState<StepSpec[] | null>(null);
  let [types, setTypes] = useState<Types | null>(null);
  let [nodes, setNodes, onNodesChange] = useNodesState<StepNode>([]);
  let [edges, setEdges] = useState<WireEdge[]>([]);
  let [items, setItems] = useState<ItemInfo[] | null>(null);
  let [next, setNext] = useState<number | null>(null);
  let [itemsError, setItemsError] = useState<ApiError | null>(null);
  let [chosen, setChosen] = useState<Set<number>>(new Set());
  let [busy, setBusy] = useState('');
  let [cancelling, setCancelling] = useState(false);
  let [events, setEvents] = useState<{seq: number; at: number; data: any}[]>([]);
  let [stats, setStats] = useState<StepStats[] | null>(null);
  let [inspecting, setInspecting] = useState<number | null>(null);

  useEffect(() => {
    res.data && setInfo(res.data.run);
  }, [res.data]);
  useEffect(() => {
    loadSteps().then(setSteps, () => setSteps([]));
    loadTypes().then(setTypes, () => setTypes(null));
  }, []);
  let def = res.data?.flow || null;
  let specs = useMemo(() => new Map((steps || []).map(s => [s.kind, s])), [steps]);
  let drawn = useRef(false);
  useEffect(() => {
    if (drawn.current || !def || !steps) {
      return;
    }
    drawn.current = true;
    let c = toCanvas(def, specs);
    setNodes(c.nodes);
    setEdges(c.edges);
  }, [def, steps]);
  let names = useMemo(() => {
    let out: Record<string, string> = {};
    for (let n of def?.nodes || []) {
      out[n.id] = stepTitle(specs.get(n.step), n);
    }
    return out;
  }, [def, specs]);

  // ------------------------------------------------------------------------------------- the items
  let loadedCount = useRef(0);
  loadedCount.current = items?.length || 0;
  let fetchItems = useCallback(async (more?: number | null) => {
    try {
      let limit = more ? PAGE : Math.min(1000, Math.max(PAGE, loadedCount.current));
      let r = await get<{items: ItemInfo[]; next: number | null}>(
        `/api/flows/runs/${encodeURIComponent(run)}/items${qs({state: state || null, node: step || null, after: more || null, limit})}`);
      setItems(cur => (more ? [...(cur || []), ...r.items] : r.items));
      setNext(r.next);
      setItemsError(null);
    } catch (e: any) {
      setItemsError(e instanceof ApiError ? e : new ApiError(String(e), 0));
    }
  }, [run, state, step]);
  useEffect(() => {
    setItems(null);
    loadedCount.current = 0;
    setChosen(new Set());
    fetchItems();
  }, [fetchItems]);
  let fetchEvents = useCallback(async () => {
    try {
      let r = await get<{events: {seq: number; at: number; data: any}[]}>(`/api/flows/runs/${encodeURIComponent(run)}/events${qs({limit: 500})}`);
      setEvents(r.events || []);
    } catch {
      // (kept as they were)
    }
  }, [run]);
  useEffect(() => {
    fetchEvents();
  }, [fetchEvents]);
  let fetchStats = useCallback(async () => {
    try {
      setStats((await get<{steps: StepStats[]}>(`/api/flows/runs/${encodeURIComponent(run)}/steps`)).steps || []);
    } catch {
      // (kept as they were)
    }
  }, [run]);
  useEffect(() => {
    fetchStats();
  }, [fetchStats]);

  // live: the engine's events for this run; a look now and then besides (events can be dropped)
  let pending = useRef<ReturnType<typeof setTimeout> | null>(null);
  let refreshSoon = useCallback(() => {
    if (pending.current) {
      return;
    }
    pending.current = setTimeout(() => {
      pending.current = null;
      fetchItems();
      fetchEvents();
      fetchStats();
      setTick(t => t + 1);
    }, 900);
  }, [fetchItems, fetchEvents, fetchStats]);
  useEvents(ev => {
    if (ev?.run !== run) {
      return;
    }
    if (ev.type === 'flow.run') {
      setInfo(i => (i ? {...i, state: ev.state, counts: ev.counts || i.counts, finished: runActive(ev.state) ? null : ev.at, updated: ev.at} : i));
      refreshSoon();
    } else if (ev.type === 'flow.progress') {
      setInfo(i => (i ? {...i, counts: ev.counts || i.counts, updated: ev.at} : i));
      refreshSoon();
    } else if (ev.type === 'flow.item') {
      refreshSoon();
    }
  });
  let active = info ? runActive(info.state) : false;
  useEffect(() => {
    if (!active) {
      return;
    }
    let t = setInterval(() => {
      if (document.visibilityState === 'visible') {
        res.reload();
        fetchItems();
        fetchStats();
      }
    }, 8000);
    return () => clearInterval(t);
  }, [active, fetchItems, fetchStats]);
  useEffect(() => () => {
    pending.current && clearTimeout(pending.current);
  }, []);

  let named = useNames((items || []).map(i => i.resource));
  // servers that aren't answering, which items shown here wait for (they go on by themselves)
  let downs = useMemo(() => [...new Set((items || []).map(i => downServer(i)).filter((s): s is string => !!s))].map(serverWords),
    [items]);

  // ------------------------------------------------------------------------------------- acting
  let act = async (what: 'pause' | 'resume' | 'cancel' | 'retry', body?: unknown) => {
    setBusy(what);
    try {
      let r = await post<{run?: RunInfo; retried?: number}>(`/api/flows/runs/${encodeURIComponent(run)}/${what}`, body || {});
      r.run && setInfo(r.run);
      ToastQueue.positive(what === 'pause' ? 'Pausing: running steps stop within seconds, nothing new starts'
        : what === 'resume' ? 'Going on' : what === 'cancel' ? 'Cancelling: waiting items are cancelled, running ones stop'
        : r.retried ? `${plural(r.retried, 'item')} to try again` : 'Nothing to try again', {timeout: 3500});
      setChosen(new Set());
      fetchItems();
      fetchEvents();
    } catch (e: any) {
      ToastQueue.negative(e?.status === 409 ? `${e.message}. Refresh to see where it is.` : e?.message || String(e), {timeout: 6000});
      res.reload();
    } finally {
      setBusy('');
    }
  };
  let approve = async (item: ItemInfo, ok: boolean) => {
    setBusy(`approve${item.id}`);
    try {
      await post(`/api/flows/runs/${encodeURIComponent(run)}/items/${item.id}/approve`, {ok});
      ToastQueue.positive(ok ? `Approved: item ${item.id} goes on` : `Rejected: item ${item.id} is cancelled`, {timeout: 3000});
      fetchItems();
      res.reload();
    } catch (e: any) {
      ToastQueue.negative(e?.status === 409 ? `${e.message}. It may have been answered already: refresh.` : e?.message || String(e), {timeout: 6000});
      fetchItems();
    } finally {
      setBusy('');
    }
  };

  // ------------------------------------------------------------------------------------- the page
  if (res.error) {
    return (
      <div className="fu-page">
        <Crumbs flow={null} />
        {res.error.status === 503 ? <EngineOff /> : res.error.status === 404 ? (
          <div className="fu-empty"><h2>No run by that id</h2><p>Runs are listed on Automate › Runs.</p>
            <Button variant="secondary" onPress={() => navigate('/workflows/runs')}>See the runs</Button></div>
        ) : <ErrorNote error={res.error} onRetry={res.reload} />}
      </div>
    );
  }
  if (!info) {
    return <Loading />;
  }
  let t = tally(info.counts);
  let again = retryable(t);
  let waiting = t.states.waiting || 0;
  let flowLabel = def ? flowName(def) : info.flow;
  let collectionName = (id: number | string) => (collections.data || []).find(c => String(c.id) === String(id))?.name || `#${id}`;
  let canPause = info.state === 'running';
  let canResume = info.state === 'paused';
  let canCancel = info.state === 'running' || info.state === 'paused';
  let canRetry = again > 0 && info.state !== 'cancelling';
  let choosable = (it: ItemInfo) => ['failed', 'cancelled', 'retry', 'blocked'].includes(it.state);
  let shown = items || [];
  // the resource traced: the one asked for, else the first that failed, else the first
  let trace = traced ?? (shown.find(i => i.state === 'failed') || shown[0])?.resource ?? null;
  return (
    <div className="fu-page" data-width="full">
      <div className="fu-head">
        <div>
          <Crumbs flow={def ? {id: info.flow, name: flowLabel} : {id: info.flow, name: info.flow}} />
          <h1 className="fu-h1" style={{display: 'flex', alignItems: 'center', gap: 12, flexWrap: 'wrap'}}>
            {`Run of ${flowLabel}`}<RunPill state={info.state} />
          </h1>
          <p className="fu-sub">
            {[`${triggerWords(info.trigger)}, ${ago(info.created)}`, `over ${scopeWords(info.scope, collectionName)}`, `version ${info.flow_version} of the flow`,
              info.finished ? `took ${took(info.started, info.finished)}` : info.started ? `going for ${took(info.started, null)}` : ''].filter(Boolean).join(' · ')}
          </p>
        </div>
        <div className="fu-secactions">
          {canResume
            ? <Button variant="accent" aria-label="Resume this run" isPending={busy === 'resume'} onPress={() => act('resume')}><Play /><Text>Resume</Text></Button>
            : <Button variant="secondary" aria-label="Pause this run" isDisabled={!canPause} isPending={busy === 'pause'} onPress={() => act('pause')}><Pause /><Text>Pause</Text></Button>}
          <Button variant="secondary" isDisabled={!canCancel} isPending={busy === 'cancel'} onPress={() => setCancelling(true)}><StopProcessing /><Text>Cancel run</Text></Button>
          <Button variant="secondary" isDisabled={!canRetry} isPending={busy === 'retry'} onPress={() => act('retry')}>
            <Refresh /><Text>{again ? `Retry (${again.toLocaleString()})` : 'Retry'}</Text>
          </Button>
          <Button variant="secondary" onPress={() => navigate(`/workflows/${encodeURIComponent(info!.flow)}`)}>Open the workflow</Button>
        </div>
      </div>
      {info.error && (
        <InlineAlert variant="negative"><Heading>The run stopped</Heading><Content>{`${plainWords(info.error)}. Open the flow to see what changed, then run it again.`}</Content></InlineAlert>
      )}
      {waiting > 0 && (
        <div className="fu-waitnote" role="status">
          <span><b>{`${plural(waiting, 'item')} waiting for you.`}</b> A review step holds them until you approve (it goes on) or reject (it’s cancelled).</span>
          {state !== 'waiting' && <Button size="S" variant="secondary" onPress={() => setParams({state: 'waiting'})}>Show them</Button>}
        </div>
      )}
      {downs.map(w => (
        <div className="fu-waitnote" role="status" key={w.name}>
          <span><b>{`Waiting for ${w.name} to answer.`}</b>{` It isn’t running, or can’t be reached: start it${w.where ? ` or check it in ${w.where}` : ''}. `
            + 'The items waiting for it go on by themselves once it answers.'}</span>
        </div>
      ))}
      <section className="fu-section" data-attn="high" aria-label="Progress">
        <div className="fu-sechead"><div><h2 className="fu-h2">Progress</h2>
          <span className="fu-secdesc">{active ? 'Live. Select a step to see its items.' : 'Select a step to see its items.'}</span></div></div>
        <RunMeter counts={info.counts} />
        <div className="fu-statechips" role="group" aria-label="Items by state">
          {ITEM_STATES.filter(([k]) => (t.states[k] || 0) > 0).map(([k, label]) => (
            <button key={k} type="button" className="fu-pill" aria-pressed={state === k} onClick={() => setParams({state: state === k ? null : k})}>
              {label}<b>{(t.states[k] || 0).toLocaleString()}</b>
            </button>
          ))}
        </div>
        {def ? (
          <div className="fu-runcanvas">
            <FlowCanvas nodes={nodes} edges={edges} label={`The flow as this run started it: ${flowLabel}`} fitKey={run}
              info={{types, readOnly: true, counts: info.counts, active: step || null, clickable: true}}
              onNodesChange={onNodesChange} onNodeClick={nid => setParams({step: step === nid ? null : nid})} onPaneClick={() => step && setParams({step: null})} />
          </div>
        ) : <span className="fu-muted">The flow as it started isn’t kept for this run.</span>}
      </section>
      <RunSpend run={run} />
      <section className="fu-section" data-attn="medium" data-flush aria-label="Steps">
        <div className="fu-sechead"><div><h2 className="fu-h2">Steps</h2>
          <span className="fu-secdesc">Each step’s items taken together: how many, how many tries, how long each took, the latest error. Select a step to list its items; open an error to inspect it.</span></div></div>
        {!stats ? <Loading /> : <StepsTable stats={stats} names={names} active={step}
          onStep={nid => setParams({step: step === nid ? null : nid})} onInspect={setInspecting} />}
      </section>
      {def && trace != null && (
        <section className="fu-section" data-attn="medium" aria-label="One resource's path">
          <div className="fu-sechead"><div><h2 className="fu-h2">One resource’s path</h2>
            <span className="fu-secdesc">{`${named.get(trace)?.name || `x${trace}`} through each step: select a step to see what it was given and put out, `
              + 'or to replay from it. Trace another from its item below.'}</span></div></div>
          <RunTrace run={run} def={def} names={names} resource={trace} resourceName={named.get(trace)?.name || `Resource x${trace}`} tick={tick}
            onReplayed={() => {
              res.reload();
              fetchItems();
              fetchEvents();
            }} />
        </section>
      )}
      <section className="fu-section" data-attn="medium" aria-label="Timeline">
        <div className="fu-sechead"><div><h2 className="fu-h2">Timeline</h2>
          <span className="fu-secdesc">{trace != null ? `Every try of every step for ${named.get(trace)?.name || `x${trace}`}, from the trigger to the end, with its log.`
            : 'Every try of every step in this run (the latest 2,000), from the trigger to the end, with their logs. Trace one resource from its item below to see only its path.'}</span></div></div>
        <Timeline run={run} resource={trace} tick={tick} />
      </section>
      <section className="fu-section" data-attn="medium" data-flush aria-label="Items">
        <div className="fu-sechead"><div><h2 className="fu-h2">Items</h2>
          <span className="fu-secdesc">One for each step and resource (a long one in parts). Done before: the same work was done already for the same bytes.</span></div></div>
        <div className="fu-itemsbar">
          <Picker label="State" labelPosition="side" size="S" value={state || 'all'} onChange={k => setParams({state: k === 'all' ? null : String(k)})}
            styles={style({width: 260})}>
            {[<PickerItem key="all" id="all">Any</PickerItem>, ...ITEM_STATES.map(([k, l]) => <PickerItem key={k} id={k}>{`${l}${t.states[k] ? ` (${t.states[k].toLocaleString()})` : ''}`}</PickerItem>)]}
          </Picker>
          <Picker label="Step" labelPosition="side" size="S" value={step || 'all'} onChange={k => setParams({step: k === 'all' ? null : String(k)})}
            styles={style({width: 280})}>
            {[<PickerItem key="all" id="all">Every step</PickerItem>, ...Object.entries(names).map(([k, l]) => <PickerItem key={k} id={k}>{l}</PickerItem>)]}
          </Picker>
          <span style={{flex: 1}} />
          {chosen.size > 0 && (
            <>
              <span className="fu-muted">{`${plural(chosen.size, 'item')} chosen`}</span>
              <Button size="S" variant="accent" isPending={busy === 'retry'} onPress={() => act('retry', {ids: [...chosen]})}>Retry them</Button>
              <Button size="S" variant="secondary" onPress={() => setChosen(new Set())}>Clear</Button>
            </>
          )}
          <Button size="S" variant="secondary" onPress={() => {
            res.reload();
            fetchItems();
            fetchEvents();
          }}><Refresh /><Text>Refresh</Text></Button>
        </div>
        <ErrorNote error={itemsError} onRetry={() => fetchItems()} />
        {!items ? <Loading /> : !shown.length ? (
          <div className="fu-empty"><h2>{state || step ? 'No items like that' : 'No items yet'}</h2>
            <p>{state || step ? 'Choose another state or step.' : active ? 'Items are made as the run reaches each resource and step.' : 'This run made no items: its flow took none of what it ran over.'}</p></div>
        ) : (
          <div className="fu-rscroll">
            <table className="fu-items" aria-label="Items">
              <colgroup><col style={{width: 44}} /><col style={{width: 76}} /><col style={{width: '17%'}} /><col style={{width: '24%'}} /><col />
                <col style={{width: 60}} /><col style={{width: 104}} /><col style={{width: 196}} /></colgroup>
              <thead><tr>
                <th><span className="fu-mono" aria-label="Choose">✓</span></th><th>Item</th><th>Step</th><th>Resource</th><th>State, and why</th><th>Tries</th><th>Changed, took</th><th><span className="fu-sr-only">Actions</span></th>
              </tr></thead>
              <tbody>
                {shown.map(it => {
                  let r = named.get(it.resource);
                  let canChoose = choosable(it);
                  return (
                    <tr key={it.id} data-state={it.state} data-selected={chosen.has(it.id) || undefined} data-item={it.id}>
                      <td>{canChoose && (
                        <input type="checkbox" aria-label={`Choose item ${it.id}`} checked={chosen.has(it.id)} style={{width: 18, height: 18, accentColor: 'var(--fu-accent)'}}
                          onChange={e => {
                            let n = new Set(chosen);
                            e.target.checked ? n.add(it.id) : n.delete(it.id);
                            setChosen(n);
                          }} />
                      )}</td>
                      <td><span className="fu-mono">{`#${it.id}`}</span>{it.shard && <div className="fu-why">{`part ${it.shard}`}</div>}</td>
                      <td>{names[it.node] || it.node}</td>
                      <td>{r?.media != null
                        ? <a href={`/file/${r.media}`} onClick={e => {
                          if (e.button === 0 && !e.metaKey && !e.ctrlKey) {
                            e.preventDefault();
                            navigate(`/file/${r!.media}`);
                          }
                        }}>{r.name}</a>
                        : <a href={`/resource/x${it.resource}`} onClick={e => {
                          if (e.button === 0 && !e.metaKey && !e.ctrlKey) {
                            e.preventDefault();
                            navigate(`/resource/x${it.resource}`);
                          }
                        }}>{r?.name || `x${it.resource}`}</a>}</td>
                      <td>
                        <ItemPill state={it.state} waitingFor={!!downServer(it)} />
                        {it.state === 'running' && it.progress != null && it.progress > 0 && it.progress < 1 && <div className="fu-why">{`${Math.round(it.progress * 100)}%`}</div>}
                        {failureWords(it) && <div className="fu-why">{plainWords(failureWords(it))}</div>}
                      </td>
                      <td>{it.attempt}{it.crashes ? <div className="fu-why">{`${it.crashes} crash${it.crashes > 1 ? 'es' : ''}`}</div> : null}</td>
                      <td title={dateTime(it.updated)}>{ago(it.updated)}{itemTook(it) && <div className="fu-why">{itemTook(it)}</div>}</td>
                      <td>
                        <div className="fu-rowacts">
                          {it.state === 'waiting' && (
                            <>
                              <Button size="S" variant="accent" isPending={busy === `approve${it.id}`} onPress={() => approve(it, true)} aria-label={`Approve item ${it.id}`}>Approve</Button>
                              <Button size="S" variant="secondary" isDisabled={busy === `approve${it.id}`} onPress={() => approve(it, false)} aria-label={`Reject item ${it.id}`}>Reject</Button>
                            </>
                          )}
                          <Button size="S" variant="secondary" aria-label={`Inspect item ${it.id}`} onPress={() => setInspecting(it.id)}>Inspect</Button>
                          {!it.shard && (
                            <Button size="S" variant="secondary" fillStyle="outline" aria-label={`Trace resource x${it.resource}`}
                              onPress={() => setParams({trace: String(it.resource)})}>Trace</Button>
                          )}
                          {canChoose && info!.state !== 'cancelling' && (
                            <Button size="S" variant="secondary" onPress={() => act('retry', {ids: [it.id]})} aria-label={`Retry item ${it.id}`}>Retry</Button>
                          )}
                        </div>
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        )}
        {items && shown.length > 0 && (
          <div className="fu-itemsfoot">
            <span>{`${plural(shown.length, 'item')} shown${next ? '; there are more' : ''}`}</span>
            {next && <Button size="S" variant="secondary" onPress={() => fetchItems(next)}>{`Show ${PAGE} more`}</Button>}
          </div>
        )}
      </section>
      <section className="fu-section" data-attn="low" aria-label="What happened">
        <div className="fu-sechead"><div><h2 className="fu-h2">What happened</h2>
          <span className="fu-secdesc">The run’s changes and the items that failed, were blocked or waited for you, newest first.</span></div></div>
        {events.length ? (
          <div className="fu-events">
            {[...events].reverse().slice(0, 60).map(e => (
              <div key={e.seq}>
                <time dateTime={new Date(e.at * 1000).toISOString()} title={dateTime(e.at)}>{timeOfDay(e.at)}</time>
                <span>{eventWords(e.data, names, named)}</span>
              </div>
            ))}
          </div>
        ) : <span className="fu-muted">Nothing yet.</span>}
      </section>
      <DialogContainer onDismiss={() => setInspecting(null)}>
        {inspecting != null && (() => {
          let found = shown.find(i => i.id === inspecting) || null;
          return <Inspect run={run} id={inspecting} found={found} names={names} named={named} onChanged={() => {
            res.reload();
            fetchItems();
            fetchEvents();
            fetchStats();
          }} />;
        })()}
      </DialogContainer>
      <DialogContainer onDismiss={() => setCancelling(false)}>
        {cancelling && (
          <AlertDialog variant="destructive" title="Cancel this run?" primaryActionLabel="Cancel the run" cancelLabel="Keep it going"
            onPrimaryAction={() => act('cancel')}>
            Items still waiting are cancelled now; running ones are asked to stop. What’s done stays done, and Retry takes the cancelled ones again later.
          </AlertDialog>
        )}
      </DialogContainer>
    </div>
  );
}

function eventWords(d: any, names: Record<string, string>, named: Map<number, Named | null>): string {
  if (d?.type === 'flow.run') {
    let t = tally(d.counts);
    return `The run: ${runState(d.state).toLowerCase()}${t.total ? ` (${t.finished.toLocaleString()} of ${t.total.toLocaleString()} done)` : ''}`;
  }
  if (d?.type === 'flow.item') {
    let r = named.get(d.resource);
    let why = d.failure ? failureWords({failure: d.failure, error: d.error, state: d.state, next_at: null}) : d.error || '';
    let said = downServer({failure: d.failure, state: d.state}) ? 'waiting for its server' : itemState(d.state).toLowerCase();
    return `${names[d.node] || d.node}, ${r?.name || `x${d.resource}`}: ${said}${why ? `. ${plainWords(why)}` : ''}`;
  }
  return String(d?.type || '');
}

function Crumbs({flow}: {flow: {id: string; name: string} | null}) {
  let go = (to: string) => (e: React.MouseEvent) => {
    e.preventDefault();
    navigate(to);
  };
  return (
    <div className="fu-crumbs">
      <a href="/workflows" onClick={go('/workflows')}>Workflows</a><span aria-hidden>›</span>
      {flow && <><a href={`/workflows/${encodeURIComponent(flow.id)}`} onClick={go(`/workflows/${encodeURIComponent(flow.id)}`)}>{flow.name}</a><span aria-hidden>›</span></>}
      <a href="/workflows/runs" onClick={go('/workflows/runs')}>Runs</a><span aria-hidden>›</span>
      <span aria-current="page">This run</span>
    </div>
  );
}

/** The inspector for an item: the one listed, else looked up by id (an error from the Steps table). */
function Inspect({run, id, found, names, named, onChanged}: {
  run: string; id: number; found: ItemInfo | null; names: Record<string, string>; named: Map<number, Named | null>; onChanged: () => void;
}) {
  let [it, setIt] = useState<ItemInfo | null>(found);
  useEffect(() => {
    if (found) {
      return;
    }
    get<{items: ItemInfo[]}>(`/api/flows/runs/${encodeURIComponent(run)}/items${qs({after: id - 1, limit: 1})}`)
      .then(r => setIt(r.items.find(i => i.id === id) || null), () => setIt(null));
  }, [run, id, found]);
  let resourceName = it ? (named.get(it.resource)?.name || `Resource x${it.resource}`) : '';
  return <InspectDialog run={run} item={it} name={it ? names[it.node] || it.node : `Item ${id}`} resourceName={resourceName} onChanged={onChanged} />;
}
