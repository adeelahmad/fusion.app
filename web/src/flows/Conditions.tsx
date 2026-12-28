// Conditions picked from lists instead of written as JSON: a node's or a connection's "only when", if/else's test,
// the switch's cases, and the loop's "until". What is saved is the engine's own predicate (rust/flow/src/predicate.rs),
// so a condition written by hand opens here, and one too deep for the list (a group inside a group) stays as JSON.
import {ReactNode, useEffect, useRef, useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Checkbox} from '@react-spectrum/s2/Checkbox';
import {CheckboxGroup} from '@react-spectrum/s2/CheckboxGroup';
import {NumberField} from '@react-spectrum/s2/NumberField';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {Text} from '@react-spectrum/s2/Text';
import {TextField} from '@react-spectrum/s2/TextField';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import Add from '@react-spectrum/s2/icons/Add';
import Delete from '@react-spectrum/s2/icons/Delete';
import {useApi} from '../api';

/** A predicate as it is saved. */
export type Pred = {op?: string; [k: string]: any};

const KINDS: [string, string][] = [['audio', 'Sound'], ['video', 'Video'], ['image', 'Picture'], ['document', 'Document'],
  ['email', 'Email'], ['webpage', 'Web page'], ['sequence', 'Picture sequence'], ['mailbox', 'Mailbox'], ['archive', 'Archive'], ['other', 'Anything else']];

// what each fact holds decides the tests offered and how a value is kept
type Holds = 'text' | 'number' | 'date' | 'any';
const FACTS: [string, string, Holds][] = [['title', 'Title', 'text'], ['description', 'Description', 'text'], ['author', 'Author', 'text'],
  ['language', 'Language (en, ur, …)', 'text'], ['tags', 'Tags', 'text'], ['caption', 'Caption', 'text'], ['dated', 'Date', 'date'],
  ['duration', 'Length in seconds', 'number'], ['pages', 'Number of pages', 'number'], ['items', 'Number of items', 'number'],
  ['width', 'Width in pixels', 'number'], ['height', 'Height in pixels', 'number'], ['lat', 'Latitude', 'number'], ['lon', 'Longitude', 'number']];

const TESTS: Record<string, string> = {eq: 'is', ne: 'isn’t', gt: 'is more than', ge: 'is at least', lt: 'is less than', le: 'is at most',
  like: 'has (upper or lower case)', contains: 'has exactly', in: 'is one of', exists: 'is there', missing: 'isn’t there'};
const BY_HOLDS: Record<Holds, string[]> = {
  text: ['like', 'eq', 'ne', 'in', 'contains', 'exists', 'missing'],
  number: ['gt', 'ge', 'lt', 'le', 'eq', 'ne', 'exists', 'missing'],
  date: ['ge', 'lt', 'exists', 'missing'],
  any: Object.keys(TESTS)
};
const UNITS: [string, string, number][] = [['B', 'bytes', 1], ['KB', 'KB', 1024], ['MB', 'MB', 1024 ** 2], ['GB', 'GB', 1024 ** 3]];

const LEAVES = ['kind', 'ext', 'mime', 'path', 'collection', 'size', 'fact', 'output'];

/** A leaf, and whether it is turned round ("isn't"). */
function leaf(p: Pred): {p: Pred; not: boolean} | null {
  if (p?.op === 'not' && p.of && LEAVES.includes(p.of.op)) {
    return {p: p.of, not: true};
  }
  return p && LEAVES.includes(p.op || '') ? {p, not: false} : null;
}

/** The rows a predicate shows as, or null when it is too deep for a list. */
export function rowsOf(v: unknown): {join: 'all' | 'any'; rows: Pred[]} | null {
  if (v === undefined || v === null || (typeof v === 'object' && !Object.keys(v as object).length)) {
    return {join: 'all', rows: []};
  }
  let p = v as Pred;
  if (p.op === 'always') {
    return {join: 'all', rows: []};
  }
  if ((p.op === 'all' || p.op === 'any') && Array.isArray(p.of)) {
    return p.of.every(leaf) ? {join: p.op, rows: p.of} : null;
  }
  return leaf(p) ? {join: 'all', rows: [p]} : null;
}

function bare(cmp: string): boolean {
  return cmp === 'exists' || cmp === 'missing';
}

function filled(v: unknown): boolean {
  return Array.isArray(v) ? v.length > 0 : v !== undefined && v !== null && v !== '';
}

/** Whether a row says enough to be saved. */
export function complete(row: Pred): boolean {
  let l = leaf(row);
  if (!l) {
    return false;
  }
  let p = l.p;
  switch (p.op) {
    case 'kind': case 'ext': return filled(p.any);
    case 'mime': case 'path': return filled(p.glob);
    case 'collection': return typeof p.id === 'number';
    case 'size': return typeof p.bytes === 'number';
    case 'fact': return filled(p.key) && (bare(p.cmp) || filled(p.value));
    case 'output': return filled(p.port) && (bare(p.test?.cmp) || filled(p.test?.value));
  }
  return false;
}

/** The predicate a list of rows stands for (none finished yet: nothing). */
export function predOf(join: 'all' | 'any', rows: Pred[]): Pred | undefined {
  let done = rows.filter(complete);
  return !done.length ? undefined : done.length === 1 ? done[0] : {op: join, of: done};
}

/** What was typed, as the value it means: a number, yes/no, or text ("12" in quotes stays text). */
export function valueOf(t: string): unknown {
  let s = t.trim();
  if (/^-?\d+(\.\d+)?$/.test(s)) {
    return Number(s);
  }
  if (s === 'true' || s === 'false') {
    return s === 'true';
  }
  return /^".*"$/.test(s) && s.length > 1 ? s.slice(1, -1) : t;
}

function typed(v: unknown): string {
  if (typeof v === 'string') {
    return valueOf(v) === v ? v : `"${v}"`;
  }
  return v === undefined || v === null ? '' : typeof v === 'object' ? JSON.stringify(v) : String(v);
}

/** `facts.language` for the pointer `/facts/language`, and back; a pointer with odd names in it is shown as it is. */
export function dotted(pointer: string): string {
  return !pointer || /[.~]/.test(pointer) || !pointer.startsWith('/') ? pointer : pointer.slice(1).split('/').join('.');
}

export function pointerOf(t: string): string {
  let s = t.trim();
  return !s || s.startsWith('/') ? s : '/' + s.split('.').filter(Boolean).join('/');
}

const col = style({display: 'flex', flexDirection: 'column', gap: 8});

/** A value typed in, kept as text while it is being typed (so "1." or a trailing comma isn't lost). */
function Typed({label, description, value, many, holds, readOnly, onChange}: {
  label: string; description?: string; value: unknown; many?: boolean; holds: Holds; readOnly?: boolean; onChange: (v: unknown) => void;
}) {
  let read = (t: string) => {
    let one = (x: string) => (holds === 'text' ? x : valueOf(x));
    return many ? t.split(',').map(x => x.trim()).filter(Boolean).map(one) : one(t);
  };
  let write = (v: unknown) => (Array.isArray(v) ? v.map(x => (holds === 'text' ? String(x) : typed(x))).join(', ') : holds === 'text' && typeof v === 'string' ? v : typed(v));
  let [text, setText] = useState(write(value));
  let last = useRef(JSON.stringify(value));
  useEffect(() => {
    if (JSON.stringify(value) !== last.current) {
      last.current = JSON.stringify(value);
      setText(write(value));
    }
  }, [JSON.stringify(value)]);
  return (
    <TextField label={label} description={description} isReadOnly={readOnly} value={text}
      onChange={t => {
        setText(t);
        let v = read(t);
        last.current = JSON.stringify(v);
        onChange(v);
      }} />
  );
}

/** The test and what it compares with. */
function TestFields({cmp, value, holds, readOnly, onChange}: {
  cmp: string; value: unknown; holds: Holds; readOnly?: boolean; onChange: (cmp: string, value: unknown) => void;
}) {
  let choices = BY_HOLDS[holds].includes(cmp) ? BY_HOLDS[holds] : [cmp, ...BY_HOLDS[holds]];
  let many = cmp === 'in';
  let field: ReactNode = null;
  if (bare(cmp)) {
    field = null;
  } else if (holds === 'number') {
    field = <NumberField label="Value" isReadOnly={readOnly} value={typeof value === 'number' ? value : NaN}
      formatOptions={{maximumFractionDigits: 6, useGrouping: false}} onChange={v => onChange(cmp, Number.isNaN(v) ? undefined : v)} />;
  } else if (holds === 'date') {
    let d = typeof value === 'number' ? new Date(value * 1000) : null;
    let two = (n: number) => String(n).padStart(2, '0');
    field = <label className={style({display: 'flex', flexDirection: 'column', gap: 4, font: 'ui-sm', color: 'neutral-subdued'})}>Day
      <input type="date" className="fu-json" style={{minHeight: 0, resize: 'none'}} readOnly={readOnly}
        value={d ? `${d.getFullYear()}-${two(d.getMonth() + 1)}-${two(d.getDate())}` : ''}
        onChange={e => onChange(cmp, e.target.value ? new Date(`${e.target.value}T00:00:00`).getTime() / 1000 : undefined)} /></label>;
  } else {
    field = <Typed label="Value" value={value} many={many} holds={holds} readOnly={readOnly}
      description={many ? 'Separate them with commas.' : undefined} onChange={v => onChange(cmp, v)} />;
  }
  return (
    <>
      <Picker label="Test" isDisabled={readOnly} value={cmp}
        onChange={k => {
          let to = String(k);
          onChange(to, bare(to) ? undefined : to === 'in' ? (Array.isArray(value) ? value : filled(value) ? [value] : undefined) : Array.isArray(value) ? value[0] : value);
        }}>
        {choices.map(c => <PickerItem key={c} id={c}>{holds === 'date' && c === 'ge' ? 'is on or after' : holds === 'date' && c === 'lt' ? 'is before' : TESTS[c] || c}</PickerItem>)}
      </Picker>
      {field}
    </>
  );
}

function SizeFields({p, readOnly, onChange}: {p: Pred; readOnly?: boolean; onChange: (p: Pred) => void}) {
  let start = [...UNITS].reverse().find(u => typeof p.bytes === 'number' && p.bytes >= u[2] && p.bytes % u[2] === 0) || UNITS[2];
  let [unit, setUnit] = useState(start[0]);
  let by = UNITS.find(u => u[0] === unit)![2];
  return (
    <>
      <Picker label="Test" isDisabled={readOnly} value={p.cmp} onChange={k => onChange({...p, cmp: String(k)})}>
        {['gt', 'ge', 'lt', 'le', 'eq', 'ne'].map(c => <PickerItem key={c} id={c}>{TESTS[c]}</PickerItem>)}
      </Picker>
      <NumberField label="Size" isReadOnly={readOnly} minValue={0} value={typeof p.bytes === 'number' ? p.bytes / by : NaN}
        onChange={v => onChange({...p, bytes: Number.isNaN(v) ? undefined : Math.round(v * by)})} />
      <Picker label="Unit" isDisabled={readOnly} value={unit} onChange={k => {
        let to = UNITS.find(u => u[0] === k)!;
        setUnit(to[0]);
        if (typeof p.bytes === 'number') {
          onChange({...p, bytes: Math.round((p.bytes / by) * to[2])});
        }
      }}>
        {UNITS.map(u => <PickerItem key={u[0]} id={u[0]}>{u[1]}</PickerItem>)}
      </Picker>
    </>
  );
}

function CollectionField({id, readOnly, onChange}: {id: unknown; readOnly?: boolean; onChange: (id: number) => void}) {
  let list = useApi<{id: number; name: string}[]>('/api/collections');
  let all = list.data || [];
  let items = typeof id === 'number' && !all.some(c => c.id === id) ? [{id, name: `Collection ${id}`}, ...all] : all;
  if (list.data && !items.length) {
    return <span className="fu-sidedoc">You have no collections yet. Make one in Library first.</span>;
  }
  return (
    <Picker label="Collection" isDisabled={readOnly} value={typeof id === 'number' ? String(id) : null} onChange={k => onChange(Number(k))}>
      {items.map(c => <PickerItem key={c.id} id={String(c.id)}>{c.name}</PickerItem>)}
    </Picker>
  );
}

/** Where a value given by a step is looked at, and its test (`{path, cmp, value}`): also the loop's "until". */
export function TestEditor({value, readOnly, onChange}: {
  value: {path?: string; cmp?: string; value?: unknown}; readOnly?: boolean; onChange: (v: {path?: string; cmp: string; value?: unknown}) => void;
}) {
  let [path, setPath] = useState(dotted(value.path || ''));
  useEffect(() => {
    if (pointerOf(path) !== (value.path || '')) {
      setPath(dotted(value.path || ''));
    }
  }, [value.path]);
  let put = (at: string, cmp: string, v: unknown) => {
    let next: {path?: string; cmp: string; value?: unknown} = {cmp};
    if (at) {
      next.path = at;
    }
    if (v !== undefined) {
      next.value = v;
    }
    onChange(next);
  };
  return (
    <>
      <TextField label="Part of the value" description="A field inside it, such as language or result.score. Empty: the whole value." isReadOnly={readOnly}
        value={path} onChange={t => {
          setPath(t);
          put(pointerOf(t), value.cmp || 'eq', value.value);
        }} />
      <TestFields cmp={value.cmp || 'eq'} value={value.value} holds="any" readOnly={readOnly} onChange={(c, v) => put(value.path || '', c, v)} />
    </>
  );
}

function fresh(what: string, port: string): Pred {
  let [op, key] = what.split(':');
  switch (op) {
    case 'kind': return {op, any: []};
    case 'ext': return {op, any: []};
    case 'mime': case 'path': return {op, glob: ''};
    case 'collection': return {op};
    case 'size': return {op, cmp: 'gt'};
    case 'output': return {op, port, test: {cmp: 'eq'}};
  }
  let holds = FACTS.find(f => f[0] === key)?.[2] || 'any';
  return {op: 'fact', key: key || '', cmp: key ? BY_HOLDS[holds][0] : 'eq'};
}

function Row({row, ports, resource, readOnly, onChange, onRemove}: {
  row: Pred; ports: string[]; resource: boolean; readOnly?: boolean; onChange: (p: Pred) => void; onRemove: () => void;
}) {
  let {p, not} = leaf(row)!;
  let put = (next: Pred, turned = not) => onChange(turned ? {op: 'not', of: next} : next);
  let known = p.op === 'fact' && FACTS.find(f => f[0] === p.key);
  let what = p.op === 'fact' ? (known ? `fact:${p.key}` : 'fact:') : p.op!;
  let turn = (
    <Picker label="Test" isDisabled={readOnly} value={not ? 'not' : 'is'} onChange={k => put(p, k === 'not')}>
      <PickerItem id="is">{p.op === 'collection' ? 'is in' : 'is'}</PickerItem>
      <PickerItem id="not">{p.op === 'collection' ? 'isn’t in' : 'isn’t'}</PickerItem>
    </Picker>
  );
  let choices: [string, string][] = [];
  if (ports.length || p.op === 'output') {
    choices.push(['output', resource ? 'The value it was given' : 'The value itself']);
  }
  choices.push(['kind', 'Kind of file'], ['ext', 'File ending'], ['size', 'File size'], ['path', 'Folder or name'],
    ['collection', 'Collection'], ['mime', 'File type (MIME)'], ...FACTS.map(([k, l]): [string, string] => [`fact:${k}`, l]), ['fact:', 'Another detail, by name']);
  let body: ReactNode = null;
  switch (p.op) {
    case 'kind':
      body = <>{turn}
        <CheckboxGroup label="Any of" isReadOnly={readOnly} value={p.any || []} onChange={v => put({...p, any: v})}>
          {KINDS.map(([k, l]) => <Checkbox key={k} value={k}>{l}</Checkbox>)}
        </CheckboxGroup></>;
      break;
    case 'ext':
      body = <>{turn}<Typed label="Endings" description="Such as pdf, docx. Separate them with commas." many holds="text" readOnly={readOnly} value={p.any}
        onChange={v => put({...p, any: (v as string[]).map(x => x.replace(/^\./, '').toLowerCase())})} /></>;
      break;
    case 'mime':
      body = <>{turn}<TextField label="Type" description="* stands for anything: image/*" isReadOnly={readOnly} value={p.glob || ''} onChange={v => put({...p, glob: v})} /></>;
      break;
    case 'path':
      body = <>{turn}<TextField label="Path" description="* stands for anything in a name, ** for any folders: **/Invoices/*" isReadOnly={readOnly} value={p.glob || ''} onChange={v => put({...p, glob: v})} /></>;
      break;
    case 'collection':
      body = <>{turn}<CollectionField id={p.id} readOnly={readOnly} onChange={id => put({...p, id})} /></>;
      break;
    case 'size':
      body = <SizeFields p={p} readOnly={readOnly} onChange={x => put(x)} />;
      break;
    case 'fact':
      body = <>
        {!known && <TextField label="Detail" description="Its name, such as exif.make" isReadOnly={readOnly} value={p.key || ''} onChange={v => put({...p, key: v})} />}
        <TestFields cmp={p.cmp} value={p.value} holds={known ? known[2] : 'any'} readOnly={readOnly}
          onChange={(cmp, value) => {
            let next: Pred = {...p, cmp, value};
            if (value === undefined) {
              delete next.value;
            }
            put(next);
          }} /></>;
      break;
    case 'output':
      body = <>
        {(ports.length > 1 || !ports.includes(p.port)) && (
          <Picker label="Which value" isDisabled={readOnly} value={p.port || null} onChange={k => put({...p, port: String(k)})}>
            {[...new Set([...ports, ...(p.port ? [p.port] : [])])].map(x => <PickerItem key={x} id={x}>{x}</PickerItem>)}
          </Picker>
        )}
        <TestEditor value={p.test || {}} readOnly={readOnly} onChange={test => put({...p, test})} /></>;
      break;
  }
  return (
    <div className="fu-cond" role="group" aria-label="Condition">
      <Picker label="What" isDisabled={readOnly} value={what} onChange={k => onChange(fresh(String(k), ports[0] || 'value'))}>
        {choices.map(([k, l]) => <PickerItem key={k} id={k}>{l}</PickerItem>)}
      </Picker>
      {not && p.op !== 'kind' && p.op !== 'ext' && p.op !== 'mime' && p.op !== 'path' && p.op !== 'collection' && (
        <Checkbox isSelected isReadOnly={readOnly} onChange={() => put(p, false)}>Turned round (must not hold)</Checkbox>
      )}
      {body}
      {!complete(row) && !readOnly && <span className="fu-sidedoc">Not used until it’s filled in.</span>}
      {!readOnly && <div><ActionButton size="S" isQuiet onPress={onRemove}><Delete /><Text>Remove</Text></ActionButton></div>}
    </div>
  );
}

/** The same as JSON, for conditions the list can't show, and for people who like it. */
function AsJson({value, readOnly, onChange}: {value: unknown; readOnly?: boolean; onChange: (v: unknown) => void}) {
  let [text, setText] = useState(value === undefined ? '' : JSON.stringify(value, null, 2));
  let [bad, setBad] = useState('');
  return (
    <>
      <textarea className="fu-json" style={{minHeight: 120}} aria-label="Condition as JSON" value={text} readOnly={readOnly}
        onChange={e => {
          let t = e.target.value;
          setText(t);
          if (!t.trim()) {
            setBad('');
            onChange(undefined);
            return;
          }
          try {
            let v = JSON.parse(t);
            setBad('');
            onChange(v);
          } catch (err: any) {
            setBad(`Not JSON yet: ${err.message}`);
          }
        }} />
      {bad && <span className="fu-sidedoc" style={{color: 'var(--fu-bad)'}}>{bad}</span>}
    </>
  );
}

/** Conditions on a resource and on values. `ports`: the values that can be tested; `none`: what no condition means. */
export function Conditions({value, ports, none, resource = false, readOnly, onChange}: {
  value: unknown; ports: string[]; none: string; resource?: boolean; readOnly?: boolean; onChange: (v: unknown) => void;
}) {
  let read = rowsOf(value);
  let [draft, setDraft] = useState(read);
  let [json, setJson] = useState(read === null);
  let sent = useRef(JSON.stringify(value));
  useEffect(() => {
    // changed from outside (undo, another step): shown afresh; what this list itself sent keeps its unfinished rows
    if (JSON.stringify(value) !== sent.current) {
      sent.current = JSON.stringify(value);
      setDraft(rowsOf(value));
      setJson(rowsOf(value) === null);
    }
  }, [JSON.stringify(value)]);
  let send = (v: unknown) => {
    sent.current = JSON.stringify(v);
    onChange(v);
  };
  let put = (join: 'all' | 'any', rows: Pred[]) => {
    setDraft({join, rows});
    send(predOf(join, rows));
  };
  let toggle = (
    <div><ActionButton size="S" isQuiet onPress={() => {
      if (json) {
        setDraft(rowsOf(value));
      }
      setJson(!json);
    }} isDisabled={json && read === null}>{json ? 'Pick from lists' : 'Show as JSON'}</ActionButton></div>
  );
  if (json || !draft) {
    return (
      <div className={col}>
        {read === null && <span className="fu-sidedoc">This condition has groups inside groups, so it’s shown as JSON.</span>}
        <AsJson value={value} readOnly={readOnly} onChange={send} />
        {toggle}
      </div>
    );
  }
  let {join, rows} = draft;
  return (
    <div className={col}>
      {!rows.length && <span className="fu-sidedoc">{none}</span>}
      {rows.length > 1 && (
        <Picker label="When" isDisabled={readOnly} value={join} onChange={k => put(k as 'all' | 'any', rows)}>
          <PickerItem id="all">All of these hold</PickerItem>
          <PickerItem id="any">Any of these holds</PickerItem>
        </Picker>
      )}
      {rows.map((r, i) => (
        <Row key={i} row={r} ports={ports} resource={resource} readOnly={readOnly}
          onChange={p => put(join, rows.map((x, j) => (j === i ? p : x)))} onRemove={() => put(join, rows.filter((_, j) => j !== i))} />
      ))}
      {!readOnly && <div><ActionButton size="S" onPress={() => setDraft({join, rows: [...rows, fresh(ports.length ? 'output' : 'kind', ports[0] || 'value')]})}>
        <Add /><Text>{rows.length ? 'Add another condition' : 'Add a condition'}</Text></ActionButton></div>}
      {toggle}
    </div>
  );
}

/** Several conditions in order, each its own way out (the switch's cases). */
export function Cases({value, max, readOnly, onChange}: {value: unknown; max: number; readOnly?: boolean; onChange: (v: unknown) => void}) {
  let cases = Array.isArray(value) ? value : [];
  return (
    <div className={col}>
      {cases.map((c, i) => (
        <div key={i} className={col}>
          <b>{`Case ${i + 1}`}</b>
          <Conditions value={c} ports={['value']} none="Always: everything that reaches this case goes out here." readOnly={readOnly}
            onChange={v => onChange(cases.map((x, j) => (j === i ? v ?? {op: 'always'} : x)))} />
          {!readOnly && i === cases.length - 1 && <div><ActionButton size="S" isQuiet onPress={() => onChange(cases.slice(0, -1))}><Delete /><Text>{`Remove case ${i + 1}`}</Text></ActionButton></div>}
        </div>
      ))}
      {!readOnly && cases.length < max && (
        <div><ActionButton size="S" onPress={() => onChange([...cases, {op: 'always'}])}><Add /><Text>{`Add case ${cases.length + 1}`}</Text></ActionButton></div>
      )}
    </div>
  );
}
