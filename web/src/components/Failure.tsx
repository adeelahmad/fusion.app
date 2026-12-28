// Recordings whose run failed: why (the message, its traceback, and the lines of the run's log about it), what the
// file is now (there, 0 bytes, only in iCloud, can it be opened, does it read as sound: GET /api/triage/files/{id}),
// and trying them again (first in the watcher's queue, or a run of their own). FailedFiles.tsx lists them all.
import {ReactNode, useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Content} from '@react-spectrum/s2/Content';
import {Dialog, DialogContainer} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {Link} from '@react-spectrum/s2/Link';
import {StatusLight} from '@react-spectrum/s2/StatusLight';
import {Text} from '@react-spectrum/s2/Text';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import Refresh from '@react-spectrum/s2/icons/Refresh';
import {post, useApi} from '../api';
import {ago, clock, plural, size} from '../format';
import {runInBackground} from '../jobs';
import {Chip} from '../ui/fusion';
import {Facts} from './Page';

const codeBox = style({font: 'code-xs', backgroundColor: 'gray-50', borderRadius: 'default', padding: 12, whiteSpace: 'pre-wrap',
  overflowWrap: 'anywhere', overflow: 'auto', maxHeight: 320, borderWidth: 1, borderStyle: 'solid', borderColor: 'gray-200', margin: 0});

/** Try again: returns a message for a toast (or starts a job, shown by the caller). */
export async function retry(body: {ids?: number[]; all?: boolean; folder?: string}, onEnd?: () => void) {
  let r = await post<any>('/api/failed/retry', body);
  if (r.job) {
    // it runs in the background: the header's Jobs list has its progress and Stop, a toast says when it ends
    let n = body.ids?.length;
    await runInBackground({title: n ? `Transcribing ${plural(n, 'recording')} again` : 'Transcribing the failed recordings again',
      request: async () => ({job: r.job}), onEnd: () => onEnd?.()});
    return '';  // (runInBackground's toast says it)
  }
  let note = r.via === 'queue' ? `${plural(r.queued, 'recording')} first in the queue${r.paused ? ' (the watcher is paused: resume it)' : ''}` : 'Transcribing again';
  return r.unreachable ? `${note}; ${r.unreachable} can't be reached from here` : note;
}

/** The tone a reason's chip takes (FailedFiles' list and the dialog). */
export const REASON_TONE: Record<string, 'negative' | 'notice' | 'info' | undefined> = {
  empty: 'notice', icloud: 'info', gone: 'notice', permission: 'negative', unreadable: 'negative'
};

const TRANSCRIPT: Record<string, string> = {
  none: 'None', empty: 'Empty (0 bytes)', partial: 'Part of it (kept from a long run)',
  there: 'There (from before, or written before a later step failed)'
};

/** What the file is now, from GET /api/triage/files/{id} (it's probed as it's asked for: a few seconds). */
function FileNow({t}: {t: any}) {
  let a = t.audio;
  let r = t.on_remote;
  let here: ReactNode = t.exists === false
    ? (t.placeholder ? `Not on this computer: only its iCloud placeholder is (${t.placeholder}, ${size(t.bytes)})` : 'Not there any more')
    : t.exists == null ? `It can't be looked at: ${t.fs_error || 'no reason given'}`
      : t.icloud === 'dataless' ? `${size(t.size)}, kept in iCloud only (macOS downloads it when it's read)`
        : `${size(t.size)}${t.catalogued_size != null && t.catalogued_size !== t.size ? ` (${size(t.catalogued_size)} when it was catalogued)` : ''}${t.changed ? ', changed since it was catalogued' : ''}`;
  return (
    <Facts items={[
      ['Why', <span className={style({display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap'})}>
        <Chip tone={REASON_TONE[t.reason]}>{t.reason_label}</Chip><span>{t.reason_help}</span>
      </span>],
      ['Folder', t.folder ? `${t.folder}${t.folder_kind === 'remote' ? ' (on a remote)' : t.folder_kind === 'inbox' ? ' (sent here by another node)' : ''}` : 'Not in a watched folder'],
      ['On the remote', t.remote ? `${t.remote}: ${!r ? 'not asked' : r.exists ? `there, ${size(r.size)}` : r.exists === false ? 'not there any more' : r.error || 'no answer'}` : null],
      [t.remote ? 'Its copy here' : 'On this computer', t.remote && t.exists === false ? 'None now' : here],
      ['Can be opened', t.readable == null ? null : t.readable ? 'Yes' : `No: ${t.fs_error || 'no reason given'}`],
      ['Sound', a ? (a.ok ? [a.codec, clock(a.duration, true), a.sample_rate && `${a.sample_rate} Hz`, a.channels && plural(a.channels, 'channel'),
        a.video && 'with video'].filter(Boolean).join(', ') + ` (${a.tool})` : `None read: ${a.error || 'no audio in it'} (${a.tool})`)
        : t.exists && !t.tools?.ffprobe && !t.tools?.ffmpeg ? "Not probed: ffmpeg isn't installed (Settings › Queue and logs › Tools)" : null],
      ['First 30 s decoded', t.decode ? (t.decode.ok ? 'Yes, without errors' : `No: ${t.decode.error || 'ffmpeg failed'}`) : null],
      ['Transcript', TRANSCRIPT[t.transcript] || t.transcript],
      ['Stopped at', t.stage ? `${t.stage}${t.stages?.length > 1 ? ` (${t.stages.join(', ')})` : ''}` : null],
      ['Now', t.busy ? (t.busy === 'running' ? 'Being transcribed again' : 'Queued to be transcribed again') : null],
      ['Deleting it', t.deletable ? 'Can be deleted from its folder' : `Not from here: ${t.why_not}`]
    ]} />
  );
}

export function FailureDialog({id, onDone, onArchive, onDelete}: {
  id: number;
  onDone?: () => void;
  /** Given (the failed files' list): the dialog offers Archive and Delete, which the list opens. */
  onArchive?: () => void;
  onDelete?: () => void;
}) {
  let f = useApi<any>(`/api/failed/${id}`);
  let t = useApi<any>(`/api/triage/files/${id}`);
  let [busy, setBusy] = useState(false);
  let d = f.data;
  return (
    <Dialog size="L">
      {({close}) => (
        <>
          <Heading slot="title">{d ? `Why ${d.name} failed` : 'Why it failed'}</Heading>
          <Content>
            <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
              {!d && <span className={style({font: 'body-sm'})}>{f.error ? f.error.message : 'Loading…'}</span>}
              {d && <>
                <span className={style({font: 'body', color: 'negative', overflowWrap: 'anywhere'})}>{d.status}</span>
                <span className={style({font: 'body-xs', color: 'neutral-subdued', overflowWrap: 'anywhere'})}>{d.path}{d.at ? ` · ${ago(d.at)}` : ''}</span>
                <span className={style({font: 'heading-xs'})}>The file now</span>
                {t.data ? <FileNow t={t.data} /> : (
                  <span className={style({font: 'body-sm', color: 'neutral-subdued'})}>
                    {t.error ? `It couldn't be looked at: ${t.error.message}` : 'Looking at the file (its sound is probed)…'}
                  </span>
                )}
                {d.error && d.error !== d.status && <>
                  <span className={style({font: 'heading-xs'})}>What went wrong</span>
                  <pre className={codeBox}>{d.error}</pre>
                </>}
                <span className={style({font: 'heading-xs'})}>The run's log about it</span>
                {d.excerpt?.length ? <pre className={codeBox}>{d.excerpt.join('\n')}</pre>
                  : <span className={style({font: 'body-sm', color: 'neutral-subdued'})}>Not in the logs of the last runs (it may have failed in a run from the terminal, or before 2.7: run.log has those).</span>}
                {d.log && <Link href={`/system?log=runs/${encodeURIComponent(d.log)}`}>{`The whole log of that run (${d.log})`}</Link>}
              </>}
            </div>
          </Content>
          <ButtonGroup>
            <Button variant="secondary" onPress={close}>Close</Button>
            {onArchive && <Button variant="secondary" isDisabled={!d} onPress={onArchive}>Archive…</Button>}
            {onDelete && <Button variant="negative" fillStyle="outline" isDisabled={!t.data?.deletable} onPress={onDelete}>Delete…</Button>}
            <Button variant="accent" isDisabled={!d} isPending={busy} onPress={async () => {
              setBusy(true);
              try {
                let msg = await retry({ids: [id]}, onDone);
                if (msg) {
                  ToastQueue.positive(msg, {timeout: 4000});
                }
                onDone?.();
                close();
              } catch (e: any) {
                ToastQueue.negative(e.message);
              } finally {
                setBusy(false);
              }
            }}>Try again</Button>
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}

/** The recordings that failed, newest first, each with why and try again; and all of them again. */
export function FailedList({limit = 50}: {limit?: number}) {
  let res = useApi<any>(`/api/failed?limit=${limit}`);
  let [open, setOpen] = useState<number | null>(null);
  let rows: any[] = res.data?.failed || [];
  if (!rows.length) {
    return null;
  }
  let again = async (body: {ids?: number[]; all?: boolean}) => {
    try {
      let msg = await retry(body, () => res.reload());
      if (msg) {
        ToastQueue.positive(msg, {timeout: 4000});
      }
      res.reload();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    }
  };
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
      <div className={style({display: 'flex', gap: 12, alignItems: 'center', flexWrap: 'wrap'})}>
        <span className={style({font: 'body-sm'})}>{`${plural(res.data.total, 'recording')} failed on the last try.`}</span>
        <ActionButton size="S" onPress={() => again({all: true})}><Refresh /><Text>Try them all again</Text></ActionButton>
        <Link href="/watch#failed">Why each failed, archive or delete them (Watched folders)</Link>
      </div>
      {rows.map(r => (
        <div key={r.id} className={style({display: 'flex', gap: 12, alignItems: 'center', flexWrap: 'wrap', font: 'body-sm'})}>
          <StatusLight size="S" variant={r.queued ? 'informative' : 'negative'}>{r.queued ? 'queued again' : 'failed'}</StatusLight>
          <Link href={`/file/${r.id}`} isQuiet>{r.name}</Link>
          <span className={style({color: 'neutral-subdued', overflowWrap: 'anywhere', maxWidth: 640})}>{r.status}</span>
          <span className={style({color: 'neutral-subdued'})}>{ago(r.at)}</span>
          <ActionButton size="S" isQuiet onPress={() => setOpen(r.id)}>Why</ActionButton>
          <ActionButton size="S" isQuiet isDisabled={r.queued} onPress={() => again({ids: [r.id]})}>Try again</ActionButton>
        </div>
      ))}
      <DialogContainer onDismiss={() => setOpen(null)}>
        {open != null && <FailureDialog id={open} onDone={() => res.reload()} />}
      </DialogContainer>
    </div>
  );
}
