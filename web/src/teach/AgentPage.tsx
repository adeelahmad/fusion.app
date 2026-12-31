// /train-agent - Train your own agent (ADR-216): press Record, do a task in your apps, press Stop, check the steps,
// save it. Fusion does it again when you ask, asks before anything that matters, and a small model on this computer
// learns from what you showed it and put right.
import {FormEvent, ReactNode, useEffect, useId, useState} from 'react';
import {AlertDialog} from '@react-spectrum/s2/AlertDialog';
import {DialogContainer} from '@react-spectrum/s2/Dialog';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {del, get, patch, post, useApi} from '../api';
import {ErrorNote, Loading} from '../components/Page';
import {date, plural} from '../format';
import {LoginPicker} from '../logins/LoginPicker';
import {type Ask, type Manager, Waiting} from '../logins/Waiting';
import {type Loop, STATE} from '../pages/LearningPage';
import {Act, List, PlacePage, Row, State} from '../place/parts';
import {navigate, useLocation} from '../router';
import {go} from '../shell/Shell';
import './teach.css';
import './models.css';
import './agent.css';

interface Target {app: string; window: string; role: string; name: string; inside?: string[]; nth?: number}
type Step =
  | {do: 'open'; app: string}
  | {do: 'press'; on: Target; button?: 'right'; times?: number}
  | {do: 'type'; on?: Target; text: string; secret?: boolean; from?: string}
  | {do: 'keys'; keys: string}
  | {do: 'menu'; path: string[]}
  | {do: 'scroll'; on?: Target; way: 'up' | 'down'}
  | {do: 'wait'; seconds: number};
interface Line {n: number; step: Step; said?: string; problem?: string | null; turned?: boolean | null}
interface Recording {state: 'off' | 'on' | 'check'; goal?: string; seconds?: number; said?: string[]; note?: string; tried?: boolean; lines?: Line[]}
interface Run {
  state: 'off' | 'doing' | 'asking' | 'missing' | 'secret' | 'login' | 'done' | 'unsure' | 'failed' | 'stopped'; id?: string; title?: string; steps?: string[];
  at?: number; done?: number; of?: number; said?: string; question?: string; why?: string; app?: string; window?: string;
  there?: Target[]; guess?: number | null; tried?: boolean; answer?: string;
}
interface Task {id: string; title: string; goal: string; steps: number; blanks: string[]; problems: number; learn: boolean; runs: number; ran_at: number; ran: string}
interface Whole extends Task {lines: Line[]; last: Record<string, string>}
interface Agent extends Loop {lessons: {all: number; corrected: number}; base_score?: number | null}
interface View {routines: Task[]; cannot: string | null; here: boolean; recording: Recording; run: Run; agent: Agent | null}

const at = (id: string, more = '') => `/api/routines/${encodeURIComponent(id)}${more}`;
const failed = (e: any) => ToastQueue.negative(e.message);
const link = (href: string, text: ReactNode) => <a className="fu-link" href={href} onClick={e => go(e, href)}>{text}</a>;
const called = (t?: Target) => (t?.name ? `“${t.name}”` : 'something without a name');

/** A step in words, as Fusion says it. */
function words(s: Step): string {
  switch (s.do) {
    case 'open': return `Open ${s.app}`;
    case 'press': return `${s.button === 'right' ? 'Right-click' : (s.times || 1) > 1 ? 'Double-click' : 'Press'} ${called(s.on)}`;
    case 'type': return s.from ? 'Sign in from your password manager' : s.secret ? 'Let you type a password' : `Type “${s.text}”${s.on ? ` in ${called(s.on)}` : ''}`;
    case 'keys': return `Press the keys ${s.keys}`;
    case 'menu': return `Choose ${s.path.join(' › ')}`;
    case 'scroll': return `Scroll ${s.way}`;
    case 'wait': return `Wait ${plural(s.seconds, 'second')}`;
  }
}
const blanks = (text: string) => [...text.matchAll(/\{\{\s*([^{}]+?)\s*\}\}/g)].map(m => m[1]);

// ------------------------------------------------------------------------------------------ its steps

function EditStep({l, onSave, onClose}: {l: Line; onSave: (s: Step) => void; onClose: () => void}) {
  let id = useId();
  let s = l.step;
  let named = (s.do === 'press' || s.do === 'type' || s.do === 'scroll') && s.on ? s.on : null;
  let [name, setName] = useState(named?.name || '');
  let [text, setText] = useState(s.do === 'type' ? s.text : s.do === 'keys' ? s.keys : s.do === 'open' ? s.app : s.do === 'menu' ? s.path.join(' > ') : '');
  let [again, setAgain] = useState('');
  let label = {type: 'What it types', keys: 'The keys', open: 'The app', menu: 'The menu, then the item', press: '', scroll: '', wait: ''}[s.do];
  let writes = label && !(s.do === 'type' && (s.secret || s.from));
  let secret = s.do === 'type' && s.secret ? s : null;
  let code = /code|one-time|otp|pin/i.test(named?.name || '');
  let save = (e: FormEvent) => {
    e.preventDefault();
    let on = named ? {...named, name: name.trim()} : undefined;
    let said = again.trim() ? `{{${again.trim()}}}` : text;
    onSave(s.do === 'type' ? {...s, ...(on && {on}), text: writes ? said : s.text} : s.do === 'press' ? {...s, on: on!} : s.do === 'scroll' ? {...s, ...(on && {on})}
      : s.do === 'keys' ? {...s, keys: text.trim()} : s.do === 'open' ? {...s, app: text.trim()} : s.do === 'menu' ? {...s, path: text.split('>').map(x => x.trim()).filter(Boolean)} : s);
  };
  return (
    <>
    {secret?.from ? <div className="fu-modelacts"><p>A login from your password manager is used here.</p><Act onPress={() => onSave({...secret!, from: undefined})}>I’ll type it myself</Act></div>
      : secret && secret.on && <LoginPicker what={code ? 'code' : 'password'} onPick={from => onSave({...secret!, from})} />}
    <form className="fu-factedit" onSubmit={save}>
      {named && <><label htmlFor={`${id}-n`}>What it’s called on the screen</label><input id={`${id}-n`} value={name} onChange={e => setName(e.target.value)} autoComplete="off" /></>}
      {writes && <><label htmlFor={`${id}-t`}>{label}</label><textarea id={`${id}-t`} rows={s.do === 'type' ? 3 : 1} value={text} onChange={e => setText(e.target.value)} disabled={!!again.trim()} /></>}
      {s.do === 'type' && writes && <><label htmlFor={`${id}-b`}>If it changes each time, give it a name</label><input id={`${id}-b`} value={again} maxLength={40} onChange={e => setAgain(e.target.value.replace(/[^\p{L}\p{N} _-]/gu, ''))} placeholder="to" autoComplete="off" /></>}
      <div className="fu-modelacts"><button type="submit" className="fu-btn fu-on">Done</button><Act onPress={onClose}>Cancel</Act></div>
    </form>
    </>
  );
}

function Steps({lines, onChange, now}: {lines: Line[]; onChange?: (l: Line[], filled?: Record<string, string>) => void; now?: number}) {
  let [open, setOpen] = useState<number | null>(null);
  return (
    <ol className="fu-agentsteps">
      {lines.map((l, i) => {
        let bad = (l.step.do === 'press' || l.step.do === 'type') && l.step.on && !l.step.on.name.trim();
        return (
          <li key={l.n} data-now={now === i || undefined} data-done={now !== undefined && i < now || undefined}>
            {open === l.n && onChange ? (
              <EditStep l={l} onClose={() => setOpen(null)} onSave={s => {
                let was = l.step.do === 'type' ? l.step.text : '';
                let blank = s.do === 'type' && /^\{\{[^{}]+\}\}$/.test(s.text) && was !== s.text && !blanks(was).length ? blanks(s.text)[0] : '';
                setOpen(null);
                onChange(lines.map(x => (x.n === l.n ? {n: l.n, step: s} : x)), blank ? {[blank]: was} : undefined);
              }} />
            ) : (
              <div className="fu-steprow">
                <div><p>{words(l.step)}</p>{(bad || l.problem) && <p className="fu-modelnote" data-bad>{l.problem || 'Fusion couldn’t tell what this is called. Give it a name, or remove it.'}</p>}</div>
                {onChange && (
                  <div className="fu-modelacts">
                    {l.step.do === 'type' && l.step.secret && l.step.on && !l.step.from && <Act label={`Use a saved login for step ${i + 1}`} onPress={() => setOpen(l.n)}>Use a saved login</Act>}
                    {l.step.do !== 'wait' && <Act label={`Edit step ${i + 1}`} onPress={() => setOpen(l.n)}>Edit</Act>}
                    <Act label={`Remove step ${i + 1}`} onPress={() => onChange(lines.filter(x => x.n !== l.n))}>Remove</Act>
                  </div>
                )}
              </div>
            )}
          </li>
        );
      })}
    </ol>
  );
}

// ------------------------------------------------------------------------------------------ showing it a task

function Show({view, reload}: {view: View; reload: () => void}) {
  let id = useId();
  let [goal, setGoal] = useState('');
  let [busy, setBusy] = useState(false);
  let start = async (path: string) => {
    setBusy(true);
    try {
      await post(path, {goal: goal.trim()});
      setGoal('');
      reload();
    } catch (e: any) {
      failed(e);
    } finally {
      setBusy(false);
    }
  };
  let blocked = view.cannot || (view.here ? '' : 'Recording is started at the computer itself.');
  return (
    <section className="fu-judge fu-showit" aria-labelledby={`${id}-h`}>
      <header><h2 id={`${id}-h`}>Show it a task</h2></header>
      <form onSubmit={e => {
        e.preventDefault();
        start('/api/routines/record');
      }}>
        <label htmlFor={`${id}-g`}>What are you going to do?</label>
        <input id={`${id}-g`} value={goal} onChange={e => setGoal(e.target.value)} placeholder="Email the weekly report to Emma" autoComplete="off" />
        <div className="fu-modelacts">
          <button type="submit" className="fu-btn fu-on" disabled={busy || !!blocked}><i className="fu-recdot" aria-hidden />Record</button>
          <Act disabled={busy || !!view.cannot || !goal.trim()} onPress={() => start('/api/routines/try')}>Let it try by itself</Act>
        </div>
      </form>
      <p>{blocked || 'Press Record, do the task in your apps, then press Stop. Fusion records what you press and type only in between, never a password, and nothing is kept until you’ve seen the steps.'}</p>
    </section>
  );
}

function Listening({r, reload}: {r: Recording; reload: () => void}) {
  let s = r.seconds || 0;
  let said = r.said || [];
  return (
    <section className="fu-judge fu-showit" data-on aria-label="Recording">
      <header><h2><i className="fu-recdot" aria-hidden />{`Recording what you press and type, ${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`}</h2></header>
      <p>Do the task in your apps now. Stop here, or choose Stop Recording in the menu bar.</p>
      <div className="fu-modelacts">
        <button type="button" className="fu-btn fu-on" onClick={() => post('/api/routines/record/stop').then(reload, failed)}>Stop</button>
        <Act onPress={() => del('/api/routines/record').then(reload, failed)}>Throw it away</Act>
      </div>
      {said.length > 0 && <ol className="fu-agentsteps" aria-label="Steps so far" aria-live="polite">{said.slice(-6).map((x, i) => <li key={`${said.length - Math.min(6, said.length) + i}`} value={said.length - Math.min(6, said.length) + i + 1}><p>{x}</p></li>)}</ol>}
    </section>
  );
}

function Check({r, reload}: {r: Recording; reload: () => void}) {
  let id = useId();
  let [title, setTitle] = useState(r.goal || '');
  let [lines, setLines] = useState(r.lines || []);
  let [last, setLast] = useState<Record<string, string>>({});
  let [learn, setLearn] = useState(true);
  let [busy, setBusy] = useState(false);
  let save = async (canvas: boolean) => {
    setBusy(true);
    try {
      let t = await post<Whole>('/api/routines', {title: title.trim(), goal: r.goal || title.trim(), learn, last, steps: lines.map(({n, step, turned}) => ({n, step, turned}))});
      if (canvas) {
        let {flow} = await post<{flow: string}>(at(t.id, '/workflow'), {each: true});
        navigate(`/workflows/${encodeURIComponent(flow)}/edit`);
        return;
      }
      ToastQueue.positive(`Saved. Press Do it on ${t.title} to have it done again.`, {timeout: 6000});
      reload();
    } catch (e: any) {
      failed(e);
    } finally {
      setBusy(false);
    }
  };
  if (!lines.length && !(r.lines || []).length) {
    return (
      <section className="fu-judge fu-showit" aria-label="Nothing was recorded">
        <header><h2>Nothing was recorded</h2></header>
        <p>{r.note || 'Fusion heard no presses or keys in another app. Check that Fusion is on in System Settings › Privacy & Security › Accessibility, then record again.'}</p>
        <div className="fu-modelacts"><Act main onPress={() => del('/api/routines/record').then(reload, failed)}>OK</Act></div>
      </section>
    );
  }
  return (
    <section className="fu-judge fu-showit" aria-labelledby={`${id}-h`}>
      <header><h2 id={`${id}-h`}>{r.tried ? 'What it did. Is that right?' : 'Is this what you did?'}</h2></header>
      {r.note && <p className="fu-modelnote">{r.note}</p>}
      <Steps lines={lines} onChange={(l, filled) => {
        setLines(l);
        if (filled) setLast({...last, ...filled});
      }} />
      <form onSubmit={e => {
        e.preventDefault();
        save(false);
      }}>
        <label htmlFor={`${id}-t`}>Name</label>
        <input id={`${id}-t`} value={title} onChange={e => setTitle(e.target.value)} placeholder="Weekly report" autoComplete="off" maxLength={120} />
        <label className="fu-learnit"><input type="checkbox" checked={learn} onChange={e => setLearn(e.target.checked)} />
          <span>Let my agent learn from it<i>Keeps the words that were on the screen at each step, on this computer only. Passwords aren’t in them.</i></span></label>
        <div className="fu-modelacts">
          <button type="submit" className="fu-btn fu-on" disabled={busy || !title.trim() || !lines.length}>Save</button>
          <Act disabled={busy || !title.trim() || !lines.length} onPress={() => save(true)}>Save and open on the canvas</Act>
          <Act disabled={busy} onPress={() => del('/api/routines/record').then(reload, failed)}>Throw it away</Act>
        </div>
      </form>
    </section>
  );
}

// ------------------------------------------------------------------------------------------ while it's done

interface Logins {asks: Ask[]; managers: Manager[]}

/** The password manager's question, answered here. */
function Signing() {
  let {data, error, setData, reload} = useApi<Logins>('/api/logins/state');
  useEffect(() => {
    let t = setInterval(reload, 1500);
    return () => clearInterval(t);
  }, [reload]);
  if (error) {
    return <p>If it asks for your password manager, answer at the computer itself.</p>;
  }
  if (!data?.asks.length) {
    return <p>Fusion types the login where it belongs. It never keeps or shows the password.</p>;
  }
  return <Waiting<Logins> asks={data.asks} managers={data.managers} onDone={setData} onFail={reload} />;
}

const KIND: Record<string, string> = {button: 'button', field: 'field', row: 'row', link: 'link', checkbox: 'checkbox', switch: 'switch', tab: 'tab', menu: 'menu', radio: 'choice'};

function Doing({r, reload}: {r: Run; reload: () => void}) {
  let [which, setWhich] = useState<number | null>(r.guess ?? null);
  let [busy, setBusy] = useState(false);
  useEffect(() => setWhich(r.guess ?? null), [r.state, r.at, r.guess]);
  let say = async (b: object) => {
    setBusy(true);
    await post('/api/routines/run/answer', b).then(reload, failed);
    setBusy(false);
  };
  let over = ['done', 'unsure', 'failed', 'stopped'].includes(r.state);
  let head = r.state === 'done' ? `Done: ${r.title}` : r.state === 'unsure' ? `Not sure it’s done: ${r.title}` : r.state === 'failed' ? `It couldn’t finish: ${r.title}` : r.state === 'stopped' ? `Stopped: ${r.title}`
    : r.state === 'asking' ? r.question || 'Go on?' : r.state === 'missing' ? 'Which one is it?' : r.state === 'secret' ? 'Your turn: type the password' : r.state === 'login' ? 'Signing in' : `Doing: ${r.title}`;
  return (
    <section className="fu-judge fu-showit" aria-label="What it’s doing">
      <header><h2 aria-live="polite">{head}</h2></header>
      {r.answer && <p className="fu-agentsaid">{r.answer}</p>}
      {(r.state === 'failed' || r.state === 'unsure') && <p className="fu-modelnote" data-bad>{r.why}</p>}
      {r.state === 'secret' && <p>Fusion doesn’t see or keep it. Type it in {r.app || 'the app'}, then press the button here.</p>}
      {r.state === 'login' && <Signing />}
      {r.state === 'missing' && (
        <>
          <p>{`${r.said || 'The next step'}: that isn’t in ${r.app}${r.window ? `, ${r.window}` : ''} now. Pick what it should use instead, and it remembers.`}</p>
          <fieldset className="fu-which"><legend className="fu-sr-only">What’s there</legend>
            {(r.there || []).map((t, i) => (
              <label key={i}><input type="radio" name="which" checked={which === i} onChange={() => setWhich(i)} /><span>{t.name}<i>{[KIND[t.role] || t.role, ...(t.inside || []).slice(-1)].join(' in ')}{i === r.guess ? ', most likely' : ''}</i></span></label>
            ))}
          </fieldset>
        </>
      )}
      <div className="fu-modelacts">
        {r.state === 'asking' && <><Act main disabled={busy} onPress={() => say({answer: 'yes'})}>Yes, go on</Act><Act disabled={busy} onPress={() => say({answer: 'no'})}>No, stop</Act></>}
        {r.state === 'missing' && <><Act main disabled={busy || which == null} onPress={() => say({this: which})}>Use this one</Act><Act disabled={busy} onPress={() => say({answer: 'mine'})}>I’ve done this step</Act><Act disabled={busy} onPress={() => say({answer: 'skip'})}>Leave it out this time</Act></>}
        {r.state === 'secret' && <Act main disabled={busy} onPress={() => say({answer: 'mine'})}>I’ve typed it</Act>}
        {over ? <Act onPress={() => del('/api/routines/run').then(reload, failed)}>OK</Act> : r.state !== 'asking' && <Act onPress={() => post('/api/routines/run/stop').then(reload, failed)}>Stop</Act>}
      </div>
      {r.state !== 'done' && !!r.steps?.length && (
        <ol className="fu-agentsteps">{r.steps.map((s, i) => <li key={i} data-now={!over && i === r.at || undefined} data-done={i < (r.done || 0) || undefined}><p>{s}{i < (r.done || 0) && <span className="fu-sr-only"> (done)</span>}</p></li>)}</ol>
      )}
      {r.tried && !over && r.said && <p>{`Now: ${r.said}`}</p>}
    </section>
  );
}

// ------------------------------------------------------------------------------------------ the tasks

function OneTask({t, busy, reload, start}: {t: Task; busy: boolean; reload: () => void; start?: boolean}) {
  let id = useId();
  let [open, setOpen] = useState<'' | 'steps' | 'fill'>(start ? 'steps' : '');
  let [whole, setWhole] = useState<Whole | null>(null);
  let [with_, setWith] = useState<Record<string, string>>({});
  let [sure, setSure] = useState(false);
  let load = () => get<Whole>(at(t.id)).then(w => {
    setWhole(w);
    setWith(x => ({...w.last, ...x}));
  }, failed);
  useEffect(() => {
    if (open) load();
  }, [open, t.steps]);
  let run = (w: Record<string, string>) => post(at(t.id, '/run'), {with: w}).then(() => {
    setOpen('');
    reload();
  }, failed);
  let change = (b: object) => patch<Whole>(at(t.id), b).then(w => {
    setWhole(w);
    reload();
  }, failed);
  let ended = t.ran === 'done' ? 'went through' : t.ran === 'unsure' ? 'may not have worked' : t.ran === 'failed' ? 'couldn’t finish' : 'was stopped';
  return (
    <Row icon="automate" title={t.title} end={
      <Act main={!open} disabled={busy || t.problems > 0} label={`Do it: ${t.title}`} onPress={() => (t.blanks.length ? setOpen(open === 'fill' ? '' : 'fill') : run({}))}>Do it</Act>
    } meta={[plural(t.steps, 'step'), t.problems ? `${plural(t.problems, 'step')} to put right first` : t.runs ? `Done ${plural(t.runs, 'time')}, the last one ${ended} ${date(t.ran_at / 1000)}` : 'Not done by Fusion yet'].join('. ')}>
      {open === 'fill' && whole && (
        <form className="fu-factedit" onSubmit={e => {
          e.preventDefault();
          run(with_);
        }}>
          {whole.blanks.map((b, i) => <div key={b}><label htmlFor={`${id}-${i}`}>{b}</label><input id={`${id}-${i}`} autoFocus={!i} value={with_[b] || ''} onChange={e => setWith({...with_, [b]: e.target.value})} autoComplete="off" /></div>)}
          <div className="fu-modelacts"><button type="submit" className="fu-btn fu-on" disabled={busy}>Do it</button><Act onPress={() => setOpen('')}>Cancel</Act></div>
        </form>
      )}
      <button type="button" className="fu-link" aria-expanded={open === 'steps'} aria-label={`Steps of ${t.title}`} onClick={() => setOpen(open === 'steps' ? '' : 'steps')}>{open === 'steps' ? 'Close' : 'Steps and more'}</button>
      {open === 'steps' && whole && (
        <div className="fu-taskopen">
          <Steps lines={whole.lines} onChange={(l, filled) => change({steps: l.map(({n, step, turned}) => ({n, step, turned})), ...(filled && {last: filled})})} />
          <div className="fu-modelacts">
            <Act onPress={() => post<{flow: string}>(at(t.id, '/workflow'), {each: true}).then(r => navigate(`/workflows/${encodeURIComponent(r.flow)}/edit`), failed)}>Open on the canvas</Act>
            <Act label={`Delete ${t.title}`} onPress={() => setSure(true)}>Delete</Act>
          </div>
        </div>
      )}
      <DialogContainer onDismiss={() => setSure(false)}>
        {sure && (
          <AlertDialog title={`Delete ${t.title}?`} variant="destructive" primaryActionLabel="Delete" cancelLabel="Keep it"
            onPrimaryAction={() => del(at(t.id)).then(reload, failed)}>
            Its steps go, and so does what your agent would learn from it. A workflow you made from it stays, and can’t do the task as one block any more.
          </AlertDialog>
        )}
      </DialogContainer>
    </Row>
  );
}

// ------------------------------------------------------------------------------------------ the agent

const share = (x: number) => `${Math.round(x * 100)}%`;

function Learned({a, reload}: {a: Agent; reload: () => void}) {
  let [busy, setBusy] = useState(false);
  let [sure, setSure] = useState(false);
  let r = a.last;
  let going = r?.state === 'training' || r?.state === 'running';
  useEffect(() => {
    if (going) {
      let t = setInterval(reload, 5000);
      return () => clearInterval(t);
    }
  }, [going]);
  let act = async (path: string) => {
    setBusy(true);
    await post(path).then(reload, failed);
    setBusy(false);
  };
  let before = r?.base_score ?? null;
  let after = r?.candidate_score ?? null;
  return (
    <section className="fu-judge fu-modelresult fu-showit" aria-label="Your agent">
      <header><h2>{going ? 'Your agent is learning' : a.waiting != null ? 'Your agent got better. Use it?' : a.in_use ? 'Your agent is taught' : 'Your agent hasn’t been taught yet'}</h2></header>
      <p>{a.lessons.all ? `It has ${plural(a.lessons.all, 'step')} to learn from${a.lessons.corrected ? `, ${a.lessons.corrected} you put right` : ''}. ` : 'It learns from the tasks you show it. '}It practises on an invented computer too. Teaching happens on this computer and takes a few hours. Pausing Fusion stops it, and it carries on from there.</p>
      {before != null && after != null && (
        <div className="fu-gauges" role="group" aria-label="Right next steps, on tasks it never saw">
          <div className="fu-gauge"><em>Before</em><span aria-hidden><i style={{width: share(before)}} /></span><b>{share(before)}</b></div>
          <div className="fu-gauge" data-main><em>After</em><span aria-hidden><i style={{width: share(after)}} /></span><b>{share(after)}</b></div>
          <p>Right next steps, on tasks it never saw.</p>
        </div>
      )}
      {r && <p role="status">{`${STATE[r.state] ?? r.state}${r.note ? `: ${r.note}` : ''}`}</p>}
      <div className="fu-modelacts">
        {a.waiting != null && <><Act main disabled={busy} onPress={() => act(`/api/learning/runs/${a.waiting}/switch`)}>Use it</Act><Act disabled={busy} onPress={() => act(`/api/learning/runs/${a.waiting}/keep`)}>Keep what’s in use</Act></>}
        {!going && a.waiting == null && <Act main={!a.in_use} disabled={busy} onPress={() => act('/api/learning/agent/run')}>Teach it now</Act>}
        {a.can_roll_back && <Act disabled={busy} onPress={() => act('/api/learning/agent/rollback')}>Go back to the one before</Act>}
        {a.lessons.all > 0 && <Act disabled={busy || going} onPress={() => setSure(true)}>Forget what it saw</Act>}
        {a.lessons.all > 0 && link(`/datasets/${a.dataset}`, 'See what it learns from')}
        {link('/learning', 'When it learns')}
      </div>
      <DialogContainer onDismiss={() => setSure(false)}>
        {sure && (
          <AlertDialog title="Forget what it saw?" variant="destructive" primaryActionLabel="Forget it" cancelLabel="Keep it"
            onPrimaryAction={() => del('/api/routines/lessons').then(reload, failed)}>
            Every screen and step it would learn from is deleted. Your tasks stay, and so does what it was taught before.
          </AlertDialog>
        )}
      </DialogContainer>
    </section>
  );
}

export default function AgentPage() {
  let view = useApi<View>('/api/routines');
  let {params} = useLocation();
  let [now, setNow] = useState<{recording: Recording; run: Run} | null>(null);
  let d = view.data;
  let recording = now?.recording ?? d?.recording;
  let run = now?.run ?? d?.run;
  let busy = !!run && !['off', 'done', 'unsure', 'failed', 'stopped'].includes(run.state);
  let quick = recording?.state === 'on' || busy;
  let look = async () => {
    let [r, p] = await Promise.all([get<Recording>('/api/routines/record'), get<Run>('/api/routines/run')]);
    setNow({recording: r, run: p});
    return {r, p};
  };
  let reload = () => {
    look().catch(() => {});
    view.reload();
  };
  useEffect(() => {
    let was = `${recording?.state} ${run?.state}`;
    let t = setInterval(() => look().then(({r, p}) => `${r.state} ${p.state}` !== was && view.reload(), () => {}), quick ? 1000 : 5000);
    return () => clearInterval(t);
  }, [quick, recording?.state, run?.state]);
  return (
    <PlacePage title="Train your own agent" lead="Show Fusion a task once and it does it again: in your apps, step by step, asking before anything that matters. A small AI model on this computer learns from what you show it.">
      <ErrorNote error={view.error} onRetry={view.reload} />
      {!d && !view.error && <Loading />}
      {d && recording && run && (
        <>
          {run.state !== 'off' && <Doing r={run} reload={reload} />}
          {recording.state === 'on' ? <Listening r={recording} reload={reload} />
            : recording.state === 'check' ? <Check r={recording} reload={reload} />
            : !busy && <Show view={d} reload={reload} />}
          <List title="Tasks it knows" note={d.routines.length || undefined} empty={!d.routines.length ? <p>None yet. Record the first one above.</p> : undefined}>
            {d.routines.map(t => <OneTask key={t.id} t={t} busy={busy || recording!.state === 'on' || !!d!.cannot} reload={reload} start={params.get('task') === t.id} />)}
          </List>
          {d.agent && <Learned a={d.agent} reload={reload} />}
          {d.routines.some(t => t.problems > 0) && <p className="fu-modelnote"><State tone="wait">To put right</State> A step without a name can’t be done again. Open the task, and name it or remove it.</p>}
        </>
      )}
    </PlacePage>
  );
}
