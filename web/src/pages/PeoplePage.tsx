// People: the voices Fusion tells apart across recordings, named by you or "Unknown N" until you do.
import {useState, useEffect} from 'react';
import {TableView, TableHeader, Column, TableBody, Row, Cell, type SortDescriptor, type Selection} from '@react-spectrum/s2/TableView';
import {ActionBar} from '@react-spectrum/s2/ActionBar';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Button} from '@react-spectrum/s2/Button';
import {Badge} from '@react-spectrum/s2/Badge';
import {Text} from '@react-spectrum/s2/Text';
import {SearchField} from '@react-spectrum/s2/SearchField';
import {Dialog, DialogContainer} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {Content} from '@react-spectrum/s2/Content';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {TextField} from '@react-spectrum/s2/TextField';
import {RadioGroup, Radio} from '@react-spectrum/s2/RadioGroup';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import Edit from '@react-spectrum/s2/icons/Edit';
import Delete from '@react-spectrum/s2/icons/Delete';
import Refresh from '@react-spectrum/s2/icons/Refresh';
import Group from '@react-spectrum/s2/icons/Group';
import {del, post, useApi} from '../api';
import {plural} from '../format';
import {navigate} from '../router';
import {Empty, ErrorNote, Page, PageHeader, Section} from '../components/Page';
import {usePeopleGraph, rankText} from '../people/PeopleGraph';

interface Voice {
  id: number;
  name: string;
  auto: number;
  speakers: number;
  files: number;
  minutes: number;
}

export function RenameDialog({name, onDone}: {name: string; onDone: (to: string) => void}) {
  let [to, setTo] = useState(name.startsWith('Unknown ') ? '' : name);
  return (
    <Dialog size="S">
      {({close}) => (
        <>
          <Heading slot="title">{name.startsWith('Unknown ') ? `Who is ${name}?` : `Rename ${name}`}</Heading>
          <Content>
            <TextField label="Name" value={to} onChange={setTo} autoFocus styles={style({width: 'full'})}
              description="If someone already has this name, the two become one person." />
          </Content>
          <ButtonGroup>
            <Button variant="secondary" onPress={close}>Cancel</Button>
            <Button variant="accent" isDisabled={!to.trim() || to.trim() === name} onPress={async () => {
              try {
                let r = await post(`/api/voices/${encodeURIComponent(name)}/rename`, {to: to.trim()});
                if (r.result === 'merged' && r.merge) {
                  ToastQueue.positive(`${name} is now part of ${to.trim()}`, {
                    timeout: 10000,
                    actionLabel: 'Undo',
                    shouldCloseOnAction: true,
                    onAction: async () => {
                      try {
                        let u = await post(`/api/merges/${r.merge}/undo`, {});
                        ToastQueue.info(`${u.name} is back, with ${plural(u.speakers, 'speaker')}`, {timeout: 4000});
                        window.dispatchEvent(new CustomEvent('fusion:voices'));
                      } catch (e: any) {
                        ToastQueue.negative(e.message);
                      }
                    }
                  });
                } else {
                  ToastQueue.positive(`Renamed to ${to.trim()}`, {timeout: 4000});
                }
                close();
                onDone(to.trim());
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

/** Merge people (ADR-093): the others become part of the one kept, with their voices, faces, tags, email addresses,
 * names and mentions; Undo (or Take out on the person's page) makes each their own person again. */
export function MergeDialog({people, onDone}: {people: Voice[]; onDone: () => void}) {
  // the one to keep: a name you gave over a voice still to name, then whoever talks most
  let best = [...people].sort((a, b) => (a.auto - b.auto) || (b.minutes - a.minutes))[0]?.name || '';
  let [into, setInto] = useState(best);
  let [busy, setBusy] = useState(false);
  let others = people.map(p => p.name).filter(n => n !== into);
  return (
    <Dialog size="S">
      {({close}) => (
        <>
          <Heading slot="title">Merge {plural(people.length, 'person', 'people')} into one</Heading>
          <Content>
            <RadioGroup label="Keep the name" value={into} onChange={setInto}>
              {people.map(p => <Radio key={p.name} value={p.name}>{p.name}{p.auto ? ' (still to name)' : ''}</Radio>)}
            </RadioGroup>
            <p className={style({font: 'body-sm', color: 'gray-700'})}>
              {others.join(', ')} become part of {into}: their recordings, faces, tags, email addresses, names and mentions. You can undo it, or take one out later on {into}'s page.
            </p>
          </Content>
          <ButtonGroup>
            <Button variant="secondary" onPress={close}>Cancel</Button>
            <Button variant="accent" isPending={busy} isDisabled={!into || !others.length} onPress={async () => {
              setBusy(true);
              try {
                let r = await post('/api/people/merge', {into, names: others});
                let ids: number[] = (r.merges || []).map((m: {id: number}) => m.id);
                ToastQueue.positive(`${others.join(', ')} ${others.length === 1 ? 'is' : 'are'} now part of ${into}`, {
                  timeout: 10000,
                  actionLabel: 'Undo',
                  shouldCloseOnAction: true,
                  onAction: async () => {
                    try {
                      for (let id of [...ids].reverse()) {
                        await post(`/api/merges/${id}/undo`, {});
                      }
                      ToastQueue.info(`${plural(ids.length, 'person', 'people')} back on their own`, {timeout: 4000});
                      window.dispatchEvent(new CustomEvent('fusion:voices'));
                    } catch (e: any) {
                      ToastQueue.negative(e.message);
                    }
                  }
                });
                close();
                onDone();
              } catch (e: any) {
                ToastQueue.negative(e.message);
              } finally {
                setBusy(false);
              }
            }}>Merge</Button>
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}

export default function PeoplePage() {
  let res = useApi<{voices: Voice[]; unnamed: {speakers: number; minutes: number}}>('/api/voices');
  let rules = useApi<{rules: {collection: number; name: string; action: string; scope: string; label: string; voice_names: string[]}[]}>('/api/voice-rules');
  let graph = usePeopleGraph();
  let [cluster, setCluster] = useState('all');
  let rulesOf = (n: string) => (rules.data?.rules || []).filter(r => r.voice_names.includes(n));
  useEffect(() => {
    let again = () => {
      res.reload();
      graph.reload();
    };
    window.addEventListener('fusion:voices', again);
    return () => window.removeEventListener('fusion:voices', again);
  }, [res.reload, graph.reload]);
  let [filter, setFilter] = useState('');
  let [sort, setSort] = useState<SortDescriptor>({column: 'minutes', direction: 'descending'});
  let [selected, setSelected] = useState<Selection>(new Set());
  let [renaming, setRenaming] = useState<string | null>(null);
  let [merging, setMerging] = useState<Voice[] | null>(null);
  let [busy, setBusy] = useState(false);
  let rows = (res.data?.voices || []).map(v => {
    let g = graph.byName.get(v.name);
    // Sort keys: people with no links (or not in the graph yet) go last.
    return {...v, place: g && g.links ? g.place : Number.MAX_SAFE_INTEGER, cluster: g?.cluster?.id ?? Number.MAX_SAFE_INTEGER};
  }).filter(v => v.name.toLowerCase().includes(filter.toLowerCase()))
    .filter(v => cluster === 'all' || String(v.cluster) === cluster).sort((a: any, b: any) => {
    let k = String(sort.column);
    let c = typeof a[k] === 'string' ? a[k].localeCompare(b[k]) : a[k] - b[k];
    return sort.direction === 'descending' ? -c : c;
  });
  return (
    <Page>
      <PageHeader title="People" description={res.data ? `${plural(res.data.voices.filter(v => !v.auto).length, 'named person', 'named people')}, ${plural(res.data.voices.filter(v => v.auto).length, 'voice')} still to name${res.data.unnamed.speakers ? `; ${plural(res.data.unnamed.speakers, 'speaker')} too brief to group` : ''}.` : undefined}
        actions={
          <Button variant="secondary" isPending={busy} onPress={async () => {
            setBusy(true);
            try {
              let r = await post('/api/voices/regroup');
              ToastQueue.positive(`Grouped again: ${r.linked ?? 0} matched, ${r.new ?? 0} new`, {timeout: 5000});
              res.reload();
            } finally {
              setBusy(false);
            }
          }}><Refresh /><Text>Group voices again</Text></Button>
        } />
      <ErrorNote error={res.error} onRetry={res.reload} />
      <Section attn="high" flush label="People">
      <div className="fu-secbar">
        <SearchField aria-label="Find a person" placeholder="Find a person" value={filter} onChange={setFilter} styles={style({width: 320})} />
        {!!graph.data?.clusters.length && (
          <Picker label="Cluster" labelPosition="side" value={cluster} onChange={k => setCluster(String(k))} styles={style({width: 320})}>
            <PickerItem id="all">All clusters</PickerItem>
            {graph.data.clusters.map(c => <PickerItem key={c.id} id={String(c.id)} textValue={c.name}>{`${c.name} (${c.size})`}</PickerItem>)}
          </Picker>
        )}
      </div>
      <TableView isQuiet aria-label="People" selectionMode="multiple" selectedKeys={selected} onSelectionChange={setSelected}
        sortDescriptor={sort} onSortChange={setSort} onAction={k => navigate(`/people/${encodeURIComponent(String(k))}`)}
        loadingState={res.loading ? 'loading' : 'idle'} styles={rows.length ? style({width: 'full'}) : style({width: 'full', height: 320})}
        renderActionBar={keys => {
          let names = keys === 'all' ? rows.map(r => r.name) : [...keys].map(String);
          return (
            <ActionBar>
              {names.length === 1 && <ActionButton onPress={() => setRenaming(names[0])}><Edit /><Text>Rename</Text></ActionButton>}
              {names.length > 1 && <ActionButton onPress={() => setMerging(rows.filter(r => names.includes(r.name)))}><Group /><Text>Merge</Text></ActionButton>}
              <ActionButton onPress={async () => {
                for (let n of names) {
                  await del(`/api/voices/${encodeURIComponent(n)}`);
                }
                setSelected(new Set());
                res.reload();
                ToastQueue.neutral(`Forgot ${plural(names.length, 'voice')} (their recordings stay)`, {timeout: 4000});
              }}><Delete /><Text>Forget the voice</Text></ActionButton>
            </ActionBar>
          );
        }}>
        <TableHeader>
          <Column id="name" isRowHeader allowsSorting minWidth={230}>Person</Column>
          <Column id="files" allowsSorting>Recordings</Column>
          <Column id="minutes" allowsSorting>Talks for</Column>
          <Column id="speakers" allowsSorting>Times found</Column>
          <Column id="place" allowsSorting>Rank</Column>
          <Column id="cluster" allowsSorting>Cluster</Column>
        </TableHeader>
        <TableBody items={rows.map(r => ({...r, id: r.name}))} renderEmptyState={() => <Empty title="No voices yet">Transcribe recordings with voices on (diarize) and they appear here.</Empty>}>
          {v => (
            <Row id={v.name} textValue={v.name}>
              <Cell>
                <span className={style({display: 'flex', gap: 8, alignItems: 'center'})}>
                  <span className={style({font: 'ui', fontWeight: 'bold'})}>{v.name}</span>
                  {!!v.auto && <span style={{flex: 'none'}}><Badge variant="notice" size="S">to name</Badge></span>}
                  {rulesOf(v.name).map(r => (
                    <Badge key={r.collection} variant={r.action === 'skip' ? 'negative' : 'positive'} size="S">
                      {r.action === 'skip' ? (r.scope === 'file' ? "don't transcribe" : 'parts left out') : (r.scope === 'file' ? 'transcribe' : 'transcribe their parts')}: {r.name}
                    </Badge>
                  ))}
                </span>
              </Cell>
              <Cell>{v.files}</Cell>
              <Cell>{v.minutes} min</Cell>
              <Cell>{v.speakers}</Cell>
              <Cell>{rankText(graph.byName.get(v.name))}</Cell>
              <Cell>{graph.byName.get(v.name)?.cluster?.name ?? ''}</Cell>
            </Row>
          )}
        </TableBody>
      </TableView>
      </Section>
      <DialogContainer onDismiss={() => setMerging(null)}>
        {merging && <MergeDialog people={merging} onDone={() => {
          setSelected(new Set());
          res.reload();
        }} />}
      </DialogContainer>
      <DialogContainer onDismiss={() => setRenaming(null)}>
        {renaming && <RenameDialog name={renaming} onDone={() => {
          setSelected(new Set());
          res.reload();
        }} />}
      </DialogContainer>
    </Page>
  );
}
