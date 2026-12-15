// Marketplace (ADR-124): workflows and plugins other people shared, from the official registry and any the owner
// adds. Installing shows what a plugin asks for (the hosts it calls, the programs it runs, the events it hooks)
// before anything goes in; a workflow arrives off, for the owner to turn on. Publishing is on each flow's page.
import {useMemo, useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Badge} from '@react-spectrum/s2/Badge';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Content} from '@react-spectrum/s2/Content';
import {Dialog, DialogContainer} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {InlineAlert} from '@react-spectrum/s2/InlineAlert';
import {SearchField} from '@react-spectrum/s2/SearchField';
import {SegmentedControl, SegmentedControlItem} from '@react-spectrum/s2/SegmentedControl';
import {Text} from '@react-spectrum/s2/Text';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import AddIcon from '@react-spectrum/s2/icons/Add';
import DeleteIcon from '@react-spectrum/s2/icons/Delete';
import DownloadIcon from '@react-spectrum/s2/icons/Download';
import RefreshIcon from '@react-spectrum/s2/icons/Refresh';
import {ApiError, del, post, put, useApi} from '../api';
import {navigate} from '../router';
import {Empty, ErrorNote, Loading, Page, PageHeader, Section} from '../components/Page';

export interface Asks {network?: string[]; programs?: string[]; hooks?: string[]}

export interface MarketItem {
  kind: 'plugin' | 'workflow';
  id: string;
  name: string;
  version: string;
  description: string;
  author: {name?: string; github?: string} | null;
  tags: string[];
  registry: string;
  commit: string;
  nodes: string[];
  asks: Asks;
  bundles: string[];
  requires: string[];
  readme: string;
  problems: string[];
  installed: string | null;
}

interface RegistryView {name: string; url: string; title?: string; description?: string; ok: boolean; why?: string; count?: number}

interface MarketView {registries: RegistryView[]; items: MarketItem[]}

interface Approval {kind: string; id: string; name: string; version: string; plugins: {id: string; name: string; version: string; asks: Asks; before: Asks | null}[]}

function AsksList({asks}: {asks: Asks}) {
  let rows: [string, string[] | undefined][] = [
    ['Hosts it calls', asks.network],
    ['Programs it runs on this computer', asks.programs],
    ['Events it starts on', asks.hooks]
  ];
  return (
    <dl className="fu-facts">
      {rows.map(([label, list]) => (
        <div key={label}>
          <dt>{label}</dt>
          <dd>{list?.length ? list.map(x => <code key={x} style={{marginInlineEnd: 8}}>{x}</code>) : 'None'}</dd>
        </div>
      ))}
    </dl>
  );
}

function ItemCard({item, onInstall, busy}: {item: MarketItem; onInstall: (i: MarketItem) => void; busy: boolean}) {
  let blocked = item.problems.length > 0;
  return (
    <article className="fu-card" aria-label={`${item.name}, ${item.kind}`} style={{padding: 16, display: 'flex', flexDirection: 'column', gap: 8}}>
      <div style={{display: 'flex', alignItems: 'baseline', gap: 8, flexWrap: 'wrap'}}>
        <h3 className="fu-h3" style={{margin: 0}}>{item.name}</h3>
        <Badge variant={item.kind === 'workflow' ? 'informative' : 'neutral'} size="S">{item.kind === 'workflow' ? 'Workflow' : 'Plugin'}</Badge>
        {item.installed != null && <Badge variant="positive" size="S">{item.installed ? `Installed ${item.installed}` : 'Installed'}</Badge>}
      </div>
      <Text>{item.description || 'No description.'}</Text>
      <div className="fu-sub">
        {`${item.version ? `Version ${item.version}` : 'No version'}`}
        {item.author?.name ? ` · by ${item.author.name}` : ''}
        {` · ${item.registry}`}
        {item.kind === 'workflow' && item.bundles.length > 0 ? ` · bundles ${item.bundles.join(', ')}` : ''}
        {item.requires.length > 0 ? ` · needs ${item.requires.join(', ')}` : ''}
      </div>
      {item.tags.length > 0 && <div style={{display: 'flex', gap: 4, flexWrap: 'wrap'}}>{item.tags.map(t => <Badge key={t} variant="neutral" size="S">{t}</Badge>)}</div>}
      {blocked && (
        <InlineAlert variant="notice">
          <Heading>It can’t be installed here</Heading>
          <Content>{item.problems.join(' ')}</Content>
        </InlineAlert>
      )}
      <div style={{marginTop: 'auto'}}>
        <Button variant={item.installed != null ? 'secondary' : 'accent'} size="S" isDisabled={blocked} isPending={busy} onPress={() => onInstall(item)}>
          <DownloadIcon /><Text>{item.installed != null ? 'Install again' : 'Install'}</Text>
        </Button>
      </div>
    </article>
  );
}

function AddRegistry({onDone}: {onDone: () => void}) {
  let [name, setName] = useState('');
  let [url, setUrl] = useState('');
  let [error, setError] = useState<string | null>(null);
  let [busy, setBusy] = useState(false);
  let add = async () => {
    setBusy(true);
    setError(null);
    try {
      await post('/api/marketplace/registries', {name: name.trim(), url: url.trim()});
      ToastQueue.positive(`Added ${name.trim()}.`, {timeout: 5000});
      setName('');
      setUrl('');
      onDone();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <form onSubmit={e => {
      e.preventDefault();
      void add();
    }} style={{display: 'flex', gap: 8, alignItems: 'end', flexWrap: 'wrap'}}>
      <TextField label="Name" value={name} onChange={setName} description="Lower-case: team, mine" />
      <TextField label="Where it is" value={url} onChange={setUrl} description="github:owner/repo, an https .tar.gz, or a folder" styles={undefined} />
      <Button type="submit" variant="secondary" isPending={busy} isDisabled={!name.trim() || !url.trim()}><AddIcon /><Text>Add registry</Text></Button>
      {error && <div style={{flexBasis: '100%'}}><ErrorNote error={error} /></div>}
    </form>
  );
}

export default function MarketplacePage() {
  let [refresh, setRefresh] = useState(0);
  let {data, error, loading, reload} = useApi<MarketView>(`/api/marketplace${refresh ? `?refresh=${refresh}` : ''}`);
  let [kind, setKind] = useState<'all' | 'workflow' | 'plugin'>('all');
  let [q, setQ] = useState('');
  let [busy, setBusy] = useState<string | null>(null);
  let [approval, setApproval] = useState<{item: MarketItem; ask: Approval} | null>(null);
  let [exists, setExists] = useState<MarketItem | null>(null);

  let items = useMemo(() => {
    let words = q.trim().toLowerCase().split(/\s+/).filter(Boolean);
    return (data?.items ?? []).filter(i => kind === 'all' || i.kind === kind).filter(i => {
      let hay = `${i.name} ${i.id} ${i.description} ${i.tags.join(' ')} ${i.author?.name ?? ''}`.toLowerCase();
      return words.every(w => hay.includes(w));
    });
  }, [data, kind, q]);

  let install = async (item: MarketItem, approve = false, replace = false) => {
    setBusy(`${item.kind}:${item.id}`);
    try {
      let r = await post<{flow?: string | null}>('/api/marketplace/install', {registry: item.registry, kind: item.kind, id: item.id, approve, replace});
      setApproval(null);
      setExists(null);
      if (item.kind === 'workflow' && r.flow) {
        ToastQueue.positive(`Installed ${item.name}. It’s off: open it, look it over, then turn it on. Its plugins work after Fusion restarts.`, {
          actionLabel: 'Open', onAction: () => navigate(`/workflows/${encodeURIComponent(r.flow!)}/edit`), shouldCloseOnAction: true, timeout: 10000
        });
      } else {
        ToastQueue.positive(`Installed ${item.name}. Its nodes are on the canvas after Fusion restarts.`, {timeout: 8000});
      }
      reload();
    } catch (e) {
      if (e instanceof ApiError && e.status === 409 && e.data?.needs_approval) {
        setApproval({item, ask: e.data as Approval});
      } else if (e instanceof ApiError && e.status === 409 && e.data?.exists) {
        setExists(item);
      } else {
        ToastQueue.negative(e instanceof Error ? e.message : String(e), {timeout: 10000});
      }
    } finally {
      setBusy(null);
    }
  };

  let removeRegistry = async (name: string) => {
    try {
      await del(`/api/marketplace/registries/${encodeURIComponent(name)}`);
      ToastQueue.positive(`Removed ${name}. What you installed from it stays.`, {timeout: 6000});
      reload();
    } catch (e) {
      ToastQueue.negative(e instanceof Error ? e.message : String(e));
    }
  };

  return (
    <Page width="wide">
      <PageHeader
        title="Marketplace"
        description="Workflows and plugins people share. Install one, look it over, then turn it on. To share your own, open a workflow and choose Publish."
        actions={<ActionButton onPress={() => setRefresh(r => r + 1)} isPending={loading && refresh > 0}><RefreshIcon /><Text>Check for new</Text></ActionButton>} />
      <ErrorNote error={error} onRetry={reload} />
      {(data?.registries ?? []).filter(r => !r.ok).map(r => (
        <InlineAlert key={r.name} variant="notice">
          <Heading>{`${r.name} didn’t answer`}</Heading>
          <Content>{r.why}</Content>
        </InlineAlert>
      ))}
      <Section>
        <div style={{display: 'flex', gap: 12, alignItems: 'end', flexWrap: 'wrap'}}>
          <SearchField label="Find" value={q} onChange={setQ} />
          <SegmentedControl aria-label="Show" selectedKey={kind} onSelectionChange={k => setKind(k as typeof kind)}>
            <SegmentedControlItem id="all">All</SegmentedControlItem>
            <SegmentedControlItem id="workflow">Workflows</SegmentedControlItem>
            <SegmentedControlItem id="plugin">Plugins</SegmentedControlItem>
          </SegmentedControl>
        </div>
      </Section>
      {loading && !data ? <Loading /> : items.length === 0 ? (
        <Empty title={q ? 'Nothing matches' : 'Nothing here yet'}>
          {q ? 'Try other words.' : 'The registries offer nothing yet. Publish a workflow to be the first.'}
        </Empty>
      ) : (
        <div style={{display: 'grid', gridTemplateColumns: 'repeat(auto-fill, minmax(300px, 1fr))', gap: 16}}>
          {items.map(i => <ItemCard key={`${i.registry}:${i.kind}:${i.id}`} item={i} onInstall={x => void install(x)} busy={busy === `${i.kind}:${i.id}`} />)}
        </div>
      )}
      <Section title="Registries" description="Where Fusion looks. The official one is on for everyone; add your team’s or your own.">
        <ul className="fu-list" style={{listStyle: 'none', padding: 0}}>
          {(data?.registries ?? []).map(r => (
            <li key={r.name} style={{display: 'flex', gap: 8, alignItems: 'center', padding: '4px 0'}}>
              <b>{r.name}</b>
              <code>{r.url}</code>
              <span className="fu-sub">{r.ok ? `${r.count ?? 0} items` : 'didn’t answer'}</span>
              <span style={{flex: 1}} />
              <ActionButton size="S" isQuiet aria-label={`Remove ${r.name}`} onPress={() => void removeRegistry(r.name)}><DeleteIcon /></ActionButton>
            </li>
          ))}
        </ul>
        <AddRegistry onDone={reload} />
      </Section>
      <Section title="Publishing" description="To share a workflow, open it and choose Publish. Fusion opens a pull request on GitHub as you; once it’s merged, everyone can install it.">
        <GitHubSignIn />
      </Section>
      <DialogContainer onDismiss={() => setApproval(null)}>
        {approval && (
          <Dialog>
            {({close}) => (
              <>
                <Heading slot="title">{`Install ${approval.item.name}?`}</Heading>
                <Content>
                  <Text>{approval.item.kind === 'workflow'
                    ? 'It brings these plugins with it. Here is what each asks for. The workflow arrives off.'
                    : 'Here is what it asks for.'}</Text>
                  {approval.ask.plugins.map(p => (
                    <div key={p.id} style={{marginTop: 12}}>
                      <b>{`${p.name || p.id} ${p.version}`}</b>
                      {p.before && <span className="fu-sub"> (an update that asks for more than before)</span>}
                      <AsksList asks={p.asks} />
                    </div>
                  ))}
                  {approval.ask.plugins.some(p => p.asks.programs?.length) && (
                    <InlineAlert variant="notice" styles={undefined}>
                      <Content>Programs run only after you allow them in Settings › Plugins.</Content>
                    </InlineAlert>
                  )}
                </Content>
                <ButtonGroup>
                  <Button variant="secondary" onPress={close}>Cancel</Button>
                  <Button variant="accent" isPending={busy != null} onPress={() => void install(approval.item, true)}>Install</Button>
                </ButtonGroup>
              </>
            )}
          </Dialog>
        )}
      </DialogContainer>
      <DialogContainer onDismiss={() => setExists(null)}>
        {exists && (
          <Dialog>
            {({close}) => (
              <>
                <Heading slot="title">{`You already have a workflow called ${exists.id}`}</Heading>
                <Content><Text>Replacing it keeps your version in its history, so you can restore it.</Text></Content>
                <ButtonGroup>
                  <Button variant="secondary" onPress={close}>Cancel</Button>
                  <Button variant="accent" onPress={() => void install(exists, false, true)}>Replace it</Button>
                </ButtonGroup>
              </>
            )}
          </Dialog>
        )}
      </DialogContainer>
    </Page>
  );
}

/** The GitHub sign-in publishing uses (the Marketplace page, Publishing). */
export function GitHubSignIn() {
  let {data, reload} = useApi<{saved: boolean; gh: boolean; signed_in: boolean}>('/api/marketplace/github');
  let [token, setToken] = useState('');
  let save = async (t: string | null) => {
    try {
      await put('/api/marketplace/github', {token: t});
      setToken('');
      ToastQueue.positive(t ? 'Saved. Publish opens pull requests as you.' : 'Taken away.', {timeout: 5000});
      reload();
    } catch (e) {
      ToastQueue.negative(e instanceof Error ? e.message : String(e));
    }
  };
  return (
    <div style={{display: 'flex', flexDirection: 'column', gap: 8}}>
      <Text>{data?.signed_in
        ? data.saved ? 'Signed in with a saved token.' : 'Signed in through GitHub’s command line (gh).'
        : 'Not signed in. Publishing needs a GitHub token with the public_repo scope.'}</Text>
      <div style={{display: 'flex', gap: 8, alignItems: 'end'}}>
        <TextField label="GitHub token" type="password" value={token} onChange={setToken} />
        <Button variant="secondary" isDisabled={!token.trim()} onPress={() => void save(token.trim())}>Save</Button>
        {data?.saved && <Button variant="secondary" onPress={() => void save(null)}>Take away</Button>}
      </div>
    </div>
  );
}
