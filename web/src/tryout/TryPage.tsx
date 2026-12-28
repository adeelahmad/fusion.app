// /try - Try everything (ADR-153): one press makes an invented family's archive, in a namespace of its own, and goes
// through what Fusion does on it, a step at a time. What each step shows is Fusion's own work on this computer. A step is
// marked by the person: it works, or it doesn't, with what they saw. At the end there's one report to copy.
import {useState} from 'react';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {post} from '../api';
import {ErrorNote, Loading} from '../components/Page';
import {plural} from '../format';
import {Act, List, PlacePage, State} from '../place/parts';
import {go} from '../shell/Shell';
import {Line} from '../shell/icons';
import {AWAY, HANDS} from './hands';
import {keepStep, lastStep, mark, Mark, Marked, opens, useTry} from './model';
import {PARTS, TryStep} from './steps';
import './tryout.css';

const ALL = [...PARTS, HANDS, AWAY];
const STEPS = ALL.flatMap(p => p.steps);
const SAID: Record<Exclude<Mark, ''>, {word: string; tone: 'good' | 'bad' | 'off'}> = {
  works: {word: 'Works', tone: 'good'}, broken: {word: 'Doesn’t work', tone: 'bad'}, skipped: {word: 'Skipped', tone: 'off'}
};
const failed = (e: any) => ToastQueue.negative(String(e?.message || e), {timeout: 9000});
const errorOf = (e: any): Error => (e instanceof Error ? e : new Error(String(e)));

/** Makes the family if it isn't there, and opens it. The app starts again on it. */
export async function startTrying(again = false) {
  let r = await post<{id: string; restarting: boolean}>('/api/try', {again});
  if (again) {
    keepStep('');
  }
  if (r.restarting) {
    await opens(r.id, '/try');
  } else {
    window.location.assign('/try');
  }
}

function Step({s, n, m, open, onOpen, onMarked}: {s: TryStep; n: number; m?: Marked; open: boolean; onOpen: () => void; onMarked: () => void}) {
  let [note, setNote] = useState(m?.note || '');
  let [saw, setSaw] = useState(m?.mark === 'broken');
  let say = (how: Mark, then = true) => mark(s.id, how, how === 'broken' ? note : '').then(() => then && onMarked(), failed);
  let said = m?.mark ? SAID[m.mark] : null;
  return (
    <li className="fu-trystep" data-open={open || undefined} id={`step-${s.id}`}>
      <h3>
        <button type="button" aria-expanded={open} onClick={onOpen}>
          <span className="fu-trynum" data-mark={m?.mark || undefined} aria-hidden>{m?.mark === 'works' ? <Line name="check" size={18} /> : n}</span>
          <b>{s.title}</b>
          {said ? <State tone={said.tone}>{said.word}</State> : s.minutes ? <em>{`${s.minutes} min`}</em> : null}
        </button>
      </h3>
      {open && (
        <div className="fu-trybody">
          <p>{s.why}</p>
          {s.needs && <p className="fu-tryneeds">{`Needs ${s.needs}.`}</p>}
          <ol>{s.todo.map((t, i) => <li key={i}>{t}</li>)}</ol>
          {s.live?.()}
          {s.href && <div><a className="fu-btn fu-trybig" href={s.href} onClick={e => {
            keepStep(s.id);
            go(e, s.href!);
          }}>{s.open || 'Open it'}</a></div>}
          <p className="fu-trysee"><b>You should see</b>{s.see}</p>
          <div className="fu-trymarks" role="group" aria-label={`How it went: ${s.title}`}>
            <Act icon="check" onPress={() => say('works')}>Works</Act>
            <Act icon="close" onPress={() => {
              setSaw(true);
              void say('broken', false);
            }}>Doesn’t work</Act>
            {m?.mark ? <Act onPress={() => {
              setSaw(false);
              void say('', false);
            }}>Take that back</Act> : <Act onPress={() => say('skipped')}>Skip</Act>}
          </div>
          {saw && (
            <div className="fu-trysaw">
              <label htmlFor={`saw-${s.id}`}>What did you see instead?</label>
              <textarea id={`saw-${s.id}`} rows={3} value={note} onChange={e => setNote(e.target.value)} onBlur={() => m?.mark === 'broken' && note !== m.note && void say('broken', false)} />
              <Act onPress={() => say('broken')}>Save and go on</Act>
            </div>
          )}
        </div>
      )}
    </li>
  );
}

/** What was tried, as text to paste. */
function report(marks: Record<string, Marked>) {
  let of = (k: Mark) => STEPS.filter(s => marks[s.id]?.mark === k);
  let line = (s: TryStep) => `- ${s.title}${marks[s.id]?.note ? `: ${marks[s.id].note}` : ''}`;
  let part = (title: string, list: TryStep[]) => (list.length ? [`${title} (${list.length})`, ...list.map(line), ''] : []);
  return [`Fusion, Try everything, ${new Date().toLocaleDateString('en-GB', {day: 'numeric', month: 'long', year: 'numeric'})}`, '',
    ...part('Doesn’t work', of('broken')), ...part('Works', of('works')), ...part('Skipped', of('skipped')),
    ...part('Not tried', STEPS.filter(s => !marks[s.id]?.mark))].join('\n').trim();
}

function Intro({exists}: {exists: boolean}) {
  let [busy, setBusy] = useState(false);
  let start = () => {
    setBusy(true);
    startTrying().catch(failed).finally(() => setBusy(false));
  };
  return (
    <section className="fu-tryintro">
      <p>Meet the Hartleys: a son’s birthday, a grandmother’s operation, a roof to mend and a trip to Lisbon, spread over calls, email, photos and papers. Fusion puts it together, on this computer, with its own free models. You need no account and no key.</p>
      <ul>
        <li><Line name="check" size={20} /><span>Everyone in it is invented, and it has a namespace of its own. Your files aren’t read, moved or mixed in, and one press deletes it all.</span></li>
        <li><Line name="check" size={20} /><span>What you see is real work. Three recordings were read when Fusion was made; the rest is read here, while you watch. Nothing is a prepared answer.</span></li>
        <li><Line name="check" size={20} /><span>While it’s open, your own new files wait. They’re read when you go back.</span></li>
        <li><Line name="check" size={20} /><span>The first time, Fusion downloads the models it needs. After that it works offline.</span></li>
      </ul>
      <div><button type="button" className="fu-btn fu-on fu-trybig" disabled={busy} onClick={start}>{busy ? 'Opening…' : exists ? 'Go on where you were' : 'Start'}</button></div>
      <p className="fu-cureading">{`${STEPS.length} steps, about ${Math.round(PARTS.flatMap(p => p.steps).reduce((a, s) => a + (s.minutes || 0), 0) / 5) * 5} minutes for the family. Skip what you like, and come back when you like.`}</p>
    </section>
  );
}

export default function TryPage() {
  let t = useTry();
  let marks = t.data?.marks || {};
  let next = (after = '') => {
    let from = STEPS.findIndex(s => s.id === after) + 1;
    return [...STEPS.slice(from), ...STEPS.slice(0, from)].find(s => !marks[s.id]?.mark && s.id !== after)?.id || '';
  };
  let [picked, setPicked] = useState<string | null>(() => lastStep() || null);
  let [asking, setAsking] = useState(false);
  let [error, setError] = useState<Error | null>(null);
  if (!t.data) {
    return <PlacePage title="Try everything"><Loading label="Looking for the session" /></PlacePage>;
  }
  if (!t.data.open) {
    return <PlacePage title="Try everything" lead="Everything Fusion does, step by step, on an invented family’s files."><Intro exists={t.data.exists} /></PlacePage>;
  }
  let at = picked === null ? next() : picked;
  let show = (id: string) => {
    keepStep(id);
    setPicked(id);
    // (once it's drawn)
    setTimeout(() => document.getElementById(`step-${id}`)?.scrollIntoView({block: 'nearest', behavior: 'smooth'}), 60);
  };
  let done = STEPS.filter(s => marks[s.id]?.mark).length;
  let broken = STEPS.filter(s => marks[s.id]?.mark === 'broken').length;
  let leave = (del: boolean) => post<{id: string}>('/api/try/leave', {delete: del}).then(r => {
    keepStep('');
    return opens(r.id, '/');
  }).catch(e => setError(errorOf(e)));
  let copy = () => navigator.clipboard.writeText(report(marks)).then(() => ToastQueue.positive('Copied. Paste it wherever you want to send it.', {timeout: 5000}), () => ToastQueue.negative('This browser didn’t let Fusion copy.', {timeout: 6000}));
  let n = 0;
  return (
    <PlacePage title="Try everything" lead="You’re with the Hartleys, an invented family. Everything here is read on this computer."
      actions={<button type="button" className="fu-btn" onClick={copy} disabled={!done}><Line name="clipboard" size={18} />Copy the report</button>}>
      <ErrorNote error={error as any} />
      <div className="fu-tryfar" role="status">
        <progress max={STEPS.length} value={done} aria-label="Steps done" />
        <span>{done === STEPS.length ? `All done${broken ? `: ${plural(broken, 'thing')} to fix` : ', and everything works'}.` : `${done} of ${STEPS.length} steps${broken ? `, ${broken} not working` : ''}`}</span>
      </div>
      {ALL.map(p => (
        <section key={p.id} className="fu-trypart">
          <h2>{p.title}</h2>
          <p>{p.about}</p>
          <ol className="fu-trysteps">
            {p.steps.map(s => {
              n += 1;
              return <Step key={s.id} s={s} n={n} m={marks[s.id]} open={at === s.id} onOpen={() => (at === s.id ? setPicked('') : show(s.id))} onMarked={() => show(next(s.id))} />;
            })}
          </ol>
        </section>
      ))}
      <List title="When you’re done" empty={
        asking ? (
          <div className="fu-trymarks">
            <p>Delete the Hartleys, or keep them for later? Your own files are as you left them.</p>
            <Act onPress={() => leave(true)}>Delete and go back</Act>
            <Act onPress={() => leave(false)}>Keep and go back</Act>
            <Act onPress={() => setAsking(false)}>Stay</Act>
          </div>
        ) : (
          <div className="fu-trymarks">
            <Act icon="home" onPress={() => setAsking(true)}>Go back to my own files</Act>
            <Act onPress={() => startTrying(true).catch(failed)}>Start again from the beginning</Act>
          </div>
        )} />
    </PlacePage>
  );
}
