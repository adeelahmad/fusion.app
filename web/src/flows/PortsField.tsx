// A node's own ports (the Python node's inputs and outputs), as rows: a name, a type picked from the list, and whether an
// input may be left empty.
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Checkbox} from '@react-spectrum/s2/Checkbox';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {TextField} from '@react-spectrum/s2/TextField';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import type {JsonSchema} from './model';

interface Port {name: string; type?: string; optional?: boolean}

/** What's wrong with a port's name, in words ('' when nothing is). */
export function nameTrouble(name: string, others: string[]): string {
  if (!/^[a-z][a-z0-9_]*$/.test(name)) {
    return 'Small letters, digits and _, starting with a letter.';
  }
  return others.includes(name) ? 'Two have this name.' : '';
}

export function PortsField({what, schema, value, readOnly, onChange}: {
  what: string; schema: JsonSchema; value: unknown; readOnly?: boolean; onChange: (v: unknown) => void;
}) {
  let ports: Port[] = Array.isArray(value) ? value.filter(p => p && typeof p === 'object') : [];
  let types = schema.items?.properties?.type?.['x-types'] ?? ['Any'];
  let optional = !!schema.items?.properties?.optional;
  let one = what.replace(/s$/, '').toLowerCase();
  let save = (next: Port[]) => onChange(next.length ? next : undefined);
  let edit = (i: number, p: Partial<Port>) => save(ports.map((q, j) => (j === i ? {...q, ...p} : q)));
  let add = () => {
    let n = 1;
    while (ports.some(p => p.name === `${one}_${n}`)) {
      n++;
    }
    save([...ports, {name: `${one}_${n}`, type: 'Any'}]);
  };
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
      {ports.map((p, i) => {
        let bad = nameTrouble(p.name ?? '', ports.filter((_, j) => j !== i).map(q => q.name));
        return (
          <div key={i} role="group" aria-label={`${one} ${i + 1}`} className={style({display: 'flex', gap: 8, alignItems: 'start', flexWrap: 'wrap'})}>
            <TextField size="S" label="Name" value={p.name ?? ''} isReadOnly={readOnly} isInvalid={!!bad} errorMessage={bad}
              onChange={v => edit(i, {name: v})} styles={style({width: 144})} />
            <Picker size="S" label="Type" value={p.type ?? 'Any'} isDisabled={readOnly} onChange={k => edit(i, {type: String(k)})} styles={style({width: 128})}>
              {(types.includes('Any') ? types : ['Any', ...types]).map(t => <PickerItem key={t} id={t}>{t}</PickerItem>)}
            </Picker>
            {optional && <div className={style({alignSelf: 'end'})}><Checkbox size="S" isSelected={!!p.optional} isDisabled={readOnly} onChange={v => edit(i, {optional: v})}>May be empty</Checkbox></div>}
            {!readOnly && <div className={style({alignSelf: 'end'})}><ActionButton size="S" isQuiet aria-label={`Remove ${p.name || one}`} onPress={() => save(ports.filter((_, j) => j !== i))}>Remove</ActionButton></div>}
          </div>
        );
      })}
      {!readOnly && ports.length < ((schema.maxItems as number) ?? 12) && (
        <div><ActionButton size="S" onPress={add}>{`Add an ${one}`}</ActionButton></div>
      )}
    </div>
  );
}
