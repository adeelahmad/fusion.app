// /family - Family: who is what to whom, drawn the way families are, a generation a row. Said once, it reads both ways
// ("Omar's mother is Sara" is also "Sara's son is Omar"), and what follows from it is asked, never assumed (ADR-148).
import {useId, useMemo, useState} from 'react';
import {post, del, qs, useApi} from '../api';
import {useEvents} from '../events';
import {ErrorNote, Loading} from '../components/Page';
import {plural} from '../format';
import {Act, CardHead, List, PlacePage} from '../place/parts';
import {navigate, setParams, useLocation} from '../router';
import {go, useMedia} from '../shell/Shell';
import {Btn} from '../ui/fusion';
import {oops, told} from './paperwork';
import {HEIGHT, layout, Tie, WIDTH} from './tree';
import '../review/review.css';
import './catchup.css';
import './papers.css';

interface Kin {id: number; name: string; me: boolean; documents: number}
interface Maybe {person: string; other: string; word: string; relation: string; why: string}
interface Family {me: string | null; people: Kin[]; ties: Tie[]; maybe: Maybe[]; words: string[]}

export function useFamily(person?: string | null) {
  let res = useApi<Family>(`/api/family${qs({person})}`);
  useEvents(ev => {
    if (ev?.type === 'family') {
      res.reload();
    }
  });
  return res;
}

const cap = (s: string) => s.replace(/^./, c => c.toUpperCase());
const of = (name: string) => `${name}’s`;
/** The others in someone's ties, and what each is to them. */
const around = (name: string, ties: Tie[]) => ties.flatMap(t => (t.src_name === name ? [{t, name: t.dst_name, word: t.dst_word}] : t.dst_name === name ? [{t, name: t.src_name, word: t.src_word}] : []));

async function tie(person: string, other: string, word: string, reload: () => void) {
  let r = await post<{id: number}>('/api/family/ties', {person, other, word});
  told(`${other} is ${of(person)} ${word}.`, () => del(`/api/family/ties/${r.id}`).then(reload));
  reload();
}
async function untie(t: Tie, reload: () => void) {
  let was = await del<{person: string; other: string; word: string}>(`/api/family/ties/${t.id}`);
  told(`${t.src_name} and ${t.dst_name} aren’t linked any more.`, () => post('/api/family/ties', was).then(reload));
  reload();
}

/** "Omar's [mother] is [Sara]": a new name makes a new person. */
export function TieForm({person, words, reload}: {person?: string; words: string[]; reload: () => void}) {
  let voices = useApi<{voices: {name: string; auto: number}[]}>('/api/voices');
  let id = useId();
  let [whose, setWhose] = useState('');
  let [word, setWord] = useState('');
  let [other, setOther] = useState('');
  let [busy, setBusy] = useState(false);
  let who = person ?? whose.trim();
  return (
    <form className="fu-tieform" onSubmit={e => {
      e.preventDefault();
      setBusy(true);
      tie(who, other.trim(), word.trim(), reload).then(() => {
        setWord('');
        setOther('');
      }, oops).finally(() => setBusy(false));
    }}>
      {person == null && <label>Person<input value={whose} list={`${id}p`} autoComplete="off" onChange={e => setWhose(e.target.value)} /></label>}
      <label>{person ? `${of(person)}…` : 'Their…'}<input value={word} list={`${id}w`} autoComplete="off" placeholder="mother" onChange={e => setWord(e.target.value)} /></label>
      <label>is<input value={other} list={`${id}p`} autoComplete="off" placeholder="Name" onChange={e => setOther(e.target.value)} /></label>
      <button type="submit" className="fu-btn fu-sm" disabled={busy || !who || !word.trim() || !other.trim()}>Add</button>
      <datalist id={`${id}w`}>{words.map(w => <option key={w} value={w} />)}</datalist>
      <datalist id={`${id}p`}>{(voices.data?.voices || []).filter(v => !v.auto && v.name !== who).map(v => <option key={v.name} value={v.name} />)}</datalist>
    </form>
  );
}

/** What seems to follow from what was said, asked one by one. */
function Questions({maybe, reload}: {maybe: Maybe[]; reload: () => void}) {
  if (!maybe.length) {
    return null;
  }
  return (
    <section className="fu-waitcard fu-asks" aria-label="Is this right?">
      <div className="fu-placelisthead"><h2>Is this right?</h2></div>
      <ul>{maybe.slice(0, 4).map(m => (
        <li className="fu-ask fu-askplain" key={`${m.person}-${m.other}-${m.relation}`}>
          <div className="fu-askbody"><h3>{`Is ${m.other} ${of(m.person)} ${m.word}?`}</h3><p>{m.why}</p></div>
          <div className="fu-askacts">
            <Btn primary label={`Yes: ${m.other} is ${of(m.person)} ${m.word}`} onPress={() => void tie(m.person, m.other, m.word, reload).catch(oops)}>Yes</Btn>
            <Btn label={`No: ${m.other} isn’t ${of(m.person)} ${m.word}`} onPress={() => post('/api/family/no', {person: m.person, other: m.other, relation: m.relation}).then(() => {
              told('You won’t be asked that again.');
              reload();
            }, oops)}>No</Btn>
          </div>
        </li>
      ))}</ul>
    </section>
  );
}

/** Someone's ties as a list, each to be taken away. */
function Ties({name, ties, reload}: {name: string; ties: Tie[]; reload: () => void}) {
  return (
    <ul className="fu-ties">{around(name, ties).map(({t, name: n, word}) => (
      <li key={t.id}><span>{cap(word)}</span><a href={`/family?person=${encodeURIComponent(n)}`} onClick={e => go(e, `/family?person=${encodeURIComponent(n)}`)}>{n}</a>
        <button type="button" className="fu-link" aria-label={`Remove: ${n} is ${of(name)} ${word}`} onClick={() => void untie(t, reload).catch(oops)}>Remove</button></li>
    ))}</ul>
  );
}

function KinCard({k, d, reload}: {k: Kin; d: Family; reload: () => void}) {
  let docs = `/papers?person=${encodeURIComponent(k.name)}`;
  return (
    <div className="fu-papercard">
      <CardHead type="Family" title={k.name} meta={k.me ? 'You' : (d.me && around(d.me, d.ties).find(a => a.name === k.name)?.word.replace(/^/, 'Your ')) || undefined}>
        <Act main icon="people" href={`/people/${encodeURIComponent(k.name)}`}>Open their page</Act>
        <Act icon="doc" href={docs}>{k.documents ? plural(k.documents, 'document') : 'Documents'}</Act>
      </CardHead>
      <Ties name={k.name} ties={d.ties} reload={reload} />
      <h3>Add someone</h3>
      <TieForm key={k.name} person={k.name} words={d.words} reload={reload} />
    </div>
  );
}

function Tree({d, current, onPick}: {d: Family; current?: string; onPick: (name: string) => void}) {
  let me = d.people.find(p => p.me)?.id ?? null;
  let t = useMemo(() => layout(d.people.map(p => p.id), d.ties, me), [d, me]);
  let by = new Map(d.people.map(p => [p.id, p]));
  let word = (k: Kin) => (k.me ? 'You' : d.me ? cap(around(d.me, d.ties).find(a => a.name === k.name)?.word || '') : '');
  return (
    <div className="fu-tree" tabIndex={0} role="group" aria-label="The family, a generation a row">
      <div style={{width: t.width, height: t.height}}>
        <svg width={t.width} height={t.height} aria-hidden="true" focusable="false">{t.edges.map(e => <path key={e.key} d={e.d} data-kind={e.kind} />)}</svg>
        {t.placed.map(p => {
          let k = by.get(p.id)!;
          return (
            <button key={p.id} type="button" className="fu-kin" data-me={k.me || undefined} aria-pressed={k.name === current} style={{left: p.x, top: p.y, width: WIDTH, height: HEIGHT}} onClick={() => onPick(k.name)}>
              <b>{k.name}</b><span>{[word(k), k.documents ? plural(k.documents, 'document') : ''].filter(Boolean).join(' · ')}</span>
            </button>
          );
        })}
      </div>
    </div>
  );
}

export default function FamilyPage() {
  let {params} = useLocation();
  let res = useFamily();
  let wide = useMedia('(min-width: 1240px)');
  let d = res.data;
  let picked = params.get('person');
  let shown = d?.people.find(p => p.name === picked) || (wide ? d?.people.find(p => p.me) || d?.people[0] : undefined);
  let family = !!d?.ties.some(t => t.family);
  let others = (d?.ties || []).filter(t => !t.family);
  return (
    <PlacePage title="Family" lead="Who is what to whom. Say it once and it reads both ways." about={shown?.name} onClose={() => navigate('/family', {replace: true, keepScroll: true})}
      details={shown && d ? <KinCard k={shown} d={d} reload={res.reload} /> : null}>
      <ErrorNote error={res.error} onRetry={res.reload} />
      {!d && !res.error && <Loading label="Reading your family" />}
      {d && <Questions maybe={d.maybe} reload={res.reload} />}
      {d && family && <Tree d={d} current={shown?.name} onPick={n => setParams({person: n}, {replace: true})} />}
      {d && !d.ties.length && <p className="fu-muted">{d.me ? 'Start with someone close: your mother, your partner, a child. A name Fusion doesn’t know yet is added to People.' : 'Start with yourself and someone close. A name Fusion doesn’t know yet is added to People.'}</p>}
      {d && !d.ties.length && <TieForm person={d.me || undefined} words={d.words} reload={res.reload} />}
      {others.length > 0 && (
        <List title="Friends, work and others" note={others.length}>
          {others.map(t => {
            // said about the other one when it's you: "Priya, your friend"
            let [who, word, whose] = t.src_name === d?.me ? [t.dst_name, t.dst_word, t.src_name] : [t.src_name, t.src_word, t.dst_name];
            return (
              <li className="fu-row" key={t.id}><div className="fu-rowlead" /><div className="fu-rowbody"><h3><button type="button" onClick={() => setParams({person: who}, {replace: true})}>{who}</button></h3><p>{whose === d?.me ? `Your ${word}` : t.src_word === t.dst_word ? `${cap(word)} of ${whose}` : `${of(whose)} ${word}`}</p></div>
                <div className="fu-rowend"><button type="button" className="fu-link" aria-label={`Remove: ${t.src_name} and ${t.dst_name}`} onClick={() => void untie(t, res.reload).catch(oops)}>Remove</button></div></li>
            );
          })}
        </List>
      )}
    </PlacePage>
  );
}

/** On a person's page and card: what they are to others, and adding to it. */
export function FamilyPart({name}: {name: string}) {
  let res = useFamily(name);
  let [adding, setAdding] = useState(false);
  let d = res.data;
  if (!d) {
    return null;
  }
  return (
    <section className="fu-cusmall" aria-label={`${of(name)} family`}>
      <h3>Family and others</h3>
      {d.ties.length > 0 ? <Ties name={name} ties={d.ties} reload={res.reload} /> : !adding && <p className="fu-muted">Nobody linked yet.</p>}
      {adding ? <TieForm person={name} words={d.words} reload={res.reload} /> : <button type="button" className="fu-culink" onClick={() => setAdding(true)}>Add someone</button>}
      {d.ties.some(t => t.family) && <>{' '}<a className="fu-culink" href={`/family?person=${encodeURIComponent(name)}`} onClick={e => go(e, `/family?person=${encodeURIComponent(name)}`)}>See the family</a></>}
    </section>
  );
}
