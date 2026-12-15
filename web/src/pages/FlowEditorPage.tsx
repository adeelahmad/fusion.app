// A flow on the canvas (advanced). Steps from the list on the left, connected output to input (a wrong type can't
// be connected, and says why), each step's settings in the panel on the right, the flow's own settings there when no
// step is selected. Checked as it changes (POST /api/flows/validate); saved whole (PUT: the engine refuses a flow with
// problems, so a saved flow always runs); every earlier version kept and viewable. The built-in flow, and an earlier
// version, open read-only; Make a copy gives an editable flow. Your changes not yet saved are kept in this tab.
import {useCallback, useEffect, useMemo, useRef, useState} from 'react';
import {ReactFlowProvider, useEdgesState, useNodesState, useReactFlow, type Connection} from '@xyflow/react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Button} from '@react-spectrum/s2/Button';
import {Checkbox, CheckboxGroup} from '@react-spectrum/s2/CheckboxGroup';
import {Content} from '@react-spectrum/s2/Content';
import {DialogContainer} from '@react-spectrum/s2/Dialog';
import {Disclosure, DisclosurePanel, DisclosureTitle} from '@react-spectrum/s2/Disclosure';
import {Heading} from '@react-spectrum/s2/Heading';
import {InlineAlert} from '@react-spectrum/s2/InlineAlert';
import {NumberField} from '@react-spectrum/s2/NumberField';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {Switch} from '@react-spectrum/s2/Switch';
import {Text} from '@react-spectrum/s2/Text';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import Copy from '@react-spectrum/s2/icons/Copy';
import Share from '@react-spectrum/s2/icons/Share';
import Play from '@react-spectrum/s2/icons/Play';
import Preview from '@react-spectrum/s2/icons/Preview';
import Redo from '@react-spectrum/s2/icons/Redo';
import SaveFloppy from '@react-spectrum/s2/icons/SaveFloppy';
import Undo from '@react-spectrum/s2/icons/Undo';
import ViewGrid from '@react-spectrum/s2/icons/ViewGrid';
import {ApiError, post, put, qs, useApi} from '../api';
import {ago, dateTime, plural} from '../format';
import {useEvents} from '../events';
import {forget, keep, kept} from '../kept';
import {navigate, setParams, useLocation} from '../router';
import {ErrorNote, Loading} from '../components/Page';
import {PopButton} from '../ui/fusion';
import {PublishDialog} from '../market/PublishDialog';
import {edgeId, FIT, FlowCanvas, fromCanvas, StepNode, toCanvas, WireEdge} from '../flows/FlowCanvas';
import {EngineOff} from '../flows/bits';
import {
  arrange, canonical, endOf, everyWords, FlowDef, FlowNodeDef, flowName, FlowOne, groupWords, laneWords, listOf, loadSteps, loadTypes,
  newNodeId, plainWords, Problem, problemPlace, problemTodo, runState, sameness, StepSpec, stepTitle, TAKE_KINDS, takesWords,
  triggerWords, typeFamily, Types
} from '../flows/model';
import {FlowControlPanel} from '../flows/FlowControl';
import {Palette} from '../flows/Palette';
import {ParamsForm} from '../flows/ParamsForm';
import {ProblemList, RunDialog} from '../flows/RunDialog';
import '../flows/flows.css';

export default function FlowEditorPage({id}: {id: string}) {
  let {params} = useLocation();
  let version = params.get('version');
  return (
    <ReactFlowProvider>
      <Editor key={`${id}@${version || ''}`} id={id} version={version ? Number(version) : null} isNew={params.get('new') === '1'}
        newTitle={params.get('title') || ''} />
    </ReactFlowProvider>
  );
}

const LIVE_TRIGGERS: [string, string][] = [
  ['media.added', 'As recordings are added'], ['media.transcribed', 'As recordings are transcribed'], ['resource.added', 'As other files are added']
];

function emptyFlow(id: string, title: string): FlowDef {
  return {format: 1, id, version: 1, title: title || id, enabled: true, triggers: ['manual'], nodes: [], edges: []};
}

function inField(e: KeyboardEvent) {
  let t = e.target as HTMLElement | null;
  return !!t && (t.isContentEditable || ['INPUT', 'TEXTAREA', 'SELECT'].includes(t.tagName));
}

function Editor({id, version, isNew, newTitle}: {id: string; version: number | null; isNew: boolean; newTitle: string}) {
  // (a new flow isn't asked for until it's saved: there's nothing to read yet)
  let [created, setCreated] = useState(false);
  let creating = isNew && !created && version == null;
  let one = useApi<FlowOne>(creating ? null : `/api/flows/${encodeURIComponent(id)}${version != null ? qs({version}) : ''}`);
  let rf = useReactFlow<StepNode, WireEdge>();
  let [steps, setSteps] = useState<StepSpec[] | null>(null);
  let [stepsError, setStepsError] = useState<ApiError | null>(null);
  let [types, setTypes] = useState<Types | null>(null);
  let [nodes, setNodes, onNodesChange] = useNodesState<StepNode>([]);
  let [edges, setEdges, onEdgesChange] = useEdgesState<WireEdge>([]);
  let [meta, setMeta] = useState<FlowDef | null>(null);
  let [saved, setSaved] = useState<FlowDef | null>(null);
  let [problems, setProblems] = useState<Problem[]>([]);
  let [checked, setChecked] = useState(false);
  let [busy, setBusy] = useState('');
  let [dialog, setDialog] = useState<'' | 'run' | 'dry'>('');
  let [publishing, setPublishing] = useState(false);
  let [showProblems, setShowProblems] = useState(false);
  let [stash, setStash] = useState<FlowDef | null>(null);

  useEffect(() => {
    loadSteps().then(setSteps, e => {
      setSteps([]);
      setStepsError(e instanceof ApiError ? e : new ApiError(String(e), 0));
    });
    loadTypes().then(setTypes, () => setTypes(null));
  }, []);
  let specs = useMemo(() => new Map((steps || []).map(s => [s.kind, s])), [steps]);

  let notFound = one.error?.status === 404;
  let builtin = !!one.data?.builtin;
  let engineOff = !!stepsError;
  let readOnly = builtin || version != null || engineOff;

  // the canvas, once the flow and the steps are here (later reloads only refresh the history, runs and numbers)
  let loaded = useRef(false);
  let load = useCallback((f: FlowDef): FlowDef => {
    let c = toCanvas(f, specs);
    setNodes(c.nodes);
    setEdges(c.edges);
    setMeta(f);
    return fromCanvas(f, c.nodes, c.edges);  // (as the canvas has it: places spread or laid out where the flow had none)
  }, [specs, setNodes, setEdges]);
  useEffect(() => {
    if (loaded.current || !steps) {
      return;
    }
    let f = one.data?.flow || (creating ? emptyFlow(id, newTitle) : null);
    if (!f) {
      return;
    }
    loaded.current = true;
    let drawn = load(f);
    setSaved(one.data?.flow ? drawn : null);
    setProblems(one.data?.problems || []);
    if (!readOnly) {
      try {
        let kept_ = kept(`flowdraft.${id}`, 'session');
        let d = kept_ ? JSON.parse(kept_) as {base: number | null; flow: FlowDef} : null;
        if (d && d.flow && (d.base ?? null) === (one.data?.flow.version ?? null) && (!one.data || sameness(d.flow) !== sameness(one.data.flow))) {
          setStash(d.flow);
        }
      } catch {
        // (nothing kept)
      }
    }
  }, [one.data, steps, creating]);

  let draft = useMemo(() => (meta ? fromCanvas(meta, nodes, edges) : null), [meta, nodes, edges]);
  let draftKey = useMemo(() => (draft ? canonical(draft) : ''), [draft]);
  let dirty = !!draft && !readOnly && (saved ? sameness(draft) !== sameness(saved) : draft.nodes.length > 0);
  let dragging = nodes.some(n => n.dragging);

  // checked as it changes; kept in this tab until saved
  useEffect(() => {
    if (!draft || readOnly || dragging) {
      return;
    }
    let t = setTimeout(async () => {
      try {
        let r = await post<{ok: boolean; problems: Problem[]}>('/api/flows/validate', draft);
        setProblems(r.problems || []);
        setChecked(true);
      } catch {
        // (the next change asks again)
      }
      if (dirty) {
        keep(`flowdraft.${id}`, JSON.stringify({base: saved?.version ?? null, flow: draft}), 'session');
      } else {
        forget(`flowdraft.${id}`, 'session');
      }
    }, 450);
    return () => clearTimeout(t);
  }, [draftKey, readOnly, dragging]);
  useEffect(() => {
    if (!dirty) {
      return;
    }
    let warn = (e: BeforeUnloadEvent) => {
      e.preventDefault();
    };
    window.addEventListener('beforeunload', warn);
    return () => window.removeEventListener('beforeunload', warn);
  }, [dirty]);

  // undo and redo: each change of the flow (a drag counts once, when it ends)
  let past = useRef<FlowDef[]>([]);
  let future = useRef<FlowDef[]>([]);
  let last = useRef<{key: string; flow: FlowDef} | null>(null);
  let restoring = useRef(false);
  let [, setTick] = useState(0);
  useEffect(() => {
    if (!draft || dragging || readOnly) {
      return;
    }
    if (last.current && last.current.key !== draftKey && !restoring.current) {
      past.current.push(last.current.flow);
      if (past.current.length > 100) {
        past.current.shift();
      }
      future.current = [];
      setTick(t => t + 1);
    }
    restoring.current = false;
    last.current = {key: draftKey, flow: draft};
  }, [draftKey, dragging]);
  let undo = useCallback(() => {
    let prev = past.current.pop();
    if (!prev || !draft) {
      return;
    }
    future.current.push(draft);
    restoring.current = true;
    load(prev);
    setTick(t => t + 1);
  }, [draft, load]);
  let redo = useCallback(() => {
    let next = future.current.pop();
    if (!next || !draft) {
      return;
    }
    past.current.push(draft);
    restoring.current = true;
    load(next);
    setTick(t => t + 1);
  }, [draft, load]);

  let names = useMemo(() => Object.fromEntries(nodes.map(n => [n.id, stepTitle(n.data.spec, n.data.def)])), [nodes]);

  // ------------------------------------------------------------------------------------- changing the flow
  let setNodeDef = (nid: string, change: (d: FlowNodeDef) => FlowNodeDef) =>
    setNodes(ns => ns.map(n => (n.id === nid ? {...n, data: {...n.data, def: change(n.data.def)}} : n)));

  let placeNew = (): {x: number; y: number} => {
    if (!nodes.length) {
      return {x: 0, y: 0};
    }
    let sel = nodes.filter(n => n.selected);
    let base = sel.length === 1 ? sel[0].position : nodes.reduce((a, n) => (n.position.x > a.x ? n.position : a), nodes[0].position);
    let at = {x: base.x + 300, y: base.y};
    while (nodes.some(n => Math.abs(n.position.x - at.x) < 200 && Math.abs(n.position.y - at.y) < 110)) {
      at = {x: at.x, y: at.y + 150};
    }
    return at;
  };
  let addStep = (kind: string, at?: {x: number; y: number}) => {
    let spec = specs.get(kind);
    if (!spec || readOnly) {
      return;
    }
    let nid = newNodeId(kind, new Set(nodes.map(n => n.id)));
    let node: StepNode = {id: nid, type: 'step', position: at || placeNew(), selected: true, data: {def: {id: nid, step: kind, params: {}}, spec}};
    setNodes(ns => [...ns.map(n => (n.selected ? {...n, selected: false} : n)), node]);
    setEdges(es => es.map(e => (e.selected ? {...e, selected: false} : e)));
    if (!at) {
      setTimeout(() => rf.fitView({...FIT, duration: 250}), 60);
    }
  };
  let onConnect = (c: Connection) => {
    if (!c.sourceHandle || !c.targetHandle) {
      return;
    }
    let e: WireEdge = {id: edgeId(c.source, c.sourceHandle, c.target, c.targetHandle), source: c.source, sourceHandle: c.sourceHandle,
      target: c.target, targetHandle: c.targetHandle, data: {def: {from: `${c.source}.${c.sourceHandle}`, to: `${c.target}.${c.targetHandle}`}}};
    setEdges(es => (es.some(x => x.id === e.id) ? es : [...es, e]));
  };
  let tidy = () => {
    let at = arrange(nodes.map(n => n.id), edges.map(e => [e.source, e.target] as [string, string]));
    setNodes(ns => ns.map(n => ({...n, position: at[n.id] || n.position})));
    setTimeout(() => rf.fitView({...FIT, duration: 250}), 60);
  };
  let showProblem = (p: Problem) => {
    let at = problemPlace(p);
    let target = at.node ?? (at.edge != null ? edges[at.edge]?.target : undefined);
    if (at.node) {
      setNodes(ns => ns.map(n => ({...n, selected: n.id === at.node})));
      setEdges(es => es.map(e => (e.selected ? {...e, selected: false} : e)));
    } else if (at.edge != null && edges[at.edge]) {
      let eid = edges[at.edge].id;
      setEdges(es => es.map(e => ({...e, selected: e.id === eid})));
      setNodes(ns => ns.map(n => (n.selected ? {...n, selected: false} : n)));
    }
    if (target) {
      let ids = at.edge != null && edges[at.edge] ? [edges[at.edge].source, edges[at.edge].target] : [target];
      setTimeout(() => rf.fitView({nodes: ids.map(i => ({id: i})), padding: 0.8, maxZoom: 1.1, duration: 300}), 30);
    }
    setShowProblems(false);
  };

  // ------------------------------------------------------------------------------------- saving
  let save = async () => {
    if (!draft || readOnly || busy) {
      return;
    }
    setBusy('save');
    try {
      let r = await put<{flow: FlowDef}>(`/api/flows/${encodeURIComponent(id)}`, draft);
      let same = saved && r.flow.version === saved.version;
      setSaved(r.flow);
      setMeta(m => (m ? {...m, version: r.flow.version} : m));
      setProblems([]);
      forget(`flowdraft.${id}`, 'session');
      ToastQueue.positive(same ? `Nothing changed since version ${r.flow.version}` : `Saved as version ${r.flow.version}`, {timeout: 3000});
      if (creating) {
        setCreated(true);
        setParams({new: null, title: null}, {replace: true});
      } else {
        one.reload();
      }
    } catch (e: any) {
      let ps: Problem[] = Array.isArray(e?.data?.problems) ? e.data.problems : [];
      if (ps.length) {
        setProblems(ps);
        setShowProblems(true);
        ToastQueue.negative(`Not saved: ${plural(ps.length, 'problem')}. ${ps[0].message}. ${problemTodo(ps[0])}`, {timeout: 8000});
      } else {
        ToastQueue.negative(`Not saved: ${e?.message || e}`);
      }
    } finally {
      setBusy('');
    }
  };
  let copy = async () => {
    setBusy('copy');
    try {
      let r = await post<{flow: FlowDef}>(`/api/flows/${encodeURIComponent(id)}/clone`, {title: `${flowName({...(meta || {id}), builtin})} (copy)`});
      ToastQueue.positive(`Made a copy: ${flowName(r.flow)} (off until you turn it on)`, {timeout: 4000});
      navigate(`/workflows/${encodeURIComponent(r.flow.id)}/edit`);
    } catch (e: any) {
      ToastQueue.negative(`The copy wasn’t made: ${e.message}`);
    } finally {
      setBusy('');
    }
  };
  let restore = async () => {
    if (!one.data) {
      return;
    }
    setBusy('restore');
    try {
      let r = await put<{flow: FlowDef}>(`/api/flows/${encodeURIComponent(id)}`, one.data.flow);
      ToastQueue.positive(`Version ${version} is back, as version ${r.flow.version}`, {timeout: 4000});
      navigate(`/workflows/${encodeURIComponent(id)}/edit`);
    } catch (e: any) {
      let ps: Problem[] = Array.isArray(e?.data?.problems) ? e.data.problems : [];
      ToastQueue.negative(ps.length ? `It can’t come back as it is: ${ps[0].message}. Open it, fix that, and save.` : `Not restored: ${e.message}`, {timeout: 8000});
    } finally {
      setBusy('');
    }
  };

  // keys: save, undo, redo (not while typing in a field)
  useEffect(() => {
    let key = (e: KeyboardEvent) => {
      let mod = e.metaKey || e.ctrlKey;
      if (!mod) {
        return;
      }
      let k = e.key.toLowerCase();
      if (k === 's') {
        e.preventDefault();
        save();
      } else if (!inField(e) && k === 'z') {
        e.preventDefault();
        e.shiftKey ? redo() : undo();
      } else if (!inField(e) && k === 'y') {
        e.preventDefault();
        redo();
      }
    };
    window.addEventListener('keydown', key);
    return () => window.removeEventListener('keydown', key);
  });

  // the watcher's numbers on the built-in flow, kept current
  let liveTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  useEvents(ev => {
    let t = String(ev?.type || '');
    if (((builtin && t.startsWith('watch.')) || (t === 'flow.run' && ev.flow === id)) && !liveTimer.current) {
      liveTimer.current = setTimeout(() => {
        liveTimer.current = null;
        one.reload();
      }, 1500);
    }
  });

  // ------------------------------------------------------------------------------------- the page
  if (one.error && !creating) {
    return (
      <div className="fu-page">
        <div className="fu-crumbs"><a href="/workflows" onClick={e => {
          e.preventDefault();
          navigate('/workflows');
        }}>Workflows</a><span aria-hidden>›</span><span aria-current="page">{id}</span></div>
        {notFound ? (
          <div className="fu-empty"><h2>{version != null ? `No version ${version} of this flow` : 'No flow by that id'}</h2>
            <p>{version != null ? 'Its versions are listed under Versions on the flow.' : 'It may have been deleted (its file is kept in flows/.history/). Start a new one on Workflows.'}</p>
            <Button variant="secondary" onPress={() => navigate(version != null ? `/workflows/${encodeURIComponent(id)}/edit` : '/workflows')}>
              {version != null ? 'Open the current version' : 'Back to Workflows'}</Button></div>
        ) : <ErrorNote error={one.error} onRetry={one.reload} />}
      </div>
    );
  }
  if (!draft || !meta) {
    return <Loading />;
  }
  let flowLabel = flowName({...meta, builtin});
  let sel = nodes.filter(n => n.selected);
  let selEdges = edges.filter(e => e.selected);
  let history = one.data?.history || [];
  let runs = one.data?.runs || [];
  let savedVersion = saved?.version;
  let canRun = !!saved && !engineOff && version == null;
  return (
    <div className="fu-page" data-width="full" style={{gap: 16}}>
      <div className="fu-head">
        <div>
          <div className="fu-crumbs"><a href="/workflows" onClick={e => {
            e.preventDefault();
            navigate('/workflows');
          }}>Workflows</a><span aria-hidden>›</span>
            <a href={`/workflows/${encodeURIComponent(id)}`} onClick={e => {
              e.preventDefault();
              navigate(`/workflows/${encodeURIComponent(id)}`);
            }}>{flowLabel}</a><span aria-hidden>›</span><span aria-current="page">Canvas</span></div>
          <h1 className="fu-h1" style={{display: 'flex', alignItems: 'center', gap: 12, flexWrap: 'wrap'}}>
            {flowLabel}
            {builtin && <span className="fu-status" data-tone="info">Built in · read-only</span>}
            {!builtin && version == null && saved && <span className="fu-status" data-tone={meta.enabled ? 'good' : undefined}>{meta.enabled ? 'On' : 'Off'}</span>}
          </h1>
          <p className="fu-sub">
            {[id, savedVersion != null ? `version ${version ?? savedVersion}` : 'not saved yet', takesWords(meta.takes),
              one.data?.runs_by === 'watcher' ? 'the watcher runs it by itself' : meta.triggers.filter(t => t !== 'manual').map(t => triggerWords(t)).join('; ') || 'runs when you start it'
            ].join(' · ')}
          </p>
        </div>
      </div>
      {engineOff && <EngineOff detail={`${stepsError?.message || ''} Steps can’t be listed or checked, so the flow is shown as it is and can’t be changed until the engine runs.`} />}
      {stash && (
        <InlineAlert variant="informative">
          <Heading>You have changes here you didn’t save</Heading>
          <Content>
            <div className={style({display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap'})}>
              <span>They were kept in this tab when you left the flow.</span>
              <Button size="S" variant="accent" onPress={() => {
                load(stash);
                setStash(null);
              }}>Bring them back</Button>
              <Button size="S" variant="secondary" onPress={() => {
                forget(`flowdraft.${id}`, 'session');
                setStash(null);
              }}>Discard them</Button>
            </div>
          </Content>
        </InlineAlert>
      )}
      <div className="fu-card fu-mapcard fu-flowcard" data-attn="high">
        {builtin && (
          <div className="fu-flowbanner" role="note">
            {one.data?.runs_by === 'watcher' ? (
              <span className="fu-grow"><b>Built in and read-only.</b> Today’s transcription, as the watcher runs it by itself{one.data?.live?.watching
                ? ', with its numbers.' : ' (it isn’t running now, so there are no numbers).'} To change it, make a copy: the copy is yours, and off until you turn it on.</span>
            ) : (
              <span className="fu-grow"><b>Built in and read-only.</b> It runs when you start it (Run…). To change it, make a copy: the copy is yours, and off until you turn it on.</span>
            )}
            <Button variant="accent" size="S" isPending={busy === 'copy'} onPress={copy}><Copy /><Text>Make a copy</Text></Button>
          </div>
        )}
        {version != null && !builtin && (
          <div className="fu-flowbanner" data-tone="warn" role="note">
            <span className="fu-grow"><b>{`Version ${version}`}</b>{`${history.find(h => h.version === version) ? `, saved ${dateTime(history.find(h => h.version === version)!.at)}` : ''}: read-only. `}
              Restoring it saves it again as the newest version.</span>
            <Button variant="secondary" size="S" onPress={() => navigate(`/workflows/${encodeURIComponent(id)}/edit`)}>Back to the current version</Button>
            <Button variant="accent" size="S" isPending={busy === 'restore'} onPress={restore}>Restore this version</Button>
          </div>
        )}
        <div className="fu-bar" role="toolbar" aria-label="The flow">
          {!readOnly && (
            <>
              <ActionButton size="S" isQuiet aria-label="Undo" isDisabled={!past.current.length} onPress={undo}><Undo /></ActionButton>
              <ActionButton size="S" isQuiet aria-label="Redo" isDisabled={!future.current.length} onPress={redo}><Redo /></ActionButton>
              <ActionButton size="S" isQuiet isDisabled={nodes.length < 2} onPress={tidy}><ViewGrid /><Text>Tidy up</Text></ActionButton>
              <span className="fu-toolsep" />
            </>
          )}
          {!readOnly && (
            <ActionButton size="S" isQuiet onPress={() => setShowProblems(s => !s)} aria-expanded={showProblems}>
              <Text>{!checked && !problems.length ? 'Checking…' : problems.length ? plural(problems.length, 'problem') : 'No problems'}</Text>
            </ActionButton>
          )}
          {readOnly && problems.length > 0 && (
            <ActionButton size="S" isQuiet onPress={() => setShowProblems(s => !s)}><Text>{plural(problems.length, 'problem')}</Text></ActionButton>
          )}
          {dirty && <span className="fu-dirty" role="status">{saved ? 'Not saved' : 'New: not saved yet'}</span>}
          <span style={{flex: 1}} />
          {!creating && (
            <PopButton label={`Versions${history.length ? ` (${history.length + 1})` : ''}`} width={320} align="end">
              {close => (
                <div className="fu-versions" role="list" aria-label="Versions">
                  {builtin ? <div>Built-in flows have one version.</div> : (
                    <>
                      <button type="button" role="listitem" aria-current={version == null || undefined} onClick={() => {
                        close();
                        navigate(`/workflows/${encodeURIComponent(id)}/edit`);
                      }}><b>{`Version ${saved?.version ?? meta.version}`}</b><span>{version == null ? 'now (open)' : 'now'}</span></button>
                      {history.map(h => (
                        <button key={h.file} type="button" role="listitem" aria-current={h.version === version || undefined} onClick={() => {
                          close();
                          navigate(`/workflows/${encodeURIComponent(id)}/edit${qs({version: h.version})}`);
                        }}><b>{`Version ${h.version}`}</b><span title={dateTime(h.at)}>{`${h.version === version ? 'open · ' : ''}${ago(h.at)}`}</span></button>
                      ))}
                      {!history.length && <div><span>No earlier versions yet: each save keeps the one before.</span></div>}
                    </>
                  )}
                </div>
              )}
            </PopButton>
          )}
          {runs.length > 0 && (
            <PopButton label={`Runs (${runs.length})`} width={340} align="end">
              {close => (
                <div className="fu-versions" role="list" aria-label="Runs">
                  {runs.map(r => (
                    <button key={r.id} type="button" role="listitem" onClick={() => {
                      close();
                      navigate(`/workflows/runs/${encodeURIComponent(r.id)}`);
                    }}><b>{`${ago(r.created)}`}</b><span>{`${runState(r.state)} · v${r.flow_version}`}</span></button>
                  ))}
                </div>
              )}
            </PopButton>
          )}
          {!creating && version == null && (
            <Button variant="secondary" size="S" isDisabled={dirty} onPress={() => setPublishing(true)}><Share /><Text>Publish…</Text></Button>
          )}
          {!builtin && version == null && (
            <Button variant="secondary" size="S" isDisabled={!canRun} onPress={() => setDialog('dry')}><Preview /><Text>Dry run…</Text></Button>
          )}
          {version == null && (
            <Button variant="secondary" size="S" isDisabled={!canRun || (!!problems.length && !dirty)} onPress={() => setDialog('run')}><Play /><Text>Run…</Text></Button>
          )}
          {!readOnly && (
            <Button variant="accent" size="S" isDisabled={!dirty && !!saved} isPending={busy === 'save'} onPress={save}><SaveFloppy /><Text>Save</Text></Button>
          )}
          {!builtin && version == null && readOnly && (
            <Button variant="secondary" size="S" isPending={busy === 'copy'} onPress={copy}><Copy /><Text>Make a copy</Text></Button>
          )}
        </div>
        {showProblems && (problems.length > 0 || checked) && (
          <div className="fu-flowbanner" data-tone={problems.length ? 'warn' : undefined} style={{alignItems: 'flex-start', flexDirection: 'column'}}>
            {problems.length ? (
              <>
                <span><b>{plural(problems.length, 'problem')}</b>{readOnly ? '' : ': the engine won’t save the flow until they’re fixed.'}</span>
                <div style={{width: '100%'}}><ProblemList problems={problems} onShow={showProblem} /></div>
              </>
            ) : <span><b>No problems.</b> Every input that needs one has a connection, every connection carries a type its input takes, and nothing loops.</span>}
          </div>
        )}
        <div className="fu-flowbody">
          {!readOnly && <Palette steps={steps || []} onAdd={k => addStep(k)} />}
          <FlowCanvas nodes={nodes} edges={edges} label={`The flow ${flowLabel}`} scrollPans fitKey={`${id}@${version ?? ''}`}
            info={{types, readOnly, live: builtin ? one.data?.live : undefined, problems}}
            onNodesChange={onNodesChange} onEdgesChange={onEdgesChange} onConnect={onConnect}
            onDropStep={(k, at) => addStep(k, at)}>
            {!nodes.length && (
              <div className="fu-flowempty"><div><b>An empty flow</b>
                {readOnly ? 'It has no steps.' : 'Add a step from the list on the left: click one, or drag it here. Then drag from an output (right) to an input (left) to connect them.'}</div></div>
            )}
          </FlowCanvas>
          <aside className="fu-sidecol fu-flowside" aria-label={sel.length === 1 ? 'The step' : selEdges.length === 1 ? 'The connection' : 'The flow'}>
            {sel.length === 1 ? (
              <StepPanel key={sel[0].id} node={sel[0]} types={types} readOnly={readOnly} problems={problems.filter(p => problemPlace(p).node === sel[0].id)}
                taken={new Set(nodes.map(n => n.id))} edges={edges}
                onDef={change => setNodeDef(sel[0].id, change)}
                onRename={to => {
                  let from = sel[0].id;
                  setNodes(ns => ns.map(n => (n.id === from ? {...n, id: to, data: {...n.data, def: {...n.data.def, id: to}}} : n)));
                  setEdges(es => es.map(e => {
                    if (e.source !== from && e.target !== from) {
                      return e;
                    }
                    let s = e.source === from ? to : e.source;
                    let t = e.target === from ? to : e.target;
                    return {...e, id: edgeId(s, e.sourceHandle || '', t, e.targetHandle || ''), source: s, target: t};
                  }));
                }}
                onRemove={() => rf.deleteElements({nodes: [{id: sel[0].id}]})} />
            ) : sel.length > 1 ? (
              <div className="fu-sidesec">
                <h2>{`${sel.length} steps`}</h2>
                <p className="fu-sidedoc">Drag one to move them together, or select one to change it.</p>
                {!readOnly && <div><Button variant="negative" size="S" onPress={() => rf.deleteElements({nodes: sel.map(n => ({id: n.id}))})}>Remove them</Button></div>}
              </div>
            ) : selEdges.length === 1 ? (
              <EdgePanel edge={selEdges[0]} nodes={nodes} readOnly={readOnly}
                problems={problems.filter(p => problemPlace(p).edge === edges.findIndex(e => e.id === selEdges[0].id))}
                onWhen={w => setEdges(es => es.map(e => (e.id === selEdges[0].id ? {...e, data: {def: {...(e.data?.def || {from: '', to: ''}), when: w}}} : e)))}
                onRemove={() => rf.deleteElements({edges: [{id: selEdges[0].id}]})} />
            ) : (
              <FlowPanel meta={meta} draft={draft} readOnly={readOnly} builtin={builtin} watcher={one.data?.runs_by === 'watcher'} path={one.data?.path} specs={specs}
                onMeta={m => setMeta(m)} onJson={f => load(f)} />
            )}
          </aside>
        </div>
      </div>
      <DialogContainer onDismiss={() => setPublishing(false)}>
        {publishing && <PublishDialog flow={id} title={flowLabel} />}
      </DialogContainer>
      <DialogContainer onDismiss={() => setDialog('')}>
        {dialog && (
          <RunDialog flow={id} name={flowLabel} preview={dialog === 'dry'} version={savedVersion} dirty={dirty} names={names} builtin={builtin} />
        )}
      </DialogContainer>
    </div>
  );
}

// --------------------------------------------------------------------------------------------- the side panel

function TypeDot({type}: {type: string}) {
  return <span className="fu-port" data-family={typeFamily(type)} style={{display: 'contents'}}><i className="fu-typedot" data-list={listOf(type) ? '' : undefined} /></span>;
}

function StepPanel({node, types, readOnly, problems, taken, edges, onDef, onRename, onRemove}: {
  node: StepNode; types: Types | null; readOnly: boolean; problems: Problem[]; taken: Set<string>; edges: WireEdge[];
  onDef: (change: (d: FlowNodeDef) => FlowNodeDef) => void; onRename: (to: string) => void; onRemove: () => void;
}) {
  let {spec, def} = node.data;
  let [idText, setIdText] = useState(node.id);
  let [whenText, setWhenText] = useState(def.when === undefined ? '' : JSON.stringify(def.when, null, 2));
  let [whenBad, setWhenBad] = useState('');
  let idProblem = idText === node.id ? '' : !/^[A-Za-z0-9_-]{1,64}$/.test(idText) ? 'Letters, digits, - and _ only.' : taken.has(idText) ? 'Another step has that id.' : '';
  let [group, sub] = groupWords(spec.group);
  let wiredIn = new Set(edges.filter(e => e.target === node.id).map(e => e.targetHandle));
  let versionProblem = problems.find(p => p.code === 'version');
  return (
    <>
      <div className="fu-sidesec">
        <span className="fu-stepgroup">{spec.missing ? 'Not available here' : sub ? `${group} › ${sub}` : group}</span>
        <h2>{stepTitle(spec, def)}</h2>
        {spec.doc && <p className="fu-sidedoc">{plainWords(spec.doc)}</p>}
        {spec.missing && <p className="fu-sidedoc" style={{color: 'var(--fu-warn)'}}>{`This Fusion has no step “${def.step}”: a plugin may be missing. Remove the step, or add what it needs.`}</p>}
        {!spec.missing && !spec.ready && spec.needs && <p className="fu-sidedoc" style={{color: 'var(--fu-warn)', fontWeight: 700}}>
          {`Needs ${spec.needs}: until it’s here, this step’s items wait (and go on by themselves once it is).`}</p>}
        {problems.length > 0 && <ProblemList problems={problems} />}
        {versionProblem && !readOnly && (
          <div><Button size="S" variant="secondary" onPress={() => onDef(d => {
            let next = {...d};
            delete next.version;
            return next;
          })}>{`Use this version (${spec.version})`}</Button></div>
        )}
      </div>
      <div className="fu-sidesec">
        <TextField label="Name on the canvas" value={def.title || ''} placeholder={plainWords(spec.title)} isReadOnly={readOnly}
          onChange={v => onDef(d => {
            let next = {...d};
            if (v.trim()) {
              next.title = v;
            } else {
              delete next.title;
            }
            return next;
          })} />
        <TextField label="Id" value={idText} onChange={setIdText} isReadOnly={readOnly} isInvalid={!!idProblem} errorMessage={idProblem}
          description="How connections and runs name it (letters, digits, - and _)."
          onBlur={() => {
            if (idText !== node.id && !idProblem) {
              onRename(idText);
            } else {
              setIdText(node.id);
            }
          }}
          onKeyDown={e => {
            if (e.key === 'Enter') {
              (e.target as HTMLInputElement).blur();
            }
          }} />
      </div>
      {spec.inputs.length > 0 && (
        <div className="fu-sidesec">
          <Picker label="For each" value={typeof def.each === 'string' ? def.each : ''} isDisabled={readOnly}
            onChange={k => onDef(d => {
              let next = {...d};
              if (k) {
                next.each = String(k);
              } else {
                delete next.each;
              }
              return next;
            })}>
            {[<PickerItem key="" id="">Once (the whole input)</PickerItem>,
              ...spec.inputs.map(p => <PickerItem key={p.name} id={p.name}>{`Each element of “${p.name}”`}</PickerItem>)]}
          </Picker>
          <p className="fu-sidedoc">For each runs the step once per element of a list, as a loop; what it gives is then a list.</p>
        </div>
      )}
      <div className="fu-sidesec">
        <h3>Settings</h3>
        <ParamsForm schema={spec.params} value={(def.params as Record<string, unknown>) || {}} readOnly={readOnly}
          onChange={p => onDef(d => ({...d, params: p}))} />
      </div>
      <div className="fu-sidesec">
        <h3>Takes</h3>
        {spec.inputs.length ? (
          <ul className="fu-portlist">
            {spec.inputs.map(p => (
              <li key={p.name}>
                <b><TypeDot type={p.type} />{p.name}<span className="fu-mono">{p.type}</span></b>
                {p.doc && <span>{p.doc[0].toUpperCase() + p.doc.slice(1)}</span>}
                <span>{[!wiredIn.has(p.name) && types?.fedByResource(p.type) ? 'Nothing connected: the resource itself goes in.' : '',
                  types && p.type !== '?' ? `Takes ${types.takes(p.type)}.` : '', p.optional ? 'Optional.' : ''].filter(Boolean).join(' ')}</span>
              </li>
            ))}
          </ul>
        ) : <p className="fu-sidedoc">Nothing: it starts the flow (each resource the run takes comes in here).</p>}
        <h3>Gives</h3>
        {spec.outputs.length ? (
          <ul className="fu-portlist">
            {spec.outputs.map(p => <li key={p.name}><b><TypeDot type={p.type} />{p.name}<span className="fu-mono">{p.type}</span></b>
              {p.doc && <span>{p.doc[0].toUpperCase() + p.doc.slice(1)}</span>}</li>)}
          </ul>
        ) : <p className="fu-sidedoc">Nothing to connect: it acts (copies, indexes, tells you).</p>}
      </div>
      <div className="fu-sidesec">
        <dl>
          <dt>Runs on</dt><dd>{spec.missing ? '–' : laneWords(spec.lane)}</dd>
          <dt>Remembers</dt><dd>{spec.memo ? 'Yes: done once for the same bytes and settings' : 'No: it runs every time'}</dd>
          {spec.gate && <><dt>Review</dt><dd>Each item waits for you to approve it</dd></>}
          <dt>Kind</dt><dd><code className="fu-mono">{`${def.step} (version ${spec.version})`}</code></dd>
        </dl>
        <Disclosure isQuiet>
          <DisclosureTitle>Only when… (advanced)</DisclosureTitle>
          <DisclosurePanel>
            <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
              <span className="fu-sidedoc">A rule (JSON) for which resources, or which input values, the step takes: {'{"op": "kind", "any": ["audio"]}'}. Empty: all.</span>
              <textarea className="fu-json" style={{minHeight: 120}} aria-label="Only when (JSON)" value={whenText} readOnly={readOnly}
                onChange={e => {
                  let t = e.target.value;
                  setWhenText(t);
                  if (!t.trim()) {
                    setWhenBad('');
                    onDef(d => {
                      let next = {...d};
                      delete next.when;
                      return next;
                    });
                    return;
                  }
                  try {
                    let v = JSON.parse(t);
                    setWhenBad('');
                    onDef(d => ({...d, when: v}));
                  } catch (err: any) {
                    setWhenBad(`Not JSON yet: ${err.message}`);
                  }
                }} />
              {whenBad && <span className="fu-sidedoc" style={{color: 'var(--fu-bad)'}}>{whenBad}</span>}
            </div>
          </DisclosurePanel>
        </Disclosure>
      </div>
      {!readOnly && <div className="fu-sidesec"><div><Button variant="negative" size="S" onPress={onRemove}>Remove the step</Button></div></div>}
    </>
  );
}

function EdgePanel({edge, nodes, readOnly, problems, onWhen, onRemove}: {
  edge: WireEdge; nodes: StepNode[]; readOnly: boolean; problems: Problem[]; onWhen: (w: unknown) => void; onRemove: () => void;
}) {
  let from = nodes.find(n => n.id === edge.source);
  let to = nodes.find(n => n.id === edge.target);
  let out = from?.data.spec.outputs.find(p => p.name === edge.sourceHandle);
  let inp = to?.data.spec.inputs.find(p => p.name === edge.targetHandle);
  let when = edge.data?.def.when;
  let [text, setText] = useState(when === undefined ? '' : JSON.stringify(when, null, 2));
  let [bad, setBad] = useState('');
  return (
    <>
      <div className="fu-sidesec">
        <span className="fu-stepgroup">Connection</span>
        <h2>{`${from ? stepTitle(from.data.spec, from.data.def) : edge.source} → ${to ? stepTitle(to.data.spec, to.data.def) : edge.target}`}</h2>
        <dl>
          <dt>From</dt><dd>{`“${edge.sourceHandle}”`}{out && <span className="fu-mono">{` ${out.type}`}</span>}</dd>
          <dt>To</dt><dd>{`“${edge.targetHandle}”`}{inp && <span className="fu-mono">{` ${inp.type}`}</span>}</dd>
        </dl>
        {problems.length > 0 && <ProblemList problems={problems} />}
      </div>
      <div className="fu-sidesec">
        <h3>Only when… (advanced)</h3>
        <span className="fu-sidedoc">A rule (JSON) on what the step before gave: the connection carries it only when the rule holds, so a flow can go one way or another.
          {' {"op": "output", "port": "facts", "test": {"path": "state", "cmp": "eq", "value": "ok"}}'}. Empty: always.</span>
        <textarea className="fu-json" style={{minHeight: 120}} aria-label="Only when (JSON)" value={text} readOnly={readOnly}
          onChange={e => {
            let t = e.target.value;
            setText(t);
            if (!t.trim()) {
              setBad('');
              onWhen(undefined);
              return;
            }
            try {
              let v = JSON.parse(t);
              setBad('');
              onWhen(v);
            } catch (err: any) {
              setBad(`Not JSON yet: ${err.message}`);
            }
          }} />
        {bad && <span className="fu-sidedoc" style={{color: 'var(--fu-bad)'}}>{bad}</span>}
      </div>
      {!readOnly && <div className="fu-sidesec"><div><Button variant="negative" size="S" onPress={onRemove}>Remove the connection</Button></div></div>}
    </>
  );
}

const UNITS: [string, string][] = [['m', 'minutes'], ['h', 'hours'], ['d', 'days']];

function FlowPanel({meta, draft, readOnly, builtin, watcher, path, specs, onMeta, onJson}: {
  meta: FlowDef; draft: FlowDef; readOnly: boolean; builtin: boolean; watcher?: boolean; path?: string; specs: Map<string, StepSpec>;
  onMeta: (m: FlowDef) => void; onJson: (f: FlowDef) => void;
}) {
  let schedule = meta.triggers.find(t => t.startsWith('schedule:'));
  let sm = schedule ? /every\s*(\d+)\s*([smhd])/.exec(schedule) : null;
  let others = meta.triggers.filter(t => t.startsWith('step.done:'));
  let kinds: string[] = (meta.takes as any)?.op === 'kind' && Array.isArray((meta.takes as any).any) ? (meta.takes as any).any : [];
  let takesOther = meta.takes !== undefined && (meta.takes as any)?.op !== 'kind' && (meta.takes as any)?.op !== 'always';
  let [json, setJson] = useState('');
  let [jsonBad, setJsonBad] = useState<Problem[] | string | null>(null);
  let [jsonOpen, setJsonOpen] = useState(false);
  useEffect(() => {
    if (!jsonOpen) {
      return;
    }
    let shown = {...draft};
    setJson(JSON.stringify(shown, null, 2));
  }, [jsonOpen]);
  let setTriggers = (ts: string[]) => onMeta({...meta, triggers: ts});
  // `every 5m none`: once with no item each time (ADR-113), for steps that fetch their own work
  let scheduleNone = !!schedule && /\snone\s*$/.test(schedule);
  let setSchedule = (n: number | null, unit: string, none: boolean = scheduleNone) => {
    let rest = meta.triggers.filter(t => !t.startsWith('schedule:'));
    setTriggers(n && n > 0 ? [...rest, `schedule:every ${Math.round(n)}${unit}${none ? ' none' : ''}`] : rest);
  };
  let applyJson = async () => {
    let parsed: FlowDef;
    try {
      parsed = JSON.parse(json);
    } catch (e: any) {
      setJsonBad(`It isn’t JSON: ${e.message}`);
      return;
    }
    if (!parsed || typeof parsed !== 'object' || !Array.isArray(parsed.nodes)) {
      setJsonBad('A flow is an object with its steps in "nodes" and connections in "edges".');
      return;
    }
    if (parsed.id !== meta.id) {
      setJsonBad(`Its id is "${parsed.id}"; this flow's is "${meta.id}". Keep the id (copy a flow from the Flows page to make another).`);
      return;
    }
    let f: FlowDef = {...parsed, format: parsed.format ?? 1, edges: Array.isArray(parsed.edges) ? parsed.edges : [], triggers: Array.isArray(parsed.triggers) ? parsed.triggers : []};
    try {
      let r = await post<{ok: boolean; problems: Problem[]}>('/api/flows/validate', f);
      setJsonBad(r.problems?.length ? r.problems : null);
    } catch {
      setJsonBad(null);
    }
    onJson(f);
  };
  return (
    <>
      <div className="fu-sidesec">
        <span className="fu-stepgroup">The flow</span>
        <h2>{flowName({...meta, builtin})}</h2>
        <p className="fu-sidedoc">{readOnly ? 'Select a step to see what it does.' : 'Select a step to change it, or a connection to see what it carries. Below: the flow’s own settings.'}</p>
      </div>
      <div className="fu-sidesec">
        <TextField label="Name" value={builtin ? flowName({...meta, builtin}) : meta.title} isReadOnly={readOnly} onChange={v => onMeta({...meta, title: v})} />
        {!builtin && (
          <Switch isSelected={meta.enabled} isReadOnly={readOnly} onChange={v => onMeta({...meta, enabled: v})}>
            {!meta.enabled ? 'Off: runs only when you start it'
              : meta.triggers.some(t => t !== 'manual') ? 'On: runs by itself as below' : 'On, but nothing below starts it: it runs when you start it'}
          </Switch>
        )}
      </div>
      <div className="fu-sidesec">
        <h3>Runs by itself</h3>
        {builtin ? <p className="fu-sidedoc">{watcher ? 'The watcher runs it: each new recording in a watched folder, once it stops changing.' : 'Nothing: it runs when you start it.'}</p> : (
          <>
            <CheckboxGroup aria-label="Runs by itself" value={meta.triggers.filter(t => LIVE_TRIGGERS.some(([k]) => k === t))} isReadOnly={readOnly}
              onChange={v => setTriggers([...meta.triggers.filter(t => !LIVE_TRIGGERS.some(([k]) => k === t)), ...v])}>
              {LIVE_TRIGGERS.map(([k, label]) => <Checkbox key={k} value={k}>{label}</Checkbox>)}
            </CheckboxGroup>
            <Switch isSelected={!!schedule} isReadOnly={readOnly} onChange={on => setSchedule(on ? 6 : null, 'h')}>
              {schedule ? `On a schedule: ${everyWords(schedule.slice(9).replace(/\s+none\s*$/, '')).toLowerCase()}, ${scheduleNone ? 'once with no item' : 'over everything it takes'}` : 'On a schedule'}
            </Switch>
            {schedule && (
              <div className={style({display: 'flex', gap: 8, alignItems: 'end', flexWrap: 'wrap'})}>
                <NumberField label="Every" value={sm ? Number(sm[1]) : 6} minValue={1} maxValue={10000} isReadOnly={readOnly}
                  onChange={v => setSchedule(Number.isNaN(v) ? 1 : v, sm?.[2] === 's' ? 'm' : sm?.[2] || 'h')} styles={style({width: 120})} />
                <Picker label="Unit" value={sm?.[2] === 's' ? 'm' : sm?.[2] || 'h'} isDisabled={readOnly}
                  onChange={k => setSchedule(sm ? Number(sm[1]) : 6, String(k))} styles={style({width: 130})}>
                  {UNITS.map(([k, l]) => <PickerItem key={k} id={k}>{l}</PickerItem>)}
                </Picker>
                <Checkbox isSelected={scheduleNone} isReadOnly={readOnly}
                  onChange={on => setSchedule(sm ? Number(sm[1]) : 6, sm?.[2] === 's' ? 'm' : sm?.[2] || 'h', on)}>
                  Once with no item (for steps that fetch their own work, like Import from S3)
                </Checkbox>
              </div>
            )}
            {others.length > 0 && <p className="fu-sidedoc">{others.map(t => triggerWords(t, k => plainWords(specs.get(k)?.title) || k)).join('; ')} (in the JSON).</p>}
          </>
        )}
      </div>
      <div className="fu-sidesec">
        <h3>Takes</h3>
        {takesOther ? <p className="fu-sidedoc">{takesWords(meta.takes)}</p> : (
          <CheckboxGroup aria-label="Takes" value={kinds} isReadOnly={readOnly} description={kinds.length ? undefined : 'None ticked: everything.'}
            onChange={v => onMeta({...meta, takes: v.length ? {op: 'kind', any: v} : undefined})}>
            {TAKE_KINDS.map(([k, label]) => <Checkbox key={k} value={k}>{label}</Checkbox>)}
          </CheckboxGroup>
        )}
        {!builtin && (
          <NumberField label="At most at once" value={meta.limits?.max_running ?? NaN} minValue={1} maxValue={100000} isReadOnly={readOnly}
            description="Items of a run working at the same time (beside each kind of work’s own limit). Empty: no limit of its own."
            onChange={v => {
              let limits = {...(meta.limits || {})};
              if (Number.isNaN(v)) {
                delete limits.max_running;
              } else {
                limits.max_running = v;
              }
              onMeta({...meta, limits: Object.keys(limits).length ? limits : undefined});
            }} styles={style({width: 220})} />
        )}
      </div>
      {!builtin && (
        <div className="fu-sidesec">
          <FlowControlPanel meta={meta} onMeta={onMeta} readOnly={readOnly} />
        </div>
      )}
      <div className="fu-sidesec">
        <Disclosure isQuiet isExpanded={jsonOpen} onExpandedChange={setJsonOpen}>
          <DisclosureTitle>JSON</DisclosureTitle>
          <DisclosurePanel>
            <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
              <span className="fu-sidedoc">{readOnly ? 'The flow as the engine reads it.' : 'The whole flow, as saved. Change it and Apply: it’s checked, then drawn.'}</span>
              <textarea className="fu-json" aria-label="The flow as JSON" value={json} readOnly={readOnly} spellCheck={false} onChange={e => setJson(e.target.value)} />
              {!readOnly && <div><Button size="S" variant="secondary" onPress={applyJson}>Apply</Button></div>}
              {typeof jsonBad === 'string' && <span className="fu-sidedoc" style={{color: 'var(--fu-bad)'}}>{jsonBad}</span>}
              {Array.isArray(jsonBad) && <ProblemList problems={jsonBad} />}
            </div>
          </DisclosurePanel>
        </Disclosure>
        {path && <p className="fu-sidedoc">{'Its file: '}<code className="fu-mono">{path}</code></p>}
        {draft.edges.some(e => !endOf(e.from)[1] || !endOf(e.to)[1]) && <p className="fu-sidedoc">Some connections don’t name their ports.</p>}
      </div>
    </>
  );
}
