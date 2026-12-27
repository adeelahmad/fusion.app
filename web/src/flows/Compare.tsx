// Comparing two workflows (ADR-079 part 3), Automate › Compare workflows: a workflow and its shadow, two A/B variants, or any
// two. For each score their nodes keep (a node's "score") or people and agents give (POST /api/flows/scores): how many,
// the mean, lowest and highest per workflow, and over the files both scored, how often B was higher; and for nodes both
// have, how often they put out the same thing for the same file. Agents read the same at GET /api/flows/compare, and
// the scores as rows for an eval set at GET /api/flows/scores?format=jsonl.

import {useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {useApi} from '../api';
import {ErrorNote, Loading} from '../components/Page';
import {flowName, type FlowSummary} from './model';

interface Stats {n: number; mean: number; min: number; max: number}

interface Compared {
  a: string;
  b: string;
  scores: {name: string; a?: Stats; b?: Stats; paired?: {n: number; mean_diff: number; b_higher: number; b_lower: number; same: number}}[];
  outputs: {node: string; n: number; same: number}[];
}

const SPANS: [string, string][] = [['24', 'Last day'], ['168', 'Last week'], ['720', 'Last 30 days'], ['8760', 'Last year']];

function num(v: number | undefined): string {
  if (v == null) {
    return '—';
  }
  return Math.abs(v) >= 100 ? v.toFixed(0) : Math.abs(v) >= 1 ? v.toFixed(2) : v.toFixed(3);
}

/** A pair to start from: a shadow and its flow, or two variants of a group. */
function suggested(flows: FlowSummary[]): [string, string] {
  let any = flows as (FlowSummary & {shadow_of?: string; variant?: {group: string}})[];
  let s = any.find(f => f.shadow_of);
  if (s?.shadow_of) {
    return [s.shadow_of, s.id];
  }
  let v = any.filter(f => f.variant);
  for (let f of v) {
    let other = v.find(g => g.id !== f.id && g.variant?.group === f.variant?.group);
    if (other) {
      return [f.id, other.id];
    }
  }
  return [flows[0]?.id || '', flows[1]?.id || ''];
}

export function CompareTab({flows}: {flows: FlowSummary[]}) {
  let [first, second] = suggested(flows);
  let [a, setA] = useState(first);
  let [b, setB] = useState(second);
  let [hours, setHours] = useState('168');
  let ready = a && b && a !== b;
  let c = useApi<Compared>(ready ? `/api/flows/compare?a=${encodeURIComponent(a)}&b=${encodeURIComponent(b)}&hours=${hours}` : null);
  let pick = (label: string, value: string, set: (v: string) => void) => (
    <Picker label={label} value={value} onChange={k => set(String(k ?? ''))} styles={style({width: 260})}>
      {flows.map(f => <PickerItem key={f.id} id={f.id}>{flowName(f)}</PickerItem>)}
    </Picker>
  );
  let name = (id: string) => flowName(flows.find(f => f.id === id) || {id, title: id} as FlowSummary);
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 16})}>
      <p className="fu-sub">Compare two workflows on the same files: a workflow and its shadow (a copy that runs beside it and changes nothing), two A/B variants, or any two. Scores come from a node’s “score” or from people and agents (POST /api/flows/scores).</p>
      <div className={style({display: 'flex', gap: 8, alignItems: 'end', flexWrap: 'wrap'})}>
        {pick('A', a, setA)}
        {pick('B', b, setB)}
        <Picker label="Time" value={hours} onChange={k => setHours(String(k))} styles={style({width: 160})}>
          {SPANS.map(([k, l]) => <PickerItem key={k} id={k}>{l}</PickerItem>)}
        </Picker>
        <Button variant="secondary" isDisabled={!ready} onPress={c.reload}>Refresh</Button>
        <Button variant="secondary" isDisabled={!b}
          onPress={() => window.open(`/api/flows/scores?format=jsonl&flow=${encodeURIComponent(b)}&limit=100000`, '_blank')}>Download B’s scores (JSONL)</Button>
      </div>
      {!ready ? <p className="fu-sub">Pick two different workflows.</p> : (
        <>
          <ErrorNote error={c.error} onRetry={c.reload} />
          {!c.data ? <Loading /> : (
            <>
              <section className="fu-section" aria-label="Scores">
                <h2 className="fu-h2">Scores</h2>
                {c.data.scores.length === 0 ? <p className="fu-sub">No scores in this time. Give a node a score in the workflow’s JSON ({'"score": {"name": "wer", "from": "wer"}'}) or send one with POST /api/flows/scores.</p> : (
                  <table className="fu-table">
                    <thead><tr><th>Score</th><th>{`A: ${name(a)}`}</th><th>{`B: ${name(b)}`}</th><th>Same files</th><th>B − A</th><th>B higher / lower / same</th></tr></thead>
                    <tbody>
                      {c.data.scores.map(s => (
                        <tr key={s.name}>
                          <td className="fu-mono">{s.name}</td>
                          <td>{s.a ? `${num(s.a.mean)} (${s.a.n}, ${num(s.a.min)}–${num(s.a.max)})` : '—'}</td>
                          <td>{s.b ? `${num(s.b.mean)} (${s.b.n}, ${num(s.b.min)}–${num(s.b.max)})` : '—'}</td>
                          <td>{s.paired?.n ?? 0}</td>
                          <td data-tone={s.paired ? (s.paired.mean_diff > 0 ? 'good' : s.paired.mean_diff < 0 ? 'bad' : undefined) : undefined}>{s.paired ? num(s.paired.mean_diff) : '—'}</td>
                          <td>{s.paired ? `${s.paired.b_higher} / ${s.paired.b_lower} / ${s.paired.same}` : '—'}</td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                )}
                <p className="fu-sub">Mean (how many, lowest–highest). “Same files” pairs each file’s latest score in both; whether higher is better depends on the score.</p>
              </section>
              <section className="fu-section" aria-label="Outputs">
                <h2 className="fu-h2">Same outputs</h2>
                {c.data.outputs.length === 0 ? <p className="fu-sub">No node of the same name finished for the same file in both.</p> : (
                  <table className="fu-table">
                    <thead><tr><th>Node</th><th>Files in both</th><th>Same output</th></tr></thead>
                    <tbody>
                      {c.data.outputs.map(o => (
                        <tr key={o.node}><td className="fu-mono">{o.node}</td><td>{o.n}</td><td>{`${o.same} (${o.n ? Math.round((100 * o.same) / o.n) : 0}%)`}</td></tr>
                      ))}
                    </tbody>
                  </table>
                )}
              </section>
            </>
          )}
        </>
      )}
    </div>
  );
}
