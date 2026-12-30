// One document (ADR-148): the card about it, the form it's filed or changed with, and the list of suggestions waiting
// for a yes. The same three on Documents, on its person's page, on the file's own page and in To review.
import {ReactNode, useEffect, useMemo, useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {ComboBox, ComboBoxItem} from '@react-spectrum/s2/ComboBox';
import {Content, Dialog, DialogContainer, Heading} from '@react-spectrum/s2/Dialog';
import {FullscreenDialog} from '@react-spectrum/s2/FullscreenDialog';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {post, put, useApi} from '../api';
import {ErrorNote, Loading} from '../components/Page';
import {DocThumb, DocView} from '../preview/DocView';
import {MentionArea} from '../mention/MentionArea';
import {Said} from '../mention/Said';
import {Act, CardHead, Facts} from '../place/parts';
import {useEvents} from '../events';
import {go} from '../shell/Shell';
import {Line} from '../shell/icons';
import {Btn} from '../ui/fusion';
import {backTo, drop, expiry, file, fileAll, filedAs, leave, longDay, OnePaper, oops, Paper, sayWaiting, sectionOf, shown, told, useAims, whose} from './paperwork';
import '../place/place.css';
import '../review/review.css';
import './catchup.css';
import './papers.css';

/** People as names you can take off, and a box to add one: somebody Fusion knows, or a new name. */
export function PickPeople({names, onChange, label = 'Whose it is'}: {names: string[]; onChange: (n: string[]) => void; label?: string}) {
  let voices = useApi<{voices: {name: string; auto: number}[]}>('/api/voices');
  let [typed, setTyped] = useState('');
  let known = (voices.data?.voices || []).filter(v => !v.auto && !names.includes(v.name)).map(v => v.name);
  let add = (n: string) => {
    let name = n.trim();
    setTyped('');
    if (name && !names.includes(name)) {
      onChange([...names, name]);
    }
  };
  return (
    <div className="fu-paperwho">
      {names.length > 0 && <ul aria-label={label}>{names.map(n => (
        <li key={n}>{n}<button type="button" aria-label={`Remove ${n}`} onClick={() => onChange(names.filter(x => x !== n))}><Line name="close" size={16} /></button></li>
      ))}</ul>}
      <div onKeyDown={e => {
        if (e.key === 'Enter' && typed.trim() && !known.some(n => n.toLowerCase().includes(typed.trim().toLowerCase()))) {
          e.preventDefault();
          add(typed);
        }
      }}>
        <ComboBox label={names.length ? 'Add someone else' : label} allowsCustomValue menuTrigger="focus" inputValue={typed} onInputChange={setTyped} onBlur={() => typed.trim() && add(typed)}
          onSelectionChange={k => k != null && add(String(k))} styles={style({width: 'full'})} description="Pick someone, or type a new name.">
          {known.map(n => <ComboBoxItem key={n} id={n}>{n}</ComboBoxItem>)}
        </ComboBox>
      </div>
    </div>
  );
}

interface Editing {key: string | null; label: string; kind: 'text' | 'date' | 'id'; value: string; hidden: boolean;
  /** A hidden value that's kept but wasn't shown: saved as it is unless one is typed. */
  kept: boolean; id: string}
let made = 0;

/** Files a document, or changes one: whose, what it is, where it goes, and what it says. `people` starts it when
 * nothing on it says whose. */
export function PaperForm({target, people, section, onDone}: {target: string; people?: string[]; section?: string; onDone?: () => void}) {
  let res = useApi<OnePaper>(`/api/papers/${target}`);
  if (res.data) {
    return <Form key={res.data.ref} d={res.data} people={people} section={section} onDone={onDone} />;
  }
  return (
    <Dialog size="L">
      {({close}) => (
        <>
          <Heading slot="title">Document</Heading>
          <Content>{res.error ? <ErrorNote error={res.error} onRetry={res.reload} /> : <Loading label="Reading it" />}</Content>
          <ButtonGroup><Button variant="secondary" onPress={close}>Cancel</Button></ButtonGroup>
        </>
      )}
    </Dialog>
  );
}

// (what's typed is kept here, above the Dialog: S2 draws a dialog's children once for each of its parts, so a component
// with state inside it would have one for the fields and another for the buttons)
function Form({d, people, section: start, onDone}: {d: OnePaper; people?: string[]; section?: string; onDone?: () => void}) {
  let [who, setWho] = useState(() => [...new Set([...(people || []), ...whose(d)])]);
  let [type, setType] = useState(d.type || '');
  let [section, setSection] = useState(d.section || start || 'other');
  let [own, setOwn] = useState<string | null>(null);
  let [title, setTitle] = useState(d.own_title || '');
  let [note, setNote] = useState(d.note || '');
  let [old, setOld] = useState(d.old_set ? (d.old ? 'yes' : 'no') : 'auto');
  let [busy, setBusy] = useState(false);
  let blanks = (t: string, have: Editing[]): Editing[] => (d.types.find(x => x.id === t)?.fields || []).filter(f => !have.some(h => h.key === f.key))
    .map(f => ({...f, value: '', kept: false, id: `f${++made}`}));
  let [fields, setFields] = useState<Editing[]>(() => {
    let have = d.fields.map(f => ({key: f.key, label: f.label, kind: f.kind, value: f.value || '', hidden: f.hidden, kept: f.hidden && f.value == null, id: `f${++made}`}));
    return [...have, ...blanks(d.type, have)];
  });
  let change = (id: string, to: Partial<Editing>) => setFields(fs => fs.map(f => (f.id === id ? {...f, ...to} : f)));
  let reveal = async () => {
    try {
      let v = await shown(d.ref);
      setFields(fs => fs.map(f => (f.kept && f.key && v[f.key] != null ? {...f, value: v[f.key], kept: false} : f)));
    } catch (e) {
      oops(e);
    }
  };
  let save = async (close: () => void) => {
    setBusy(true);
    try {
      let saved = await put<Paper>(`/api/papers/${d.ref}`, {
        people: who, type, section: own != null && own.trim() ? own.trim() : section, title, note, old: old === 'auto' ? null : old === 'yes',
        fields: fields.filter(f => f.kept || (f.value.trim() && f.label.trim())).map(({key, label, kind, value, hidden, kept}) => ({key, label, kind, hidden, ...(kept ? {} : {value})}))
      });
      told(d.state === 'filed' ? 'Saved.' : filedAs(saved, saved.people), d.state === 'filed' ? undefined : () => post(`/api/papers/${d.ref}/state`, {state: 'waiting'}));
      onDone?.();
      close();
    } catch (e) {
      oops(e);
      setBusy(false);
    }
  };
  let sections = d.sections.some(s => s.id === section) ? d.sections : [...d.sections, {id: section, name: section}];
  return (
    <Dialog size="L">{({close}) => (
      <>
        <Heading slot="title">{d.state === 'filed' ? 'Change document' : 'File document'}</Heading>
        <Content>
          <form className="fu-paperform" id="paper-form" onSubmit={e => {
            e.preventDefault();
            void save(close);
          }}>
            <PickPeople names={who} onChange={setWho} label="Whose it is, if it’s someone’s" />
            <div className="fu-paperpair">
              <label>What it is
                <select value={type} onChange={e => {
                  let t = e.target.value;
                  setType(t);
                  let k = d.types.find(x => x.id === t);
                  if (k) {
                    setSection(k.section);
                    setOwn(null);
                  }
                  // what was typed stays; the empty lines are the new type's
                  setFields(fs => {
                    let have = fs.filter(f => f.kept || f.value);
                    return [...have, ...blanks(t, have)];
                  });
                }}>
                  <option value="">Something else</option>
                  {d.types.map(t => <option key={t.id} value={t.id}>{t.name}</option>)}
                </select>
              </label>
              <label>Section
                <select value={own != null ? '+' : section} onChange={e => (e.target.value === '+' ? setOwn('') : (setOwn(null), setSection(e.target.value)))}>
                  {sections.map(s => <option key={s.id} value={s.id}>{s.name}</option>)}
                  <option value="+">New section…</option>
                </select>
              </label>
            </div>
            <p><a href="/papers/setup" onClick={e => {
              close();
              go(e, '/papers/setup');
            }}>Change the sections and kinds</a></p>
            {own != null && <label>Name of the new section<input value={own} maxLength={60} autoFocus onChange={e => setOwn(e.target.value)} /></label>}
            <label>Name<input value={title} maxLength={200} placeholder={d.title || d.name || ''} onChange={e => setTitle(e.target.value)} /></label>
            <fieldset>
              <legend>What it says</legend>
              {fields.map(f => (
                <div className="fu-paperfield" key={f.id}>
                  {f.key != null ? <label htmlFor={f.id}>{f.label}</label>
                    : <input aria-label="Name of the field" placeholder="Name of the field" value={f.label} maxLength={60} onChange={e => change(f.id, {label: e.target.value})} />}
                  {f.kept ? <button type="button" className="fu-papershow" id={f.id} aria-label={`Show ${f.label}`} onClick={reveal}>•••••• <span>Show</span></button>
                    : <input id={f.id} aria-label={f.key == null ? f.label || 'Value' : undefined} type={f.kind === 'date' ? 'date' : 'text'} autoComplete="off" value={f.value} onChange={e => change(f.id, {value: e.target.value})} />}
                  <button type="button" className="fu-iconbtn" aria-pressed={f.hidden} disabled={f.kept} aria-label={`Keep ${f.label || 'this'} hidden`} title={f.hidden ? 'Hidden until you show it' : 'Shown'}
                    onClick={() => change(f.id, {hidden: !f.hidden})}><Line name="lock" size={18} /></button>
                  <button type="button" className="fu-iconbtn" aria-label={`Remove ${f.label || 'this field'}`} onClick={() => setFields(fs => fs.filter(x => x.id !== f.id))}><Line name="close" size={18} /></button>
                </div>
              ))}
              <button type="button" className="fu-link" onClick={() => setFields(fs => [...fs, {key: null, label: '', kind: 'text', value: '', hidden: false, kept: false, id: `f${++made}`}])}>Add a field</button>
            </fieldset>
            <MentionArea label="Note" value={note} onChange={setNote} />
            {d.state === 'filed' && (
              <label>Is it the current one?
                <select value={old} onChange={e => setOld(e.target.value)}>
                  <option value="auto">Work it out from the dates</option>
                  <option value="no">Yes, it’s current</option>
                  <option value="yes">No, it’s an old one</option>
                </select>
              </label>
            )}
            <p className="fu-muted">A field with the lock on stays hidden until you show it. AI models elsewhere, connected apps, datasets and logs never get it.</p>
          </form>
        </Content>
        <ButtonGroup>
          <Button variant="secondary" onPress={close}>Cancel</Button>
          <Button variant="accent" isPending={busy} onPress={() => save(close)}>{d.state === 'filed' ? 'Save' : 'File it'}</Button>
        </ButtonGroup>
      </>
    )}</Dialog>
  );
}

const copy = (v: string, what: string) => navigator.clipboard.writeText(v).then(() => ToastQueue.positive(`${what} copied.`, {timeout: 3000}), () => oops('This browser didn’t let Fusion copy.'));

/** A document's fields; a hidden one shows when asked, and hides again by itself. */
export function PaperFields({p}: {p: Paper}) {
  let [values, setValues] = useState<Record<string, string> | null>(null);
  useEffect(() => {
    if (values) {
      let t = setTimeout(() => setValues(null), 60_000);
      return () => clearTimeout(t);
    }
  }, [values]);
  let rows = p.fields.map(f => {
    let v = f.hidden ? (f.key && values?.[f.key]) || null : f.value;
    let say = v && f.kind === 'date' ? longDay(v) : v;
    let tell: ReactNode = f.hidden ? (v
      ? <span className="fu-paperval"><span className="fu-papernum">{say}</span><button type="button" className="fu-link" onClick={() => copy(v!, f.label)}>Copy</button><button type="button" className="fu-link" onClick={() => setValues(null)}>Hide</button></span>
      : <span className="fu-paperval"><span aria-hidden>••••••</span><button type="button" className="fu-link" aria-label={`Show ${f.label}`} onClick={() => shown(p.ref).then(setValues, oops)}>Show</button></span>)
      : <>{say}{f.sure === false && f.by === 'rule' && p.state !== 'filed' && <span className="fu-muted"> (day or month first? Check it)</span>}</>;
    return [f.label, tell] as [string, ReactNode];
  });
  return rows.length ? <Facts rows={rows} /> : null;
}

export const iconOf = (p: Paper) => (p.kind === 'image' ? 'picture' : p.kind === 'email' ? 'mail' : 'doc');
const hrefOf = (p: {ref: string}) => `/resource/${p.ref}`;

/** The card about a filed document; `look`: with the document itself, where the page doesn't show it already. */
export function PaperCard({target, look, onChange, onGone}: {target: string; look?: boolean; onChange?: () => void; onGone?: () => void}) {
  let res = useApi<Paper>(`/api/papers/${target}`);
  let [editing, setEditing] = useState(false);
  useEvents(ev => {
    if (ev?.type === 'papers') {
      res.reload();
    }
  });
  let p = res.data;
  if (!p) {
    return res.error ? <ErrorNote error={res.error} onRetry={res.reload} /> : <Loading label="Reading it" />;
  }
  let done = () => {
    res.reload();
    onChange?.();
  };
  let out = () => leave(p!).then(() => {
    onGone?.();
    onChange?.();
    told('Taken out of documents. The file is still in your library.', () => post(`/api/papers/${p!.ref}/state`, {state: 'filed'}));
  }, oops);
  let stands = p.replaced_by ? <>{'Replaced by '}<a href={hrefOf(p.replaced_by)} onClick={e => go(e, hrefOf(p!.replaced_by!))}>{p.replaced_by.title}</a></> : p.old ? 'An old one' : expiry(p);
  return (
    <div className="fu-papercard">
      <CardHead type={p.type_name || 'Document'} title={p.title || p.name || p.ref} meta={stands}>
        <Act main icon="doc" href={hrefOf(p)}>Open file</Act>
        <Act icon="tune" onPress={() => setEditing(true)}>Change</Act>
        {p.due && <Act icon="check" onPress={() => gotIt(p!).then(done, oops)}>Got it</Act>}
      </CardHead>
      {look && <DocView key={p.ref} d={p} />}
      <Facts rows={[['Whose', <span className="fu-paperval">{!p.people.length && 'Nobody’s in particular'}{p.people.map(n => <a key={n} href={`/people/${encodeURIComponent(n)}`} onClick={e => go(e, `/people/${encodeURIComponent(n)}`)}>{n}</a>)}</span>], ['Section', p.section_name]]} />
      <PaperFields p={p} />
      {p.note && <p className="fu-papernote"><Said text={p.note} /></p>}
      <p><button type="button" className="fu-link" onClick={out}>Take out of documents</button></p>
      <DialogContainer onDismiss={() => setEditing(false)}>{editing && <PaperForm target={p.ref} onDone={done} />}</DialogContainer>
    </div>
  );
}

/** "Got it": an expiry isn't brought up again until it changes. */
export async function gotIt(p: Paper) {
  await post(`/api/papers/${p.ref}/state`, {seen: true});
  told(p.status === 'expired' ? 'Fine. It won’t come up again.' : 'Fine. It comes up again if it expires.', () => post(`/api/papers/${p.ref}/state`, {seen: false}));
}

/** The first page of one waiting to be filed; pressing it shows the whole document over the page. */
function Peek({p, title}: {p: Paper; title: string}) {
  let [open, setOpen] = useState(false);
  return (
    <>
      <button type="button" className="fu-paperthumb" aria-label={`Look at ${title}`} onClick={() => setOpen(true)}><DocThumb d={p} icon={iconOf(p)} /></button>
      <DialogContainer onDismiss={() => setOpen(false)}>
        {open && (
          <FullscreenDialog>
            {({close}) => (
              <>
                <Heading slot="title">{title}</Heading>
                <ButtonGroup><Button variant="secondary" onPress={close}>Close</Button></ButtonGroup>
                <Content><DocView d={p} tall /></Content>
              </>
            )}
          </FullscreenDialog>
        )}
      </DialogContainer>
    </>
  );
}

/** Suggestions, each filed with one press, and all of them with one. `person` is whose page they're on: what was
 * dropped there is theirs. */
export function WaitingPapers({items, person = null, most = 6, onChange}: {items: Paper[]; person?: string | null; most?: number; onChange?: () => void}) {
  let aims = useAims(person, items);
  let [all, setAll] = useState(false);
  let [busy, setBusy] = useState(false);
  let [form, setForm] = useState<{ref: string; people?: string[]; section?: string} | null>(null);
  let mine = useMemo(() => items.filter(p => !person || p.people.includes(person) || aims.of(p)), [items, person, aims]);
  let unsure = aims.unsure.map(a => ({...a.item!, aim: a}));
  let act = (fn: () => Promise<unknown>) => {
    setBusy(true);
    fn().then(onChange, oops).finally(() => setBusy(false));
  };
  let forWhom = (p: Paper) => (person && !p.people.includes(person) && aims.of(p) ? person : undefined);
  let every = () => act(async () => {
    await fileAll(person ? [...mine, ...unsure] : mine, person || undefined);
    if (person) {
      unsure.forEach(u => drop(u.aim));
    }
  });
  let n = mine.length + unsure.length;
  if (!n && !aims.reading.length) {
    return null;
  }
  let rows = all ? mine : mine.slice(0, most);
  let sure = mine.length + (person ? unsure.length : 0);
  return (
    <section className="fu-waitcard fu-asks fu-paperasks" aria-label="Documents to file">
      <div className="fu-placelisthead">
        <h2>To file</h2>
        {sure > 1 && <Btn primary disabled={busy} onPress={every}>{`File all ${sure}`}</Btn>}
      </div>
      {aims.reading.length > 0 && <p className="fu-findnote" role="status">{aims.reading.length === 1 ? `Reading ${aims.reading[0].name}` : `Reading ${aims.reading.length} files`}</p>}
      <ul>
        {rows.map(p => {
          let to = forWhom(p);
          let who = to ? [...new Set([to, ...p.people])] : whose(p);
          let line = sayWaiting(to ? {...p, people: who} : p);
          return (
            <li className="fu-ask" key={p.ref}>
              <Peek p={p} title={p.name || p.title || p.type_name || 'the document'} />
              <div className="fu-askbody"><h3><a href={hrefOf(p)} onClick={e => go(e, hrefOf(p))}>{p.type_name || 'Document'}</a></h3><p>{line}</p><p className="fu-paperfile">{p.name || p.title}</p></div>
              <div className="fu-askacts">
                {who.length ? <Btn primary disabled={busy} label={`File it: ${p.type_name}, ${line}`} onPress={() => act(() => file(p, to).then(() => told(filedAs(p, who), () => backTo(p))))}>File it</Btn>
                  : <Btn primary label={`Say whose: ${p.type_name}, ${p.name}`} onPress={() => setForm({ref: p.ref})}>Say whose</Btn>}
                <Btn disabled={busy} label={`Change: ${p.type_name}, ${line}`} onPress={() => setForm({ref: p.ref, people: to ? who : undefined})}>Change</Btn>
                <Btn disabled={busy} label={`No: ${p.type_name}, ${line}`} onPress={() => act(() => leave(p).then(() => told('Left out: you won’t be asked again.', () => backTo(p))))}>No</Btn>
              </div>
            </li>
          );
        })}
        {unsure.map(p => {
          let section = sectionOf(p);
          return (
            <li className="fu-ask" key={p.ref}>
              <Peek p={p} title={p.name || 'the document'} />
              <div className="fu-askbody"><h3><a href={hrefOf(p)} onClick={e => go(e, hrefOf(p))}>{p.name}</a></h3><p>{person ? `${person} · ${section ? 'Photos and signature' : 'Other'}` : 'Fusion can’t tell what this is or whose.'}</p></div>
              <div className="fu-askacts">
                {person && <Btn primary disabled={busy} label={`File it: ${p.name}`} onPress={() => act(() => file(p, person!).then(() => {
                  drop(p.aim);
                  told(`Filed under ${person}`, () => post(`/api/papers/${p.ref}/state`, {state: 'no'}));
                }))}>File it</Btn>}
                <Btn primary={!person} label={`Say what it is: ${p.name}`} onPress={() => setForm({ref: p.ref, people: person ? [person] : undefined, section})}>Say what it is</Btn>
                {!person && <Btn label={`Just keep the file: ${p.name}`} onPress={() => drop(p.aim)}>Just keep the file</Btn>}
              </div>
            </li>
          );
        })}
      </ul>
      {!all && mine.length > most && <button type="button" className="fu-link" onClick={() => setAll(true)}>{`Show all ${mine.length}`}</button>}
      <DialogContainer onDismiss={() => setForm(null)}>{form && <PaperForm target={form.ref} people={form.people} section={form.section} onDone={onChange} />}</DialogContainer>
    </section>
  );
}

/** On a file's own page: what document it is and whose, or the way to say so. */
export function PaperOf({target}: {target: string}) {
  let res = useApi<Paper>(`/api/papers/${target}`);
  let [editing, setEditing] = useState(false);
  useEvents(ev => {
    if (ev?.type === 'papers') {
      res.reload();
    }
  });
  let p = res.data;
  if (!p) {
    return null;
  }
  if (p.state === 'filed') {
    return <PaperCard target={target} onChange={res.reload} />;
  }
  return (
    <div className="fu-paperof">
      <p>{p.type ? `Looks like: ${p.type_name}. ${sayWaiting(p)}` : 'Not filed as anyone’s document.'}</p>
      {p.type && <PaperFields p={p} />}
      <div className="fu-detacts">
        {p.type && whose(p).length > 0 && <Act main icon="check" onPress={() => file(p!).then(() => {
          told(filedAs(p!, whose(p!)), () => post(`/api/papers/${p!.ref}/state`, {state: 'waiting'}));
          res.reload();
        }, oops)}>File it</Act>}
        <Act icon="folder" onPress={() => setEditing(true)}>{p.type ? 'Change' : 'Add to Documents'}</Act>
      </div>
      <DialogContainer onDismiss={() => setEditing(false)}>{editing && <PaperForm target={target} onDone={res.reload} />}</DialogContainer>
    </div>
  );
}
