// Settings › Storage › Drives and cloud stores: rclone and its remotes (Google Drive, S3, SFTP, SMB, WebDAV... set up here, the backend's own
// questions answered as they come, OAuth sign-ins included), secure stores (encrypted, chunked, over any
// remote), and the caches that keep recently used recordings near.
import {useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Content} from '@react-spectrum/s2/Content';
import {Dialog, DialogContainer} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {InlineAlert} from '@react-spectrum/s2/InlineAlert';
import {Link} from '@react-spectrum/s2/Link';
import {Meter} from '@react-spectrum/s2/Meter';
import {NumberField} from '@react-spectrum/s2/NumberField';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {StatusLight} from '@react-spectrum/s2/StatusLight';
import {Switch} from '@react-spectrum/s2/Switch';
import {Text} from '@react-spectrum/s2/Text';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import Add from '@react-spectrum/s2/icons/Add';
import Delete from '@react-spectrum/s2/icons/Delete';
import Edit from '@react-spectrum/s2/icons/Edit';
import Lock from '@react-spectrum/s2/icons/Lock';
import {del, get, post, put, useApi} from '../api';
import {navigate} from '../router';
import {RemoteSetup} from '../storage/RemoteSetup';
import {ago, dateTime, size} from '../format';
import {useJob} from '../jobs';
import {JobProgress} from '../components/bits';
import {Explorer} from '../components/Explorer';
import {ErrorNote, Loading, Page, PageHeader, Section} from '../components/Page';
import {downloadText} from '../download';
import {BackToStorage} from '../storage/bits';

interface Remote {name: string; type: string; options: Record<string, any>; store: boolean; part_of: string | null}
interface Overview {
  rclone: {path: string; version: string; config: string; yours: {path: string; remotes: string[]} | null};
  remotes: Remote[];
  nodes?: number;
  usage: {mirror: {dir: string; bytes: number; limit_gb: number; days: number}; vfs: {dir: string; bytes: number; limit_gb: number; hours: number}};
  settings: Record<string, any>;
}

export default function StoragePlacesPage() {
  let res = useApi<Overview>('/api/storage');
  let install = useJob(() => res.reload());
  let [setup, setSetup] = useState<{edit?: string} | null>(null);
  let [storeOpen, setStoreOpen] = useState(false);
  let o = res.data;
  if (res.error) {
    return <Page><ErrorNote error={res.error} onRetry={res.reload} /></Page>;
  }
  if (!o) {
    return <Loading />;
  }
  let share = async (name: string, replace = false, only?: string[]) => {
    try {
      let got = await post<{nodes: {id: string; name: string; results?: Record<string, string>; error?: string}[]}>(
        `/api/storage/remotes/${encodeURIComponent(name)}/share`, {replace, nodes: only});
      let ok = got.nodes.filter(n => n.results && !Object.values(n.results).includes('different'));
      let clash = got.nodes.filter(n => n.results && Object.values(n.results).includes('different'));
      let bad = got.nodes.filter(n => n.error);
      let parts = [ok.length ? `set up on ${ok.map(n => n.name).join(', ')}` : '',
        clash.length ? `${clash.map(n => n.name).join(', ')} ${clash.length === 1 ? 'has' : 'have'} another remote of that name (kept)` : '',
        bad.length ? `${bad.map(n => `${n.name}: ${n.error}`).join('; ')}` : ''].filter(Boolean);
      let say = `${name}: ${parts.join('; ')}`;
      if (clash.length) {
        ToastQueue.info(say, {actionLabel: 'Replace theirs', onAction: () => share(name, true, clash.map(n => n.id)), shouldCloseOnAction: true});
      } else if (bad.length) {
        ToastQueue.negative(say);
      } else {
        ToastQueue.positive(say, {timeout: 5000});
      }
    } catch (e: any) {
      ToastQueue.negative(e.message);
    }
  };
  let test = async (name: string) => {
    let r = await post(`/api/storage/remotes/${encodeURIComponent(name)}/test?room=1`);
    let room = r.about?.free != null ? `, ${size(r.about.free)} free${r.about.total ? ` of ${size(r.about.total)}` : ''}` : '';
    r.ok ? ToastQueue.positive(`${name} answers (${r.entries} items at the top${room}, ${r.seconds}s)`, {timeout: 5000}) : ToastQueue.negative(`${name}: ${r.error}`);
  };
  return (
    <Page>
      <BackToStorage />
      <PageHeader title="Drives and cloud stores" description="Where recordings and files can live besides this computer, through rclone: watch a folder on any remote, keep an encrypted store, and move older files there to free room here."
        actions={<>
          <Button variant="secondary" isDisabled={!o.rclone.path} onPress={() => setStoreOpen(true)}><Lock /><Text>New secure store</Text></Button>
          <Button variant="accent" isDisabled={!o.rclone.path} onPress={() => setSetup({})}><Add /><Text>Add a remote</Text></Button>
        </>} />
      <Section title="rclone">
        {o.rclone.path ? (
          <div className={style({display: 'flex', flexDirection: 'column', gap: 4, font: 'body-sm'})}>
            <StatusLight variant="positive">{o.rclone.version || 'rclone'}</StatusLight>
            <span className={style({color: 'neutral-subdued'})}>{o.rclone.path} · config {o.rclone.config}</span>
            {o.rclone.yours && (
              <div className={style({display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap'})}>
                <span>{`Your own rclone config (${o.rclone.yours.path}) has ${o.rclone.yours.remotes.length === 1 ? 'a remote' : `${o.rclone.yours.remotes.length} remotes`}: ${o.rclone.yours.remotes.join(', ')}.`}</span>
                <ActionButton size="S" onPress={async () => {
                  try {
                    await post('/api/settings', {rclone_config: o.rclone.yours!.path});
                    ToastQueue.positive('Fusion uses your rclone config now: its remotes, caches and settings', {timeout: 4000});
                    res.reload();
                  } catch (e: any) {
                    ToastQueue.negative(e.message);
                  }
                }}><Text>Use it</Text></ActionButton>
              </div>
            )}
          </div>
        ) : (
          <InlineAlert variant="notice">
            <Heading>rclone isn't installed</Heading>
            <Content>
              <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
                <span>Fusion can fetch the official build (checked against its published checksums), or install it yourself (brew install rclone) and set its path in Settings.</span>
                <div><Button variant="accent" size="S" isPending={install.running} onPress={() => install.start(() => post('/api/storage/rclone/install'))}>Install rclone</Button></div>
              </div>
            </Content>
          </InlineAlert>
        )}
        <JobProgress job={install} title="Installing rclone" onCancel={install.cancel} />
      </Section>
      <Section title="Remotes" attn="high" description="Use one as remote:path wherever a folder goes: watch a folder on it, and new recordings there are fetched and transcribed as they arrive.">
        <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
          {o.remotes.map(r => (
            <div key={r.name} className={style({display: 'flex', alignItems: 'center', gap: 12, padding: 12, borderRadius: 'lg', backgroundColor: 'layer-1', flexWrap: 'wrap'})}>
              <span className={style({font: 'title', minWidth: 160})}>{r.name}</span>
              <span className={style({font: 'ui-sm', color: 'neutral-subdued', flexGrow: 1})}>
                {r.store ? 'secure store (encrypted)' : r.part_of ? `chunks of ${r.part_of}` : r.type}
                {Object.entries(r.options).filter(([k]) => ['remote', 'scope', 'host', 'url', 'bucket', 'region', 'provider', 'chunk_size'].includes(k)).map(([k, v]) => ` · ${k} ${v}`).join('')}
              </span>
              <ActionButton size="S" onPress={() => test(r.name)}><Text>Test</Text></ActionButton>
              {!r.part_of && <ActionButton size="S" onPress={() => navigate(`/watch?watch=${encodeURIComponent(r.name)}`)}><Text>Watch a folder on it</Text></ActionButton>}
              {!!o.nodes && !r.part_of && r.type !== 'local' && <ActionButton size="S" onPress={() => share(r.name)}><Text>Share with nodes</Text></ActionButton>}
              {!r.store && !r.part_of && <ActionButton size="S" isQuiet aria-label={`Change ${r.name}`} onPress={() => setSetup({edit: r.name})}><Edit /></ActionButton>}
              {r.store && <ActionButton size="S" onPress={async () => {
                try {
                  showKeys(await get(`/api/storage/stores/${encodeURIComponent(r.name)}/keys`));
                } catch (e: any) {
                  ToastQueue.negative(e.message);
                }
              }}><Text>Save its keys</Text></ActionButton>}
              <ActionButton size="S" isQuiet aria-label={`Remove ${r.name}`} onPress={async () => {
                try {
                  await del(`/api/storage/remotes/${encodeURIComponent(r.name)}`);
                  res.reload();
                } catch (e: any) {
                  ToastQueue.negative(e.message);
                }
              }}><Delete /></ActionButton>
            </div>
          ))}
          {!o.remotes.length && <span className={style({font: 'body-sm', color: 'neutral-subdued'})}>None yet.</span>}
        </div>
      </Section>
      <DefaultStore o={o} onChanged={res.reload} />
      <Snapshots o={o} onChanged={res.reload} />
      {!!o.remotes.length && (
        <Section title="Explore" description="The default store first, or any remote: download a file, upload files into a folder (or drop them on the list), copy files and folders to another place.">
          <Explorer remotes={o.remotes.filter(r => !r.part_of).map(r => r.name)} start={String(o.settings.archive_store || '')} />
        </Section>
      )}
      <LocalStorage />
      <Caches o={o} onChanged={res.reload} />
      <DialogContainer onDismiss={() => setSetup(null)}>
        {setup && <SetupDialog edit={setup.edit} onDone={() => res.reload()} />}
      </DialogContainer>
      <DialogContainer onDismiss={() => setStoreOpen(false)}>
        {storeOpen && <NewStore remotes={o.remotes} onDone={() => res.reload()} />}
      </DialogContainer>
    </Page>
  );
}

function showKeys(k: {name: string; password: string; salt: string; base: string}) {
  let text = `fusion secure store ${k.name}\nbase: ${k.base}\npassword: ${k.password}\nsalt (password2): ${k.salt}\n`;
  downloadText(text, `${k.name}-keys.txt`).then(() => ToastQueue.info(`${k.name}-keys.txt holds the keys: keep it somewhere safe`, {timeout: 6000}));
}

function DefaultStore({o, onChanged}: {o: Overview; onChanged: () => void}) {
  let st = useApi<any>('/api/storage/copies');
  let current = String(o.settings.archive_store || '');
  let i = current.indexOf(':');
  let [remote, setRemote] = useState(i > 0 ? current.slice(0, i) : '');
  let [folder, setFolder] = useState(i > 0 ? current.slice(i + 1) : 'fusion');
  let [layout, setLayout] = useState(String(o.settings.archive_layout || '{year}/{month}/{name}'));
  let [outputs, setOutputs] = useState(o.settings.archive_outputs !== false);
  let copy = useJob(() => {
    st.reload();
    onChanged();
  });
  // a store that locks what goes in it: a secure store, or a crypt remote of the person's own
  let locked = (place: string) => o.remotes.some(r => r.name === place.split(':')[0] && (r.store || r.type === 'crypt'));
  let [lock, setLock] = useState(!current); // (a store in use moves only when asked)
  let [saving, setSaving] = useState(false);
  let save = async (off = false) => {
    setSaving(true);
    try {
      let place = off ? '' : `${remote}:${folder.replace(/^\/+/, '')}`;
      if (place && lock && !locked(place) && st.data?.key) {
        place = (await post<any>('/api/storage/stores/lock', {place})).store;
        setRemote(place.slice(0, -1));
        setFolder('');
      }
      await post('/api/settings', {archive_store: place, archive_layout: layout, archive_outputs: outputs});
      ToastQueue.positive(off ? 'No default store' : 'Saved: copying starts in a moment', {timeout: 3000});
      onChanged();
      st.reload();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    } finally {
      setSaving(false);
    }
  };
  let s = st.data;
  let left = ((s?.elsewhere || []) as {store: string; copies: number}[]).filter(e => !locked(e.store));
  return (
    <Section title="Default store" description="Every transcribed recording is copied there with its transcripts, and every picture, video, sound and document of its own. Originals are never moved or changed. Each copy carries Fusion's metadata (ids, where it came from, tags, people, homes, the original's checksum) inside it, or beside it as a .xmp file. The app, and other nodes, play a recording from there when its original can't be reached.">
      <div className={style({display: 'flex', gap: 12, alignItems: 'end', flexWrap: 'wrap'})}>
        <Picker label="Remote" value={remote || null} onChange={k => setRemote(String(k))} placeholder={o.remotes.length ? 'Choose one' : 'Add a remote first'}
          isDisabled={!o.remotes.length} styles={style({width: 220})}>
          {o.remotes.filter(r => !r.part_of).map(r => <PickerItem key={r.name} id={r.name}>{r.store ? `${r.name} (secure store)` : `${r.name} (${r.type})`}</PickerItem>)}
        </Picker>
        <TextField label="Folder in it" value={folder} onChange={setFolder} styles={style({width: 200})} />
        <TextField label="Where each recording goes" value={layout} onChange={setLayout} styles={style({width: 260})}
          description="{year} {month} {day} {name} {stem} {ext} {folder}" />
        <Switch isSelected={outputs} onChange={setOutputs}>Copy transcripts too</Switch>
        {!!remote && !locked(remote) && <Switch isSelected={lock && !!s?.key} isDisabled={!s?.key} onChange={setLock}>Lock what goes there</Switch>}
      </div>
      {!!remote && !locked(remote) && s && (
        <span className={style({font: 'body-sm', color: 'gray-700'})}>
          {s.key ? 'Locked, only Fusion shows what is there: names and contents. Your recovery key opens it on a new computer.'
            : <>To lock what goes there, <Link href="/system/backups">set up backups</Link> first: that makes the key.</>}
        </span>
      )}
      {current && !locked(current) && <StatusLight variant="notice" size="S">{`Anyone who can open ${current} can read your copies. Turn on Lock what goes there and press Save: every copy is sent again, locked.`}</StatusLight>}
      {left.map(e => (
        <StatusLight key={e.store} variant="notice" size="S">{`${e.copies} readable ${e.copies === 1 ? 'copy is' : 'copies are'} still in ${e.store}, from when it was the default store. Fusion deletes nothing there.`}</StatusLight>
      ))}
      <div className={style({display: 'flex', gap: 8, flexWrap: 'wrap', alignItems: 'center'})}>
        <Button variant="accent" isDisabled={!remote} isPending={saving} onPress={() => save()}>Save</Button>
        {current && <Button variant="secondary" onPress={() => save(true)}>Stop copying</Button>}
        {current && <Button variant="secondary" isDisabled={copy.running} onPress={async () => {
          try {
            let r = await post<any>('/api/storage/copies/run');
            copy.follow(r.job);
          } catch (e: any) {
            ToastQueue.negative(e.message);
          }
        }}>Copy what's missing now</Button>}
        {s && current && (
          <StatusLight variant={s.failing ? 'notice' : s.copied >= s.transcribed ? 'positive' : 'informative'} size="S">
            {`${s.copied} of ${s.transcribed} transcribed recordings copied to ${s.store}${s.failing ? `, ${s.failing} failing` : ''}${s.running ? ' (copying)' : ''}`}
          </StatusLight>
        )}
      </div>
      {s && current && s.metadata_inside !== undefined && (
        <span className={style({font: 'body-sm', color: 'gray-700'})}>
          {`${s.other_copied} other files copied${s.other_failing ? `, ${s.other_failing} failing` : ''}. Fusion's metadata: inside ${s.metadata_inside}, beside ${s.metadata_beside}${s.metadata_missing ? `, missing on ${s.metadata_missing} (see the log)` : ''}.`}
        </span>
      )}
      {!!s?.errors?.length && (
        <div className={style({display: 'flex', flexDirection: 'column', gap: 2, font: 'body-sm', color: 'negative'})}>
          {s.errors.slice(0, 3).map((e: any, k: number) => <span key={k} className={style({overflowWrap: 'anywhere'})}>{e.name}: {e.error}</span>)}
        </div>
      )}
      <JobProgress job={copy} title="Copying to the default store" />
    </Section>
  );
}

// "20261127T101500Z.json" -> epoch seconds (the snapshot's own name says when it was taken, in UTC)
function snapTime(name: string): number | null {
  let m = /^(\d{4})(\d{2})(\d{2})T(\d{2})(\d{2})(\d{2})Z/.exec(name);
  return m ? Date.UTC(+m[1], +m[2] - 1, +m[3], +m[4], +m[5], +m[6]) / 1000 : null;
}

function Snapshots({o, onChanged}: {o: Overview; onChanged: () => void}) {
  let st = useApi<any>('/api/storage/snapshots');
  let [every, setEvery] = useState(Number(o.settings.snapshot_minutes ?? 60));
  let [keep, setKeep] = useState(Number(o.settings.snapshot_keep ?? 14));
  let take = useJob(() => st.reload());
  let s = st.data;
  let save = async () => {
    try {
      await post('/api/settings', {snapshot_minutes: every, snapshot_keep: keep});
      ToastQueue.positive(every > 0 ? `Saved: a snapshot every ${every} minutes when something changed` : 'Saved: no snapshots', {timeout: 3000});
      onChanged();
      st.reload();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    }
  };
  let last = s?.last;
  return (
    <Section title="Catalogue snapshots" description="The catalogue (transcripts, voices, notes) and its indexes (search, what recordings sound like, the collections' passages) are kept in the store too, so another machine, or this one after a disk dies, starts from where you are. Only what changed since the last snapshot is sent. If a snapshot takes long, Fusion takes them less often, and none while your backups keep the catalogue in a remote.">
      {!s ? <Loading /> : !s.place ? (
        <span className={style({font: 'body-sm', color: 'neutral-subdued'})}>Choose a default store above: snapshots go to a .pytts folder in it.</span>
      ) : (
        <>
          <div className={style({display: 'flex', flexDirection: 'column', gap: 4, font: 'body-sm'})}>
            {s.error ? (
              <StatusLight variant="negative" size="S">{`The last snapshot failed ${ago(s.error.at)}: ${s.error.error}`}</StatusLight>
            ) : last ? (
              <StatusLight variant="positive" size="S">
                {`Last snapshot ${ago(last.at)}: ${size(last.bytes)}, ${size(last.sent)} of it new${last.sonic ? '' : ' (search index rebuilt after a restore)'}${s.taking ? ' (taking one now)' : ''}`}
              </StatusLight>
            ) : (
              <StatusLight variant="notice" size="S">{s.taking ? 'Taking the first snapshot' : 'No snapshot yet'}</StatusLight>
            )}
            {s.locked ? (
              <span>Snapshots are locked before they leave this computer. The recovery key opens them.</span>
            ) : (
              <>
                <StatusLight variant="notice" size="S">Anyone who can open this store can read your snapshots</StatusLight>
                <span>To lock them, <Link href="/system/backups">set up backups</Link>: that makes the key.</span>
              </>
            )}
            <span className={style({color: 'neutral-subdued', overflowWrap: 'anywhere'})}>{s.folder}</span>
          </div>
          <div className={style({display: 'flex', gap: 12, alignItems: 'end', flexWrap: 'wrap'})}>
            <NumberField label="Every (minutes, 0: off)" value={every} onChange={setEvery} minValue={0} step={15} styles={style({width: 180})} />
            <NumberField label="Keep the newest" value={keep} onChange={setKeep} minValue={1} maxValue={1000} step={1} styles={style({width: 160})} />
            <Button variant="accent" onPress={save}>Save</Button>
            <Button variant="secondary" isDisabled={take.running || s.taking} onPress={async () => {
              try {
                let r = await post<any>('/api/storage/snapshots/now');
                take.follow(r.job);
              } catch (e: any) {
                ToastQueue.negative(e.message);
              }
            }}>Take one now</Button>
          </div>
          <JobProgress job={take} title="Taking a snapshot" />
          {!!s.list?.length && (
            <div className={style({display: 'flex', flexDirection: 'column', gap: 2, font: 'body-sm'})}>
              {s.list.slice(0, 6).map((r: any) => (
                <span key={r.name} className={style({color: 'neutral-subdued'})}>{`${dateTime(snapTime(r.name))}${r.locked ? ', locked' : ''}`}</span>
              ))}
              {s.list.length > 6 && <span className={style({color: 'neutral-subdued'})}>{`and ${s.list.length - 6} older`}</span>}
            </div>
          )}
          {s.list_error && <span className={style({font: 'body-sm', color: 'negative'})}>{s.list_error}</span>}
          <span className={style({font: 'body-sm', color: 'neutral-subdued'})}>
            To start another machine from the newest one: <code>fusion store restore</code> there (with this store's remote set up). <code>fusion store snapshots --all</code> lists every machine's.
          </span>
        </>
      )}
    </Section>
  );
}

interface LocalPart {name: string; label: string; dir: string; bytes: number; how: 'cache' | 'offload' | 'kept'}
interface Local {local_gb: number; offload: boolean; pinned: string[]; limit: number | null; used: number; full: boolean; store: string | null; parts: LocalPart[]}

const HOW: Record<LocalPart['how'], string> = {
  cache: 'dropped when room is needed, fetched again',
  offload: 'moved to the default store when room is needed, fetched back when opened',
  kept: 'kept here',
};

// The local storage limit: the most room Fusion's own files take here (the databases, indexes and models aside).
function LocalStorage() {
  let res = useApi<Local>('/api/storage/local');
  let [gb, setGb] = useState<number | null>(null);
  let [busy, setBusy] = useState(false);
  let l = res.data;
  if (res.error) {
    return <Section title="Local storage"><ErrorNote error={res.error} onRetry={res.reload} /></Section>;
  }
  if (!l) {
    return null;
  }
  let value = gb ?? l.local_gb;
  let save = async (patch: Partial<Local>) => {
    try {
      await put('/api/storage/local', patch);
      ToastQueue.positive('Saved', {timeout: 2000});
      setGb(null);
      res.reload();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    }
  };
  let pct = l.limit ? Math.min(100, (l.used / l.limit) * 100) : 0;
  return (
    <Section title="Local storage" description="The most room Fusion's own files may take on this computer: the mirror, derived and made files, datasets, fine-tuning and the node inbox. The catalogue and other databases, the search indexes and the models don't count: What Fusion uses, above, has a limit on everything. At the limit Fusion makes room as below; when it can't, transcription and new files stop with a message saying why.">
      <div className={style({display: 'flex', flexDirection: 'column', gap: 12, maxWidth: 640})}>
        {l.limit
          ? <Meter label="Used" value={pct} variant={l.full ? 'negative' : pct > 90 ? 'notice' : 'informative'} valueLabel={`${size(l.used)} of ${size(l.limit)}`} styles={style({width: 'full'})} />
          : <span className={style({font: 'body'})}>{`${size(l.used)} used. No limit set.`}</span>}
        {l.full && <InlineAlert variant="negative"><Heading>Local storage is full</Heading><Content>{l.store ? 'Fusion moves older derived and made files to the default store; what is left is kept here. Raise the limit to take in more.' : 'Transcription and new files have stopped. Raise the limit, or set a default store above so older files can move there.'}</Content></InlineAlert>}
        <form onSubmit={e => { e.preventDefault(); save({local_gb: value}); }} className={style({display: 'flex', gap: 8, alignItems: 'end'})}>
          <NumberField label="Limit (GB, 0 for none)" value={value} onChange={v => setGb(Number.isFinite(v) ? v : 0)} minValue={0} step={1} autoFocus={!l.limit} />
          <Button type="submit" variant="accent">Save</Button>
          <Button variant="secondary" isPending={busy} isDisabled={!l.limit} onPress={async () => {
            setBusy(true);
            try {
              let r = await post('/api/storage/local/free');
              ToastQueue.info(r.freed ? `Freed ${size(r.freed)} (${r.dropped} dropped, ${r.offloaded} moved to the store)` : 'Already within the limit', {timeout: 4000});
            } catch (e: any) {
              ToastQueue.negative(e.message);
            } finally {
              setBusy(false);
              res.reload();
            }
          }}>Make room now</Button>
        </form>
        <Switch isSelected={l.offload} onChange={v => save({offload: v})} isDisabled={!l.store && !l.offload}>
          {l.store ? `Move older files (derived, made, dataset exports, fine-tuned models, transcribed recordings from other nodes) to ${l.store} when room is needed` : 'Move older files to the default store when room is needed (set a default store above first)'}
        </Switch>
        <div className={style({display: 'flex', flexDirection: 'column', gap: 4, font: 'body-sm'})}>
          {l.parts.filter(p => p.bytes > 0).map(p => (
            <span key={p.name}>{`${p.label}: ${size(p.bytes)}, ${HOW[p.how]}`}</span>
          ))}
        </div>
        <LocalItems onChanged={res.reload} />
        {l.store && <Leftovers store={l.store} />}
      </div>
    </Section>
  );
}

interface LeftoverCopies {store: string | null; files: number; bytes: number; parts: {name: string; files: number; bytes: number}[]; items: {part: string; path: string; bytes: number}[]; unknown: number; unknown_bytes: number}

let copies = (n: number) => `${n} ${n === 1 ? 'copy' : 'copies'}`;

// Copies in the default store of files that were deleted here since: looked for when asked, deleted only when asked.
function Leftovers({store}: {store: string}) {
  let [found, setFound] = useState<LeftoverCopies | null>(null);
  let [busy, setBusy] = useState(false);
  let [asking, setAsking] = useState(false);
  let run = async (work: () => Promise<void>) => {
    setBusy(true);
    try {
      await work();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    } finally {
      setBusy(false);
    }
  };
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 8, alignItems: 'start'})}>
      <Text styles={style({font: 'title-sm'})}>Leftover copies</Text>
      <span className={style({font: 'body-sm'})}>{`When you delete something Fusion had moved to ${store}, its copy stays there. Fusion can find those copies and delete them.`}</span>
      {found && (
        <div role="status" className={style({display: 'flex', flexDirection: 'column', gap: 4, font: 'body-sm'})}>
          <span>{found.files ? `${copies(found.files)} of deleted files, ${size(found.bytes)}: ${found.parts.map(p => `${PART_NAMES[p.name] ?? p.name} ${p.files}`).join(', ')}` : 'No leftover copies.'}</span>
          {found.unknown > 0 && <span className={style({color: 'neutral-subdued'})}>{`${copies(found.unknown)} (${size(found.unknown_bytes)}) can't be matched to this computer. Another computer may use them, so Fusion leaves them alone.`}</span>}
        </div>
      )}
      <ButtonGroup>
        <Button variant="secondary" size="S" isPending={busy && !asking} onPress={() => run(async () => setFound(await get<LeftoverCopies>('/api/storage/local/leftovers')))}>Find leftover copies</Button>
        {!!found?.files && <Button variant="negative" size="S" isDisabled={busy} onPress={() => setAsking(true)}>{`Delete ${copies(found.files)}`}</Button>}
      </ButtonGroup>
      <DialogContainer onDismiss={() => setAsking(false)}>
        {asking && found && (
          <Dialog size="M">
            <Heading slot="title">{`Delete ${copies(found.files)} from ${store}?`}</Heading>
            <Content>
              <p className={style({font: 'body', marginTop: 0})}>{`This frees ${size(found.bytes)} there. Nothing in Fusion uses these files any more. They can't be brought back.`}</p>
              <ul className={style({font: 'body-sm', maxHeight: 240, overflow: 'auto', overflowWrap: 'anywhere', paddingStart: 16, marginY: 0})}>
                {found.items.map(i => <li key={`${i.part}/${i.path}`}>{`${i.part}/${i.path}, ${size(i.bytes)}`}</li>)}
              </ul>
              {found.files > found.items.length && <p className={style({font: 'body-sm'})}>{`and ${found.files - found.items.length} more`}</p>}
            </Content>
            <ButtonGroup>
              <Button variant="secondary" onPress={() => setAsking(false)}>Cancel</Button>
              <Button variant="negative" isPending={busy} onPress={() => run(async () => {
                let r = await del<LeftoverCopies>('/api/storage/local/leftovers');
                ToastQueue.positive(`Deleted ${copies(r.files)}, ${size(r.bytes)} freed`, {timeout: 4000});
                setFound({...r, files: 0, bytes: 0, parts: [], items: []});
                setAsking(false);
              })}>Delete</Button>
            </ButtonGroup>
          </Dialog>
        )}
      </DialogContainer>
    </div>
  );
}

interface LocalItem {id: string; part: string; label: string | null; bytes: number; away: number; used: number; pinned: boolean; in_use: boolean}

const PART_NAMES: Record<string, string> = {derived: 'Derived', made: 'Made', datasets: 'Dataset', tune: 'Fine-tuning', inbox: 'Node inbox'};

// The biggest things that can be pinned: a pinned one stays on this computer (and comes back now if it was moved).
function LocalItems({onChanged}: {onChanged: () => void}) {
  let res = useApi<LocalItem[]>('/api/storage/local/items?limit=30');
  let items = res.data;
  if (!items?.length) {
    return null;
  }
  let toggle = async (it: LocalItem) => {
    try {
      await put('/api/storage/local/pin', {id: it.id, pinned: !it.pinned});
      ToastQueue.positive(it.pinned ? 'Unpinned: it may move to the store when room is needed' : 'Pinned: kept on this computer', {timeout: 3000});
      res.reload();
      onChanged();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    }
  };
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 4})}>
      <Text styles={style({font: 'title-sm'})}>Biggest items</Text>
      {items.map(it => (
        <div key={it.id} className={style({display: 'flex', gap: 8, alignItems: 'center', font: 'body-sm'})}>
          <ActionButton size="S" isQuiet aria-label={it.pinned ? 'Unpin' : 'Pin'} onPress={() => toggle(it)}>
            {it.pinned ? <Lock /> : <Text>Pin</Text>}
          </ActionButton>
          <span className={style({flexGrow: 1, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap'})}>
            {`${PART_NAMES[it.part] ?? it.part}: ${it.label ?? (it.id.length === 64 ? it.id.slice(0, 12) : it.id)}`}
          </span>
          <span className={style({color: 'neutral-subdued'})}>
            {[size(it.bytes), it.away ? `${it.away} file${it.away === 1 ? '' : 's'} in the store` : '', it.in_use ? 'in use' : '', it.used ? `used ${ago(it.used)}` : ''].filter(Boolean).join(' · ')}
          </span>
        </div>
      ))}
    </div>
  );
}

function Caches({o, onChanged}: {o: Overview; onChanged: () => void}) {
  let [s, setS] = useState({...o.settings});
  let save = async () => {
    try {
      await post('/api/settings', {remote_cache_gb: s.remote_cache_gb, remote_cache_days: s.remote_cache_days, vfs_cache_gb: s.vfs_cache_gb, vfs_cache_hours: s.vfs_cache_hours});
      ToastQueue.positive('Saved', {timeout: 2000});
      onChanged();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    }
  };
  let u = o.usage;
  return (
    <Section title="Caches" description="Remote recordings are fetched to transcribe (the mirror) or streamed to play (rclone's VFS cache); both keep what was used recently.">
      <div className={style({display: 'grid', gridTemplateColumns: {default: ['1fr'], lg: ['1fr', '1fr']}, gap: 24, maxWidth: 960})}>
        <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
          <Meter label="Mirror" value={Math.min(100, (u.mirror.bytes / (u.mirror.limit_gb * 1024 ** 3)) * 100)} valueLabel={`${size(u.mirror.bytes)} of ${u.mirror.limit_gb} GB`} styles={style({width: 'full'})} />
          <div className={style({display: 'flex', gap: 12})}>
            <NumberField label="Keep up to (GB)" value={s.remote_cache_gb} onChange={v => setS({...s, remote_cache_gb: v})} minValue={1} step={1} />
            <NumberField label="Drop unused after (days)" value={s.remote_cache_days} onChange={v => setS({...s, remote_cache_days: v})} minValue={1} step={1} />
          </div>
        </div>
        <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
          <Meter label="Streaming (VFS)" value={Math.min(100, (u.vfs.bytes / (u.vfs.limit_gb * 1024 ** 3)) * 100)} valueLabel={`${size(u.vfs.bytes)} of ${u.vfs.limit_gb} GB`} styles={style({width: 'full'})} />
          <div className={style({display: 'flex', gap: 12})}>
            <NumberField label="Keep up to (GB)" value={s.vfs_cache_gb} onChange={v => setS({...s, vfs_cache_gb: v})} minValue={1} step={1} />
            <NumberField label="Keep for (hours)" value={s.vfs_cache_hours} onChange={v => setS({...s, vfs_cache_hours: v})} minValue={1} step={1} />
          </div>
        </div>
      </div>
      <div className={style({display: 'flex', gap: 8})}>
        <Button variant="accent" onPress={save}>Save</Button>
        <Button variant="secondary" onPress={async () => {
          let r = await post('/api/storage/cache/evict');
          ToastQueue.info(`Removed ${r.removed} (${size(r.freed)})`, {timeout: 3000});
          onChanged();
        }}>Tidy now</Button>
        <Button variant="secondary" onPress={async () => {
          let r = await post('/api/storage/cache/clear');
          ToastQueue.info(`Cleared ${r.files} files`, {timeout: 3000});
          onChanged();
        }}>Clear both</Button>
      </div>
    </Section>
  );
}

function SetupDialog({edit, onDone}: {edit?: string; onDone: () => void}) {
  return (
    <Dialog size="L">
      {({close}) => (
        <>
          <Heading slot="title">{edit ? `Change ${edit}` : 'Add a remote'}</Heading>
          <Content>
            <RemoteSetup edit={edit} onCancel={close} onDone={() => {
              onDone();
              close();
            }} onWatch={n => {
              onDone();
              close();
              navigate(`/watch?watch=${encodeURIComponent(n)}`);
            }} />
          </Content>
        </>
      )}
    </Dialog>
  );
}

function NewStore({remotes, onDone}: {remotes: Remote[]; onDone: () => void}) {
  let [name, setName] = useState('vault');
  let [base, setBase] = useState('');
  let [chunk, setChunk] = useState('64M');
  let [keys, setKeys] = useState<any>(null);
  let [busy, setBusy] = useState(false);
  return (
    <Dialog size="M">
      {({close}) => (
        <>
          <Heading slot="title">New secure store</Heading>
          <Content>
            {!keys ? (
              <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
                <span className={style({font: 'body-sm'})}>Encrypted (names and contents) and cut into chunks, over any remote. Use it as name:path like any remote.</span>
                <TextField label="Name" value={name} onChange={setName} />
                <TextField label="Where its chunks go" value={base} onChange={setBase} placeholder={`${remotes.find(r => !r.store && !r.part_of)?.name || 'gdrive'}:fusion-store`}
                  description={`A remote and folder: ${remotes.filter(r => !r.store && !r.part_of).map(r => r.name + ':').join(' ') || 'add a remote first'}`} />
                <TextField label="Chunk size" value={chunk} onChange={setChunk} description="Files are stored in pieces of this size (64M suits most clouds)" />
              </div>
            ) : (
              <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
                <InlineAlert variant="notice">
                  <Heading>Keep these two passwords safe</Heading>
                  <Content>Without them nothing in {keys.name} can be read, by anyone. They're kept on this computer (storage-keys.json); save a copy elsewhere.</Content>
                </InlineAlert>
                <code className={style({font: 'code-sm', whiteSpace: 'pre-wrap', overflowWrap: 'anywhere'})}>{`password: ${keys.password}\nsalt (password2): ${keys.salt}`}</code>
              </div>
            )}
          </Content>
          <ButtonGroup>
            {!keys ? (
              <>
                <Button variant="secondary" onPress={close}>Cancel</Button>
                <Button variant="accent" isPending={busy} isDisabled={!name.trim() || !base.includes(':')} onPress={async () => {
                  setBusy(true);
                  try {
                    setKeys(await post('/api/storage/stores', {name: name.trim(), base: base.trim(), chunk_size: chunk.trim()}));
                    onDone();
                  } catch (e: any) {
                    ToastQueue.negative(e.message);
                  } finally {
                    setBusy(false);
                  }
                }}>Create</Button>
              </>
            ) : (
              <>
                <Button variant="secondary" onPress={() => showKeys(keys)}>Save a copy</Button>
                <Button variant="accent" onPress={close}>Done</Button>
              </>
            )}
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}
