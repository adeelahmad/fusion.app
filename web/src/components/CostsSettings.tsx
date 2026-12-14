// Settings › Costs (ADR-112): every external use that can cost money, not only model calls, through one layer:
// what waits for your OK (rented machines, remote training, anything above the threshold), this month by kind and
// by service, what runs by the hour now, and when Fusion asks first. Model call budgets stay in the AI spend card
// below; this card's kind budgets and grant rules are saved into the same budgets file.
import {useEffect, useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Text} from '@react-spectrum/s2/Text';
import {Button} from '@react-spectrum/s2/Button';
import {NumberField} from '@react-spectrum/s2/NumberField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {get, post, put, useApi} from '../api';
import {usd} from '../flows/Spend';
import '../flows/flows.css';
import '../datasets/datasets.css';
import {navigate} from '../router';
import {dateTime} from '../format';

export const COSTS_ID = 'costs';

export interface Grant {
  id: number;
  at: number;
  kind: string;
  service: string;
  what: string;
  scope: {source: string; flow: string; run: string; node: string};
  usd: number;
  cap_usd: number;
  spent_usd: number;
  state: 'waiting' | 'yes' | 'no';
  until: number;
  decided_by: string;
  note: string;
  why: string;
}
interface GrantRules {
  above_usd: number | null;
  always: string[];
  hours: number;
}
interface KindRow {
  kind: string;
  paid_usd: number;
  calls: number;
  estimated_calls: number;
  quantity: number;
}
interface ServiceRow extends KindRow {
  service: string;
  unit: string;
}
interface Meter {
  id: number;
  started: number;
  kind: string;
  service: string;
  what: string;
  usd_per_hour: number;
  total_usd: number;
}
interface CostReport {
  month: string;
  kinds?: KindRow[];
  services?: ServiceRow[];
  waiting?: Grant[];
  meters?: Meter[];
  grant_rules?: GrantRules;
}

const KINDS: Record<string, string> = {
  model: 'Model calls',
  http: 'Plugins’ calls out',
  aws: 'AWS',
  machine: 'Rented machines',
  training: 'Remote training',
  plugin: 'Plugins’ own costs',
  storage: 'Storage',
};
const kindName = (k: string) => KINDS[k] || k;

const muted = style({font: 'body-sm', color: 'neutral-subdued'});
const rowStyle = style({display: 'flex', gap: 16, alignItems: 'end', flexWrap: 'wrap'});
const num = (v?: number | null) => (v == null ? NaN : v);
const opt = (v: number) => (Number.isNaN(v) ? null : v);
const when = (secs: number) => dateTime(secs);

/** One grant waiting: what, why, about how much, and Yes (up to a cap) or No. */
export function GrantRow({g, onDone}: {g: Grant; onDone: () => void}) {
  let [cap, setCap] = useState(Math.max(g.usd, g.cap_usd));
  let [busy, setBusy] = useState(false);
  let answer = async (yes: boolean) => {
    setBusy(true);
    try {
      await post(`/api/spend/grants/${g.id}`, yes ? {answer: 'yes', cap_usd: cap} : {answer: 'no'});
      ToastQueue.positive(yes ? `OK given, up to ${usd(cap)}. What waited on it goes ahead now.` : 'Said no. It won’t run.', {timeout: 4000});
      onDone();
    } catch (e: any) {
      ToastQueue.negative(e?.message || 'The answer wasn’t saved.', {timeout: 8000});
    } finally {
      setBusy(false);
    }
  };
  return (
    <li className={style({display: 'flex', gap: 12, alignItems: 'end', flexWrap: 'wrap'})}>
      <div className={style({display: 'flex', flexDirection: 'column', flexGrow: 1, minWidth: 240})}>
        <b>{g.what || g.service}</b>
        <span className={muted}>
          {`${kindName(g.kind)} · about ${usd(g.usd)} · ${g.why}`}
          {g.scope.flow ? ` · workflow ${g.scope.flow}` : ''}
          {` · asked ${when(g.at)}`}
        </span>
      </div>
      <NumberField label="Allow up to (USD)" value={cap} minValue={0} step={0.5} onChange={v => setCap(Number.isNaN(v) ? g.usd : v)}
        styles={style({width: 160})} />
      <Button variant="accent" isPending={busy} onPress={() => answer(true)}>Yes</Button>
      <Button variant="secondary" isDisabled={busy} onPress={() => answer(false)}>No</Button>
    </li>
  );
}

/** The Costs card. */
export function CostsCard() {
  let rep = useApi<CostReport>('/api/spend');
  let [rules, setRules] = useState<GrantRules | null>(null);
  let [kinds, setKinds] = useState<Record<string, number | null> | null>(null);
  let [busy, setBusy] = useState(false);
  let r = rep.data;
  if (!r) return null;
  let rl: GrantRules = rules || r.grant_rules || {above_usd: 1, always: ['machine', 'training'], hours: 24};
  let kb: Record<string, number | null> = kinds || ((r as any).budgets?.kinds ?? {});
  let total = (r.kinds || []).filter(k => k.kind !== 'model').reduce((a, k) => a + (k.paid_usd || 0), 0);

  let save = async () => {
    setBusy(true);
    try {
      // the budgets file holds these with the AI budgets: read it fresh and change only these keys
      let cur = await get<{budgets: any}>('/api/spend/budgets');
      let clean: Record<string, number> = {};
      for (let [k, v] of Object.entries(kb)) if (v != null) clean[k] = v;
      await put('/api/spend/budgets', {...cur.budgets, kinds: clean, grants: rl});
      rep.reload();
      ToastQueue.positive('Saved. Uses waiting on these look again now.', {timeout: 4000});
    } catch (e: any) {
      ToastQueue.negative(e?.message || 'Nothing changed.', {timeout: 8000});
    } finally {
      setBusy(false);
    }
  };

  return (
    <section id={COSTS_ID} className="fu-section" data-attn="medium" aria-label="Costs" style={{gap: 16, scrollMarginTop: 80}}>
      <h2 className={style({font: 'heading', margin: 0})}>Costs</h2>
      <span className={muted}>
        Everything outside this computer that can cost money goes through one place: model calls, plugins’ calls out to paid services, AWS (S3,
        Lambda, queues, Bedrock), rented machines and GPU clouds, and remote training. Each is estimated before it runs, checked against your
        budgets, and written down with what it actually cost (the provider’s bill when it gives one). Rented machines and training always ask you
        first; anything else asks when one use costs more than the amount below.
      </span>

      <h3 className={style({font: 'title', margin: 0})}>{`Waiting for your OK (${r.waiting?.length || 0})`}</h3>
      {r.waiting?.length ? (
        <ul className={style({display: 'flex', flexDirection: 'column', gap: 12, padding: 0, margin: 0, listStyleType: 'none'})}>
          {r.waiting.map(g => <GrantRow key={g.id} g={g} onDone={rep.reload} />)}
        </ul>
      ) : (
        <span className={muted}>Nothing is waiting.</span>
      )}

      <h3 className={style({font: 'title', margin: 0})}>{`${r.month}: ${usd(total)} outside model calls`}</h3>
      {(r.kinds || []).length ? (
        <table className="fu-table">
          <thead><tr><th>Kind</th><th>Spent</th><th>Uses</th><th>Estimated</th></tr></thead>
          <tbody>
            {(r.kinds || []).map(k => (
              <tr key={k.kind}><td>{kindName(k.kind)}</td><td>{usd(k.paid_usd || 0)}</td><td>{k.calls}</td><td>{k.estimated_calls || 0}</td></tr>
            ))}
          </tbody>
        </table>
      ) : <span className={muted}>Nothing spent this month.</span>}
      {!!r.services?.length && (
        <details>
          <summary>By service</summary>
          <table className="fu-table">
            <thead><tr><th>Service</th><th>Kind</th><th>How much</th><th>Spent</th></tr></thead>
            <tbody>
              {r.services.map(s => (
                <tr key={`${s.kind}:${s.service}:${s.unit}`}>
                  <td>{s.service}</td><td>{kindName(s.kind)}</td>
                  <td>{s.unit ? `${+(s.quantity || 0).toFixed(3)} ${s.unit}${s.quantity === 1 ? '' : 's'}` : `${s.calls} uses`}</td>
                  <td>{usd(s.paid_usd || 0)}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </details>
      )}

      {!!r.meters?.length && (
        <>
          <h3 className={style({font: 'title', margin: 0})}>Running by the hour now</h3>
          <table className="fu-table">
            <thead><tr><th>What</th><th>Since</th><th>Per hour</th><th>So far</th></tr></thead>
            <tbody>
              {r.meters.map(m => (
                <tr key={m.id}><td>{m.what || m.service}</td><td>{when(m.started)}</td><td>{usd(m.usd_per_hour)}</td><td>{usd(m.total_usd)}</td></tr>
              ))}
            </tbody>
          </table>
        </>
      )}

      <form className={rowStyle} onSubmit={e => {
        e.preventDefault();
        save();
      }}>
        <NumberField label="Ask me first above (USD)" description="One use costing more asks first. Empty: only machines and training ask."
          value={num(rl.above_usd)} minValue={0} step={0.5} onChange={v => setRules({...rl, above_usd: opt(v)})} styles={style({width: 224})} />
        <NumberField label="A yes lasts (hours)" value={rl.hours} minValue={0.1} step={1}
          onChange={v => setRules({...rl, hours: Number.isNaN(v) ? 24 : v})} styles={style({width: 160})} />
        {['machine', 'training', 'aws', 'http'].map(k => (
          <NumberField key={k} label={`${kindName(k)} a month (USD)`} description="Empty: no cap of its own." value={num(kb[k])} minValue={0} step={1}
            onChange={v => setKinds({...kb, [k]: opt(v)})} styles={style({width: 192})} />
        ))}
        <Button type="submit" variant="accent" isPending={busy}>Save</Button>
      </form>
      <span className={muted}>
        Prices for services other than models (per request, hour or GB) can be set in the price file’s services list; Fusion’s own table has
        common AWS prices, and machines and training use the provider’s own quote.
      </span>
    </section>
  );
}

/** The header's button for grants waiting: shows only while something waits for your OK, and opens Settings › Costs. */
export function CostsButton() {
  let w = useApi<{grants: Grant[]}>('/api/spend/grants?state=waiting&limit=50');
  useEffect(() => {
    let t = window.setInterval(() => w.reload(), 60_000);
    return () => window.clearInterval(t);
  }, [w.reload]);
  let n = w.data?.grants?.length || 0;
  if (!n) return null;
  return (
    <ActionButton isQuiet aria-label={`${n} waiting for your OK to spend`} UNSAFE_className="fu-bellbtn fu-jobsrun"
      onPress={() => navigate(`/settings#${COSTS_ID}`)}>
      <Text>{n === 1 ? '1 cost to OK' : `${n} costs to OK`}</Text>
    </ActionButton>
  );
}
