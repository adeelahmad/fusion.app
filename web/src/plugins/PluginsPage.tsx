// Settings › Plugins (P6): the plugins Fusion found, what each runs and asks for, its settings, its outside
// programs and hooks (both off until turned on here), and plugins to install from the sources in plugins.json.
// Everything here is also `fusion plugin ...` and /api/plugins for agents.
import {useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {NumberField} from '@react-spectrum/s2/NumberField';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {Switch} from '@react-spectrum/s2/Switch';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {Breadcrumbs, Breadcrumb} from '@react-spectrum/s2/Breadcrumbs';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {ApiError, del, post, put, useApi} from '../api';
import {Empty, ErrorNote, Loading, Page, PageHeader, Section} from '../components/Page';

interface Setting {type: string; default?: unknown; label?: string; choices?: unknown[]}
interface PluginNode {id: string; kind: string; role: string; title: string; runs: 'wasm' | 'program'; program: string[]}
interface Plugin {
  id: string; name: string; version: string; description: string; dir: string; nodes: PluginNode[];
  settings: Record<string, Setting>; permissions: {network: string[]}; programs: boolean; programs_allowed: boolean;
  hooks: {on: string[]; run: string}[]; hooks_on: boolean; secrets_set: string[]; warnings: string[];
}
interface Listing {plugins: Plugin[]; refused: {dir: string; why: string}[]; dir: string}
interface Offer {id: string; name: string; version: string; source: string; installed: string | null}
interface Asks {network: string[]; programs: string[]; hooks: string[]}

const row = style({display: 'flex', gap: 16, alignItems: 'end', flexWrap: 'wrap'});
const small = style({font: 'body-xs', color: 'neutral-subdued'});

function list(items: string[]) {
  return items.length ? items.join(', ') : 'none';
}

function SettingField({p, k, s, onSave}: {p: Plugin; k: string; s: Setting; onSave: (k: string, v: unknown) => void}) {
  let label = s.label || k;
  let [text, setText] = useState('');
  if (s.type === 'boolean') {
    return <Switch defaultSelected={Boolean(s.default)} onChange={v => onSave(k, v)}>{label}</Switch>;
  }
  if (s.type === 'number') {
    return <NumberField label={label} defaultValue={typeof s.default === 'number' ? s.default : undefined}
      onChange={v => Number.isFinite(v) && onSave(k, v)} styles={style({width: 200})} />;
  }
  if (s.type === 'choice') {
    return (
      <Picker label={label} defaultSelectedKey={s.default as string} onSelectionChange={v => onSave(k, v)} styles={style({width: 200})}>
        {(s.choices || []).map(c => <PickerItem key={String(c)} id={String(c)}>{String(c)}</PickerItem>)}
      </Picker>
    );
  }
  let secret = s.type === 'secret';
  let set = secret && p.secrets_set.includes(k);
  return (
    <form className={row} onSubmit={e => {
      e.preventDefault();
      onSave(k, text);
      setText('');
    }}>
      <TextField label={label} type={secret ? 'password' : 'text'} value={text} onChange={setText}
        placeholder={secret ? (set ? 'Set: type to replace' : 'Not set') : String(s.default ?? '')}
        description={secret ? 'Kept in a file only you can read; handed to the plugin only.' : undefined}
        styles={style({width: 280})} />
      <Button type="submit" variant="secondary" isDisabled={!text}>Save</Button>
    </form>
  );
}

interface PythonStatus {
  runtime: {version: string; there: boolean; download_mb: number; license: string};
  download: boolean; approved: number;
  waiting: {hash: string; short: string; preview: string; nodes: string[]}[];
}

// The Python node (P6b): its runtime (downloaded once, pinned), and the code waiting for your approval. Code you
// write on the canvas is approved as you save it; code that arrived any other way waits here.
function PythonSection() {
  let {data, reload} = useApi<PythonStatus>('/api/python');
  let [busy, setBusy] = useState(false);
  if (!data) {
    return null;
  }
  let act = async (what: () => Promise<unknown>, done: string) => {
    setBusy(true);
    try {
      await what();
      ToastQueue.positive(done, {timeout: 4000});
      reload();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    } finally {
      setBusy(false);
    }
  };
  let rt = data.runtime;
  return (
    <Section title="Python"
      description={`The Python node runs CPython ${rt.version} inside Fusion’s sandbox: pure Python, no network, no keys, capped in time, memory and CPU.`}>
      <div className={row}>
        <span>{rt.there ? `Python ${rt.version} is downloaded.` : `Not downloaded yet (about ${rt.download_mb} MB).`}</span>
        {!rt.there && (
          <Button variant="secondary" size="S" isPending={busy}
            onPress={() => act(() => post('/api/python/fetch', {}), `Python ${rt.version} is ready.`)}>
            Download now
          </Button>
        )}
        <Switch isSelected={data.download}
          onChange={v => act(() => put('/api/python/settings', {download: v}), v ? 'Downloads on first use.' : 'No download until you ask.')}>
          Download on first use
        </Switch>
      </div>
      <p className={small}>{rt.license}. {data.approved} approved piece{data.approved === 1 ? '' : 's'} of code.</p>
      {data.waiting.map(w => (
        <div key={w.hash} className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
          <span>Waiting for your approval: {w.short}{w.nodes.length ? ` (in ${w.nodes.join(', ')})` : ''}</span>
          <pre className={style({font: 'code-sm', backgroundColor: 'gray-75', padding: 8, borderRadius: 'default', overflow: 'auto', maxHeight: 240})}>{w.preview}</pre>
          <div className={row}>
            <Button variant="accent" size="S" isPending={busy}
              onPress={() => act(() => post('/api/python/approve', {hash: w.hash, ok: true}), 'Approved: its nodes go on now.')}>
              Approve and run
            </Button>
            <Button variant="secondary" size="S" isPending={busy}
              onPress={() => act(() => post('/api/python/approve', {hash: w.hash, ok: false}), 'Refused: its nodes stay waiting.')}>
              Refuse
            </Button>
          </div>
        </div>
      ))}
    </Section>
  );
}

function PluginCard({p, reload}: {p: Plugin; reload: () => void}) {
  let act = async (what: Promise<unknown>, done: string) => {
    try {
      await what;
      ToastQueue.positive(done, {timeout: 4000});
      reload();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    }
  };
  return (
    <Section title={`${p.name} ${p.version}`} description={p.description || p.dir}
      actions={p.dir.includes('/plugins/') || p.dir.includes('\\plugins\\')
        ? <Button variant="secondary" size="S" onPress={() => act(del(`/api/plugins/${p.id}`), `Removed ${p.name}. It goes at the next start.`)}>Remove</Button>
        : undefined}>
      <ul className={style({margin: 0, paddingStart: 16})}>
        {p.nodes.map(n => (
          <li key={n.id}>
            <span className={style({font: 'ui', fontWeight: 'bold'})}>{n.title}</span>{' '}
            <span className={small}>{n.role} · {n.runs === 'wasm' ? 'runs in Fusion’s sandbox' : `runs the program ${n.program.join(' ')}`}</span>
          </li>
        ))}
      </ul>
      <p className={small}>Calls out to: {list(p.permissions.network)}</p>
      <div className={row}>
        {p.programs && (
          <Switch isSelected={p.programs_allowed}
            onChange={on => act(post(`/api/plugins/${p.id}/allow`, {programs: on}), on ? 'Its programs may run.' : 'Its programs won’t run.')}>
            Allow its programs (they run as you, outside the sandbox)
          </Switch>
        )}
        {p.hooks.length > 0 && (
          <Switch isSelected={p.hooks_on}
            onChange={on => act(post(`/api/plugins/${p.id}/hooks`, {on}), on ? 'Its hooks are on.' : 'Its hooks are off.')}>
            {`Run it on its own (${p.hooks.map(h => `${h.run} on ${h.on.join(', ')}`).join('; ')})`}
          </Switch>
        )}
      </div>
      {Object.keys(p.settings).length > 0 && (
        <div className={row}>
          {Object.entries(p.settings).map(([k, s]) => (
            <SettingField key={k} p={p} k={k} s={s}
              onSave={(key, v) => act(put(`/api/plugins/${p.id}/settings`, {[key]: v}), 'Saved. It applies at the next start.')} />
          ))}
        </div>
      )}
      {p.warnings.map(w => <p key={w} className={small}>{w}</p>)}
    </Section>
  );
}

export default function PluginsPage() {
  let {data, error, reload} = useApi<Listing>('/api/plugins');
  let offers = useApi<{plugins: Offer[]; failed: {source: string; why: string}[]}>('/api/plugins/available');
  let [asking, setAsking] = useState<{id: string; asks: Asks} | null>(null);
  if (error) {
    return <Page><ErrorNote error={error} onRetry={reload} /></Page>;
  }
  if (!data) {
    return <Loading />;
  }
  let install = async (id: string, approve: boolean) => {
    try {
      await post('/api/plugins/install', {id, approve});
      setAsking(null);
      ToastQueue.positive('Installed. Fusion takes it at its next start.', {timeout: 5000});
      reload();
      offers.reload();
    } catch (e: any) {
      if (e instanceof ApiError && e.status === 409 && e.data?.asks) {
        setAsking({id, asks: e.data.asks});
      } else {
        ToastQueue.negative(e.message);
      }
    }
  };
  return (
    <Page>
      <PageHeader before={<Breadcrumbs><Breadcrumb href="/settings">Settings</Breadcrumb><Breadcrumb>Plugins</Breadcrumb></Breadcrumbs>}
        title="Plugins"
        description={`Nodes others wrote, for your flows. They run inside Fusion’s sandbox and see only what each item hands them. Put a plugin's folder in ${data.dir}, or link one with fusion plugin link.`} />
      {data.plugins.length === 0 && <Empty title="No plugins yet">Install one below, or put a plugin’s folder in {data.dir}.</Empty>}
      {data.plugins.map(p => <PluginCard key={p.id} p={p} reload={reload} />)}
      <PythonSection />
      {data.refused.length > 0 && (
        <Section title="Not taken">
          {data.refused.map(r => <p key={r.dir} className={small}>{r.dir}: {r.why}</p>)}
        </Section>
      )}
      <Section title="Install" description="From the sources listed in plugins.json (none by default).">
        {asking && (
          <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
            <span>{asking.id} asks to call {list(asking.asks.network)}, run {list(asking.asks.programs)}, and run on {list(asking.asks.hooks)}.</span>
            <div className={row}>
              <Button variant="accent" onPress={() => install(asking!.id, true)}>Install</Button>
              <Button variant="secondary" onPress={() => setAsking(null)}>Not now</Button>
            </div>
          </div>
        )}
        {(offers.data?.plugins || []).map(o => (
          <div key={`${o.source}:${o.id}:${o.version}`} className={row}>
            <span>{o.name || o.id} {o.version}{o.installed ? ` (you have ${o.installed})` : ''}</span>
            <Button variant="secondary" size="S" isDisabled={o.installed === o.version} onPress={() => install(o.id, false)}>
              {o.installed ? 'Update' : 'Install'}
            </Button>
          </div>
        ))}
        {(offers.data?.failed || []).map(f => <p key={f.source} className={small}>{f.source} didn’t answer: {f.why}</p>)}
      </Section>
    </Page>
  );
}
