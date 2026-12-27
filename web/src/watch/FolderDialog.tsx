// Adding (or changing) a watched folder: where it is - this computer, a storage remote (pick the remote, browse to
// the folder; a new remote can be set up right here), or another node - what it takes (everything, or only where a
// known voice speaks; only some of its files; more left out; sizes), and for a remote folder how often it's listed
// and whether the transcripts are copied back next to the recordings.
import {useEffect, useState} from 'react';
import {Prep, PrepOptions} from '../components/PrepOptions';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Content} from '@react-spectrum/s2/Content';
import {Dialog} from '@react-spectrum/s2/Dialog';
import {Disclosure, DisclosurePanel, DisclosureTitle} from '@react-spectrum/s2/Disclosure';
import {Heading} from '@react-spectrum/s2/Heading';
import {InlineAlert} from '@react-spectrum/s2/InlineAlert';
import {NumberField} from '@react-spectrum/s2/NumberField';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {ProgressCircle} from '@react-spectrum/s2/ProgressCircle';
import {Switch} from '@react-spectrum/s2/Switch';
import {TextArea} from '@react-spectrum/s2/TextArea';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import FolderIcon from '@react-spectrum/s2/icons/Folder';
import {patch, post, useApi} from '../api';
import {plural} from '../format';
import {Pills} from '../ui/fusion';
import {RemoteSetup} from '../storage/RemoteSetup';
import {rulesOptions, SourceRules, SourceRulesValue} from './SourceRules';

export interface WatchOptions {
  only_known_voices?: boolean | null; nodes?: string[] | null; send_to?: string | null;
  only?: string[]; ignore?: string[]; min_size?: string; max_size?: string; global_ignore?: boolean;
  poll_minutes?: number; max_depth?: number; upload_outputs?: boolean;
  /** what's done to the sound before transcribing (none: the settings' own) */
  prep?: Prep | null;
  /** the kinds of file it takes (none: recordings, as before) and flows kept off its files (ADR-060) */
  kinds?: string[]; flows?: Record<string, boolean>;
}
export interface Folder {
  id: number; path: string; enabled: number; options: WatchOptions; files?: number; last_scan?: number; note?: string;
  uid?: string; seen?: number | null; kind?: 'local' | 'remote';
  remote?: {listed: number | null; listing: number | null; next: number | null; files: number; seen: number; skipped: Record<string, number>; error: string};
  sending?: {peer: string; queued: number; sending: number; sent: number; failed: number; errors: {file: string; error: string}[]} | null;
  /** How far it is, from the catalogue (waiting: the rest of what the last look found). */
  progress?: {done: number; failed: number; voices: number; other: number; waiting: number; taken?: number} | null;
  /** Files here of kinds it doesn't take in (kind: how many); a folder that names its kinds has none. */
  left_kinds?: Record<string, number>;
}
export interface NodeRef {id: string; name: string; status?: string | null; last_seen?: number | null}
interface RemoteRef {name: string; type: string; store: boolean; part_of: string | null}

type Source = 'here' | 'remote' | 'node';

const lines = (s: string) => s.split('\n').map(x => x.trim()).filter(x => x && !x.startsWith('#'));

export function FolderDialog({folder, nodes, me, defaultKnown, defaultPoll, onDone, startRemote}: {
  folder?: Folder; nodes: NodeRef[]; me: NodeRef | null; defaultKnown: boolean; defaultPoll: number;
  onDone: () => void; startRemote?: string;
}) {
  let o = folder?.options || {};
  let elsewhere = !!o.nodes?.length && !!me && !o.nodes.includes(me.id);
  let [source, setSource] = useState<Source>(folder ? (folder.kind === 'remote' ? 'remote' : elsewhere ? 'node' : 'here') : startRemote ? 'remote' : 'here');
  let [path, setPath] = useState(folder && folder.kind !== 'remote' ? folder.path : '');
  let firstRemote = folder?.kind === 'remote' ? folder.path.slice(0, folder.path.indexOf(':')) : startRemote || '';
  let [remote, setRemote] = useState(firstRemote);
  let [remotePath, setRemotePath] = useState(folder?.kind === 'remote' ? folder.path : startRemote ? `${startRemote}:` : '');
  let [node, setNode] = useState(elsewhere ? o.nodes![0] : '');
  let [known, setKnown] = useState(o.only_known_voices == null ? 'default' : o.only_known_voices ? 'known' : 'all');
  let [where, setWhere] = useState(!o.nodes?.length ? 'any' : o.nodes[0]);
  let [sendTo, setSendTo] = useState(o.send_to || 'none');
  let [only, setOnly] = useState((o.only || []).join('\n'));
  let [ignore, setIgnore] = useState((o.ignore || []).join('\n'));
  let [minSize, setMinSize] = useState(o.min_size || '');
  let [maxSize, setMaxSize] = useState(o.max_size || '');
  let [globalIgnore, setGlobalIgnore] = useState(o.global_ignore !== false);
  let [poll, setPoll] = useState<number>(o.poll_minutes ?? NaN);
  let [depth, setDepth] = useState<number>(o.max_depth ?? NaN);
  let [upload, setUpload] = useState(o.upload_outputs !== false);
  let [prep, setPrep] = useState<Prep | null>(o.prep || null);
  let [rules, setRules] = useState<SourceRulesValue>({kinds: o.kinds || [], flows: o.flows || {}});
  let [setup, setSetup] = useState(false);
  let [busy, setBusy] = useState(false);
  let [error, setError] = useState('');
  let storage = useApi<{rclone: {path: string}; remotes: RemoteRef[]}>(source === 'remote' || startRemote ? '/api/storage' : null);
  let remotes = (storage.data?.remotes || []).filter(r => !r.part_of);
  useEffect(() => {
    if (!remote && remotes.length === 1 && source === 'remote' && !folder) {
      setRemote(remotes[0].name);
      setRemotePath(`${remotes[0].name}:`);
    }
  }, [remotes.length, source]);
  let target = source === 'remote' ? remotePath : path.trim();
  let sources: [string, string][] = [['here', 'This computer'], ['remote', 'A storage remote']];
  if (nodes.length) {
    sources.push(['node', 'Another node']);
  }
  let hasRules = !!(o.only?.length || o.ignore?.length || o.min_size || o.max_size || o.global_ignore === false);

  let save = async (close: () => void) => {
    setBusy(true);
    setError('');
    try {
      let options: WatchOptions = {...(folder?.options || {})};
      options.only_known_voices = known === 'default' ? null : known === 'known';
      options.prep = prep && Object.keys(prep).length ? prep : null;
      options.only = lines(only);
      options.ignore = lines(ignore);
      options.min_size = minSize.trim();
      options.max_size = maxSize.trim();
      options.global_ignore = globalIgnore ? undefined : false;
      Object.assign(options, rulesOptions(rules));
      if (source === 'remote') {
        options.poll_minutes = Number.isFinite(poll) && poll > 0 ? poll : undefined;
        options.max_depth = Number.isFinite(depth) && depth > 0 ? depth : undefined;
        options.upload_outputs = upload ? undefined : false;
        options.send_to = null;
      }
      if (source === 'node') {
        options.nodes = node ? [node] : null;
        options.send_to = null;
      } else {
        options.nodes = where === 'any' ? null : [where];
        if (source === 'here') {
          options.send_to = sendTo === 'none' ? null : sendTo;
        }
      }
      let clean = Object.fromEntries(Object.entries(options).filter(([, v]) => v !== undefined && v !== '' &&
        !(Array.isArray(v) && !v.length)));
      if (folder) {
        await patch(`/api/watch/${folder.id}`, {options: clean});
        ToastQueue.positive('Saved', {timeout: 2500});
      } else {
        let got = await post<any>('/api/watch', {path: target, options: clean});
        ToastQueue.positive(got?.note ? `Watching it (${got.note})` : source === 'remote'
          ? `Watching ${target}: new recordings there are fetched as their run starts` : 'Watching it', {timeout: 4500});
      }
      onDone();
      close();
    } catch (e: any) {
      setError(e.message);
    } finally {
      setBusy(false);
    }
  };

  return (
    <Dialog size="L">
      {({close}) => (
        <>
          <Heading slot="title">{setup ? 'Set up a remote' : folder ? 'Change this folder' : 'Watch a folder'}</Heading>
          <Content>
            {setup ? (
              <RemoteSetup onCancel={() => setSetup(false)} onDone={n => {
                setSetup(false);
                storage.reload();
                setRemote(n);
                setRemotePath(`${n}:`);
              }} />
            ) : (
              <div className={style({display: 'flex', flexDirection: 'column', gap: 16})}>
                {!folder && (
                  <Pills label="Where the folder is" value={source} onChange={v => setSource(v as Source)} options={sources} />
                )}
                {folder && <span className={style({font: 'code-sm', overflowWrap: 'anywhere'})}>{folder.path}</span>}

                {source === 'here' && !folder && (
                  <TextField label="Folder" value={path} onChange={setPath} autoFocus placeholder="/Volumes/Recordings, ~/Music/Calls"
                    description="A folder here or on a share mounted here (SMB, NFS): looked at every minute." styles={style({width: 'full'})} />
                )}
                {source === 'node' && !folder && (
                  <div className={style({display: 'flex', gap: 12, flexWrap: 'wrap', alignItems: 'end'})}>
                    <Picker label="Node" value={node || null} onChange={k => setNode(String(k))} styles={style({width: 220})}>
                      {nodes.map(n => <PickerItem key={n.id} id={n.id}>{n.name}</PickerItem>)}
                    </Picker>
                    <TextField label="Its full path on that node" value={path} onChange={setPath} placeholder="/Volumes/Recordings"
                      styles={style({flexGrow: 1, minWidth: 260})} />
                  </div>
                )}
                {source === 'remote' && !folder && (
                  <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
                    {!storage.data && !storage.error ? <Spinner text="Looking for remotes" /> : !storage.data?.rclone.path ? (
                      <InlineAlert variant="notice">
                        <Heading>rclone isn't installed</Heading>
                        <Content>Storage installs it (one click), then remotes are set up here or there.</Content>
                      </InlineAlert>
                    ) : (
                      <>
                        <div className={style({display: 'flex', gap: 12, alignItems: 'end', flexWrap: 'wrap'})}>
                          <Picker label="Remote" value={remote || null} placeholder={remotes.length ? 'Choose one' : 'None yet'}
                            isDisabled={!remotes.length} onChange={k => {
                              setRemote(String(k));
                              setRemotePath(`${k}:`);
                            }} styles={style({width: 260})}>
                            {remotes.map(r => <PickerItem key={r.name} id={r.name}>{r.store ? `${r.name} (secure store)` : `${r.name} (${r.type})`}</PickerItem>)}
                          </Picker>
                          <Button variant="secondary" onPress={() => setSetup(true)}>Set up a new remote</Button>
                        </div>
                        {remote && <RemoteBrowser key={remote} start={remotePath || `${remote}:`} onPath={setRemotePath} />}
                      </>
                    )}
                  </div>
                )}

                <div className={style({display: 'flex', gap: 12, flexWrap: 'wrap', alignItems: 'end'})}>
                  <Picker label="Transcribe" value={known} onChange={k => setKnown(String(k))} styles={style({width: 300})}>
                    <PickerItem id="default">{`As in settings (${defaultKnown ? 'known voices only' : 'everything'})`}</PickerItem>
                    <PickerItem id="all">Everything</PickerItem>
                    <PickerItem id="known">Only where a known voice speaks</PickerItem>
                  </Picker>
                  {!!nodes.length && source !== 'node' && (
                    <Picker label={source === 'remote' ? 'Watched by' : 'Watched on'} value={where} onChange={k => setWhere(String(k))} styles={style({width: 240})}>
                      <PickerItem id="any">{source === 'remote' ? 'Any node with room' : 'Any node that can see it'}</PickerItem>
                      {me ? <PickerItem id={me.id}>{`${me.name} (here)`}</PickerItem> : null}
                      {nodes.map(n => <PickerItem key={n.id} id={n.id}>{n.name}</PickerItem>)}
                    </Picker>
                  )}
                  {!!nodes.length && source === 'here' && (
                    <Picker label="Send recordings to" value={sendTo} onChange={k => setSendTo(String(k))} styles={style({width: 260})}>
                      <PickerItem id="none">No: transcribe where watched</PickerItem>
                      {nodes.map(n => <PickerItem key={n.id} id={n.id}>{`${n.name} (copies, kept here too)`}</PickerItem>)}
                    </Picker>
                  )}
                </div>
                {source !== 'node' && (
                  <PrepOptions value={prep} onChange={setPrep} inheritLabel="As in Settings (every folder)" />
                )}
                {source === 'remote' && (
                  <div className={style({display: 'flex', gap: 16, flexWrap: 'wrap', alignItems: 'end'})}>
                    <NumberField label="Look for new files every (minutes)" value={poll} onChange={setPoll} minValue={1} maxValue={1440}
                      placeholder={String(defaultPoll)} description={`Empty: as in settings (${defaultPoll})`} styles={style({width: 260})} />
                    <NumberField label="Look this many folders deep" value={depth} onChange={setDepth} minValue={1} maxValue={64}
                      placeholder="8" description="Empty: 8. Deeper recordings aren't found" styles={style({width: 260})} />
                    <Switch isSelected={upload} onChange={setUpload}>Copy transcripts back next to the recordings</Switch>
                  </div>
                )}
                {source === 'remote' && !!nodes.length && (
                  <span className={style({font: 'body-xs', color: 'neutral-subdued'})}>
                    Whichever node has room fetches each new recording, so each needs this remote too: Storage &gt; Share with nodes.
                  </span>
                )}
                {source === 'remote' && !nodes.length && (
                  <span className={style({font: 'body-xs', color: 'neutral-subdued'})}>
                    New recordings there are fetched to this computer as their run starts, and the copy goes when the mirror needs room (Storage &gt; Caches). With other nodes, whichever has room takes each.
                  </span>
                )}

                {source !== 'node' && (
                  <Disclosure isQuiet defaultExpanded={!!(o.kinds?.length || Object.keys(o.flows || {}).length)}>
                    <DisclosureTitle>Kinds of file and flows</DisclosureTitle>
                    <DisclosurePanel>
                      <SourceRules value={rules} onChange={setRules} />
                    </DisclosurePanel>
                  </Disclosure>
                )}
                <Disclosure isQuiet defaultExpanded={hasRules}>
                  <DisclosureTitle>What it takes</DisclosureTitle>
                  <DisclosurePanel>
                    <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
                      <div className={style({display: 'grid', gridTemplateColumns: {default: ['1fr'], sm: ['1fr', '1fr']}, gap: 12})}>
                        <TextArea label="Take only" value={only} onChange={setOnly} placeholder={'Calls/**\n*.m4a'}
                          description="One pattern a line; empty: everything." />
                        <TextArea label="Also leave out" value={ignore} onChange={setIgnore} placeholder={'Music/\n*_backup.*'}
                          description="On top of the rules for every folder (below on the page)." />
                      </div>
                      <div className={style({display: 'flex', gap: 12, flexWrap: 'wrap', alignItems: 'end'})}>
                        <TextField label="Smallest" value={minSize} onChange={setMinSize} placeholder="100k" description="Empty: as in settings"
                          styles={style({width: 160})} />
                        <TextField label="Largest" value={maxSize} onChange={setMaxSize} placeholder="2G" description="Empty: as in settings"
                          styles={style({width: 160})} />
                        <Switch isSelected={globalIgnore} onChange={setGlobalIgnore}>Leave out what every folder does</Switch>
                      </div>
                      <span className={style({font: 'body-xs', color: 'neutral-subdued'})}>
                        A pattern without a slash matches a name anywhere (*.tmp, Backups); with one, the path in the folder (2019/**, Calls/*.m4a); a trailing slash means folders (cache/); ! takes back; \# for a name starting with #. Letter case doesn't matter.
                      </span>
                    </div>
                  </DisclosurePanel>
                </Disclosure>
                {error && <InlineAlert variant="negative"><Heading>Not yet</Heading><Content><span className={style({overflowWrap: 'anywhere'})}>{error}</span></Content></InlineAlert>}
              </div>
            )}
          </Content>
          {!setup && (
            <ButtonGroup>
              <Button variant="secondary" onPress={close}>Cancel</Button>
              <Button variant="accent" isPending={busy} isDisabled={!folder && (!target || (source === 'node' && !node) || (source === 'remote' && !remote))}
                onPress={() => save(close)}>{folder ? 'Save' : 'Watch it'}</Button>
            </ButtonGroup>
          )}
        </>
      )}
    </Dialog>
  );
}

function Spinner({text}: {text: string}) {
  return (
    <div className={style({display: 'flex', gap: 8, alignItems: 'center', font: 'body-sm', color: 'neutral-subdued'})}>
      <ProgressCircle isIndeterminate size="S" aria-label={text} /><span>{text}…</span>
    </div>
  );
}

/** Browse a remote to the folder to watch: its folders (click to go in), and how many recordings are right in it. */
export function RemoteBrowser({start, onPath}: {start: string; onPath: (path: string) => void}) {
  let [at, setAt] = useState(start);
  let ls = useApi<{path: string; folders: {name: string; path: string; left_out?: boolean}[]; recordings: number; other: number; examples: string[]}>(
    `/api/watch/remote-folder?path=${encodeURIComponent(at)}`);
  useEffect(() => onPath(at), [at]);
  let colon = at.indexOf(':');
  let remote = at.slice(0, colon);
  let parts = at.slice(colon + 1).split('/').filter(Boolean);
  let crumbs: [string, string][] = [[`${remote}:`, remote], ...parts.map((p, i) => [`${remote}:${parts.slice(0, i + 1).join('/')}`, p] as [string, string])];
  let d = ls.data?.path === at ? ls.data : null;
  return (
    <div className="fu-browser">
      <div className="fu-bhead" aria-label="Folder">
        {crumbs.map(([p, n], i) => (
          <span key={p} style={{display: 'inline-flex', alignItems: 'center', gap: 4}}>
            {i > 0 && <span aria-hidden="true" className="fu-muted">/</span>}
            <button type="button" className="fu-crumb" aria-current={p === at ? 'page' : undefined} onClick={() => setAt(p)}>{n}</button>
          </span>
        ))}
      </div>
      <div className="fu-blist">
        {!d && !ls.error && <div className="fu-bfoot"><Spinner text="Listing it" /></div>}
        {ls.error && <div className="fu-bfoot" style={{color: 'var(--fu-negative)'}}>{ls.error.message}</div>}
        {d?.folders.map(f => (
          <button key={f.path} type="button" className="fu-brow" onClick={() => setAt(f.path)}>
            <FolderIcon /><span style={{flex: 1, overflowWrap: 'anywhere'}}>{f.name}</span>
            {f.left_out && <span className="fu-muted" style={{fontSize: 13}}>left out by the rules</span>}
            <span aria-hidden="true" className="fu-muted">›</span>
          </button>
        ))}
        {d && !d.folders.length && <div className="fu-bfoot">No folders in it.</div>}
      </div>
      {d && (
        <div className="fu-bfoot" style={{borderTop: '1px solid var(--fu-line)'}}>
          {d.recordings ? `${plural(d.recordings, 'recording')} right in this folder (${d.examples.slice(0, 3).join(', ')}${d.recordings > 3 ? ', …' : ''})` : 'No recordings right in this folder'}
          {d.folders.length ? '; the folders in it are watched too.' : '.'}{d.other ? ` ${plural(d.other, 'other file')}.` : ''}
          <div style={{marginTop: 4}}><b>Watch:</b> <code>{at}</code></div>
        </div>
      )}
    </div>
  );
}
