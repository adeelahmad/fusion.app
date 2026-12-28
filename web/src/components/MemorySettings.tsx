// Settings › Memory (ADR-053): Fusion's memory limit, how long an unused model stays loaded, and what's in
// memory now (the models kept, the work running and waiting), with a way to let unused models go.
import {useEffect, useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {InlineAlert} from '@react-spectrum/s2/InlineAlert';
import {Heading} from '@react-spectrum/s2/Heading';
import {Content} from '@react-spectrum/s2/Content';
import {Meter} from '@react-spectrum/s2/Meter';
import {NumberField} from '@react-spectrum/s2/NumberField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {post, put, useApi} from '../api';

interface Item {
  name: string;
  mb: number;
  idle_s?: number;
  running_s?: number;
  waiting_s?: number;
  ago_s?: number;
}

export interface MemoryStatus {
  limit_mb: number;
  idle_minutes: number;
  used_mb: number;
  registered_mb: number;
  process_mb: number;
  free_mb: number | null;
  models: Item[];
  running: Item[];
  waiting: Item[];
  refused: Item[];
  set_limit_mb: number;
  set_idle_minutes: number;
  where: string;
  total_mb: number;
  min_limit_mb: number;
  os_limits: string;
  unloaded?: string[];
}

export const MEMORY_ID = 'memory';

const gb = (mb: number) => (mb >= 1024 ? `${(mb / 1024).toFixed(1)} GB` : `${mb} MB`);
const mins = (s?: number) => (s == null ? '' : s < 60 ? `${s} s` : s < 3600 ? `${Math.round(s / 60)} min` : `${(s / 3600).toFixed(1)} h`);

const muted = style({font: 'body-sm', color: 'neutral-subdued'});
const row = style({display: 'flex', justifyContent: 'space-between', gap: 12, font: 'ui-sm'});

function List({title, items, detail}: {title: string; items: Item[]; detail: (i: Item) => string}) {
  if (!items.length) return null;
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 4})}>
      <span className={style({font: 'title-sm'})}>{title}</span>
      {items.map((i, n) => (
        <div key={`${i.name}-${n}`} className={row}>
          <span>{i.name}</span>
          <span className={muted}>{gb(i.mb)}{detail(i) ? ` · ${detail(i)}` : ''}</span>
        </div>
      ))}
    </div>
  );
}

/** Fusion's memory limit: set it, see what's using it, let unused models go. */
export function MemoryCard() {
  let res = useApi<MemoryStatus>('/api/memory');
  let st = res.data;
  let [limitGb, setLimitGb] = useState<number>(NaN);
  let [idle, setIdle] = useState<number>(NaN);
  let [busy, setBusy] = useState<'' | 'save' | 'unload'>('');
  let {reload} = res;

  // what's in memory moves: looked at again every five seconds
  useEffect(() => {
    let t = setInterval(reload, 5000);
    return () => clearInterval(t);
  }, [reload]);
  useEffect(() => {
    if (st && Number.isNaN(limitGb)) setLimitGb(Math.round((st.set_limit_mb / 1024) * 10) / 10);
    if (st && Number.isNaN(idle)) setIdle(st.set_idle_minutes);
  }, [st, limitGb, idle]);

  if (!st) return null;
  let wantMb = Number.isNaN(limitGb) ? st.set_limit_mb : Math.round(limitGb * 1024);
  let wantIdle = Number.isNaN(idle) ? st.set_idle_minutes : idle;
  let dirty = wantMb !== st.set_limit_mb || wantIdle !== st.set_idle_minutes;
  let tooSmall = wantMb > 0 && wantMb < st.min_limit_mb;

  let save = async () => {
    if (!dirty || tooSmall) return;
    setBusy('save');
    try {
      let now = await put<MemoryStatus>('/api/memory', {limit_mb: wantMb, idle_minutes: wantIdle});
      res.setData(now);
      ToastQueue.positive(now.limit_mb ? `Fusion now keeps to ${gb(now.limit_mb)} of memory.` : 'Fusion has no memory limit now.', {timeout: 5000});
    } catch (e: any) {
      ToastQueue.negative(e?.message || 'The limit stays as it was.', {timeout: 8000});
    } finally {
      setBusy('');
    }
  };
  let unload = async () => {
    setBusy('unload');
    try {
      let now = await post<MemoryStatus>('/api/memory/unload', {});
      res.setData(now);
      let n = now.unloaded?.length || 0;
      ToastQueue.info(n ? `Unloaded ${now.unloaded!.join(', ')}.` : 'Every model is in use, or none is loaded.', {timeout: 5000});
    } catch (e: any) {
      ToastQueue.negative(e?.message || 'Nothing was unloaded.', {timeout: 8000});
    } finally {
      setBusy('');
    }
  };

  let pct = st.limit_mb ? Math.min(100, Math.round((st.used_mb / st.limit_mb) * 100)) : Math.min(100, Math.round((st.used_mb / Math.max(1, st.total_mb)) * 100));
  let suggested = Math.max(st.min_limit_mb, Math.round(st.total_mb / 2 / 1024) * 1024);
  return (
    <section id={MEMORY_ID} className="fu-section" data-attn="medium" aria-label="Memory" style={{gap: 12, scrollMarginTop: 80}}>
      <div className={style({display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 12, flexWrap: 'wrap'})}>
        <h2 className={style({font: 'heading', margin: 0})}>Memory</h2>
        <Button variant="secondary" size="S" isPending={busy === 'unload'} isDisabled={!st.models.length} onPress={unload}>Unload unused models</Button>
      </div>
      <span className={muted}>
        The most memory Fusion and what it runs (models, flows, plugins, VMs) may use. Models stay loaded while there is room and are unloaded,
        least recently used first, when something needs it. Work that doesn’t fit waits; work bigger than the limit says so and suggests running it
        elsewhere (a remote model provider, or RunPod or AWS for training). {st.os_limits} This computer has {gb(st.total_mb)}.
      </span>
      <Meter label={st.limit_mb ? `In use of ${gb(st.limit_mb)}` : 'In use (no limit)'} value={pct}
        valueLabel={`${gb(st.used_mb)}${st.limit_mb ? ` of ${gb(st.limit_mb)}` : ''}`} size="S"
        variant={pct >= 90 ? 'notice' : 'informative'} styles={style({width: 'full'})} />
      <form className={style({display: 'flex', gap: 16, alignItems: 'end', flexWrap: 'wrap'})} onSubmit={e => {
        e.preventDefault();
        save();
      }}>
        <NumberField label="Memory limit (GB)" description={`0 for no limit. Half this computer would be ${gb(suggested)}.`}
          value={limitGb} onChange={setLimitGb} minValue={0} maxValue={4096} step={0.5}
          isInvalid={tooSmall} errorMessage={`At least ${gb(st.min_limit_mb)}, or 0 for no limit.`} styles={style({width: 224})} />
        <NumberField label="Unload a model unused for (minutes)" description="With or without a limit. 0: never, except while paused."
          value={idle} onChange={setIdle} minValue={0} maxValue={1440} styles={style({width: 224})} />
        <Button type="submit" variant="accent" size="S" isPending={busy === 'save'} isDisabled={!dirty || tooSmall}>Save</Button>
      </form>
      {st.limit_mb !== st.set_limit_mb && (
        <span className={muted}>This process was given {gb(st.limit_mb)} by the app that started it.</span>
      )}
      {!!st.refused.length && (
        <InlineAlert variant="notice">
          <Heading>Waiting for memory</Heading>
          <Content>{st.refused.map(r => `${r.name} (${gb(r.mb)})`).join(', ')} didn’t fit just now. Unload unused models, raise the limit, or run it elsewhere.</Content>
        </InlineAlert>
      )}
      <List title="Models loaded" items={st.models} detail={i => `unused ${mins(i.idle_s)}`} />
      <List title="Running" items={st.running} detail={i => mins(i.running_s)} />
      <List title="Waiting for room" items={st.waiting} detail={i => `waiting ${mins(i.waiting_s)}`} />
      <span className={muted}>Kept in {st.where}. Agents: GET or PUT /api/memory, or <code>fusion memory limit 8G</code>.</span>
    </section>
  );
}
