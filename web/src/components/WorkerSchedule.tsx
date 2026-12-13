// A node's workers by day and hour: rows like "Saturday and Sunday, all day: 10 workers" or "weekdays 22:00 to
// 07:00: 6 workers". The first row that matches the time replaces the settings while it lasts; never more than the
// node's CPUs (the cap is said, and the fields stop there). For this node, or another node (sent to it).
import {useEffect, useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {NumberField} from '@react-spectrum/s2/NumberField';
import {TimeField} from '@react-spectrum/s2/TimeField';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToggleButtonGroup} from '@react-spectrum/s2/ToggleButtonGroup';
import {ToggleButton} from '@react-spectrum/s2/ToggleButton';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {Text} from '@react-spectrum/s2/Text';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {Time} from '@internationalized/date';
import Add from '@react-spectrum/s2/icons/Add';
import Delete from '@react-spectrum/s2/icons/Delete';
import {post, qs, useApi} from '../api';
import {useEvents} from '../events';
import {ErrorNote, Loading} from './Page';

const DAYS: [string, string][] = [['mon', 'Mon'], ['tue', 'Tue'], ['wed', 'Wed'], ['thu', 'Thu'], ['fri', 'Fri'], ['sat', 'Sat'], ['sun', 'Sun']];

export interface ScheduleRow {
  days: string[];
  from: string;
  to: string;
  workers: number;
  cpu_workers?: number;
  label?: string;
}

interface Workers {
  name: string;
  limit: number | null;
  configured: {workers: number; cpu_workers: number; translate_workers: number};
  schedule: ScheduleRow[];
  active: number | null;
  now: {workers: number; cpu_workers: number; lanes: number; why: string; capped: boolean; cpus: number};
  cpus: number;
  problem?: string;
}

const toTime = (hhmm: string) => {
  let [h, m] = hhmm.split(':').map(Number);
  return new Time(h === 24 ? 0 : h, m || 0);
};
const fromTime = (t: Time | null, end: boolean) => {
  if (!t) {
    return end ? '24:00' : '00:00';
  }
  let v = `${String(t.hour).padStart(2, '0')}:${String(t.minute).padStart(2, '0')}`;
  return end && v === '00:00' ? '24:00' : v;  // (an end of 00:00 is midnight: the end of the day)
};

const PRESETS: [string, ScheduleRow][] = [
  ['Weekends', {days: ['sat', 'sun'], from: '00:00', to: '24:00', workers: 4, label: 'Weekends'}],
  ['Weeknights', {days: ['mon', 'tue', 'wed', 'thu', 'fri'], from: '22:00', to: '07:00', workers: 4, label: 'Weeknights'}],
  ['Office hours', {days: ['mon', 'tue', 'wed', 'thu', 'fri'], from: '09:00', to: '17:00', workers: 1, label: 'Office hours'}]
];

export function WorkerSchedule({node}: {node?: string}) {
  let res = useApi<Workers>(`/api/workers${qs({node})}`);
  let [rows, setRows] = useState<ScheduleRow[] | null>(null);
  let [busy, setBusy] = useState(false);
  useEvents(ev => {
    if (!node && ev?.type === 'workers') {
      res.setData(ev);
    }
  });
  useEffect(() => setRows(null), [node]);
  if (res.error) {
    return <ErrorNote error={res.error} onRetry={res.reload} />;
  }
  let w = res.data;
  if (!w) {
    return <Loading />;
  }
  let shown = rows ?? (w.schedule || []);
  let dirty = rows !== null && JSON.stringify(rows) !== JSON.stringify(w.schedule);
  let cpus = w.cpus;
  let change = (i: number, patch: Partial<ScheduleRow>) => setRows(shown.map((r, k) => (k === i ? {...r, ...patch} : r)));
  let save = async () => {
    setBusy(true);
    try {
      let r = await post<Workers>('/api/workers', {schedule: shown, ...(node ? {node} : {})});
      res.setData(r);
      setRows(null);
      ToastQueue.positive(shown.length ? `Schedule saved for ${r.name || 'this node'}` : 'Schedule cleared: as the settings say', {timeout: 4000});
    } catch (e: any) {
      ToastQueue.negative(e.message, {timeout: 8000});
    } finally {
      setBusy(false);
    }
  };
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 16})}>
      <div className="fu-wnow">
        <span className="fu-status" data-tone={w.limit ? 'warn' : w.active != null ? 'info' : 'good'}>
          {`Now: ${w.now.workers} on the GPU, ${w.now.cpu_workers} on the CPU`}
        </span>
        <span className="fu-muted">{w.limit ? `limited to ${w.limit} from the app` : w.now.why === 'settings' ? 'as the settings say' : w.now.why}</span>
        <span className="fu-muted">{`· ${cpus} CPUs here: never more workers than that${w.now.capped ? ' (the settings ask for more)' : ''}`}</span>
      </div>
      {w.problem && <ErrorNote error={w.problem} />}
      {shown.length > 0 && (
        <div className="fu-wrows" role="list" aria-label="Schedule">
          {shown.map((r, i) => (
            <div key={i} role="listitem" className="fu-wrow" data-active={!dirty && w.active === i || undefined}>
              <div className={style({display: 'flex', alignItems: 'end', gap: 12, flexWrap: 'wrap'})}>
                <ToggleButtonGroup aria-label="Days" selectionMode="multiple" size="S" selectedKeys={new Set(r.days)}
                  onSelectionChange={keys => change(i, {days: DAYS.map(([d]) => d).filter(d => (keys as Set<string>).has(d))})}>
                  {DAYS.map(([id, label]) => <ToggleButton key={id} id={id}>{label}</ToggleButton>)}
                </ToggleButtonGroup>
                <TimeField label="From" value={toTime(r.from)} onChange={t => change(i, {from: fromTime(t as Time | null, false)})} hourCycle={24}
                  styles={style({width: 128})} />
                <TimeField label="To" value={toTime(r.to)} onChange={t => change(i, {to: fromTime(t as Time | null, true)})} hourCycle={24}
                  styles={style({width: 128})} description={r.to === '24:00' ? 'Midnight: day’s end' : undefined} />
                <NumberField label="Workers" value={Math.min(r.workers, cpus)} minValue={1} maxValue={cpus} onChange={v => change(i, {workers: v})} styles={style({width: 120})} />
                <NumberField label="CPU helpers" value={r.cpu_workers ?? NaN} minValue={0} maxValue={cpus} onChange={v => change(i, {cpu_workers: Number.isNaN(v) ? undefined : v})}
                  styles={style({width: 140})} description="Empty: as set" />
                <TextField label="Name" value={r.label || ''} onChange={v => change(i, {label: v || undefined})} styles={style({width: 160})} />
                <ActionButton isQuiet aria-label="Remove this row" onPress={() => setRows(shown.filter((_, k) => k !== i))}><Delete /></ActionButton>
              </div>
              {!dirty && w.active === i && <span className="fu-status" data-tone="info">In force now</span>}
              {r.from > r.to && r.to !== '00:00' && <span className="fu-muted">{`Runs past midnight: ${r.from} to ${r.to} the next morning.`}</span>}
            </div>
          ))}
        </div>
      )}
      {!shown.length && <p className="fu-muted" style={{margin: 0}}>No schedule: always as the settings say. Add a row to run more at weekends or at night, or fewer while you work.</p>}
      <div className={style({display: 'flex', gap: 8, flexWrap: 'wrap', alignItems: 'center'})}>
        {PRESETS.map(([label, row]) => (
          <ActionButton key={label} onPress={() => setRows([...shown, {...row, workers: Math.min(row.workers, cpus)}])}><Add /><Text>{label}</Text></ActionButton>
        ))}
        <span className={style({flexGrow: 1})} />
        {dirty && <Button variant="secondary" onPress={() => setRows(null)}>Undo</Button>}
        <Button variant="accent" isDisabled={!dirty || shown.some(r => !r.days.length)} isPending={busy} onPress={save}>Save the schedule</Button>
      </div>
      <p className="fu-muted" style={{margin: 0}}>The first row that matches the day and time is used; a run going narrows or widens to it within seconds.</p>
    </div>
  );
}
