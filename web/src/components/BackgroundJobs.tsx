// What Fusion is doing in the background - re-processing, exports, reading the graph, indexing, AI notes, copies,
// backups - and what failed. Long actions started from a dialog run here (runInBackground in ../jobs): the dialog
// closes at once and the job's progress and Stop live in this list, in the header's Jobs button and on System.
// An action that failed for a passing reason waits and tries again by itself (1, 5, then 30 minutes); "Try now"
// ends the wait, "Try again" runs a failed one once more.
import {useEffect, useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {DialogTrigger} from '@react-spectrum/s2/Dialog';
import {Popover} from '@react-spectrum/s2/Popover';
import {ProgressBar} from '@react-spectrum/s2/ProgressBar';
import {Text} from '@react-spectrum/s2/Text';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import Clock from '@react-spectrum/s2/icons/Clock';
import {plainError, post, useApi} from '../api';
import {ago} from '../format';
import {useEvents} from '../events';
import {JOBS_CHANGED, JOBS_OPEN, NOT_BACKGROUND} from '../jobs';
import {navigate} from '../router';

export interface JobRow {
  id: string;
  kind: string;
  title: string;
  status: 'running' | 'done' | 'failed' | 'cancelled';
  error: string;
  created: number;
  finished: number | null;
  retry: {attempt: number; of: number; at: number; error: string} | null;
  can_retry?: boolean;
  /** How far it has got, when it knows ({done, total}), and what it's doing now. */
  progress?: {done: number; total: number} | null;
  now?: string;
}

function inMinutes(at: number) {
  let m = Math.max(0, Math.round((at * 1000 - Date.now()) / 60000));
  return m < 1 ? 'in under a minute' : `in ${m} min`;
}

/** The jobs, kept current: reloaded when a job starts or ends, and every 2 s while one runs (its progress). */
export function useJobs() {
  let res = useApi<JobRow[]>('/api/jobs');
  let [, tick] = useState(0);
  useEvents(ev => {
    if (ev?.type === 'job') {
      res.reload();
    }
  });
  useEffect(() => {
    let again = () => res.reload();
    window.addEventListener(JOBS_CHANGED, again);
    return () => window.removeEventListener(JOBS_CHANGED, again);
  }, [res.reload]);
  let rows = (res.data || []).filter(j => !NOT_BACKGROUND.has(j.kind));
  let running = rows.filter(j => j.status === 'running');
  useEffect(() => {
    let t = setInterval(() => running.length ? res.reload() : tick(n => n + 1), running.length ? 2000 : 30000);
    return () => clearInterval(t);
  }, [running.length, res.reload]);
  return {rows, running, reload: res.reload};
}

/** One job: what it is, how far it has got, Stop while it runs, Try again when it can. */
function JobItem({j, reload}: {j: JobRow; reload: () => void}) {
  let [tone, label] = j.retry ? ['warn', `Trying again ${inMinutes(j.retry.at)} (${j.retry.attempt} of ${j.retry.of})`]
    : j.status === 'running' ? ['info', 'Working'] : j.status === 'done' ? ['good', 'Done'] : j.status === 'failed' ? ['bad', 'Failed'] : ['grey', 'Stopped'];
  let why = plainError(j.retry ? j.retry.error : j.status === 'failed' ? j.error : '');
  let again = async () => {
    try {
      await post(`/api/jobs/${j.id}/retry`);
      ToastQueue.info(j.retry ? `${j.title}: trying again now` : `${j.title}: started again`, {timeout: 3000});
      reload();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    }
  };
  let stop = async () => {
    try {
      await post(`/api/jobs/${j.id}/cancel`);
      ToastQueue.info(`${j.title}: stopping`, {timeout: 3000});
      reload();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    }
  };
  let running = j.status === 'running' && !j.retry;
  return (
    <div role="listitem" className="fu-job">
      <span className="fu-status" data-tone={tone}>{label}</span>
      <div style={{minWidth: 0, flex: 1}}>
        <b>{j.title}</b> <span className="fu-muted">{`${j.kind} · ${ago(j.created)}`}</span>
        {running && j.now && <div className="fu-muted fu-jobnow">{j.now}</div>}
        {why && <div className="fu-muted" style={{overflowWrap: 'anywhere'}}>{why}</div>}
        {running && (j.progress?.total ? (
          <ProgressBar aria-label={`${j.title}: progress`} value={j.progress.done} maxValue={j.progress.total}
            valueLabel={`${j.progress.done} of ${j.progress.total}`} size="S" styles={style({width: 'full', marginTop: 4})} />
        ) : (
          <ProgressBar aria-label={`${j.title}: working`} isIndeterminate size="S" styles={style({width: 'full', marginTop: 4})} />
        ))}
      </div>
      {j.status === 'running' && <button type="button" className="fu-btn fu-sm" onClick={stop}>Stop</button>}
      {(j.retry || (j.status === 'failed' && j.can_retry)) && (
        <button type="button" className="fu-btn fu-sm" onClick={again}>{j.retry ? 'Try now' : 'Try again'}</button>
      )}
    </div>
  );
}

/** The last hour's background work (System page). */
export function BackgroundJobs() {
  let {rows, reload} = useJobs();
  let shown = rows.filter(j => j.status === 'running' || Date.now() / 1000 - (j.finished || 0) < 3600).slice(0, 20);
  if (!shown.length) {
    return <p className="fu-muted" style={{margin: 0}}>Nothing in the last hour.</p>;
  }
  return <div className="fu-jobs" role="list">{shown.map(j => <JobItem key={j.id} j={j} reload={reload} />)}</div>;
}

/** The header's Jobs button: shows while something runs (with how many) or ended in the last 10 minutes; its list
 * has each job's progress and Stop. Opens by itself when the toast of a job just started says Show. */
export function JobsButton() {
  let {rows, running, reload} = useJobs();
  let [open, setOpen] = useState(false);
  useEffect(() => {
    let show = () => setOpen(true);
    window.addEventListener(JOBS_OPEN, show);
    return () => window.removeEventListener(JOBS_OPEN, show);
  }, []);
  let recent = rows.filter(j => j.status === 'running' || Date.now() / 1000 - (j.finished || 0) < 600).slice(0, 12);
  if (!recent.length && !open) {
    return null;
  }
  let n = running.length;
  return (
    <DialogTrigger isOpen={open} onOpenChange={setOpen}>
      <ActionButton isQuiet aria-label={n ? `Jobs, ${n} running` : 'Jobs'} UNSAFE_className={n ? 'fu-bellbtn fu-jobsrun' : 'fu-bellbtn'}>
        <Clock />
        <Text>{n ? `${n} running` : 'Jobs'}</Text>
      </ActionButton>
      <Popover placement="bottom end">
        <div className="fu-notes" role="region" aria-label="Jobs">
          <div className="fu-noteshead">
            <span className={style({font: 'title-sm'})}>Jobs</span>
          </div>
          {recent.length ? (
            <div className="fu-jobs fu-jobspop" role="list">{recent.map(j => <JobItem key={j.id} j={j} reload={reload} />)}</div>
          ) : (
            <div className="fu-notesempty">Nothing running. Long actions run here in the background while you go on working.</div>
          )}
          <div className="fu-notesfoot">
            <button type="button" className="fu-link" onClick={() => {
              setOpen(false);
              navigate('/system');
            }}>All background work</button>
          </div>
        </div>
      </Popover>
    </DialogTrigger>
  );
}
