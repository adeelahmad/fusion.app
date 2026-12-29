// Pausing this node's work, another node's, or every node's: everything it does in the background (transcription,
// workflows, indexing, copies). Pause: it all stops within seconds, what it did is kept and the memory goes back to
// the computer. Pause after current work: the files it's on finish first. Resume carries on from there.
import {useEffect, useReducer} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Button} from '@react-spectrum/s2/Button';
import {Header, Heading, Menu, MenuItem, MenuSection, MenuTrigger} from '@react-spectrum/s2/Menu';
import {Text} from '@react-spectrum/s2/Text';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import Pause from '@react-spectrum/s2/icons/Pause';
import PauseCircle from '@react-spectrum/s2/icons/PauseCircle';
import Play from '@react-spectrum/s2/icons/Play';
import {get, post, useApi} from '../api';
import {useEvents} from '../events';
import {ago} from '../format';
import {useEase} from './Ease';

export interface PauseStatus {
  paused: boolean;
  mode?: 'finish' | 'now';
  state?: 'pausing' | 'paused';
  since?: number;
  by?: string;
  going?: string[];
  queued?: number;
  /** What Fusion takes of the computer's memory now, and the models still loaded (while paused). */
  memory_mb?: number;
  models?: string[];
}
export interface PauseNode {id: string; name: string; status: string; version?: string; can_pause: boolean; paused: PauseStatus; /** What it's told once it can be reached. */ waiting?: 'pause' | 'resume' | null}
export interface PauseOverview {here: {name: string; paused: PauseStatus}; nodes: PauseNode[]}
interface Result {node: string; name: string; paused?: PauseStatus; error?: string; waiting?: boolean}

// One copy for the whole app (the side panel, the banner, the Nodes page), kept fresh: on pause events, as
// runs end (a pause to finish settles then), every few seconds while something is finishing, else slowly.
let data: PauseOverview | null = null;
const subscribers = new Set<() => void>();
let timer: ReturnType<typeof setTimeout> | null = null;
let loading: Promise<void> | null = null;

function load(): Promise<void> {
  if (!loading) {
    loading = get<PauseOverview>('/api/pause').then(d => {
      data = d;
      subscribers.forEach(f => f());
    }, () => {}).finally(() => {
      loading = null;
      schedule();
    });
  }
  return loading;
}

function schedule() {
  if (timer) {
    clearTimeout(timer);
  }
  timer = null;
  if (!subscribers.size) {
    return;
  }
  // (its memory going back is worth seeing too)
  let settling = data && [data.here.paused, ...data.nodes.map(n => n.paused)].some(p => p.paused && (p.state === 'pausing' || p.models?.length));
  timer = setTimeout(load, settling ? 3000 : 20000);
}

export function usePause() {
  let [, rerender] = useReducer((x: number) => x + 1, 0);
  useEffect(() => {
    subscribers.add(rerender);
    if (!data) {
      load();
    } else {
      schedule();
    }
    return () => {
      subscribers.delete(rerender);
      if (!subscribers.size && timer) {
        clearTimeout(timer);
        timer = null;
      }
    };
  }, []);
  return {data, reload: load};
}

/** Keeps the shared copy current from the event stream (mounted once, in the side panel). */
function useLiveUpdates() {
  useEvents(ev => {
    if (ev.type === 'pause' || ev.type === 'node.status' || ev.type === 'watch.done' || ev.type === 'watch.run') {
      load();
    }
  });
}

function names(results: Result[]) {
  let ok = results.filter(r => !r.error).map(r => (r.node === 'here' ? `${r.name} (this node)` : r.name));
  return ok.length > 2 ? `${ok.slice(0, -1).join(', ')} and ${ok[ok.length - 1]}` : ok.join(' and ');
}

/** Pause or resume: `where` is here, everywhere, or a node's id. Says how it went. */
export async function act(what: 'finish' | 'now' | 'resume', where: string) {
  try {
    let r = what === 'resume'
      ? await post<{results: Result[]}>('/api/pause/resume', {where})
      : await post<{results: Result[]}>('/api/pause', {mode: what, where});
    let errors = r.results.filter(x => x.error).map(x => x.error!);
    let done = names(r.results.filter(x => !x.waiting));
    let later = names(r.results.filter(x => x.waiting));
    if (done) {
      let verb = what === 'resume' ? 'Resumed' : what === 'now' ? 'Pausing' : 'Pausing after current work';
      ToastQueue.positive(`${verb}: ${done}`, {timeout: 4000});
    }
    if (later) {
      ToastQueue.info(`Can't reach ${later} now. It will ${what === 'resume' ? 'resume' : 'pause'} as soon as it answers.`);
    }
    if (errors.length) {
      ToastQueue.negative(errors.join('; '));
    }
  } catch (e: any) {
    ToastQueue.negative(e?.message || String(e));
  } finally {
    load();
  }
}

const gb = (mb: number) => (mb >= 1024 ? `${(mb / 1024).toFixed(1)} GB` : `${mb} MB`);

/** What the pause has left in memory: "letting go of memory (3.1 GB)" / "memory freed, Fusion uses 280 MB". */
function memory(p: PauseStatus): string {
  if (p.memory_mb == null) {
    return '';
  }
  return p.models?.length ? `letting go of memory (${gb(p.memory_mb)} now)` : `memory freed, Fusion uses ${gb(p.memory_mb)}`;
}

/** A pause, in a few words: "Paused 5 min ago, memory freed, Fusion uses 280 MB" / "Stopping a transcription run". */
export function describe(p: PauseStatus | undefined): string {
  if (!p?.paused) {
    return 'Working';
  }
  let by = p.by ? `, ${p.by}` : '';
  if (p.state === 'pausing') {
    let going = (p.going || []).join(', ') || 'what was in progress';
    let holds = p.memory_mb == null ? '' : ` (Fusion uses ${gb(p.memory_mb)})`;
    return `${p.mode === 'now' ? 'Stopping' : 'Finishing'} ${going}, then paused${holds}${by}`;
  }
  let mem = memory(p);
  return `Paused ${p.since ? ago(p.since) : ''}${by}${mem ? `, ${mem}` : ''}`.replace(/\s+/g, ' ').trim();
}

function items(key: string, p: PauseStatus, can: boolean) {
  if (!p.paused) {
    return [
      <MenuItem key={`now:${key}`} id={`now:${key}`} textValue="Pause now">
        <Text>Pause now</Text>
        <Text slot="description">Stops within seconds and frees its memory; Resume carries on</Text>
      </MenuItem>,
      <MenuItem key={`finish:${key}`} id={`finish:${key}`} textValue="Pause after current work">
        <Text>Pause after current work</Text>
        <Text slot="description">What it's on finishes first, then its memory is freed</Text>
      </MenuItem>
    ];
  }
  let out = [
    <MenuItem key={`resume:${key}`} id={`resume:${key}`} textValue="Resume">
      <Play />
      <Text>Resume</Text>
    </MenuItem>
  ];
  if (p.mode === 'finish' && can) {
    out.push(
      <MenuItem key={`now:${key}`} id={`now:${key}`} textValue="Pause now instead">
        <Text>Pause now instead</Text>
        <Text slot="description">What's still finishing stops within seconds</Text>
      </MenuItem>
    );
  }
  return out;
}

function nodeLine(n: PauseNode) {
  if (!n.can_pause) {
    return n.version ? `Runs Fusion ${n.version}: update it to pause it from here (Nodes > Update)` : 'Not synced yet';
  }
  let line = describe(n.paused);
  if (n.waiting) {
    return `Can't be reached. It will ${n.waiting} as soon as it answers`;
  }
  return n.status === 'offline' ? `Offline - last known: ${line.toLowerCase()}` : line;
}

/** The pause control in the side panel: what's paused, and the menu to pause or resume here, a node, everywhere. */
export function PauseControl({collapsed = false}: {collapsed?: boolean}) {
  useLiveUpdates();
  let {data: d} = usePause();
  let ease = useEase();
  let workers = useApi<{limit: number | null; configured: {workers: number; cpu_workers: number}}>('/api/workers');
  useEvents(ev => {
    if (ev?.type === 'workers') {
      workers.setData(ev);
    }
  });
  if (!d) {
    return null;
  }
  let here = d.here.paused;
  let others = d.nodes.filter(n => n.paused.paused);
  let slow = !here.paused && ease && ease.level !== 'full' ? ease : null;
  let label = here.paused ? (here.state === 'pausing' ? 'Pausing…' : 'Paused')
    : others.length ? (others.length === 1 ? `${others[0].name} paused` : `${others.length} nodes paused`)
      : slow ? (slow.held ? 'Waiting' : 'Slowed down') : 'Pause';
  let disabled = d.nodes.filter(n => !n.can_pause || n.status === 'offline').flatMap(n => [`finish:${n.id}`, `now:${n.id}`, `resume:${n.id}`]);
  let anyPaused = here.paused || others.length > 0;
  return (
    <MenuTrigger>
      <ActionButton isQuiet aria-label={collapsed ? `${label}: pause or resume work` : undefined}>
        {anyPaused ? <PauseCircle /> : <Pause />}
        {!collapsed && <Text>{label}</Text>}
      </ActionButton>
      <Menu onAction={key => {
        let [what, where] = String(key).split(':');
        if (what === 'limit') {
          post('/api/workers', {limit: where === 'one' ? 1 : null, by: 'app'}).then(r => workers.setData(r), (e: any) => ToastQueue.negative(e.message));
          return;
        }
        act(what as 'finish' | 'now' | 'resume', where);
      }} disabledKeys={disabled}>
        <MenuSection>
          <Header>
            <Heading>{`This node: ${d.here.name}`}</Heading>
            <Text slot="description">{slow ? `${slow.text} ${slow.does}` : describe(here)}</Text>
          </Header>
          {items('here', here, true)}
        </MenuSection>
        <MenuSection>
          <Header>
            <Heading>Workers</Heading>
            <Text slot="description">{workers.data?.limit ? `Limited to ${workers.data.limit === 1 ? 'one file' : `${workers.data.limit} files`} at a time`
              : workers.data ? `As configured: ${workers.data.configured.workers} on the GPU, ${workers.data.configured.cpu_workers} on the CPU` : ''}</Text>
          </Header>
          {workers.data?.limit ? (
            <MenuItem id="limit:configured" textValue="Back to as configured"><Text>Back to as configured</Text></MenuItem>
          ) : (
            <MenuItem id="limit:one" textValue="Limit to one at a time"><Text>Limit to one at a time</Text></MenuItem>
          )}
        </MenuSection>
        {d.nodes.map(n => (
          <MenuSection key={n.id}>
            <Header>
              <Heading>{n.name}</Heading>
              <Text slot="description">{nodeLine(n)}</Text>
            </Header>
            {items(n.id, n.paused, n.can_pause)}
          </MenuSection>
        ))}
        {d.nodes.length > 0 && (
          <MenuSection>
            <Header>
              <Heading>Everywhere</Heading>
              <Text slot="description">{`This node and ${d.nodes.length === 1 ? d.nodes[0].name : `the ${d.nodes.length} others`}`}</Text>
            </Header>
            <MenuItem id="now:everywhere" textValue="Pause everywhere now">
              <Text>Pause everywhere now</Text>
            </MenuItem>
            <MenuItem id="finish:everywhere" textValue="Pause everywhere after current work">
              <Text>Pause everywhere after current work</Text>
            </MenuItem>
            {anyPaused ? (
              <MenuItem id="resume:everywhere" textValue="Resume everywhere">
                <Play />
                <Text>Resume everywhere</Text>
              </MenuItem>
            ) : null}
          </MenuSection>
        )}
      </Menu>
    </MenuTrigger>
  );
}

/** Across the top of every page while this node's work is paused, so it isn't forgotten. */
export function PausedBanner() {
  let {data: d} = usePause();
  let p = d?.here.paused;
  if (!p?.paused) {
    return null;
  }
  return (
    <div role="status" className={style({display: 'flex', alignItems: 'center', gap: 12, flexWrap: 'wrap', paddingX: 24, paddingY: 8,
      backgroundColor: 'notice-subtle', font: 'body-sm'})}>
      <PauseCircle />
      <span className={style({flexGrow: 1, minWidth: 200})}>
        <strong>{p.state === 'pausing' ? 'Pausing this node: ' : 'This node is paused: '}</strong>
        {p.state === 'pausing'
          ? `${p.mode === 'now' ? 'stopping' : 'finishing'} ${(p.going || []).join(', ')}. Nothing new starts.`
          : 'nothing runs in the background until you resume.'}
        {p.state === 'pausing' && p.memory_mb != null ? ` Fusion uses ${gb(p.memory_mb)}.` : ''}
        {p.state === 'paused' && memory(p) ? ` ${memory(p)[0].toUpperCase()}${memory(p).slice(1)}.` : ''}
        {p.queued ? ` ${p.queued} file${p.queued === 1 ? '' : 's'} waiting.` : ''}
      </span>
      {p.mode === 'finish' && p.state === 'pausing' && <Button variant="secondary" size="S" onPress={() => act('now', 'here')}>Pause now</Button>}
      <Button variant="secondary" size="S" onPress={() => act('resume', 'here')}><Play /><Text>Resume</Text></Button>
    </div>
  );
}

/** A node's pause on the Nodes page: how it is, and pause / resume it. */
export function NodePause({id}: {id: string}) {
  let {data: d} = usePause();
  let n = d?.nodes.find(x => x.id === id);
  if (!n) {
    return null;
  }
  return (
    <MenuTrigger>
      <ActionButton size="S" isDisabled={!n.can_pause || n.status === 'offline'}>
        {n.paused.paused ? <PauseCircle /> : <Pause />}
        <Text>{n.paused.paused ? (n.paused.state === 'pausing' ? 'Pausing…' : 'Paused') : 'Pause'}</Text>
      </ActionButton>
      <Menu onAction={key => {
        let [what] = String(key).split(':');
        act(what as 'finish' | 'now' | 'resume', id);
      }}>
        {items(id, n.paused, n.can_pause)}
      </Menu>
    </MenuTrigger>
  );
}

export function nodePauseLine(id: string, data: PauseOverview | null): string {
  let n = data?.nodes.find(x => x.id === id);
  return n && (n.paused.paused || !n.can_pause || n.waiting) ? nodeLine(n) : '';
}
