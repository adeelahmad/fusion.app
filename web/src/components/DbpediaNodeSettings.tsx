// DBpedia through one of your nodes (ADR-101): the knowledge graph's name lookups go over the node link to another
// machine of yours, which answers from DBpedia Spotlight running in a sandbox VM there (or its own label copy), so
// nothing about your data reaches DBpedia's public servers. Pick the node, start Spotlight on it, try a name.
import {useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {StatusLight} from '@react-spectrum/s2/StatusLight';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {post, put, useApi} from '../api';

interface Service {state: string; message?: string; url?: string; available?: boolean; model_on_disk?: boolean}
interface View {node: string; mode: string; nodes: {id: string; name: string; status: string}[]; here: Service}

const NONE = '__none__';

function light(state: string) {
  return state === 'running' ? 'positive' : state === 'starting' ? 'notice' : state === 'failed' ? 'negative' : 'neutral';
}

export function DbpediaNodeSettings() {
  let res = useApi<View>('/api/graph/dbpedia/node');
  let [busy, setBusy] = useState('');
  let [remote, setRemote] = useState<Service | null>(null);
  let [name, setName] = useState('');
  let [found, setFound] = useState<string | null>(null);
  let v = res.data;
  if (!v) return null;
  let run = async (what: string, f: () => Promise<unknown>) => {
    setBusy(what);
    try {
      await f();
    } catch (e) {
      ToastQueue.negative((e as Error).message);
    } finally {
      setBusy('');
    }
  };
  let choose = (node: string) => run('node', async () => {
    res.setData(await put<View>('/api/graph/dbpedia/node', {node}));
    setRemote(null);
  });
  let service = (action: string) => run(action, async () => {
    setRemote(await post<Service>('/api/graph/dbpedia/node/service', {action, on: v!.node}));
  });
  let test = () => run('test', async () => {
    let r = await post<{results: {uri: string; type?: string | null}[]}>('/api/graph/dbpedia/node/test', {name});
    setFound(r.results.length
      ? 'Found: ' + r.results.map(x => decodeURIComponent(x.uri.split('/').pop() || '').replace(/_/g, ' ') + (x.type ? ` (${x.type})` : '')).join(', ')
      : 'Nothing found');
  });
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 8, paddingY: 12})}>
      <h3 className={style({font: 'heading-xs', margin: 0})}>DBpedia through one of your nodes</h3>
      <p className={style({font: 'body-sm', color: 'neutral-subdued', margin: 0})}>
        Lookups go over the node link to another machine of yours, which answers from DBpedia Spotlight running there
        in a sandbox VM. Nothing goes to DBpedia’s public servers. Spotlight needs an x86-64 node with about 16 GB of
        memory; its first start downloads the English model (about 2 GB).
        {v.mode === 'off' && ' DBpedia is off above: set it to names or text to use it.'}
      </p>
      <Picker label="Send DBpedia’s questions to" selectedKey={v.node || NONE} isDisabled={busy === 'node'}
        onSelectionChange={k => choose(k === NONE ? '' : String(k))} styles={style({maxWidth: 360})}>
        {[<PickerItem key={NONE} id={NONE}>DBpedia’s own services (the addresses above)</PickerItem>,
          ...v.nodes.map(n => <PickerItem key={n.id} id={n.name || n.id}>{n.name || n.id.slice(0, 7)}</PickerItem>)]}
      </Picker>
      {!v.nodes.length && <p className={style({font: 'body-sm', margin: 0})}>Add a node on the Nodes page first.</p>}
      {v.node && (
        <div className={style({display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap'})}>
          <Button size="S" variant="secondary" isPending={busy === 'start'} onPress={() => service('start')}>Start Spotlight on {v.node}</Button>
          <Button size="S" variant="secondary" isPending={busy === 'stop'} onPress={() => service('stop')}>Stop Spotlight</Button>
          <Button size="S" variant="secondary" isPending={busy === 'state'} onPress={() => service('state')}>How is it?</Button>
          {remote && <StatusLight variant={light(remote.state)}>{remote.state}{remote.message ? `: ${remote.message}` : ''}</StatusLight>}
        </div>
      )}
      <div className={style({display: 'flex', gap: 8, alignItems: 'end', flexWrap: 'wrap'})}>
        <TextField label="Try a name" value={name} onChange={setName} placeholder="Lahore"
          onKeyDown={e => { if (e.key === 'Enter' && name.trim()) test(); }} />
        <Button size="S" variant="secondary" isDisabled={!name.trim()} isPending={busy === 'test'} onPress={test}>Look it up</Button>
        {found !== null && <span className={style({font: 'body-sm'})}>{found}</span>}
      </div>
    </div>
  );
}
