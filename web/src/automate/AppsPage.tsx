// /apps - Fusion does things in this Mac's own apps when told to in plain words (/api/pilot, ADR-218): a box for what
// to do, the steps as they happen with one Stop, and what it needs before it can: turned on, and macOS's permission.
import {FormEvent, useState} from 'react';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {Switch} from '@react-spectrum/s2/Switch';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {post, put, useApi} from '../api';
import {ErrorNote, Loading} from '../components/Page';
import {useEvents} from '../events';
import {duration} from '../format';
import {List, PlacePage, Row, State} from '../place/parts';
import {Btn} from '../ui/fusion';
import './apps.css';

type Picks = 'own' | 'gemma' | 'connected';
type JobState = 'getting ready' | 'working' | 'asking' | 'done' | 'unsure' | 'stuck' | 'refused' | 'stopped';
interface Job {id: number; task: string; state: JobState; app: string; lines: {said: string; failed?: string}[]; says?: string; question?: [number, string]; began: number; took?: number}
export interface Apps {on: boolean; picks: Picks; mcp: boolean; works_here: boolean; allowed: boolean; sees: boolean; here: boolean; busy: boolean; own_ready: boolean; gemma_ready: boolean; jobs: Job[]}

const MODELS: {id: Picks; label: string; about: string}[] = [
  {id: 'own', label: 'Fusion’s own model', about: 'On this computer.'},
  {id: 'gemma', label: 'Gemma 4', about: 'On this computer. Lighter and quicker, and right much less often.'},
  {id: 'connected', label: 'The AI in Settings › AI', about: 'If that AI is online, it’s sent the names of what’s on the screen.'}
];
const TRY = ['Turn on dark mode', 'Make a new note that says Buy stamps', 'Open the Downloads folder in Finder'];
const SAYS: Record<JobState, [string, 'good' | 'wait' | 'bad' | 'off']> = {
  'getting ready': ['Getting ready', 'wait'], working: ['Working', 'wait'], asking: ['Asks you', 'wait'], done: ['Done', 'good'],
  unsure: ['Not sure', 'wait'], stuck: ['Didn’t manage', 'bad'], refused: ['You said no', 'off'], stopped: ['Stopped', 'off']
};
const oops = (e: any) => {
  ToastQueue.negative(e?.message || String(e));
};

function Steps({job}: {job: Job}) {
  return (
    <>
      {job.says && <p className="fu-appsays">{job.says}</p>}
      {job.lines.length > 0 && (
        <ol className="fu-appsteps">
          {job.lines.map((l, i) => <li key={i} data-failed={!!l.failed || undefined}>{l.said}{l.failed && <span>{l.failed}</span>}</li>)}
        </ol>
      )}
    </>
  );
}

export function AppsPage() {
  let {data, error, reload} = useApi<Apps>('/api/pilot');
  let [task, setTask] = useState('');
  let [busy, setBusy] = useState(false);
  useEvents(ev => ev?.type === 'pilot' && void reload());
  if (error) {
    return <PlacePage title="Use my apps"><ErrorNote error={error} /></PlacePage>;
  }
  if (!data) {
    return <PlacePage title="Use my apps"><Loading /></PlacePage>;
  }
  let st = data;
  let act = (f: () => Promise<unknown>) => {
    setBusy(true);
    return f().then(() => reload(), oops).finally(() => setBusy(false));
  };
  let start = (e: FormEvent) => {
    e.preventDefault();
    let say = task.trim();
    if (say) {
      void act(() => post('/api/pilot/do', {task: say}).then(() => setTask('')));
    }
  };
  let now = st.jobs.find(j => j.took == null);
  let past = st.jobs.filter(j => j !== now);
  let ready = st.on && st.allowed && st.here && st.works_here;
  let model = MODELS.find(m => m.id === st.picks) || MODELS[0];
  let toGet = (st.picks === 'own' && !st.own_ready) || (st.picks === 'gemma' && !st.gemma_ready);
  return (
    <PlacePage title="Use my apps" lead="Say what to do, and Fusion does it in the apps on this Mac: it opens them, presses their buttons and types.">
      {!st.works_here && <p className="fu-appnote" role="note">This works on a Mac. Fusion on this computer can’t use other apps.</p>}
      {st.works_here && !st.here && <p className="fu-appnote" role="note">You can watch and stop it from here. To ask for something, use Fusion on the Mac itself.</p>}
      {st.works_here && st.here && st.on && !st.allowed && (
        <div className="fu-appnote" role="note">
          <p>macOS asks before Fusion can press and type in other apps. Press Allow…, turn Fusion on under Accessibility, then come back here.</p>
          <Btn small primary disabled={busy} onPress={() => act(() => post('/api/pilot/allow'))}>Allow…</Btn>
        </div>
      )}

      {ready && !now && (
        <form className="fu-appask" onSubmit={start}>
          <TextField label="What should Fusion do?" value={task} onChange={setTask} autoFocus size="L"
            description={toGet ? 'The first time, a model is downloaded to this computer. That takes a few minutes.' : 'Keep your hands off the mouse until it’s done. Esc stops it.'} />
          <Btn type="submit" primary disabled={busy || !task.trim()}>Do it</Btn>
          {!st.jobs.length && <div className="fu-apptry" role="group" aria-label="Things to try">{TRY.map(t => <Btn key={t} small onPress={() => setTask(t)}>{t}</Btn>)}</div>}
        </form>
      )}

      {now && (
        <section className="fu-appnow" aria-label="Happening now" aria-live="polite">
          <header><h2>{now.task}</h2><State tone={SAYS[now.state][1]}>{SAYS[now.state][0]}{now.app && now.state === 'working' ? ` in ${now.app}` : ''}</State>
            <Btn primary={!now.question} onPress={() => act(() => post('/api/pilot/stop'))}>Stop</Btn></header>
          <Steps job={now} />
          {now.question && (
            <div className="fu-appquestion">
              <p>{now.question[1]}</p>
              <Btn primary disabled={busy} onPress={() => act(() => post(`/api/approvals/${now!.question![0]}/answer`, {approve: true}))}>Yes, do it</Btn>
              <Btn disabled={busy} onPress={() => act(() => post(`/api/approvals/${now!.question![0]}/answer`, {approve: false}))}>No</Btn>
            </div>
          )}
        </section>
      )}

      {past.length > 0 && (
        <List title="Done before" note="Kept until Fusion is closed">
          {past.map(j => (
            <Row key={j.id} icon="automate" title={j.task} meta={[j.app, j.took != null && duration(j.took)].filter(Boolean).join(' · ')}
              end={<State tone={SAYS[j.state][1]}>{SAYS[j.state][0]}</State>}>
              {(j.lines.length > 0 || j.says) && <Steps job={j} />}
            </Row>
          ))}
        </List>
      )}

      {st.works_here && (
        <List title="How it works">
          <Row title="Let Fusion use my apps" meta="It’s good at short tasks in one app. It checks before it says it’s done, and says when it isn’t sure. It can still be wrong: have a look after. It asks you before it sends, buys or deletes anything, and it never reads or fills in a password. What’s on the screen isn’t kept."
            end={<Switch aria-label="Let Fusion use my apps" isSelected={st.on} isDisabled={busy || !st.here} onChange={on => act(() => put('/api/pilot/settings', {on}))} />} />
          {st.on && st.allowed && !st.sees && (
            <Row title="See buttons that have no name" meta="Some apps don’t say what a button is. With macOS’s permission to see the screen, Fusion reads the words on it and knows common icons. The picture never leaves this computer and isn’t kept."
              end={<Btn small disabled={busy || !st.here} onPress={() => act(() => post('/api/recorder/ask', {kind: 'screen'}))}>Allow…</Btn>} />
          )}
          <Row title="What decides each step" meta={model.about}
            end={(
              <Picker aria-label="What decides each step" selectedKey={st.picks} isDisabled={busy || !st.here} onSelectionChange={k => act(() => put('/api/pilot/settings', {picks: String(k)}))}>
                {MODELS.map(m => <PickerItem key={m.id} id={m.id}>{m.label}</PickerItem>)}
              </Picker>
            )} />
          <Row title="Let connected AI apps ask too" meta="Claude, Cursor and others that use Fusion’s own MCP token. You’re asked before each task begins, and again before anything is sent, bought or deleted."
            end={<Switch aria-label="Let connected AI apps ask too" isSelected={st.on && st.mcp} isDisabled={busy || !st.here || !st.on} onChange={mcp => act(() => put('/api/pilot/settings', {mcp}))} />} />
        </List>
      )}
    </PlacePage>
  );
}
