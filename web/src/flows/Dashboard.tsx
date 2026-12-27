// The workflow engine's dashboard (ADR-079 part 2), Automate › How runs went: runs, failures, throughput, how long steps
// take and how many wait, over the last hour, day or week, for every workflow or one; the steps that fail most and
// the latest errors; and bulk actions over a time range (try the failed items again, cancel, run again). Workflows ›
// Events lists the events the engine heard. Agents read the same numbers at GET /api/flows/metrics.

import {useMemo, useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {ApiError, post, useApi} from '../api';
import {ago, dateTime, duration, plural} from '../format';
import {navigate} from '../router';
import {ErrorNote, Loading} from '../components/Page';
import {flowName, type FlowSummary} from './model';

export interface Point {
  t: number;
  started: number;
  done: number;
  failed: number;
  retried: number;
  ms_avg: number | null;
  ms_max: number | null;
  wait_ms_avg: number | null;
  ready: number | null;
  running: number | null;
  waiting: number | null;
}

export interface Metrics {
  from: number;
  to: number;
  bucket: number;
  series: Point[];
  totals: {runs: number; done: number; failed: number; cancelled: number; skipped: number; retried: number; ms_avg: number | null; ms_max: number | null};
  now: {ready: number; running: number; waiting: number; retry: number; blocked: number; runs_active: number};
  steps: {flow: string; node: string; step: string; done: number; failed: number; ms_avg: number | null; ms_max: number | null; last_error: string | null}[];
  errors: {at: number; run: string; item: number; flow: string; node: string; resource: number; error: string}[];
}

const RANGES: [string, string, number, number][] = [
  ['1h', 'Last hour', 3600, 60],
  ['24h', 'Last 24 hours', 86400, 3600],
  ['7d', 'Last 7 days', 7 * 86400, 6 * 3600],
  ['30d', 'Last 30 days', 30 * 86400, 86400],
];

function ms(v: number | null | undefined): string {
  if (v == null) {
    return '—';
  }
  return v < 1000 ? `${Math.round(v)} ms` : duration(v / 1000);
}

/** One measure over time: thin bars from the baseline, a hover tooltip per bar, one colour (the title names it). */
export function Bars({points, value, label, tone, fmt}: {
  points: Point[]; value: (p: Point) => number | null; label: string; tone?: 'bad'; fmt?: (v: number) => string;
}) {
  let [hover, setHover] = useState<number | null>(null);
  let W = 560, H = 120, pad = 22;
  let vals = points.map(value);
  let max = Math.max(1, ...vals.map(v => v ?? 0));
  let bw = points.length ? (W - pad) / points.length : 0;
  let color = tone === 'bad' ? 'var(--fu-bad)' : 'var(--fu-accent)';
  let show = fmt || ((v: number) => String(Math.round(v * 10) / 10));
  let h = hover != null ? points[hover] : null;
  return (
    <figure className="fu-chart" aria-label={label}>
      <figcaption><b>{label}</b>{h ? <span>{` · ${dateTime(h.t)}: ${vals[hover!] == null ? '—' : show(vals[hover!]!)}`}</span>
        : <span>{` · most ${show(max === 1 && vals.every(v => !v) ? 0 : max)}`}</span>}</figcaption>
      <svg viewBox={`0 0 ${W} ${H}`} role="img" aria-label={`${label} over time, most ${show(max)}`} onMouseLeave={() => setHover(null)}>
        <line x1={pad} x2={W} y1={H - 14} y2={H - 14} stroke="var(--fu-line)" strokeWidth={1} />
        <text x={0} y={10} fontSize={10} fill="var(--fu-ink-2, currentColor)">{show(max)}</text>
        {points.map((p, i) => {
          let v = vals[i] ?? 0;
          let bh = ((H - 24) * v) / max;
          return (
            <g key={p.t} onMouseEnter={() => setHover(i)}>
              <rect x={pad + i * bw} y={0} width={bw} height={H - 14} fill="transparent" />
              {v > 0 && <rect x={pad + i * bw + 1} y={H - 14 - bh} width={Math.max(1, bw - 2)} height={bh} rx={Math.min(4, bw / 3)}
                fill={color} opacity={hover == null || hover === i ? 1 : 0.55} />}
            </g>
          );
        })}
      </svg>
    </figure>
  );
}

function Tile({label, value, sub, tone}: {label: string; value: string; sub?: string; tone?: 'bad' | 'good'}) {
  return (
    <div className="fu-tile" data-tone={tone}>
      <span className="fu-tile-label">{label}</span>
      <span className="fu-tile-value">{value}</span>
      {sub && <span className="fu-tile-sub">{sub}</span>}
    </div>
  );
}

export function DashboardTab({flows}: {flows: FlowSummary[]}) {
  let [range, setRange] = useState('24h');
  let [flow, setFlow] = useState('');
  let [busy, setBusy] = useState<string | null>(null);
  let r = RANGES.find(x => x[0] === range) || RANGES[1];
  let q = new URLSearchParams({hours: String(r[2] / 3600), bucket: String(r[3])});
  if (flow) {
    q.set('flow', flow);
  }
  let m = useApi<Metrics>(`/api/flows/metrics?${q}`);
  let names = useMemo(() => new Map(flows.map(f => [f.id, flowName(f)])), [flows]);
  let d = m.data;
  let bulk = async (action: 'retry' | 'cancel' | 'rerun') => {
    setBusy(action);
    try {
      let since = Date.now() / 1000 - r[2];
      let res = await post<{runs: string[]; count: number; message: string}>('/api/flows/bulk', {action, flow: flow || undefined, since, states: ['failed']});
      ToastQueue.positive(res.message, {timeout: 4000});
      m.reload();
    } catch (e) {
      ToastQueue.negative(e instanceof ApiError ? e.message : String(e), {timeout: 6000});
    } finally {
      setBusy(null);
    }
  };
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 16})}>
      <div className={style({display: 'flex', gap: 8, alignItems: 'end', flexWrap: 'wrap'})}>
        <Picker label="Workflow" value={flow} onChange={k => setFlow(String(k ?? ''))} styles={style({width: 260})}>
          {[<PickerItem key="all" id="">Every workflow</PickerItem>, ...flows.map(f => <PickerItem key={f.id} id={f.id}>{flowName(f)}</PickerItem>)]}
        </Picker>
        <Picker label="Time" value={range} onChange={k => setRange(String(k))} styles={style({width: 180})}>
          {RANGES.map(([k, l]) => <PickerItem key={k} id={k}>{l}</PickerItem>)}
        </Picker>
        <Button variant="secondary" onPress={m.reload}>Refresh</Button>
      </div>
      <ErrorNote error={m.error} onRetry={m.reload} />
      {!d ? <Loading /> : (
        <>
          <div className="fu-tiles">
            <Tile label="Runs started" value={String(d.totals.runs)} sub={`${d.now.runs_active} going now`} />
            <Tile label="Steps done" value={String(d.totals.done)} sub={`${(d.totals.done / Math.max(1, r[2] / 60)).toFixed(1)} a minute`} />
            <Tile label="Steps failed" value={String(d.totals.failed)} tone={d.totals.failed ? 'bad' : undefined}
              sub={d.totals.done + d.totals.failed ? `${((100 * d.totals.failed) / (d.totals.done + d.totals.failed)).toFixed(1)}% of finished` : undefined} />
            <Tile label="Tried again" value={String(d.totals.retried)} />
            <Tile label="A step takes" value={ms(d.totals.ms_avg)} sub={`longest ${ms(d.totals.ms_max)}`} />
            <Tile label="Waiting now" value={String(d.now.ready + d.now.retry + d.now.waiting + d.now.blocked)}
              sub={`${d.now.ready} ready · ${d.now.running} running · ${d.now.retry} to try again · ${d.now.blocked} blocked`} />
          </div>
          <div className="fu-charts">
            <Bars points={d.series} label="Steps done" value={p => p.done} />
            <Bars points={d.series} label="Steps failed" value={p => p.failed} tone="bad" />
            <Bars points={d.series} label="Steps started" value={p => p.started} />
            <Bars points={d.series} label="How long a step took (average)" value={p => p.ms_avg} fmt={ms} />
            <Bars points={d.series} label="Waiting to start (queue)" value={p => (p.ready ?? 0) + (p.waiting ?? 0)} />
            <Bars points={d.series} label="Time waiting before starting (average)" value={p => p.wait_ms_avg} fmt={ms} />
          </div>
          <section className="fu-section" data-attn="medium" aria-label="Failed items">
            <div className="fu-sechead"><div><h2 className="fu-h2">Failed in this time</h2>
              <p className="fu-sub">{`Act on every run ${flow ? `of ${names.get(flow) || flow} ` : ''}that started in the ${r[1].toLowerCase()}.`}</p></div>
              <div className="fu-secactions">
                <Button variant="secondary" isPending={busy === 'retry'} isDisabled={!d.totals.failed} onPress={() => bulk('retry')}>Try failed items again</Button>
                <Button variant="secondary" isPending={busy === 'rerun'} isDisabled={!d.totals.failed} onPress={() => bulk('rerun')}>Run failed files again in new runs</Button>
                <Button variant="secondary" isPending={busy === 'cancel'} isDisabled={!d.now.runs_active} onPress={() => bulk('cancel')}>Cancel runs going</Button>
              </div>
            </div>
            {d.steps.length === 0 ? <p className="fu-sub">No steps ran in this time.</p> : (
              <table className="fu-table">
                <thead><tr><th>Workflow</th><th>Step</th><th>Done</th><th>Failed</th><th>Takes</th><th>Longest</th><th>Latest error</th></tr></thead>
                <tbody>
                  {d.steps.map(s => (
                    <tr key={`${s.flow}/${s.node}`}>
                      <td>{names.get(s.flow) || s.flow}</td><td>{s.node} <span className="fu-mono">{s.step}</span></td>
                      <td>{s.done}</td><td data-tone={s.failed ? 'bad' : undefined}>{s.failed}</td>
                      <td>{ms(s.ms_avg)}</td><td>{ms(s.ms_max)}</td><td className="fu-clip">{s.last_error || ''}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            )}
            {d.errors.length > 0 && (
              <>
                <h3>Latest errors</h3>
                <ul className="fu-list">
                  {d.errors.map(e => (
                    <li key={`${e.item}-${e.at}`}>
                      <button className="fu-link" onClick={() => navigate(`/workflows/runs/${e.run}?item=${e.item}`)}>
                        {`${ago(e.at)} · ${names.get(e.flow) || e.flow} › ${e.node} · x${e.resource}`}
                      </button>
                      <span className="fu-clip">{` ${e.error}`}</span>
                    </li>
                  ))}
                </ul>
              </>
            )}
          </section>
        </>
      )}
    </div>
  );
}

interface Heard {
  seq: number;
  at: number;
  name: string;
  resources: number[] | null;
  data: unknown;
  took: string[] | null;
}

export function EventsTab() {
  let [name, setName] = useState('');
  let ev = useApi<{events: Heard[]}>(`/api/events/heard?limit=200${name ? `&name=${encodeURIComponent(name)}` : ''}`);
  let names = useMemo(() => [...new Set((ev.data?.events || []).map(e => e.name))].sort(), [ev.data]);
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
      <p className="fu-sub">Events the workflow engine heard: sent with POST /api/events, by a webhook, or the app’s own when a workflow listened. Workflows start on them (event:&lt;name&gt;), wait for them and stop on them.</p>
      <div className={style({display: 'flex', gap: 8, alignItems: 'end'})}>
        <Picker label="Event" value={name} onChange={k => setName(String(k ?? ''))} styles={style({width: 260})}>
          {[<PickerItem key="all" id="">Every event</PickerItem>, ...names.map(n => <PickerItem key={n} id={n}>{n}</PickerItem>)]}
        </Picker>
        <Button variant="secondary" onPress={ev.reload}>Refresh</Button>
      </div>
      <ErrorNote error={ev.error} onRetry={ev.reload} />
      {!ev.data ? <Loading /> : ev.data.events.length === 0 ? <div className="fu-empty"><h2>No events yet</h2></div> : (
        <table className="fu-table">
          <thead><tr><th>When</th><th>Event</th><th>Files</th><th>What took it</th><th>Data</th></tr></thead>
          <tbody>
            {ev.data.events.map(e => (
              <tr key={e.seq}>
                <td title={dateTime(e.at)}>{ago(e.at)}</td>
                <td className="fu-mono">{e.name}</td>
                <td>{(e.resources || []).map(r => `x${r}`).join(', ')}</td>
                <td>{(e.took || []).length ? (e.took || []).map(t => {
                  let [k, a] = t.split(':');
                  return k === 'run' ? <button key={t} className="fu-link" onClick={() => navigate(`/workflows/runs/${a}`)}>a run</button>
                    : <span key={t}>{k === 'wait' ? `a waiting step (item ${a}) ` : `cancelled a file `}</span>;
                }) : plural(0, 'listener')}</td>
                <td className="fu-clip fu-mono">{JSON.stringify(e.data)}</td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
    </div>
  );
}
