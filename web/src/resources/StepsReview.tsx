// A recording's steps on screen (SC.6, ADR-055): the person labels the session's task, then checks each step a vision
// model inferred between two keyframes ("Actions on screen") and corrects it. Reviewed steps become rows for
// computer-use models (the flow "Dataset: screen actions"). Everything here is also in the API:
// GET /api/resources/{id}/actions, PUT …/task, PUT …/actions/{key}.
import {useEffect, useState} from 'react';
import {put, useApi} from '../api';
import {clock} from '../format';
import {ErrorNote, Loading} from '../components/Page';
import './resources.css';

interface Item {text: string; label: string; target?: string; typed?: string; keys?: string; direction?: string; box?: number[] | null}
interface Side {changed: string | null; app: string | null; confidence?: number | null; items: Item[] | null}
interface Pair {
  key: string; t0: number | null; t1: number | null;
  from: {key: string | null; url: string | null}; to: {key: string; url: string | null};
  inferred: Side | null; reviewed: Side | null; final: Side | null;
}
interface Steps {resource: string; task: string | null; pairs: Pair[]; reviewed: number}

/** An action as one line, the way the person edits it: `click "Save"`, `type "4721" in "Invoice"`, `key cmd+s`. */
export function lineOf(i: Item): string {
  return i.text || i.label;
}

const unq = (s: string) => s.trim().replace(/^"(.*)"$/, '$1');

/** A line back as an action ({type, target, text, keys, direction}); empty lines are none. */
export function actionOf(line: string): Record<string, string> | null {
  let l = line.trim();
  if (!l) {
    return null;
  }
  let m = /^(double click|right click|\S+)\s*(.*)$/i.exec(l);
  let type = (m?.[1] || l).toLowerCase().replace(' ', '_');
  let rest = (m?.[2] || '').trim();
  let out: Record<string, string> = {type};
  let inAt = rest.search(/\s+in\s+"/);
  if (inAt >= 0) {
    out.target = unq(rest.slice(inAt).replace(/^\s+in\s+/, ''));
    rest = rest.slice(0, inAt);
  }
  if (type === 'type') {
    out.text = unq(rest);
  } else if (type === 'key') {
    out.keys = rest;
  } else if (type === 'scroll' && /^(up|down|left|right)$/i.test(rest)) {
    out.direction = rest.toLowerCase();
  } else if (rest) {
    let dir = /^(.*?)\s+(up|down|left|right)$/i.exec(rest);
    if (dir && (type === 'drag' || type === 'scroll')) {
      out.target = unq(dir[1]);
      out.direction = dir[2].toLowerCase();
    } else {
      out.target = unq(rest);
    }
  }
  return out;
}

export function StepsReview({target, onSeek}: {target: string; onSeek?: (t: number) => void}) {
  let res = useApi<Steps>(`/api/resources/${target}/actions`);
  let [task, setTask] = useState('');
  let [saved, setSaved] = useState<string | null>(null);
  let [error, setError] = useState<string | null>(null);
  useEffect(() => setTask(res.data?.task || ''), [res.data?.task]);
  if (res.error) {
    return <ErrorNote error={res.error} onRetry={res.reload} />;
  }
  let s = res.data;
  if (!s) {
    return <Loading />;
  }
  let saveTask = async () => {
    try {
      await put(`/api/resources/${target}/task`, {task});
      setSaved('Task saved.');
      res.reload();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  };
  return (
    <div className="fu-steps">
      <form className="fu-steps-task" onSubmit={e => { e.preventDefault(); saveTask(); }}>
        <label htmlFor="fu-task">What is the person doing in this recording?</label>
        <input id="fu-task" autoFocus={!s.task} value={task} placeholder="File this month's invoices in the accounts app"
          onChange={e => { setTask(e.target.value); setSaved(null); }} />
        <button type="submit" disabled={task.trim() === (s.task || '')}>Save task</button>
        {saved && <span className="fu-muted">{saved}</span>}
      </form>
      {error && <ErrorNote error={error} />}
      {s.pairs.length === 0
        ? <p className="fu-muted">No steps yet. Run the flow "Actions on screen (vision model)" on this video: a vision model (Settings › Models) says what happened between each two keyframes, and the steps show up here for you to check.</p>
        : <p className="fu-muted">{`${s.reviewed} of ${s.pairs.length} steps checked. Each line is one action: click "Save", type "4721" in "Invoice", key cmd+s, scroll down. Cmd+Enter saves.`}</p>}
      <ol className="fu-steps-list">
        {s.pairs.map(p => <StepRow key={p.key} target={target} pair={p} onSaved={res.reload} onSeek={onSeek} />)}
      </ol>
    </div>
  );
}

function StepRow({target, pair, onSaved, onSeek}: {target: string; pair: Pair; onSaved: () => void; onSeek?: (t: number) => void}) {
  let shown = pair.final;
  let start = (shown?.items || []).map(lineOf).join('\n');
  let [lines, setLines] = useState(start);
  let [changed, setChanged] = useState(shown?.changed || '');
  let [error, setError] = useState<string | null>(null);
  useEffect(() => { setLines(start); setChanged(shown?.changed || ''); }, [start, shown?.changed]);
  let save = async () => {
    try {
      await put(`/api/resources/${target}/actions/${encodeURIComponent(pair.key)}`, {
        changed, app: shown?.app || null, actions: lines.split('\n').map(actionOf).filter(Boolean),
      });
      setError(null);
      onSaved();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  };
  let edited = lines !== start || changed !== (shown?.changed || '');
  return (
    <li className="fu-step" data-reviewed={pair.reviewed ? true : undefined}>
      <div className="fu-step-shots">
        {pair.from.url && <img src={pair.from.url} alt={`Before, at ${clock(pair.t0 ?? 0)}`} />}
        <span aria-hidden>→</span>
        {pair.to.url && <img src={pair.to.url} alt={`After, at ${clock(pair.t1 ?? 0)}`} />}
      </div>
      <div className="fu-step-body">
        <div className="fu-muted">
          {pair.t1 != null && (onSeek ? <button type="button" className="fu-linkish" onClick={() => onSeek(pair.t0 ?? pair.t1!)}>{`${clock(pair.t0 ?? 0)} → ${clock(pair.t1)}`}</button> : `${clock(pair.t0 ?? 0)} → ${clock(pair.t1)}`)}
          {shown?.app ? ` · ${shown.app}` : ''}{pair.reviewed ? ' · checked by you' : ' · the model\'s guess'}
        </div>
        <input aria-label="What changed" value={changed} onChange={e => setChanged(e.target.value)} />
        <textarea aria-label="The actions, one a line" rows={Math.max(2, lines.split('\n').length)} value={lines}
          onChange={e => setLines(e.target.value)}
          onKeyDown={e => { if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) { e.preventDefault(); save(); } }} />
        <div className="fu-step-do">
          <button type="button" onClick={save}>{edited ? 'Save' : pair.reviewed ? 'Saved' : 'Looks right'}</button>
          {pair.reviewed && pair.inferred && <span className="fu-muted">{`The model said: ${(pair.inferred.items || []).map(lineOf).join('; ') || 'no actions'}`}</span>}
        </div>
        {error && <ErrorNote error={error} />}
      </div>
    </li>
  );
}
