// System: the parts of Fusion at work (the folder watcher, the workflow engine with every flow's runs and the
// transcription run, the node service, sending to nodes, copies to the default store, the API and the web app). Each has its details: what it's doing, its
// controls (pause, resume, drain, restart, stop), its settings, its log, and for runs the queue (drag to
// reorder) and charts of the pipeline's speed. Then how transcription has gone lately, and every log.
import {ReactNode, useEffect, useMemo, useRef, useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Content} from '@react-spectrum/s2/Content';
import {Dialog, DialogContainer} from '@react-spectrum/s2/Dialog';
import {InlineAlert} from '@react-spectrum/s2/InlineAlert';
import {LinkButton} from '@react-spectrum/s2/LinkButton';
import {Header, Heading, Picker, PickerItem, PickerSection} from '@react-spectrum/s2/Picker';
import {ProgressBar} from '@react-spectrum/s2/ProgressBar';
import {SearchField} from '@react-spectrum/s2/SearchField';
import {StatusLight} from '@react-spectrum/s2/StatusLight';
import {Switch} from '@react-spectrum/s2/Switch';
import {Tab, TabList, TabPanel, Tabs} from '@react-spectrum/s2/Tabs';
import {Text} from '@react-spectrum/s2/Text';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import Download from '@react-spectrum/s2/icons/Download';
import Refresh from '@react-spectrum/s2/icons/Refresh';
import {get, post, put, useApi} from '../api';
import {ago, duration, plural, size} from '../format';
import {useEvents} from '../events';
import {ErrorNote, Loading, Page, PageHeader, Section} from '../components/Page';
import {SqlConsole} from '../components/SqlConsole';
import {CatalogueHealth} from '../components/CatalogueHealth';
import {QueueList} from '../components/QueueList';
import {SettingFields} from '../components/SettingFields';
import {Performance} from '../components/Performance';
import {FailedList} from '../components/Failure';
import {BackgroundJobs} from '../components/BackgroundJobs';
import {download} from '../download';
import {EngineLimitsForm, limitsLine} from '../flows/EngineLimits';
import {dupSummary, findDuplicates, DupResult} from '../components/LibraryDuplicates';

const LEVELS: [string, string][] = [['info', 'Normal'], ['debug', 'Debug (everything)'], ['warning', 'Warnings and errors'], ['error', 'Errors only']];
type Light = 'positive' | 'notice' | 'negative' | 'neutral' | 'informative';
type WorkerId = 'watcher' | 'run' | 'nodes' | 'sender' | 'copier' | 'ai' | 'search' | 'api' | 'ui';
const ORDER: WorkerId[] = ['watcher', 'run', 'nodes', 'sender', 'copier', 'ai', 'search', 'api', 'ui'];
const NAMES: Record<WorkerId, string> = {
  watcher: 'Folder watcher', run: 'Workflow engine', nodes: 'Nodes', sender: 'Sending to nodes', copier: 'Default store copies',
  ai: 'AI calls', search: 'Search (spellings)', api: 'API', ui: 'Web app'
};
const DONE: Record<string, string> = {
  restart: 'Restarting', stop: 'Stopping', kill: 'Stopped', pause: 'Paused', resume: 'Resumed', drain: 'Draining: the files in progress finish first',
  now: 'On it', start: 'Started', install: 'Installing: Jobs shows how it goes', reindex: 'Indexing everything again'
};

async function act(worker: string, action: string, done?: () => void, body?: any) {
  try {
    await post(`/api/system/${worker}/${action}`, body);
    ToastQueue.positive(DONE[action] || 'Done', {timeout: 2500});
    setTimeout(() => done?.(), action === 'restart' && (worker === 'api' || worker === 'ui') ? 4000 : 500);
  } catch (e: any) {
    ToastQueue.negative(e.message);
  }
}

/** What a worker is doing now, for its state light. */
function stateOf(id: WorkerId, d: any): [string, Light] {
  let ws = d.watcher?.status;
  let run = d.run;
  switch (id) {
    case 'watcher':
      if (!d.watcher?.on) {
        return ['Not watching', 'neutral'];
      }
      if (ws?.paused) {
        return ['Paused', 'notice'];
      }
      if (ws?.draining) {
        return ['Draining', 'notice'];
      }
      return [ws?.scanning ? 'Looking now' : run ? 'Watching (a run going)' : 'Watching', ws?.errors?.length ? 'notice' : 'positive'];
    case 'run': {
      // every flow's runs, and the transcription run of watched files
      let e = d.engine, now = e?.now;
      let parts: string[] = [];
      if (run) {
        parts.push(run.suspended ? 'transcription stopping' : `transcribing ${run.done || 0} of ${run.files}`);
      }
      if (now?.runs_working) {
        parts.push(plural(now.runs_working, 'flow run'));
      }
      if (now?.runs_waiting?.length) {
        parts.push(`${now.runs_waiting.length} waiting`);
      }
      if (parts.length) {
        let text = parts.join(', ');
        return [text[0].toUpperCase() + text.slice(1), run?.suspended || now?.paused ? 'notice' : 'informative'];
      }
      if (e && !e.running) {
        return [e.enabled === false ? 'Off' : 'Not running', 'neutral'];
      }
      return [now?.paused ? 'Paused' : 'Idle', now?.paused ? 'notice' : 'neutral'];
    }
    case 'nodes':
      return !d.nodes?.enabled ? ['Off', 'neutral'] : d.nodes?.on ? [d.nodes.listening ? `Listening on ${d.nodes.port}` : 'Running', 'positive'] : ['No nodes', 'neutral'];
    case 'sender':
      return [d.sender?.current ? 'Sending' : d.sender?.counts?.queued ? `${d.sender.counts.queued} waiting` : d.sender?.on ? 'Idle' : 'Off',
        d.sender?.counts?.failed ? 'notice' : d.sender?.current ? 'informative' : 'neutral'];
    case 'copier':
      return [!d.copier?.store ? 'No default store' : d.copier?.on ? 'Copying' : 'Idle', d.copier?.on ? 'informative' : 'neutral'];
    case 'ai': {
      let ai = d.ai || {};
      let going = ai.running?.length || 0, waiting = ai.waiting?.length || 0, again = ai.retrying?.length || 0;
      if (ai.problem) {
        return ['Not set up', 'neutral'];
      }
      if (ai.paused && (waiting || !going)) {
        return [waiting ? `Paused, ${waiting} waiting` : 'Paused', 'notice'];
      }
      if (again) {
        return [`Trying again (${again})`, 'notice'];
      }
      return going || waiting ? [`${going} going${waiting ? `, ${waiting} waiting` : ''}`, 'informative'] : ['Idle', 'neutral'];
    }
    case 'search': {
      let s = d.search || {};
      if (s.engine === 'sqlite') {
        return ['Off: words as written', 'neutral'];
      }
      if (s.state === 'missing' || (s.state === 'off' && !s.path)) {
        return ['Not installed', 'neutral'];
      }
      if (s.state === 'failed') {
        return ['Failing', 'negative'];
      }
      if (s.progress) {
        return [`Indexing ${s.progress.done.toLocaleString()} of ${s.progress.total.toLocaleString()}`, 'informative'];
      }
      if (s.state === 'running') {
        return s.ready ? ['Running', 'positive'] : ['Indexing', 'informative'];
      }
      return [s.state === 'starting' ? 'Starting' : 'Stopped', s.state === 'starting' ? 'informative' : 'neutral'];
    }
    case 'api':
      return [`Fusion ${d.api.version}`, 'positive'];
    default:
      return [d.ui ? `pid ${d.ui.pid}` : 'Not found', d.ui ? 'positive' : 'neutral'];
  }
}

/** The controls a worker has, as it is now. */
function Controls({id, d, reload}: {id: WorkerId; d: any; reload: () => void}) {
  let ws = d.watcher?.status;
  let b = (worker: string, action: string, label: string) => (
    <ActionButton key={worker + action} size="S"
      onPress={() => act(worker, action, action === 'restart' && (worker === 'api' || worker === 'ui') ? () => window.location.reload() : reload)}>{label}</ActionButton>
  );
  switch (id) {
    case 'watcher':
      if (!d.watcher?.on) {
        return b('watcher', 'start', 'Start watching');
      }
      return <>
        {ws?.paused || ws?.draining ? b('watcher', 'resume', 'Resume') : b('watcher', 'pause', 'Pause')}
        {!ws?.paused && !ws?.draining && d.run ? b('watcher', 'drain', 'Drain') : null}
        {b('watcher', 'now', 'Look now')}
        {b('watcher', 'restart', 'Restart')}
        {b('watcher', 'stop', 'Stop')}
      </>;
    case 'run':
      if (!d.run) {
        return <LinkButton size="S" variant="secondary" href="/workflows/runs">Runs</LinkButton>;
      }
      return <>
        <LinkButton size="S" variant="secondary" href="/workflows/runs">Runs</LinkButton>
        {d.watcher?.status?.paused ? b('run', 'resume', 'Resume') : b('run', 'pause', 'Pause')}
        {b('run', 'drain', 'Drain')}
        {b('run', 'restart', 'Restart')}
        {b('run', 'kill', 'Stop now')}
      </>;
    case 'nodes':
      return d.nodes?.enabled ? <>{d.nodes?.on ? b('nodes', 'now', 'Sync now') : null}{b('nodes', 'restart', 'Restart')}{d.nodes?.on ? b('nodes', 'stop', 'Stop') : null}</> : null;
    case 'sender':
      return <>{b('sender', 'now', 'Send now')}{b('sender', 'restart', 'Restart')}{d.sender?.on ? b('sender', 'stop', 'Stop') : null}</>;
    case 'copier':
      return d.copier?.store ? <>{b('copier', 'now', 'Copy now')}{b('copier', 'restart', 'Restart')}{d.copier?.on ? b('copier', 'stop', 'Stop') : null}</> : null;
    case 'ai':
      return <>{d.ai?.retrying?.length ? b('ai', 'now', 'Try now') : null}{d.ai?.paused ? b('ai', 'resume', 'Resume') : b('ai', 'pause', 'Pause')}</>;
    case 'search': {
      let s = d.search || {};
      if (s.engine === 'sqlite') {
        return null;
      }
      if (s.version?.startsWith('built in')) {
        return <>{b('search', 'reindex', 'Index again')}</>;
      }
      if (!s.path) {
        return b('search', 'install', 'Install');
      }
      return s.state === 'running'
        ? <>{b('search', 'now', 'Look now')}{b('search', 'reindex', 'Index again')}{b('search', 'restart', 'Restart')}{b('search', 'stop', 'Stop')}</>
        : <>{b('search', 'start', 'Start')}{b('search', 'install', 'Install')}</>;
    }
    case 'api':
      return b('api', 'restart', 'Restart');
    default:
      return d.ui?.can_restart ? b('ui', 'restart', 'Restart') : null;
  }
}

function Line({k, v}: {k: string; v: ReactNode}) {
  if (v === null || v === undefined || v === '' || v === false) {
    return null;
  }
  return <span className={style({overflowWrap: 'anywhere'})}><span className={style({color: 'neutral'})}>{k}</span> {v}</span>;
}

/** The facts about a worker: short on its card, all of them in its details. */
function Facts({id, d, full}: {id: WorkerId; d: any; full?: boolean}) {
  let ws = d.watcher?.status;
  let run = d.run;
  let out: ReactNode[] = [];
  if (id === 'watcher' && d.watcher?.on) {
    out.push(<Line key="l" k="Last look" v={ws?.last_scan ? ago(ws.last_scan) : 'not yet'} />,
      <Line key="s" k="Waiting to settle" v={ws?.settling ? plural(ws.settling, 'file') : null} />,
      <Line key="q" k="Queued for the next run" v={ws?.queued ? plural(ws.queued, 'file') : null} />,
      <Line key="b" k="Files per run" v={ws?.batch || 'all'} />,
      <Line key="e" k="With another node" v={ws?.elsewhere_count ? plural(ws.elsewhere_count, 'file') : null} />);
    (ws?.errors || []).slice(full ? -8 : -2).forEach((e: string, i: number) =>
      out.push(<span key={'err' + i} className={style({color: 'negative', overflowWrap: 'anywhere'})}>{e}</span>));
    if (full) {
      (ws?.settling_files || []).forEach((s: any) => out.push(
        <span key={'set' + s.file} className={style({overflowWrap: 'anywhere'})}>Changing: {s.file.split('/').pop()} (taken in {duration(s.left)} if it stays as it is)</span>));
      (ws?.elsewhere || []).forEach((s: any) => out.push(
        <span key={'el' + s.file} className={style({overflowWrap: 'anywhere'})}>{s.reason === 'deferred' ? 'Left to a faster node' : 'Claimed by'} {s.node}: {s.file.split('/').pop()}</span>));
    }
  }
  if (id === 'run') {
    let e = d.engine, now = e?.now;
    if (e && !e.running) {
      out.push(<span key="off">{e.note || 'The flow engine isn’t running.'}</span>);
    }
    if (now) {
      out.push(<Line key="fr" k="Flow runs" v={`${now.runs_working} working of ${now.runs_active} not finished`} />,
        <Line key="steps" k="Steps" v={`${now.steps_running} running, ${now.steps_ready} ready`} />,
        <Line key="wait" k="Waiting for a place" v={now.runs_waiting?.length ? plural(now.runs_waiting.length, 'run') : null} />,
        <Line key="pause" k="Paused" v={now.paused ? (now.paused === 'now' ? 'everything stopped, what it did is kept' : 'finishing what’s going') : null} />);
      if (full) {
        Object.entries(now.lanes || {}).forEach(([lane, [used, width]]: any) => out.push(
          <Line key={'lane-' + lane} k={`Lane ${lane}`} v={`${used} of ${width} going`} />));
        (e.runs || []).slice(0, 20).forEach((r: any) => out.push(
          <a key={'fr' + r.id} href={`/workflows/runs/${r.id}`} className={style({overflowWrap: 'anywhere', color: 'accent'})}>
            {`${r.flow}: ${r.state}${r.waiting ? ', waiting for a place' : ''} (started ${ago(r.created)})`}
          </a>));
      }
    }
    if (e?.limits) {
      out.push(<Line key="lim" k="Limits" v={limitsLine(e.limits)} />);
    }
    out.push(<span key="tr" className={style({font: 'heading-xs', paddingTop: 4})}>Transcription run</span>);
    if (!run) {
      out.push(<span key="none">Runs start when watched files are ready.</span>);
    } else {
      out.push(<ProgressBar key="p" aria-label="Run" value={run.progress?.files_done ?? run.done ?? 0} maxValue={run.progress?.files_total || run.files || 1} />,
        <Line key="st" k="Started" v={`${ago(run.started)}${run.pid ? ` · pid ${run.pid}` : ''}`} />);
      if (run.progress?.eta_s != null) {
        out.push(<Line key="left" k="Left" v={`about ${duration(run.progress.eta_s)}${run.progress.x_realtime ? ` at ${run.progress.x_realtime}× real time` : ''}`} />);
      }
      (run.progress?.lanes || []).forEach((l: any, i: number) => out.push(
        <span key={'lane' + i} className={style({overflowWrap: 'anywhere'})}><span className={style({color: 'neutral'})}>Worker {i + 1}</span> {String(l.file || '').split('/').pop()} · {l.stage}{l.pct != null ? ` ${l.pct}%` : ''}</span>));
      if (!run.progress?.lanes?.length) {
        out.push(<span key="start">Starting (models loading, files being read)…</span>);
      }
      if (full && run.vitals) {
        let v = run.vitals;
        out.push(<Line key="vit" k="Now" v={[v.cpu_pct != null && `processor ${Math.round(v.cpu_pct)}%`, v.gpu_pct != null && `graphics ${Math.round(v.gpu_pct)}%`,
          v.ram_used_gb != null && `memory ${v.ram_used_gb} of ${v.ram_total_gb} GB`, v.rss_gb != null && `Fusion ${v.rss_gb} GB`].filter(Boolean).join(' · ')} />);
      }
    }
  }
  if (id === 'nodes') {
    out.push(<Line key="sy" k="Syncing" v={d.nodes?.syncing?.length ? plural(d.nodes.syncing.length, 'node') : null} />);
  }
  if (id === 'sender') {
    if (d.sender?.current) {
      out.push(<span key="cur" className={style({overflowWrap: 'anywhere'})}>{String(d.sender.current.path).split('/').pop()} to {d.sender.current.peer}</span>,
        <ProgressBar key="pb" aria-label="Sending" value={d.sender.current.sent} maxValue={d.sender.current.size || 1}
          valueLabel={`${size(d.sender.current.sent)} of ${size(d.sender.current.size)}`} />);
    }
    out.push(<Line key="sent" k="Sent" v={d.sender?.counts?.sent || null} />, <Line key="f" k="Failed (tried again later)" v={d.sender?.counts?.failed || null} />);
  }
  if (id === 'copier') {
    out.push(<Line key="st" k="Store" v={d.copier?.store || null} />,
      <Line key="last" k="Last pass" v={d.copier?.last && Object.keys(d.copier.last).length ?
        `${d.copier.last.copied || 0} copied, ${d.copier.last.updated || 0} updated, ${d.copier.last.failed || 0} failed` : null} />);
  }
  if (id === 'ai' && d.ai) {
    let ai = d.ai;
    out.push(<Line key="lim" k="Limits" v={aiLimits(ai)} />,
      <Line key="tot" k="So far" v={`${ai.done} done${ai.failed ? `, ${ai.failed} failed` : ''}${ai.retried ? `, ${ai.retried} tried again` : ''}`} />);
    if (ai.problem) {
      out.push(<span key="pb">{ai.problem}</span>);
    }
    (ai.running || []).slice(0, full ? 20 : 2).forEach((t: any) => out.push(
      <span key={'r' + t.id} className={style({overflowWrap: 'anywhere'})}><span className={style({color: 'neutral'})}>Going</span> {t.what} ({ago(t.started)}{t.tries ? `, try ${t.tries + 1}` : ''})</span>));
    (ai.retrying || []).slice(0, full ? 20 : 2).forEach((t: any) => out.push(
      <span key={'a' + t.id} className={style({overflowWrap: 'anywhere', color: 'notice-1000'})}>Trying again in {duration(Math.max(0, t.next_try - Date.now() / 1000))}: {t.what} ({t.error})</span>));
    if (!full && ai.waiting?.length) {
      out.push(<Line key="w" k="Waiting their turn" v={plural(ai.waiting.length, 'call')} />);
    }
    if (full) {
      (ai.recent || []).slice(0, 12).forEach((r: any, i: number) => out.push(
        <span key={'h' + i} className={r.error ? failedLine : pastLine}>
          {`${ago(r.at)}: ${r.what} - ${r.error ? r.error : `${r.took} s`}${r.tries > 1 ? ` (${r.tries} tries)` : ''}`}
        </span>));
    }
  }
  if (id === 'search' && d.search) {
    let s = d.search;
    if (s.progress) {
      out.push(<ProgressBar key="pg" aria-label="Indexing" value={s.progress.done} maxValue={s.progress.total || 1}
        valueLabel={`${s.progress.done.toLocaleString()} of ${s.progress.total.toLocaleString()}${s.progress.doing ? `: ${s.progress.doing}` : ''}`} />);
    }
    out.push(<Line key="ix" k="Recordings indexed" v={s.indexed ? s.indexed.toLocaleString() : null} />,
      <Line key="ob" k={s.version?.startsWith('built in') ? 'Indexed' : 'In Sonic'} v={s.objects ? `${(s.objects.lines ?? 0).toLocaleString()} lines, ${(s.objects.recs ?? 0).toLocaleString()} recordings' details` : null} />,
      <Line key="last" k="Last look" v={s.last ? (s.last.error ? `${ago(s.last.at)}: ${s.last.error}` : s.last.words != null ? `${ago(s.last.at)}: ${s.last.words.toLocaleString()} words (${s.last.seconds} s)` : `${ago(s.last.at)}: ${s.last.pushed} indexed, ${s.last.removed} taken out (${s.last.seconds} s)`) : null} />);
    if (full) {
      out.push(<Line key="v" k="Sonic" v={s.version ? `${s.version}${s.pid ? `, pid ${s.pid}` : ''}${s.port ? `, 127.0.0.1:${s.port}` : ''}` : null} />,
        <Line key="p" k="Program" v={s.path || null} />, <Line key="f" k="Index" v={s.folder || null} />,
        <Line key="r" k="Started again" v={s.restarts ? plural(s.restarts, 'time') : null} />);
    }
    if (s.error) {
      out.push(<span key="er" className={failedLine}>{s.error}</span>);
    }
  }
  if (id === 'api') {
    out.push(<Line key="pr" k="Process" v={`pid ${d.api.pid}, port ${d.api.port}${d.api.memory_mb ? `, ${d.api.memory_mb} MB` : ''}`} />,
      <Line key="up" k="Running for" v={duration(Date.now() / 1000 - d.api.started)} />,
      <Line key="lg" k="Log level" v={`${d.logging?.level}${full ? ` · logs in ${d.logging?.folder}` : ''}`} />);
    if (full) {
      if (d.tools?.ffmpeg) {
        out.push(<Line key="ff" k="ffmpeg" v={d.tools.ffmpeg.path ? `${d.tools.ffmpeg.path} (${d.tools.ffmpeg.how})` : 'not found'} />);
      }
      if (!d.api.supervised) {
        out.push(<span key="sv">Started on its own (not by fusion serve): a restart starts it again the same way.</span>);
      }
    }
  }
  if (id === 'ui') {
    out.push(<Line key="port" k="Port" v={d.ui?.port} />);
    if (!d.ui) {
      out.push(<span key="nf">Its process can't be seen from here (psutil missing, or it runs as another user).</span>);
    }
  }
  return <>{out}</>;
}

const failedLine = style({overflowWrap: 'anywhere', color: 'negative'});
const pastLine = style({overflowWrap: 'anywhere', color: 'neutral-subdued'});

function aiLimits(ai: any): string {
  return [`${ai.concurrent || 'any number'} at once`, ai.per_minute ? `${ai.per_minute} a minute` : null,
    ai.forever ? 'tried again until it goes through' : `tried again ${plural(ai.retries, 'time')}`,
    `waits up to ${duration(ai.backoff_max)}`, ai.call_timeout ? `given up after ${duration(ai.call_timeout)}` : null]
    .filter(Boolean).join(' · ');
}

/** The AI calls waiting (their turn, or to try again), each to cancel or try now. */
function AICalls({d, reload}: {d: any; reload: () => void}) {
  let ai = d.ai || {};
  let rows = [...(ai.retrying || []), ...(ai.waiting || [])];
  if (!rows.length) {
    return <span className={style({font: 'body-sm', color: 'neutral-subdued'})}>No calls waiting: each one goes as it comes{ai.concurrent ? `, ${ai.concurrent} at once` : ''}.</span>;
  }
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 8, font: 'body-sm'})}>
      {rows.map((t: any, i: number) => (
        <div key={t.id} className={style({display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap'})}>
          <span className={style({flexGrow: 1, minWidth: 200, overflowWrap: 'anywhere'})}>
            {t.state === 'retrying'
              ? `Trying again in ${duration(Math.max(0, t.next_try - Date.now() / 1000))} (try ${t.tries + 1}): ${t.what}`
              : `${i - (ai.retrying?.length || 0) + 1}. ${t.what} - ${t.priority}, waiting ${duration(Date.now() / 1000 - t.queued)}`}
            {t.error ? <span className={style({display: 'block', color: 'neutral-subdued'})}>{t.error}</span> : null}
          </span>
          {t.state === 'retrying' ? <ActionButton size="S" onPress={() => act('ai', 'now', reload, {id: t.id})}>Try now</ActionButton> : null}
          <ActionButton size="S" onPress={() => act('ai', 'cancel', reload, {id: t.id})}>Cancel</ActionButton>
        </div>
      ))}
    </div>
  );
}

function logOf(id: WorkerId, d: any): string {
  if (id === 'run') {
    return d.run?.log ? `runs/${d.run.log}` : d.runs?.[0]?.log ? `runs/${d.runs[0].log}` : 'api.log';
  }
  return id === 'ui' ? 'ui.log' : id === 'search' ? 'sonic.log' : 'api.log';
}

function Card({id, d, reload, onOpen}: {id: WorkerId; d: any; reload: () => void; onOpen: () => void}) {
  let [state, light] = stateOf(id, d);
  return (
    <div className={style({backgroundColor: 'base', borderRadius: 'lg', padding: 16, borderWidth: 1, borderStyle: 'solid', borderColor: 'gray-200',
      display: 'flex', flexDirection: 'column', gap: 8, minWidth: 0})}>
      <div className={style({display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 8, flexWrap: 'wrap'})}>
        <button type="button" onClick={onOpen} className={style({font: 'heading-sm', backgroundColor: 'transparent', borderWidth: 0, padding: 0,
          color: {default: 'neutral', ':hover': 'accent'}, cursor: 'pointer', textAlign: 'start'})}>{NAMES[id]}</button>
        <StatusLight variant={light} size="S">{state}</StatusLight>
      </div>
      <div className={style({display: 'flex', flexDirection: 'column', gap: 4, font: 'body-sm', color: 'neutral-subdued', minWidth: 0})}>
        <Facts id={id} d={d} />
      </div>
      <div className={style({display: 'flex', gap: 8, flexWrap: 'wrap', marginTop: 'auto'})}>
        <Controls id={id} d={d} reload={reload} />
        <ActionButton size="S" isQuiet onPress={onOpen}>Details</ActionButton>
      </div>
    </div>
  );
}

function LogView({log, height = 520, lines = 800}: {log: string; height?: number; lines?: number}) {
  let [level, setLevel] = useState<string>('');
  let [q, setQ] = useState('');
  let [follow, setFollow] = useState(true);
  let [entries, setEntries] = useState<any>(null);
  let [err, setErr] = useState<string>('');
  let box = useRef<HTMLDivElement>(null);
  let path = log.startsWith('runs/') ? `/api/logs/runs/${encodeURIComponent(log.slice(5))}` : `/api/logs/${encodeURIComponent(log)}`;
  useEffect(() => {
    let stop = false;
    let load = async () => {
      try {
        let qs = new URLSearchParams({lines: String(lines), ...(level ? {level} : {}), ...(q ? {q} : {})});
        let got = await get<any>(`${path}?${qs}`);
        if (!stop) {
          setEntries(got);
          setErr('');
        }
      } catch (e: any) {
        if (!stop) {
          setErr(e.message);
        }
      }
    };
    load();
    let id = follow ? setInterval(load, 3000) : undefined;
    return () => {
      stop = true;
      if (id) {
        clearInterval(id);
      }
    };
  }, [path, level, q, follow]);
  useEffect(() => {
    if (follow && box.current) {
      box.current.scrollTop = box.current.scrollHeight;
    }
  }, [entries, follow]);
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
      <div className={style({display: 'flex', gap: 12, alignItems: 'end', flexWrap: 'wrap'})}>
        <Picker label="Show" value={level || 'all'} onChange={k => setLevel(k === 'all' ? '' : String(k))} styles={style({width: 200})}>
          <PickerItem id="all">Everything</PickerItem>
          <PickerItem id="info">Info and up</PickerItem>
          <PickerItem id="warning">Warnings and errors</PickerItem>
          <PickerItem id="error">Errors</PickerItem>
        </Picker>
        <SearchField label="Containing" value={q} onChange={setQ} styles={style({width: 240})} />
        <Switch isSelected={follow} onChange={setFollow}>Follow</Switch>
        <Button size="S" variant="secondary" onPress={() => download(`${path}/download`)}><Download /><Text>Download</Text></Button>
      </div>
      {err && <ErrorNote error={err} />}
      <div ref={box} style={{height}} data-quiet-scroll className={style({font: 'code-xs', backgroundColor: 'gray-50', borderRadius: 'default', padding: 12,
        overflow: 'auto', whiteSpace: 'pre-wrap', overflowWrap: 'anywhere', borderWidth: 1, borderStyle: 'solid', borderColor: 'gray-200'})}>
        {!entries?.entries?.length && <span className={style({color: 'neutral-subdued'})}>{entries ? 'Nothing logged here yet.' : 'Loading…'}</span>}
        {(entries?.entries || []).map((e: any, i: number) => (
          <div key={i} className={e.level === 'ERROR' || e.level === 'CRITICAL' ? style({color: 'negative'}) :
            e.level === 'WARNING' ? style({color: 'notice-1000'}) : e.level === 'DEBUG' ? style({color: 'neutral-subdued'}) : style({color: 'neutral'})}>{e.text}</div>
        ))}
      </div>
      {entries && <span className={style({font: 'body-xs', color: 'neutral-subdued'})}>{`${log} · ${entries.entries?.length || 0} of ${entries.matched ?? 0} entries shown · ${size(entries.size || 0)}`}</span>}
    </div>
  );
}

function Details({id, d, reload}: {id: WorkerId; d: any; reload: () => void}) {
  let [state, light] = stateOf(id, d);
  let runish = id === 'watcher' || id === 'run';
  let keys: string[] = d.settings?.[id] || [];
  return (
    <Dialog size="XL" isDismissible>
      {({close}) => (
        <>
          <Heading slot="title">{NAMES[id]}</Heading>
          <Content>
            <div className={style({display: 'flex', flexDirection: 'column', gap: 16})}>
              <div className={style({display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap'})}>
                <StatusLight variant={light}>{state}</StatusLight>
                <Controls id={id} d={d} reload={reload} />
              </div>
              <Tabs aria-label={`${NAMES[id]}: details`} defaultSelectedKey="now">
                <TabList>
                  <Tab id="now">Now</Tab>
                  {runish ? <Tab id="queue">Queue</Tab> : null}
                  {id === 'ai' ? <Tab id="calls">Waiting</Tab> : null}
                  {runish ? <Tab id="charts">Charts</Tab> : null}
                  {keys.length || id === 'run' ? <Tab id="settings">Settings</Tab> : null}
                  <Tab id="log">Log</Tab>
                </TabList>
                <TabPanel id="now">
                  <div className={style({display: 'flex', flexDirection: 'column', gap: 8, font: 'body-sm', paddingY: 12})}>
                    <Facts id={id} d={d} full />
                    {id === 'run' && d.run ? <span className={style({color: 'neutral-subdued'})}>Pause stops it within seconds and frees its memory: what it did is kept, and it carries on when you resume the watcher. Drain lets the files being transcribed finish, then stops: the rest wait in the queue until you resume. Restart does the same and starts again right away, with any new settings. Stop now ends it at once (long files keep the pieces saved so far).</span> : null}
                    {id === 'watcher' ? <span className={style({color: 'neutral-subdued'})}>Pause: no looks and no new runs. Drain: the run going finishes, then it pauses.</span> : null}
                    {id === 'search' ? <span className={style({color: 'neutral-subdued'})}>Search finds words however they're spelled: colour finds color, londn London, and a word cut short finds the words it begins. Fusion keeps an index of every word in the transcripts and in each recording's details, built into Fusion (nothing to install) and kept in step with the catalogue: it's looked at every few seconds and built again when something changed. Search adds what it finds to the words as written. Index again builds it now.</span> : null}
                    {id === 'ai' ? <span className={style({color: 'neutral-subdued'})}>Every chat and embeddings call to the AI waits its turn here: a chat someone's waiting on first, then work started from a page (summaries, fixes), then work running on its own (indexing). A call the server answers with busy or rate-limited (429, 5xx), that can't reach it, is cut off, or gets no complete answer in time is tried again, waiting longer each time; one it refuses outright (a bad key, an unknown model) fails at once. Pause holds the calls not yet going (a chat still goes).</span> : null}
                  </div>
                </TabPanel>
                {runish ? (
                  <TabPanel id="queue">
                    <div className={style({paddingY: 12})}>
                      {d.watcher?.on ? <QueueList queue={d.queue || []} inRun={d.in_run} batch={d.watcher?.status?.batch} onChanged={reload} />
                        : <span className={style({font: 'body-sm', color: 'neutral-subdued'})}>Not watching: nothing queued.</span>}
                    </div>
                  </TabPanel>
                ) : null}
                {id === 'ai' ? (
                  <TabPanel id="calls">
                    <div className={style({paddingY: 12})}><AICalls d={d} reload={reload} /></div>
                  </TabPanel>
                ) : null}
                {runish ? (
                  <TabPanel id="charts">
                    <div className={style({paddingY: 12})}><Performance /></div>
                  </TabPanel>
                ) : null}
                {keys.length || id === 'run' ? (
                  <TabPanel id="settings">
                    {id === 'run' ? (
                      <div className={style({display: 'flex', flexDirection: 'column', gap: 8, paddingTop: 12})}>
                        <span className={style({font: 'heading-xs'})}>Engine limits</span>
                        <span className={style({font: 'body-sm', color: 'neutral-subdued'})}>For every flow; they apply at once. The engine’s other settings are in <a href="/workflows?engine=1">Workflows › Engine settings</a>.</span>
                        <EngineLimitsForm onSaved={reload} />
                        <span className={style({font: 'heading-xs', paddingTop: 12})}>Transcription run</span>
                      </div>
                    ) : null}
                    <div className={style({paddingY: 12, maxWidth: 560})}>
                      <SettingFields keys={keys} onSaved={reload}
                        note={id === 'run' ? 'These apply from the next run (Restart the run to use them now).' : id === 'watcher' ? 'These apply from the next look.' : undefined} />
                    </div>
                  </TabPanel>
                ) : null}
                <TabPanel id="log">
                  <div className={style({paddingY: 12})}><LogView log={logOf(id, d)} height={380} lines={400} /></div>
                </TabPanel>
              </Tabs>
            </div>
          </Content>
          <ButtonGroup>
            <Button variant="secondary" onPress={close}>Close</Button>
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}

// ffmpeg reads every recording: without it nothing new is transcribed, so say so first, with the fix.
function FfmpegMissing({tools, onFound}: {tools: any; onFound: () => void}) {
  let [looking, setLooking] = useState(false);
  let look = async () => {
    setLooking(true);
    try {
      let got = await post<any>('/api/tools/find', {});
      if (got.ffmpeg?.path) {
        ToastQueue.positive(`Found ffmpeg: ${got.ffmpeg.path}`, {timeout: 4000});
      } else {
        ToastQueue.negative('Still not found. Install it, or set where it is in Settings.', {timeout: 5000});
      }
      onFound();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    } finally {
      setLooking(false);
    }
  };
  return (
    <InlineAlert variant="negative">
      <Heading>Fusion can't find ffmpeg</Heading>
      <Content>
        <div className={style({display: 'flex', flexDirection: 'column', gap: 8, alignItems: 'start'})}>
          <span>{tools.ffmpeg.missing}</span>
          {tools.ffmpeg.setting && <span>The ffmpeg setting: {tools.ffmpeg.setting}.</span>}
          <div className={style({display: 'flex', gap: 8, flexWrap: 'wrap'})}>
            <Button variant="secondary" isPending={looking} onPress={look}>Look again</Button>
            <LinkButton variant="secondary" href="/settings?q=ffmpeg">Set where it is</LinkButton>
          </div>
        </div>
      </Content>
    </InlineAlert>
  );
}

export default function SystemPage() {
  let sys = useApi<any>('/api/system');
  let engine = useApi<any>('/api/flows/engine');
  let logs = useApi<any>('/api/logs');
  let [log, setLog] = useState<string>(() => new URLSearchParams(window.location.search).get('log') || 'api.log');
  let [open, setOpen] = useState<WorkerId | null>(null);
  useEvents(ev => {
    let t = String(ev.type);
    if (t === 'watch.done' || t === 'watch.run' || t === 'watch.stopped' || t.startsWith('node.')) {
      sys.reload();
    }
  });
  useEffect(() => {
    let id = setInterval(() => {
      sys.reload();
      engine.reload();
    }, 4000);
    return () => clearInterval(id);
  }, []);
  let d = useMemo(() => (sys.data ? {...sys.data, engine: engine.data} : sys.data), [sys.data, engine.data]);
  let files = useMemo(() => [...(logs.data?.files || [])], [logs.data]);
  let runs = useMemo(() => [...(logs.data?.runs || [])], [logs.data]);
  let current = logs.data?.level || d?.logging?.level || 'info';
  let showLog = (l: string) => {
    setLog(l);
    document.getElementById('logs')?.scrollIntoView({behavior: 'smooth'});
  };
  return (
    <Page>
      <PageHeader title="System"
        description="What Fusion is doing right now, and what it logged. Open a part for its details, settings and log; restart one that's stuck; download the logs to send when something isn't right."
        actions={<>
          <LinkButton variant="secondary" href="/system/backups">Backups</LinkButton>
          <Picker label="Log level" labelPosition="side" value={current} styles={style({width: 260})} onChange={async k => {
            try {
              let got = await put<any>('/api/logs/level', {level: String(k)});
              ToastQueue.positive(got.debug ? 'Debug logging is on' : 'Log level changed', {timeout: 2500});
              logs.reload();
              sys.reload();
            } catch (e: any) {
              ToastQueue.negative(e.message);
            }
          }}>
            {LEVELS.map(([id, label]) => <PickerItem key={id} id={id}>{label}</PickerItem>)}
          </Picker>
          <Button variant="secondary" onPress={() => download('/api/logs/bundle')}><Download /><Text>Download logs</Text></Button>
        </>} />
      {sys.error && <ErrorNote error={sys.error} onRetry={sys.reload} />}
      {!d && !sys.error && <Loading />}
      {d?.tools?.ffmpeg && !d.tools.ffmpeg.path && <FfmpegMissing tools={d.tools} onFound={sys.reload} />}
      {d && (
        <Section title="At work" attn="high">
          <div className={style({display: 'grid', gridTemplateColumns: {default: '1fr', md: 'repeat(2, minmax(0, 1fr))', xl: 'repeat(3, minmax(0, 1fr))'}, gap: 12})}>
            {ORDER.map(id => <Card key={id} id={id} d={d} reload={sys.reload} onOpen={() => setOpen(id)} />)}
          </div>
        </Section>
      )}
      {d && d.watcher?.on && (
        <Section title="Queue" description="Files waiting for the next run of watched files.">
          <QueueList queue={d.queue || []} inRun={d.in_run} batch={d.watcher?.status?.batch} onChanged={sys.reload} />
        </Section>
      )}
      <Section title="Duplicates" description="The same file twice, pictures and video frames that look alike, and videos that are mostly the same, across the whole library. You review each group; nothing is deleted.">
        <FindDuplicates />
      </Section>
      <Section title="Background actions" description="Reading the graph, indexes, AI notes, copies to the store. One that fails for a passing reason (the network, a busy AI) tries again by itself after 1, 5 and 30 minutes (Settings: Try failed actions again).">
        <BackgroundJobs />
      </Section>
      <Section title="Failed" description="Recordings whose last run failed: why, the run's log about it, and trying again.">
        <FailedList />
      </Section>
      <Section title="How transcription has gone">
        <Performance />
      </Section>
      {!!d?.runs?.length && (
        <Section title="Recent runs" description="Each transcription run of watched files has its own log: its errors, and what it did with each file.">
          <div className={style({display: 'flex', flexDirection: 'column', gap: 4})}>
            {d.runs.slice(0, 12).map((r: any, i: number) => (
              <div key={i} className={style({display: 'flex', gap: 12, alignItems: 'center', flexWrap: 'wrap', font: 'body-sm'})}>
                <StatusLight size="S" variant={r.finished == null && r.code == null && r.files ? 'informative' : r.code === 0 ? 'positive' : r.code == null ? 'neutral' : r.code === 130 ? 'notice' : 'negative'}>
                  {r.finished == null && r.code == null && r.files ? 'going' : r.code === 0 ? 'done' : r.code == null ? 'log' : r.code === 130 ? 'stopped' : `exit ${r.code}`}
                </StatusLight>
                <span>{ago(r.started)}</span>
                {r.files != null && <span className={style({color: 'neutral-subdued'})}>{r.done ?? 0} of {plural(r.files, 'file')}{r.failed ? `, ${r.failed} failed` : ''}</span>}
                {r.log && <ActionButton size="S" isQuiet onPress={() => showLog(`runs/${r.log}`)}>Read</ActionButton>}
                {r.log && <Button size="S" variant="secondary" fillStyle="outline" onPress={() => download(`/api/logs/runs/${encodeURIComponent(r.log)}/download`)}>Download</Button>}
              </div>
            ))}
          </div>
        </Section>
      )}
      <div id="logs">
        <Section title="Logs" description={logs.data ? `In ${logs.data.folder}. <code>fusion logs</code> reads them in a terminal; --debug on any command logs everything.` : undefined}
          actions={<ActionButton onPress={() => logs.reload()} aria-label="Find new logs"><Refresh /></ActionButton>}>
          <Picker label="Log" value={log} onChange={k => setLog(String(k))} styles={style({width: 360, maxWidth: 'full'})}>
            <PickerSection>
              <Header><Heading>Services</Heading></Header>
              {(files.length ? files : [{name: 'api.log'}]).map((f: any) => (
                <PickerItem key={f.name} id={f.name}>{`${f.name}${f.size != null ? ` (${size(f.size)})` : ''}`}</PickerItem>
              ))}
            </PickerSection>
            {runs.length > 0 ? (
              <PickerSection>
                <Header><Heading>Runs of watched files</Heading></Header>
                {runs.slice(0, 30).map((f: any) => <PickerItem key={'runs/' + f.name} id={'runs/' + f.name}>{f.name}</PickerItem>)}
              </PickerSection>
            ) : null}
          </Picker>
          <LogView log={log} />
        </Section>
      </div>
      <div id="catalogue">
        <Section title="Catalogue" description="Whether the catalogue (the database of recordings, transcripts, voices and the graph) is sound, and mending it.">
          <CatalogueHealth />
        </Section>
      </div>
      <div id="sql">
        <Section title="SQL" description="Read-only queries over the catalogue: the graph, recordings, voices, everything Fusion keeps.">
          <SqlConsole />
        </Section>
      </div>
      <DialogContainer onDismiss={() => setOpen(null)}>
        {open && d && <Details id={open} d={d} reload={sys.reload} />}
      </DialogContainer>
    </Page>
  );
}

/** The System page's Find duplicates: how many groups there are, and the Duplicates page to review them. */
function FindDuplicates() {
  let [busy, setBusy] = useState(false);
  let [found, setFound] = useState<DupResult | null>(null);
  let look = async () => {
    setBusy(true);
    try {
      setFound(await findDuplicates());
    } catch (e) {
      ToastQueue.negative(`Couldn’t look: ${(e as Error)?.message || String(e)}`);
    } finally {
      setBusy(false);
    }
  };
  return (
    <div className={style({display: 'flex', gap: 12, alignItems: 'center', flexWrap: 'wrap'})}>
      <Button variant="secondary" onPress={look} isPending={busy}><Text>Find duplicates</Text></Button>
      {found && <Text>{dupSummary(found)}</Text>}
      {found && found.groups.length > 0 && <LinkButton href="/duplicates" variant="secondary"><Text>Review them</Text></LinkButton>}
    </div>
  );
}
