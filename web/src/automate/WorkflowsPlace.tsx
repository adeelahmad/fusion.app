// /workflows - Automate: what waits for your OK, then every workflow with its steps, whether it's on, and how it went;
// the one picked has a card: its steps with their counts, its last runs, what starts it, its limits, costs and versions.
import {useEffect, useRef, useState} from 'react';
import {AlertDialog} from '@react-spectrum/s2/AlertDialog';
import {DialogContainer} from '@react-spectrum/s2/Dialog';
import {SearchField} from '@react-spectrum/s2/SearchField';
import {Switch} from '@react-spectrum/s2/Switch';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {del, patch, post, useApi} from '../api';
import {ErrorNote, Loading} from '../components/Page';
import {useEvents} from '../events';
import {EngineOff} from '../flows/bits';
import {
  FlowDef, flowName, FlowNodeDef, FlowOne, FlowSummary, loadSteps, runActive, runState, startsWords, StepSpec, stepTitle, takesWords, tally, triggerWords
} from '../flows/model';
import {RunDialog} from '../flows/RunDialog';
import {SpendBadge} from '../flows/Spend';
import {ago, dateTime, plural} from '../format';
import {EngineDialog, NewFlowDialog} from '../pages/FlowsPage';
import {Act, CardHead, Facts, Fold, List, PlacePage, Row, State, usePicked} from '../place/parts';
import {Waiting} from '../review/ReviewPage';
import {navigate} from '../router';
import {countsChanged} from '../shell/counts';
import {Line, LineIcon} from '../shell/icons';
import {useIntent} from '../spotlight/intent';
import {go} from '../shell/Shell';
import './automate.css';

const enc = encodeURIComponent;
const pageOf = (id: string) => `/workflows/${enc(id)}`;

const ICONS: [RegExp, LineIcon][] = [
  [/transcri|speech|audio|sound|voice\.|vad|whisper/, 'mic'], [/face|people|person|speaker|voice/, 'people'], [/^flow\.approve|approve/, 'check'],
  [/^flow\.|^control\./, 'automate'], [/mail/, 'mail'], [/dataset|^data\.|table/, 'data'], [/video|shot|frame/, 'video'], [/^image|picture|detect|caption|look/, 'picture'],
  [/graph|graph\./, 'share'], [/index|search|embed|find/, 'search'], [/notify/, 'bell'], [/store|folder|file/, 'folder'], [/^http|web|url/, 'web'], [/tag/, 'tag'],
  [/llm|ai\.|chat|prompt/, 'assistant'], [/^out\.|send|export/, 'share'], [/doc|text|ocr|read/, 'doc']
];
const iconOf = (kind: string): LineIcon => ICONS.find(([r]) => r.test(kind))?.[1] || 'bolt';

/** The steps in the order they run (what feeds a step comes before it), without the ones that only bring files in. */
export function inOrder(def: FlowDef): FlowNodeDef[] {
  let left = [...def.nodes];
  let done = new Set<string>();
  let out: FlowNodeDef[] = [];
  let feeds = (id: string) => def.edges.filter(e => e.to.split('.')[0] === id).map(e => e.from.split('.')[0]);
  while (left.length) {
    let i = Math.max(0, left.findIndex(n => feeds(n.id).every(f => done.has(f) || !def.nodes.some(x => x.id === f))));
    let [n] = left.splice(i, 1);
    done.add(n.id);
    out.push(n);
  }
  let real = out.filter(n => !n.step.startsWith('source.'));
  return real.length ? real : out;
}

function useSpecs() {
  let [specs, set] = useState<Map<string, StepSpec>>(new Map());
  useEffect(() => {
    loadSteps().then(s => set(new Map(s.map(x => [x.kind, x]))), () => {});
  }, []);
  return specs;
}

/** A workflow's first steps, as chips joined by a line. */
function Steps({id, specs}: {id: string; specs: Map<string, StepSpec>}) {
  let one = useApi<FlowOne>(`/api/flows/${enc(id)}`);
  let nodes = one.data ? inOrder(one.data.flow) : [];
  if (!nodes.length) {
    return null;
  }
  return (
    <ol className="fu-flowsteps" aria-label="Its steps">
      {nodes.slice(0, 4).map(n => <li key={n.id}><span><Line name={iconOf(n.step)} size={16} />{stepTitle(specs.get(n.step), n).replace(/\s*\(.*\)$/, '')}</span></li>)}
      {nodes.length > 4 && <li><span>{`${nodes.length - 4} more`}</span></li>}
    </ol>
  );
}

const done = (f: FlowSummary) => {
  let last = f.last_run;
  return last ? `Last run ${ago(last.created)}, ${runState(last.state).toLowerCase()}` : '';
};

/** What starts it, as one sentence. */
const starts = (f: FlowSummary) => startsWords(f.triggers).split('; ').map((w, i) => (i ? w[0].toLowerCase() + w.slice(1) : w)).join(', ');

/** What the watcher does for the built-in transcription, in a few words. */
function live(f: FlowSummary) {
  if (!f.live) {
    return '';
  }
  let queued = Number(f.live.nodes?.transcribe?.queued || 0);
  return !f.live.watching ? 'The watcher isn’t running' : [f.live.paused ? 'Watching, paused' : `Watching ${plural(Number(f.live.nodes?.watched_folders?.folders || 0), 'folder')}`, queued ? `${queued.toLocaleString()} waiting` : ''].filter(Boolean).join(', ');
}

function useTurn(reload: () => void) {
  return async (f: FlowSummary, on: boolean) => {
    try {
      await patch(`/api/flows/${enc(f.id)}`, {enabled: on});
      ToastQueue.positive(on ? `${flowName(f)} is on` : `${flowName(f)} is off. It runs only when you start it.`, {timeout: 3500});
      reload();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    }
  };
}

const store = 'workflow.open';
const first = ['runs'];

function FlowCard({f, specs, runner, onRun, onDelete}: {f: FlowSummary; specs: Map<string, StepSpec>; runner: boolean; onRun: () => void; onDelete: () => void}) {
  let one = useApi<FlowOne>(f.broken ? null : `/api/flows/${enc(f.id)}`);
  let def = one.data?.flow;
  let runs = one.data?.runs || [];
  let name = flowName(f);
  let edit = `${pageOf(f.id)}/edit`;
  let link = (href: string, text: string) => <a className="fu-link" href={href} onClick={e => go(e, href)}>{text}</a>;
  let copy = async () => {
    try {
      let r = await post<{flow: {id: string}}>(`/api/flows/${enc(f.id)}/clone`, {title: `${name} (copy)`});
      ToastQueue.positive('Copy made. It stays off until you turn it on.', {timeout: 4000});
      navigate(`${pageOf(r.flow.id)}/edit`);
    } catch (e: any) {
      ToastQueue.negative(`The copy wasn’t made: ${e.message}`);
    }
  };
  // how many files each step finished in the runs shown
  let count = (node: string) => runs.reduce((n, r) => n + (r.counts?.[node]?.done || 0), 0);
  let words = (n: FlowNodeDef) => specs.get(n.step)?.doc?.split(/(?<=\.)\s/)[0] || n.step;
  let failed = (r: {counts: any}) => tally(r.counts).states.failed || 0;
  let trouble = runs.filter(r => r.state === 'failed' || failed(r)).length;
  let when = (def?.triggers || f.triggers || []).filter(t => t !== 'manual');
  let lim = def?.limits;
  let history = one.data?.history || [];
  let bad = f.problems.length;
  return (
    <>
      <CardHead type={f.builtin ? 'Built-in workflow' : 'Workflow'} title={name}
        meta={<>{f.runs_by === 'watcher' ? 'Runs when a recording arrives' : f.enabled || f.builtin ? starts(f) : 'Off: it runs only when you start it'} <SpendBadge flow={f.id} /></>}>
        <Act main icon="automate" href={edit}>{f.builtin ? 'See the canvas' : 'Open the canvas'}</Act>
        <Act icon="play" disabled={!runner || !!bad} onPress={onRun}>Run on files</Act>
        {!f.broken && <Act icon="folder" onPress={copy}>Make a copy</Act>}
        <Act icon="doc" href={pageOf(f.id)}>Its page</Act>
        {!f.builtin && <Act icon="close" onPress={onDelete}>Delete</Act>}
      </CardHead>
      {bad > 0 && <p className="fu-flowbad">{f.broken ? `Its file can’t be read: ${f.problems[0].message}. Fix ${f.path || 'the file'}, or open it and save it again.` : `${plural(bad, 'problem')}: ${f.problems[0].message}. Open the canvas to fix it.`}</p>}
      {def && (
        <ol className="fu-stepline" aria-label="Its steps">
          {inOrder(def).map(n => (
            <li key={n.id}><i aria-hidden><Line name={iconOf(n.step)} size={20} /></i><div><b>{stepTitle(specs.get(n.step), n).replace(/\s*\(.*\)$/, '')}</b><span>{words(n)}</span></div>{count(n.id) > 0 && <em><span className="fu-sr-only">Done: </span>{count(n.id).toLocaleString()}</em>}</li>
          ))}
        </ol>
      )}
      <div className="fu-folds">
        <Fold store={store} first={first} id="runs" title="Last runs" note={runs.length ? `${plural(runs.length, 'run')}${trouble ? `, ${trouble} with something failed` : ''}` : 'None yet'}>{() => (runs.length
          ? <ul className="fu-plainlist">{runs.slice(0, 5).map(r => <li key={r.id}>{link(`/workflows/runs/${enc(r.id)}`, dateTime(r.created))}{`, ${runState(r.state).toLowerCase()}`}{failed(r) ? `, ${failed(r).toLocaleString()} failed` : ''}{r.error ? `: ${r.error}` : ''}</li>)}<li>{link(`/workflows/runs?flow=${enc(f.id)}`, 'All its runs')}</li></ul>
          : <p>{f.runs_by === 'watcher' ? 'The watcher runs this one itself: see Queue and logs in Settings.' : 'It hasn’t run yet.'}</p>)}</Fold>
        <Fold store={store} first={first} id="starts" title="Starts when" note={f.runs_by === 'watcher' ? 'A recording arrives' : when.length ? when.map(t => triggerWords(t)).join(', ') : 'You start it'}>{() => (
          <Facts rows={[['Takes', takesWords(f.takes).replace(/^Takes /, '')], ['Starts', when.map(t => triggerWords(t, k => specs.get(k)?.title || k)).join('; ') || 'By hand']]} />)}</Fold>
        <Fold store={store} first={first} id="limits" title="Limits" note={lim?.max_running ? `${lim.max_running} at once` : 'None'}>{() => (
          <><Facts rows={[['At once', lim?.max_running || 'As many as the computer can take'], ['Priority', lim?.priority]]} />{!f.builtin && <p>{link(edit, 'Change them on the canvas')}</p>}</>)}</Fold>
        <Fold store={store} first={first} id="costs" title="Costs" note={def?.budget?.max_cost ? `At most ${def.budget.max_cost} ${def.budget.currency || ''} a run` : 'No budget set'}>{() => <p>{`Spent in the runs above: ${runs.reduce((n, r) => n + (r.spent || 0), 0).toFixed(2)}. `}{link('/settings/costs', 'All costs and budgets')}</p>}</Fold>
        <Fold store={store} first={first} id="versions" title="Versions" note={f.version != null ? `Version ${f.version}` : ''}>{() => (history.length
          ? <ul className="fu-plainlist">{history.slice(-6).reverse().map(h => <li key={h.version}>{link(`${edit}?version=${h.version}`, `Version ${h.version}`)}{`, ${ago(h.at)}`}</li>)}</ul> : <p>No earlier version.</p>)}</Fold>
        <Fold store={store} first={first} id="about" title="Its id and size" note={f.id}>{() => (
          <Facts rows={[['Id', <code key="id">{f.id}</code>], ['Steps', f.nodes], ['Connections', f.edges], ['File', f.path]]} />)}</Fold>
        <Fold store={store} first={first} id="hook" title="Webhook">{() => <p>An address another program calls to start this workflow. {link(pageOf(f.id), 'Make one')}</p>}</Fold>
      </div>
    </>
  );
}

export default function WorkflowsPlace() {
  let list = useApi<{flows: FlowSummary[]; runner: boolean}>('/api/flows');
  let specs = useSpecs();
  let [q, setQ] = useState('');
  let [making, setMaking] = useState(false);
  // (?engine opens Engine settings: the System page's Workflow engine links here)
  let [engine, setEngine] = useState(() => new URLSearchParams(window.location.search).has('engine'));
  let [dialog, setDialog] = useState<{what: 'run' | 'delete'; f: FlowSummary} | null>(null);
  let timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  useEvents(ev => {
    if (ev?.type === 'flow.run' && !timer.current) {
      timer.current = setTimeout(() => {
        timer.current = null;
        list.reload();
      }, 800);
    }
  });
  useEffect(() => () => {
    timer.current && clearTimeout(timer.current);
  }, []);
  let reload = () => {
    list.reload();
    countsChanged();
  };
  let turn = useTurn(reload);
  let flows = list.data?.flows || [];
  let runner = list.data?.runner ?? true;
  // (asked for in the box that finds everything)
  useIntent(['new-workflow', 'run'], i => {
    let it = flows.find(f => f.id === i.flow);
    if (i.do === 'run') {
      it && setDialog({what: 'run', f: it});
    } else {
      setMaking(true);
    }
  }, !!list.data);
  let has = (f: FlowSummary) => `${flowName(f)} ${f.id}`.toLowerCase().includes(q.trim().toLowerCase());
  // yours first, then the built-in ones; the ones that don't run by themselves last
  let rows = [...flows.filter(f => !f.builtin), ...flows.filter(f => f.builtin)].filter(has);
  let picked = usePicked(rows, f => f.id);
  let own = rows.filter(f => !f.builtin);
  let builtin = rows.filter(f => f.builtin);
  let f = picked.current;
  let row = (f: FlowSummary) => {
    let name = flowName(f);
    let bad = f.problems.length;
    let when = f.runs_by === 'watcher' ? live(f) || 'When a recording arrives' : starts(f);
    return (
      <Row key={f.id} title={name} current={picked.is(f)} onPick={() => picked.pick(f)}
        meta={<>{[when, done(f)].filter(Boolean).join('. ')}{f.last_run && runActive(f.last_run.state) ? <> <State tone="good">Now</State></> : null}{bad ? <> <State tone="bad">{plural(bad, 'problem')}</State></> : null}</>}
        end={f.builtin ? <State tone={f.enabled === false ? 'off' : 'good'}>{f.enabled === false ? 'Off' : 'On'}</State>
          : f.broken ? null : <Switch aria-label={`${name} runs by itself`} isSelected={!!f.enabled} onChange={on => turn(f, on)} />}>
        {!f.broken && <Steps id={f.id} specs={specs} />}
      </Row>
    );
  };
  return (
    <PlacePage title="Workflows" lead="What Fusion does with your files, step by step." about={f ? flowName(f) : undefined} onClose={picked.clear}
      actions={<><Act icon="tune" onPress={() => setEngine(true)}>Engine settings</Act><Act main icon="add" onPress={() => setMaking(true)}>New workflow</Act></>}
      details={f ? <FlowCard key={f.id} f={f} specs={specs} runner={runner} onRun={() => setDialog({what: 'run', f})} onDelete={() => setDialog({what: 'delete', f})} /> : null}>
      {!runner && <EngineOff />}
      <Waiting part="approvals" title="Waiting for you" onAnswered={reload} />
      <ErrorNote error={list.error} onRetry={list.reload} />
      {flows.length > 6 && <SearchField aria-label="Find a workflow" placeholder="Find a workflow" value={q} onChange={setQ} styles={style({width: 'full'})} />}
      {!list.data && list.loading && <Loading />}
      {list.data && (
        <>
          <List title="Your workflows" actions={<a className="fu-link" href="/marketplace" onClick={e => go(e, '/marketplace')}>Start from an example</a>}
            empty={own.length ? undefined : <p>{q.trim() ? 'None of yours has those words.' : 'None yet. Make a copy of a built-in one to change it, or start a new one.'}</p>}>{own.map(row)}</List>
          {(builtin.length > 0 || !q.trim()) && <List title="Built in" note={builtin.length}>{builtin.map(row)}</List>}
        </>
      )}
      <DialogContainer onDismiss={() => setMaking(false)}>{making && <NewFlowDialog flows={flows} />}</DialogContainer>
      <DialogContainer onDismiss={() => setEngine(false)}>{engine && <EngineDialog />}</DialogContainer>
      <DialogContainer onDismiss={() => setDialog(null)}>
        {dialog?.what === 'run' ? <RunDialog flow={dialog.f.id} name={flowName(dialog.f)} builtin={dialog.f.builtin} />
          : dialog?.what === 'delete' ? (
            <AlertDialog variant="destructive" title={`Delete ${flowName(dialog.f)}?`} primaryActionLabel="Delete" cancelLabel="Keep it"
              onPrimaryAction={async () => {
                try {
                  await del(`/api/flows/${enc(dialog!.f.id)}`);
                  ToastQueue.positive(`${flowName(dialog!.f)} deleted. Its file is kept in the history.`, {timeout: 4000});
                  picked.clear();
                  reload();
                } catch (e: any) {
                  ToastQueue.negative(e.message);
                }
              }}>
              {`It stops running and its file moves into the history (flows/.history/${dialog.f.id}/), so nothing is lost. Its runs stay listed.`}
            </AlertDialog>
          ) : null}
      </DialogContainer>
    </PlacePage>
  );
}
