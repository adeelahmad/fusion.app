// AI spend on the Workflows pages (ADR-065): a workflow's spend this month against its budget (SpendBadge, on each
// workflow's card) and one run's spend by step (RunSpend, on a run's page). The budgets and prices are edited in
// Settings › AI spend (components/SpendSettings.tsx).
import {useEffect, useState} from 'react';
import {get, useApi} from '../api';
import {navigate} from '../router';

export interface SpendRow {
  flow?: string;
  usd?: number;
  paid_usd: number;
  tokens_in: number;
  tokens_out: number;
  calls: number;
  free_calls?: number;
  estimated_calls?: number;
  limits?: {month: number | null; flow_month: number | null; run: number | null; item: number | null};
}

export interface SpendReport {
  month: string;
  total: SpendRow;
  flows: SpendRow[];
  models: (SpendRow & {provider: string; model: string; endpoint: string})[];
  days: (SpendRow & {day: string})[];
  sources: (SpendRow & {source: string})[];
  months: {month: string; paid_usd: number; calls: number}[];
  budgets: any;
  state: any;
}

/** `$0.0123` under a dollar, `$1.23` above. */
export const usd = (v: number | null | undefined) => (v == null ? '' : Math.abs(v) < 1 ? `$${v.toFixed(4)}` : `$${v.toFixed(2)}`);
export const tokens = (n: number) => (n >= 1e6 ? `${(n / 1e6).toFixed(1)}M` : n >= 1e3 ? `${(n / 1e3).toFixed(1)}k` : `${n}`);

// one request for every card on the page (kept 30 s)
let cached: {at: number; p: Promise<SpendReport>} | null = null;
function report(): Promise<SpendReport> {
  if (!cached || Date.now() - cached.at > 30_000) {
    cached = {at: Date.now(), p: get<SpendReport>('/api/spend')};
    cached.p.catch(() => (cached = null));
  }
  return cached.p;
}

/** This month's spend report (shared by the cards of one page). */
export function useSpendReport() {
  let [r, setR] = useState<SpendReport | null>(null);
  useEffect(() => {
    let live = true;
    report().then(x => live && setR(x), () => {});
    return () => {
      live = false;
    };
  }, []);
  return r;
}

/** A workflow's AI spend this month, and its month budget when it has one. Nothing when it has spent nothing and has no budget. */
export function SpendBadge({flow}: {flow: string}) {
  let r = useSpendReport();
  if (!r) return null;
  let row = r.flows.find(f => f.flow === flow);
  let limit = r.budgets?.flows?.[flow]?.month_usd ?? null;
  if (!row && limit == null) return null;
  let spent = row?.paid_usd || 0;
  let tone = limit != null && spent >= limit ? 'bad' : limit != null && spent >= limit * 0.8 ? 'warn' : undefined;
  let words = `AI ${usd(spent)}${limit != null ? ` of ${usd(limit)}` : ''} this month`;
  let title = row ? `${row.calls} model calls (${row.free_calls || 0} free), ${tokens(row.tokens_in + row.tokens_out)} tokens. Budgets: Settings › AI spend.` : 'Budgets: Settings › AI spend.';
  return (
    <a className="fu-status" data-tone={tone} title={title} href="/settings#spend" onClick={e => {
      e.preventDefault();
      navigate('/settings#spend');
    }}>{words}</a>
  );
}

interface RunSpendInfo {
  total: SpendRow | null;
  nodes: (SpendRow & {node: string; model: string})[];
  limits: {run: number | null; item: number | null; flow_month: number | null; month: number | null};
}

/** One run's AI spend by step (nothing when its steps called no model). */
export function RunSpend({run}: {run: string}) {
  let res = useApi<RunSpendInfo>(`/api/spend/runs/${encodeURIComponent(run)}`);
  let d = res.data;
  if (!d || !d.total || !d.total.calls) return null;
  return (
    <section className="fu-section" data-attn="medium" aria-label="AI spend">
      <div className="fu-sechead"><div><h2 className="fu-h2">AI spend</h2>
        <span className="fu-secdesc">
          {`${usd(d.total.paid_usd)} on paid models${d.limits.run != null ? ` of this run’s ${usd(d.limits.run)}` : ''}, ${d.total.calls} calls, ${tokens(d.total.tokens_in + d.total.tokens_out)} tokens.`}
          {d.limits.item != null ? ` Each item may spend ${usd(d.limits.item)}.` : ''}
          {d.total.estimated_calls ? ' Some prices are estimates: set them in Settings › AI spend.' : ''}
        </span></div></div>
      <table className="fu-items fu-spend">
        <thead><tr><th>Step</th><th>Model</th><th>Calls</th><th>Tokens in</th><th>Tokens out</th><th>Cost</th></tr></thead>
        <tbody>
          {d.nodes.map(n => (
            <tr key={`${n.node}-${n.model}`}>
              <td className="fu-mono">{n.node}</td><td>{n.model}</td><td>{n.calls}</td>
              <td>{tokens(n.tokens_in)}</td><td>{tokens(n.tokens_out)}</td><td>{usd(n.paid_usd)}</td>
            </tr>
          ))}
        </tbody>
      </table>
    </section>
  );
}
