// Nodes: other machines running Fusion, each a full node that keeps in step with this one. Add one with SSH
// details (fusion installs and starts itself there), choose its device, environment and path mappings.
import {useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Content} from '@react-spectrum/s2/Content';
import {Dialog, DialogContainer} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {InlineAlert} from '@react-spectrum/s2/InlineAlert';
import {NumberField} from '@react-spectrum/s2/NumberField';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {StatusLight} from '@react-spectrum/s2/StatusLight';
import {Switch} from '@react-spectrum/s2/Switch';
import {Text} from '@react-spectrum/s2/Text';
import {TextArea} from '@react-spectrum/s2/TextArea';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import Add from '@react-spectrum/s2/icons/Add';
import Delete from '@react-spectrum/s2/icons/Delete';
import Refresh from '@react-spectrum/s2/icons/Refresh';
import {del, patch, post, useApi} from '../api';
import {ago} from '../format';
import {useJob} from '../jobs';
import {JobProgress} from '../components/bits';
import {ErrorNote, Loading, Page, PageHeader, Section} from '../components/Page';
import {NodePause, nodePauseLine, usePause} from '../components/Pause';
import {WorkerSchedule} from '../components/WorkerSchedule';

interface PathPair {here: string; there: string}
interface Node {
  id: string;
  name: string;
  addresses: string[];
  options: {ssh?: {host?: string; user?: string; port?: number}; device?: string; env?: Record<string, string>; paths?: PathPair[]; transcribe?: boolean};
  status: string | null;
  error: string | null;
  last_seen: number | null;
  last_sync: number | null;
  info: {version?: string; gpu?: string; device?: string; name?: string} | null;
}
interface Overview {
  self: {id: string; pubkey: string; port: number; listening: boolean; listen_error?: string | null; enabled: boolean; noise: string; noise_missing?: string[]; replaced?: boolean; kept?: {tasks: number; answers: number}; handed?: Record<string, number>; info: {gpu: string; device: string; name: string; version: string; weight: number}};
  nodes: Node[];
}

export default function NodesPage() {
  let res = useApi<Overview>('/api/nodes');
  let pause = usePause();
  let [adding, setAdding] = useState(false);
  let [editing, setEditing] = useState<Node | null>(null);
  let [updating, setUpdating] = useState<Node | null>(null);
  let [scheduling, setScheduling] = useState<Node | null>(null);
  let install = useJob(() => res.reload());
  let o = res.data;
  if (res.error) {
    return <Page><ErrorNote error={res.error} onRetry={res.reload} /></Page>;
  }
  if (!o) {
    return <Loading />;
  }
  let sync = async (id?: string) => {
    try {
      let r = await post(id ? `/api/nodes/${encodeURIComponent(id)}/sync` : '/api/nodes/sync');
      let one = id ? r : Object.values(r)[0] as any;
      if (one?.error) {
        ToastQueue.negative(Array.isArray(one.error) ? one.error.join('; ') : String(one.error));
      } else if (one?.busy) {
        ToastQueue.info(`Partly synced: ${one.busy}`, {timeout: 8000});
      } else {
        ToastQueue.positive('Synced', {timeout: 2500});
      }
      res.reload();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    }
  };
  let takeOver = async () => {
    try {
      await post('/api/nodes/take-over');
      ToastQueue.positive('This computer is in charge again', {timeout: 4000});
      res.reload();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    }
  };
  let kept = o.self.kept;
  return (
    <Page>
      <PageHeader title="Nodes" description="Other machines running Fusion. Each is a full node - its own catalogue, web app, watched folders and transcription - and they keep in step whenever they can reach each other: edits, names, notes, collections and transcripts go both ways, and a file both can see is transcribed once."
        actions={<>
          <Button variant="secondary" isDisabled={!o.nodes.length} onPress={() => sync()}><Refresh /><Text>Sync now</Text></Button>
          <Button variant="accent" onPress={() => setAdding(true)}><Add /><Text>Add a node</Text></Button>
        </>} />
      <Section title="This node" attn="high">
        <div className={style({display: 'flex', flexDirection: 'column', gap: 4, font: 'body-sm'})}>
          <span className={style({font: 'title'})}>{o.self.info.name}</span>
          <code className={style({font: 'code-xs'})}>{o.self.id}</code>
          <span className={style({color: 'neutral-subdued'})}>
            {o.self.info.gpu || 'CPU'} · device {o.self.info.device} · port {o.self.port} {o.self.listening ? '(listening)' : o.self.listen_error ? `(not listening: ${o.self.listen_error.replace(/^node: /, '')})` : '(listens once a node is added)'} · Fusion {o.self.info.version}
          </span>
          {!!kept && kept.tasks + kept.answers > 0 && (
            <span>{`Keeps ${plural(kept.tasks, 'task')} and ${plural(kept.answers, 'result')} for other machines, locked. Each goes once the machine that sent it has the result.`}</span>
          )}
          {o.self.replaced && (
            <InlineAlert variant="notice" styles={style({marginTop: 8})}>
              <Heading>Another computer took over</Heading>
              <Content>
                <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
                  <span>A backup of this Fusion runs on another computer now, and your nodes follow that one. Everything here is still here, but this computer gives out no more work. If you want this one in charge instead, take over again.</span>
                  <div><Button variant="secondary" size="S" onPress={takeOver}>Take over</Button></div>
                </div>
              </Content>
            </InlineAlert>
          )}
          {o.self.noise && (
            <InlineAlert variant="informative" styles={style({marginTop: 8})}>
              <Heading>Node support isn't installed yet</Heading>
              <Content>
                <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
                  <span>Nodes talk over the Noise protocol, which needs {(o.self.noise_missing?.length ? o.self.noise_missing : ['noiseprotocol']).join(' and ')} in Fusion's Python. They're added when you add the first node, or now.</span>
                  <div><Button variant="accent" size="S" isPending={install.running} onPress={() => install.start(() => post('/api/nodes/install'))}>Install now</Button></div>
                </div>
              </Content>
            </InlineAlert>
          )}
          <JobProgress job={install} title="Installing node support" onCancel={install.cancel} />
          {!o.self.enabled && <InlineAlert variant="notice"><Heading>Syncing is off</Heading><Content>node_enabled is off in the settings: this machine keeps to itself.</Content></InlineAlert>}
        </div>
      </Section>
      <Section title="Workers on this node" description="How many recordings this node transcribes at once, by day and hour. Each node has its own: set another node's under its Workers.">
        <WorkerSchedule />
      </Section>
      <Section title="Nodes it syncs with">
        <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
          {o.nodes.map(n => (
            <div key={n.id} className={style({display: 'flex', alignItems: 'center', gap: 16, padding: 12, borderRadius: 'lg', backgroundColor: 'layer-1', flexWrap: 'wrap'})}>
              <StatusLight variant={n.status === 'online' ? 'positive' : n.status === 'offline' ? 'negative' : n.status === 'busy' ? 'notice' : 'neutral'}>{n.name}</StatusLight>
              <div className={style({display: 'flex', flexDirection: 'column', gap: 2, flexGrow: 1, minWidth: 240, font: 'body-sm'})}>
                <span>{[n.info?.gpu || (n.info ? 'CPU' : ''), n.options.device && `device ${n.options.device}`, n.addresses.join(', '),
                  n.info?.version && `Fusion ${n.info.version}`].filter(Boolean).join(' · ')}</span>
                {n.info?.version && n.info.version !== o.self.info.version && (
                  <span className={style({color: 'notice-1000'})}>{`It runs Fusion ${n.info.version}, this node ${o.self.info.version}: update it so they sync the same way.`}</span>
                )}
                <span className={style({color: 'neutral-subdued'})}>
                  {n.last_sync ? `synced ${ago(n.last_sync)}` : 'not synced yet'}{n.last_seen ? ` · seen ${ago(n.last_seen)}` : ''}{n.options.paths?.length ? ` · ${n.options.paths.length} path mapping${n.options.paths.length > 1 ? 's' : ''}` : ''}
                </span>
                {!!o.self.handed?.[n.id] && (
                  <span>{`Has ${plural(o.self.handed[n.id], 'task')} of this computer's${n.status === 'offline' ? '. It carries on by itself, and the results come once it can be reached' : ''}`}</span>
                )}
                {n.status === 'offline' && n.error && <span className={style({color: 'negative'})}>{n.error}</span>}
                {n.status === 'busy' && n.error && <span className={style({color: 'notice-1000'})}>{`Busy: ${n.error}`}</span>}
                {nodePauseLine(n.id, pause.data) && <span className={style({color: 'notice-1000'})}>{nodePauseLine(n.id, pause.data)}</span>}
              </div>
              <NodePause id={n.id} />
              <ActionButton size="S" onPress={() => setScheduling(n)}><Text>Workers</Text></ActionButton>
              <ActionButton size="S" onPress={() => sync(n.id)}><Text>Sync</Text></ActionButton>
              <ActionButton size="S" onPress={() => setEditing(n)}><Text>Edit</Text></ActionButton>
              <ActionButton size="S" onPress={() => setUpdating(n)}><Text>Update</Text></ActionButton>
              <ActionButton size="S" isQuiet aria-label={`Forget ${n.name}`} onPress={async () => {
                await del(`/api/nodes/${encodeURIComponent(n.id)}`);
                res.reload();
              }}><Delete /></ActionButton>
            </div>
          ))}
          {!o.nodes.length && <span className={style({font: 'body-sm', color: 'neutral-subdued'})}>None yet. Add a machine that can run while this one sleeps - a server with a GPU, say.</span>}
        </div>
      </Section>
      <DialogContainer onDismiss={() => setScheduling(null)}>
        {scheduling && (
          <Dialog size="XL">
            <Heading>{`Workers on ${scheduling.name}`}</Heading>
            <Content><WorkerSchedule node={scheduling.id} /></Content>
          </Dialog>
        )}
      </DialogContainer>
      <DialogContainer onDismiss={() => setUpdating(null)}>
        {updating && <UpdateNode node={updating} version={o.self.info.version} onDone={() => res.reload()} />}
      </DialogContainer>
      <DialogContainer onDismiss={() => setAdding(false)}>
        {adding && <AddNode onDone={res.reload} />}
      </DialogContainer>
      <DialogContainer onDismiss={() => setEditing(null)}>
        {editing && <EditNode node={editing} onDone={res.reload} />}
      </DialogContainer>
    </Page>
  );
}

function plural(n: number, what: string) {
  return `${n} ${what}${n === 1 ? '' : 's'}`;
}

function parseEnv(text: string) {
  let out: Record<string, string> = {};
  for (let line of text.split('\n')) {
    let i = line.indexOf('=');
    if (i > 0) {
      out[line.slice(0, i).trim()] = line.slice(i + 1).trim();
    }
  }
  return out;
}

function Paths({value, onChange}: {value: PathPair[]; onChange: (v: PathPair[]) => void}) {
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
      <span className={style({font: 'ui-sm'})}>Path mappings: the same folders as they're named here and there</span>
      {value.map((p, i) => (
        <div key={i} className={style({display: 'flex', gap: 8, alignItems: 'end'})}>
          <TextField aria-label="Here" placeholder="/Volumes/NAS/Recordings" value={p.here} size="S" styles={style({flexGrow: 1})}
            onChange={v => onChange(value.map((x, j) => (j === i ? {...x, here: v} : x)))} />
          <TextField aria-label="There" placeholder="/mnt/nas/Recordings" value={p.there} size="S" styles={style({flexGrow: 1})}
            onChange={v => onChange(value.map((x, j) => (j === i ? {...x, there: v} : x)))} />
          <ActionButton size="S" isQuiet aria-label="Remove" onPress={() => onChange(value.filter((_, j) => j !== i))}><Delete /></ActionButton>
        </div>
      ))}
      <div><ActionButton size="S" onPress={() => onChange([...value, {here: '', there: ''}])}><Add /><Text>Add a mapping</Text></ActionButton></div>
    </div>
  );
}

function AddNode({onDone}: {onDone: () => void}) {
  let [s, setS] = useState({host: '', user: 'root', port: 22, key: '', password: '', name: '', dir: '~/Fusion', device: 'auto', node_port: 8790, transcribe: true, service: true});
  let [env, setEnv] = useState('');
  let [paths, setPaths] = useState<PathPair[]>([]);
  let job = useJob(j => {
    if (j.status === 'done') {
      ToastQueue.positive(`${s.name || s.host} is a node now`, {timeout: 4000});
      onDone();
    }
  });
  let set = (k: string) => (v: any) => setS({...s, [k]: v});
  return (
    <Dialog size="L">
      {({close}) => (
        <>
          <Heading slot="title">Add a node</Heading>
          <Content>
            <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
              <span className={style({font: 'body-sm'})}>Fusion connects with SSH (your ssh, its config and agent), copies itself there, sets the machine up (Python and its libraries, CUDA builds on NVIDIA), gives both nodes each other's keys and starts it as a service. Nodes then talk over the Noise protocol on port {s.node_port}: open it between them.</span>
              <div className={style({display: 'flex', gap: 12, flexWrap: 'wrap'})}>
                <TextField label="Host" value={s.host} onChange={set('host')} placeholder="pve.local or 192.168.1.20" isRequired styles={style({flexGrow: 1})} />
                <TextField label="User" value={s.user} onChange={set('user')} styles={style({width: 140})} />
                <NumberField label="SSH port" value={s.port} onChange={set('port')} minValue={1} maxValue={65535} formatOptions={{useGrouping: false}} styles={style({width: 120})} />
              </div>
              <div className={style({display: 'flex', gap: 12, flexWrap: 'wrap'})}>
                <TextField label="Key file" value={s.key} onChange={set('key')} placeholder="~/.ssh/id_ed25519 (empty: your agent / ssh config)" styles={style({flexGrow: 1})} />
                <TextField label="Password" type="password" value={s.password} onChange={set('password')} description="Only if it has no key: used for this set-up, not kept" styles={style({width: 240})} />
              </div>
              <div className={style({display: 'flex', gap: 12, flexWrap: 'wrap'})}>
                <TextField label="Name" value={s.name} onChange={set('name')} placeholder={s.host || 'proxmox'} />
                <TextField label="Install in" value={s.dir} onChange={set('dir')} />
                <Picker label="Device" value={s.device} onChange={k => set('device')(String(k))} description="auto finds CUDA or Apple's GPU; force one here. On another platform, CUDA builds Fusion on the node instead of using the released (CPU) build">
                  {[['auto', 'auto'], ['cuda', 'CUDA (NVIDIA)'], ['mps', 'MPS (Apple)'], ['cpu', 'CPU']].map(([k, l]) => <PickerItem key={k} id={k}>{l}</PickerItem>)}
                </Picker>
                <NumberField label="Node port" value={s.node_port} onChange={set('node_port')} minValue={1} maxValue={65535} formatOptions={{useGrouping: false}} />
              </div>
              <TextArea label="Environment overrides" value={env} onChange={setEnv} placeholder={'CUDA_VISIBLE_DEVICES=0\nHF_HOME=/data/hf'} description="KEY=VALUE, one per line: set for Fusion on that node" />
              <Paths value={paths} onChange={setPaths} />
              <div className={style({display: 'flex', gap: 16, flexWrap: 'wrap'})}>
                <Switch isSelected={s.transcribe} onChange={set('transcribe')}>Transcribe there (watch the same folders)</Switch>
                <Switch isSelected={s.service} onChange={set('service')}>Run as a service (keeps going when this machine is off)</Switch>
              </div>
              <JobProgress job={job} title={`Setting up ${s.name || s.host}`} onCancel={job.cancel} />
            </div>
          </Content>
          <ButtonGroup>
            <Button variant="secondary" onPress={close}>Close</Button>
            <Button variant="accent" isDisabled={!s.host.trim() || job.running} isPending={job.running}
              onPress={() => job.start(() => post('/api/nodes', {...s, host: s.host.trim(), env: parseEnv(env), paths: paths.filter(p => p.here && p.there)}))}>Set it up</Button>
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}

function UpdateNode({node, version, onDone}: {node: Node; version: string; onDone: () => void}) {
  let [password, setPassword] = useState('');
  let job = useJob(() => onDone());
  let ssh = node.options.ssh;
  return (
    <Dialog size="M">
      {({close}) => (
        <>
          <Heading slot="title">{`Update ${node.name}`}</Heading>
          <Content>
            <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
              {ssh?.host ? (
                <span className={style({font: 'body-sm'})}>{`Fusion ${version} is copied to ${ssh.user ? ssh.user + '@' : ''}${ssh.host} over SSH and its service restarted; then the two sync.`}</span>
              ) : (
                <InlineAlert variant="notice"><Heading>Not set up from here</Heading><Content>Update it on that machine: unzip the new Fusion over the old one and restart fusion serve (or its service).</Content></InlineAlert>
              )}
              {ssh?.host && <TextField label="SSH password" type="password" value={password} onChange={setPassword} description="Only if it has no key: used for this update, not kept" />}
              <JobProgress job={job} title={`Updating ${node.name}`} onCancel={job.cancel} />
            </div>
          </Content>
          <ButtonGroup>
            <Button variant="secondary" onPress={close}>Close</Button>
            <Button variant="accent" isDisabled={!ssh?.host || job.running} isPending={job.running}
              onPress={() => job.start(() => post(`/api/nodes/${encodeURIComponent(node.id)}/update`, {password}))}>Update</Button>
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}

function EditNode({node, onDone}: {node: Node; onDone: () => void}) {
  let [name, setName] = useState(node.name);
  let [addresses, setAddresses] = useState(node.addresses.join(', '));
  let [paths, setPaths] = useState<PathPair[]>(node.options.paths || []);
  let [transcribe, setTranscribe] = useState(node.options.transcribe ?? true);
  return (
    <Dialog size="M">
      {({close}) => (
        <>
          <Heading slot="title">{node.name}</Heading>
          <Content>
            <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
              <TextField label="Name" value={name} onChange={setName} />
              <TextField label="Addresses" value={addresses} onChange={setAddresses} description="host:port, tried in turn" />
              <Paths value={paths} onChange={setPaths} />
              <Switch isSelected={transcribe} onChange={setTranscribe}>It transcribes too</Switch>
              <span className={style({font: 'body-xs', color: 'neutral-subdued'})}>Its device and environment are set on it (Add a node again with the same host to change them).</span>
            </div>
          </Content>
          <ButtonGroup>
            <Button variant="secondary" onPress={close}>Cancel</Button>
            <Button variant="accent" onPress={async () => {
              try {
                await patch(`/api/nodes/${encodeURIComponent(node.id)}`, {name, addresses: addresses.split(',').map(a => a.trim()).filter(Boolean), paths: paths.filter(p => p.here && p.there), transcribe});
                close();
                onDone();
              } catch (e: any) {
                ToastQueue.negative(e.message);
              }
            }}>Save</Button>
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}
