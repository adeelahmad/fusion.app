// Your own fields, on every kind of thing: recordings, collections, people, names in the graph and the links between
// them. Each kind has its own set (a name's type or a link's kind can have more of its own); a collection can give
// fields to the recordings in it, with a default they inherit. A field is text, a number, a date, yes or no, one or
// several of a list, or links to recordings, people, names or collections (picked by name). Links in the graph also
// have when they held (from, to) and how sure they are; a kind of link can be two-way ("is married to") or have a
// reverse ("is the parent of" and "is the child of").
import {ReactNode, useEffect, useMemo, useState} from 'react';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {del, get, patch, post, put, useApi} from '../api';
import {navigate} from '../router';
import {plural} from '../format';
import {Btn, Check, Chip, Icon, Pills} from '../ui/fusion';
import {ShapeIcon} from '../components/GraphView';
import {TYPE_ONE} from '../graph/look';

export interface FieldDef {
  id: number;
  name: string;
  label: string;
  type: string;
  options: {choices?: string[]; kinds?: string[]; multiple?: boolean; default?: any};
  help?: string;
  subtype?: string;
  collection_id?: number | null;
  collection?: string | null;
  used?: number;
}
export interface FieldVal extends FieldDef {
  value: any;
  inherited?: boolean;
  refs?: Ref[];
}
export interface Ref {ref: string; kind: string; name: string; type?: string; href: string | null}

export const FIELD_TYPES: [string, string][] = [
  ['text', 'Text'], ['longtext', 'Long text'], ['number', 'Number'], ['date', 'Date'], ['boolean', 'Yes / no'], ['url', 'Web link'],
  ['choice', 'One of a list'], ['multichoice', 'Several of a list'], ['tags', 'Tags'], ['ref', 'Links to recordings, people, names or collections'],
  ['person', 'Person'], ['json', 'JSON']
];
const TYPE_WORD = Object.fromEntries(FIELD_TYPES);
const REF_KINDS: [string, string][] = [['recording', 'Recordings'], ['person', 'People'], ['entity', 'Names in the graph'], ['collection', 'Collections']];
const KIND_ICON: Record<string, string> = {recording: 'Recording', person: 'Person', entity: 'Other', collection: 'Other'};

async function run<T>(fn: () => Promise<T>, ok?: string): Promise<T | null> {
  try {
    let r = await fn();
    if (ok) {
      ToastQueue.positive(ok, {timeout: 2500});
    }
    return r;
  } catch (e: any) {
    ToastQueue.negative(e.message || String(e));
    return null;
  }
}

// ------------------------------------------------------------------ values

/** A thing's fields with their values, each changed in place (recordings show the ones their collections give them,
 * marked with the collection; a value not set of its own shows the collection's default, marked inherited). */
export function FieldsPanel({target, empty, onChanged, settingsHint = true}: {
  target: string;
  empty?: ReactNode;
  onChanged?: () => void;
  settingsHint?: boolean;
}) {
  let res = useApi<{target: string; scope: string; subtype: string; fields: FieldVal[]}>(`/api/field-values?target=${target}`);
  let fields = res.data?.fields || [];
  let save = async (f: FieldVal, value: any) => {
    let ok = await run(() => put('/api/field-values', {target, changes: {[f.name]: value}}));
    if (ok !== null) {
      res.reload();
      onChanged?.();
    }
  };
  if (res.error) {
    return <p className="fu-muted">{res.error.message}</p>;
  }
  if (!res.data) {
    return <p className="fu-muted">Opening the fields…</p>;
  }
  let groups = new Map<string, FieldVal[]>();
  for (let f of fields) {
    let g = f.collection ? `From ${f.collection}` : f.subtype ? `For ${TYPE_ONE[f.subtype] || f.subtype}` : '';
    groups.set(g, [...(groups.get(g) || []), f]);
  }
  return (
    <div className={'fu-fieldsbox ' + style({display: 'flex', flexDirection: 'column', gap: 16})}>
      {!fields.length && (empty ?? (
        <p className="fu-muted" style={{margin: 0}}>
          No fields yet.{settingsHint ? ' Add them in Settings › Map and fields, one set for each kind of thing.' : ''}
        </p>
      ))}
      {[...groups.entries()].map(([g, list]) => (
        <div key={g} className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
          {g && <b className="fu-muted">{g}</b>}
          <dl className="fu-fields">
            {list.map(f => (
              <div key={f.id} className="fu-field">
                <dt title={f.help || undefined}>{f.label}{f.inherited && <span className="fu-tag" title="Not set on its own: the collection’s default">inherited</span>}</dt>
                <dd><FieldInput field={f} onSave={v => save(f, v)} /></dd>
              </div>
            ))}
          </dl>
        </div>
      ))}
    </div>
  );
}

/** One field's value, edited the way its type needs; saved when it's changed (on leaving a text box, at once for the rest). */
export function FieldInput({field: f, onSave}: {field: FieldVal; onSave: (value: any) => void}) {
  let own = f.inherited ? null : f.value;
  let [text, setText] = useState<string>(own == null ? '' : typeof own === 'object' ? JSON.stringify(own) : String(own));
  useEffect(() => setText(own == null ? '' : typeof own === 'object' ? JSON.stringify(own) : String(own)), [f.id, own]);
  let placeholder = f.inherited && f.value != null ? String(Array.isArray(f.value) ? f.value.join(', ') : f.value) : '';
  let commit = (v: any) => {
    let same = JSON.stringify(v ?? null) === JSON.stringify(own ?? null);
    if (!same) {
      onSave(v === '' ? null : v);
    }
  };
  switch (f.type) {
    case 'boolean':
      return (
        <Pills label={f.label} small value={f.value === true ? 'yes' : f.value === false ? 'no' : ''} onChange={k => onSave(k === 'yes' ? true : k === 'no' ? false : null)}
          options={[['yes', 'Yes'], ['no', 'No'], ['', 'Not said']]} />
      );
    case 'choice': {
      let choices = f.options.choices || [];
      return (
        <select className="fu-input" aria-label={f.label} value={own ?? ''} onChange={e => onSave(e.target.value || null)}>
          <option value="">{f.inherited && f.value ? `${f.value} (inherited)` : 'Not set'}</option>
          {choices.map(c => <option key={c} value={c}>{c}</option>)}
        </select>
      );
    }
    case 'multichoice': {
      let choices = f.options.choices || [];
      let on = new Set<string>(Array.isArray(f.value) ? f.value : []);
      return (
        <div className={style({display: 'flex', flexWrap: 'wrap', gap: 8})} role="group" aria-label={f.label}>
          {choices.map(c => (
            <Check key={c} checked={on.has(c)} onChange={v => {
              let next = new Set(on);
              if (v) {
                next.add(c);
              } else {
                next.delete(c);
              }
              onSave(choices.filter(x => next.has(x)));
            }}>{c}</Check>
          ))}
          {!choices.length && <span className="fu-muted">No choices yet: add them in Settings › Map and fields.</span>}
        </div>
      );
    }
    case 'ref':
      return <RefPicker field={f} onSave={onSave} />;
    case 'tags':
      return (
        <input className="fu-input" aria-label={f.label} placeholder={placeholder || 'Words, separated by commas'} value={text}
          onChange={e => setText(e.target.value)} onBlur={() => commit(text.split(',').map(t => t.trim()).filter(Boolean))}
          onKeyDown={e => e.key === 'Enter' && (e.target as HTMLInputElement).blur()} />
      );
    case 'longtext':
    case 'json':
      return (
        <textarea className="fu-input fu-area" aria-label={f.label} placeholder={placeholder} value={text} rows={3}
          onChange={e => setText(e.target.value)} onBlur={() => {
            if (f.type === 'json' && text.trim()) {
              try {
                commit(JSON.parse(text));
              } catch {
                ToastQueue.negative(`${f.label}: that isn’t JSON`);
              }
            } else {
              commit(text);
            }
          }} />
      );
    default: {
      let type = f.type === 'number' ? 'number' : f.type === 'date' ? 'date' : f.type === 'url' ? 'url' : 'text';
      return (
        <input className="fu-input" type={type} aria-label={f.label} placeholder={placeholder} value={text}
          onChange={e => setText(e.target.value)}
          onBlur={() => commit(f.type === 'number' ? (text.trim() === '' ? null : Number(text)) : text)}
          onKeyDown={e => e.key === 'Enter' && (e.target as HTMLInputElement).blur()} />
      );
    }
  }
}

/** A link field: what it points at (each opens its page; × takes it off), and a search to add more. */
export function RefPicker({field: f, onSave}: {field: FieldVal; onSave: (value: any) => void}) {
  let kinds = f.options.kinds?.length ? f.options.kinds : REF_KINDS.map(([k]) => k);
  let multiple = f.options.multiple !== false;
  let refs: Ref[] = f.refs || [];
  let ids = (Array.isArray(f.value) ? f.value : []) as string[];
  let [q, setQ] = useState('');
  let [found, setFound] = useState<Ref[]>([]);
  let [open, setOpen] = useState(false);
  useEffect(() => {
    if (!open) {
      return;
    }
    let live = true;
    let t = setTimeout(async () => {
      try {
        let r = await get<{refs: Ref[]}>(`/api/refs?q=${encodeURIComponent(q)}&kinds=${kinds.join(',')}&limit=8`);
        if (live) {
          setFound(r.refs.filter(x => !ids.includes(x.ref)));
        }
      } catch {
        // nothing found
      }
    }, 150);
    return () => {
      live = false;
      clearTimeout(t);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [q, open, kinds.join(','), ids.join(',')]);
  let add = (r: Ref) => {
    onSave(multiple ? [...ids, r.ref] : [r.ref]);
    setQ('');
    setOpen(false);
  };
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 8, position: 'relative'})}>
      {refs.length > 0 && (
        <div className={style({display: 'flex', flexWrap: 'wrap', gap: 8})}>
          {refs.map(r => (
            <span key={r.ref} className="fu-refchip">
              <ShapeIcon type={r.type || KIND_ICON[r.kind] || 'Other'} size={14} />
              <a href={r.href || '#'} onClick={e => {
                e.preventDefault();
                if (r.href) {
                  navigate(r.href);
                }
              }}>{r.name}</a>
              <button type="button" aria-label={`Take ${r.name} off`} onClick={() => onSave(ids.filter(x => x !== r.ref))}><Icon name="close" size={14} /></button>
            </span>
          ))}
        </div>
      )}
      {(multiple || !refs.length) && (
        <input className="fu-input" aria-label={`Link ${f.label} to`} placeholder={`Find ${kinds.map(k => REF_KINDS.find(([x]) => x === k)?.[1].toLowerCase()).join(', ')}`}
          value={q} onChange={e => {
            setQ(e.target.value);
            setOpen(true);
          }} onFocus={() => setOpen(true)} onBlur={() => setTimeout(() => setOpen(false), 200)} />
      )}
      {open && found.length > 0 && (
        <div className="fu-menu" style={{top: '100%', left: 0, right: 0, marginTop: 4}}>
          {found.map(r => (
            <button key={r.ref} type="button" className="fu-menuitem" onMouseDown={e => e.preventDefault()} onClick={() => add(r)}>
              <ShapeIcon type={r.type || KIND_ICON[r.kind] || 'Other'} size={16} />
              <span className={style({flexGrow: 1, truncate: true})}>{r.name}</span>
              <span className="fu-muted">{REF_KINDS.find(([k]) => k === r.kind)?.[1].replace(/s$/, '').replace('Name in the graph', 'In the graph')}</span>
            </button>
          ))}
        </div>
      )}
    </div>
  );
}

// ------------------------------------------------------------------ definitions

const SCOPES: [string, string, string][] = [
  ['recording', 'Recordings', 'Every recording has these (a collection can give its recordings more: see a collection’s Fields).'],
  ['collection', 'Collections', 'Every collection has these.'],
  ['person', 'People', 'Every person (a named voice) has these.'],
  ['entity', 'Names in the graph', 'People, places, organisations and the rest picked out of the recordings: all of them, or one type.'],
  ['link', 'Links', 'The links between names in the graph: all of them, or one kind of link. A link also has when it held and how sure it is.']
];
const ENTITY_TYPES = ['Person', 'Location', 'Organization', 'Event', 'Date', 'Product', 'Concept', 'Other'];

/** Settings › Fields: a tab for each kind of thing, its fields listed and made, changed or deleted there. */
export function FieldSettings() {
  let [scope, setScope] = useState('recording');
  let [subtype, setSubtype] = useState('');
  let kinds = useApi<{kinds: {type: string; n: number}[]}>(scope === 'link' ? '/api/graph/link-types' : null);
  let subtypes: [string, string][] = scope === 'entity' ? ENTITY_TYPES.map(t => [t, TYPE_ONE[t] || t])
    : scope === 'link' ? (kinds.data?.kinds || []).slice(0, 80).map(k => [k.type, k.type]) : [];
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 16})}>
      <div role="tablist" className="fu-tabs" aria-label="Kind of thing">
        {SCOPES.map(([k, label]) => (
          <button key={k} type="button" role="tab" aria-selected={scope === k} className="fu-tab" onClick={() => {
            setScope(k);
            setSubtype('');
          }}>{label}</button>
        ))}
      </div>
      <p className="fu-muted" style={{margin: 0}}>{SCOPES.find(([k]) => k === scope)?.[2]}</p>
      {subtypes.length > 0 && (
        <label className={style({display: 'flex', alignItems: 'center', gap: 12, flexWrap: 'wrap'})}>
          <b>{scope === 'link' ? 'Kind of link' : 'Type'}</b>
          <select className="fu-input" style={{width: 280}} value={subtype} onChange={e => setSubtype(e.target.value)}>
            <option value="">{scope === 'link' ? 'Every link' : 'Every name'}</option>
            {subtypes.map(([k, l]) => <option key={k} value={k}>{l}</option>)}
          </select>
        </label>
      )}
      <FieldDefs key={`${scope}:${subtype}`} scope={scope} subtype={subtype} />
      {scope === 'link' && <LinkKinds />}
    </div>
  );
}

/** One kind's fields (or a collection's for its recordings), with a form to add one. */
export function FieldDefs({scope, subtype = '', collectionId, title}: {scope: string; subtype?: string; collectionId?: number; title?: ReactNode}) {
  let url = scope === 'recording' ? `/api/fields${collectionId ? `?collection=${collectionId}` : ''}`
    : `/api/fields?scope=${scope}${subtype ? `&subtype=${encodeURIComponent(subtype)}` : ''}`;
  let res = useApi<{fields: FieldDef[]}>(url);
  let list = (res.data?.fields || []).filter(f => scope !== 'recording' || (collectionId ? f.collection_id === collectionId : !f.collection_id))
    .filter(f => scope === 'recording' || !subtype || (f.subtype || '') === subtype);
  let [editing, setEditing] = useState<FieldDef | 'new' | null>(null);
  let isRec = scope === 'recording';
  let remove = async (f: FieldDef) => {
    if (!window.confirm(`Delete the field “${f.label}”${f.used ? ` and its ${plural(f.used, 'value')}` : ''}?`)) {
      return;
    }
    let r = await run(() => del<{removed_values: number}>(isRec ? `/api/fields/${f.id}` : `/api/field-defs/${f.id}`));
    if (r) {
      ToastQueue.neutral(`Deleted ${f.label}${r.removed_values ? ` (${plural(r.removed_values, 'value')})` : ''}`, {timeout: 3000});
      res.reload();
    }
  };
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
      {title}
      {res.error && <p className="fu-muted">{res.error.message}</p>}
      <div className="fu-card">
        {list.length === 0 && res.data && <p className="fu-muted" style={{margin: 0, padding: 16}}>No fields here yet.</p>}
        {list.map(f => (
          <div key={f.id} className="fu-defrow">
            <div className={style({display: 'flex', flexDirection: 'column', gap: 2, minWidth: 0, flexGrow: 1})}>
              <span><b>{f.label}</b> <span className="fu-muted">· {TYPE_WORD[f.type] || f.type}{f.subtype ? ` · for ${TYPE_ONE[f.subtype] || f.subtype}` : ''}</span></span>
              <span className="fu-muted" style={{fontSize: 14}}>
                <code>{f.name}</code>
                {f.options.choices?.length ? ` · ${f.options.choices.join(', ')}` : ''}
                {f.type === 'ref' ? ` · to ${(f.options.kinds?.length ? f.options.kinds : REF_KINDS.map(([k]) => k)).map(k => REF_KINDS.find(([x]) => x === k)?.[1].toLowerCase()).join(', ')}${f.options.multiple === false ? ', one' : ''}` : ''}
                {f.options.default != null && f.options.default !== '' ? ` · default ${Array.isArray(f.options.default) ? f.options.default.join(', ') : String(f.options.default)}` : ''}
                {f.used != null ? ` · used ${f.used}×` : ''}
                {f.help ? ` · ${f.help}` : ''}
              </span>
            </div>
            <Btn small onPress={() => setEditing(f)}>Change</Btn>
            <button type="button" className="fu-iconbtn" aria-label={`Delete ${f.label}`} title="Delete" onClick={() => remove(f)}><Icon name="close" /></button>
          </div>
        ))}
        {editing && (
          <DefForm scope={scope} subtype={subtype} collectionId={collectionId} def={editing === 'new' ? null : editing}
            onDone={changed => {
              setEditing(null);
              if (changed) {
                res.reload();
              }
            }} />
        )}
      </div>
      {!editing && <div><Btn onPress={() => setEditing('new')}>Add a field</Btn></div>}
    </div>
  );
}

function DefForm({scope, subtype, collectionId, def, onDone}: {
  scope: string; subtype: string; collectionId?: number; def: FieldDef | null; onDone: (changed: boolean) => void
}) {
  let [label, setLabel] = useState(def?.label || '');
  let [type, setType] = useState(def?.type || 'text');
  let [choices, setChoices] = useState((def?.options.choices || []).join(', '));
  let [kinds, setKinds] = useState<string[]>(def?.options.kinds || REF_KINDS.map(([k]) => k));
  let [multiple, setMultiple] = useState(def?.options.multiple !== false);
  let [dflt, setDflt] = useState(def?.options.default == null ? '' : Array.isArray(def.options.default) ? def.options.default.join(', ') : String(def.options.default));
  let [help, setHelp] = useState(def?.help || '');
  let [busy, setBusy] = useState(false);
  let listed = type === 'choice' || type === 'multichoice';
  let options = () => {
    let o: Record<string, any> = {};
    if (listed) {
      o.choices = choices.split(',').map(c => c.trim()).filter(Boolean);
    }
    if (type === 'ref') {
      o.kinds = kinds;
      o.multiple = multiple;
    }
    if (dflt.trim() && type !== 'ref') {
      o.default = type === 'multichoice' || type === 'tags' ? dflt.split(',').map(c => c.trim()).filter(Boolean)
        : type === 'number' ? Number(dflt) : type === 'boolean' ? /^(y|yes|true|1)$/i.test(dflt.trim()) : dflt.trim();
    }
    return o;
  };
  let save = async () => {
    setBusy(true);
    let isRec = scope === 'recording';
    let ok = def
      ? await run(() => patch(isRec ? `/api/fields/${def.id}` : `/api/field-defs/${def.id}`, {label, type, options: options(), help}), `Saved ${label}`)
      : await run(() => post('/api/fields', {scope, label, type, options: options(), help, subtype: subtype || undefined,
        collection_id: collectionId}), `Added ${label}`);
    setBusy(false);
    if (ok !== null) {
      onDone(true);
    }
  };
  return (
    <form className="fu-defform" onSubmit={e => {
      e.preventDefault();
      void save();
    }}>
      <b>{def ? `Change “${def.label}”` : 'A new field'}{subtype ? ` for ${TYPE_ONE[subtype] || subtype}` : ''}</b>
      <label><span>Name</span><input className="fu-input" autoFocus value={label} onChange={e => setLabel(e.target.value)} required /></label>
      <label><span>Kind of value</span>
        <select className="fu-input" value={type} onChange={e => setType(e.target.value)}>
          {FIELD_TYPES.map(([k, l]) => <option key={k} value={k}>{l}</option>)}
        </select>
      </label>
      {listed && <label><span>Choices</span><input className="fu-input" value={choices} onChange={e => setChoices(e.target.value)} placeholder="Separated by commas" /></label>}
      {type === 'ref' && (
        <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
          <span>Can link to</span>
          <div className={style({display: 'flex', gap: 12, flexWrap: 'wrap'})}>
            {REF_KINDS.map(([k, l]) => (
              <Check key={k} checked={kinds.includes(k)} onChange={v => setKinds(v ? [...kinds, k] : kinds.filter(x => x !== k))}>{l}</Check>
            ))}
          </div>
          <Check checked={multiple} onChange={setMultiple}>More than one</Check>
        </div>
      )}
      {type !== 'ref' && (
        <label><span>{collectionId ? 'Default (its recordings inherit it)' : 'Default'}</span>
          <input className="fu-input" value={dflt} onChange={e => setDflt(e.target.value)} placeholder={listed ? 'One of the choices' : 'None'} /></label>
      )}
      <label><span>Help</span><input className="fu-input" value={help} onChange={e => setHelp(e.target.value)} placeholder="What goes in it (optional)" /></label>
      <div className={style({display: 'flex', gap: 8})}>
        <Btn primary type="submit" disabled={busy || !label.trim() || (type === 'ref' && !kinds.length)}>{def ? 'Save' : 'Add the field'}</Btn>
        <Btn quiet onPress={() => onDone(false)}>Cancel</Btn>
      </div>
    </form>
  );
}

// ------------------------------------------------------------------ kinds of link

interface Kind {type: string; n: number; yours?: number; two_way: boolean; reverse: string | null; help?: string | null; canonical?: boolean}

/** The kinds of link in the graph: each one-way or two-way, and the name of its reverse ("is the child of" for "is the
 * parent of"), so a link said either way is kept once and read from either side. */
export function LinkKinds() {
  let res = useApi<{kinds: Kind[]}>('/api/graph/link-types');
  let [q, setQ] = useState('');
  let [adding, setAdding] = useState('');
  let needle = q.trim().toLowerCase();
  let list = useMemo(() => (res.data?.kinds || []).filter(k => !needle || k.type.includes(needle) || (k.reverse || '').includes(needle)), [res.data, needle]);
  let save = async (k: string, change: Record<string, any>) => {
    let ok = await run(() => put('/api/graph/link-types', {type: k, ...change}), 'Saved');
    if (ok !== null) {
      res.reload();
    }
  };
  return (
    <section className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
      <h2 className="fu-h2">Kinds of link</h2>
      <p className="fu-muted" style={{margin: 0}}>
        Two-way kinds (“is married to”) have no direction. A kind with a reverse (“is the parent of” and “is the child of”) is
        kept once and read the right way from either side. Links already kept are brought in line when you change one.
      </p>
      <div className={style({display: 'flex', gap: 12, flexWrap: 'wrap'})}>
        <input className="fu-input" style={{width: 260}} placeholder="Find a kind of link" aria-label="Find a kind of link" value={q} onChange={e => setQ(e.target.value)} />
        <form className={style({display: 'flex', gap: 8})} onSubmit={e => {
          e.preventDefault();
          if (adding.trim()) {
            void save(adding.trim().toLowerCase(), {}).then(() => setAdding(''));
          }
        }}>
          <input className="fu-input" style={{width: 240}} placeholder="A new kind, like “works for”" aria-label="A new kind of link" value={adding} onChange={e => setAdding(e.target.value)} />
          <Btn type="submit" disabled={!adding.trim()}>Add</Btn>
        </form>
      </div>
      <div className="fu-card">
        {res.data && !list.length && <p className="fu-muted" style={{margin: 0, padding: 16}}>No kinds of link yet: they come as the graph is built.</p>}
        {list.slice(0, 200).map(k => <KindRow key={k.type} k={k} onSave={c => save(k.type, c)} onClear={async () => {
          let ok = await run(() => del(`/api/graph/link-types?type=${encodeURIComponent(k.type)}`), 'Back to one-way');
          if (ok !== null) {
            res.reload();
          }
        }} />)}
      </div>
    </section>
  );
}

function KindRow({k, onSave, onClear}: {k: Kind; onSave: (c: Record<string, any>) => void; onClear: () => void}) {
  let [reverse, setReverse] = useState(k.reverse || '');
  useEffect(() => setReverse(k.reverse || ''), [k.reverse]);
  return (
    <div className="fu-defrow">
      <div className={style({display: 'flex', flexDirection: 'column', gap: 2, minWidth: 180, flexGrow: 1})}>
        <b>{k.type}</b>
        <span className="fu-muted" style={{fontSize: 14}}>{plural(k.n, 'link')}{k.yours ? `, ${k.yours} yours` : ''}</span>
      </div>
      <Pills label={`${k.type}: direction`} small value={k.two_way ? 'two' : 'one'} onChange={v => onSave({two_way: v === 'two', reverse: v === 'two' ? null : undefined})}
        options={[['one', 'One way'], ['two', 'Two-way']]} />
      {!k.two_way && (
        <input className="fu-input" style={{width: 220}} placeholder="Its reverse, like “is the child of”" aria-label={`The reverse of ${k.type}`}
          value={reverse} onChange={e => setReverse(e.target.value)} onBlur={() => reverse.trim() !== (k.reverse || '') && onSave({reverse: reverse.trim() || null})}
          onKeyDown={e => e.key === 'Enter' && (e.target as HTMLInputElement).blur()} />
      )}
      {(k.two_way || k.reverse) && <Btn small quiet onPress={onClear}>Reset</Btn>}
    </div>
  );
}

// ------------------------------------------------------------------ one link

export interface RelationRow {
  id: number; type: string; src: number; dst: number; other_name: string; n: number; origin: string;
  valid_from?: string | null; valid_to?: string | null; confidence?: number | null; two_way?: boolean; outgoing?: boolean; seen_as?: string | null;
}

/** A link in full: how it reads from this side, when it held, how sure it is, and its own fields. */
export function LinkEditor({r, from, onChanged, onClose}: {r: RelationRow; from: string; onChanged: () => void; onClose: () => void}) {
  let [vf, setVf] = useState(r.valid_from || '');
  let [vt, setVt] = useState(r.valid_to || '');
  let [conf, setConf] = useState(r.confidence == null ? '' : String(Math.round(r.confidence * 100)));
  let [type, setType] = useState(r.seen_as || r.type);
  useEffect(() => {
    setVf(r.valid_from || '');
    setVt(r.valid_to || '');
    setConf(r.confidence == null ? '' : String(Math.round(r.confidence * 100)));
    setType(r.seen_as || r.type);
  }, [r.id, r.valid_from, r.valid_to, r.confidence, r.seen_as, r.type]);
  let save = async (change: Record<string, any>) => {
    let ok = await run(() => patch(`/api/graph/relations/${r.id}`, change));
    if (ok !== null) {
      onChanged();
    }
  };
  let reads = r.two_way ? `${from} ${r.type} ${r.other_name} (two-way)` : r.outgoing ? `${from} ${r.type} ${r.other_name}`
    : r.seen_as ? `${from} ${r.seen_as} ${r.other_name}` : `${r.other_name} ${r.type} ${from}`;
  return (
    <div className="fu-linkform">
      <div className={style({display: 'flex', alignItems: 'center', gap: 8})}>
        <b className={style({flexGrow: 1})}>{reads}</b>
        <button type="button" className="fu-iconbtn" aria-label="Close" title="Close" onClick={onClose}><Icon name="close" /></button>
      </div>
      <div className="fu-defform" style={{padding: 0, border: 0}}>
        <label><span>Kind of link</span>
          <input className="fu-input" value={type} onChange={e => setType(e.target.value)}
            onBlur={() => type.trim() && type.trim() !== (r.seen_as || r.type) && save({type: r.outgoing || r.two_way ? type.trim() : type.trim()})}
            onKeyDown={e => e.key === 'Enter' && (e.target as HTMLInputElement).blur()} />
        </label>
        <div className={style({display: 'flex', gap: 12, flexWrap: 'wrap'})}>
          <label style={{flex: 1, minWidth: 140}}><span>From</span>
            <input className="fu-input" placeholder="2019 or 2019-05 or 2019-05-14" value={vf} onChange={e => setVf(e.target.value)}
              onBlur={() => vf !== (r.valid_from || '') && save({valid_from: vf.trim() || null})} />
          </label>
          <label style={{flex: 1, minWidth: 140}}><span>To</span>
            <input className="fu-input" placeholder="Still so if empty" value={vt} onChange={e => setVt(e.target.value)}
              onBlur={() => vt !== (r.valid_to || '') && save({valid_to: vt.trim() || null})} />
          </label>
          <label style={{width: 130}}><span>How sure (%)</span>
            <input className="fu-input" type="number" min={0} max={100} value={conf} onChange={e => setConf(e.target.value)}
              onBlur={() => conf !== (r.confidence == null ? '' : String(Math.round(r.confidence * 100))) && save({confidence: conf.trim() === '' ? null : Number(conf) / 100})} />
          </label>
        </div>
      </div>
      <FieldsPanel target={`r${r.id}`} empty={<span className="fu-muted">No fields for links yet: Settings › Map and fields › Links.</span>} />
    </div>
  );
}

export function LinkFacts({r}: {r: RelationRow}) {
  let bits = [
    r.valid_from || r.valid_to ? `${r.valid_from || '…'} to ${r.valid_to || 'now'}` : null,
    r.confidence != null ? `${Math.round(r.confidence * 100)}% sure` : null
  ].filter(Boolean);
  return bits.length ? <Chip>{bits.join(' · ')}</Chip> : null;
}
