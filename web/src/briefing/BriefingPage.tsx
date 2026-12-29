// /briefing - the morning's and the evening's briefing (ADR-200): what's on, what's to do, who wrote and what's new, to
// read or to hear at once. Under it, what can be chosen: having it made by itself, what goes in, how long, who reads it.
import {ReactNode, useEffect, useState} from 'react';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {Switch} from '@react-spectrum/s2/Switch';
import {TextField} from '@react-spectrum/s2/TextField';
import {patch, post, useApi} from '../api';
import {DAYS, longDay} from '../calendar/model';
import {ErrorNote, Loading} from '../components/Page';
import {PlayHere} from '../components/PlayHere';
import {Listener} from '../listen/Listener';
import {unlinked} from '../mention/Said';
import {oops, told} from '../people/paperwork';
import {fileTrack} from '../player';
import {Act, Fold, PlacePage} from '../place/parts';
import {setParams, useLocation} from '../router';
import {Line} from '../shell/icons';
import {go} from '../shell/Shell';
import {Pills} from '../ui/fusion';
import {type Briefing, Choices, Host, Item, long, Part, Ready, useBriefing, When} from './model';
import '../people/catchup.css';
import './briefing.css';

/** One line of a part: ticked off here when it's a to-do, opened when it isn't. */
function ItemLine({i, reload}: {i: Item; reload: () => void}) {
  let words = unlinked(i.text);
  let done = () => {
    let say = (on: boolean) => patch(`/api/todos/found/${encodeURIComponent(i.todo!)}`, {done: on});
    void say(true).then(() => {
      told('Done.', () => say(false).then(reload));
      reload();
    }, oops);
  };
  return (
    <li>
      {i.todo && <button type="button" className="fu-cutick" aria-label={`Done: ${words}`} onClick={done}><span><Line name="check" size={16} /></span></button>}
      {i.time && <time>{i.time}</time>}
      <div>{i.href ? <a href={i.href} onClick={e => go(e, i.href)}>{words}</a> : <b>{words}</b>}{i.sub && <small>{unlinked(i.sub)}</small>}</div>
      {i.join && /^https?:/.test(i.join) && <a className="fu-btn fu-sm" href={i.join} target="_blank" rel="noreferrer" aria-label={`Join ${words}`}>Join</a>}
    </li>
  );
}

function PartOf({p, reload}: {p: Part; reload: () => void}) {
  let ticks = p.items.length > 0 && p.items.every(i => i.todo);
  let plain = !ticks && p.items.every(i => !i.time);
  return (
    <section className="fu-briefpart" aria-label={p.title}>
      <h2>{p.title}</h2>
      {p.lead && p.lead !== `${p.title}.` && <p>{p.lead.replace(/ I'll name a few\.$/, '')}</p>}
      {p.items.length > 0 && <ul data-ticks={ticks || undefined} data-plain={plain || undefined}>{p.items.map((i, n) => <ItemLine key={i.todo || `${n}-${i.text}`} i={i} reload={reload} />)}</ul>}
      {p.more > 0 && <p>{`${p.more} more. `}<a href={MORE[p.id] || '/'} onClick={e => go(e, MORE[p.id] || '/')}>See them all</a></p>}
    </section>
  );
}
const MORE: Record<string, string> = {calendar: '/calendar', tomorrow: '/calendar', week: '/calendar', todos: '/todos', done: '/todos', email: '/inbox', news: '/resources?tab=all&kind=webpage', papers: '/papers'};

/** The episode: being made, there to play, or the way to make one. */
function Episode({b, reload}: {b: Briefing; reload: () => void}) {
  let {making, made, error} = b.episode;
  useEffect(() => {
    if (making) {
      let t = setInterval(reload, 5000);
      return () => clearInterval(t);
    }
  }, [making]);
  if (making) {
    return <p role="status">An episode of it is being made. It will be here, in <a href="/make" onClick={e => go(e, '/make')}>Make</a> and in your podcast.</p>;
  }
  return (
    <>
      {error && <p role="status">{`The last episode wasn’t made. ${error}`}</p>}
      {made && <PlayHere track={fileTrack(`x${made.id}`, b.title, made.file, false)} duration={made.seconds} />}
      <Act icon="mic" onPress={() => void post('/api/briefing/episode', {when: b.when}).then(() => {
        told('It’s being made. You’ll hear from Fusion when it’s ready.');
        reload();
      }, oops)}>{made ? 'Make the episode again' : 'Make an episode of it'}</Act>
    </>
  );
}

function ReadyBy({w, r, set}: {w: When; r: Ready; set: (v: object) => void}) {
  return (
    <div className="fu-briefready">
      <Switch isSelected={r.on} onChange={on => set({[w]: {on}})}>{`Have the ${w} one ready by`}</Switch>
      <input key={r.at} type="time" aria-label={`When the ${w} briefing is ready`} defaultValue={r.at} onBlur={e => e.target.value && e.target.value !== r.at && set({[w]: {at: e.target.value}})} />
      {r.on && <div className="fu-briefdays" role="group" aria-label={`Days for the ${w} briefing`}>{DAYS.map((d, i) => (
        <button key={d} type="button" aria-label={d} aria-pressed={r.days.includes(i)} disabled={r.days.length === 1 && r.days[0] === i}
          onClick={() => set({[w]: {days: r.days.includes(i) ? r.days.filter(x => x !== i) : [...r.days, i]}})}>{d.slice(0, 2)}</button>
      ))}</div>}
    </div>
  );
}

const LENGTHS: [string, ReactNode][] = [['short', 'Short'], ['usual', 'Usual'], ['long', 'Long']];
const READ: [string, string, string][] = [
  ['one', 'One voice', 'Reads it as it’s written here.'],
  ['two', 'Two voices taking turns', 'The same words, shared between two.'],
  ['talk', 'A conversation your AI writes', 'Episodes only: two hosts talk it through. The AI you use in Settings writes it, so if that isn’t on this computer, the briefing is sent to it.']
];
const PACES = [0.8, 0.9, 1, 1.1, 1.25, 1.5];

function Choose({c, reload}: {c: Choices; reload: () => void}) {
  let set = (v: object) => void patch('/api/briefing/choices', v).then(reload, oops);
  let two = c.voices !== 'one';
  let host = (i: number): Host => c.hosts[i] || {name: '', voice: ''};
  let setHost = (i: number, v: Partial<Host>) => set({hosts: [0, 1].map(n => (n === i ? {...host(n), ...v} : host(n)))});
  return (
    <div className="fu-briefchoices">
      <h4>What goes in</h4>
      <ul className="fu-briefparts">{c.parts.map(p => (
        <li key={p.id}><Switch isSelected={p.on} onChange={on => set({parts: {[p.id]: on}})}>{p.name}</Switch><small>{p.about}</small></li>
      ))}</ul>
      <h4>How long</h4>
      <Pills label="How long" value={c.length} onChange={length => set({length})} options={LENGTHS} />
      <h4>Who reads it</h4>
      <Pills label="Who reads it" value={c.voices} onChange={voices => set({voices})} options={READ.map(([id, name]) => [id, name])} />
      <p className="fu-muted">{READ.find(r => r[0] === c.voices)?.[2]}</p>
      <div className="fu-briefrow">
        {(two ? [0, 1] : [0]).map(i => (
          <div key={i} className="fu-briefrow">
            {two && <TextField key={host(i).name} label={i ? 'Second name' : 'First name'} placeholder={i ? 'Alex' : 'Sam'} maxLength={40} defaultValue={host(i).name} onBlur={e => {
              let name = (e.target as HTMLInputElement).value.trim();
              if (name !== host(i).name) {
                setHost(i, {name});
              }
            }} />}
            <Picker label={two ? `${host(i).name || (i ? 'Alex' : 'Sam')}’s voice` : 'Voice'} value={host(i).voice || 'any'} onChange={k => setHost(i, {voice: k === 'any' ? '' : String(k)})}>
              {[<PickerItem key="any" id="any">Fusion picks</PickerItem>, ...c.speakers.map(s => <PickerItem key={s.id} id={s.id}>{s.name}</PickerItem>)]}
            </Picker>
          </div>
        ))}
        <Picker label="Speed of episodes" value={String(c.pace)} onChange={k => set({pace: Number(k)})}>
          {[...new Set([...PACES, c.pace])].sort((a, b) => a - b).map(p => <PickerItem key={p} id={String(p)}>{`${p}×`}</PickerItem>)}
        </Picker>
        <Picker label="Keep episodes for" value={String(c.keep)} onChange={k => set({keep: Number(k)})}>
          {[...new Set([3, 7, 14, 30, 0, c.keep])].map(n => <PickerItem key={n} id={String(n)}>{n ? `${n} days` : 'Good'}</PickerItem>)}
        </Picker>
      </div>
    </div>
  );
}

export default function BriefingPage() {
  let {params} = useLocation();
  let asked = params.get('when');
  let when: When | undefined = asked === 'morning' || asked === 'evening' ? asked : undefined;
  let play = params.get('play') != null;
  let res = useBriefing(when);
  let choices = useApi<Choices>('/api/briefing/choices');
  let c = choices.data;
  // (the other one isn't shown under this one's name while it's read)
  let b = res.data && (!when || res.data.when === when) ? res.data : undefined;
  // what's being heard stays as it was when a to-do is ticked off
  let [heard, setHeard] = useState<{key: string; text: string}>({key: '', text: ''});
  let key = b ? `${b.when}-${c?.voices}-${c?.length}-${c?.parts.map(p => Number(p.on)).join('')}` : '';
  useEffect(() => {
    if (b && c && heard.key !== key) {
      setHeard({key, text: b.script});
    }
  }, [key, !!c, b]);
  let set = (v: object) => void patch('/api/briefing/choices', v).then(() => {
    choices.reload();
    res.reload();
  }, oops);
  let fixed = c?.hosts[0]?.voice;
  return (
    <div className="fu-brief">
      <PlacePage title="Briefing" lead="In the morning, what matters today. In the evening, how the day went and what’s next.">
        <Pills label="Which one" value={b?.when || when || ''} onChange={w => setParams({when: w, play: null})} options={[['morning', 'Morning'], ['evening', 'Evening']]} />
        <ErrorNote error={res.error} onRetry={res.reload} />
        {!b && !res.error && <Loading label="Putting it together" />}
        {b && <>
          <p className="fu-muted">{`${long(b.seconds).replace(/^./, x => x.toUpperCase())} to hear, for ${longDay(b.day)}.`}</p>
          {heard.key === key && heard.text && <Listener key={`${key}${fixed || ''}`} text={heard.text} title={b.title} lang="en" auto={play} first={c?.hosts.map(h => h.voice)} />}
          {b.sections.map(p => <PartOf key={p.id} p={p} reload={res.reload} />)}
          {!b.calendars && c?.parts.find(p => p.id === 'calendar')?.on && <p>There’s no calendar in it yet. <a href="/calendar?add" onClick={e => go(e, '/calendar?add')}>Add yours</a>, and it says what’s on.</p>}
          {c && <section className="fu-briefpart" aria-label="As a podcast">
            <h2>Every day, by itself</h2>
            <p>Fusion makes it a podcast episode in time, and tells you when it’s ready. Episodes are in <a href="/make" onClick={e => go(e, '/make')}>Make</a>, where you can also follow them in a podcast app.</p>
            <div className="fu-briefchoices">
              <ReadyBy w="morning" r={c.morning} set={set} />
              <ReadyBy w="evening" r={c.evening} set={set} />
              <p className="fu-muted">This computer has to be on. If it was asleep, the briefing is made when it wakes, up to six hours later.</p>
              <div><Episode b={b} reload={res.reload} /></div>
            </div>
          </section>}
          {c && <Fold id="choices" store="briefing.open" title="What goes in, and who reads it" note={c.parts.some(p => !p.on) ? `${c.parts.filter(p => p.on).length} of ${c.parts.length} parts` : ''}>{() => <Choose c={c!} reload={() => {
            choices.reload();
            res.reload();
          }} />}</Fold>}
        </>}
      </PlacePage>
    </div>
  );
}

