// Watched folders: new recordings are transcribed once they stop changing. A folder can be here, on a storage remote
// (Google Drive, S3, SFTP, a NAS over SMB or WebDAV...: listed every few minutes, each new recording fetched as its
// run starts, by a node with room), or on another node; it can take only some of its files, or leave more out (and
// every folder leaves out what the rules at the bottom say), transcribe only recordings where someone you've named
// speaks, be watched on one node only, or send its recordings to another node (copies: kept here too).
import {useEffect, useRef, useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {DialogContainer} from '@react-spectrum/s2/Dialog';
import {Disclosure, DisclosurePanel, DisclosureTitle} from '@react-spectrum/s2/Disclosure';
import {Link} from '@react-spectrum/s2/Link';
import {Switch} from '@react-spectrum/s2/Switch';
import {StatusLight} from '@react-spectrum/s2/StatusLight';
import {ProgressBar} from '@react-spectrum/s2/ProgressBar';
import {Text} from '@react-spectrum/s2/Text';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import Add from '@react-spectrum/s2/icons/Add';
import Cloud from '@react-spectrum/s2/icons/Cloud';
import Delete from '@react-spectrum/s2/icons/Delete';
import DeviceDesktop from '@react-spectrum/s2/icons/DeviceDesktop';
import Edit from '@react-spectrum/s2/icons/Edit';
import Refresh from '@react-spectrum/s2/icons/Refresh';
import Send from '@react-spectrum/s2/icons/Send';
import SocialNetwork from '@react-spectrum/s2/icons/SocialNetwork';
import {del, patch, post, useApi} from '../api';
import {ago, duration, plural, size, timeOfDay} from '../format';
import {useEvents} from '../events';
import {KINDS} from '../watch/SourceRules';
import {setParams, useLocation} from '../router';
import {act, usePause} from '../components/Pause';
import {Empty, Page, PageHeader, Panel, Section} from '../components/Page';
import {QueueList} from '../components/QueueList';
import {retry as retryFailed} from '../components/Failure';
import {FailedFiles} from '../components/FailedFiles';
import {Meter} from '../components/Charts';
import {prepSummary} from '../components/PrepOptions';
import {Chip} from '../ui/fusion';
import {Folder, FolderDialog, NodeRef} from '../watch/FolderDialog';
import {WatchFilters} from '../watch/Filters';
import {NotifyMenu} from '../notify/NotifyMenu';

const name = (p: string) => String(p || '').split('/').pop();
const LEFT: Record<string, [string, string]> = {image: ['picture', 'pictures'], document: ['document', 'documents'], email: ['email file', 'email files'], webpage: ['web page', 'web pages']};
const onlyRecordings = (kinds?: string[]) => !kinds?.length || kinds.every(k => k === 'audio' || k === 'video');
const SKIPPED: Record<string, string> = {type: 'not recordings', ignored: 'left out by the rules', hidden: 'hidden', only: 'not in what it takes', size: 'outside the sizes'};

export default function WatchPage() {
  let w = useApi<any>('/api/watch');
  let settings = useApi<any>('/api/settings');
  let [dialog, setDialog] = useState<{folder?: Folder; remote?: string} | null>(null);
  let loc = useLocation();
  let wanted = loc.params.get('watch');  // Storage > a remote > "Watch a folder on it"
  useEffect(() => {
    if (wanted) {
      setDialog({remote: wanted});
      setParams({watch: null});
    }
  }, [wanted]);
  let [live, setLive] = useState<any[]>([]);
  let [progress, setProgress] = useState<any>(null);
  let [fetching, setFetching] = useState<any>(null);
  useEvents(ev => {
    if (String(ev.type).startsWith('watch.')) {
      if (ev.type === 'watch.file') {
        setLive(l => [ev, ...l].slice(0, 30));
      } else if (ev.type === 'watch.progress') {
        setProgress(ev);
      } else if (ev.type === 'watch.fetch') {
        setFetching(ev);
      } else if (ev.type === 'watch.fetched') {
        setFetching(null);
      } else if (ev.type === 'watch.done' || ev.type === 'watch.run' || ev.type === 'watch.scan' || ev.type === 'watch.stopped') {
        setProgress(ev.type === 'watch.done' ? null : progress);
        if (ev.type !== 'watch.scan') {
          setFetching(null);
        }
        w.reload();
      }
    } else if (ev.type === 'node.received' || ev.type === 'pause') {
      w.reload();
    }
  });
  let pause = usePause();
  let nodePaused = !!pause.data?.here.paused.paused;  // this node's work as a whole (the side panel's Pause)
  let st = settings.data?.settings || {};
  let defaultKnown = !!(st.watch_only_known_voices || st.only_known_voices);
  let folders: Folder[] = w.data?.folders || [];
  let status = w.data?.status;
  let running = status?.running;
  let nodes: NodeRef[] = w.data?.nodes || [];
  let me: NodeRef | null = w.data?.me || null;
  let nodeName = (id?: string) => !id ? '' : id === me?.id ? `${me?.name} (here)` : nodes.find(n => n.id === id)?.name || id.slice(0, 7);
  let recent = [...live, ...(w.data?.recent || [])].filter((r, i, all) => all.findIndex(x => x.file === r.file && x.kind === r.kind) === i).slice(0, 25);
  let lanes = (progress?.lanes || running?.progress?.lanes || []) as any[];
  let fetch = fetching || status?.fetching;
  let hasRemote = folders.some(f => f.kind === 'remote');

  let sendNow = async (f: Folder) => {
    try {
      let got = await post<any>(`/api/watch/${f.id}/send`, {});
      ToastQueue.positive(got.queued ? `${plural(got.queued, 'recording')} queued to send` : `All ${plural(got.files, 'recording')} were sent before`, {timeout: 4000});
      w.reload();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    }
  };
  let retry = async (files: string[]) => {
    try {
      let got = await post<any>('/api/watch/retry', {files});
      ToastQueue.positive(`${plural(got.queued, 'recording')} first in the queue`, {timeout: 3000});
      w.reload();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    }
  };

  return (
    <Page>
      <PageHeader title="Watched folders"
        description="New recordings in these folders are transcribed once they stop changing, so files still copying or recording are left alone. Folders here are looked at every minute, folders on a storage remote every few, also while a run goes."
        actions={<>
          <StatusLight variant={!w.data?.active ? 'neutral' : status?.paused || status?.draining ? 'notice' : 'positive'}>
            {!w.data?.active ? 'Not watching' : status?.paused ? 'Paused' : status?.draining ? 'Pausing after this run' : status?.scanning ? 'Looking now' : 'Watching'}
          </StatusLight>
          {(status?.paused || status?.draining) ? (
            <Button variant="secondary" onPress={async () => {
              if (nodePaused) {
                await act('resume', 'here');  // the whole node: sending and copying too
              } else {
                await post('/api/system/watcher/resume');
              }
              w.reload();
            }}>Resume</Button>
          ) : (
            <Button variant="secondary" onPress={async () => {
              await post('/api/watch/scan');
              w.reload();
            }}><Refresh /><Text>{w.data?.active ? 'Look now' : 'Start watching'}</Text></Button>
          )}
          {running && <Button variant="negative" fillStyle="outline" onPress={() => post('/api/watch/stop')}>Stop this run</Button>}
          <Button variant="accent" onPress={() => setDialog({})}><Add /><Text>Add a folder</Text></Button>
        </>} />
      {w.data?.active && status && (
        <Panel>
          <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
            <div className={style({display: 'flex', gap: 24, flexWrap: 'wrap', font: 'body-sm'})}>
              <span>{status.scanning ? `Looking now (since ${ago(status.scanning)})` : status.last_scan ? `Last look ${ago(status.last_scan)}` : 'First look going'}</span>
              <span>{status.settling ? `${plural(status.settling, 'file')} waiting to stay unchanged for ${duration(status.settle)}` : 'Nothing still changing'}</span>
              {!!status.queued && <span>{plural(status.queued, 'file')} queued for the next run</span>}
              {!!status.waiting && <span>{`${plural(status.waiting, 'recording')} on remotes left for a node with room (this one's busy)`}</span>}
              {!!status.elsewhere_count && <span>{plural(status.elsewhere_count, 'file')} left to another node</span>}
              <Link href="/system">Workers and logs</Link>
            </div>
            {fetch && (
              <div className={style({display: 'flex', flexDirection: 'column', gap: 4})}>
                <span className={style({font: 'heading-sm', overflowWrap: 'anywhere'})}>
                  {`Fetching ${name(fetch.file)} for the run`}{fetch.count > 1 ? ` (${fetch.index} of ${fetch.count})` : ''}
                </span>
                <ProgressBar aria-label="Fetching" isIndeterminate={!fetch.size} value={fetch.bytes || 0} maxValue={fetch.size || 1}
                  valueLabel={fetch.size ? `${size(fetch.bytes || 0)} of ${size(fetch.size)}` : undefined} />
                <span className={style({font: 'body-xs', color: 'neutral-subdued', overflowWrap: 'anywhere'})}>{fetch.file}</span>
              </div>
            )}
            {running && (
              <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
                <span className={style({font: 'heading-sm'})}>
                  Transcribing {plural(running.files, 'file')}{running.known_only ? ' (with a known voice)' : ''}, started {ago(running.started)}
                </span>
                <ProgressBar aria-label="Run progress" value={progress?.files_done ?? running.done ?? 0} maxValue={progress?.files_total || running.files || 1}
                  valueLabel={`${progress?.files_done ?? running.done ?? 0} of ${progress?.files_total || running.files}${(progress?.eta_s ?? running.progress?.eta_s) != null ? ` · about ${duration(progress?.eta_s ?? running.progress?.eta_s)} left` : ''}`} />
                {lanes.map((l: any, i: number) => (
                  <span key={i} className={style({font: 'body-sm', overflowWrap: 'anywhere'})}>
                    <span className={style({color: 'neutral-subdued'})}>Worker {i + 1}:</span> {name(l.file)} · {l.stage}{l.pct != null ? ` ${l.pct}%` : ''}
                  </span>
                ))}
                {!lanes.length && <span className={style({font: 'body-sm', color: 'neutral-subdued'})}>Starting: loading models and reading the files (a first run can take a few minutes).</span>}
                {running.log && <span className={style({font: 'body-sm'})}><Link href={`/system?log=runs/${encodeURIComponent(running.log)}`}>Read this run's log</Link>{running.pid ? ` · pid ${running.pid}` : ''}</span>}
              </div>
            )}
            {!!status.errors?.length && (
              <div className={style({display: 'flex', flexDirection: 'column', gap: 2, font: 'body-sm', color: 'negative'})}>
                {status.errors.slice(-4).map((e: string, i: number) => <span key={i} className={style({overflowWrap: 'anywhere'})}>{e}</span>)}
              </div>
            )}
            {!!status.fetch_failed?.length && (
              <div className={style({display: 'flex', flexDirection: 'column', gap: 4, font: 'body-sm'})}>
                <span className={style({font: 'heading-xs'})}>Downloads that failed</span>
                {status.fetch_failed.map((x: any) => (
                  <div key={x.file} className={style({display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap'})}>
                    <span className={style({overflowWrap: 'anywhere'})}>{name(x.file)}</span>
                    <span className={style({color: 'neutral-subdued', overflowWrap: 'anywhere'})}>
                      {`${x.error} (${plural(x.tries, 'try', 'tries')}; ${x.tries >= 5 ? 'given up' : `tried again at ${timeOfDay(x.next)}`})`}
                    </span>
                    <ActionButton size="S" onPress={() => retry([x.file])}><Text>Try now</Text></ActionButton>
                  </div>
                ))}
              </div>
            )}
            {(!!status.settling_files?.length || !!status.elsewhere?.length || !!status.queued_files?.length || !!status.waiting_files?.length) && (
              <Disclosure isQuiet>
                <DisclosureTitle>Which files</DisclosureTitle>
                <DisclosurePanel>
                  <div className={style({display: 'flex', flexDirection: 'column', gap: 2, font: 'body-sm'})}>
                    {(status.settling_files || []).map((s: any) => (
                      <span key={s.file} className={style({overflowWrap: 'anywhere'})}>Changing: {name(s.file)} <span className={style({color: 'neutral-subdued'})}>(taken in {duration(s.left)} if it stays as it is)</span></span>
                    ))}
                    {(status.queued_files || []).map((f: string) => <span key={f} className={style({overflowWrap: 'anywhere'})}>Queued: {name(f)}</span>)}
                    {(status.waiting_files || []).map((f: string) => <span key={f} className={style({overflowWrap: 'anywhere'})}>For a node with room: {f}</span>)}
                    {(status.elsewhere || []).map((s: any) => (
                      <span key={s.file} className={style({overflowWrap: 'anywhere'})}>
                        {s.reason === 'deferred' ? 'Left to a faster node' : 'Claimed by'} {s.node}: {name(s.file)}
                        {s.until && isFinite(s.until) ? <span className={style({color: 'neutral-subdued'})}> (until {timeOfDay(s.until)})</span> : null}
                      </span>
                    ))}
                  </div>
                </DisclosurePanel>
              </Disclosure>
            )}
          </div>
        </Panel>
      )}
      <Section title="Folders" attn="high">
        {!folders.length ? (
          <Empty title="No folders yet">
            <div className={style({display: 'flex', flexDirection: 'column', gap: 12, alignItems: 'center'})}>
              <span>Add the folder your recorder or phone saves to: here, on a NAS, or in a cloud (Google Drive, Dropbox, S3...).</span>
              <Button variant="accent" onPress={() => setDialog({})}><Add /><Text>Add a folder</Text></Button>
            </div>
          </Empty>
        ) : (
          <div className="fu-folders">
            {folders.map(f => (
              <FolderCard key={f.id} f={f} defaultKnown={defaultKnown} nodeName={nodeName} hasNodes={!!nodes.length}
                onEdit={() => setDialog({folder: f})} onSend={() => sendNow(f)} onChanged={w.reload} />
            ))}
          </div>
        )}
        {!!w.data?.config_folders?.length && (
          <span className={style({font: 'body-sm', color: 'neutral-subdued'})}>Also watched, from the config file: {w.data.config_folders.join(', ')}</span>
        )}
        {hasRemote && (
          <span className={style({font: 'body-sm', color: 'neutral-subdued'})}>
            Recordings on remotes are fetched to this computer only as their run starts (within Storage &gt; Caches &gt; Mirror), and their transcripts copied back next to them. <Link href="/storage">Storage</Link>
          </span>
        )}
      </Section>
      {!!w.data?.inbox?.length && (
        <Section title="Sent here by other nodes" description={`Recordings other nodes send to be transcribed here land in ${w.data.inbox_root}, and are watched by themselves.`}>
          <div className={style({display: 'flex', flexDirection: 'column', gap: 4, font: 'body-sm'})}>
            {w.data.inbox.map((f: any) => (
              <span key={f.path} className={style({overflowWrap: 'anywhere'})}>
                <span className={style({font: 'code-sm'})}>{f.path}</span> <span className={style({color: 'neutral-subdued'})}>from {f.from}{f.folder ? ` (${f.folder})` : ''}</span>
              </span>
            ))}
          </div>
        </Section>
      )}
      {w.data?.active && (status?.queued > 0 || running) && (
        <Section title="Queue" description="Files waiting for the next run: drag to change the order, or skip some. Recordings on remotes are fetched as their run starts.">
          <QueueList queue={status?.queue || []} batch={status?.batch} onChanged={w.reload} />
        </Section>
      )}
      <FailedSection />
      <Section title="Recently" description="What was done with recordings in these folders. With known voices only, a recording no one you know speaks in is listed as “voices only”: name one of its voices on People and it's transcribed on the next look.">
        <div className={style({display: 'flex', flexDirection: 'column', gap: 4})}>
          {recent.map((r: any, i: number) => (
            <div key={i} className={style({display: 'flex', gap: 12, font: 'body-sm', flexWrap: 'wrap'})}>
              <StatusLight variant={r.kind === 'ok' || r.kind === 'sent' ? 'positive' : r.kind === 'failed' ? 'negative' : r.kind === 'voices' ? 'informative' : 'neutral'} size="S">
                {r.kind === 'voices' ? 'voices only' : r.kind || 'done'}
              </StatusLight>
              <span className={style({overflowWrap: 'anywhere'})}>{name(r.remote || r.file)}</span>
              {r.remote && <span className={style({color: 'neutral-subdued', overflowWrap: 'anywhere'})}>{r.remote.slice(0, r.remote.indexOf(':') + 1)}</span>}
              <span className={style({color: 'neutral-subdued'})}>{r.status}</span>
              {r.at && <span className={style({color: 'neutral-subdued'})}>{ago(r.at)}</span>}
            </div>
          ))}
          {!recent.length && <span className={style({font: 'body-sm', color: 'neutral-subdued'})}>
            {running ? 'The run going now hasn\'t finished a file yet (see above).' : 'Nothing yet.'}
          </span>}
        </div>
      </Section>
      <WatchFilters folders={folders} onSaved={w.reload} />
      <DialogContainer onDismiss={() => setDialog(null)}>
        {dialog && <FolderDialog folder={dialog.folder} startRemote={dialog.remote} nodes={nodes} me={me} defaultKnown={defaultKnown}
          defaultPoll={Number(st.remote_poll_minutes || 5)} onDone={w.reload} />}
      </DialogContainer>
    </Page>
  );
}

function FolderCard({f, defaultKnown, nodeName, hasNodes, onEdit, onSend, onChanged}: {
  f: Folder; defaultKnown: boolean; nodeName: (id?: string) => string; hasNodes: boolean;
  onEdit: () => void; onSend: () => void; onChanged: () => void;
}) {
  let o = f.options || {};
  let remote = f.kind === 'remote';
  let elsewhere = f.seen === -2;
  let known = o.only_known_voices == null ? defaultKnown : o.only_known_voices;
  let rules: string[] = [];
  if (o.only?.length) {
    rules.push(`only ${o.only.join(', ')}`);
  }
  if (o.ignore?.length) {
    rules.push(`leaves out ${o.ignore.join(', ')}`);
  }
  if (o.min_size || o.max_size) {
    rules.push([o.min_size && `from ${o.min_size}`, o.max_size && `up to ${o.max_size}`].filter(Boolean).join(' '));
  }
  if (o.global_ignore === false) {
    rules.push('its own rules alone');
  }
  let r = f.remote;
  let skipped = r ? Object.entries(r.skipped || {}).filter(([, n]) => n > 0) : [];
  return (
    <div className={'fu-card fu-folder' + (f.enabled ? '' : ' fu-off')}>
      <span className="fu-ficon" aria-hidden="true">{remote ? <Cloud /> : elsewhere ? <SocialNetwork /> : <DeviceDesktop />}</span>
      <div style={{minWidth: 0}}>
        <div className="fu-fpath">{f.path}</div>
        <div className="fu-fmeta">
          <span>{known ? 'Known voices only' : 'Every voice'}</span>
          {!!o.kinds?.length && <span>{`takes ${o.kinds.map(k => (KINDS.find(([id]) => id === k)?.[1] || k).toLowerCase()).join(', ')}`}</span>}
          {prepSummary(o.prep) && <span>{`before transcribing: ${prepSummary(o.prep)}`}</span>}
          {hasNodes && <span>{!o.nodes?.length ? (remote ? 'any node with room' : 'any node') : `on ${o.nodes.map(nodeName).join(', ')}`}</span>}
          {o.send_to && <span>{`sent to ${nodeName(o.send_to)}`}</span>}
          {remote && <span>{o.upload_outputs === false ? 'transcripts stay here' : 'transcripts copied back'}</span>}
          {rules.map(x => <span key={x}>{x}</span>)}
        </div>
        <div className="fu-fmeta">
          {elsewhere ? <span>{`watched on ${(o.nodes || []).map(nodeName).join(', ')}`}</span> : (
            <>
              <span>{f.files != null ? plural(f.files, onlyRecordings(o.kinds) ? 'recording' : 'file') : 'not looked at yet'}</span>
              {remote && r ? (
                <>
                  <span>{r.listing ? 'listing it now' : r.listed ? `listed ${ago(r.listed)}` : 'not listed yet'}</span>
                  {r.next && !r.listing && <span>{r.next * 1000 > Date.now() ? `next in ${duration(Math.max(0, r.next - Date.now() / 1000))}` : 'next look'}</span>}
                  {!!skipped.length && <span>{`left out: ${skipped.map(([k, n]) => `${n} ${SKIPPED[k] || k}`).join(', ')}`}</span>}
                </>
              ) : f.last_scan ? <span>{`looked ${ago(f.last_scan)}`}</span> : null}
            </>
          )}
          {f.sending && (f.sending.sent + f.sending.queued + f.sending.sending + f.sending.failed > 0) && (
            <span>
              {`To ${nodeName(f.sending.peer)}: ${f.sending.sent} sent`}{f.sending.queued + f.sending.sending ? `, ${f.sending.queued + f.sending.sending} waiting` : ''}
              {f.sending.failed ? `, ${f.sending.failed} failed (tried again later): ${f.sending.errors?.[0]?.error || ''}` : ''}
            </span>
          )}
        </div>
        {!elsewhere && f.left_kinds && <LeftKinds f={f} onChanged={onChanged} />}
        {f.note && <div style={{marginTop: 6}}><Chip tone="negative">{f.note}</Chip></div>}
        {!elsewhere && f.progress && <FolderProgress p={f.progress} folder={f.path} onChanged={onChanged} />}
      </div>
      <div className={style({display: 'flex', gap: 4, alignItems: 'center'})}>
        <Switch aria-label={`Watch ${f.path}`} isSelected={!!f.enabled} onChange={async on => {
          await patch(`/api/watch/${f.id}`, {enabled: on ? 1 : 0});
          onChanged();
        }} />
        {o.send_to && <ActionButton isQuiet aria-label="Send what's there now" onPress={onSend}><Send /></ActionButton>}
        <NotifyMenu scope="folders" id={f.path} kind="transcribed" what={f.path} compact />
        <ActionButton isQuiet aria-label={`Change ${f.path}`} onPress={onEdit}><Edit /></ActionButton>
        <ActionButton isQuiet aria-label={`Stop watching ${f.path}`} onPress={async () => {
          await del(`/api/watch/${f.id}`);
          onChanged();
        }}><Delete /></ActionButton>
      </div>
    </div>
  );
}

/** What's in the folder that it doesn't take in, and a button to take those kinds in too. */
function LeftKinds({f, onChanged}: {f: Folder; onChanged: () => void}) {
  let [busy, setBusy] = useState(false);
  let left = Object.entries(f.left_kinds || {}).filter(([, n]) => n > 0);
  if (!left.length) {
    return null;
  }
  let files = left.reduce((n, [, x]) => n + x, 0);
  return (
    <div className="fu-fmeta" style={{alignItems: 'center'}}>
      <span>{`Not taken in: ${left.map(([k, n]) => plural(n, ...(LEFT[k] || ['file', 'files']))).join(', ')}`}</span>
      <ActionButton size="S" isPending={busy} onPress={async () => {
        setBusy(true);
        try {
          await patch(`/api/watch/${f.id}`, {options: {...f.options, kinds: ['audio', 'video', ...left.map(([k]) => k)]}});
          onChanged();
        } catch (e: any) {
          ToastQueue.negative(e.message);
        } finally {
          setBusy(false);
        }
      }}>{files === 1 ? 'Take it in too' : 'Take them in too'}</ActionButton>
    </div>
  );
}

/** How far a folder is: transcribed, waiting, voices only, set aside and failed (failed ones aren't tried again
 * by themselves: Retry failed takes them, first in the queue). */
function FolderProgress({p, folder, onChanged}: {p: NonNullable<Folder['progress']>; folder: string; onChanged: () => void}) {
  let [busy, setBusy] = useState(false);
  let taken = p.taken || 0;
  let total = taken + p.done + p.waiting + p.voices + p.other + p.failed;
  if (!total) {
    return null;
  }
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 4, marginTop: 8})}>
      <Meter label={`How far ${folder} is`} parts={[
        {label: 'Transcribed', value: p.done, tone: 'good'},
        ...(taken ? [{label: 'Taken in', value: taken, tone: 'good' as const}] : []),
        {label: 'Waiting', value: p.waiting, tone: 'grey'},
        {label: 'Voices only', value: p.voices, tone: 'info'},
        {label: 'Set aside', value: p.other, tone: 'warn'},
        {label: 'Failed', value: p.failed, tone: 'bad'}
      ]} />
      {p.failed > 0 && (
        <div>
          <ActionButton size="S" isQuiet isPending={busy} onPress={async () => {
            setBusy(true);
            try {
              ToastQueue.positive(await retryFailed({folder}), {timeout: 4000});
              onChanged();
            } catch (e: any) {
              ToastQueue.negative(e.message);
            } finally {
              setBusy(false);
            }
          }}><Refresh /><Text>{`Retry ${plural(p.failed, 'failed recording')}`}</Text></ActionButton>
        </div>
      )}
    </div>
  );
}

/** The failed recordings, grouped by why (0 bytes, in iCloud only, unreadable, gone, no permission...): each one looked
 * into, tried again, archived to a remote, or deleted from its folder after two confirmations. */
function FailedSection() {
  let f = useApi<any>('/api/failed?limit=1');
  let at = useRef<HTMLDivElement>(null);
  let some = !!f.data?.total || !!f.data?.invalid;
  // the Dashboard's "Invalid source files" links here (?show=invalid#failed)
  let show = new URLSearchParams(window.location.search).get('show') || undefined;
  useEffect(() => {  // System > Failed links here (#failed)
    if (some && window.location.hash === '#failed') {
      at.current?.scrollIntoView({block: 'start'});
    }
  }, [some]);
  if (!some) {
    return null;
  }
  return (
    <div id="failed" ref={at}>
      <Section title="Failed and invalid files" description="Recordings whose last run failed, grouped by why, and invalid source files: files that can't be decoded or hold 0 bytes, kept apart because the file is broken, not Fusion. Pick one to see what its file is now; check their sound, try them again, archive them as they are to a remote, or delete them from their folders.">
        <FailedFiles onChanged={f.reload} kind={show} />
      </Section>
    </div>
  );
}
