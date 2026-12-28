// /papers - Documents: the passports, reports, leases and the rest that are about someone, whoever they're about. What
// Fusion found waits at the top for one press; what's running out comes next (ADR-148). The same list is a tab of each
// person's page.
import {ReactNode, useEffect, useRef, useState} from 'react';
import {SearchField} from '@react-spectrum/s2/SearchField';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {post} from '../api';
import {filesOf, pickFiles} from '../capture/add';
import {ErrorNote, Loading} from '../components/Page';
import {plural} from '../format';
import {followJob} from '../jobs';
import {Act, Beside, Fold, List, PlacePage, Row, State, usePicked} from '../place/parts';
import {setParams, useLocation} from '../router';
import {countsChanged} from '../shell/counts';
import {PaperCard, WaitingPapers} from './PaperCard';
import {addFor, expiry, oops, Paper, toneOf, told, usePapers} from './paperwork';
import './papers.css';

/** Files dropped anywhere on it, folders too, are taken in. */
export function DropHere({person, children, label, onDropped}: {person: string | null; children: ReactNode; label: string; onDropped?: () => void}) {
  let [over, setOver] = useState(false);
  let depth = useRef(0);
  let files = (e: React.DragEvent) => [...e.dataTransfer.types].includes('Files');
  return (
    <div className="fu-paperdrop" data-over={over || undefined} data-label={label}
      onDragEnter={e => files(e) && setOver(++depth.current > 0)} onDragLeave={e => files(e) && setOver(--depth.current > 0)}
      onDragOver={e => files(e) && e.preventDefault()} onDrop={e => {
        if (!files(e)) {
          return;
        }
        e.preventDefault();
        depth.current = 0;
        setOver(false);
        filesOf(e.dataTransfer).then(f => addFor(f, person)).catch(oops);
        onDropped?.();
      }}>{children}</div>
  );
}

const icon = (p: Paper) => (p.kind === 'image' ? 'picture' : p.kind === 'email' ? 'mail' : 'doc');
/** What tells one from another: whose, then the fields that aren't hidden. */
const about = (p: Paper, person?: string) => [person ? p.people.filter(n => n !== person).map(n => `also ${n}’s`).join(', ') : p.people.join(' and '),
  p.own_title ? p.type_name : '', ...['school', 'year', 'plate', 'issuer'].map(k => p.fields.find(f => f.key === k && !f.hidden)?.value)].filter(Boolean).join(' · ');

function Rows({items, person, picked}: {items: Paper[]; person?: string; picked: ReturnType<typeof usePicked<Paper>>}) {
  return <>{items.map(p => (
    <Row key={p.ref} icon={icon(p)} title={p.own_title || p.type_name || p.title || p.name || p.ref} meta={about(p, person)} current={picked.is(p)} onPick={() => picked.pick(p)}
      end={p.old ? <State tone="off">{p.replaced_by ? 'Replaced' : 'Old'}</State> : p.expires ? <State tone={toneOf(p)}>{expiry(p)}</State> : undefined} />
  ))}</>;
}

/** A section's own name, changed where it's shown (only the ones the person made). */
function SectionName({name}: {name: string}) {
  let [to, setTo] = useState<string | null>(null);
  if (to == null) {
    return <button type="button" className="fu-link" aria-label={`Rename the section ${name}`} onClick={() => setTo(name)}>Rename</button>;
  }
  return (
    <form className="fu-papersection" onSubmit={e => {
      e.preventDefault();
      post('/api/papers/sections', {from: name, to}).then(() => {
        setTo(null);
        told(`Now called ${to}.`);
      }, oops);
    }}>
      <input aria-label={`New name for ${name}`} autoFocus value={to} maxLength={60} onChange={e => setTo(e.target.value)} />
      <button type="submit" className="fu-btn fu-sm" disabled={!to.trim()}>Save</button>
      <button type="button" className="fu-btn fu-sm" onClick={() => setTo(null)}>Cancel</button>
    </form>
  );
}

/** The filed ones, by section; the old ones folded away under them. */
function Filed({items, sections, person, picked}: {items: Paper[]; sections: {id: string; name: string; own?: boolean}[]; person?: string; picked: ReturnType<typeof usePicked<Paper>>}) {
  let now = items.filter(p => !p.old);
  let old = items.filter(p => p.old);
  return (
    <>
      {sections.map(s => {
        let rows = now.filter(p => p.section === s.id);
        return rows.length ? <List key={s.id} title={s.name} note={rows.length} actions={s.own ? <SectionName name={s.name} /> : undefined}><Rows items={rows} person={person} picked={picked} /></List> : null;
      })}
      {old.length > 0 && <div className="fu-folds"><Fold store="papers.open" id="old" title="Old and replaced" note={old.length}>{() => <ul className="fu-paperold"><Rows items={old} person={person} picked={picked} /></ul>}</Fold></div>}
    </>
  );
}

const Adds = ({person, main}: {person: string | null; main?: boolean}) => <Act main={main} icon="add" onPress={() => pickFiles(f => void addFor(f, person))}>Add documents</Act>;

export default function Papers() {
  let {params} = useLocation();
  let person = params.get('person');
  let section = params.get('section');
  let soon = params.get('show') === 'expiring';
  let [q, setQ] = useState('');
  let filed = usePapers({person, section, due: soon ? '1' : null, q: q.trim() || null});
  let waiting = usePapers({state: 'waiting', person});
  let people = usePapers({state: 'filed'});
  let [looking, setLooking] = useState<string | null>(null);
  let looked = useRef(false);
  let d = filed.data;
  let items = d?.items || [];
  let picked = usePicked(items, p => p.ref);
  let reload = () => {
    filed.reload();
    waiting.reload();
    people.reload();
  };
  // every file already in the library is looked through as the page first opens: rules only, on this computer
  let look = () => {
    looked.current = true;
    setLooking('');
    post<{job: string}>('/api/papers/look').then(r => followJob(r.job, ev => {
      if (ev.type === 'progress' && ev.total) {
        setLooking(`${ev.done} of ${ev.total}`);
      }
    })).then(() => {
      reload();
      countsChanged();
    }, oops).finally(() => setLooking(null));
  };
  let empty = !!people.data && !people.data.filed && !people.data.waiting;
  useEffect(() => {
    if (empty && !looked.current) {
      look();
    }
  }, [empty]);
  let names = [...new Set((people.data?.items || []).flatMap(p => p.people))].sort((a, b) => a.localeCompare(b));
  let p = picked.current;
  let filtered = !!(q.trim() || section || soon || person);
  return (
    <DropHere person={null} label="Drop files or a folder. Fusion reads each one and suggests whose it is.">
      <PlacePage title="Documents" lead="Passports, school reports, leases and the rest, under the people they belong to." about={p?.title || undefined} onClose={picked.clear}
        actions={<><Adds main person={null} /><Act disabled={looking != null} onPress={look}>Look through my files</Act></>}
        details={p ? <PaperCard key={p.ref} target={p.ref} onChange={reload} onGone={picked.clear} /> : null}>
        <ErrorNote error={filed.error} onRetry={reload} />
        {looking != null && <p className="fu-muted" role="status">{`Looking for documents in your files${looking ? `, ${looking}` : ''}. This happens on your computer and costs nothing.`}</p>}
        <WaitingPapers items={waiting.data?.items || []} onChange={reload} />
        <div className="fu-peoplebar">
          <SearchField aria-label="Find a document" placeholder="Find a document" value={q} onChange={setQ} styles={style({width: 'full'})} />
          <span className="fu-libsort">
            <label>Whose<select value={person || ''} onChange={e => setParams({person: e.target.value || null}, {replace: true})}><option value="">Everyone’s</option>{(person && !names.includes(person) ? [person, ...names] : names).map(n => <option key={n}>{n}</option>)}</select></label>
            <label>Section<select value={section || ''} onChange={e => setParams({section: e.target.value || null}, {replace: true})}><option value="">All</option>{(people.data?.sections || []).filter(s => s.count || s.id === section).map(s => <option key={s.id} value={s.id}>{s.name}</option>)}</select></label>
            <label>Show<select value={soon ? 'expiring' : ''} onChange={e => setParams({show: e.target.value || null}, {replace: true})}><option value="">Everything</option><option value="expiring">Expiring or expired</option></select></label>
          </span>
        </div>
        {!d && !filed.error && <Loading label="Reading your documents" />}
        {d && !items.length && (filtered
          ? <List empty={<p>{q.trim() ? `No document matches “${q.trim()}”.` : soon ? 'Nothing is expiring.' : 'Nothing here yet.'}</p>} />
          : <List empty={<><p>Nothing filed yet. Drop a file or a folder here, take a picture of a document, or forward one to an email account Fusion reads. Fusion says what it is, whose, and when it expires; you say yes.</p><Adds person={null} /></>} />)}
        {d && <Filed items={items} sections={d.sections} picked={picked} />}
      </PlacePage>
    </DropHere>
  );
}

/** The Documents tab of a person's page. */
export function PersonPapers({name}: {name: string}) {
  let filed = usePapers({person: name});
  let waiting = usePapers({state: 'waiting'});
  let d = filed.data;
  let picked = usePicked(d?.items || [], p => p.ref);
  let reload = () => {
    filed.reload();
    waiting.reload();
  };
  let p = picked.current;
  return (
    <div className="fu-papertabbox">
      <div className="fu-place fu-papertab" data-side={picked.wide && !!p || undefined}>
        <div className="fu-placemain">
          <div className="fu-placeacts"><Adds main person={name} /><Act href={`/papers?person=${encodeURIComponent(name)}`}>Open in Documents</Act></div>
          <ErrorNote error={filed.error} onRetry={reload} />
          <WaitingPapers items={waiting.data?.items || []} person={name} onChange={reload} />
          {!d && !filed.error && <Loading />}
          {d && !d.items.length && <p className="fu-muted">{`Nothing filed under ${name} yet. Drop a file or a whole folder here, or press Add documents. A document can belong to several people.`}</p>}
          {d && <Filed items={d.items} sections={d.sections} person={name} picked={picked} />}
        </div>
        <Beside about={p?.title || undefined} onClose={picked.clear}>{p ? <PaperCard key={p.ref} target={p.ref} onChange={reload} onGone={picked.clear} /> : null}</Beside>
      </div>
    </div>
  );
}

/** On a person's page and card: how many documents they have, and what's running out. Nothing when there are none. */
export function PapersLine({name, onOpen}: {name: string; onOpen?: () => void}) {
  let {data: d} = usePapers({person: name});
  if (!d || !(d.filed || d.waiting)) {
    return null;
  }
  let due = d.items.filter(p => p.due);
  let href = `/papers?person=${encodeURIComponent(name)}`;
  return (
    <section className="fu-cusmall" aria-label={`${name}’s documents`}>
      <h3>Documents</h3>
      <ul>
        {d.filed > 0 && <li>{`${plural(d.filed, 'document')} filed`}</li>}
        {d.waiting > 0 && <li>{`${d.waiting} to file`}</li>}
        {due.slice(0, 3).map(p => <li key={p.ref}>{`${p.type_name || p.title}: ${expiry(p).toLowerCase()}`}</li>)}
      </ul>
      {onOpen ? <button type="button" className="fu-culink" onClick={onOpen}>See them</button> : <Act href={href}>See them</Act>}
    </section>
  );
}

