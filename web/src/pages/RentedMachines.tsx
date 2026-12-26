// Settings › Sandboxes › Rented machines (ADR-109, the serverless track): pools of machines Fusion rents from a
// cloud through a plugin (AWS EC2, Lambda), starts when a sandbox or a transcription step waits for one, joins to the mesh as nodes, and stops when
// they've had nothing to do for a while, inside the AI budgets and only with the owner's grant (asked each time, or
// standing until a date). Spot machines may be taken back; a run on one is tried again. Off until a pool is made.
import {useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {Heading} from '@react-spectrum/s2/Heading';
import {Content} from '@react-spectrum/s2/Content';
import {InlineAlert} from '@react-spectrum/s2/InlineAlert';
import {NumberField} from '@react-spectrum/s2/NumberField';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {StatusLight} from '@react-spectrum/s2/StatusLight';
import {Switch} from '@react-spectrum/s2/Switch';
import {Text} from '@react-spectrum/s2/Text';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {post, put, useApi} from '../api';
import {ago} from '../format';
import {ErrorNote} from '../components/Page';

export interface Pool {
  id: string;
  name: string;
  plugin: string;
  node: string;
  machine_type: string;
  min: number;
  max: number;
  slots: number;
  idle_minutes: number;
  max_hours: number;
  boot_minutes: number;
  binary_url: string;
  binary_sha256: string;
  enabled: boolean;
  grant: 'ask' | 'standing';
  /** When a standing grant ends, seconds since 1970 (0: it doesn't). */
  grant_until: number;
  spot: boolean;
  own_first: boolean;
  own_slots: number;
}

interface PoolMachine {
  id: string;
  name: string;
  phase: 'starting' | 'ready' | 'stopping';
  runs: number;
  minutes: number;
  usd_so_far: number;
  usd_per_hour: number;
  estimated: boolean;
  why: string;
  spot: boolean;
}

interface PoolsView {
  on: boolean;
  pools: {
    pool: Pool; machines: PoolMachine[]; waiting: number; last_failure?: {at: number; why: string} | null;
    asked?: {id: string; at: number; usd: number} | null;
  }[];
  log: {at: number; pool: string; machine: string; what: string}[];
}

const NEW: Pool = {
  id: 'gpu', name: 'Rented machines', plugin: 'aws', node: 'machine', machine_type: '', min: 0, max: 1, slots: 2,
  idle_minutes: 10, max_hours: 8, boot_minutes: 15, binary_url: '', binary_sha256: '', enabled: true,
  grant: 'ask', grant_until: 0, spot: false, own_first: true, own_slots: 1,
};

/** A date field's text (YYYY-MM-DD) from seconds since 1970, and back (the end of that day, local time). */
const day = (t: number) => (t > 0 ? new Date(t * 1000).toISOString().slice(0, 10) : '');
const untilDay = (s: string) => {
  let d = new Date(s + 'T23:59:59');
  return s && !isNaN(d.getTime()) ? Math.floor(d.getTime() / 1000) : 0;
};

const row = style({display: 'flex', gap: 12, flexWrap: 'wrap', alignItems: 'end'});

function PoolForm({pool, onChange}: {pool: Pool; onChange: (p: Pool) => void}) {
  let set = <K extends keyof Pool>(k: K, v: Pool[K]) => onChange({...pool, [k]: v});
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
      <div className={row}>
        <TextField label="Id (pool:<id> picks it)" value={pool.id} onChange={v => set('id', v)} styles={style({width: 160})} />
        <TextField label="Name" value={pool.name} onChange={v => set('name', v)} styles={style({width: 200})} />
        <TextField label="Plugin" value={pool.plugin} onChange={v => set('plugin', v)} styles={style({width: 120})}
          description="It rents the machines. aws: EC2, no GPUs; lambda: GPUs" />
        <TextField label="Machine type" value={pool.machine_type} onChange={v => set('machine_type', v)} styles={style({width: 180})}
          description="Empty: the plugin's setting" />
      </div>
      <div className={row}>
        <NumberField label="Kept running" value={pool.min} minValue={0} maxValue={50} onChange={v => set('min', v || 0)} styles={style({width: 140})} />
        <NumberField label="Most at once" value={pool.max} minValue={1} maxValue={50} onChange={v => set('max', v || 1)} styles={style({width: 140})} />
        <NumberField label="Runs per machine" value={pool.slots} minValue={1} maxValue={64} onChange={v => set('slots', v || 1)} styles={style({width: 180})} />
        <NumberField label="Stop when idle (minutes)" value={pool.idle_minutes} minValue={1} maxValue={1440} onChange={v => set('idle_minutes', v || 10)} styles={style({width: 200})} />
        <NumberField label="Stop after (hours)" value={pool.max_hours} minValue={0.1} maxValue={72} onChange={v => set('max_hours', v || 8)} styles={style({width: 160})} />
      </div>
      <div className={row}>
        <TextField label="Fusion build for the machines (https)" value={pool.binary_url} onChange={v => set('binary_url', v)} styles={style({width: 420})}
          description="Empty: the latest public release, which has no GPU support. For GPUs, one made with make linux-gpu" />
        <TextField label="Its SHA-256" value={pool.binary_sha256} onChange={v => set('binary_sha256', v)} styles={style({width: 300})} />
      </div>
      <div className={row}>
        <Picker label="Starting a machine" selectedKey={pool.grant} onSelectionChange={k => set('grant', k as Pool['grant'])} styles={style({width: 260})}>
          <PickerItem id="ask">Asks me each time</PickerItem>
          <PickerItem id="standing">Allowed without asking</PickerItem>
        </Picker>
        {pool.grant === 'standing' && (
          <TextField label="Allowed until (YYYY-MM-DD)" value={day(pool.grant_until)} onChange={v => set('grant_until', untilDay(v))} styles={style({width: 220})}
            description="Empty: until you change it" />
        )}
      </div>
      <Switch isSelected={pool.own_first} onChange={v => set('own_first', v)}>Use my own machines first (a node with room takes the run; a machine is rented only when none has)</Switch>
      {pool.own_first && (
        <NumberField label="Runs at once on each of my machines" value={pool.own_slots} minValue={1} maxValue={16} onChange={v => set('own_slots', v || 1)} styles={style({width: 260})} />
      )}
      <Switch isSelected={pool.spot} onChange={v => set('spot', v)}>Spot machines (cheaper; the provider may take one back, and a run on it is tried again)</Switch>
      <Switch isSelected={pool.enabled} onChange={v => set('enabled', v)}>On (off: nothing new starts; idle machines stop)</Switch>
    </div>
  );
}

export function RentedMachines() {
  let res = useApi<PoolsView>('/api/sandboxes/pools');
  let [draft, setDraft] = useState<Pool[] | null>(null);
  let [busy, setBusy] = useState('');
  let view = res.data;
  if (res.error && !view) {
    return <ErrorNote error={res.error} onRetry={res.reload} />;
  }
  if (!view) {
    return null;
  }
  let pools = draft ?? view.pools.map(p => p.pool);
  let save = async () => {
    setBusy('save');
    try {
      await put('/api/sandboxes/pools', {pools});
      ToastQueue.positive(pools.length ? 'Saved. A machine starts when work waits for one of these pools.' : 'Saved. No pools: nothing is rented.', {timeout: 5000});
      setDraft(null);
    } catch (e: any) {
      ToastQueue.negative(e.message);
    } finally {
      setBusy('');
      res.reload();
    }
  };
  let act = async (id: string, verb: 'stop' | 'check') => {
    setBusy(`${verb}:${id}`);
    try {
      let r = await post<any>(`/api/sandboxes/pools/${encodeURIComponent(id)}/${verb}`, {});
      if (verb === 'stop') {
        ToastQueue.positive(`Stopping ${r.stopped} machine${r.stopped === 1 ? '' : 's'}.`, {timeout: 4000});
      } else {
        let bad = (r.checks ?? []).filter((c: any) => !c.ok).map((c: any) => `${c.what}: ${c.detail}`);
        (r.ok ? ToastQueue.positive : ToastQueue.negative)(r.ok ? 'The plugin\'s settings work.' : `It didn't work: ${bad.join('; ')}`, {timeout: 8000});
      }
    } catch (e: any) {
      ToastQueue.negative(e.message);
    } finally {
      setBusy('');
      res.reload();
    }
  };
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 20, maxWidth: 960})}>
      <Text>
        Machines rented from your cloud account, started when a sandbox or a Transcribe (whisper) node asks for a pool and none has room, joined to
        the mesh as your nodes, and stopped when they've had nothing to do. Your catalogue never goes to them: only the folders a sandbox
        is given, or the audio and model a transcription needs.
        Each start is checked against your AI budgets first and needs your grant: the pool asks you in Settings › Costs, or you
        allow it ahead until a date. Each machine is metered there by the hour, and stops when your grant's cap or a budget is reached. Every machine turns itself off after the pool's hours.
      </Text>
      {pools.map((p, i) => {
        let live = view?.pools.find(x => x.pool.id === p.id);
        return (
          <div key={i} className={style({display: 'flex', flexDirection: 'column', gap: 12, padding: 16, borderWidth: 1, borderStyle: 'solid', borderColor: 'gray-200', borderRadius: 'lg'})}>
            <PoolForm pool={p} onChange={np => setDraft(pools.map((q, j) => (j === i ? np : q)))} />
            {live?.last_failure && (
              <InlineAlert variant="notice"><Heading>The last start failed</Heading><Content>{`${ago(live.last_failure.at)}: ${live.last_failure.why}`}</Content></InlineAlert>
            )}
            {live && live.machines.length > 0 && (
              <div className={style({display: 'flex', flexDirection: 'column', gap: 4})}>
                {live.machines.map(m => (
                  <div key={m.id} className={row}>
                    <StatusLight variant={m.phase === 'ready' ? 'positive' : m.phase === 'starting' ? 'notice' : 'neutral'}>{`${m.name}${m.spot ? ' (spot)' : ''}: ${m.phase}`}</StatusLight>
                    <Text>{`${m.runs} running · ${m.minutes} min · about $${m.usd_so_far.toFixed(2)} ($${m.usd_per_hour.toFixed(2)}/h${m.estimated ? ', list price' : ''})${m.why ? ` · ${m.why}` : ''}`}</Text>
                  </div>
                ))}
              </div>
            )}
            {live?.asked && (
              <InlineAlert variant="informative"><Heading>Waiting for your approval</Heading><Content>
                {'Asked ' + ago(live.asked.at) + ' to start a machine (at most $' + live.asked.usd.toFixed(2) + '). Say yes or no in '}
                <a href="/settings#costs">Settings › Costs</a>.
              </Content></InlineAlert>
            )}
            {live && live.waiting > 0 && <Text>{`${live.waiting} waiting for a machine`}</Text>}
            <div className={row}>
              <Button variant="secondary" isPending={busy === `check:${p.id}`} onPress={() => act(p.id, 'check')}>Check the plugin's settings</Button>
              <Button variant="negative" fillStyle="outline" isPending={busy === `stop:${p.id}`} isDisabled={!live?.machines.length} onPress={() => act(p.id, 'stop')}>Stop all now</Button>
              <Button variant="secondary" onPress={() => setDraft(pools.filter((_, j) => j !== i))}>Remove the pool</Button>
            </div>
          </div>
        );
      })}
      <div className={row}>
        <Button variant="secondary" onPress={() => setDraft([...pools, {...NEW, id: pools.length ? `pool${pools.length + 1}` : NEW.id}])}>Add a pool</Button>
        <Button variant="accent" isDisabled={!draft} isPending={busy === 'save'} onPress={save}>Save</Button>
      </div>
      {view.log.length > 0 && (
        <div className={style({display: 'flex', flexDirection: 'column', gap: 2, font: 'body-sm'})}>
          <Heading level={4}>What happened</Heading>
          {view.log.map((e, i) => <Text key={i}>{`${ago(e.at)} · ${e.pool}: ${e.what}`}</Text>)}
        </div>
      )}
    </div>
  );
}
