// The workflow engine's limits (flows.json): runs at once, tries again after a failure and the waits before each, and
// the most steps one file may take in a run. A running engine takes them at once. Used in Flows › Engine settings and
// on the System page's Workflow engine.
import {useEffect, useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {NumberField} from '@react-spectrum/s2/NumberField';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {ApiError, put, useApi} from '../api';
import {ErrorNote, Loading} from '../components/Page';

export interface Limits {
  max_parallel_runs: number;
  max_retries: number;
  retry_waits_s: number[];
  max_steps: number;
}

export const LIMIT_KEYS: (keyof Limits)[] = ['max_parallel_runs', 'max_retries', 'retry_waits_s', 'max_steps'];

/** Waits as written ("60, 300, 1800") as seconds; null when one isn't a whole number. */
export function parseWaits(text: string): number[] | null {
  let parts = text.split(/[,\s]+/).filter(Boolean);
  if (!parts.length || parts.some(p => !/^\d+$/.test(p))) {
    return null;
  }
  return parts.map(Number);
}

/** The limits in a line: "4 runs at once · 3 tries again after 60s, 300s, 1800s · 5000 steps a file". */
export function limitsLine(l: Partial<Limits> | undefined): string {
  if (!l) {
    return '';
  }
  let runs = l.max_parallel_runs ? `${l.max_parallel_runs} runs at once` : 'any number of runs at once';
  let tries = l.max_retries == null ? 'tries again as each step says'
    : `${l.max_retries} ${l.max_retries === 1 ? 'try' : 'tries'} again${l.max_retries && l.retry_waits_s?.length ? ` after ${l.retry_waits_s.map(s => `${s}s`).join(', ')}` : ''}`;
  let steps = l.max_steps ? `${l.max_steps.toLocaleString()} steps a file` : 'no limit on steps';
  return `${runs} · ${tries} · ${steps}`;
}

/** The four fields, over settings the caller keeps. */
export function EngineLimitFields({s, setS}: {s: Limits; setS: (l: Limits) => void}) {
  let [waits, setWaits] = useState(s.retry_waits_s.join(', '));
  useEffect(() => setWaits(s.retry_waits_s.join(', ')), [s.retry_waits_s.join(',')]);
  let bad = parseWaits(waits) === null;
  let num = (v: number, fallback: number) => (Number.isNaN(v) ? fallback : Math.max(0, Math.round(v)));
  return (
    <div className={style({display: 'flex', gap: 16, flexWrap: 'wrap', alignItems: 'start'})}>
      <NumberField label="Runs at once" value={s.max_parallel_runs} minValue={0} maxValue={1000}
        description="0: no limit. The rest wait their turn, oldest first; a sub-flow's run doesn't count."
        onChange={v => setS({...s, max_parallel_runs: num(v, 4)})} styles={style({width: 240})} />
      <NumberField label="Tries again after a failure" value={s.max_retries} minValue={0} maxValue={100}
        description="At most, for every step."
        onChange={v => setS({...s, max_retries: num(v, 3)})} styles={style({width: 240})} />
      <TextField label="Waits before each try (seconds)" value={waits} styles={style({width: 260})}
        isInvalid={bad} errorMessage="Whole numbers of seconds, such as 60, 300, 1800"
        description="The last repeats when there are more tries than waits. A step with waits of its own keeps them."
        onChange={v => {
          setWaits(v);
          let w = parseWaits(v);
          if (w) {
            setS({...s, retry_waits_s: w});
          }
        }} />
      <NumberField label="Most steps for one file in a run" value={s.max_steps} minValue={0} maxValue={10_000_000}
        description="0: no limit. Each step, each element of a for-each, counts. Past it the file stops with why, so a flow can't go on without end."
        onChange={v => setS({...s, max_steps: num(v, 5000)})} styles={style({width: 300})} />
    </div>
  );
}

/** The limits on their own: loaded, edited, saved (taken at once). */
export function EngineLimitsForm({onSaved}: {onSaved?: () => void}) {
  let res = useApi<{settings: Limits & Record<string, unknown>; running: boolean}>('/api/flows/settings');
  let [s, setS] = useState<Limits | null>(null);
  let [busy, setBusy] = useState(false);
  useEffect(() => {
    res.data && setS(res.data.settings);
  }, [res.data]);
  if (!s) {
    return res.error ? <ErrorNote error={res.error} onRetry={res.reload} /> : <Loading />;
  }
  let changes: Partial<Limits> = {};
  for (let k of LIMIT_KEYS) {
    if (JSON.stringify(s[k]) !== JSON.stringify(res.data?.settings[k])) {
      (changes as any)[k] = s[k];
    }
  }
  let save = async () => {
    setBusy(true);
    try {
      await put('/api/flows/settings', changes);
      ToastQueue.positive(res.data?.running ? 'Saved: the engine took them at once.' : 'Saved: the engine takes them when it starts.', {timeout: 3000});
      res.reload();
      onSaved?.();
    } catch (e: any) {
      ToastQueue.negative(`Not saved: ${e instanceof ApiError ? e.message : String(e)}`);
    } finally {
      setBusy(false);
    }
  };
  return (
    <form className={style({display: 'flex', flexDirection: 'column', gap: 16, alignItems: 'start'})}
      onSubmit={e => {
        e.preventDefault();
        if (Object.keys(changes).length) {
          save();
        }
      }}>
      <EngineLimitFields s={s} setS={setS} />
      <Button type="submit" variant="accent" isDisabled={!Object.keys(changes).length} isPending={busy}>Save</Button>
    </form>
  );
}
