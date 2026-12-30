// /models - Your models: an AI model that knows what's in your files, made on this computer. Say what it should know,
// tick the files, check the questions Fusion wrote from them, teach it, and see its answers before and after.
import {FormEvent, ReactNode, useEffect, useId, useRef, useState} from 'react';
import {AlertDialog} from '@react-spectrum/s2/AlertDialog';
import {DialogContainer} from '@react-spectrum/s2/Dialog';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {del, get, patch, post, qs, useApi} from '../api';
import {ErrorNote, Loading} from '../components/Page';
import {download} from '../download';
import {useEvents} from '../events';
import {date, duration, plural} from '../format';
import {Act, List, PlacePage, Row, State} from '../place/parts';
import {navigate} from '../router';
import type {Card, Found} from '../search/model';
import {go} from '../shell/Shell';
import './teach.css';
import './models.css';

interface Work {job: string; done: number; total: number; now: string; since: number}
interface Tested {question: string; wanted: string; before: string; after: string; knew: boolean; knows: boolean}
interface Model {
  id: string; title: string; at: number; state: 'writing' | 'check' | 'teaching' | 'ready' | 'failed'; note: string;
  files: {ref: string; title: string}[]; writer: string; facts: number; name: string; endpoint: string;
  score: {of: number; before: number; after: number}; work?: Work;
  taught: {at: number; seconds: number; facts: number; questions: number; rounds: number; tests: Tested[]} | null;
}
interface Fact {n: number; answer: string; asks: string[]; kept: boolean; from: string; passage: string; test: string | null}
interface Whole extends Model {list: Fact[]; fewest: number; about: number | null}

const enc = encodeURIComponent;
const at = (id: string, more = '') => `/api/mine/${enc(id)}${more}`;
const link = (href: string, text: ReactNode) => <a className="fu-link" href={href} onClick={e => go(e, href)}>{text}</a>;
const failed = (e: any) => ToastQueue.negative(e.message);

/** Asked again while Fusion is at work on it, and when it says it's done. */
function useLive<T>(path: string, working: (t: T) => boolean) {
  let r = useApi<T>(path);
  let on = !!r.data && working(r.data);
  useEffect(() => {
    if (on) {
      let t = setInterval(r.reload, 2000);
      return () => clearInterval(t);
    }
  }, [on]);
  useEvents(ev => ev?.type === 'mine' && r.reload());
  return r;
}

function Going({w, children}: {w?: Work; children?: ReactNode}) {
  let share = w && w.total > 0 ? w.done / w.total : undefined;
  let gone = w ? Date.now() / 1000 - w.since : 0;
  // (a guess worth making only once there's something to go by)
  let left = share && share > 0.08 && gone > 20 ? gone / share - gone : null;
  return (
    <div className="fu-modelgo" role="status">
      <p><b>{w?.now || 'Starting'}</b>{left != null && <span>{`About ${duration(Math.max(60, Math.round(left / 60) * 60))} left`}</span>}</p>
      <progress aria-label={w?.now || 'Starting'} max={1} value={share} />
      {children}
    </div>
  );
}

// ------------------------------------------------------------------------------------------ a new one

const FEW = 8;

/** A guess, said as one: to 5 minutes, and past an hour to the half hour. */
const roughly = (s: number) => {
  let step = s > 3600 ? 30 : 5;
  let m = Math.max(5, Math.ceil(s / 60 / step) * step);
  return m < 60 ? `${m} minutes` : m === 60 ? 'an hour' : `${m / 60} hours`;
};

function NewModel({writer, problem}: {writer: string; problem: string | null}) {
  let id = useId();
  let [about, setAbout] = useState('');
  let [asked, setAsked] = useState('');
  let [found, setFound] = useState<Card[] | null>(null);
  let [picked, setPicked] = useState<Map<string, string>>(new Map());
  let [error, setError] = useState('');
  let [busy, setBusy] = useState(false);
  let [all, setAll] = useState(false);
  let look = async (e?: FormEvent) => {
    e?.preventDefault();
    let q = about.trim();
    if (!q) {
      return;
    }
    setError('');
    setBusy(true);
    try {
      let r = await get<Found>(`/api/search/all${qs({q, per: 30})}`);
      // pictures and videos without words have nothing to ask about; the server says so if one slips through
      setFound(r.results);
      setPicked(new Map(r.results.slice(0, FEW).map(c => [c.ref, c.title || c.name])));
      setAsked(q);
      setAll(false);
    } catch (e: any) {
      setError(e.message);
    } finally {
      setBusy(false);
    }
  };
  let tick = (c: Card) => setPicked(p => {
    let n = new Map(p);
    if (!n.delete(c.ref)) {
      n.set(c.ref, c.title || c.name);
    }
    return n;
  });
  let make = async (files: string[]) => {
    setBusy(true);
    try {
      let m = await post<Whole>('/api/mine', {title: about.trim(), files});
      navigate(`/models/${m.id}`);
    } catch (e: any) {
      setError(e.message);
      setBusy(false);
    }
  };
  let shown = found && (all ? found : found.slice(0, FEW));
  return (
    <section className="fu-judge fu-newmodel" aria-labelledby={`${id}-h`}>
      <header><h2 id={`${id}-h`}>Make a model</h2></header>
      <form onSubmit={look}>
        <label htmlFor={`${id}-q`}>What should it know about?</label>
        <div><input id={`${id}-q`} value={about} onChange={e => setAbout(e.target.value)} placeholder="Grandma’s recipes and stories" autoComplete="off" />
          <button type="submit" className="fu-btn" disabled={busy || !about.trim()}>Find files</button></div>
      </form>
      {error && <ErrorNote error={error} />}
      {problem && <ErrorNote error={problem} />}
      {shown && (shown.length ? (
        <fieldset>
          <legend>{`It will learn from ${plural(picked.size, 'file')}`}</legend>
          {shown.map(c => (
            <label key={c.ref}><input type="checkbox" checked={picked.has(c.ref)} onChange={() => tick(c)} />
              <span><b>{c.title || c.name}</b><i>{[c.kind || c.type, c.dated ? date(c.dated) : ''].filter(Boolean).join(', ')}</i></span></label>
          ))}
          {found!.length > FEW && !all && <button type="button" className="fu-link" onClick={() => setAll(true)}>{`Show ${found!.length - FEW} more`}</button>}
        </fieldset>
      ) : <p>{`No files about “${asked}”. Try other words, or write what it should know yourself.`}</p>)}
      {shown && (
        <div className="fu-modelacts">
          {shown.length > 0 && <Act main disabled={busy || !picked.size || !!problem} onPress={() => make([...picked.keys()])}>Write the questions</Act>}
          <Act disabled={busy} onPress={() => make([])}>Write them myself</Act>
          {shown.length > 0 && writer && <p>{`${writer} reads the files and writes questions with answers. You check them before it learns anything.`}</p>}
        </div>
      )}
    </section>
  );
}

const SAID: Record<Model['state'], [string, 'good' | 'wait' | 'bad' | 'off']> = {
  writing: ['Writing questions', 'off'], check: ['To check', 'wait'], teaching: ['Learning', 'off'], ready: ['Ready', 'good'], failed: ['It didn’t work', 'bad']
};

export default function ModelsPage() {
  let list = useLive<{models: Model[]; writer: string; problem: string | null}>('/api/mine', d => d.models.some(m => m.work));
  let models = list.data?.models || [];
  return (
    <PlacePage title="Your models" lead="What people told you, what you wrote and what you know, in an AI model of your own. It’s taught on this computer, and it’s yours to keep.">
      <ErrorNote error={list.error} onRetry={list.reload} />
      {!list.data && !list.error && <Loading />}
      {list.data && <NewModel writer={list.data.writer} problem={list.data.problem} />}
      {models.length > 0 && (
        <List title="Made by you" note={models.length}>
          {models.map(m => (
            <Row key={m.id} icon="chip" title={m.title} href={`/models/${m.id}`}
              meta={m.work ? m.work.now : m.taught ? `${plural(m.taught.facts, 'fact')}. Right on ${m.score.after} of ${m.score.of} test questions, ${m.score.before} before` : plural(m.facts, 'fact')}
              end={<State tone={SAID[m.state][1]}>{SAID[m.state][0]}</State>} />
          ))}
        </List>
      )}
    </PlacePage>
  );
}

// ------------------------------------------------------------------------------------------ what it should know

function EditFact({f, onSave, onClose}: {f: Fact; onSave: (b: {answer: string; asks: string[]}) => Promise<void>; onClose: () => void}) {
  let id = useId();
  let [answer, setAnswer] = useState(f.answer);
  let [asks, setAsks] = useState(f.asks.join('\n'));
  let [busy, setBusy] = useState(false);
  return (
    <form className="fu-factedit" onSubmit={async e => {
      e.preventDefault();
      setBusy(true);
      await onSave({answer, asks: asks.split('\n')}).catch(failed);
      setBusy(false);
    }}>
      <label htmlFor={`${id}-a`}>Answer</label>
      <textarea id={`${id}-a`} rows={3} value={answer} onChange={e => setAnswer(e.target.value)} />
      <label htmlFor={`${id}-q`}>Ways to ask, one a line</label>
      <textarea id={`${id}-q`} rows={6} value={asks} onChange={e => setAsks(e.target.value)} />
      <div className="fu-modelacts"><button type="submit" className="fu-btn fu-on" disabled={busy}>Save</button><Act onPress={onClose}>Cancel</Act></div>
    </form>
  );
}

function FactRow({m, f, locked, reload}: {m: Whole; f: Fact; locked: boolean; reload: () => void}) {
  let [open, setOpen] = useState<'' | 'more' | 'edit'>('');
  let save = async (b: object) => {
    await patch(at(m.id, `/facts/${f.n}`), b);
    setOpen('');
    reload();
  };
  let from = m.files.find(x => x.ref === f.from);
  return (
    <li className="fu-fact" data-off={!f.kept || undefined}>
      {open === 'edit' ? <EditFact f={f} onSave={save} onClose={() => setOpen('')} /> : (
        <>
          <div><h3>{f.asks[0]}</h3><p>{f.answer}</p></div>
          <div className="fu-modelacts">
            {!locked && <Act onPress={() => save({kept: !f.kept}).catch(failed)}>{f.kept ? 'Leave out' : 'Put back'}</Act>}
            {!locked && f.kept && <Act onPress={() => setOpen('edit')}>Edit</Act>}
            <button type="button" className="fu-link" aria-expanded={open === 'more'} onClick={() => setOpen(open ? '' : 'more')}>{open ? 'Less' : f.asks.length > 1 ? `Asked ${plural(f.asks.length, 'way')}` : 'More'}</button>
          </div>
          {open === 'more' && (
            <div className="fu-factmore">
              <ul>{f.asks.map(q => <li key={q}>{q}{q === f.test && <i> (kept for the test)</i>}</li>)}</ul>
              {f.passage ? <><p>{'From '}{link(from ? `/${from.ref[0] === 'm' ? 'file' : 'resource'}/${from.ref.slice(1)}` : '#', from?.title || 'your file')}:</p><blockquote>{f.passage}</blockquote></> : <p>You wrote this one.</p>}
            </div>
          )}
        </>
      )}
    </li>
  );
}

function AddFact({m, reload}: {m: Whole; reload: () => void}) {
  let id = useId();
  let [open, setOpen] = useState(!m.list.length);
  let [q, setQ] = useState('');
  let [a, setA] = useState('');
  let first = useRef<HTMLInputElement>(null);
  if (!open) {
    return <Act icon="add" onPress={() => setOpen(true)}>Write one yourself</Act>;
  }
  return (
    <form className="fu-factedit" onSubmit={async e => {
      e.preventDefault();
      try {
        await post(at(m.id, '/facts'), {question: q, answer: a});
        setQ('');
        setA('');
        first.current?.focus();
        reload();
      } catch (e: any) {
        failed(e);
      }
    }}>
      <label htmlFor={`${id}-q`}>Question</label>
      <input ref={first} id={`${id}-q`} value={q} onChange={e => setQ(e.target.value)} placeholder="How did Grandma make her pickle?" autoComplete="off" />
      <label htmlFor={`${id}-a`}>Answer</label>
      <textarea id={`${id}-a`} rows={2} value={a} onChange={e => setA(e.target.value)} placeholder="Green mangoes, two days in the sun, then mustard oil. She never measured." />
      <div className="fu-modelacts"><button type="submit" className="fu-btn" disabled={!q.trim() || !a.trim()}>Add it</button>{m.list.length > 0 && <Act onPress={() => setOpen(false)}>Done</Act>}</div>
    </form>
  );
}

const PAGE = 20;

function Knows({m, locked, reload}: {m: Whole; locked: boolean; reload: () => void}) {
  let [n, setN] = useState(PAGE);
  let kept = m.list.filter(f => f.kept).length;
  return (
    <List title={m.taught ? 'What it learns from' : 'What it will learn'} note={plural(kept, 'fact')} empty={!m.list.length && m.state !== 'writing' ? <p>Nothing yet. Write what it should know below.</p> : undefined}>
      {m.list.slice(0, n).map(f => <FactRow key={f.n} m={m} f={f} locked={locked} reload={reload} />)}
      {m.list.length > n && <li className="fu-fact"><button type="button" className="fu-link" onClick={() => setN(n + 100)}>{`Show ${m.list.length - n} more`}</button></li>}
    </List>
  );
}

// ------------------------------------------------------------------------------------------ before and after

function Answers({before, after, knew, knows}: {before: string; after: string; knew?: boolean; knows?: boolean}) {
  let mark = (ok?: boolean) => ok === undefined ? null : <State tone={ok ? 'good' : 'bad'}>{ok ? 'Right' : 'Not right'}</State>;
  return (
    <div className="fu-beforeafter">
      <div><h4>Before {mark(knew)}</h4><p>{before}</p></div>
      <div data-main><h4>Your model {mark(knows)}</h4><p>{after}</p></div>
    </div>
  );
}

function TryIt({m}: {m: Whole}) {
  let id = useId();
  let [q, setQ] = useState('');
  let [busy, setBusy] = useState(false);
  let [said, setSaid] = useState<{question: string; before: string; after: string} | null>(null);
  return (
    <section className="fu-judge fu-modeltry" aria-labelledby={`${id}-h`}>
      <header><h2 id={`${id}-h`}>Ask it something</h2></header>
      <form onSubmit={async e => {
        e.preventDefault();
        setBusy(true);
        try {
          setSaid(await post(at(m.id, '/ask'), {question: q}));
        } catch (e: any) {
          failed(e);
        } finally {
          setBusy(false);
        }
      }}>
        <div><input aria-label="Your question" value={q} onChange={e => setQ(e.target.value)} placeholder={m.list.find(f => f.kept)?.asks[0]} autoComplete="off" />
          <button type="submit" className="fu-btn" disabled={busy || !q.trim()}>{busy ? 'Answering' : 'Ask both'}</button></div>
      </form>
      <div role="status">{said && <><h3>{said.question}</h3><Answers {...said} /></>}</div>
      <p>It answers from memory here, so it can still be wrong. In Chats it looks in what it learned from first.</p>
    </section>
  );
}

function Result({m}: {m: Whole}) {
  let [all, setAll] = useState(false);
  let t = m.taught!;
  // what it got wrong isn't hidden behind the ones it got right
  let tests = [...t.tests].sort((a, b) => Number(b.knows && !b.knew) - Number(a.knows && !a.knew));
  let wrong = tests.filter(x => !x.knows);
  let shown = all ? tests : [...tests.filter(x => x.knows).slice(0, 3), ...wrong.slice(0, 1)];
  let share = (n: number) => Math.round(n / Math.max(1, m.score.of) * 100);
  return (
    <section className="fu-judge fu-modelresult" aria-label="Before and after">
      <header><h2>{m.score.of ? `It got ${m.score.after} of ${m.score.of} right. Before, ${m.score.before || 'none'}.` : 'It’s taught'}</h2></header>
      {m.score.of > 0 && (
        <>
          <div className="fu-gauges">
            <div className="fu-gauge"><span aria-hidden><i style={{width: `${share(m.score.before)}%`}} /></span><b>{`${share(m.score.before)}%`}</b></div>
            <div className="fu-gauge" data-main><span aria-hidden><i style={{width: `${share(m.score.after)}%`}} /></span><b>{`${share(m.score.after)}%`}</b></div>
          </div>
          <p>These questions were kept out of the teaching. An answer counts as right when it has every name and number and most of the words that were wanted, so read a few yourself.</p>
          <ul>{shown.map(x => (
            <li key={x.question}><h3>{x.question}</h3><p>{`Wanted: ${x.wanted}`}</p><Answers {...x} /></li>
          ))}</ul>
          {tests.length > shown.length && <button type="button" className="fu-link" onClick={() => setAll(true)}>{`Show all ${tests.length}`}</button>}
        </>
      )}
    </section>
  );
}

// ------------------------------------------------------------------------------------------ one model

export function ModelPage({id}: {id: string}) {
  let one = useLive<Whole>(at(id), m => !!m.work);
  let [busy, setBusy] = useState(false);
  let [asking, setAsking] = useState(false);
  let m = one.data;
  if (!m) {
    return <PlacePage title="Your model">{one.loading ? <Loading /> : <ErrorNote error={one.error} onRetry={one.reload} />}<p>{link('/models', 'All your models')}</p></PlacePage>;
  }
  let act = async (f: () => Promise<unknown>) => {
    setBusy(true);
    try {
      await f();
      one.reload();
    } catch (e: any) {
      failed(e);
    } finally {
      setBusy(false);
    }
  };
  let working = !!m.work;
  let ready = !!m.taught && m.state !== 'teaching';
  let enough = m.facts >= m.fewest;
  let teach = <Act main={!ready} disabled={busy || !enough} onPress={() => act(() => post(at(id, '/teach')))}>{m.taught ? 'Teach it again' : 'Teach it'}</Act>;
  return (
    <PlacePage title={m.title} lead={m.taught ? `Taught ${date(m.taught.at / 1000)} in ${duration(m.taught.seconds)}, from ${plural(m.taught.facts, 'fact')}.`
      : m.state === 'check' ? 'Read what it will learn. Leave out what’s wrong, fix what’s nearly right, then teach it.' : undefined}
      actions={ready ? <><Act main icon="assistant" href={`/chats?with=${enc(m.endpoint)}`}>Use it in Chats</Act><Act icon="share" onPress={() => download(at(id, '/file'), `${id}.zip`)}>Download</Act></> : m.state === 'check' && !working ? teach : undefined}>
      {!working && !ready && enough && m.about && (
        <p className="fu-modelnote">{`Teaching takes about ${roughly(m.about)} on this computer. It happens here and costs nothing. You can carry on with other things, though Fusion may be slower until it’s done.`}</p>
      )}
      {m.note && !working && <p className="fu-modelnote" data-bad={m.state === 'failed' || undefined}>{m.note}</p>}
      {working && (
        <Going w={m.work}>
          <div className="fu-modelacts"><Act disabled={busy} onPress={() => act(() => post(at(id, '/stop')))}>{m.state === 'writing' ? 'Stop and use these' : 'Stop'}</Act>
            <p>You can leave this page. It carries on, and Jobs shows how far it is.</p></div>
        </Going>
      )}
      {ready && !working && <><Result m={m} /><TryIt m={m} /></>}
      <Knows m={m} locked={working} reload={one.reload} />
      {!working && <AddFact m={m} reload={one.reload} />}
      {!working && !enough && <p className="fu-modelnote">{`It needs at least ${m.fewest} facts.`}</p>}
      {!working && (
        <div className="fu-modelacts">
          {ready && teach}
          <Act onPress={() => setAsking(true)}>Delete</Act>
          {link('/models', 'All your models')}
        </div>
      )}
      <DialogContainer onDismiss={() => setAsking(false)}>
        {asking && (
          <AlertDialog title={`Delete ${m.title}?`} variant="destructive" primaryActionLabel="Delete" cancelLabel="Keep it"
            onPrimaryAction={() => del(at(id)).then(() => navigate('/models'), failed)}>
            The model and its questions are deleted. Your files stay as they are.
          </AlertDialog>
        )}
      </DialogContainer>
    </PlacePage>
  );
}
