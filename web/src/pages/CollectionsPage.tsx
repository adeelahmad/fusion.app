// Collections: hand-picked recordings, rules that pick them, or both.
import {useEffect, useState} from 'react';
import {TableView, TableHeader, Column, TableBody, Row, Cell, type SortDescriptor} from '@react-spectrum/s2/TableView';
import {Button} from '@react-spectrum/s2/Button';
import {Dialog, DialogTrigger} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {Content} from '@react-spectrum/s2/Content';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {TextField} from '@react-spectrum/s2/TextField';
import {TextArea} from '@react-spectrum/s2/TextArea';
import {Form} from '@react-spectrum/s2/Form';
import {Text} from '@react-spectrum/s2/Text';
import {Badge} from '@react-spectrum/s2/Badge';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import Add from '@react-spectrum/s2/icons/Add';
import CollectionIllustration from '@react-spectrum/s2/illustrations/linear/FolderOpen';
import {post, useApi, Collection} from '../api';
import {ago, date, hours} from '../format';
import {navigate} from '../router';
import {collectionsChanged} from '../App';
import {Empty, ErrorNote, Page, PageHeader, Section} from '../components/Page';
import {RuleBuilder} from '../components/RuleBuilder';
import {channel} from '../channel';
import {useIntent} from '../spotlight/intent';

export default function CollectionsPage() {
  let res = useApi<(Collection & {first?: number; last?: number})[]>('/api/collections');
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
    let x = a[k] ?? '';
    let y = b[k] ?? '';
    let c = typeof x === 'string' ? x.localeCompare(y) : x - y;
    return sort.direction === 'descending' ? -c : c;
  });
  return (
    <Page>
      <PageHeader title="Collections" description="Recordings that belong together: picked by hand, picked by rules, or both. Rules keep a collection up to date by themselves."
        actions={<NewCollection />} />
      <ErrorNote error={res.error} onRetry={res.reload} />
      <Section attn="high" flush label="Your collections">
      <TableView isQuiet aria-label="Collections" sortDescriptor={sort} onSortChange={setSort} onAction={k => navigate(`/collections/${k}`)} styles={rows.length ? style({width: 'full'}) : style({width: 'full', height: 320})} loadingState={res.loading ? 'loading' : 'idle'}>
        <TableHeader>
          <Column id="name" isRowHeader allowsSorting minWidth={200}>Collection</Column>
          <Column id="members" allowsSorting>Recordings</Column>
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
                  {c.description && <span className={style({font: 'body-xs', color: 'neutral-subdued'})}>{c.description}</span>}
                </div>
              </Cell>
              <Cell>{c.members.toLocaleString()}</Cell>
              {!narrow && <Cell>{hours(c.seconds)}</Cell>}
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

/** Making a collection: a name, what it's for, and rules (or none: recordings picked by hand). */
export function NewCollectionDialog() {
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
              <TextArea label="What it's for (optional)" value={description} onChange={setDescription} />
            </Form>
            <div className={style({marginTop: 16})}>
              <span className={style({font: 'heading-sm'})}>Rules (optional: leave empty to pick recordings by hand)</span>
              <RuleBuilder text="" onChange={t => setRules(t)} />
            </div>
          </Content>
          <ButtonGroup>
            <Button variant="secondary" onPress={close}>Cancel</Button>
            <Button variant="accent" isDisabled={!name.trim()} onPress={async () => {
              try {
                let c = await post('/api/collections', {name: name.trim(), description, text: rules || undefined});
                collectionsChanged();
                close();
                navigate(`/collections/${c.id}`);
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
