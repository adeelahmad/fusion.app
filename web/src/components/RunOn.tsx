// Where a sandbox runs (ADR-100): this machine or one of the compute nodes. One picker for every place that starts a
// sandbox (the chat's shell, a workflow's command or agent, OpenRefine, Label Studio, speech training, Settings).
// A remote sandbox is reached over the mesh or the private network only, never the public internet.
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {useApi} from '../api';

/** One machine sandboxes can run on (`GET /api/sandboxes/settings`). */
export interface SandboxMachine {
  /** `here` or `node:<id>` */
  place: string;
  name: string;
  ready: boolean;
  /** why not, or how it's reached */
  note: string;
}

export interface SandboxSettings {
  keep_days: number;
  default_keep_days: number;
  place: string;
  machines: SandboxMachine[];
  serve_nodes: boolean;
  /** Fusion's own steps that can run on another machine (`asr.whisper`), and where. */
  step_machines?: Record<string, StepMachine[]>;
}

/** A machine one of Fusion's own steps can run on. */
export interface StepMachine extends SandboxMachine {
  /** its Fusion runs the step on a GPU */
  gpu: boolean;
}

export const useSandboxSettings = () => useApi<SandboxSettings>('/api/sandboxes/settings');

const DEFAULT = '__default';

/**
 * Picks where a sandbox runs. `value` is the place as kept (`''` for the default, `here`, `node:<id>`); with
 * `noDefault` the default isn't offered (Settings, where the default itself is picked).
 */
export function RunOnPicker({value, onChange, label = 'Run on', description, noDefault, isDisabled}: {
  value: string | undefined;
  onChange: (place: string) => void;
  label?: string;
  description?: string;
  noDefault?: boolean;
  isDisabled?: boolean;
}) {
  let res = useSandboxSettings();
  let s = res.data;
  let machines = s?.machines ?? [{place: 'here', name: 'This computer', ready: true, note: ''}];
  let shownDefault = s ? machines.find(m => m.place === (s.place || 'here'))?.name ?? 'this computer' : 'this computer';
  let v = value || (noDefault ? 'here' : DEFAULT);
  let picked = machines.find(m => m.place === v);
  let hint = picked && !picked.ready ? picked.note : description ?? (picked?.note || undefined);
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 4})}>
      <Picker label={label || undefined} aria-label={label || 'Machine'} isDisabled={isDisabled} value={v} onChange={k => onChange(k == null || k === DEFAULT ? '' : String(k))}
        description={hint} styles={style({width: 280})}>
        {[
          ...(noDefault ? [] : [<PickerItem key={DEFAULT} id={DEFAULT}>{`Default (${shownDefault})`}</PickerItem>]),
          ...machines.map(m => (
            <PickerItem key={m.place} id={m.place}>{m.ready ? m.name : `${m.name} (can't now)`}</PickerItem>
          )),
        ]}
      </Picker>
    </div>
  );
}

/**
 * Picks where one of Fusion's own steps runs (ADR-134): `''` is this computer (the setting for sandboxes doesn't move
 * these), else `node:<id>` or `pool:<id>`. A saved place that's no longer there stays shown, so it can be changed.
 */
export function StepRunOnPicker({step, value, onChange, label = 'Run on', description, isDisabled}: {
  step: string;
  value: string | undefined;
  onChange: (place: string) => void;
  label?: string;
  description?: string;
  isDisabled?: boolean;
}) {
  let res = useSandboxSettings();
  let machines = (res.data?.step_machines?.[step] ?? []).filter(m => m.place !== 'here');
  let v = value || 'here';
  let picked = machines.find(m => m.place === v);
  // the queue shared over the owner's machines, and a pool's too when it grows long (ADR-169)
  let shared = [
    {place: 'spread', name: 'This computer and my other machines', note: 'Each file goes to whichever of your machines is free: this one first, then your nodes.'},
    ...machines.filter(m => m.place.startsWith('pool:')).map(p => ({place: `spread:${p.place}`, name: `My machines, then ${p.name}`,
      note: 'Your own machines first. When files pile up, the pool starts a machine, within its limit and your budget.'})),
  ];
  let share = shared.find(s => s.place === v);
  let lost = v !== 'here' && !picked && !share;
  return (
    <Picker label={label} isDisabled={isDisabled} value={v} onChange={k => onChange(k == null || k === 'here' ? '' : String(k))}
      description={lost && res.data ? 'This machine or pool is no longer there: pick another.' : share?.note || picked?.note || description} styles={style({width: 280})}>
      {[
        <PickerItem key="here" id="here">This computer</PickerItem>,
        ...shared.map(m => <PickerItem key={m.place} id={m.place}>{m.name}</PickerItem>),
        ...machines.map(m => <PickerItem key={m.place} id={m.place}>{m.ready ? m.name : `${m.name} (can't now)`}</PickerItem>),
        ...(lost ? [<PickerItem key={v} id={v}>{v}</PickerItem>] : []),
      ]}
    </Picker>
  );
}
