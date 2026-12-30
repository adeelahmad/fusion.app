// What's in a file (ADR-222): the people's voices and faces, the things, the places, what's happening, the sounds and
// the dates Fusion found in it, each with where. What nobody confirmed says so, and is answered here for this file.
import {Button} from '@react-spectrum/s2/Button';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {useState} from 'react';
import {post, useApi} from '../api';
import {AddDay, Day, useDays} from '../calendar/Days';
import {useEvents} from '../events';
import {clock, dateTime, language, plural} from '../format';
import {go} from '../shell/Shell';
import {Btn} from '../ui/fusion';
import {About, Clip, Group, LOOKS, Settled, Topic, href, undo} from './model';
import './found.css';

const TITLES: Partial<Record<Topic, string>> = {
  things: 'Things', actions: 'What people are doing', places: 'Kind of place', sounds: 'Sounds', dates: 'Dates and times',
  gender: 'Voices and faces', feelings: 'Feelings', descriptions: 'Descriptions'
};
/** What a person can add: a word Fusion missed. */
const ADDS: [Topic, string][] = [['things', 'Thing'], ['actions', 'What someone is doing'], ['places', 'Kind of place'], ['sounds', 'Sound']];
/** Places shown for each. */
const MOST = 6;

const capital = (s: string) => s.charAt(0).toUpperCase() + s.slice(1);
const oops = (e: any) => {
  ToastQueue.negative(e?.message || String(e));
};

function where(c: Clip) {
  return c.t0 != null ? clock(c.t0) : c.page != null ? `page ${c.page}` : '';
}

function Find({g, target, onSeek, day, onDay}: {g: Group; target: string; onSeek?: (t: number) => void; day?: Day; onDay: () => void}) {
  let [busy, setBusy] = useState(false);
  let say = async (answer: 'yes' | 'no' | 'clear', text: string) => {
    setBusy(true);
    try {
      let s = await post<Settled>(`/api/questions/about/${target}`, {group: g.group, answer, via: 'page'});
      ToastQueue.positive(text, {timeout: 6000, actionLabel: 'Undo', shouldCloseOnAction: true, onAction: () => {
        undo(s).catch(oops);
      }});
    } catch (e) {
      oops(e);
    }
    setBusy(false);
  };
  let label = capital(g.label);
  let sure = g.confidence != null ? `, ${Math.round(g.confidence * 100)}% sure` : '';
  let at = g.at.filter(where).slice(0, MOST);
  let quote = g.topic === 'dates' ? g.at[0]?.text : null;
  return (
    <li className="fu-whatrow" data-state={g.state}>
      <span className="fu-findlabel">{g.person ? `${g.person}: ${g.label}` : label}</span>
      <span className="fu-findstate">{g.yours ? 'Added by you' : g.state === 'yes' ? 'Confirmed' : g.state === 'no' ? 'Not in it' : `Not confirmed yet${sure}`}</span>
      <span className="fu-findwhere">
        {quote && <span>{`“${quote}”`}</span>}
        {at.map(c => (onSeek && c.t0 != null
          ? <button key={c.find} type="button" className="fu-link" aria-label={`Play ${g.label} at ${where(c)}`} onClick={() => onSeek(c.t0!)}>{where(c)}</button>
          : <a key={c.find} className="fu-link" href={href(c)} onClick={e => go(e, href(c))}>{where(c)}</a>))}
        {g.finds > at.length && at.length > 0 && <span>{`and ${plural(g.finds - at.length, 'more place')}`}</span>}
      </span>
      <span className="fu-whatacts">
        {day && g.state !== 'no' && <AddDay d={day} onDone={onDay} />}
        {g.state === 'waiting' && <Btn small primary disabled={busy} label={`Yes: ${label}`} onPress={() => say('yes', `${label}: confirmed in this file`)}>Yes</Btn>}
        {g.state !== 'no' && <Btn small disabled={busy} label={`No: ${label}`} onPress={() => say('no', `${label}: not in this file`)}>{g.state === 'yes' ? 'Not in it' : 'No'}</Btn>}
        {g.state === 'no' && <Btn small disabled={busy} label={`Ask again: ${label}`} onPress={() => say('clear', `${label}: waits for your answer again`)}>Ask again</Btn>}
      </span>
    </li>
  );
}

function Add({target}: {target: string}) {
  let [topic, setTopic] = useState<Topic>('things');
  let [text, setText] = useState('');
  let [busy, setBusy] = useState(false);
  let save = async () => {
    setBusy(true);
    try {
      await post(`/api/questions/about/${target}`, {answer: 'add', topic, value: text.trim(), via: 'page'});
      ToastQueue.positive(`${capital(text.trim())}: added to this file`, {timeout: 4000});
      setText('');
    } catch (e) {
      oops(e);
    }
    setBusy(false);
  };
  return (
    <form className="fu-foundadd" onSubmit={e => {
      e.preventDefault();
      if (text.trim() && !busy) {
        void save();
      }
    }}>
      <Picker size="S" label="Add what it missed" selectedKey={topic} onSelectionChange={k => setTopic(k as Topic)}>
        {ADDS.map(([k, l]) => <PickerItem key={k} id={k}>{l}</PickerItem>)}
      </Picker>
      <TextField size="S" aria-label="What it is" value={text} onChange={setText} />
      <Button size="S" variant="secondary" type="submit" isDisabled={!text.trim()} isPending={busy}>Add</Button>
    </form>
  );
}

/** `target`: `m<recording>` or `x<file>`. `onSeek` plays from a moment on this page. */
export function FoundPanel({target, kind, onSeek}: {target: string; kind?: string; onSeek?: (t: number) => void}) {
  let doc = useApi<About>(`/api/questions/about/${target}`);
  let [looking, setLooking] = useState(false);
  let {days, reload} = useDays(target);
  useEvents(ev => {
    if (ev?.type === 'questions' || ev?.type === 'flows') {
      doc.reload();
    }
  });
  if (doc.error && !doc.data) {
    return <p>{`What's in it couldn't be read: ${doc.error.message}`}</p>;
  }
  if (!doc.data) {
    return <p>Loading…</p>;
  }
  let d = doc.data;
  let it = d.itself;
  let place = it.place && ([it.place.name || it.place.city, it.place.country].filter(Boolean).join(', '));
  let found = d.found.filter(f => TITLES[f.topic]);
  let flows = LOOKS[it.kind || kind || ''] || [];
  let look = async () => {
    setLooking(true);
    try {
      for (let f of flows) {
        await post(`/api/flows/${f}/runs`, {scope: {by: 'ids', ids: [target]}});
      }
      ToastQueue.info('Looking at it now. What it finds shows up here.', {timeout: 6000});
    } catch (e) {
      setLooking(false);
      oops(e);
    }
  };
  let facts: [string, string][] = ([['When', it.dated ? dateTime(it.dated) : ''], ['Where', place || (it.lat != null && it.lon != null ? `${it.lat.toFixed(4)}, ${it.lon.toFixed(4)}` : '')],
    ['Language', it.language ? language(it.language) : '']] as [string, string][]).filter(f => f[1]);
  return (
    <div className="fu-whatsin">
      {facts.length > 0 && <dl className="fu-detfacts">{facts.map(([k, v]) => <div key={k}><dt>{k}</dt><dd>{v}</dd></div>)}</dl>}
      {!found.length && <p role="status">{looking ? 'Looking… The first time, the models it looks with download first.' : 'Nothing found in it yet. New files are looked at by themselves.'}</p>}
      {found.length > 0 && <p>Found by models on this computer. They make mistakes: an answer here is for this file only.</p>}
      {found.map(f => (
        <section key={f.topic} aria-label={TITLES[f.topic]}>
          <h3>{TITLES[f.topic]}</h3>
          <ul>{f.items.map(g => <Find key={g.group} g={g} target={target} onSeek={onSeek} day={days.find(d => d.group === g.group)} onDay={reload} />)}</ul>
        </section>
      ))}
      <Add target={target} />
      {flows.length > 0 && <div><Button size="S" variant="secondary" isDisabled={looking} onPress={look}>{found.length ? 'Look again' : 'Look at it now'}</Button></div>}
    </div>
  );
}
