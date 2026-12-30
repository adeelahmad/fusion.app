// /papers - Documents: the passports, reports, leases and the rest that are about someone, whoever they're about. What
// Fusion found waits at the top for one press; what's running out comes next (ADR-148). The same list is a tab of each
// person's page.
import {ReactNode, useEffect, useRef, useState} from 'react';
import {SearchField} from '@react-spectrum/s2/SearchField';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {post} from '../api';
import {pickFiles} from '../capture/add';
import {DropArea, DropPage} from '../capture/DropArea';
import {ErrorNote, Loading} from '../components/Page';
import {plural} from '../format';
import {followJob} from '../jobs';
import {Act, Beside, Fold, List, PlacePage, Row, State, usePicked} from '../place/parts';
import {keep, kept} from '../kept';
import {DocThumb} from '../preview/DocView';
import {setParams, useLocation} from '../router';
import {countsChanged} from '../shell/counts';
import {Pills} from '../ui/fusion';
import {iconOf, PaperCard, WaitingPapers} from './PaperCard';
import {addFor, expiry, oops, Paper, toneOf, usePapers} from './paperwork';
import './papers.css';

const adding = (person: string | null) => (f: File[]) => addFor(f, person);

/** Files dropped anywhere on it, folders too, are taken in. */
export function DropHere({person, children, label, onDropped}: {person: string | null; children: ReactNode; label: string; onDropped?: () => void}) {
  return (
    <DropPage label={label} onError={oops} onFiles={f => {
      onDropped?.();
      return addFor(f, person);
    }}>{children}</DropPage>
  );
}

/** What tells one from another: whose, then the fields that aren't hidden. */
const about = (p: Paper, person?: string) => [person ? p.people.filter(n => n !== person).map(n => `also ${n}’s`).join(', ') : p.people.join(' and '),
  p.own_title ? p.type_name : '', ...['school', 'year', 'plate', 'issuer'].map(k => p.fields.find(f => f.key === k && !f.hidden)?.value)].filter(Boolean).join(' · ');

const nameOf = (p: Paper) => p.own_title || p.type_name || p.title || p.name || p.ref;
const stand = (p: Paper) => (p.old ? <State tone="off">{p.replaced_by ? 'Replaced' : 'Old'}</State> : p.expires ? <State tone={toneOf(p)}>{expiry(p)}</State> : undefined);

function Rows({items, person, picked}: {items: Paper[]; person?: string; picked: ReturnType<typeof usePicked<Paper>>}) {
  return <>{items.map(p => (
    <Row key={p.ref} lead={<span className="fu-paperthumb"><DocThumb d={p} icon={iconOf(p)} /></span>} title={nameOf(p)} meta={about(p, person)} current={picked.is(p)} onPick={() => picked.pick(p)} end={stand(p)} />
  ))}</>;
}

/** The same documents by their first pages. */
function Cards({items, person, picked}: {items: Paper[]; person?: string; picked: ReturnType<typeof usePicked<Paper>>}) {
  return (
    <ul className="fu-papergrid">{items.map(p => (
      <li key={p.ref} data-current={picked.is(p) || undefined}>
        <button type="button" aria-current={picked.is(p) || undefined} onClick={() => picked.pick(p)}>
          <DocThumb d={p} icon={iconOf(p)} />
          <span className="fu-papersay"><b>{nameOf(p)}</b><span>{about(p, person)}</span>{stand(p)}</span>
        </button>
      </li>
    ))}</ul>
  );
}

type View = 'pages' | 'list';
const useView = () => {
  let [view, setView] = useState<View>(kept('papers.view') === 'list' ? 'list' : 'pages');
  return [view, (v: View) => {
    keep('papers.view', v);
    setView(v);
  }] as const;
};
const Views = ({view, onChange}: {view: View; onChange: (v: View) => void}) => <Pills label="Show as" small value={view} onChange={v => onChange(v as View)} options={[['pages', 'Pages'], ['list', 'List']]} />;

/** The filed ones, by section; the old ones folded away under them. */
function Filed({items, sections, person, picked, view}: {view: View; items: Paper[]; sections: {id: string; name: string}[]; person?: string; picked: ReturnType<typeof usePicked<Paper>>}) {
  let now = items.filter(p => !p.old);
  let old = items.filter(p => p.old);
  return (
    <>
      {sections.map(s => {
        let rows = now.filter(p => p.section === s.id);
        if (!rows.length) {
          return null;
        }
        return view === 'list' ? <List key={s.id} title={s.name} note={rows.length}><Rows items={rows} person={person} picked={picked} /></List> : (
          <section key={s.id} className="fu-placelist"><div className="fu-placelisthead"><h2>{s.name}</h2><span>{rows.length}</span></div><Cards items={rows} person={person} picked={picked} /></section>
        );
      })}
      {old.length > 0 && <div className="fu-folds"><Fold store="papers.open" id="old" title="Old and replaced" note={old.length}>{() => (view === 'list' ? <ul className="fu-paperold"><Rows items={old} person={person} picked={picked} /></ul> : <Cards items={old} person={person} picked={picked} />)}</Fold></div>}
    </>
  );
}

const Adds = ({person, main}: {person: string | null; main?: boolean}) => <Act main={main} icon="add" onPress={() => pickFiles(adding(person))}>Add documents</Act>;

export default function Papers() {
  let {params} = useLocation();
  let person = params.get('person');
  let section = params.get('section');
  let soon = params.get('show') === 'expiring';
  let [q, setQ] = useState('');
  let [view, setView] = useView();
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
      <PlacePage roomy title="Documents" lead="Passports, school reports, leases and the rest, in sections you choose, under the people they belong to." about={p?.title || undefined} onClose={picked.clear}
        actions={<><Adds main person={null} /><Act disabled={looking != null} onPress={look}>Look through my files</Act><Act icon="tune" href="/papers/setup">Sections and kinds</Act></>}
        details={p ? <PaperCard key={p.ref} look target={p.ref} onChange={reload} onGone={picked.clear} /> : null}>
        <ErrorNote error={filed.error} onRetry={reload} />
        {looking != null && <p className="fu-muted" role="status">{`Looking for documents in your files${looking ? `, ${looking}` : ''}. This happens on your computer and costs nothing.`}</p>}
        <DropArea page label="Drop files or a folder here, or choose them" onFiles={adding(null)} />
        <WaitingPapers items={waiting.data?.items || []} onChange={reload} />
        <div className="fu-peoplebar">
          <SearchField aria-label="Find a document" placeholder="Find a document" value={q} onChange={setQ} styles={style({width: 'full'})} />
          <Views view={view} onChange={setView} />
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
        {d && <Filed view={view} items={items} sections={d.sections} picked={picked} />}
      </PlacePage>
    </DropHere>
  );
}

/** The Documents tab of a person's page. */
export function PersonPapers({name}: {name: string}) {
  let [view, setView] = useView();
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
      <div className="fu-place fu-papertab" data-roomy data-side={picked.wide && !!p || undefined}>
        <div className="fu-placemain">
          <div className="fu-placeacts"><Adds main person={name} /><Act href={`/papers?person=${encodeURIComponent(name)}`}>Open in Documents</Act></div>
          <ErrorNote error={filed.error} onRetry={reload} />
          <DropArea page label={`Drop ${name}’s documents here, or choose them`} onFiles={adding(name)} />
          <WaitingPapers items={waiting.data?.items || []} person={name} onChange={reload} />
          {!d && !filed.error && <Loading />}
          {d && !d.items.length && <p className="fu-muted">{`Nothing filed under ${name} yet. Drop a file or a whole folder here, or press Add documents. A document can belong to several people.`}</p>}
          {!!d?.items.length && <Views view={view} onChange={setView} />}
          {d && <Filed view={view} items={d.items} sections={d.sections} person={name} picked={picked} />}
        </div>
        <Beside about={p?.title || undefined} onClose={picked.clear}>{p ? <PaperCard key={p.ref} look target={p.ref} onChange={reload} onGone={picked.clear} /> : null}</Beside>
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

