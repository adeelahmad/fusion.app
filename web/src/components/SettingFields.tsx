// A few settings, edited in place (a worker's, in System): label, help, the control for its type, Save.
import {nowNames} from '../names';
import {useEffect, useMemo, useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {NumberField} from '@react-spectrum/s2/NumberField';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {Switch} from '@react-spectrum/s2/Switch';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {post, useApi} from '../api';

interface Setting {key: string; label: string; help: string; type: string; default: any; choices?: any[]; min?: number | null; max?: number | null; step?: number | null; restart?: boolean; plain?: boolean}

const same = (a: any, b: any) => JSON.stringify(a ?? null) === JSON.stringify(b ?? null);

export function SettingFields({keys, note, onSaved}: {keys: string[]; note?: string; onSaved?: () => void}) {
  let res = useApi<any>('/api/settings');
  let schema: Setting[] = useMemo(() => (res.data?.schema || []).filter((s: Setting) => keys.includes(s.key))
    .sort((a: Setting, b: Setting) => keys.indexOf(a.key) - keys.indexOf(b.key)), [res.data, keys.join(',')]);
  let saved = res.data?.settings || {};
  let [values, setValues] = useState<Record<string, any>>({});
  let [busy, setBusy] = useState(false);
  useEffect(() => {
    if (res.data) {
      setValues(Object.fromEntries(keys.map(k => [k, res.data.settings?.[k]])));
    }
  }, [res.data, keys.join(',')]);
  let changed = keys.filter(k => !same(values[k], saved[k]));
  let save = async () => {
    setBusy(true);
    try {
      let got = await post<any>('/api/settings', Object.fromEntries(changed.map(k => [k, values[k]])));
      ToastQueue.positive(got.restart?.length ? 'Saved: applies once Fusion restarts' : 'Saved', {timeout: 3000});
      res.reload();
      onSaved?.();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    } finally {
      setBusy(false);
    }
  };
  if (!res.data) {
    return <span className={style({font: 'body-sm', color: 'neutral-subdued'})}>Loading…</span>;
  }
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 16})}>
      {note && <span className={style({font: 'body-sm', color: 'neutral-subdued'})}>{note}</span>}
      {schema.map(st => {
        let v = values[st.key];
        let set = (x: any) => setValues(o => ({...o, [st.key]: x}));
        let help = [st.help && nowNames(st.help), st.restart ? 'applies once Fusion restarts' : ''].filter(Boolean).join(' · ');
        let full = style({width: 'full'});
        if (st.type === 'bool') {
          return (
            <div key={st.key} className={style({display: 'flex', flexDirection: 'column', gap: 2})}>
              <Switch isSelected={!!v} onChange={set}>{st.label}</Switch>
              {help && <span className={style({font: 'body-xs', color: 'neutral-subdued'})}>{help}</span>}
            </div>
          );
        }
        if (st.choices?.length) {
          let numeric = typeof st.choices[0] === 'number';
          return (
            <Picker key={st.key} label={st.label} description={help} value={v == null ? null : String(v)} styles={full}
              onChange={k => set(numeric ? Number(k) : String(k))}>
              {st.choices.map(c => <PickerItem key={String(c)} id={String(c)}>{String(c)}</PickerItem>)}
            </Picker>
          );
        }
        if (st.type === 'int' || st.type === 'float') {
          return (
            <NumberField key={st.key} label={st.label} description={help} value={typeof v === 'number' ? v : Number(v) || 0} styles={full}
              minValue={st.min ?? undefined} maxValue={st.max ?? undefined} step={st.step ?? undefined}
              formatOptions={st.plain ? {useGrouping: false} : st.type === 'float' ? {maximumFractionDigits: 3} : undefined}
              onChange={x => set(Number.isNaN(x) ? st.default : x)} />
          );
        }
        if (st.type === 'list') {
          return (
            <TextField key={st.key} label={st.label} description={`${help}${help ? ' · ' : ''}comma separated`} styles={full}
              value={Array.isArray(v) ? v.join(', ') : String(v ?? '')}
              onChange={x => set(x.split(',').map(p => p.trim()).filter(Boolean))} />
          );
        }
        return <TextField key={st.key} label={st.label} description={help} value={v ?? ''} onChange={set} styles={full} />;
      })}
      <div className={style({display: 'flex', gap: 8})}>
        <Button variant="accent" isDisabled={!changed.length} isPending={busy} onPress={save}>Save</Button>
        <Button variant="secondary" isDisabled={!changed.length} onPress={() => setValues(Object.fromEntries(keys.map(k => [k, saved[k]])))}>Undo changes</Button>
      </div>
    </div>
  );
}
