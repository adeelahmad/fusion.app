// /noticed - Worth knowing: what your files say together that no one of them says. A trip on the day of an operation you
// promised to drive to, a passport that runs out too soon, a guest who can't eat what's planned, a bill above the price
// agreed. Every step shows its words and where they are; a wrong one is put right there; nothing is sent or done for you.
import {useState} from 'react';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {patch, post} from '../api';
import {PlayFrom} from '../components/bits';
import {ErrorNote, Loading} from '../components/Page';
import {stem} from '../format';
import {Act, CardHead, List, PlacePage, Row, State, usePicked} from '../place/parts';
import {go} from '../shell/Shell';
import {Line, LineIcon} from '../shell/icons';
import {fileHref, Notice, Place, shortDay, Step, useNoticed, when} from './model';
import '../people/catchup.css';
import './noticed.css';

const ICON: Record<string, LineIcon> = {recording: 'mic', email: 'mail', document: 'doc', picture: 'picture'};
const failed = (e: any) => ToastQueue.negative(String(e?.message || e), {timeout: 6000});

/** Said with a way back. */
function told(text: string, undo: () => Promise<unknown>, reload: () => void) {
  reload();
  ToastQueue.positive(text, {timeout: 7000, actionLabel: 'Undo', shouldCloseOnAction: true, onAction: () => void undo().then(reload, failed)});
}

async function wrong(s: Step, reload: () => void) {
  let set = (is: boolean) => (s.on === 'said'
    ? patch(`/api/catch-up/items/${s.id}`, {state: is ? 'no' : 'open'})
    : post('/api/noticed/wrong', {id: s.id, wrong: is}));
  try {
    await set(true);
    told('Fusion won’t use that again.', () => set(false), reload);
  } catch (e) {
    failed(e);
  }
}

function Where({at}: {at: Place}) {
  let href = fileHref(at);
  let who = at.by_me ? 'You' : at.by;
  let day = at.day ? shortDay(at.day) : '';
  // (the length isn't known here: the player finds it)
  return (
    <div className="fu-ntwhere">
      {at.file.startsWith('m') && at.t != null && <PlayFrom track={{id: Number(at.file.slice(1)), name: at.title, duration: null}} at={at.t} label={`where it was said, in ${stem(at.title)}`} />}
      <a className="fu-culink" href={href} onClick={e => go(e, href)}>{stem(at.title) || 'Open the file'}</a>
      <span>{[at.kind === 'email' && who ? `from ${who}` : '', day].filter(Boolean).join(', ')}</span>
    </div>
  );
}

function Chain({n, reload}: {n: Notice; reload: () => void}) {
  return (
    <ol className="fu-ntsteps" aria-label="What this rests on">
      {n.steps.map((s, i) => (
        <li key={i}>
          <span className="fu-nticon" aria-hidden><Line name={s.at ? ICON[s.at.kind] || 'doc' : 'check'} size={20} /></span>
          <div>
            <h4>{s.label}</h4>
            <p className="fu-ntquote">{s.at ? `“${s.quote}”` : s.quote}</p>
            {s.at ? <Where at={s.at} /> : <p className="fu-ntwhere">Common knowledge, not in your files</p>}
            {(s.on === 'fact' || s.on === 'said') && <button type="button" className="fu-culink" onClick={() => wrong(s, reload)} aria-label={`That’s not right: ${s.quote}`}>That’s not right</button>}
          </div>
        </li>
      ))}
    </ol>
  );
}

function Draft({n}: {n: Notice}) {
  let [text, setText] = useState(n.message || '');
  let copy = () => navigator.clipboard.writeText(text).then(() => ToastQueue.positive('Copied. Paste it wherever you talk.', {timeout: 5000}), () => ToastQueue.negative('This browser didn’t let Fusion copy. Select the words and copy them yourself.', {timeout: 7000}));
  return (
    <section className="fu-cupart">
      <h3>{n.to ? `A message to ${n.to}` : 'A message'}</h3>
      <textarea className="fu-ntdraft" rows={5} value={text} onChange={e => setText(e.target.value)} aria-label="The message, yours to change" />
      <div className="fu-detacts">
        <Act icon="clipboard" onPress={copy}>Copy</Act>
        <a className="fu-btn fu-sm" href={`mailto:?body=${encodeURIComponent(text)}`}><Line name="mail" size={18} />Open in email</a>
      </div>
      <p className="fu-cureading">Fusion sends nothing itself.</p>
    </section>
  );
}

export function NoticeCard({n, today, reload}: {n: Notice; today: string; reload: () => void}) {
  let [kept, setKept] = useState<string | null>(null);
  let say = (state: 'done' | 'no') => post('/api/noticed/said', {key: n.key, state}).then(
    () => told(state === 'done' ? 'Marked as done.' : 'Put away.', () => post('/api/noticed/said', {key: n.key, state: 'open'}), reload), failed);
  let keep = () => post<{person: string}>('/api/noticed/keep', {key: n.key}).then(r => {
    setKept(r.person);
    ToastQueue.positive(`On your list for ${r.person} in Catch up.`, {timeout: 6000});
  }, failed);
  let open = n.state === 'open';
  return (
    <div className="fu-cu fu-nt">
      <CardHead type={n.sure ? 'Worth knowing' : 'Worth checking'} title={n.title} meta={n.why}>
        {open ? <>
          {n.person && !kept && <Act icon="check" onPress={keep}>Keep it in Catch up</Act>}
          {kept && <Act icon="people" href={`/catch-up/${encodeURIComponent(kept)}`}>{`See it under ${kept}`}</Act>}
          <Act onPress={() => say('done')}>Done</Act>
          <Act onPress={() => say('no')}>Not worth knowing</Act>
        </> : <Act onPress={() => post('/api/noticed/said', {key: n.key, state: 'open'}).then(reload, failed)}>Put it back</Act>}
      </CardHead>
      {n.day && <p className="fu-ntby">{n.day <= today ? 'To settle today.' : `To settle by ${shortDay(n.day)}.`}</p>}
      <section className="fu-cupart"><h3>How Fusion knows</h3><Chain n={n} reload={reload} /></section>
      {!n.sure && <p className="fu-cuhint">This is a guess: one of the steps is only usually so.</p>}
      {n.message && open && <Draft key={n.key} n={n} />}
    </div>
  );
}

export default function NoticedPage() {
  let [away, setAway] = useState(false);
  let res = useNoticed({all: away});
  let d = res.data;
  let items = d?.items || [];
  let list = usePicked(items, n => n.key);
  let n = list.current;
  let rows = (which: Notice[]) => which.map(x => (
    <Row key={x.key} icon={x.sure ? 'bell' : 'search'} title={x.title} meta={x.why} current={list.is(x)} onPick={() => list.pick(x)}
      end={x.day ? <State tone={x.state === 'open' ? 'wait' : 'off'}>{when(x.day, d!.today).replace(/^./, c => c.toUpperCase())}</State> : undefined} />
  ));
  let open = items.filter(x => x.state === 'open');
  let put = items.filter(x => x.state !== 'open');
  return (
    <PlacePage title="Worth knowing" lead="What your recordings, email, pictures and papers say together, that no one of them says alone."
      about={n?.title} onClose={list.clear} details={n && d ? <NoticeCard key={n.key} n={n} today={d.today} reload={res.reload} /> : null}>
      <ErrorNote error={res.error} onRetry={res.reload} />
      {!d && !res.error && <Loading label="Putting your files side by side" />}
      {res.reading != null && <p className="fu-cureading" role="status">{`Reading your files${res.reading ? `, ${res.reading}` : ''}. This happens on your computer and costs nothing.`}</p>}
      {d && (open.length
        ? <List title="Now" note={open.length}>{rows(open)}</List>
        : res.reading == null && <List empty={<p>Nothing right now. When a trip falls on a day you promised to someone, a passport runs out too soon, a guest can’t eat what’s planned or a bill is more than agreed, it shows up here. Fusion looks again whenever something new arrives.</p>} />)}
      {put.length > 0 && <List title="Put away" note={put.length}>{rows(put)}</List>}
      {d && d.put_away > 0 && !away && <div><Act onPress={() => setAway(true)}>{`Show the ${d.put_away} put away`}</Act></div>}
      {d && <p className="fu-cureading">Found by rules on this computer: no AI model, nothing to pay, nothing sent. It reads English, and other recordings through their English translation. It doesn’t see everything, so don’t rely on it alone for health or travel.</p>}
    </PlacePage>
  );
}

/** On Home: the first two, and the way to the rest. Nothing when there's nothing. */
export function NoticedOnHome() {
  let res = useNoticed({most: 200});
  let items = res.data?.items || [];
  if (!items.length || !res.data) {
    return null;
  }
  return (
    <section className="fu-nthome" aria-label="Worth knowing">
      <h2>Worth knowing</h2>
      <ul>
        {items.slice(0, 3).map(n => (
          <li key={n.key}><a href="/noticed" onClick={e => go(e, '/noticed')}><b>{n.title}</b><span>{n.why}</span></a></li>
        ))}
      </ul>
      {items.length > 3 && <a className="fu-culink" href="/noticed" onClick={e => go(e, '/noticed')}>{`See all ${items.length}`}</a>}
    </section>
  );
}
