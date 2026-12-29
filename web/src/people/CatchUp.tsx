// /catch-up - Catch up: before you see or call someone, what you said you'd do for them, what they said they'd do for
// you, and what to ask about, each with the words and the moment to play. Found by rules on this computer (ADR-144):
// no AI model, nothing to pay, nothing sent to anyone. The owner ticks things off; Fusion never does.
import {ReactNode, useEffect, useRef, useState} from 'react';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {del, patch, post, put, useApi} from '../api';
import {MentionArea} from '../mention/MentionArea';
import {Said} from '../mention/Said';
import {PlayFrom} from '../components/bits';
import {ErrorNote, Loading} from '../components/Page';
import {ago, date, duration, plural, stem} from '../format';
import {followJob, runInBackground} from '../jobs';
import {Act, CardHead, Fold, List, PlacePage, Row} from '../place/parts';
import {navigate} from '../router';
import {go, useMedia} from '../shell/Shell';
import {Line} from '../shell/icons';
import {Disc} from './Disc';
import './catchup.css';

interface Done {quote: string; recording: number; t: number | null; said: number | null}
interface Item {
  id: number; kind: 'promise' | 'news' | 'note'; side: 'mine' | 'theirs' | null; text: string; written?: string; quote: string | null;
  due: string | null; late: boolean; recording: number | null; t: number | null; title: string | null;
  duration: number | null; said: number | null; source: 'rule' | 'model' | 'owner'; state: 'open' | 'done' | 'no'; maybe_done?: Done | null;
}
interface Someone {
  id: number; name: string; why: 'keep' | 'ask' | 'while' | 'owed' | null; first: Item | null; last: number | null;
  since: number | null; usual: number | null; every: number | null; long: boolean; times: number; mine: number; theirs: number; news: number;
}
interface Everyone {
  today: string; me: string[]; me_known: boolean; me_maybe: {name: string; recordings: number}[]; waiting: number; people: Someone[];
}
interface Person {
  id: number; name: string; today: string; me: boolean; last: number | null; since: number | null; usual: number | null;
  every: number | null; long: boolean; times: number; mine: Item[]; theirs: Item[]; news: Item[]; notes: Item[]; done: Item[];
  talks: {recording: number | null; email: string | null; title: string | null; duration: number | null; at: number; about: {id: number; name: string}[]}[];
  older: number;
  /** The AI model that would read closer; free: Fusion's own, on this computer. */
  reader: {model: string; free: boolean} | null;
}

const hrefOf = (name: string) => `/catch-up/${encodeURIComponent(name)}`;
const dayOf = (d: string) => new Date(`${d}T12:00:00`);
const wrong = (e: any) => ToastQueue.negative(String(e?.message || e), {timeout: 6000});

/** "today", "tomorrow", "Fri 18 Dec": a day beside today's. */
function dueDay(due: string, today: string): string {
  let days = Math.round((dayOf(due).getTime() - dayOf(today).getTime()) / 86400000);
  return days === 0 ? 'today' : days === 1 ? 'tomorrow' : days === -1 ? 'yesterday'
    : dayOf(due).toLocaleDateString('en-GB', {weekday: 'short', day: 'numeric', month: 'short', year: Math.abs(days) > 300 ? 'numeric' : undefined});
}

/** A stretch of days in words: "5 days", "3 weeks", "4 months". */
export function stretch(days: number): string {
  return days < 14 ? plural(days, 'day') : days < 60 ? plural(Math.round(days / 7), 'week') : plural(Math.round(days / 30), 'month');
}

/** How often, in words: "every day", "every week", "every 10 days". */
const how = (days: number) => (days <= 1 ? 'every day' : days === 7 ? 'every week' : days >= 28 && days <= 31 ? 'every month' : `every ${stretch(days)}`);

const lastTime = (p: {since: number | null}) => (p.since == null ? '' : p.since === 0 ? 'Talked today' : p.since === 1 ? 'Talked yesterday' : `Talked ${stretch(p.since)} ago`);

async function mark(i: Item, state: 'done' | 'no' | 'open', said: string, reload: () => void) {
  try {
    await patch(`/api/catch-up/items/${i.id}`, {state});
    reload();
    ToastQueue.positive(said, {
      timeout: 6000, actionLabel: 'Undo', shouldCloseOnAction: true,
      onAction: () => {
        patch(`/api/catch-up/items/${i.id}`, {state: i.state}).then(reload, wrong);
      }
    });
  } catch (e) {
    wrong(e);
  }
}

function One({i, name, today, reload}: {i: Item; name: string; today: string; reload: () => void}) {
  let done = i.state === 'done';
  let whose = i.side === 'theirs' ? `${name} did this` : i.kind === 'news' ? 'You asked' : 'Done';
  let said = i.kind === 'news' ? 'Marked as asked.' : i.kind === 'note' ? 'Note put away.' : 'Marked as done.';
  let when = i.due ? `${i.kind === 'promise' && i.late ? 'Was for' : 'For'} ${dueDay(i.due, today)}` : '';
  return (
    <li className="fu-cuitem">
      <button type="button" className="fu-cutick" data-done={done || undefined} aria-label={done ? `Put back: ${i.text}` : `${whose}: ${i.text}`}
        onClick={() => (done ? mark(i, 'open', 'Put back.', reload) : mark(i, 'done', said, reload))}><span><Line name="check" size={16} /></span></button>
      <div className="fu-cubody">
        <p className="fu-cuwhat"><Said text={i.written || i.text} /></p>
        {i.quote && <p className="fu-cuquote">{`“${i.quote}”`}</p>}
        <div className="fu-cumeta">
          {when && <b data-late={i.late && !done || undefined}>{when}</b>}
          {i.recording != null && i.t != null && <PlayFrom track={{id: i.recording, name: i.title || `Recording ${i.recording}`, duration: i.duration}} at={i.t} label={`where it was said, in ${stem(i.title || 'the recording')}`} />}
          {i.recording != null
            ? <a className="fu-culink" href={`/file/${i.recording}?t=${Math.floor(i.t || 0)}`} onClick={e => go(e, `/file/${i.recording}?t=${Math.floor(i.t || 0)}`)}>{`Said ${date(i.said)}`}</a>
            : <span>{`You wrote this ${ago(i.said)}`}</span>}
          {!done && (i.recording != null
            ? <button type="button" className="fu-culink" onClick={() => mark(i, 'no', i.kind === 'news' ? 'Taken off.' : 'Taken off: not a promise.', reload)}>{i.kind === 'news' ? 'Nothing to ask' : 'Not a promise'}</button>
            : <button type="button" className="fu-culink" onClick={() => del(`/api/catch-up/items/${i.id}`).then(reload, wrong)}>Delete</button>)}
        </div>
        {i.maybe_done && !done && (
          <p className="fu-cuhint">{`This may be done. ${i.side === 'mine' ? 'You' : name} said later: “${i.maybe_done.quote}” `}
            <a href={`/file/${i.maybe_done.recording}?t=${Math.floor(i.maybe_done.t || 0)}`} onClick={e => go(e, `/file/${i.maybe_done!.recording}?t=${Math.floor(i.maybe_done!.t || 0)}`)}>Hear it</a></p>
        )}
      </div>
    </li>
  );
}

function Part({title, items, ...rest}: {title: string; items: Item[]; name: string; today: string; reload: () => void}) {
  return items.length ? <section className="fu-cupart"><h3>{title}</h3><ul>{items.map(i => <One key={i.id} i={i} {...rest} />)}</ul></section> : null;
}

function AddOne({name, onAdded}: {name: string; onAdded: () => void}) {
  let [kind, setKind] = useState('mine');
  let [text, setText] = useState('');
  let [due, setDue] = useState('');
  let [busy, setBusy] = useState(false);
  let save = () => {
    setBusy(true);
    post('/api/catch-up/items', {person: name, kind: kind === 'note' ? 'note' : 'promise', side: kind === 'note' ? null : kind, text, due: kind === 'note' ? null : due || null}).then(() => {
      setText('');
      setDue('');
      onAdded();
    }, wrong).finally(() => setBusy(false));
  };
  return (
    <form className="fu-cuadd" onSubmit={e => {
      e.preventDefault();
      save();
    }}>
      <div className="fu-cuaddrow">
        <select aria-label="What it is" value={kind} onChange={e => setKind(e.target.value)}>
          <option value="mine">I said I would</option>
          <option value="theirs">They said they would</option>
          <option value="note">To remember</option>
        </select>
        {kind !== 'note' && <label>{'By '}<input type="date" value={due} onChange={e => setDue(e.target.value)} /></label>}
      </div>
      <MentionArea bare aria-label="What" rows={2} maxLength={500} value={text} onChange={setText} placeholder={kind === 'note' ? 'Allergic to nuts' : 'Lend them the tent'} />
      <div><button type="submit" className="fu-btn fu-sm" disabled={busy || !text.trim()}>Add</button></div>
    </form>
  );
}

const OFTEN: [string, string][] = [['', 'As often as you usually talk'], ['7', 'Every week'], ['14', 'Every 2 weeks'], ['30', 'Every month'], ['90', 'Every 3 months'], ['0', 'Never bring them up']];

function PersonCard({name, onChange}: {name: string; onChange: () => void}) {
  let [older, setOlder] = useState(false);
  let res = useApi<Person>(`/api/catch-up/person/${encodeURIComponent(name)}${older ? '?older=1' : ''}`);
  let p = res.data;
  let reload = () => {
    res.reload();
    onChange();
  };
  if (res.error) {
    return <ErrorNote error={res.error} onRetry={res.reload} />;
  }
  if (!p) {
    return <Loading label={`Reading what you and ${name} said`} />;
  }
  let nothing = !p.mine.length && !p.theirs.length && !p.news.length && !p.notes.length;
  let often = p.every == null ? '' : String(p.every);
  let part = {name: p.name, today: p.today, reload};
  return (
    <div className="fu-cu">
      <CardHead type="Catch up" title={p.name} meta={[lastTime(p), p.usual ? `you usually talk ${how(p.usual)}` : ''].filter(Boolean).join(', ') || 'You haven’t talked in a recording yet'}>
        <Act icon="people" href={`/people/${encodeURIComponent(p.name)}`}>Open their page</Act>
        {p.reader && p.talks.some(t => t.recording) && <Act icon="assistant" onPress={() => runInBackground({
          title: `Read closer: ${p!.name}`,
          request: () => post(`/api/catch-up/person/${encodeURIComponent(p!.name)}/closer`),
          done: () => `Read your latest conversations with ${p!.name}.`,
          onEnd: reload
        })}>Read closer with AI</Act>}
      </CardHead>
      {nothing && <p className="fu-cureading">{`Nothing open between you and ${p.name}.`}{p.older ? '' : ' Things you say you’ll do for each other show up here after your next recording together.'}</p>}
      <Part title={`You said you would`} items={p.mine} {...part} />
      <Part title="Ask about" items={p.news} {...part} />
      <Part title={`${p.name} said they would`} items={p.theirs} {...part} />
      <Part title="To remember" items={p.notes} {...part} />
      {p.older > 0 && <div><Act onPress={() => setOlder(true)}>{`Show ${plural(p.older, 'older one')}`}</Act></div>}
      {p.talks.length > 0 && (
        <section className="fu-cupart"><h3>Last times you talked</h3>
          <ul>{p.talks.map(t => {
            let href = t.recording ? `/file/${t.recording}` : `/resource/${t.email}`;
            return <li key={href} className="fu-cuitem" style={{gridTemplateColumns: 'minmax(0, 1fr)'}}><div className="fu-cubody">
              <p><a href={href} onClick={e => go(e, href)}>{stem(t.title || 'Recording')}</a></p>
              <p className="fu-cuquote">{[date(t.at), t.recording ? duration(t.duration) : 'Email', t.about.length ? `about ${t.about.map(a => a.name).join(', ')}` : ''].filter(Boolean).join(' · ')}</p>
            </div></li>;
          })}</ul>
        </section>
      )}
      <div className="fu-folds">
        <Fold store="catchup.open" id="add" title="Add something yourself">{() => <AddOne name={p!.name} onAdded={reload} />}</Fold>
        {p.done.length > 0 && <Fold store="catchup.open" id="done" title="Done" note={p.done.length}>{() => <div className="fu-cupart"><ul>{p!.done.map(i => <One key={i.id} i={i} {...part} />)}</ul></div>}</Fold>}
      </div>
      <label className="fu-cuoften">How often to be in touch
        <select value={often} onChange={e => put(`/api/catch-up/person/${encodeURIComponent(p!.name)}`, {every: e.target.value === '' ? null : Number(e.target.value)}).then(reload, wrong)}>
          {!OFTEN.some(([k]) => k === often) && <option value={often}>{how(p.every || 1).replace(/^./, c => c.toUpperCase())}</option>}
          {OFTEN.map(([k, l]) => <option key={k} value={k}>{l}</option>)}
        </select>
      </label>
      {p.reader && p.talks.some(t => t.recording) && <p className="fu-cureading">{p.reader.free
        ? 'Everything here was found without AI. Read closer with AI uses Fusion’s own model on this computer: free, and slower.'
        : `Everything here was found without AI. Read closer with AI uses ${p.reader.model} from Settings › Models, which may cost money.`}</p>}
    </div>
  );
}

const GROUPS: {why: Someone['why']; title: string; line: (p: Someone) => ReactNode}[] = [
  {why: 'keep', title: 'You said you would', line: p => p.first?.text},
  {why: 'ask', title: 'Ask about', line: p => p.first?.text},
  {why: 'while', title: 'It’s been a while', line: p => [p.since != null ? `${stretch(p.since)} since you talked` : '', p.every ? `you asked for ${how(p.every)}` : p.usual ? `usually ${how(p.usual)}` : ''].filter(Boolean).join(', ')},
  {why: 'owed', title: 'They said they would', line: p => p.first?.text},
  {why: null, title: 'Everyone else', line: p => lastTime(p) || 'No recording together yet'}
];

/** Which of the named voices is the owner's: nothing can be yours or theirs before that's known. */
function WhichIsYou({data, onDone}: {data: Everyone; onDone: () => void}) {
  let pick = (name: string) => post('/api/settings', {graph_owner_names: [...data.me, name]}).then(() => {
    ToastQueue.positive(`You’re ${name}. Change it in Settings › Map and fields.`, {timeout: 6000});
    onDone();
  }, wrong);
  return (
    <section className="fu-cuwho">
      <h2>Which one is you?</h2>
      {data.me_maybe.length ? <>
        <p>Fusion needs to know your voice to tell what you said you’d do from what others did. It stays on this computer.</p>
        <div>{data.me_maybe.map(m => <Act key={m.name} onPress={() => pick(m.name)}>{m.name}</Act>)}</div>
      </> : <>
        <p>No voice has a name yet. Name yourself in a recording, and the people you talk with, then come back.</p>
        <div><Act main href="/people?show=unnamed">Name voices</Act></div>
      </>}
    </section>
  );
}

export default function CatchUp({name}: {name?: string}) {
  let res = useApi<Everyone>('/api/catch-up');
  let [reading, setReading] = useState<string | null>(null);
  let [most, setMost] = useState(40);
  let started = useRef(false);
  let wide = useMedia('(min-width: 1240px)');
  let d = res.data;
  // conversations nobody has read yet are read as the page opens: rules only, on this computer
  useEffect(() => {
    if (!d?.waiting || started.current) {
      return;
    }
    started.current = true;
    setReading('');
    post<{job: string}>('/api/catch-up/read').then(r => followJob(r.job, ev => {
      if (ev.type === 'progress' && ev.total) {
        setReading(`${ev.done} of ${ev.total}`);
      }
    })).then(res.reload, wrong).finally(() => setReading(null));
  }, [d?.waiting]);
  let people = d?.people || [];
  let shown = name || (wide && d?.me_known ? people.find(p => p.why)?.name ?? people[0]?.name : undefined);
  let rest = people.filter(p => !p.why).length;
  return (
    <PlacePage title="Catch up" lead="Before you see or call someone: what you said you’d do, what to ask about, and who you haven’t talked to in a while."
      about={shown} onClose={() => navigate('/catch-up')} details={shown ? <PersonCard key={shown} name={shown} onChange={res.reload} /> : null}>
      <ErrorNote error={res.error} onRetry={res.reload} />
      {!d && !res.error && <Loading label="Reading your people" />}
      {reading != null && <p className="fu-cureading" role="status">{`Reading your conversations${reading ? `, ${reading}` : ''}. This happens on your computer and costs nothing.`}</p>}
      {d && !d.me_known && <WhichIsYou data={d} onDone={res.reload} />}
      {d?.me_known && !people.length && reading == null && (
        <List empty={<><p>Nobody yet. Record a conversation, or add recordings, and name who’s speaking. What you say you’ll do for each other shows up here.</p><Act main href="/capture">Capture</Act></>} />
      )}
      {d?.me_known && GROUPS.map(g => {
        let rows = people.filter(p => p.why === g.why);
        return rows.length ? (
          <List key={g.title} title={g.title} note={rows.length}>
            {rows.slice(0, g.why ? undefined : most).map(p => (
              <Row key={p.id} lead={<Disc name={p.name} />} title={p.name} meta={g.line(p)} current={wide && p.name === shown} onPick={() => navigate(hrefOf(p.name))}
                end={p.first?.due ? <span className="fu-state" data-tone={p.first.late ? 'bad' : 'off'}>{dueDay(p.first.due, d!.today).replace(/^./, c => c.toUpperCase())}</span> : undefined} />
            ))}
          </List>
        ) : null;
      })}
      {rest > most && <div><Act onPress={() => setMost(most + 100)}>{`Show more (${rest - most} left)`}</Act></div>}
    </PlacePage>
  );
}

/** On a person's own page: what's open between you, in a few lines, and the way to all of it. Nothing when there's nothing. */
export function CatchUpPart({name}: {name: string}) {
  let res = useApi<Person>(`/api/catch-up/person/${encodeURIComponent(name)}`);
  let p = res.data;
  if (!p || p.me) {
    return null;
  }
  let lines = [...p.mine.map(i => `You said you would: ${i.text.replace(/^./, c => c.toLowerCase())}`), ...p.news.map(i => i.text), ...p.theirs.map(i => `They said they would: ${i.text.replace(/^./, c => c.toLowerCase())}`)];
  if (!lines.length && !p.long) {
    return null;
  }
  let href = hrefOf(p.name);
  return (
    <section className="fu-cusmall" aria-label={`Catch up with ${p.name}`}>
      <h3>Catch up</h3>
      <ul>
        {p.long && <li>{`${lastTime(p)}, longer than usual`}</li>}
        {lines.slice(0, 3).map(l => <li key={l}>{l}</li>)}
      </ul>
      <a className="fu-culink" href={href} onClick={e => go(e, href)}>{lines.length > 3 ? `See all ${lines.length}` : 'Open Catch up'}</a>
    </section>
  );
}
