// What an agent is told (ADR-205): its job in plain words, when it works, what it looks at and what it may do.
import {useId, useState} from 'react';
import {Switch} from '@react-spectrum/s2/Switch';
import {useApi} from '../api';
import {DAYS} from '../flows/model';
import {Check, Pills} from '../ui/fusion';
import {Agent, Kind, Kinds, singly, Starts} from './model';
import '../briefing/briefing.css';
import './agents.css';

const WHEN: [string, string][] = [['time', 'At a time of day'], ['every', 'Every so often'], ['new', 'When something new comes in'], ['hand', 'When I ask it']];

function Picks({label, all, picked, set}: {label: string; all: Kind[]; picked: string[]; set: (v: string[]) => void}) {
  return (
    <ul className="fu-agentpicks" aria-label={label}>
      {all.map(k => (
        <li key={k.id}><Check checked={picked.includes(k.id)} onChange={on => set(on ? [...picked, k.id] : picked.filter(x => x !== k.id))}>{k.name}</Check><small>{k.about}</small></li>
      ))}
    </ul>
  );
}

export function AgentForm({agent, made, kinds, busy, onSave, onCancel}: {
  agent: Agent; made?: boolean; kinds: Kinds; busy: boolean; onSave: (a: Agent, tryIt: boolean) => void; onCancel: () => void;
}) {
  let [a, setA] = useState(agent);
  let id = useId();
  let ask = useApi<any>('/api/ask/settings');
  let others: {id: string; label: string; model: string}[] = (ask.data?.settings || ask.data)?.models?.endpoints || [];
  others = [...kinds.ais.map(o => ({...o, model: ''})), ...others];
  let small = !!kinds.better && !a.endpoint && !singly(a, kinds);
  let [chose, setChose] = useState(!!made);
  let set = (v: Partial<Agent>) => setA(x => {
    let y = {...x, ...v};
    // the AI goes with the job until somebody picks one
    return chose || 'endpoint' in v || !kinds.better || ![kinds.better, ''].includes(y.endpoint) || singly(x, kinds) === singly(y, kinds) ? y
      : {...y, endpoint: singly(y, kinds) ? '' : kinds.better};
  });
  let pick = (endpoint: string) => {
    setChose(true);
    set({endpoint});
  };
  let s = a.starts;
  let when = (v: Partial<Starts>) => set({starts: {...s, ...v}});
  let brings = a.looks.some(l => kinds.brings.includes(l));
  let missing = !a.about.trim() ? 'Say what it should look after.' : !a.title.trim() ? 'Give it a name.'
    : !a.looks.length && !a.search.trim() ? 'Pick something for it to look at.' : !a.may.length ? 'Pick something it may do.'
      : s.when === 'new' && !brings ? 'It waits for something new, so pick something that comes in, such as email.' : '';
  return (
    <form className="fu-agentform" onSubmit={e => {
      e.preventDefault();
      !missing && !busy && onSave(a, true);
    }}>
      <section>
        <label className="fu-agentlabel" htmlFor={`${id}a`}>What should it look after?</label>
        <textarea id={`${id}a`} rows={5} maxLength={6000} value={a.about} onChange={e => set({about: e.target.value})} aria-describedby={`${id}ah`} />
        <p id={`${id}ah`}>Say it as you’d say it to a person: what to look for, what to do about it, and what to leave alone.</p>
      </section>
      <section>
        <label className="fu-agentlabel" htmlFor={`${id}t`}>Name</label>
        <input id={`${id}t`} type="text" maxLength={80} value={a.title} onChange={e => set({title: e.target.value})} />
      </section>
      <section>
        <h2>When it works</h2>
        <Pills label="When it works" value={s.when} onChange={w => when({when: w as Starts['when']})} options={WHEN} />
        {s.when === 'time' && (
          <div className="fu-briefready">
            <input type="time" aria-label="Time of day" value={s.at} onChange={e => e.target.value && when({at: e.target.value})} />
            <div className="fu-briefdays" role="group" aria-label="Days">{DAYS.map(([d, name]) => {
              let on = !s.days.length || s.days.includes(d);
              return (
                <button key={d} type="button" title={name} aria-pressed={on} disabled={s.days.length === 1 && on}
                  onClick={() => {
                    let now = s.days.length ? s.days : DAYS.map(x => x[0]);
                    let next = on ? now.filter(x => x !== d) : [...now, d];
                    when({days: next.length === 7 ? [] : next});
                  }}>{name.slice(0, 3)}</button>
              );
            })}</div>
          </div>
        )}
        {s.when === 'every' && (
          <div className="fu-agentrow">
            <span>Every</span>
            <input type="number" aria-label="How many" min={s.unit === 'm' ? 5 : 1} max={1000} value={s.every || ''} onChange={e => when({every: Number(e.target.value)})} onBlur={() => when({every: Math.min(1000, Math.max(s.unit === 'm' ? 5 : 1, Math.round(s.every) || 1))})} />
            <select aria-label="Minutes, hours or days" value={s.unit} onChange={e => {
              let unit = e.target.value as Starts['unit'];
              when({unit, every: unit === 'm' ? Math.max(5, s.every) : s.every});
            }}><option value="m">minutes</option><option value="h">hours</option><option value="d">days</option></select>
          </div>
        )}
        {s.when === 'new' && <p>It looks every five minutes. Your AI is asked only when there’s something new.</p>}
      </section>
      <section>
        <h2>What it looks at</h2>
        <Picks label="What it looks at" all={kinds.looks} picked={a.looks} set={looks => set({looks})} />
        <label className="fu-agentlabel" htmlFor={`${id}s`}>Also search your library for</label>
        <input id={`${id}s`} type="text" maxLength={200} placeholder="kitchen renovation" value={a.search} onChange={e => set({search: e.target.value})} />
      </section>
      <section>
        <h2>What it may do</h2>
        <Picks label="What it may do" all={kinds.may} picked={a.may} set={may => set({may})} />
        <Switch isSelected={a.check} onChange={check => set({check})}>Ask me before it does anything</Switch>
        <p>It never sends anything to anyone, and you can undo what it did.</p>
      </section>
      {(others.length > 0 || a.endpoint) && (
        <section>
          <label className="fu-agentlabel" htmlFor={`${id}m`}>Which AI it asks</label>
          <div><select id={`${id}m`} value={a.endpoint} onChange={e => pick(e.target.value)}>
            <option value="">The one in Settings › Models</option>
            {others.map(o => <option key={o.id} value={o.id}>{o.label || o.model || o.id}</option>)}
          </select></div>
          {small ? <p role="status"><b>This job needs the larger AI.</b> It’s read as a whole, and the small one in Settings mixes things up then. The larger one is free and downloads once.{' '}
            <button type="button" className="fu-link" onClick={() => pick(kinds.better!)}>Use the larger one</button></p>
            : singly(a, kinds) ? <p>Fusion’s own AIs read one thing at a time for this job, so the small one does it well.</p>
              : <p>This job is read as a whole. A larger AI does that better; it’s slower on an ordinary computer.</p>}
        </section>
      )}
      <div className="fu-agentrow">
        <button type="submit" className="fu-btn fu-on" disabled={!!missing || busy}>Save and try it</button>
        <button type="button" className="fu-btn" disabled={!!missing || busy} onClick={() => onSave(a, false)}>Save</button>
        <button type="button" className="fu-btn" onClick={onCancel}>Cancel</button>
        <p role="status">{missing || 'Trying it does nothing yet: it only says what it would do.'}</p>
      </div>
    </form>
  );
}
