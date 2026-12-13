// One resource's path through a run, drawn with Rivet's workflow visualizer (vendor/rivet-workflow, Apache-2.0): each
// step's state, tries and why it stopped; select a step to see what it was given and put out, and replay from it (that
// step and the ones after it run again for this resource, past the memo). GET /api/flows/runs/{run}/items?resource=,
// GET .../items/{item}, POST .../items/{item}/replay.
import {useCallback, useEffect, useMemo, useState} from 'react';
import {Background, BackgroundVariant, Controls, type NodeMouseHandler, ReactFlow, ReactFlowProvider, useNodesInitialized, useReactFlow} from '@xyflow/react';
import '@xyflow/react/dist/style.css';
import {Button} from '@react-spectrum/s2/Button';
import {Text} from '@react-spectrum/s2/Text';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import Refresh from '@react-spectrum/s2/icons/Refresh';
import {ApiError, get, post, qs} from '../api';
import {dateTime} from '../format';
import {workflowHistoryToXYFlow} from '../vendor/rivet-workflow/workflow-to-xyflow';
import {statusColor, type WorkflowNodeData, workflowNodeTypes} from '../vendor/rivet-workflow/xyflow-nodes';
import '../vendor/rivet-workflow/rivet.css';
import {byNode, entryStatus, toHistory} from './trace';
import {failureWords, FlowDef, itemState, ItemInfo, plainWords} from './model';
import {ErrorNote, Loading} from '../components/Page';

interface Values {
  inputs: unknown;
  outputs: unknown;
  replay: boolean;
}

export function RunTrace(props: {
  run: string;
  def: FlowDef;
  names: Record<string, string>;
  resource: number;
  resourceName: string;
  /** Bumped when the run changes (live events), to look again. */
  tick: number;
  /** Called after a replay starts. */
  onReplayed?: () => void;
}) {
  return (
    <ReactFlowProvider>
      <Trace {...props} />
    </ReactFlowProvider>
  );
}

function Trace({run, def, names, resource, resourceName, tick, onReplayed}: Parameters<typeof RunTrace>[0]) {
  let [items, setItems] = useState<ItemInfo[] | null>(null);
  let [error, setError] = useState<ApiError | null>(null);
  let [chosen, setChosen] = useState<string | null>(null);
  let [values, setValues] = useState<Values | null>(null);
  let [busy, setBusy] = useState(false);

  let load = useCallback(async () => {
    try {
      let r = await get<{items: ItemInfo[]}>(`/api/flows/runs/${encodeURIComponent(run)}/items${qs({resource: `x${resource}`, limit: 1000})}`);
      setItems(r.items);
      setError(null);
    } catch (e: any) {
      setError(e instanceof ApiError ? e : new ApiError(String(e), 0));
    }
  }, [run, resource]);
  useEffect(() => {
    load();
  }, [load, tick]);

  let found = useMemo(() => byNode(items || []), [items]);
  let history = useMemo(() => toHistory(def, items || [], names, resourceName), [def, items, names, resourceName]);
  let {nodes, edges} = useMemo(() => workflowHistoryToXYFlow(history), [history]);
  // the chosen step's item now (a replay makes a new one)
  let node = chosen;
  let item = node ? found.get(node) || null : null;
  useEffect(() => {
    setValues(null);
    if (!item) {
      return;
    }
    let alive = true;
    get<Values>(`/api/flows/runs/${encodeURIComponent(run)}/items/${item.id}`).then(v => alive && setValues(v), () => {});
    return () => {
      alive = false;
    };
  }, [run, item?.id, item?.state]);

  let onNodeClick: NodeMouseHandler = useCallback((_e, n) => {
    if (n.type !== 'workflow') {
      return;
    }
    let d = n.data as WorkflowNodeData;
    let id = d.entryId || '';
    let picked = id.startsWith('none:') ? id.slice(5) : (items || []).find(i => String(i.id) === id)?.node;
    picked && setChosen(picked);
  }, [items]);

  let going = (items || []).some(i => !['done', 'cached', 'skipped', 'failed', 'cancelled'].includes(i.state));
  let replay = async () => {
    if (!item) {
      return;
    }
    setBusy(true);
    try {
      await post(`/api/flows/runs/${encodeURIComponent(run)}/items/${item.id}/replay`, {});
      ToastQueue.positive(`Replaying from ${names[item.node] || item.node}: it and the steps after it run again for ${resourceName}`, {timeout: 4000});
      await load();
      onReplayed?.();
    } catch (e: any) {
      ToastQueue.negative(e?.message || String(e), {timeout: 6000});
      load();
    } finally {
      setBusy(false);
    }
  };

  if (error) {
    return <ErrorNote error={error} onRetry={load} />;
  }
  if (!items) {
    return <Loading />;
  }
  let st = item ? entryStatus(item.state) : 'pending';
  let why = item ? plainWords(failureWords(item)) : '';
  return (
    <div className="rv-trace" data-nodetail={!node || undefined}>
      <div style={{minHeight: 0, height: '100%'}}>
        <Graph nodes={nodes} edges={edges} onNodeClick={onNodeClick} onPaneClick={() => setChosen(null)}
          label={`${resourceName} through ${def.title || def.id}`} />
      </div>
      {node && (
        <aside className="rv-detail" aria-label="The chosen step">
          <div className="rv-tracebar" style={{justifyContent: 'space-between'}}>
            <h3>{names[node] || node}</h3>
            <Button size="S" variant="secondary" fillStyle="outline" onPress={() => setChosen(null)} aria-label="Close">Close</Button>
          </div>
          <dl className="rv-kv">
            <dt>State</dt><dd style={{color: statusColor(st)}}>{item ? itemState(item.state) : 'Not reached'}</dd>
            {item && <><dt>Item</dt><dd>{`#${item.id}${values?.replay ? ' (replayed)' : ''}`}</dd></>}
            {item && item.attempt > 0 && <><dt>Tries</dt><dd>{item.attempt}{item.crashes ? `, ${item.crashes} crash${item.crashes > 1 ? 'es' : ''}` : ''}</dd></>}
            {item && <><dt>Made</dt><dd>{dateTime(item.created)}</dd><dt>Changed</dt><dd>{dateTime(item.updated)}</dd></>}
          </dl>
          {why && <div style={{color: st === 'failed' ? '#ef4444' : undefined, fontSize: 13}}>{why}</div>}
          {!item && <p className="rv-muted" style={{margin: 0, fontSize: 13}}>This resource didn’t come to this step: a step before it was skipped, failed, or hasn’t finished.</p>}
          {values && <Json title="Given" value={values.inputs} />}
          {values && <Json title="Put out" value={values.outputs} />}
          {item && (
            <div className="rv-tracebar">
              <Button variant="secondary" isPending={busy} isDisabled={going} onPress={replay}>
                <Refresh /><Text>Replay from this step</Text>
              </Button>
              <span className="rv-muted" style={{fontSize: 12}}>
                {going ? 'This resource is still going through the run: replay it once it has finished.'
                  : 'This step and the ones after it run again for this resource, without reusing earlier results.'}
              </span>
            </div>
          )}
        </aside>
      )}
    </div>
  );
}

function Json({title, value}: {title: string; value: unknown}) {
  let empty = value == null || (typeof value === 'object' && !Array.isArray(value) && !Object.keys(value as object).length);
  return (
    <div>
      <div className="rv-muted" style={{fontSize: 12, marginBottom: 4}}>{title}</div>
      {empty ? <span className="rv-muted" style={{fontSize: 12}}>Nothing</span> : <pre className="rv-json">{JSON.stringify(value, null, 2)}</pre>}
    </div>
  );
}

function Graph({nodes, edges, onNodeClick, onPaneClick, label}: {
  nodes: ReturnType<typeof workflowHistoryToXYFlow>['nodes'];
  edges: ReturnType<typeof workflowHistoryToXYFlow>['edges'];
  onNodeClick: NodeMouseHandler;
  onPaneClick: () => void;
  label: string;
}) {
  let {fitView} = useReactFlow();
  let ready = useNodesInitialized();
  useEffect(() => {
    if (ready && nodes.length) {
      void fitView({duration: 200, padding: 0.2});
    }
  }, [fitView, nodes, ready]);
  return (
    <ReactFlow nodes={nodes} edges={edges} nodeTypes={workflowNodeTypes} fitView panOnScroll panOnDrag edgesFocusable={false}
      onNodeClick={onNodeClick} onPaneClick={onPaneClick} nodesDraggable={false} nodesConnectable={false} edgesReconnectable={false}
      proOptions={{hideAttribution: true}} aria-label={label}>
      <Background variant={BackgroundVariant.Dots} gap={16} size={1} />
      <Controls showInteractive={false} />
    </ReactFlow>
  );
}
