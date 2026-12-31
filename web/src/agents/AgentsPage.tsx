// /agents - small helpers for day-to-day jobs (ADR-205): say a job in a sentence, or start from an idea; under it, the ones
// made already, whether they're on and what they last said. /agents/new finishes one that was begun here.
import {useId, useState} from 'react';
import {Switch} from '@react-spectrum/s2/Switch';
import {patch, post, put, useApi} from '../api';
import {ErrorNote, Loading} from '../components/Page';
import {useEvents} from '../events';
import {ago} from '../format';
import {oops, told} from '../people/paperwork';
import {Act, List, PlacePage, Row, State} from '../place/parts';
import {navigate, useLocation} from '../router';
import {go} from '../shell/Shell';
import {AgentForm} from './AgentForm';
import {Agent, AgentOne, AgentRow, Agents, begin, BLANK, outcome, singly, started, whenWords} from './model';
import './agents.css';

const enc = encodeURIComponent;

export function NoAi({why}: {why: string}) {
  return (
    <div className="fu-agentnote" role="status">
      <p><b>An agent needs an AI, and none can be asked yet.</b> Fusion’s own works on this computer for free. {why && `(${why.replace(/\.$/, '')}.)`}</p>
      <p><a href="/settings/models" onClick={e => go(e, '/settings/models')}>Pick one in Settings</a></p>
    </div>
  );
}

export function stateOf(a: AgentRow) {
  return a.state === 'waiting' ? <State tone="wait">Waits for you</State> : a.state === 'working' ? <State tone="good">Working now</State> : a.state === 'stuck' ? <State tone="bad">It got stuck</State> : null;
}

export async function turn(a: AgentRow, on: boolean, reload: () => void) {
  try {
    await patch(`/api/agents/${enc(a.id)}`, {on});
    told(on ? `“${a.title}” is on.` : `“${a.title}” is off.`);
    reload();
  } catch (e) {
    oops(e);
  }
}

/** Agents change when a run goes on: looked at again a moment after. */
export function useAgentEvents(reload: () => void) {
  useEvents(ev => {
    if (ev?.type === 'flow.run' && String(ev.flow || '').startsWith('agent-')) {
      setTimeout(reload, 400);
    }
  });
}

export default function AgentsPage() {
  let all = useApi<Agents>('/api/agents');
  let id = useId();
  let [words, setWords] = useState('');
  let [busy, setBusy] = useState(false);
  useAgentEvents(all.reload);
  let d = all.data;
  let make = async () => {
    setBusy(true);
    try {
      begin((await post<{agent: Agent}>('/api/agents/read', {text: words})).agent);
      navigate('/agents/new');
    } catch (e) {
      oops(e);
    }
    setBusy(false);
  };
  let own = d?.agents || [];
  return (
    <PlacePage title="Agents" lead="Small helpers for day-to-day jobs. Each looks after one thing, and tells you.">
      <ErrorNote error={all.error} onRetry={all.reload} />
      <form className="fu-agentask" onSubmit={e => {
        e.preventDefault();
        words.trim() && !busy && make();
      }}>
        <label htmlFor={id}>What should it look after?</label>
        <textarea id={id} rows={3} maxLength={6000} value={words} placeholder="Every weekday at 8, tell me who is waiting for an answer and draft one for each" onChange={e => setWords(e.target.value)} />
        <div className="fu-agentrow">
          <button type="submit" className="fu-btn fu-on" disabled={!words.trim() || busy}>Make the agent</button>
          <p>You see it, change it and try it before it does anything. For a job in your apps, <a className="fu-link" href="/train-agent" onClick={e => go(e, '/train-agent')}>show it once</a>.</p>
        </div>
      </form>
      {!d && all.loading && <Loading />}
      {!!d?.no_ai && <NoAi why="" />}
      {d && own.length > 0 && (
        <List title="Your agents" note={own.length}>
          {own.map(a => (
            <Row key={a.id} icon="assistant" title={a.title} href={`/agents/${enc(a.id)}`}
              meta={<>{[a.agent && (a.on ? whenWords(a.agent.starts) : 'Off'), a.last && `${outcome(a.last)}, ${ago(a.last.at)}`].filter(Boolean).join('. ')} {stateOf(a)}</>}
              end={<Switch aria-label={`${a.title} works by itself`} isSelected={a.on} onChange={on => turn(a, on, all.reload)} />}>
            </Row>
          ))}
        </List>
      )}
      {d && (
        <List title="Ideas to start from">
          {d.starters.map(s => (
            <Row key={s.id} icon="bolt" title={s.agent.title} href={`/agents/new?idea=${s.id}`} meta={`${s.about}. ${whenWords(s.agent.starts)}.`}
              end={<Act href={`/agents/new?idea=${s.id}`} label={`Use it: ${s.agent.title}`}>Use it</Act>} />
          ))}
        </List>
      )}
    </PlacePage>
  );
}

/** Saves one and, asked to, tries it: where its page is then. */
export async function saved(a: Agent, id: string | null, tryIt: boolean) {
  let r = await (id ? put<AgentOne>(`/api/agents/${enc(id)}`, a) : post<AgentOne>('/api/agents', a));
  if (tryIt) {
    await post(`/api/agents/${enc(r.id)}/run`, {try: true});
  }
  return r;
}

export function NewAgentPage() {
  let all = useApi<Agents>('/api/agents');
  let {search} = useLocation();
  let [busy, setBusy] = useState(false);
  let idea = new URLSearchParams(search).get('idea');
  let agent = idea ? all.data?.starters.find(s => s.id === idea)?.agent || BLANK : started() || BLANK;
  // a job that's read as a whole needs the larger AI, where there's room for it
  agent = {...agent, endpoint: agent.endpoint || (all.data && !singly(agent, all.data) && all.data.better) || ''};
  return (
    <PlacePage title="New agent" lead="Look it over. It’s off until you turn it on.">
      <ErrorNote error={all.error} onRetry={all.reload} />
      {!all.data && all.loading && <Loading />}
      {!!all.data?.no_ai && <NoAi why="" />}
      {all.data && (
        <AgentForm key={idea || ''} agent={agent} kinds={all.data} busy={busy} onCancel={() => navigate('/agents')} onSave={async (a, tryIt) => {
          setBusy(true);
          try {
            navigate(`/agents/${enc((await saved(a, null, tryIt)).id)}`, {replace: true});
          } catch (e) {
            oops(e);
          }
          setBusy(false);
        }} />
      )}
    </PlacePage>
  );
}
