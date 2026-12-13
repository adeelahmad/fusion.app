// Debugging a run: the Steps table (each step's items taken together: how many in each state, tries, how long they
// took, the latest error) and the inspector of one item (what it was given and put out, when it started and how long
// it took, its tries, crashes and error), with Retry and Replay from here. GET /api/flows/runs/{run}/steps,
// GET .../items/{item}, POST .../retry, POST .../items/{item}/replay.
import {useEffect, useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Content} from '@react-spectrum/s2/Content';
import {Dialog} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {get, post} from '../api';
import {dateTime, plural} from '../format';
import {Loading} from '../components/Page';
import {ItemPill} from './bits';
import {failureWords, ItemInfo, plainWords, seconds, StepStats} from './model';
import './flows.css';

/** How long an item took (finished items), or has been going (running ones). */
export function itemTook(it: Pick<ItemInfo, 'started' | 'updated' | 'state'>): string {
  if (!it.started) {
    return '';
  }
  if (it.state === 'running') {
    return `going ${seconds(Date.now() / 1000 - it.started)}`;
  }
  if (it.state === 'done' || it.state === 'failed') {
    return seconds(Math.max(0, it.updated - it.started));
  }
  return '';
}

export function StepsTable({stats, names, active, onStep, onInspect}: {
  stats: StepStats[];
  names: Record<string, string>;
  active: string;
  onStep: (node: string) => void;
  onInspect: (item: number) => void;
}) {
  if (!stats.length) {
    return <span className="fu-muted">No step has items yet.</span>;
  }
  let order = Object.keys(names);
  let sorted = [...stats].sort((a, b) => (order.indexOf(a.node) + 1 || 999) - (order.indexOf(b.node) + 1 || 999));
  return (
    <div className="fu-rscroll">
      <table className="fu-items fu-steptable" aria-label="Steps">
        <thead><tr>
          <th>Step</th><th>Items</th><th>Done</th><th>Failed</th><th>Waiting or to try again</th><th>Tries</th><th>Each took</th><th>Longest</th><th>Latest error</th>
        </tr></thead>
        <tbody>
          {sorted.map(s => {
            let st = s.states || {};
            let later = (st.retry || 0) + (st.blocked || 0) + (st.waiting || 0) + (st.ready || 0) + (st.running || 0);
            return (
              <tr key={s.node} data-selected={active === s.node || undefined} data-state={st.failed ? 'failed' : later ? 'running' : 'done'}
                style={{cursor: 'pointer'}} onClick={() => onStep(s.node)}>
                <td>{names[s.node] || s.node}<div className="fu-why fu-mono">{s.node}</div></td>
                <td>{s.items.toLocaleString()}</td>
                <td>{(st.done || 0).toLocaleString()}{st.skipped ? <div className="fu-why">{`${st.skipped} skipped`}</div> : null}</td>
                <td>{(st.failed || 0).toLocaleString()}</td>
                <td>{later.toLocaleString()}</td>
                <td>{s.tries.toLocaleString()}{s.retried ? <div className="fu-why">{`${plural(s.retried, 'item')} tried again`}</div> : null}
                  {s.crashes ? <div className="fu-why">{`${plural(s.crashes, 'crash', 'crashes')}`}</div> : null}</td>
                <td>{s.timed ? seconds(s.mean_s) : '—'}<div className="fu-why">{s.timed ? `on average, ${s.timed} timed` : ''}</div></td>
                <td>{s.timed ? seconds(s.max_s) : '—'}</td>
                <td>{s.error ? (
                  <button type="button" className="fu-link" style={{textAlign: 'left'}} onClick={e => {
                    e.stopPropagation();
                    s.error_item != null && onInspect(s.error_item);
                  }}>{plainWords(s.error).slice(0, 140)}</button>
                ) : ''}</td>
              </tr>
            );
          })}
        </tbody>
      </table>
    </div>
  );
}

interface Values {
  item: number;
  inputs: unknown;
  outputs: unknown;
  replay: boolean;
}

function Json({label, value}: {label: string; value: unknown}) {
  let empty = value == null || (typeof value === 'object' && Object.keys(value as object).length === 0);
  return (
    <div className="fu-inspectblock">
      <b>{label}</b>
      {empty ? <span className="fu-muted">Nothing</span> : <pre className="fu-jsonview">{JSON.stringify(value, null, 2)}</pre>}
    </div>
  );
}

export function InspectDialog({run, item, name, resourceName, onChanged}: {
  run: string;
  item: ItemInfo | null;
  /** The item's id when it isn't loaded (from the Steps table's latest error). */
  name: string;
  resourceName: string;
  onChanged: () => void;
}) {
  let [it, setIt] = useState<ItemInfo | null>(item);
  let [values, setValues] = useState<Values | null>(null);
  let [error, setError] = useState('');
  let [busy, setBusy] = useState('');
  let id = item?.id;
  useEffect(() => {
    setIt(item);
  }, [item]);
  useEffect(() => {
    if (id == null) {
      return;
    }
    get<Values>(`/api/flows/runs/${encodeURIComponent(run)}/items/${id}`).then(setValues, e => setError(e?.message || String(e)));
  }, [run, id]);
  let act = async (what: 'retry' | 'replay', close: () => void) => {
    if (!it) {
      return;
    }
    setBusy(what);
    try {
      if (what === 'retry') {
        let r = await post<{retried: number}>(`/api/flows/runs/${encodeURIComponent(run)}/retry`, {ids: [it.id]});
        ToastQueue.positive(r.retried ? `Item ${it.id} tries again` : 'Nothing to try again', {timeout: 3000});
      } else {
        let r = await post<{item: number}>(`/api/flows/runs/${encodeURIComponent(run)}/items/${it.id}/replay`, {});
        ToastQueue.positive(`Replaying from ${name}: item ${r.item} and the steps after it run again`, {timeout: 4000});
      }
      onChanged();
      close();
    } catch (e: any) {
      ToastQueue.negative(e?.message || String(e), {timeout: 6000});
    } finally {
      setBusy('');
    }
  };
  return (
    <Dialog size="L">
      {({close}) => (
        <>
          <Heading slot="title">{`${name}, item #${id ?? '?'}`}</Heading>
          <Content>
            {!it ? <Loading /> : (
              <div className="fu-inspect">
                <dl className="fu-facts">
                  <dt>Resource</dt><dd>{resourceName}</dd>
                  <dt>State</dt><dd><ItemPill state={it.state} />{failureWords(it) && <span className="fu-why">{` ${plainWords(failureWords(it))}`}</span>}</dd>
                  <dt>Made</dt><dd>{dateTime(it.created)}</dd>
                  <dt>Last try started</dt><dd>{it.started ? dateTime(it.started) : 'Not yet'}</dd>
                  <dt>Took</dt><dd>{itemTook(it) || '—'}</dd>
                  <dt>Tries</dt><dd>{`${it.attempt}${it.crashes ? `, ${plural(it.crashes, 'crash', 'crashes')}` : ''}`}{it.next_at ? ` · next ${dateTime(it.next_at)}` : ''}</dd>
                  <dt>Lane</dt><dd className="fu-mono">{it.lane}</dd>
                  {it.memo && <><dt>Done before</dt><dd className="fu-mono" title="The memo key: the same work on the same bytes isn't done twice">{it.memo.slice(0, 24)}</dd></>}
                  {values?.replay && <><dt>Replay</dt><dd>Runs again past the memo</dd></>}
                </dl>
                {it.error && <pre className="fu-jsonview fu-err">{it.error}</pre>}
                {error && <span className="fu-muted">{error}</span>}
                {!values && !error ? <Loading /> : values && (
                  <div className="fu-inspectcols">
                    <Json label="Given (inputs)" value={values.inputs} />
                    <Json label="Put out (outputs)" value={values.outputs} />
                  </div>
                )}
              </div>
            )}
          </Content>
          <ButtonGroup>
            <Button variant="secondary" onPress={close}>Close</Button>
            {it && ['failed', 'cancelled', 'retry', 'blocked'].includes(it.state) && (
              <Button variant="secondary" isPending={busy === 'retry'} onPress={() => act('retry', close)}>Retry it</Button>
            )}
            {it && !it.shard && ['done', 'failed', 'cancelled', 'skipped'].includes(it.state) && (
              <Button variant="accent" isPending={busy === 'replay'} onPress={() => act('replay', close)}>Replay from here</Button>
            )}
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}
