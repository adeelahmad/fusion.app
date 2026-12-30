// /contacts - Contacts: how to reach people, in one list, on Fusion's own record of each person (ADR-203). Files from any
// phone or address book are dropped here; `/contacts/v12` opens one, /contacts/same those that look like one, and
// /contacts/deleted those deleted lately.
import {ReactNode, useEffect, useMemo, useState} from 'react';
import {DialogContainer} from '@react-spectrum/s2/Dialog';
import {SearchField} from '@react-spectrum/s2/SearchField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {post} from '../api';
import {DropArea, DropPage} from '../capture/DropArea';
import {pickFiles} from '../capture/add';
import {ErrorNote, Loading} from '../components/Page';
import {date, plural} from '../format';
import {Linked} from '../mention/Linked';
import {Act, CardHead, List, PlacePage, Row, State, usePicked} from '../place/parts';
import {navigate, setParams, useLocation} from '../router';
import {Line} from '../shell/icons';
import {go} from '../shell/Shell';
import {Btn} from '../ui/fusion';
import {ContactForm} from './ContactForm';
import {Contact, Contacts as All, callTo, Detail, daySaid, dropPhoto, exportHref, importFiles, kindOf, KINDS, line, mailTo, OneContact, remove, setPhoto, useContact, useContacts, useDeleted, useSame, webOf} from './contactBook';
import {whoseIs} from './dates';
import {Disc} from './Disc';
import {oops, told} from './paperwork';
import './catchup.css';
import './papers.css';
import './contacts.css';

const PAGE = 200;
const personHref = (name: string) => `/people/${encodeURIComponent(name)}`;
const copy = (v: string) => navigator.clipboard.writeText(v).then(() => ToastQueue.positive('Copied.', {timeout: 2000}), () => ToastQueue.negative('The browser didn’t let Fusion copy that. Select it and copy it by hand.'));

/** What a detail says, as something to press: write to them, call them, open their site. */
function Said({f}: {f: Detail}) {
  let web = f.kind === 'link' || f.kind === 'chat' ? webOf(f.value) : null;
  let inside = f.kind === 'email' ? mailTo(f.value) : null;
  return inside ? <a href={inside} onClick={e => go(e, inside!)}>{f.value}</a>
    : f.kind === 'phone' ? <a href={callTo(f.value)}>{f.value}</a>
      : web ? <a href={web} target="_blank" rel="noreferrer">{f.value.replace(/^https?:\/\//, '').replace(/\/$/, '')}</a>
        : <span>{f.kind === 'date' ? daySaid(f.value) : f.value}</span>;
}

function Lines({fields}: {fields: Detail[]}) {
  let sorted = KINDS.flatMap(k => fields.filter(f => f.kind === k.kind));
  return (
    <ul className="fu-contactlines">{sorted.map((f, i) => (
      <li key={i}><span>{f.label || kindOf(f.kind).name}</span><Said f={f} />
        <button type="button" className="fu-iconbtn" aria-label={`Copy ${f.value}`} onClick={() => void copy(f.value)}><Line name="clipboard" size={18} /></button></li>
    ))}</ul>
  );
}

function ContactCard({ref_, books, onGone}: {ref_: string; books: All['books']; onGone: () => void}) {
  let res = useContact(ref_);
  let [editing, setEditing] = useState(false);
  let c = res.data;
  if (!c) {
    return res.error ? <p className="fu-muted" role="status">That contact was deleted.</p> : <Loading label="Reading the contact" />;
  }
  let d = c.details;
  let photo = () => pickFiles(f => void (f[0] && setPhoto(ref_, f[0]).then(() => told('The photo is changed.'), oops)));
  return (
    <div className="fu-papercard">
      <div className="fu-contacttop">
        <button type="button" onClick={photo} aria-label={c.photo ? `Change ${whoseIs(c.name)} photo` : `Add a photo of ${c.name}`}><Disc key={c.photo} name={c.name} image={c.photo} /></button>
        <CardHead type={c.business ? 'Company' : 'Contact'} title={c.name} meta={[d.nickname && `“${d.nickname}”`, c.business ? '' : [c.job, d.department, c.company].filter(Boolean).join(', ')].filter(Boolean).join(' · ')} />
      </div>
      <div className="fu-detacts">
        <Act main icon="tune" onPress={() => setEditing(true)}>Change</Act>
        {c.email && <Act icon="mail" href={mailTo(c.email)}>Write</Act>}
        {c.person && <Act icon="people" href={personHref(c.person)}>Open person</Act>}
        <Act icon="share" onPress={() => window.location.assign(exportHref({refs: ref_}))}>Export</Act>
        {c.photo && <Act onPress={() => void dropPhoto(ref_).then(() => told('The photo is gone.'), oops)}>Remove photo</Act>}
        <Act icon="bin" onPress={() => void remove([ref_], c!.name).then(onGone, oops)}>Delete</Act>
      </div>
      {c.error && <p className="fu-contactwrong" role="status">{c.error}</p>}
      <Lines fields={d.fields} />
      {d.birthday && <p>{`Birthday: ${daySaid(d.birthday)}`}</p>}
      {c.labels.length > 0 && <div className="fu-resultchips">{c.labels.map(l => <a key={l} href={`/contacts?label=${encodeURIComponent(l)}`} onClick={e => go(e, `/contacts?label=${encodeURIComponent(l)}`)}>{l}</a>)}</div>}
      {d.note && <p className="fu-papernote">{d.note}</p>}
      {(c.cards.length > 1 || c.cards.some(x => x.book !== 'own')) && <Kept c={c} />}
      <Linked of={c.person ? ref_ : `contact:${ref_.slice(1)}`} />
      <DialogContainer onDismiss={() => setEditing(false)}>{editing && <ContactForm contact={c} books={books} />}</DialogContainer>
    </div>
  );
}

/** Which address books say something of them, and the way out when one is about somebody else. */
function Kept({c}: {c: OneContact}) {
  let apart = (id: number) => post('/api/contacts/apart', {card: id}).then((n: OneContact) => told(`${n.name} is a contact of their own now.`, () => post('/api/contacts/join', {into: c.ref, other: n.ref})), oops);
  return (
    <section className="fu-cusmall" aria-label="Where it’s kept">
      <h3>Kept in</h3>
      <ul className="fu-ties">{c.cards.map(x => (
        <li key={x.id}><span>{x.waiting ? 'Waiting' : x.writable ? '' : 'Read only'}</span><span>{[x.book_name, x.name !== c.name ? x.name : ''].filter(Boolean).join(': ')}</span>
          {c.cards.length > 1 && c.person && <button type="button" className="fu-link" aria-label={`${x.name} in ${x.book_name} is someone else`} onClick={() => void apart(x.id)}>Someone else</button>}</li>
      ))}</ul>
    </section>
  );
}

/** What can be done with those picked. */
function Several({refs, items, labels, onDone}: {refs: string[]; items: Contact[]; labels: string[]; onDone: () => void}) {
  let [label, setLabel] = useState('');
  let picked = items.filter(c => refs.includes(c.ref));
  let mails = picked.flatMap(c => (c.email ? [c.email] : []));
  let what = plural(refs.length, 'contact');
  let put = (l: string, on: boolean) => post('/api/contacts/label', {refs, [on ? 'add' : 'drop']: [l]}).then(() => {
    told(on ? `${what} labelled ${l}.` : `${l} is off ${what}.`, () => post('/api/contacts/label', {refs, [on ? 'drop' : 'add']: [l]}));
    setLabel('');
  }, oops);
  let theirs = [...new Set(picked.flatMap(c => c.labels))];
  return (
    <div className="fu-contactbar" role="group" aria-label={`${what} picked`}>
      <strong aria-live="polite">{refs.length ? `${refs.length} picked` : 'Pick some'}</strong>
      <form onSubmit={e => {
        e.preventDefault();
        if (label.trim() && refs.length) {
          void put(label.trim(), true);
        }
      }}><input aria-label="Label to add" list="fu-contactlabels" placeholder="Add a label" value={label} onChange={e => setLabel(e.target.value)} /><datalist id="fu-contactlabels">{labels.map(l => <option key={l} value={l} />)}</datalist></form>
      {theirs.slice(0, 4).map(l => <Btn small key={l} label={`Take the label ${l} off`} onPress={() => void put(l, false)}>{`${l} ×`}</Btn>)}
      <Btn small disabled={!mails.length} onPress={() => navigate(mailTo(mails.join(', ')))}>Write to them</Btn>
      <Btn small disabled={!refs.length} onPress={() => window.location.assign(exportHref({refs: refs.join(',')}))}>Export</Btn>
      <Btn small disabled={!refs.length} onPress={() => void remove(refs, what).then(onDone, oops)}>Delete</Btn>
      <Btn small onPress={onDone}>Done</Btn>
    </div>
  );
}

/** Dropped or chosen files read in, one lot at a time. */
export function useImport(into: {book?: string | null; label?: string | null} = {}) {
  let [busy, setBusy] = useState(false);
  let take = async (files: File[]) => {
    if (!files.length || busy) {
      return;
    }
    setBusy(true);
    try {
      await importFiles(files, into);
    } catch (e) {
      oops(e);
    }
    setBusy(false);
  };
  return {busy, take};
}

export default function Contacts({open}: {open?: string}) {
  let {params} = useLocation();
  let label = params.get('label'), book = params.get('book');
  let [q, setQ] = useState(params.get('q') || '');
  let [asked, setAsked] = useState(q);
  let [most, setMost] = useState(PAGE);
  let [adding, setAdding] = useState(params.get('add') != null);
  let [several, setSeveral] = useState<string[] | null>(null);
  useEffect(() => {
    let t = setTimeout(() => setAsked(q.trim()), q ? 120 : 0);
    return () => clearTimeout(t);
  }, [q]);
  useEffect(() => setMost(PAGE), [asked, label, book]);
  let res = useContacts({q: asked || null, label, book, limit: most});
  let same = useSame();
  let {busy, take} = useImport({book, label});
  let d = res.data;
  let items = useMemo(() => d?.items || [], [d]);
  let picked = usePicked(items, c => c.ref);
  // one opened by its address stays open until another is picked
  let [at, setAt] = useState(open || null);
  useEffect(() => setAt(open || null), [open]);
  let ref = at || picked.current?.ref || null;
  let pick = (c: {ref: string}) => {
    setAt(null);
    picked.pick(c as Contact);
  };
  let close = () => {
    setAt(null);
    picked.clear();
    if (open) {
      navigate('/contacts');
    }
  };
  let name = items.find(c => c.ref === ref)?.name;
  let toggle = (r: string) => setSeveral(s => (s?.includes(r) ? s.filter(x => x !== r) : [...(s || []), r]));
  let row = (c: Contact) => {
    let on = several?.includes(c.ref);
    let lead: ReactNode = several ? <label className="fu-contactpick"><input type="checkbox" checked={!!on} aria-label={`Pick ${c.name}`} onChange={() => toggle(c.ref)} /></label> : <Disc name={c.name} image={c.photo} />;
    return <Row key={c.ref} lead={lead} title={c.name} meta={line(c)} tags={c.labels.slice(0, 3)} current={several ? on : picked.wide && ref === c.ref} onPick={() => (several ? toggle(c.ref) : pick(c))}
      end={c.error ? <State tone="bad">Not in step</State> : c.waiting ? <State tone="wait">Waiting</State> : undefined} />;
  };
  let none = d && !d.total;
  let wrong = d?.books.find(b => b.used && b.error);
  return (
    <DropPage label="Drop .vcf or .csv files. Contacts in them are added to yours." onFiles={take} onError={oops}>
      <PlacePage title={label ? label : 'Contacts'} lead={label ? 'Contacts with this label.' : 'How to reach people. Anyone here is the same person everywhere in Fusion.'} about={name} onClose={close}
        details={!several && ref ? <ContactCard key={ref} ref_={ref} books={d?.books || []} onGone={close} /> : null}
        actions={<>
          <Act main icon="add" onPress={() => setAdding(true)}>New contact</Act>
          <Act icon="down" disabled={busy} onPress={() => pickFiles(take)}>{busy ? 'Reading…' : 'Import'}</Act>
          <Act href="/contacts/books">Address books</Act>
          {!none && <Act icon="share" onPress={() => window.location.assign(exportHref({q: asked || null, label, book}))}>{asked || label || book ? 'Export these' : 'Export'}</Act>}
          {!none && <Act onPress={() => setSeveral(several ? null : [])}>{several ? 'Stop picking' : 'Pick several'}</Act>}
        </>}>
        <ErrorNote error={res.error} onRetry={res.reload} />
        {!!wrong && <p className="fu-contactwrong" role="status">{`“${wrong.name}” isn’t in step with your phone. `}<a href="/contacts/books" onClick={e => go(e, '/contacts/books')}>See why</a></p>}
        {!!same.data?.total && !several && <p className="fu-contactnote"><a href="/contacts/same" onClick={e => go(e, '/contacts/same')}>{same.data.total === 1 ? 'Two contacts look like one person' : `${same.data.total} pairs of contacts look like one person each`}</a></p>}
        {!none && <div className="fu-peoplebar">
          <SearchField aria-label="Find a contact" placeholder="A name, a number, an address, a company" value={q} onChange={setQ} styles={style({width: 'full'})} />
          <span className="fu-libsort">
            {!!(d?.labels.length || label) && <label>Label<select value={label || ''} onChange={e => setParams({label: e.target.value || null})}><option value="">Everyone</option>{[...(label && !d?.labels.some(l => l.name === label) ? [{name: label, contacts: 0}] : []), ...(d?.labels || [])].map(l => <option key={l.name} value={l.name}>{`${l.name} (${l.contacts})`}</option>)}</select></label>}
            {(d?.books.length || 0) > 1 && <label>Address book<select value={book || ''} onChange={e => setParams({book: e.target.value || null})}><option value="">All</option>{d!.books.map(b => <option key={b.id} value={b.id}>{b.name}</option>)}</select></label>}
          </span>
        </div>}
        {several && <Several refs={several} items={items} labels={(d?.labels || []).map(l => l.name)} onDone={() => setSeveral(null)} />}
        {!d && !res.error && <Loading label="Reading your contacts" />}
        {none && (
          <List empty={<>
            <p>No contacts yet. Bring them from your phone, or write down the first.</p>
            <DropArea page label="Drop a .vcf or .csv file here, or choose one" onFiles={take} />
            <p><a href="/contacts/books" onClick={e => go(e, '/contacts/books')}>Or connect iCloud, Google or your own server</a>, and they stay in step with your phone.</p>
            <details className="fu-contacthow"><summary>How to get that file</summary><ul>
              <li><strong>iPhone or Mac:</strong> open Contacts, select all, then Share or Export. On icloud.com/contacts: select all, then Export vCard.</li>
              <li><strong>Android or Google:</strong> open contacts.google.com, press Export, and pick vCard or Google CSV.</li>
              <li><strong>Outlook:</strong> open People, then Manage contacts, then Export.</li>
            </ul></details>
          </>} />
        )}
        {d && !none && <List title={asked || label || book ? plural(d.found, 'contact') : undefined} empty={items.length ? undefined : <p>{asked ? `Nobody matches “${asked}”.` : 'Nobody here.'}</p>}>{items.map(row)}</List>}
        {d && d.found > items.length && <div><Act onPress={() => setMost(most + 500)}>{`Show more (${d.found - items.length} left)`}</Act></div>}
        {!!d?.deleted && <p className="fu-muted"><a href="/contacts/deleted" onClick={e => go(e, '/contacts/deleted')}>{`${plural(d.deleted, 'deleted contact')}`}</a></p>}
        <DialogContainer onDismiss={() => {
          setAdding(false);
          if (params.get('add') != null) {
            setParams({add: null}, {replace: true});
          }
        }}>{adding && <ContactForm books={d?.books} with={label ? {labels: [label]} : undefined} onDone={pick} />}</DialogContainer>
      </PlacePage>
    </DropPage>
  );
}

const Back = () => <Act icon="back" href="/contacts">Contacts</Act>;

/** /contacts/same: pairs that share a number, an address or a name. */
export function SameContacts() {
  let res = useSame();
  let items = res.data?.items || [];
  let join = async (into: Contact, other: Contact) => {
    try {
      let r = await post<{cards: number[]; merges: {id: number}[]}>('/api/contacts/join', {into: into.ref, other: other.ref});
      told(`${other.name} and ${into.name} are one.`, r.merges.length ? async () => {
        for (let m of [...r.merges].reverse()) {
          await post(`/api/merges/${m.id}/undo`);
        }
      } : undefined);
    } catch (e) {
      oops(e);
    }
  };
  let side = (c: Contact) => <div className="fu-contactside"><Disc name={c.name} image={c.photo} /><div><h3><a href={`/contacts/${c.ref}`} onClick={e => go(e, `/contacts/${c.ref}`)}>{c.name}</a></h3><p>{[line(c), c.phone && c.email ? c.email : ''].filter(Boolean).join(' · ')}</p></div></div>;
  return (
    <PlacePage title="Are these one person?" lead="They share a number, an address or a name. Joining keeps everything both say." actions={<Back />}>
      <ErrorNote error={res.error} onRetry={res.reload} />
      {!res.data && !res.error && <Loading label="Comparing your contacts" />}
      {res.data && <List empty={items.length ? undefined : <p>No two contacts look alike.</p>}>{items.map(p => (
        <li key={p.cards.join()} className="fu-contactpair">
          <p>{p.why}</p>
          <div>{side(p.a)}{side(p.b)}</div>
          <div className="fu-detacts">
            <Btn primary label={`Join ${p.b.name} into ${p.a.name}`} onPress={() => void join(p.a, p.b)}>Join them</Btn>
            <Btn label={`${p.a.name} and ${p.b.name} are two people`} onPress={() => void post('/api/contacts/apart', {cards: p.cards}).then(() => told('You won’t be asked that again.'), oops)}>Two people</Btn>
          </div>
        </li>
      ))}</List>}
    </PlacePage>
  );
}

/** /contacts/deleted: put back within 30 days. */
export function DeletedContacts() {
  let res = useDeleted();
  let items = res.data?.items || [];
  let back = (ids: number[], what: string) => void post('/api/contacts/restore', {cards: ids}).then(() => told(`${what} put back.`), oops);
  return (
    <PlacePage title="Deleted contacts" lead={`Kept for ${res.data?.days || 30} days, then gone for good.`} actions={<><Back />{items.length > 1 && <Act onPress={() => back(items.map(i => i.id), plural(items.length, 'contact'))}>Put them all back</Act>}</>}>
      <ErrorNote error={res.error} onRetry={res.reload} />
      {!res.data && !res.error && <Loading label="Reading deleted contacts" />}
      {res.data && <List empty={items.length ? undefined : <p>Nothing was deleted lately.</p>}>{items.map(i => (
        <Row key={i.id} lead={<Disc name={i.name} />} title={i.name} meta={[`Deleted ${date(i.gone)}${i.gone_by === 'server' ? ' on another device' : ''}`, i.book].filter(Boolean).join(' · ')} end={<Btn small label={`Put ${i.name} back`} onPress={() => back([i.id], i.name)}>Put back</Btn>} />
      ))}</List>}
    </PlacePage>
  );
}

/** On a person's page and card: how to reach them, or the way to write it down. */
export function ContactPart({name, id}: {name: string; id: number}) {
  let ref = `v${id}`;
  let res = useContact(ref);
  let [editing, setEditing] = useState(false);
  let c = res.data;
  if (!c) {
    return null;
  }
  let there = c.cards.length > 0;
  return (
    <section className="fu-cusmall" aria-label={`How to reach ${name}`}>
      <h3>Contact</h3>
      {there && [c.job, c.company].some(Boolean) && <p>{[c.job, c.company].filter(Boolean).join(', ')}</p>}
      {there && c.details.fields.length > 0 && <Lines fields={c.details.fields.slice(0, 6)} />}
      <button type="button" className="fu-culink" onClick={() => setEditing(true)}>{there ? 'Change' : 'Add a number or an address'}</button>
      {there && <a className="fu-culink" href={`/contacts/${ref}`} onClick={e => go(e, `/contacts/${ref}`)}>See it all</a>}
      <DialogContainer onDismiss={() => setEditing(false)}>{editing && <ContactForm contact={c} />}</DialogContainer>
    </section>
  );
}
