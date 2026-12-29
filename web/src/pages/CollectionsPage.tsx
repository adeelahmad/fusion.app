// Collections: anything you put together by hand, rules that pick it, or both.
import {useEffect, useState} from 'react';
import {TableView, TableHeader, Column, TableBody, Row, Cell, type SortDescriptor} from '@react-spectrum/s2/TableView';
import {Button} from '@react-spectrum/s2/Button';
import {Dialog, DialogTrigger} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {Content} from '@react-spectrum/s2/Content';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {TextField} from '@react-spectrum/s2/TextField';
import {Form} from '@react-spectrum/s2/Form';
import {Text} from '@react-spectrum/s2/Text';
import {Badge} from '@react-spectrum/s2/Badge';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import Add from '@react-spectrum/s2/icons/Add';
import CollectionIllustration from '@react-spectrum/s2/illustrations/linear/FolderOpen';
import {post, useApi, Collection} from '../api';
import {MentionArea} from '../mention/MentionArea';
import {unlinked} from '../mention/Said';
import {ago, date, hours} from '../format';
import {navigate} from '../router';
import {collectionsChanged} from '../App';
import {Empty, ErrorNote, Page, PageHeader, Section} from '../components/Page';
import {RuleBuilder} from '../components/RuleBuilder';
import {channel} from '../channel';
import {useIntent} from '../spotlight/intent';
import {TYPE} from '../search/model';
import {KINDS, countWords, Things} from '../collections/model';
import '../collections/collections.css';
import {Line} from '../shell/icons';

type Counts = Things['counts'];

export default function CollectionsPage() {
  let res = useApi<(Collection & {first?: number; last?: number})[]>('/api/collections');
  let kinds = useApi<{collections: Record<string, {count: number; counts: Counts}>}>('/api/collections/kinds');
  let holds = (id: number) => kinds.data?.collections[id] || {count: 0, counts: {}};
  let [sort, setSort] = useState<SortDescriptor>({column: 'name', direction: 'ascending'});
  // a phone: the name and how many (the rest of the columns would need sideways scrolling)
  let [narrow, setNarrow] = useState(() => window.matchMedia?.('(max-width: 640px)').matches ?? false);
  useEffect(() => {
    let mq = window.matchMedia?.('(max-width: 640px)');
    if (!mq) {
      return;
    }
    let change = () => setNarrow(mq.matches);
    mq.addEventListener('change', change);
    return () => mq.removeEventListener('change', change);
  }, []);
  let rows = [...(res.data || [])].sort((a: any, b: any) => {
    let k = String(sort.column);
    let x = k === 'members' && kinds.data ? holds(a.id).count : a[k] ?? '';
    let y = k === 'members' && kinds.data ? holds(b.id).count : b[k] ?? '';
    let c = typeof x === 'string' ? x.localeCompare(y) : x - y;
    return sort.direction === 'descending' ? -c : c;
  });
  return (
    <Page>
      <PageHeader title="Collections" description="Anything that belongs together: recordings, videos, pictures, documents, web pages, emails, people. Pick them by hand, let rules pick them, or both, then sort and arrange them your way."
        actions={<NewCollection />} />
      <ErrorNote error={res.error} onRetry={res.reload} />
      <Section attn="high" flush label="Your collections">
      <TableView isQuiet overflowMode="wrap" aria-label="Collections" sortDescriptor={sort} onSortChange={setSort} onAction={k => navigate(`/collections/${k}`)} styles={rows.length ? style({width: 'full'}) : style({width: 'full', height: 320})} loadingState={res.loading ? 'loading' : 'idle'}>
        <TableHeader>
          <Column id="name" isRowHeader allowsSorting minWidth={200}>Collection</Column>
          <Column id="members" allowsSorting minWidth={narrow ? 80 : 280}>What’s in it</Column>
          {!narrow && <Column id="seconds" allowsSorting>Length</Column>}
          {!narrow && <Column id="last" allowsSorting>Newest</Column>}
          {!narrow && <Column id="text">Rules</Column>}
          {!narrow && <Column id="updated" allowsSorting>Changed</Column>}
        </TableHeader>
        <TableBody items={rows} renderEmptyState={() => (
          <Empty title="No collections yet" illustration={<CollectionIllustration />}>Make one here, or save a search as a collection.</Empty>
        )}>
          {c => (
            <Row id={c.id} textValue={c.name}>
              <Cell>
                <div className={style({display: 'flex', flexDirection: 'column', gap: 2})}>
                  <span className={style({display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap'})}>
                    <span className={style({font: 'ui', fontWeight: 'bold'})}>{c.name}</span>
                    {(c.new || 0) > 0 && <Badge variant="accent" size="S">{`${c.new} new`}</Badge>}
                  </span>
                  {c.description && <span className={style({font: 'body-xs', color: 'neutral-subdued'})}>{unlinked(c.description)}</span>}
                </div>
              </Cell>
              <Cell textValue={countWords(holds(c.id).counts)}>{!kinds.data ? c.members.toLocaleString() : narrow ? holds(c.id).count.toLocaleString() : <Holds counts={holds(c.id).counts} />}</Cell>
              {!narrow && <Cell>{c.seconds ? hours(c.seconds) : ''}</Cell>}
              {!narrow && <Cell>{date(c.last)}</Cell>}
              {!narrow && <Cell>{c.error ? <Badge variant="negative" size="S">rules need fixing</Badge> : <code className={style({font: 'code-xs'})}>{c.text || 'picked by hand'}</code>}</Cell>}
              {!narrow && <Cell>{ago(c.updated)}</Cell>}
            </Row>
          )}
        </TableBody>
      </TableView>
      </Section>
    </Page>
  );
}

/** How many of each kind, each with its icon. */
function Holds({counts}: {counts: Counts}) {
  let has = KINDS.filter(([k]) => counts[k]);
  return has.length ? (
    <span className="fu-holds" role="img" aria-label={countWords(counts)} title={countWords(counts)}>
      {has.map(([k]) => <span key={k}><Line name={TYPE[k].icon} size={17} />{counts[k]!.toLocaleString()}</span>)}
    </span>
  ) : <span className={style({color: 'neutral-subdued'})}>Nothing yet</span>;
}

/** The New collection button and its dialog. */
export function NewCollection() {
  let [open, setOpen] = useState(false);
  useIntent(['new-collection'], () => setOpen(true));
  return (
    <DialogTrigger isOpen={open} onOpenChange={setOpen}>
      <Button variant="accent"><Add /><Text>New collection</Text></Button>
      <NewCollectionDialog />
    </DialogTrigger>
  );
}

/** Making a collection: a name, what it's for, and rules (or none: things picked by hand). */
export function NewCollectionDialog({onMade}: {
  /** What's done with it (a page of notes shows it); without this it opens. */
  onMade?: (c: {id: number; name: string}) => void;
}) {
  let [name, setName] = useState('');
  let [description, setDescription] = useState('');
  let [rules, setRules] = useState('');
  return (
    <Dialog size="L">
      {({close}) => (
        <>
          <Heading slot="title">New collection</Heading>
          <Content>
            <Form onSubmit={e => e.preventDefault()}>
              <TextField label="Name" value={name} onChange={setName} isRequired autoFocus
                description={name.trim() ? `In the side bar: #${channel(name)}` : undefined} />
              <MentionArea label="What it's for (optional)" value={description} onChange={setDescription} />
            </Form>
            <div className={style({marginTop: 16})}>
              <span className={style({font: 'heading-sm'})}>Rules (optional: leave empty to pick things by hand)</span>
              <RuleBuilder text="" onChange={t => setRules(t)} />
            </div>
          </Content>
          <ButtonGroup>
            <Button variant="secondary" onPress={close}>Cancel</Button>
            <Button variant="accent" isDisabled={!name.trim()} onPress={async () => {
              try {
                let c = await post('/api/collections', {name: name.trim(), description, text: rules || undefined});
                if (rules) {
                  await post(`/api/collections/${c.id}/things`, {action: 'rules', files: true});
                }
                collectionsChanged();
                close();
                if (onMade) {
                  onMade({id: c.id, name: name.trim()});
                } else {
                  navigate(`/collections/${c.id}`);
                }
              } catch (e: any) {
                ToastQueue.negative(e.message);
              }
            }}>Make it</Button>
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}
