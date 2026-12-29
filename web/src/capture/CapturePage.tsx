// /capture - everything that brings files in: record, add files or a link by hand, what's being read now, and the
// sources that bring things in by themselves, each with its own card.
import {pausedUntil, pauseClips, resumeClips} from './clips';
import {ReactNode, useEffect, useRef, useState} from 'react';
import {FeedCard, FollowDialog, Followed} from './feeds';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Content, Dialog, DialogContainer, Heading} from '@react-spectrum/s2/Dialog';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {patch, post, put, qs, useApi} from '../api';
import {ErrorNote, Loading, Page, PageHeader, Section} from '../components/Page';
import {CaptureSettings} from '../components/CaptureSettings';
import {retry} from '../components/Failure';
import {MailSettings} from '../components/MailSettings';
import {act, usePause} from '../components/Pause';
import {PhoneSettings} from '../components/PhoneSettings';
import {useEvents} from '../events';
import {ago, date, duration, plural, size} from '../format';
import {Act, CardHead, Facts, Fold, List, PlacePage, Row, State, usePicked} from '../place/parts';
import {navigate} from '../router';
import {Card, Found} from '../search/model';
import {go} from '../shell/Shell';
import {Line, LineIcon} from '../shell/icons';
import {countsChanged} from '../shell/counts';
import {Folder, FolderDialog, NodeRef} from '../watch/FolderDialog';
import {KINDS} from '../watch/SourceRules';
import {PhotosFrom} from './PhotosFrom';
import {BringNotes} from './BringNotes';
import {useIntent} from '../spotlight/intent';
import {addFiles, addLink, again, filesOf, forget, pickFiles, useAdding} from './add';
import {record, useRecording} from './record';
import './capture.css';

/** A folder's name; the one that keeps what you add here says so. */
const nameOf = (p: string) => {
  let last = String(p || '').split(/[/\\]/).filter(Boolean).pop() || p;
  return last === 'added' ? 'Added by you' : last === 'feeds' ? 'From what you follow' : last;
};
const kindsOf = (k?: string[]) => (k?.length ? k.map(x => (KINDS.find(([id]) => id === x)?.[1] || x)).join(', ') : 'Audio and video');
const oops = (e: any) => {
  ToastQueue.negative(e?.message || String(e));
};

interface Source {key: string; icon: LineIcon; title: string; meta: string; tone: 'good' | 'wait' | 'bad' | 'off'; state: string; card: () => ReactNode}

function LinkDialog() {
  let [url, setUrl] = useState('');
  let [busy, setBusy] = useState(false);
  let [error, setError] = useState('');
  return (
    <Dialog size="S">
      {({close}) => {
        let send = async () => {
          setBusy(true);
          setError('');
          try {
            await addLink(url.trim());
            close();
          } catch (e: any) {
            setError(e.message);
          } finally {
            setBusy(false);
          }
        };
        return (
          <>
            <Heading slot="title">Paste a link</Heading>
            <Content>
              <form onSubmit={e => {
                e.preventDefault();
                void send();
              }}>
                <TextField label="Link" value={url} onChange={setUrl} autoFocus inputMode="url" placeholder="https://" description="A web page, or a file on the web such as a PDF. Pages behind a sign-in can’t be read." />
              </form>
              <ErrorNote error={error} />
            </Content>
            <ButtonGroup>
              <Button variant="secondary" onPress={close}>Cancel</Button>
              <Button variant="accent" isPending={busy} isDisabled={!url.trim()} onPress={send}>Add</Button>
            </ButtonGroup>
          </>
        );
      }}
    </Dialog>
  );
}

function Tile({icon, title, note, main, onPress}: {icon: LineIcon; title: string; note: string; main?: boolean; onPress: () => void}) {
  return <button type="button" className="fu-captile" data-main={main || undefined} onClick={onPress}><Line name={icon} size={30} /><span><b>{title}</b><i>{note}</i></span></button>;
}

function Bar({title, note, value, children}: {title: string; note?: string; value?: number | null; children?: ReactNode}) {
  return (
    <li className="fu-capwork">
      <div><b>{title}</b><span>{note}</span>{children}</div>
      <progress aria-label={title} max={1} {...(value == null ? {} : {value})} />
    </li>
  );
}

/** Files taken from one folder last. */
function JustIn({folder}: {folder: string}) {
  let r = useApi<Found>(`/api/search/all${qs({every: 1, sort: 'added', folder, per: 5, quiet: 1})}`);
  if (r.error) {
    return <p className="fu-muted">{r.error.message}</p>;
  }
  return r.data ? (
    r.data.results.length ? <ul className="fu-plainlist">{r.data.results.map((c: Card) => <li key={c.ref}><a href={c.href} onClick={e => go(e, c.href)}>{c.title}{c.dated ? `, ${date(c.dated)}` : ''}</a></li>)}</ul>
      : <p className="fu-muted">Nothing from here yet.</p>
  ) : <Loading />;
}

function FolderCard({f, onChange, reload, nodeName}: {f: Folder; onChange: () => void; reload: () => void; nodeName: (id: string) => string}) {
  let o = f.options || {};
  let p = f.progress;
  let left = Object.values(f.left_kinds || {}).reduce((a, b) => a + b, 0);
  let kinds = o.kinds?.length ? o.kinds : ['audio', 'video'];
  let steps = [
    kinds.some(k => k === 'audio' || k === 'video') && 'What is said is written down',
    kinds.some(k => k === 'audio' || k === 'video') && 'Speakers are matched to the people you know',
    kinds.some(k => k === 'image' || k === 'video') && 'Faces, things and words are found in pictures',
    kinds.some(k => k === 'document' || k === 'webpage') && 'Text, tables and scanned pages are read',
    kinds.includes('email') && 'Email is read, with its attachments',
    'People, places and topics go on the map'
  ].filter(Boolean) as string[];
  let rules = [o.only?.length && `Only ${o.only.join(', ')}`, o.ignore?.length && `Not ${o.ignore.join(', ')}`, o.min_size && `From ${o.min_size}`, o.max_size && `Up to ${o.max_size}`].filter(Boolean) as string[];
  return (
    <>
      <CardHead type="Watched folder" title={nameOf(f.path)} meta={`${f.kind === 'remote' ? 'On a storage remote' : 'On this computer'}${f.files != null ? `, ${plural(f.files, 'file')}` : ''}`}>
        {f.enabled ? <Act icon="add" main onPress={() => post('/api/watch/scan').then(() => {
          ToastQueue.positive('Looking in your folders now', {timeout: 3000});
          reload();
        }, oops)}>Look now</Act> : <Act main icon="play" onPress={() => patch(`/api/watch/${f.id}`, {enabled: 1}).then(reload, oops)}>Turn on</Act>}
        <Act icon="settings" onPress={onChange}>Change</Act>
        {!!f.enabled && <Act icon="pause" onPress={() => patch(`/api/watch/${f.id}`, {enabled: 0}).then(reload, oops)}>Turn off</Act>}
      </CardHead>
      {f.note && <p className="fu-capnote" data-bad>{f.note}</p>}
      <Facts rows={[['Folder', <span className="fu-cappath">{f.path}</span>], ['Last look', f.last_scan ? ago(f.last_scan) : 'Not yet']]} />
      <div className="fu-folds">
        <Fold store="capture.open" first={['steps']} id="steps" title="What happens to new files" note={plural(steps.length, 'step')}>{() => <ol className="fu-placesteps">{steps.map(s => <li key={s}>{s}</li>)}</ol>}</Fold>
        <Fold store="capture.open" id="new" title="Just in">{() => <JustIn folder={f.path} />}</Fold>
        {p && <Fold store="capture.open" id="far" title="How far it is" note={p.waiting ? `${p.waiting} waiting` : 'All read'}>{() => (
          <Facts rows={[['Written down', p.done || ''], ['Taken in', p.taken || ''], ['Waiting', p.waiting || ''], ['Voices only', p.voices || ''], ['Set aside', p.other || ''], ['Failed', p.failed || '']]} />)}</Fold>}
        <Fold store="capture.open" id="kinds" title="Kinds taken in" note={kindsOf(o.kinds)}>{() => (
          <><p className="fu-muted">{`${kindsOf(o.kinds)}.${left ? ` ${plural(left, 'file')} of other kinds here ${left === 1 ? 'isn’t' : 'aren’t'} taken in.` : ''}`}</p>
            {left > 0 && <Act onPress={() => patch(`/api/watch/${f.id}`, {options: {...o, kinds: [...kinds, ...Object.keys(f.left_kinds || {})]}}).then(reload, oops)}>Take those in too</Act>}</>)}</Fold>
        <Fold store="capture.open" id="out" title="Left out" note={rules.length ? plural(rules.length, 'rule') : 'System files'}>{() => (
          <><ul className="fu-plainlist">{rules.map(r => <li key={r}>{r}</li>)}</ul><p className="fu-muted">{o.global_ignore === false ? 'Only these rules hold here.' : 'And what every folder leaves out.'} <a href="/watch" onClick={e => go(e, '/watch')}>See the rules</a></p></>)}</Fold>
        {!!p?.failed && <Fold store="capture.open" id="failed" title="Failed" note={plural(p.failed, 'file')}>{() => (
          <div className="fu-placeacts"><Act onPress={() => retry({folder: f.path}).then(said => {
            ToastQueue.positive(said, {timeout: 4000});
            reload();
          }, oops)}>Try them again</Act><Act href="/search?f.kind=failed">See why</Act></div>)}</Fold>}
        <Fold store="capture.open" id="where" title="Who reads it" note={o.send_to ? nodeName(o.send_to) : o.nodes?.length ? o.nodes.map(nodeName).join(', ') : 'Any machine'}>{() => (
          <Facts rows={[['Read on', o.nodes?.length ? o.nodes.map(nodeName).join(', ') : 'Any of your machines'], ['Sent to', o.send_to ? nodeName(o.send_to) : ''], ['Voices', o.only_known_voices ? 'Only recordings with someone you know' : 'Everyone'],
            ...(f.kind === 'remote' ? [['Transcripts', o.upload_outputs === false ? 'Stay here' : 'Copied back next to the recordings'] as [string, string]] : [])]} />)}</Fold>
      </div>
    </>
  );
}

export default function CapturePage() {
  let w = useApi<any>('/api/watch');
  let settings = useApi<any>('/api/settings');
  let mail = useApi<any>('/api/mail');
  let phones = useApi<any>('/api/phones');
  let feeds = useApi<{feeds: Followed[]}>('/api/feeds');
  let clips = useApi<any>('/api/clips/settings');
  let screen = useApi<any>('/api/capture');
  let adding = useAdding();
  let rec = useRecording();
  let pause = usePause();
  let [dialog, setDialog] = useState<'link' | 'follow' | 'screen' | {folder?: Folder} | null>(null);
  let [progress, setProgress] = useState<any>(null);
  let [fetching, setFetching] = useState<any>(null);
  let [over, setOver] = useState(false);
  let depth = useRef(0);
  useIntent(['record', 'files', 'link', 'folder'], i => (i.do === 'record' ? void record() : i.do === 'files' ? pickFiles() : setDialog(i.do === 'link' ? 'link' : {})));
  useEvents(ev => {
    let t = String(ev.type);
    if (t === 'watch.progress') {
      setProgress(ev);
    } else if (t === 'watch.fetch') {
      setFetching(ev);
    } else if (t.startsWith('watch.') && t !== 'watch.log') {
      if (t !== 'watch.scan') {
        setFetching(null);
      }
      if (t === 'watch.done' || t === 'watch.stopped') {
        setProgress(null);
      }
      w.reload();
    }
  });
  useEffect(() => {
    if (!adding.length) {
      w.reload();
      countsChanged();
    }
  }, [adding.length]);
  let nodes: NodeRef[] = w.data?.nodes || [];
  let me: NodeRef | null = w.data?.me || null;
  let nodeName = (id: string) => (id === me?.id ? `${me?.name} (here)` : nodes.find(n => n.id === id)?.name || id.slice(0, 7));
  let st = settings.data?.settings || {};
  let status = w.data?.status;
  let running = status?.running;
  let lanes: any[] = progress?.lanes || running?.progress?.lanes || [];
  let left = progress?.eta_s ?? running?.progress?.eta_s;
  let fetch = fetching || status?.fetching;
  let paused = !!pause.data?.here.paused.paused;

  let sources: Source[] = [
    ...((w.data?.folders || []) as Folder[]).map((f): Source => ({
      key: `f${f.id}`, icon: 'folder', title: nameOf(f.path), meta: `Watched folder${f.files != null ? `, ${plural(f.files, 'file')}` : ''}${f.note ? `, ${f.note}` : ''}`,
      tone: !f.enabled ? 'off' : f.note ? 'wait' : 'good', state: !f.enabled ? 'Off' : f.note ? 'Waiting' : 'On',
      card: () => <FolderCard f={f} onChange={() => setDialog({folder: f})} reload={w.reload} nodeName={nodeName} />
    })),
    ...((mail.data?.accounts || []) as any[]).map((a): Source => {
      let good = a.status.state === 'watching';
      return {key: `m${a.id}`, icon: 'mail', title: a.title || a.user, meta: `Email${a.status.taken ? `, ${plural(a.status.taken, 'message')} taken in` : ''}${a.status.error ? `, ${a.status.error}` : ''}`,
        tone: !a.enabled ? 'off' : good ? 'good' : a.status.state === 'starting' ? 'wait' : 'bad', state: !a.enabled ? 'Off' : good ? 'On' : a.status.state === 'starting' ? 'Starting' : 'Needs a look',
        card: () => (
          <>
            <CardHead type="Email account" title={a.title || a.user} meta={a.user}>
              <Act main icon="mail" href="/inbox">See what came in</Act>
              <Act icon="settings" href="/capture/email">Change</Act>
            </CardHead>
            {a.status.error && <p className="fu-capnote" data-bad>{a.status.error}</p>}
            <Facts rows={[['Mailbox', [a.mailbox, ...(a.folders || [])].join(', ')], ['Last checked', a.status.checked ? ago(a.status.checked) : 'Not yet'], ['Last message', a.status.last_taken ? ago(a.status.last_taken) : ''],
              ['Taken in', a.filter === 'all' ? 'Every message' : 'What concerns you or people you know'], ['Left alone', a.status.skipped ? plural(a.status.skipped, 'message') : ''], ['In your mail app', a.mark_seen ? 'Marked as read' : 'Left unread']]} />
          </>
        )};
    }),
    ...(feeds.data?.feeds || []).map((f): Source => ({
      key: `r${f.id}`, icon: 'share', title: f.title, meta: `Followed${f.taken ? `, ${plural(f.taken, 'item')} taken in` : ''}${f.error ? `, ${f.error}` : ''}`,
      tone: !f.on ? 'off' : f.error ? 'bad' : f.checked ? 'good' : 'wait', state: !f.on ? 'Off' : f.error ? 'Needs a look' : f.checked ? 'On' : 'Starting',
      card: () => <FeedCard f={f} reload={feeds.reload} />
    })),
    ...((phones.data?.phones || []) as any[]).map((p): Source => ({
      key: `p${p.id}`, icon: 'phone', title: p.name, meta: 'Phone, with the Fusion app', tone: 'good', state: 'On',
      card: () => (
        <>
          <CardHead type="Phone" title={p.name} meta="Paired with Fusion"><Act main icon="settings" href="/capture/phone">Change</Act></CardHead>
          <Facts rows={[['Paired', p.added ? date(p.added) : ''], ['Last used', p.seen ? ago(p.seen) : 'Not yet'], ['Clipboard', p.clips ? 'Shared' : 'Not shared']]} />
        </>
      )
    }))
  ];
  if (clips.data) {
    let s = clips.data.settings;
    sources.push({key: 'clips', icon: 'clipboard', title: 'Clipboard', meta: s.on ? `What you copy, kept ${s.days ? plural(s.days, 'day') : 'for good'}` : 'What you copy', tone: clips.data.paused ? 'wait' : s.on ? 'good' : 'off', state: clips.data.paused ? 'Paused' : s.on ? 'On' : 'Off',
      card: () => (
        <>
          <CardHead type="Clipboard" title="What you copy" meta={clips.data.paused ? pausedUntil(s.until) : s.on ? `${plural(clips.data.size.clips, 'thing')} kept, ${size(clips.data.size.bytes)}` : 'Off: nothing you copy is kept'}>
            {s.on ? <Act main icon="clipboard" href="/clipboard">See them</Act> : <Act main icon="play" onPress={() => put('/api/clips/settings', {on: true}).then(clips.reload, oops)}>Turn on</Act>}
            {s.on && (clips.data.paused
              ? <Act icon="play" onPress={() => resumeClips().then(clips.reload, oops)}>Resume</Act>
              : <Act icon="pause" onPress={() => pauseClips(60).then(clips.reload, oops)}>Pause for an hour</Act>)}
            {s.on ? <Act icon="close" onPress={() => put('/api/clips/settings', {on: false}).then(clips.reload, oops)}>Turn off</Act> : <Act icon="settings" href="/clipboard">Settings</Act>}
          </CardHead>
          <Facts rows={[['Kept for', s.days ? plural(s.days, 'day') : 'Always'], ['Pictures', s.pictures ? 'Kept too' : 'Not kept'], ['Passwords', s.skip_secrets ? 'Left out' : 'Kept'], ['Never from', s.forbidden.map((a: any) => a.name).join(', ')]]} />
        </>
      )});
  }
  if (screen.data) {
    let c = screen.data;
    let on = c.settings.on;
    let state = c.status.state;
    sources.push({key: 'screen', icon: 'screen', title: 'Your screen', meta: on ? `Recorded in pieces of ${plural(c.settings.segment_min, 'minute')}` : 'Record what you do, to teach or to look back',
      tone: !on ? 'off' : state === 'failed' ? 'bad' : state === 'recording' ? 'good' : 'wait', state: !on ? 'Off' : state === 'failed' ? 'Needs a look' : state === 'recording' ? 'Recording' : 'Paused',
      card: () => (
        <>
          <CardHead type="Screen recording" title="Your screen" meta={on ? plural(c.files, 'file') : 'Off'}><Act main icon="screen" href="/capture/screen">{on ? 'Open' : 'Set up'}</Act></CardHead>
          {c.status.error && <p className="fu-capnote" data-bad>{c.status.error}</p>}
          <Facts rows={[['Kept for', c.settings.keep_days ? plural(c.settings.keep_days, 'day') : 'Always'], ['Microphone', c.settings.audio ? 'Recorded too' : 'Not recorded'], ['Never', c.settings.exclude_apps.join(', ')], ['Folder', <span className="fu-cappath">{c.folder}</span>]]} />
        </>
      )});
  }
  let picked = usePicked(sources, s => s.key);
  let working = adding.length + lanes.length + (running && !lanes.length ? 1 : 0) + (fetch ? 1 : 0) + (status?.settling || 0) + (status?.queued || 0);
  let drop = (e: React.DragEvent) => {
    e.preventDefault();
    depth.current = 0;
    setOver(false);
    if (e.dataTransfer.files.length) {
      filesOf(e.dataTransfer).then(f => addFiles(f)).catch(oops);
    } else {
      let link = e.dataTransfer.getData('text/uri-list');
      if (link) {
        addLink(link).catch(oops);
      }
    }
  };
  let c = picked.current;
  return (
    <div className="fu-capture" data-over={over || undefined} onDrop={drop} onDragOver={e => e.preventDefault()}
      onDragEnter={() => setOver(++depth.current > 0)} onDragLeave={() => setOver(--depth.current > 0)}>
      <PlacePage title="Bring things in" about={c?.title} onClose={picked.clear} details={c?.card()}>
        <div className="fu-captiles">
          <Tile main icon="mic" title={rec.state === 'off' ? 'Record' : 'Recording'} note={rec.state === 'off' ? 'Talk or a meeting' : 'Stop it from the bar below'} onPress={() => void record()} />
          <Tile icon="screen" title="Screen" note="You, showing how" onPress={() => navigate('/capture/screen')} />
          <Tile icon="video" title="Cameras and screens" note="Several at once" onPress={() => navigate('/capture/record')} />
          <Tile icon="add" title="Add files" note="Or drop them here" onPress={() => pickFiles()} />
          <Tile icon="share" title="Paste a link" note="A web page" onPress={() => setDialog('link')} />
        </div>
        {working > 0 && (
          <section className="fu-placelist" aria-label="Working on now">
            <div className="fu-placelisthead"><h2>Working on now</h2>
              {!paused && (running || status?.queued > 0) && <button type="button" className="fu-link" onClick={() => act('finish', 'here')}>Pause</button>}
              {paused && <button type="button" className="fu-link" onClick={() => act('resume', 'here')}>Carry on</button>}
              <a className="fu-link" href="/watch" onClick={e => go(e, '/watch')}>Everything waiting</a></div>
            <ul>
              {adding.map(a => (a.state === 'failed' ? (
                <li className="fu-capwork" key={a.id}><div><b>{a.name}</b><span data-bad>{a.error}</span><button type="button" className="fu-link" onClick={() => again(a.id)}>Try again</button><button type="button" className="fu-link" onClick={() => forget(a.id)}>Leave it</button></div></li>
              ) : <Bar key={a.id} title={a.name} note={a.state === 'waiting' ? 'Next' : a.sent >= a.size ? 'Checking it' : `Adding, ${size(a.sent)} of ${size(a.size)}`} value={a.state === 'waiting' ? 0 : a.sent >= a.size ? null : a.sent / a.size} />))}
              {fetch && <Bar title={nameOf(fetch.file)} note="Fetching it" value={fetch.size ? (fetch.bytes || 0) / fetch.size : null} />}
              {lanes.map((l, i) => <Bar key={`l${i}`} title={nameOf(l.file)} note={[l.stage, left != null ? `about ${duration(left)} left in all` : ''].filter(Boolean).join(', ')} value={l.pct != null ? l.pct / 100 : null} />)}
              {running && !lanes.length && <Bar title={plural(running.files, 'file')} note="Starting" value={null} />}
              {(status?.settling_files || []).slice(0, 3).map((s: any) => <Bar key={s.file} title={nameOf(s.file)} note={`Still changing, taken in ${duration(s.left)} after it stops`} value={0} />)}
              {!!status?.queued && <li className="fu-capwork"><div><b>{plural(status.queued, 'file')} waiting</b><span>{paused ? 'Paused' : 'Read one after the other'}</span></div></li>}
            </ul>
          </section>
        )}
        {w.error && <ErrorNote error={w.error} onRetry={w.reload} />}
        <List title="Comes in by itself" actions={<button type="button" className="fu-link" onClick={() => setDialog({})}>Add a folder</button>}>
          {sources.map(s => <Row key={s.key} icon={s.icon} title={s.title} meta={s.meta} current={picked.is(s)} onPick={() => picked.pick(s)} end={<State tone={s.tone}>{s.state}</State>} />)}
        </List>
        <div className="fu-capmore">
          <Act icon="mail" href="/capture/email">Add an email account</Act>
          <Act icon="share" onPress={() => setDialog('follow')}>Follow a website or podcast</Act>
          <Act icon="phone" href="/capture/phone">Add a phone</Act>
          <Act href="/capture/google-photos">Bring photos from Google</Act>
          <Act href="/capture/photos">Bring photos from Apple</Act>
          <Act href="/capture/notes">Bring notes from other apps</Act>
        </div>
      </PlacePage>
      <DialogContainer onDismiss={() => setDialog(null)}>
        {dialog === 'link' ? <LinkDialog /> : dialog === 'follow' ? <FollowDialog onDone={feeds.reload} /> : dialog && typeof dialog === 'object' ? (
          <FolderDialog folder={dialog.folder} nodes={nodes} me={me} defaultKnown={!!(st.watch_only_known_voices || st.only_known_voices)} defaultPoll={Number(st.remote_poll_minutes || 5)} onDone={() => {
            w.reload();
            countsChanged();
          }} />
        ) : null}
      </DialogContainer>
    </div>
  );
}

const PARTS: Record<string, {title: string; about: string; body: () => ReactNode}> = {
  screen: {title: 'Your screen', about: 'Record what you do on this computer, to look back at or to teach a model how it’s done. Nothing is recorded until you start it.', body: () => <CaptureSettings />},
  email: {title: 'Email accounts', about: 'Your mail, to read and write in Email. What matters goes to your library too, with its attachments and the people it’s about.', body: () => <MailSettings />},
  phone: {title: 'Phone', about: 'Pair your iPhone or iPad with a code: search your library, and use your words and snippets in any app.', body: () => <PhoneSettings />}
};

/** /capture/screen, /capture/email, /capture/phone, /capture/photos, /capture/google-photos and /capture/notes: one source and its settings. */
export function CapturePart({part}: {part: string}) {
  if (part === 'photos' || part === 'google-photos') {
    return <PhotosFrom key={part} whose={part === 'photos' ? 'apple' : 'google'} />;
  }
  if (part === 'notes') {
    return <BringNotes />;
  }
  let p = PARTS[part];
  return p ? <Page><PageHeader title={p.title} description={p.about} /><Section attn="high">{p.body()}</Section></Page> : null;
}
