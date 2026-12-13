// Sandboxes: the microVMs Fusion runs things in (the chat's shell, exec.cli, the agent's shell, Label Studio,
// OpenRefine, speech fine-tuning), laid out as a container app does it: the VMs with what started each, CPU,
// memory, uptime and logs; the images pulled, with their size and when last used; and the disk they take, with
// one button that clears what nothing needs (the owner's disk is often tight).
import {useEffect, useMemo, useState} from 'react';
import {TableView, TableHeader, Column, TableBody, Row, Cell, type SortDescriptor} from '@react-spectrum/s2/TableView';
import {Tab, TabList, TabPanel, Tabs} from '@react-spectrum/s2/Tabs';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Button} from '@react-spectrum/s2/Button';
import {Badge} from '@react-spectrum/s2/Badge';
import {Dialog, DialogContainer} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {Content} from '@react-spectrum/s2/Content';
import {InlineAlert} from '@react-spectrum/s2/InlineAlert';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {Meter} from '@react-spectrum/s2/Meter';
import {SegmentedControl, SegmentedControlItem} from '@react-spectrum/s2/SegmentedControl';
import {StatusLight} from '@react-spectrum/s2/StatusLight';
import {Text} from '@react-spectrum/s2/Text';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import PlayIcon from '@react-spectrum/s2/icons/Play';
import StopIcon from '@react-spectrum/s2/icons/StopProcessing';
import RefreshIcon from '@react-spectrum/s2/icons/Refresh';
import DeleteIcon from '@react-spectrum/s2/icons/Delete';
import LogsIcon from '@react-spectrum/s2/icons/ViewList';
import DownloadIcon from '@react-spectrum/s2/icons/Download';
import BrushIcon from '@react-spectrum/s2/icons/Brush';
import EmptyIllustration from '@react-spectrum/s2/illustrations/linear/NoElements';
import {api, del, post, put, qs, useApi} from '../api';
import {ago, duration, size} from '../format';
import {navigate} from '../router';
import {Empty, ErrorNote, Facts, Page, PageHeader, Section} from '../components/Page';

export interface SandboxVm {
  name: string;
  status: 'created' | 'starting' | 'running' | 'stopping' | 'paused' | 'stopped' | 'crashed' | 'unknown';
  by: 'chat' | 'flow' | 'tool' | 'other' | string;
  what: string;
  chat: string | null;
  run: string | null;
  node: string | null;
  resource: string | null;
  image: string;
  cpus: number | null;
  memory_mib: number | null;
  created: number | null;
  updated: number | null;
  error: string | null;
  uptime_s: number | null;
  cpu_percent: number | null;
  memory_bytes: number | null;
  memory_limit_bytes: number | null;
  disk_bytes: number | null;
}

export interface SandboxImage {
  reference: string;
  size_bytes: number | null;
  last_used: number | null;
  created: number | null;
  layers: number;
  digest: string | null;
  in_use: boolean;
}

interface Category {count: number | null; bytes: number | null; reclaimable_bytes: number | null}

export interface SandboxesView {
  available: boolean;
  message?: string;
  sandboxes: SandboxVm[];
  images: SandboxImage[];
  disk: null | {home: string | null; free_bytes: number | null; total_bytes?: number; error?: string;
    images?: Category; sandboxes?: Category; snapshots?: Category; volumes?: Category};
  pulls: {image: string; state: 'pulling' | 'done' | 'failed'; message: string; at: number}[];
  errors?: string[];
  cleanup?: {keep_days: number; default_keep_days: number; last: null | {at: number; removed: string[]; error?: string}};
}

const BY: Record<string, string> = {chat: 'Chat', flow: 'Workflow', tool: 'Tool', other: 'Not Fusion'};
const row = style({display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap'});
const sub = style({font: 'body-xs', color: 'neutral-subdued'});
const logBox = style({font: 'code-xs', whiteSpace: 'pre-wrap', overflow: 'auto', maxHeight: 480, minHeight: 120,
  padding: 12, borderRadius: 'default', backgroundColor: 'gray-100', margin: 0});

function statusLight(s: SandboxVm['status']) {
  switch (s) {
    case 'running': return <StatusLight variant="positive">Running</StatusLight>;
    case 'starting': return <StatusLight variant="notice">Starting</StatusLight>;
    case 'stopping': return <StatusLight variant="notice">Stopping</StatusLight>;
    case 'paused': return <StatusLight variant="notice">Paused</StatusLight>;
    case 'crashed': return <StatusLight variant="negative">Crashed</StatusLight>;
    case 'created': return <StatusLight variant="neutral">Created</StatusLight>;
    case 'stopped': return <StatusLight variant="neutral">Stopped</StatusLight>;
    default: return <StatusLight variant="neutral">Unknown</StatusLight>;
  }
}

const live = (s: SandboxVm) => s.status === 'running' || s.status === 'starting' || s.status === 'stopping' || s.status === 'paused';

/** Where a VM came from, as a link when there is one to follow. */
function StartedBy({s}: {s: SandboxVm}) {
  let go = (href: string) => (e: React.MouseEvent) => { e.preventDefault(); navigate(href); };
  let link = s.run ? `/workflows/runs/${encodeURIComponent(s.run)}` : s.chat ? `/ask?chat=${encodeURIComponent(s.chat)}` : null;
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 2})}>
      <span className={row}>
        <Badge variant={s.by === 'other' ? 'neutral' : s.by === 'chat' ? 'informative' : s.by === 'flow' ? 'indigo' : 'purple'} size="S">{BY[s.by] || s.by}</Badge>
        {link ? <a href={link} onClick={go(link)}>{s.what}</a> : <span>{s.what}</span>}
      </span>
      {s.resource && <a className={sub} href={`/resource/x${s.resource}`} onClick={go(`/resource/x${s.resource}`)}>file x{s.resource}</a>}
    </div>
  );
}

function Logs({name, onClose}: {name: string; onClose: () => void}) {
  let res = useApi<{entries: {at: number; source: string; text: string}[]}>(`/api/sandboxes/${encodeURIComponent(name)}/logs${qs({tail: 500})}`);
  let text = (res.data?.entries || []).map(e => e.text).join('');
  return (
    <Dialog size="XL" isDismissible>
      <Heading>{name}: logs</Heading>
      <Content>
        {res.error ? <ErrorNote error={res.error} onRetry={res.reload} /> : (
          <>
            <div className={row}>
              <Text>{res.loading ? 'Loading…' : `The last ${res.data?.entries.length || 0} entries its commands printed.`}</Text>
              <ActionButton size="S" onPress={res.reload}><RefreshIcon /><Text>Refresh</Text></ActionButton>
              <ActionButton size="S" onPress={onClose}><Text>Close</Text></ActionButton>
            </div>
            <pre className={logBox}>{text || (res.loading ? '' : 'Nothing printed yet.')}</pre>
          </>
        )}
      </Content>
    </Dialog>
  );
}

function SandboxTable({view, act, busy, onLogs}: {view: SandboxesView; act: (s: SandboxVm, verb: 'stop' | 'start' | 'restart' | 'delete') => void; busy: Record<string, string>; onLogs: (name: string) => void}) {
  let [show, setShow] = useState<'all' | 'running' | 'stopped'>('all');
  let [sort, setSort] = useState<SortDescriptor>({column: 'status', direction: 'ascending'});
  let rows = useMemo(() => {
    let list = view.sandboxes.filter(s => show === 'all' || (show === 'running' ? live(s) : !live(s)));
    let dir = sort.direction === 'descending' ? -1 : 1;
    let key = (s: SandboxVm): number | string => {
      switch (sort.column) {
        case 'name': return s.name;
        case 'by': return `${s.by} ${s.what}`;
        case 'cpu': return s.cpu_percent ?? -1;
        case 'memory': return s.memory_bytes ?? -1;
        case 'disk': return s.disk_bytes ?? -1;
        case 'when': return live(s) ? -(s.uptime_s ?? 0) : -(s.updated ?? 0);
        default: return `${live(s) ? 0 : 1} ${String(1e12 - (s.updated ?? 0)).padStart(14, '0')}`;
      }
    };
    return [...list].sort((a, b) => (key(a) < key(b) ? -1 : key(a) > key(b) ? 1 : 0) * dir);
  }, [view.sandboxes, show, sort]);
  let running = view.sandboxes.filter(live).length;
  return (
    <>
      <div className={style({display: 'flex', gap: 12, alignItems: 'center', flexWrap: 'wrap', marginBottom: 8})}>
        <SegmentedControl aria-label="Show" selectedKey={show} onSelectionChange={k => setShow(k as typeof show)}>
          <SegmentedControlItem id="all">{`All (${view.sandboxes.length})`}</SegmentedControlItem>
          <SegmentedControlItem id="running">{`Running (${running})`}</SegmentedControlItem>
          <SegmentedControlItem id="stopped">{`Stopped (${view.sandboxes.length - running})`}</SegmentedControlItem>
        </SegmentedControl>
      </div>
      <TableView isQuiet overflowMode="wrap" aria-label="Sandboxes" sortDescriptor={sort} onSortChange={setSort}
        styles={rows.length ? style({width: 'full'}) : style({width: 'full', height: 280})}>
        <TableHeader>
          <Column id="status" allowsSorting width={120}>Status</Column>
          <Column id="name" isRowHeader allowsSorting minWidth={200}>Sandbox</Column>
          <Column id="by" allowsSorting minWidth={200}>Started by</Column>
          <Column id="cpu" allowsSorting width={80}>CPU</Column>
          <Column id="memory" allowsSorting width={140}>Memory</Column>
          <Column id="disk" allowsSorting width={90}>Disk</Column>
          <Column id="when" allowsSorting width={130}>Up / last used</Column>
          <Column id="actions" width={190}>Actions</Column>
        </TableHeader>
        <TableBody items={rows} renderEmptyState={() => (
          <Empty title={show === 'all' ? 'No sandboxes yet' : `No ${show} sandboxes`} illustration={<EmptyIllustration />}>
            A sandbox appears here the first time the chat's shell, a workflow's command or a tool runs in one.
          </Empty>
        )}>
          {s => (
            <Row id={s.name} textValue={s.name}>
              <Cell>{statusLight(s.status)}</Cell>
              <Cell>
                <div className={style({display: 'flex', flexDirection: 'column', gap: 2})}>
                  <span className={style({font: 'ui', fontWeight: 'bold', overflowWrap: 'anywhere'})}>{s.name}</span>
                  <span className={sub}>{s.image || 'no image'}{s.cpus ? ` · ${s.cpus} CPU` : ''}{s.memory_mib ? ` · ${size(s.memory_mib * 1024 * 1024)}` : ''}</span>
                  {s.error && s.status === 'crashed' && <span className={style({font: 'body-xs', color: 'negative'})}>{s.error}</span>}
                </div>
              </Cell>
              <Cell><StartedBy s={s} /></Cell>
              <Cell>{s.cpu_percent != null ? `${s.cpu_percent.toFixed(0)}%` : '–'}</Cell>
              <Cell>{s.memory_bytes != null ? `${size(s.memory_bytes)}${s.memory_limit_bytes ? ` / ${size(s.memory_limit_bytes)}` : ''}` : '–'}</Cell>
              <Cell>{s.disk_bytes != null ? size(s.disk_bytes) : '–'}</Cell>
              <Cell>{live(s) ? (s.uptime_s != null ? `up ${duration(s.uptime_s)}` : 'running') : ago(s.updated) || '–'}</Cell>
              <Cell>
                <div className={style({display: 'flex', gap: 4})}>
                  {live(s)
                    ? <ActionButton size="S" isQuiet aria-label={`Stop ${s.name}`} isPending={busy[s.name] === 'stop'} onPress={() => act(s, 'stop')}><StopIcon /></ActionButton>
                    : <ActionButton size="S" isQuiet aria-label={`Start ${s.name}`} isPending={busy[s.name] === 'start'} isDisabled={s.by === 'tool'} onPress={() => act(s, 'start')}><PlayIcon /></ActionButton>}
                  <ActionButton size="S" isQuiet aria-label={`Restart ${s.name}`} isPending={busy[s.name] === 'restart'} isDisabled={s.status !== 'running' || s.by === 'tool'} onPress={() => act(s, 'restart')}><RefreshIcon /></ActionButton>
                  <ActionButton size="S" isQuiet aria-label={`Logs of ${s.name}`} onPress={() => onLogs(s.name)}><LogsIcon /></ActionButton>
                  <ActionButton size="S" isQuiet aria-label={`Remove ${s.name}`} isPending={busy[s.name] === 'delete'} onPress={() => act(s, 'delete')}><DeleteIcon /></ActionButton>
                </div>
              </Cell>
            </Row>
          )}
        </TableBody>
      </TableView>
    </>
  );
}

function ImageTable({view, reload}: {view: SandboxesView; reload: () => void}) {
  let [ref, setRef] = useState('');
  let [busy, setBusy] = useState<Record<string, boolean>>({});
  let [sort, setSort] = useState<SortDescriptor>({column: 'size', direction: 'descending'});
  let pulling = view.pulls.filter(p => p.state === 'pulling');
  let rows = useMemo(() => {
    let dir = sort.direction === 'descending' ? -1 : 1;
    let key = (i: SandboxImage): number | string => sort.column === 'reference' ? i.reference
      : sort.column === 'used' ? (i.last_used ?? 0) : (i.size_bytes ?? 0);
    return [...view.images].sort((a, b) => (key(a) < key(b) ? -1 : key(a) > key(b) ? 1 : 0) * dir);
  }, [view.images, sort]);
  let pull = async () => {
    let image = ref.trim();
    if (!image) {
      return;
    }
    try {
      await post('/api/sandboxes/images/pull', {image});
      ToastQueue.info(`Pulling ${image}…`, {timeout: 3000});
      setRef('');
      reload();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    }
  };
  let remove = async (i: SandboxImage) => {
    setBusy(b => ({...b, [i.reference]: true}));
    try {
      await post('/api/sandboxes/images/remove', {image: i.reference});
      ToastQueue.positive(`Removed ${i.reference}${i.size_bytes ? `, ${size(i.size_bytes)} freed` : ''}. Pull it again any time.`, {timeout: 5000});
    } catch (e: any) {
      ToastQueue.negative(e.message);
    } finally {
      setBusy(b => ({...b, [i.reference]: false}));
      reload();
    }
  };
  return (
    <>
      <form className={style({display: 'flex', gap: 8, alignItems: 'end', flexWrap: 'wrap', marginBottom: 12})} onSubmit={e => { e.preventDefault(); pull(); }}>
        <TextField label="Pull an image" placeholder="alpine:3.22 or ghcr.io/owner/name:tag" value={ref} onChange={setRef}
          styles={style({flexGrow: 1, minWidth: 260, maxWidth: 520})} />
        <Button type="submit" variant="secondary" isDisabled={!ref.trim()}><DownloadIcon /><Text>Pull</Text></Button>
      </form>
      {pulling.length > 0 && <Text>{`Pulling ${pulling.map(p => p.image).join(', ')}…`}</Text>}
      {view.pulls.filter(p => p.state === 'failed').map(p => (
        <InlineAlert key={p.image} variant="negative" styles={style({marginBottom: 8})}>
          <Heading>{`${p.image} couldn't be pulled`}</Heading>
          <Content>{p.message}</Content>
        </InlineAlert>
      ))}
      <TableView isQuiet overflowMode="wrap" aria-label="Images" sortDescriptor={sort} onSortChange={setSort}
        styles={rows.length ? style({width: 'full'}) : style({width: 'full', height: 240})}>
        <TableHeader>
          <Column id="reference" isRowHeader allowsSorting minWidth={260}>Image</Column>
          <Column id="size" allowsSorting width={110}>Size</Column>
          <Column id="used" allowsSorting width={140}>Last used</Column>
          <Column id="state" width={110}>In use</Column>
          <Column id="actions" width={80}>Actions</Column>
        </TableHeader>
        <TableBody items={rows.map(r => ({...r, id: r.reference}))} renderEmptyState={() => (
          <Empty title="No images pulled" illustration={<EmptyIllustration />}>An image is fetched the first time a sandbox needs it, or pull one above.</Empty>
        )}>
          {i => (
            <Row id={i.reference} textValue={i.reference}>
              <Cell>
                <div className={style({display: 'flex', flexDirection: 'column', gap: 2})}>
                  <span className={style({font: 'ui', fontWeight: 'bold', overflowWrap: 'anywhere'})}>{i.reference}</span>
                  {i.digest && <span className={sub}>{i.digest.slice(0, 19)} · {i.layers} layers</span>}
                </div>
              </Cell>
              <Cell>{size(i.size_bytes) || '–'}</Cell>
              <Cell>{ago(i.last_used) || 'never'}</Cell>
              <Cell>{i.in_use ? <Badge variant="informative" size="S">in use</Badge> : <Badge variant="neutral" size="S">unused</Badge>}</Cell>
              <Cell>
                <ActionButton size="S" isQuiet aria-label={`Remove ${i.reference}`} isPending={!!busy[i.reference]} isDisabled={i.in_use} onPress={() => remove(i)}><DeleteIcon /></ActionButton>
              </Cell>
            </Row>
          )}
        </TableBody>
      </TableView>
    </>
  );
}

const KEEP = [[0, 'Never'], [1, 'After 1 day'], [3, 'After 3 days'], [7, 'After a week'], [30, 'After a month']] as const;

/** The automatic clean-up: how long a stopped sandbox may sit unused before it's removed. */
function AutoCleanup({view, reload}: {view: SandboxesView; reload: () => void}) {
  let c = view.cleanup;
  if (!c) {
    return null;
  }
  let keys = KEEP.map(([d]) => d as number);
  let options = keys.includes(c.keep_days) ? KEEP : [...KEEP, [c.keep_days, `After ${c.keep_days} days`] as const];
  let save = async (days: number) => {
    try {
      await put('/api/sandboxes/settings', {keep_days: days});
      ToastQueue.positive(days ? `Stopped sandboxes unused for ${days === 1 ? 'a day' : `${days} days`} are removed by themselves.` : 'Stopped sandboxes are kept until you remove them.', {timeout: 4000});
    } catch (e: any) {
      ToastQueue.negative(e.message);
    } finally {
      reload();
    }
  };
  let last = c.last;
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 4})}>
      <Picker label="Remove stopped sandboxes by themselves" selectedKey={String(c.keep_days)}
        onSelectionChange={k => save(Number(k))} styles={style({width: 240})}>
        {options.map(([d, label]) => <PickerItem key={d} id={String(d)}>{label}</PickerItem>)}
      </Picker>
      <span className={sub}>
        {`Checked every hour; only Fusion's own sandboxes that aren't running. "Run a command" sandboxes are removed as soon as their command ends.`}
        {last ? ` Last check ${ago(last.at)}: ${last.error ? last.error : `${last.removed.length} removed`}.` : ''}
      </span>
    </div>
  );
}

function DiskPanel({view, cleaning, cleanUp, reload}: {view: SandboxesView; cleaning: boolean; cleanUp: () => void; reload: () => void}) {
  let d = view.disk;
  if (!d) {
    return <Text>The sandbox's disk use isn't known yet.</Text>;
  }
  let cats: [string, Category | undefined][] = [['Images', d.images], ['Sandboxes', d.sandboxes], ['Snapshots', d.snapshots], ['Volumes', d.volumes]];
  let stopped = view.sandboxes.filter(s => !live(s) && s.by !== 'other');
  let unused = view.images.filter(i => !i.in_use);
  let reclaim = stopped.reduce((n, s) => n + (s.disk_bytes || 0), 0) + unused.reduce((n, i) => n + (i.size_bytes || 0), 0);
  let used = d.total_bytes || 0;
  let free = d.free_bytes || 0;
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 16, maxWidth: 720})}>
      {d.error && <InlineAlert variant="notice"><Heading>Disk use couldn't be read</Heading><Content>{d.error}</Content></InlineAlert>}
      {free + used > 0 && (
        <Meter label="Sandboxes on this disk" value={used} maxValue={used + free}
          valueLabel={`${size(used)} used by sandboxes · ${size(free)} free`}
          variant={free < 5 * 1024 ** 3 ? 'notice' : 'informative'} styles={style({width: 'full'})} />
      )}
      <Facts items={cats.map(([label, c]) => [label, c ? `${size(c.bytes) || '0 B'}${c.count != null ? ` · ${c.count}` : ''}${c.reclaimable_bytes ? ` (${size(c.reclaimable_bytes)} reclaimable)` : ''}` : '–'])} />
      <div className={row}>
        <Button variant="accent" isPending={cleaning} isDisabled={!stopped.length && !unused.length} onPress={cleanUp}>
          <BrushIcon /><Text>Clean up</Text>
        </Button>
        <Text>{stopped.length || unused.length
          ? `Removes ${stopped.length} stopped sandbox${stopped.length === 1 ? '' : 'es'} and ${unused.length} unused image${unused.length === 1 ? '' : 's'} (about ${size(reclaim) || '0 B'}). They come back by themselves when next needed.`
          : 'Nothing to clean up: every sandbox is running and every image is in use.'}</Text>
      </div>
      <AutoCleanup view={view} reload={reload} />
      {d.home && <span className={sub}>{`Kept in ${d.home}`}</span>}
    </div>
  );
}

export default function SandboxesPage() {
  let res = useApi<SandboxesView>('/api/sandboxes');
  let [busy, setBusy] = useState<Record<string, string>>({});
  let [logs, setLogs] = useState<string | null>(null);
  let [cleaning, setCleaning] = useState(false);
  let view = res.data;
  // live numbers: refresh every 3 s while something runs or pulls, else every 15 s
  let active = !!view && (view.sandboxes.some(live) || view.pulls.some(p => p.state === 'pulling'));
  useEffect(() => {
    let t = window.setInterval(res.reload, active ? 3000 : 15000);
    return () => window.clearInterval(t);
  }, [active, res.reload]);

  let act = async (s: SandboxVm, verb: 'stop' | 'start' | 'restart' | 'delete') => {
    setBusy(b => ({...b, [s.name]: verb}));
    let path = `/api/sandboxes/${encodeURIComponent(s.name)}`;
    try {
      if (verb === 'delete') {
        await del(path);
        ToastQueue.positive(`Removed ${s.name}${s.disk_bytes ? `, ${size(s.disk_bytes)} freed` : ''}. It's made again when next needed.`, {timeout: 5000});
      } else {
        await api(`${path}/${verb}`, {method: 'POST', body: {}});
        ToastQueue.positive(`${s.name}: ${verb === 'stop' ? 'stopped' : verb === 'start' ? 'started' : 'restarted'}`, {timeout: 3000});
      }
    } catch (e: any) {
      ToastQueue.negative(e.message);
    } finally {
      setBusy(b => {
        let n = {...b};
        delete n[s.name];
        return n;
      });
      res.reload();
    }
  };

  let cleanUp = async () => {
    setCleaning(true);
    try {
      let r = await post<{removed: string[]; images_removed: number; freed_bytes: number | null}>('/api/sandboxes/prune', {sandboxes: true, images: true});
      ToastQueue.positive(`Removed ${r.removed.length} sandbox${r.removed.length === 1 ? '' : 'es'} and ${r.images_removed} image${r.images_removed === 1 ? '' : 's'}${r.freed_bytes ? `: ${size(r.freed_bytes)} freed` : ''}.`, {timeout: 6000});
    } catch (e: any) {
      ToastQueue.negative(e.message);
    } finally {
      setCleaning(false);
      res.reload();
    }
  };

  let d = view?.disk;
  return (
    <Page width="full">
      <PageHeader title="Sandboxes"
        description="The VMs Fusion runs commands and tools in: the chat's shell, workflow commands, the agent's shell, Label Studio, OpenRefine and fine-tuning. Nothing here touches your files; a removed sandbox or image comes back by itself when it's next needed."
        actions={view?.available ? (
          <div className={row}>
            {d?.total_bytes != null && <Text>{`${size(d.total_bytes)} used${d.free_bytes != null ? ` · ${size(d.free_bytes)} free` : ''}`}</Text>}
            <Button variant="secondary" isPending={cleaning} onPress={cleanUp}><BrushIcon /><Text>Clean up</Text></Button>
          </div>
        ) : undefined} />
      {res.error && !view && <ErrorNote error={res.error} onRetry={res.reload} />}
      {view && !view.available && (
        <InlineAlert variant="informative"><Heading>No sandbox in this build</Heading><Content>{view.message}</Content></InlineAlert>
      )}
      {view?.errors?.map(e => <InlineAlert key={e} variant="notice" styles={style({marginBottom: 12})}><Heading>Partly read</Heading><Content>{e}</Content></InlineAlert>)}
      {view?.available && (
        <Section title="" flush>
          <Tabs aria-label="Sandboxes" defaultSelectedKey="sandboxes">
            <TabList>
              <Tab id="sandboxes">{`Sandboxes (${view.sandboxes.length})`}</Tab>
              <Tab id="images">{`Images (${view.images.length})`}</Tab>
              <Tab id="disk">Disk</Tab>
            </TabList>
            <TabPanel id="sandboxes"><SandboxTable view={view} act={act} busy={busy} onLogs={setLogs} /></TabPanel>
            <TabPanel id="images"><ImageTable view={view} reload={res.reload} /></TabPanel>
            <TabPanel id="disk"><DiskPanel view={view} cleaning={cleaning} cleanUp={cleanUp} reload={res.reload} /></TabPanel>
          </Tabs>
        </Section>
      )}
      <DialogContainer onDismiss={() => setLogs(null)}>
        {logs && <Logs name={logs} onClose={() => setLogs(null)} />}
      </DialogContainer>
    </Page>
  );
}
