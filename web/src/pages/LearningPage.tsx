// Learning (ADR-103, ADR-126): Fusion learning from your corrections, one loop per model it trains (faces, voices,
// pictures, search by meaning, reranking, the speech model, the cheap model). Each turn freezes your corrections in a
// dataset version, trains a model, and scores it against what is in use on corrections it never saw. Fusion uses it
// only when it is better, after your OK unless you let it switch by itself, and one click rolls it back. The loops run
// by themselves (the cheap model's only when you turn it on: it costs money).
import {useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {DialogTrigger} from '@react-spectrum/s2/Dialog';
import {Switch} from '@react-spectrum/s2/Switch';
import {NumberField} from '@react-spectrum/s2/NumberField';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {Text} from '@react-spectrum/s2/Text';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {post, put, useApi} from '../api';
import {plural, dateTime} from '../format';
import {navigate} from '../router';
import {TeachAskDialog} from '../components/AskTeach';
import {Night, type NightView} from '../components/Night';
import {ErrorNote, Facts, Loading, Page, PageHeader, Section, Stat} from '../components/Page';

type Settings = {auto: boolean; every: number; switch: 'ask' | 'auto'; min_gain: number; runs_a_day: number; days: number; where: string};
type Run = {
  id: number; kind: string; why: string; state: string; corrections: number; new: number;
  dataset: string | null; version: number | null; candidate: string | null; current: string | null;
  base_score: number | null; current_score: number | null; candidate_score: number | null; gain: number | null;
  note: string | null; decided_by: string | null; started: number; ended: number | null; can: string[];
};
export type Loop = {
  kind: string; title: string; question: string; metric: string; correct_where: string; training: number | null;
  settings: Settings; in_use: string | null;
  in_use_score: number | null; corrections: number; new: number; dataset: string; correct_at: string;
  last: Run | null; waiting: number | null; can_roll_back: boolean; next: string; runs?: Run[];
};
export type Overview = {night: NightView; loops: Loop[]; elsewhere: {kind: string; title: string; at: string; note: string}[]};

export const STATE: Record<string, string> = {
  waiting: 'Better: waiting for your OK',
  switched: 'In use',
  kept: 'Not used',
  rolled_back: 'Rolled back',
  stopped: 'Stopped by its budget',
  failed: 'Failed',
  no_new: 'Nothing new to learn from',
  needs_corrections: 'Needs more corrections',
  needs_setup: 'Needs setting up',
  training: 'Training',
  running: 'Running'
};

// loops that train away from this computer's process, and where they can
const AWAY: Record<string, string> = {
  speech: 'sandbox (Fusion\'s VM), node:<id> or plugin:<id>',
  cheap: 'plugin:<id> (a fine-tuning plugin); empty for the first one'
};

const score = (x: number | null | undefined) => (x === null || x === undefined ? '–' : x.toFixed(3));
const signed = (x: number | null | undefined) => (x === null || x === undefined ? '–' : `${x >= 0 ? '+' : ''}${x.toFixed(3)}`);
const when = (t: number) => dateTime(t);

function link(href: string, label: string) {
  return <a href={href} onClick={e => { e.preventDefault(); navigate(href); }}>{label}</a>;
}

export default function LearningPage() {
  let all = useApi<Overview>('/api/learning');
  return (
    <Page width="wide">
      <PageHeader title="Learning"
        description={<>Fusion learns from your corrections, one loop per model it trains. Each turn freezes them in a dataset version, trains a model and scores it against what is in use on corrections it never saw. It is used only when it is better, after your OK unless you let it switch by itself, and one click rolls it back. The loops run by themselves; the cheap model's runs only when you turn it on, because fine-tuning it costs money.</>} />
      <ErrorNote error={all.error} onRetry={all.reload} />
      {all.loading && !all.data ? <Loading /> : all.data && (
        <>
          <Night night={all.data.night} reload={all.reload} />
          {all.data.loops.map(l => <LoopCard key={l.kind} loop={l} reload={all.reload} />)}
          {all.data.elsewhere.length > 0 && (
            <Section title="Learning elsewhere for now" attn="low" label="Elsewhere">
              <ul className="fu-muted">
                {all.data.elsewhere.map(e => <li key={e.kind}>{link(e.at, e.title)}: {e.note}.</li>)}
              </ul>
            </Section>
          )}
        </>
      )}
    </Page>
  );
}

function LoopCard({loop, reload}: {loop: Loop; reload: () => void}) {
  let [busy, setBusy] = useState('');
  let [open, setOpen] = useState(false);
  let history = useApi<Loop>(open ? `/api/learning/${loop.kind}?limit=20` : null);
  let act = async (key: string, f: () => Promise<Run | any>, ok: (r: any) => string) => {
    setBusy(key);
    try {
      let r = await f();
      ToastQueue.positive(ok(r), {timeout: 8000});
      reload();
      history.reload();
    } catch (e: any) {
      ToastQueue.negative(e.message, {timeout: 10000});
    } finally {
      setBusy('');
    }
  };
  let set = (change: Partial<Settings>) => act('settings', () => put(`/api/learning/${loop.kind}`, change), () => 'Saved');
  let last = loop.last;
  let lower = loop.title.toLowerCase();
  return (
    <Section title={loop.title} label={`${loop.title} loop`}
      description={<>{loop.kind === 'ask'
        ? <>Corrections: requests you pick from your conversations in {link(loop.correct_at, loop.correct_where)}. It practises on requests made from Fusion’s own actions too.</>
        : loop.kind === 'agent' ? <>Corrections: the steps you showed it and put right on {link(loop.correct_at, loop.correct_where)}. It practises on an invented computer too.</>
        : <>Corrections: your answers to “{loop.question}” on {link(loop.correct_at, loop.correct_where)}.</>} Each turn is a version of the {link(`/datasets/${loop.dataset}`, loop.dataset)} dataset, scored on {loop.metric}.</>}
      actions={
        <ButtonGroup>
          {loop.waiting !== null && (
            <>
              <Button variant="accent" isPending={busy === 'switch'}
                onPress={() => act('switch', () => post(`/api/learning/runs/${loop.waiting}/switch`), r => `${lower} use ${r.candidate} now`)}>
                <Text>Use it</Text>
              </Button>
              <Button variant="secondary" isPending={busy === 'keep'}
                onPress={() => act('keep', () => post(`/api/learning/runs/${loop.waiting}/keep`), () => 'Kept what is in use')}>
                <Text>Keep what is in use</Text>
              </Button>
            </>
          )}
          {loop.can_roll_back && (
            <Button variant="secondary" isPending={busy === 'rollback'}
              onPress={() => act('rollback', () => post(`/api/learning/${loop.kind}/rollback`), r => `Rolled back: ${r.note?.split('; ').pop() ?? ''}`)}>
              <Text>Roll back</Text>
            </Button>
          )}
          {loop.kind === 'ask' && (
            <DialogTrigger>
              <Button variant="secondary"><Text>Pick requests</Text></Button>
              <TeachAskDialog onDone={reload} />
            </DialogTrigger>
          )}
          {loop.kind === 'face' && loop.corrections === 0 && (
            <Button variant="secondary" isPending={busy === 'demo'}
              onPress={() => act('demo', () => post('/api/learning/demo', {kind: 'face'}), () => 'Invented 48 faces of 6 people and answered 100 pairs. Press Run now.')}>
              <Text>Try it on invented faces</Text>
            </Button>
          )}
          <Button variant={loop.waiting !== null ? 'secondary' : 'accent'} isPending={busy === 'run'}
            onPress={() => act('run', () => post(`/api/learning/${loop.kind}/run`), r => `${STATE[r.state] ?? r.state}: ${r.note ?? ''}`)}>
            <Text>Run now</Text>
          </Button>
        </ButtonGroup>
      }>
      <div style={{display: 'flex', gap: 32, flexWrap: 'wrap', marginBlockEnd: 16}}>
        <Stat label="In use" value={loop.in_use ?? 'the model as it is'} detail={loop.in_use_score !== null ? `scores ${score(loop.in_use_score)} on held-out corrections` : undefined} />
        <Stat label="Corrections" value={loop.corrections} detail={`${loop.new} new since the last training`} />
        <Stat label="Next turn" value={loop.settings.auto ? 'By itself' : 'By hand'} detail={loop.next} />
      </div>
      {last ? (
        <div className="fu-well" style={{marginBlockEnd: 12}}>
          <Facts items={[
            ['Last turn', `${STATE[last.state] ?? last.state} · ${when(last.started)} · ${last.why === 'auto' ? 'by itself' : last.why === 'night' ? 'at night' : last.why === 'flow' ? 'from a workflow' : 'by hand'}`],
            ['Learnt from', last.version ? <>{plural(last.corrections, 'correction')} ({last.new} new), version {last.version} of {link(`/datasets/${last.dataset}`, last.dataset ?? '')}</> : `${plural(last.corrections, 'correction')} (${last.new} new)`],
            ['Held-out score', last.candidate ? <>model as it is {score(last.base_score)} · in use {score(last.current_score)} · new {score(last.candidate_score)} (<b>{signed(last.gain)}</b>)</> : null],
            ['Trained', last.candidate],
            ['Why', last.note]
          ]} />
        </div>
      ) : (
        <p className="fu-muted">No turns yet. {loop.kind === 'ask' ? 'Pick a few requests' : loop.kind === 'agent' ? <>Record a task on {link(loop.correct_at, loop.correct_where)}</> : <>Make a few dozen corrections on {link(loop.correct_at, loop.correct_where)}</>}, then press Run now.</p>
      )}
      <details onToggle={e => setOpen((e.target as HTMLDetailsElement).open)}>
        <summary>Settings and history</summary>
        <div style={{display: 'flex', gap: 16, flexWrap: 'wrap', alignItems: 'end', marginBlock: 12}}>
          <Switch isSelected={loop.settings.auto} onChange={v => set({auto: v})}>Run by itself</Switch>
          <NumberField label="New corrections to start a turn" minValue={1} value={loop.settings.every}
            onChange={v => Number.isFinite(v) && v !== loop.settings.every && set({every: v})} />
          <Picker label="When it is better" selectedKey={loop.settings.switch}
            onSelectionChange={k => k && k !== loop.settings.switch && set({switch: k as 'ask' | 'auto'})}>
            <PickerItem id="ask">Wait for my OK</PickerItem>
            <PickerItem id="auto">Use it at once</PickerItem>
          </Picker>
          <NumberField label="Better by at least" minValue={0} maxValue={1} step={0.005} value={loop.settings.min_gain}
            onChange={v => Number.isFinite(v) && v !== loop.settings.min_gain && set({min_gain: v})} />
          <NumberField label="Trainings a day, at most" minValue={0} value={loop.settings.runs_a_day}
            onChange={v => Number.isFinite(v) && v !== loop.settings.runs_a_day && set({runs_a_day: v})} />
          <NumberField label="Or after this many days, with any new" minValue={0} maxValue={365} value={loop.settings.days}
            onChange={v => Number.isFinite(v) && v !== loop.settings.days && set({days: v})} />
          {AWAY[loop.kind] && (
            <TextField label="Trains on" description={AWAY[loop.kind]} defaultValue={loop.settings.where}
              onBlur={e => {
                let v = (e.target as HTMLInputElement).value.trim();
                if (v !== loop.settings.where) set({where: v});
              }} />
          )}
        </div>
        {history.data?.runs && (
          <table className="fu-table">
            <thead><tr><th>When</th><th>How it ended</th><th>Corrections</th><th>Version</th><th>Model as it is</th><th>In use</th><th>New</th><th>Gain</th><th><span className="fu-sr-only">Actions</span></th></tr></thead>
            <tbody>
              {history.data.runs.map(r => (
                <tr key={r.id} title={r.note ?? ''}>
                  <td>{when(r.started)}</td>
                  <td>{STATE[r.state] ?? r.state}</td>
                  <td>{r.corrections} ({r.new} new)</td>
                  <td>{r.version ?? '–'}</td>
                  <td>{score(r.base_score)}</td>
                  <td>{score(r.current_score)}</td>
                  <td>{score(r.candidate_score)}</td>
                  <td>{signed(r.gain)}</td>
                  <td>
                    {r.can.includes('switch') && r.id !== loop.waiting && (
                      <Button variant="secondary" size="S" isPending={busy === `use-${r.id}`}
                        onPress={() => act(`use-${r.id}`, () => post(`/api/learning/runs/${r.id}/switch`), x => `${lower} use ${x.candidate} now`)}>
                        <Text>Use this one</Text>
                      </Button>
                    )}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
      </details>
    </Section>
  );
}
