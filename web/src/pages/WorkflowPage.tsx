// One workflow's page (Workflows › a workflow): what it is and does, how it starts (its triggers, its webhooks), its
// steps as drawn, its runs (each opens with every step's inputs, outputs, times, errors and tries, and replay from a
// step), its versions. From here: run it by hand, open the canvas, make a copy, turn it on or off. The canvas is
// FlowEditorPage (/workflows/<id>/edit), a run FlowRunPage.
import {useEffect, useMemo, useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {DialogContainer} from '@react-spectrum/s2/Dialog';
import {Text} from '@react-spectrum/s2/Text';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {ReactFlowProvider, useNodesState} from '@xyflow/react';
import Copy from '@react-spectrum/s2/icons/Copy';
import Edit from '@react-spectrum/s2/icons/Edit';
import Play from '@react-spectrum/s2/icons/Play';
import {patch, post, useApi} from '../api';
import {ago, plural} from '../format';
import {navigate} from '../router';
import {ErrorNote, Loading} from '../components/Page';
import {EngineOff} from '../flows/bits';
import {FlowCanvas, StepNode, toCanvas, WireEdge} from '../flows/FlowCanvas';
import {HooksPanel} from '../flows/Hooks';
import {flowName, FlowOne, FlowSummary, loadSteps, loadTypes, StepSpec, takesWords, triggerWords, Types} from '../flows/model';
import {ProblemList, RunDialog} from '../flows/RunDialog';
import {SpendBadge} from '../flows/Spend';
import {RunsTab} from './FlowsPage';
import '../flows/flows.css';

export default function WorkflowPage({id}: {id: string}) {
  return (
    <ReactFlowProvider>
      <WorkflowView id={id} />
    </ReactFlowProvider>
  );
}

function WorkflowView({id}: {id: string}) {
  let one = useApi<FlowOne>(`/api/flows/${encodeURIComponent(id)}`);
  let list = useApi<{flows: FlowSummary[]; runner: boolean}>('/api/flows');
  let [running, setRunning] = useState(false);
  let [steps, setSteps] = useState<StepSpec[] | null>(null);
  let [types, setTypes] = useState<Types | null>(null);
  let [nodes, setNodes, onNodesChange] = useNodesState<StepNode>([]);
  let [edges, setEdges] = useState<WireEdge[]>([]);
  useEffect(() => {
    loadSteps().then(setSteps, () => setSteps([]));
    loadTypes().then(setTypes, () => setTypes(null));
  }, []);
  let def = one.data?.flow || null;
  let specs = useMemo(() => new Map((steps || []).map(s => [s.kind, s])), [steps]);
  useEffect(() => {
    if (!def || !steps) {
      return;
    }
    let c = toCanvas(def, specs);
    setNodes(c.nodes);
    setEdges(c.edges);
  }, [def, steps]);

  let crumbs = (name: string) => (
    <div className="fu-crumbs"><a href="/workflows" onClick={e => {
      e.preventDefault();
      navigate('/workflows');
    }}>Workflows</a><span aria-hidden>›</span><span aria-current="page">{name}</span></div>
  );
  if (one.error) {
    return (
      <div className="fu-page">
        {crumbs(id)}
        {one.error.status === 404 ? (
          <div className="fu-empty"><h2>No workflow by that id</h2>
            <p>It may have been deleted (its file is kept in flows/.history/).</p>
            <Button variant="secondary" onPress={() => navigate('/workflows')}>Back to Workflows</Button></div>
        ) : <ErrorNote error={one.error} onRetry={one.reload} />}
      </div>
    );
  }
  if (!one.data || !def) {
    return <Loading />;
  }
  let builtin = one.data.builtin;
  let name = flowName({...def, builtin});
  let flows = list.data?.flows || [];
  let runner = list.data?.runner ?? true;
  let problems = one.data.problems || [];
  let triggers = def.triggers || [];
  let edit = `/workflows/${encodeURIComponent(id)}/edit`;
  let turn = async (on: boolean) => {
    try {
      await patch(`/api/flows/${encodeURIComponent(id)}`, {enabled: on});
      ToastQueue.positive(on ? `${name} is on: it runs by itself as its triggers say` : `${name} is off: it runs only when you start it`, {timeout: 3500});
      one.reload();
    } catch (e: any) {
      ToastQueue.negative(e?.message || String(e));
    }
  };
  let copy = async () => {
    try {
      let r = await post<{flow: {id: string}}>(`/api/flows/${encodeURIComponent(id)}/clone`, {title: `${name} (copy)`});
      ToastQueue.positive(`Made a copy: ${r.flow.id} (off until you turn it on)`, {timeout: 4000});
      navigate(`/workflows/${encodeURIComponent(r.flow.id)}`);
    } catch (e: any) {
      ToastQueue.negative(`The copy wasn’t made: ${e?.message || e}`);
    }
  };
  return (
    <div className="fu-page" data-width="full">
      <div className="fu-head">
        <div>
          {crumbs(name)}
          <h1 className="fu-h1" style={{display: 'flex', alignItems: 'center', gap: 12, flexWrap: 'wrap'}}>
            {name}
            {builtin ? <span className="fu-status" data-tone="info">Built in · read-only</span>
              : <span className="fu-status" data-tone={def.enabled ? 'good' : undefined}>{def.enabled ? 'On' : 'Off'}</span>}
            <SpendBadge flow={id} />
          </h1>
          <p className="fu-sub">{[id, `version ${def.version}`, takesWords(def.takes), `${plural(def.nodes.length, 'step')}`].join(' · ')}</p>
        </div>
        <div className="fu-secactions">
          <Button variant="accent" isDisabled={!runner || problems.length > 0} onPress={() => setRunning(true)}><Play /><Text>Run…</Text></Button>
          <Button variant="secondary" onPress={() => navigate(edit)}><Edit /><Text>{builtin ? 'See the canvas' : 'Edit on the canvas'}</Text></Button>
          <Button variant="secondary" onPress={copy}><Copy /><Text>Make a copy</Text></Button>
          {!builtin && <Button variant="secondary" onPress={() => turn(!def!.enabled)}>{def.enabled ? 'Turn off' : 'Turn on'}</Button>}
        </div>
      </div>
      {!runner && <EngineOff />}
      {problems.length > 0 && (
        <section className="fu-section" data-attn="high" aria-label="Problems">
          <div className="fu-sechead"><div><h2 className="fu-h2">{`${plural(problems.length, 'problem')} to fix`}</h2>
            <span className="fu-secdesc">It doesn’t run until they’re fixed: open the canvas to fix them.</span></div></div>
          <ProblemList problems={problems} />
        </section>
      )}
      <section className="fu-section" data-attn="high" aria-label="How it starts">
        <div className="fu-sechead"><div><h2 className="fu-h2">How it starts</h2>
          <span className="fu-secdesc">{def.enabled || builtin ? 'It runs by itself as these say, and any time you start it.' : 'It’s off: only you start it, until you turn it on. Change these on the canvas.'}</span></div></div>
        <ul className="fu-triggers">
          {triggers.length ? triggers.map(t => <li key={t}><b>{triggerWords(t, k => specs.get(k)?.title || k)}</b><code>{t}</code></li>)
            : <li><b>By hand only</b></li>}
        </ul>
      </section>
      <HooksPanel flows={flows.length ? flows : [{id, title: def.title, source: '', loaded: true, problems: []}]} flow={id} />
      <section className="fu-section" data-attn="medium" aria-label="Its steps">
        <div className="fu-sechead"><div><h2 className="fu-h2">Its steps</h2>
          <span className="fu-secdesc">As saved. Open the canvas to change them.</span></div></div>
        <div className="fu-runcanvas">
          <FlowCanvas nodes={nodes} edges={edges} label={`The steps of ${name}`} fitKey={`${id}-${def.version}`}
            info={{types, readOnly: true}} onNodesChange={onNodesChange} onNodeClick={() => navigate(edit)} onPaneClick={() => {}} />
        </div>
      </section>
      <section className="fu-section" data-attn="medium" data-flush aria-label="Its runs">
        <div className="fu-sechead"><div><h2 className="fu-h2">Its runs</h2>
          <span className="fu-secdesc">Open one to see each step’s inputs, outputs, times, errors and tries, to retry or to replay from a step.</span></div></div>
        <RunsTab flows={flows} only={id} />
      </section>
      {(one.data.history || []).length > 0 && (
        <section className="fu-section" data-attn="low" aria-label="Versions">
          <div className="fu-sechead"><div><h2 className="fu-h2">Earlier versions</h2>
            <span className="fu-secdesc">Every saved version is kept; open one on the canvas to look at it or bring it back.</span></div></div>
          <ul className="fu-triggers">
            {one.data.history.slice().reverse().map(h => (
              <li key={h.version}><a href={`${edit}?version=${h.version}`} onClick={e => {
                e.preventDefault();
                navigate(`${edit}?version=${h.version}`);
              }}>{`Version ${h.version}`}</a><span className="fu-muted">{ago(h.at)}</span></li>
            ))}
          </ul>
        </section>
      )}
      <DialogContainer onDismiss={() => setRunning(false)}>
        {running && <RunDialog flow={id} name={name} builtin={builtin} />}
      </DialogContainer>
    </div>
  );
}
