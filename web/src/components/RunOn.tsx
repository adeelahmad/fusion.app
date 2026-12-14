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
