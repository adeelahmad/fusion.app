// /agents/:id - one agent (ADR-205): its job, whether it's on, what it did each time and the way to take that back, and
// its settings, or the canvas for what they can't show.
import {useEffect, useState} from 'react';
import {AlertDialog} from '@react-spectrum/s2/AlertDialog';
import {DialogContainer} from '@react-spectrum/s2/Dialog';
import {Switch} from '@react-spectrum/s2/Switch';
import {del, post, useApi} from '../api';
import {ErrorNote, Loading} from '../components/Page';
import {dateTime} from '../format';
import {oops, told} from '../people/paperwork';
import {Act, Facts, PlacePage, State} from '../place/parts';
import {navigate} from '../router';
import {go} from '../shell/Shell';
import {AgentForm} from './AgentForm';
import {NoAi, saved, stateOf, turn, useAgentEvents} from './AgentsPage';
import {AgentOne, Agents, outcome, Time, whenWords} from './model';
import './agents.css';

const enc = encodeURIComponent;

const ANSWERS = {pending: 'It waits for your OK', approved: 'You said yes', rejected: 'You said no', withdrawn: 'It wasn’t answered'};

function TimeLine({id, t, reload}: {id: string; t: Time; reload: () => void}) {
  let undo = (n?: number) => void post<{undone: number; failed: string[]}>(`/api/agents/${enc(id)}/undo`, {run: t.run, n}).then(r => {
    r.failed.length ? oops(new Error(r.failed.join('\n'))) : told('Undone.');
    reload();
  }, oops);
  let left = t.did.filter(d => !d.undone && !d.error).length;
  return (
    <li>
      <h3>{outcome(t)}</h3>
      <time dateTime={new Date(t.at * 1000).toISOString()}>{dateTime(t.at)}</time>{' '}
      {t.trial && <State tone="off">Tried out</State>}
      {t.approval && <> {t.approval.state === 'pending' ? <a href={t.approval.href} onClick={e => go(e, t.approval!.href)}>{ANSWERS.pending}</a> : <small>{ANSWERS[t.approval.state]}</small>}</>}
      {t.message && <p>{t.message}</p>}
      {!!t.held?.length && <p>{`It didn’t read ${t.held.join(', ')}: what’s written there tries to give an AI orders.`}</p>}
      {!!t.would?.length && <ul className="fu-agentdid" aria-label="What it would do">{t.would.map((w, n) => <li key={n}><span>{w}</span></li>)}</ul>}
      {t.did.length > 0 && (
        <ul className="fu-agentdid" aria-label="What it did">
          {t.did.map((d, n) => (
            <li key={n}>
              {d.error ? <span>{`${d.words}: it couldn’t. ${d.error}`}</span> : d.undone ? <span data-undone>{d.words}</span> : <a href={d.href} onClick={e => go(e, d.href)}>{d.words}</a>}
              {d.undone ? <small>Undone</small> : !d.error && <button type="button" className="fu-link" aria-label={`Undo: ${d.words}`} onClick={() => undo(n)}>Undo</button>}
            </li>
          ))}
          {left > 1 && <li><span /><button type="button" className="fu-link" onClick={() => undo()}>Undo all of it</button></li>}
        </ul>
      )}
    </li>
  );
}

export default function AgentPage({id}: {id: string}) {
  let one = useApi<AgentOne>(`/api/agents/${enc(id)}`);
  let kinds = useApi<Agents>('/api/agents');
  let [change, setChange] = useState(false);
  let [busy, setBusy] = useState(false);
  let [ask, setAsk] = useState(false);
  let reload = one.reload;
  useAgentEvents(reload);
  let a = one.data;
  let working = a?.state === 'working';
  useEffect(() => {
    if (working) {
      let t = setInterval(reload, 3000);
      return () => clearInterval(t);
    }
  }, [working]);
  if (!a) {
    return <PlacePage title="Agent"><ErrorNote error={one.error} onRetry={reload} />{one.loading && <Loading />}<p><a href="/agents" onClick={e => go(e, '/agents')}>All agents</a></p></PlacePage>;
  }
  let run = (tryIt: boolean) => void post(`/api/agents/${enc(id)}/run`, {try: tryIt}).then(() => {
    told(tryIt ? 'Trying it. What it would do comes here in a moment.' : 'It’s at work.');
    setTimeout(reload, 300);
  }, oops);
  let canvas = `/workflows/${enc(id)}/edit`;
  let names = (all: {id: string; name: string}[] | undefined, picked: string[]) => picked.map(p => all?.find(k => k.id === p)?.name || p).join(', ');
  if (change && a.agent && kinds.data) {
    return (
      <PlacePage title={a.title} lead="Change what it’s told.">
        <AgentForm agent={a.agent} made kinds={kinds.data} busy={busy} onCancel={() => setChange(false)} onSave={async (v, tryIt) => {
          setBusy(true);
          try {
            await saved(v, id, tryIt);
            told('Saved.');
            setChange(false);
            reload();
          } catch (e) {
            oops(e);
          }
          setBusy(false);
        }} />
      </PlacePage>
    );
  }
  return (
    <PlacePage title={a.title} actions={<Switch isSelected={a.on} onChange={on => turn(a!, on, reload)}>{a.on ? 'On' : 'Off'}</Switch>}>
      <div className="fu-agentpage">
        <p className="fu-agentabout">{a.agent?.about || a.about}</p>
        <div className="fu-agentrow">
          <Act icon="play" disabled={working} onPress={() => run(true)}>Try it</Act>
          {working ? <Act icon="pause" onPress={() => void post(`/api/agents/${enc(id)}/stop`, {}).then(() => {
            told('Stopped. It works again when it’s next due.');
            setTimeout(reload, 300);
          }, oops)}>Stop</Act> : <Act icon="bolt" onPress={() => run(false)}>Do it now</Act>}
          {a.agent && <Act icon="pen" onPress={() => setChange(true)}>Change</Act>}
          <Act icon="automate" href={canvas}>Open the canvas</Act>
          <Act icon="close" onPress={() => setAsk(true)}>Delete</Act>
        </div>
        {!!a.no_ai && <NoAi why={a.no_ai} />}
        {!!a.better && !a.no_ai && a.agent && (
          <div className="fu-agentnote" role="status"><p><b>This job needs the larger AI.</b> It’s read as a whole, and the small one mixes things up then. The larger one is free and downloads once.</p>
            <Act icon="bolt" onPress={() => void saved({...a!.agent!, endpoint: a!.better!}, id, false).then(() => {
              told('It asks the larger AI from now on.');
              reload();
            }, oops)}>Use the larger one</Act></div>
        )}
        {a.changed && <div className="fu-agentnote"><p>{a.changed}</p></div>}
        <div role="status">{a.state === 'working' && <p>{stateOf(a)} It’s reading what came in. This can take a few minutes on this computer.</p>}
          {a.state === 'waiting' && a.waits && <p>{stateOf(a)} <a href={a.waits} onClick={e => go(e, a!.waits!)}>See what it wants to do</a></p>}
          {a.state === 'stuck' && a.error && <p>{stateOf(a)} {a.error.error || 'The last run didn’t finish.'} <a href={`/workflows/runs/${enc(a.error.run)}`} onClick={e => go(e, `/workflows/runs/${enc(a!.error!.run)}`)}>See why</a></p>}</div>
        {a.agent && (
          <Facts rows={[['Works', whenWords(a.agent.starts)], ['Looks at', names(kinds.data?.looks, a.agent.looks)], ['Searches for', a.agent.search], ['May', names(kinds.data?.may, a.agent.may)], ['Asks first', a.agent.check ? 'Yes' : 'No'],
            ['Its notes', a.note && <a key="n" href={`/notes/${enc(a.note)}`} onClick={e => go(e, `/notes/${enc(a!.note)}`)}>All in one place</a>]]} />
        )}
        <section aria-label="What it did">
          <h2>What it did</h2>
          {a.times.length ? <ul className="fu-agenttimes">{a.times.slice(0, 30).map(t => <TimeLine key={t.run} id={id} t={t} reload={reload} />)}</ul>
            : <p>Nothing yet. Try it: it says what it would do, and does nothing.</p>}
        </section>
      </div>
      <DialogContainer onDismiss={() => setAsk(false)}>
        {ask && (
          <AlertDialog variant="destructive" title={`Delete “${a.title}”?`} primaryActionLabel="Delete" cancelLabel="Keep it" onPrimaryAction={() => void del(`/api/agents/${enc(id)}`).then(() => {
            told('Deleted.');
            navigate('/agents');
          }, oops)}>
            It stops working and its history goes. The to-dos, notes, events and drafts it made stay.
          </AlertDialog>
        )}
      </DialogContainer>
    </PlacePage>
  );
}
