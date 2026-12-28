// A step's settings as a form, made from its JSON Schema (the subset the engine checks: type, enum, minimum and
// maximum, lengths, items, required, default). A setting left at its default isn't written (the engine fills defaults
// in, and work done with a default written out or left out is the same work).
import {ReactNode, useEffect, useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Checkbox} from '@react-spectrum/s2/Checkbox';
import {ComboBox, ComboBoxItem} from '@react-spectrum/s2/ComboBox';
import {CheckboxGroup} from '@react-spectrum/s2/CheckboxGroup';
import {NumberField} from '@react-spectrum/s2/NumberField';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {Switch} from '@react-spectrum/s2/Switch';
import {TextArea} from '@react-spectrum/s2/TextArea';
import {TextField} from '@react-spectrum/s2/TextField';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {useApi} from '../api';
import {RunOnPicker, StepRunOnPicker} from '../components/RunOn';
import {CodeEditor} from './CodeEditor';
import {PortsField} from './PortsField';
import {Cases, Conditions, TestEditor} from './Conditions';
import {FlowSummary, JsonSchema} from './model';
import {ToolPicker} from './ToolPicker';

type Params = Record<string, unknown>;

function typeOf(s: JsonSchema): string {
  let t = s.type;
  if (Array.isArray(t)) {
    return t.find(x => x !== 'null') || 'string';
  }
  return t || (s.enum ? 'enum' : s.properties ? 'object' : 'string');
}

function words(key: string): string {
  let s = key.replace(/[_-]+/g, ' ').trim();
  return s ? s[0].toUpperCase() + s.slice(1) : key;
}

function shown(v: unknown): string {
  if (typeof v === 'string') {
    return v === '' ? 'empty' : v;
  }
  if (typeof v === 'boolean') {
    return v ? 'on' : 'off';
  }
  return JSON.stringify(v);
}

export function ParamsForm({schema, value, onChange, readOnly}: {
  schema: JsonSchema; value: Params; onChange: (v: Params) => void; readOnly?: boolean;
}) {
  let props = Object.entries(schema?.properties || {});
  if (!props.length) {
    return <p className="fu-sidedoc">This step has no settings.</p>;
  }
  let required = new Set(schema.required || []);
  let set = (k: string, v: unknown) => {
    let next = {...value};
    if (v === undefined) {
      delete next[k];
    } else {
      next[k] = v;
    }
    onChange(next);
  };
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 16})}>
      {props.map(([k, s]) => (
        <ParamField key={k} name={k} schema={s} value={value[k]} all={value} required={required.has(k)} readOnly={readOnly} onChange={v => set(k, v)} />
      ))}
    </div>
  );
}

function ParamField({name, schema: s, value, all, required, readOnly, onChange}: {
  name: string; schema: JsonSchema; value: unknown; all: Record<string, unknown>; required: boolean; readOnly?: boolean; onChange: (v: unknown) => void;
}) {
  let label = s.title || words(name);
  let t = typeOf(s);
  let has = value !== undefined;
  // (a choice is shown by its name in `x-names`, when it has one)
  let named = (v: unknown) => (typeof v === 'string' && s['x-names']?.[v]) || shown(v);
  let description = [s.description, s.default !== undefined ? `Default: ${named(s.default)}.` : required ? 'Needed.' : ''].filter(Boolean).join(' ');
  let reset = has && !readOnly && (
    <ActionButton size="XS" isQuiet onPress={() => onChange(undefined)}>{s.default !== undefined ? 'Use the default' : 'Clear'}</ActionButton>
  );
  let field;
  if (s['x-pick'] === 'flow') {
    field = <FlowField label={label} description={description} required={required} readOnly={readOnly} value={value} onChange={onChange} />;
  } else if (s['x-pick'] === 'condition') {
    field = <Picked label={label}><Conditions value={value} ports={['value']} none="No condition yet: add what to test." readOnly={readOnly} onChange={onChange} /></Picked>;
  } else if (s['x-pick'] === 'test') {
    field = <Picked label={label}><UntilField value={value} readOnly={readOnly} onChange={onChange} /></Picked>;
  } else if (t === 'array' && s['x-pick'] === 'ports') {
    field = <Picked label={label} description={s.description}><PortsField what={label} schema={s} value={value} readOnly={readOnly} onChange={onChange} /></Picked>;
  } else if (t === 'array' && s.items?.['x-pick'] === 'condition') {
    field = (
      <Picked label={label} description="The first case that holds is the way out taken; when none does, it’s “other”.">
        <Cases value={value} max={(s.maxItems as number) ?? 4} readOnly={readOnly} onChange={onChange} />
      </Picked>
    );
  } else if (Array.isArray(s.enum)) {
    let choices = s.enum;
    let at = choices.findIndex(c => JSON.stringify(c) === JSON.stringify(has ? value : s.default));
    field = (
      <Picker label={label} description={description} isDisabled={readOnly} value={at >= 0 ? String(at) : null}
        onChange={k => onChange(k == null ? undefined : choices[Number(k)])}>
        {choices.map((c, i) => <PickerItem key={i} id={String(i)}>{named(c)}</PickerItem>)}
      </Picker>
    );
  } else if (t === 'boolean') {
    field = (
      <div className={style({display: 'flex', flexDirection: 'column', gap: 4})}>
        <Switch isSelected={Boolean(has ? value : s.default)} isReadOnly={readOnly} onChange={v => onChange(v)}>{label}</Switch>
        {description && <span className={style({font: 'body-xs', color: 'neutral-subdued'})}>{description}</span>}
      </div>
    );
  } else if (t === 'integer' || t === 'number') {
    let min = s.minimum ?? (s.exclusiveMinimum != null ? s.exclusiveMinimum + (t === 'integer' ? 1 : 0) : undefined);
    let max = s.maximum ?? (s.exclusiveMaximum != null ? s.exclusiveMaximum - (t === 'integer' ? 1 : 0) : undefined);
    field = (
      <NumberField label={label} description={description} isReadOnly={readOnly} isRequired={required}
        value={typeof value === 'number' ? value : NaN} minValue={min} maxValue={max} step={t === 'integer' ? 1 : undefined}
        formatOptions={t === 'integer' ? {maximumFractionDigits: 0, useGrouping: false} : {maximumFractionDigits: 6, useGrouping: false}}
        onChange={v => onChange(Number.isNaN(v) ? undefined : v)} />
    );
  } else if (s.format === 'json') {
    // any JSON, shown and edited on many lines (a state machine's definition); JSON saved as text is shown as JSON
    field = <JsonField label={label} description={description} readOnly={readOnly} value={asJson(value)} onChange={onChange} />;
  } else if (t === 'string' && s.format === 'sandbox-place') {
    // where a sandbox runs: this computer or a compute node (ADR-100)
    field = <RunOnPicker label={label} description={description} isDisabled={readOnly}
      value={typeof value === 'string' ? value : ''} onChange={v => onChange(v === '' ? undefined : v)} />;
  } else if (t === 'string' && s.format === 'step-place') {
    // where one of Fusion's own steps runs: this computer, a node or a pool of rented machines (ADR-134)
    field = <StepRunOnPicker label={label} step={s['x-step'] ?? ''} description={description} isDisabled={readOnly}
      value={typeof value === 'string' ? value : ''} onChange={v => onChange(v === '' ? undefined : v)} />;
  } else if (t === 'string' && s.format === 'python') {
    field = <CodeEditor label={label} params={all} description={s.description} readOnly={readOnly} value={typeof value === 'string' ? value : ''}
      onChange={v => onChange(v === '' ? undefined : v)} />;
  } else if (t === 'string') {
    let long = s.format === 'textarea' || (s.maxLength ?? 0) > 160;
    let Field = long ? TextArea : TextField;
    field = (
      <Field label={label} description={description} isReadOnly={readOnly} isRequired={required} value={typeof value === 'string' ? value : ''}
        placeholder={typeof s.default === 'string' ? s.default : undefined}
        onChange={v => onChange(v === '' && !required ? undefined : v)} />
    );
  } else if (t === 'array' && s['x-tools']) {
    field = <ToolPicker label={label} groups={s['x-tools']} readOnly={readOnly} onChange={onChange}
      value={Array.isArray(value) ? value.map(String) : Array.isArray(s.default) ? s.default.map(String) : ['all']} />;
  } else if (t === 'array' && Array.isArray(s['x-choices'])) {
    let choices = s['x-choices'];
    let given = Array.isArray(value) ? value.map(String) : Array.isArray(s.default) ? s.default.map(String) : [];
    let others = given.filter(v => !choices.includes(v));
    field = (
      <div className={style({display: 'flex', flexDirection: 'column', gap: 4})}>
        <CheckboxGroup label={label} description={description} isReadOnly={readOnly} orientation="horizontal"
          value={given.filter(v => choices.includes(v))}
          onChange={v => onChange([...v, ...others])}>
          {choices.map(c => <Checkbox key={c} value={c}>{c}</Checkbox>)}
        </CheckboxGroup>
        <ListField label="Also these, by name" description="Single tools, separated by commas." readOnly={readOnly}
          value={others.length ? others : undefined} numbers={false}
          onChange={v => onChange([...given.filter(x => choices.includes(x)), ...(Array.isArray(v) ? v.map(String) : [])])} />
      </div>
    );
  } else if (t === 'array' && ['string', 'number', 'integer'].includes(typeOf(s.items || {}))) {
    let numbers = typeOf(s.items || {}) !== 'string';
    field = (
      <ListField label={label} description={`${description} Several: separate them with commas.`.trim()} readOnly={readOnly}
        value={Array.isArray(value) ? value : undefined} numbers={numbers} onChange={onChange} />
    );
  } else {
    field = <JsonField label={label} description={description} readOnly={readOnly} value={value} onChange={onChange} />;
  }
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 4})}>
      {field}
      {reset && <div>{reset}</div>}
    </div>
  );
}

/** A setting made of several fields, under its name. */
function Picked({label, description, children}: {label: string; description?: string; children: ReactNode}) {
  return (
    <div role="group" aria-label={label} className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
      <span className={style({font: 'ui', color: 'neutral-subdued'})}>{label}</span>
      {description && <span className="fu-sidedoc">{description}</span>}
      {children}
    </div>
  );
}

/** When a loop stops: a test on each round's result, or none (the body says when). */
function UntilField({value, readOnly, onChange}: {value: unknown; readOnly?: boolean; onChange: (v: unknown) => void}) {
  let test = value && typeof value === 'object' && 'cmp' in value ? (value as {path?: string; cmp?: string; value?: unknown}) : null;
  return (
    <>
      <Switch isSelected={!!test} isReadOnly={readOnly} onChange={v => onChange(v ? {cmp: 'exists'} : undefined)}>Stop when a round’s result passes a test</Switch>
      {test ? <div className="fu-cond"><TestEditor value={test} readOnly={readOnly} onChange={onChange} /></div>
        : <span className="fu-sidedoc">Without a test, it goes on until the body says stop, or the most rounds.</span>}
    </>
  );
}

/** One of the workflows, found by typing part of its name (a loop's body, a sub-flow); one typed in that isn't there
 * yet stays shown. */
function FlowField({label, description, required, readOnly, value, onChange}: {
  label: string; description: string; required: boolean; readOnly?: boolean; value: unknown; onChange: (v: unknown) => void;
}) {
  let list = useApi<{flows: (FlowSummary & {steps?: string[]})[]}>('/api/flows');
  let flows = list.data?.flows || [];
  let current = typeof value === 'string' ? value : '';
  let items = current && !flows.some(f => f.id === current) ? [{id: current, title: `${current} (not found)`}, ...flows] : flows;
  let name = (f: {id: string; title?: string}) => (f.title ? `${f.title} (${f.id})` : f.id);
  return (
    <ComboBox label={label} description={description} isDisabled={readOnly} isRequired={required} placeholder="Type to find a workflow"
      menuTrigger="focus" selectedKey={current || null} onSelectionChange={k => onChange(k == null ? undefined : String(k))}>
      {items.map(f => <ComboBoxItem key={f.id} id={f.id} textValue={name(f)}>{name(f)}</ComboBoxItem>)}
    </ComboBox>
  );
}

function ListField({label, description, value, numbers, readOnly, onChange}: {
  label: string; description: string; value: unknown[] | undefined; numbers: boolean; readOnly?: boolean; onChange: (v: unknown) => void;
}) {
  let [text, setText] = useState(value ? value.join(', ') : '');
  useEffect(() => setText(value ? value.join(', ') : ''), [JSON.stringify(value)]);
  return (
    <TextField label={label} description={description} isReadOnly={readOnly} value={text}
      onChange={t => {
        setText(t);
        let parts = t.split(',').map(x => x.trim()).filter(Boolean);
        onChange(!parts.length ? undefined : numbers ? parts.map(Number).filter(n => !Number.isNaN(n)) : parts);
      }} />
  );
}

/** A value saved as JSON text, as the JSON it holds; anything else as it is. */
function asJson(value: unknown): unknown {
  if (typeof value !== 'string') {
    return value;
  }
  try {
    return JSON.parse(value);
  } catch {
    return value;
  }
}

function JsonField({label, description, value, readOnly, onChange}: {
  label: string; description: string; value: unknown; readOnly?: boolean; onChange: (v: unknown) => void;
}) {
  let [text, setText] = useState(value === undefined ? '' : JSON.stringify(value, null, 2));
  let [bad, setBad] = useState('');
  useEffect(() => setText(value === undefined ? '' : JSON.stringify(value, null, 2)), [JSON.stringify(value)]);
  return (
    <TextArea label={`${label} (JSON)`} description={bad || description} isReadOnly={readOnly} value={text} isInvalid={!!bad}
      errorMessage={bad}
      onChange={t => {
        setText(t);
        if (!t.trim()) {
          setBad('');
          onChange(undefined);
          return;
        }
        try {
          onChange(JSON.parse(t));
          setBad('');
        } catch (e: any) {
          setBad(`Not JSON yet: ${e.message}`);
        }
      }} />
  );
}
