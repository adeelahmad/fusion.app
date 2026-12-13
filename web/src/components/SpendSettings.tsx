// Settings › AI spend (ADR-065): what paid model calls cost this month, the budgets (month, per run, per item, per
// workflow) and whether a call over one waits or fails, and the price of each model used (paid or free, its own
// price, or the default table's estimate). Workflows read the same numbers through the AI budget nodes.
import {useEffect, useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {Meter} from '@react-spectrum/s2/Meter';
import {NumberField} from '@react-spectrum/s2/NumberField';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {Switch} from '@react-spectrum/s2/Switch';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {put, useApi} from '../api';
import {SpendReport, tokens, usd} from '../flows/Spend';
import '../flows/flows.css';

export const SPEND_ID = 'spend';

interface FlowBudget {
  month_usd?: number | null;
  run_usd?: number | null;
  item_usd?: number | null;
}
interface Budgets extends FlowBudget {
  on_over: 'queue' | 'stop';
  flows: Record<string, FlowBudget>;
}
interface EndpointPrice {
  paid?: boolean | null;
  input?: number | null;
  output?: number | null;
}
interface Prices {
  endpoints: Record<string, EndpointPrice>;
  models: {match: string; input: number; output: number; paid: boolean}[];
  fallback: [number, number] | null;
}
interface PriceInfo {
  prices: Prices;
  defaults: {match: string; input: number; output: number}[];
  defaults_as_of: string;
}

const muted = style({font: 'body-sm', color: 'neutral-subdued'});
const rowStyle = style({display: 'flex', gap: 16, alignItems: 'end', flexWrap: 'wrap'});
// NumberField: NaN is "none"
const num = (v?: number | null) => (v == null ? NaN : v);
const opt = (v: number) => (Number.isNaN(v) ? null : v);

/** The AI spend card: this month, budgets, prices. */
export function SpendCard() {
  let rep = useApi<SpendReport>('/api/spend');
  let pr = useApi<PriceInfo>('/api/spend/prices');
  let [b, setB] = useState<Budgets | null>(null);
  let [busy, setBusy] = useState('');
  let r = rep.data;
  useEffect(() => {
    if (r && !b) setB({on_over: 'queue', flows: {}, ...r.budgets});
  }, [r, b]);
  // opened from a workflow's spend (/settings#spend): this card in view
  let ready = !!r && !!b;
  useEffect(() => {
    if (ready && window.location.hash === `#${SPEND_ID}`) {
      document.getElementById(SPEND_ID)?.scrollIntoView({behavior: 'smooth', block: 'start'});
    }
  }, [ready]);
  if (!r || !b) return null;
  let st = r.state || {};

  let saveBudgets = async () => {
    setBusy('budgets');
    try {
      let flows: Record<string, FlowBudget> = {};
      for (let [id, f] of Object.entries(b.flows || {})) {
        if (f.month_usd != null || f.run_usd != null || f.item_usd != null) flows[id] = f;
      }
      let saved = await put<{budgets: Budgets}>('/api/spend/budgets', {...b, flows});
      setB({...saved.budgets, on_over: saved.budgets.on_over || 'queue', flows: saved.budgets.flows || {}});
      rep.reload();
      ToastQueue.positive('Budgets saved. Calls waiting on a budget look again now.', {timeout: 4000});
    } catch (e: any) {
      ToastQueue.negative(e?.message || 'The budgets stay as they were.', {timeout: 8000});
    } finally {
      setBusy('');
    }
  };

  let setFlow = (id: string, k: keyof FlowBudget, v: number) =>
    setB({...b, flows: {...b.flows, [id]: {...(b.flows[id] || {}), [k]: opt(v)}}});
  let flowIds = Array.from(new Set([...r.flows.map(f => f.flow || '').filter(Boolean), ...Object.keys(b.flows || {})]));
  let pct = st.limit_month ? Math.min(100, Math.round((st.spent_month / st.limit_month) * 100)) : 0;

  return (
    <section id={SPEND_ID} className="fu-section" data-attn="medium" aria-label="AI spend" style={{gap: 16, scrollMarginTop: 80}}>
      <h2 className={style({font: 'heading', margin: 0})}>AI spend</h2>
      <span className={muted}>
        Every model call is written down with its tokens and its cost: the AI prompt and other model steps in workflows, the chat, agents and
        remote training. Free and local models (Ollama, LM Studio, a server on your network) never count against a budget. A paid call that would go
        over a budget waits (or fails, if you choose) before it is sent. Workflows can read these numbers with the AI budget, Estimate AI cost and
        Within AI budget? steps, and decide with Maths and If whether a call is worth sending.
      </span>
      <div className={style({display: 'flex', gap: 24, flexWrap: 'wrap', font: 'ui'})}>
        <span><b>{usd(r.total?.paid_usd || 0)}</b> on paid models in {r.month}</span>
        <span>{`${r.total?.calls || 0} calls (${r.total?.free_calls || 0} free)`}</span>
        <span>{`${tokens((r.total?.tokens_in || 0) + (r.total?.tokens_out || 0))} tokens`}</span>
        <span>{`${st.days_left} days left in the month`}</span>
      </div>
      {st.limit_month != null && (
        <Meter label="This month’s budget" value={pct} valueLabel={`${usd(st.spent_month)} of ${usd(st.limit_month)}`} size="S"
          variant={pct >= 100 ? 'negative' : pct >= 80 ? 'notice' : 'informative'} styles={style({width: 'full'})} />
      )}
      {!!r.total?.estimated_calls && (
        <span className={muted}>{`${r.total.estimated_calls} calls used an estimated price. Set the real price under Models below.`}</span>
      )}

      <form className={rowStyle} onSubmit={e => {
        e.preventDefault();
        saveBudgets();
      }}>
        <NumberField label="Month budget (USD)" description="All paid calls. Empty: none." value={num(b.month_usd)} minValue={0} step={1}
          onChange={v => setB({...b, month_usd: opt(v)})} styles={style({width: 192})} />
        <NumberField label="Each run (USD)" description="Unless the workflow says." value={num(b.run_usd)} minValue={0} step={0.1}
          onChange={v => setB({...b, run_usd: opt(v)})} styles={style({width: 160})} />
        <NumberField label="Each item (USD)" description="One file in a run." value={num(b.item_usd)} minValue={0} step={0.01}
          onChange={v => setB({...b, item_usd: opt(v)})} styles={style({width: 160})} />
        <Picker label="Over a budget" selectedKey={b.on_over} onSelectionChange={k => setB({...b, on_over: k as Budgets['on_over']})} styles={style({width: 192})}>
          <PickerItem id="queue">Wait for room</PickerItem>
          <PickerItem id="stop">Fail the call</PickerItem>
        </Picker>
        <Button type="submit" variant="accent" size="S" isPending={busy === 'budgets'}>Save budgets</Button>
      </form>

      {flowIds.length > 0 && (
        <div className={style({display: 'flex', flexDirection: 'column', gap: 4})}>
          <span className={style({font: 'title-sm'})}>Workflows</span>
          <table className="fu-items fu-spend">
            <thead><tr><th>Workflow</th><th>This month</th><th>Month budget</th><th>Each run</th><th>Each item</th></tr></thead>
            <tbody>
              {flowIds.map(id => {
                let row = r.flows.find(f => f.flow === id);
                let f = b.flows[id] || {};
                return (
                  <tr key={id}>
                    <td className="fu-mono">{id}</td>
                    <td>{usd(row?.paid_usd || 0)}</td>
                    {(['month_usd', 'run_usd', 'item_usd'] as const).map(k => (
                      <td key={k}><NumberField aria-label={`${id}: ${k}`} value={num(f[k])} minValue={0} step={0.1} size="S"
                        onChange={v => setFlow(id, k, v)} styles={style({width: 112})} /></td>
                    ))}
                  </tr>
                );
              })}
            </tbody>
          </table>
          <span className={muted}>Empty: the defaults above. Save budgets to keep changes.</span>
        </div>
      )}

      {pr.data && <ModelPrices report={r} info={pr.data} onSaved={() => {
        pr.reload();
        rep.reload();
      }} />}
    </section>
  );
}

/** The models used this month: paid or free, and their price. */
function ModelPrices({report, info, onSaved}: {report: SpendReport; info: PriceInfo; onSaved: () => void}) {
  let [p, setP] = useState<Prices>(info.prices);
  let [busy, setBusy] = useState(false);
  useEffect(() => setP(info.prices), [info]);
  let save = async (next: Prices) => {
    setBusy(true);
    try {
      await put('/api/spend/prices', next);
      setP(next);
      onSaved();
      ToastQueue.positive('Prices saved.', {timeout: 3000});
    } catch (e: any) {
      ToastQueue.negative(e?.message || 'The prices stay as they were.', {timeout: 8000});
    } finally {
      setBusy(false);
    }
  };
  let modelEntry = (model: string) => p.models.find(m => m.match === model);
  let setModel = (model: string, input: number, output: number) => {
    let rest = p.models.filter(m => m.match !== model);
    setP({...p, models: Number.isNaN(input) && Number.isNaN(output) ? rest : [...rest, {match: model, input: opt(input) ?? 0, output: opt(output) ?? 0, paid: true}]});
  };
  let endpointPaid = (ep: string) => p.endpoints[ep]?.paid !== false;
  let setPaid = (ep: string, paid: boolean) => {
    let endpoints = {...p.endpoints};
    if (paid) {
      let {paid: _gone, ...rest} = endpoints[ep] || {};
      if (Object.keys(rest).length) endpoints[ep] = rest;
      else delete endpoints[ep];
    } else {
      endpoints[ep] = {...(endpoints[ep] || {}), paid: false};
    }
    save({...p, endpoints});
  };
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 4})}>
      <span className={style({font: 'title-sm'})}>Models</span>
      <span className={muted}>
        {`Prices are USD per million tokens. Without your own price, a model takes Fusion’s default table (an estimate, read ${info.defaults_as_of}) or, when it isn’t there, `}
        {p.fallback ? `${usd(p.fallback[0])} in and ${usd(p.fallback[1])} out, so it still counts until you give its price.` : 'nothing.'}
        {' Turn Paid off for an endpoint on a subscription or a free tier.'}
      </span>
      {report.models.length ? (
        <table className="fu-items fu-spend">
          <thead><tr><th>Model</th><th>Endpoint</th><th>Calls</th><th>Cost</th><th>Paid</th><th>In</th><th>Out</th></tr></thead>
          <tbody>
            {report.models.map(m => {
              let own = modelEntry(m.model);
              let def = info.defaults.filter(d => m.model.toLowerCase().split('/').pop()!.startsWith(d.match)).sort((a, b) => b.match.length - a.match.length)[0];
              return (
                <tr key={`${m.endpoint}-${m.model}`}>
                  <td>{m.model}</td>
                  <td className="fu-mono">{m.endpoint}</td>
                  <td>{m.calls}</td>
                  <td>{usd(m.paid_usd)}</td>
                  <td><Switch aria-label={`${m.endpoint} is paid`} isSelected={endpointPaid(m.endpoint)} isDisabled={busy} onChange={v => setPaid(m.endpoint, v)} /></td>
                  <td><NumberField aria-label={`${m.model}: input price`} size="S" minValue={0} step={0.05} value={num(own?.input)}
                    description={!own && def ? `default ${def.input}` : undefined}
                    onChange={v => setModel(m.model, v, own?.output ?? def?.output ?? NaN)} styles={style({width: 96})} /></td>
                  <td><NumberField aria-label={`${m.model}: output price`} size="S" minValue={0} step={0.05} value={num(own?.output)}
                    description={!own && def ? `default ${def.output}` : undefined}
                    onChange={v => setModel(m.model, own?.input ?? def?.input ?? NaN, v)} styles={style({width: 96})} /></td>
                </tr>
              );
            })}
          </tbody>
        </table>
      ) : <span className={muted}>No model was called this month yet.</span>}
      <div><Button variant="secondary" size="S" isPending={busy} onPress={() => save(p)}>Save prices</Button></div>
    </div>
  );
}
