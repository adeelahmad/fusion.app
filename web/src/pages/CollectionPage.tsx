// One collection: everything in it, of any kind, arranged as you like (Things); its recordings (sortable, batch
// actions, take out or leave out), its rules (built or
// written, previewed live), summaries and notes by AI with their history, questions about it, words, IIIF.
import {useEffect, useMemo, useRef, useState} from 'react';
import {Tabs, TabList, Tab, TabPanel} from '@react-spectrum/s2/Tabs';
import {ScopedGraph} from './graph/ScopedGraph';
import {NotesPage} from '../notes/NotesPage';
import {FieldDefs, FieldsPanel} from '../fields/fields';
import {useBatch} from '../components/Batch';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Button} from '@react-spectrum/s2/Button';
import {Text} from '@react-spectrum/s2/Text';
import {TextField} from '@react-spectrum/s2/TextField';
import {Form} from '@react-spectrum/s2/Form';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {AlertDialog} from '@react-spectrum/s2/AlertDialog';
import {DialogTrigger} from '@react-spectrum/s2/Dialog';
import {Breadcrumbs, Breadcrumb} from '@react-spectrum/s2/Breadcrumbs';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import Delete from '@react-spectrum/s2/icons/Delete';
import RemoveCircle from '@react-spectrum/s2/icons/RemoveCircle';
import Download from '@react-spectrum/s2/icons/Download';
import Duplicate from '@react-spectrum/s2/icons/Duplicate';
import {CopiesDialog} from '../components/CopiesDialog';
import {del, patch, post, qs, useApi, Collection, SearchResponse} from '../api';
import {MentionArea} from '../mention/MentionArea';
import {Said} from '../mention/Said';
import {date, hours, plural} from '../format';
import {navigate, setParams, useLocation} from '../router';
import {useInfo, collectionsChanged} from '../App';
import {Pager, perPage, rememberPer} from '../components/Pager';
import {RecordingsTable} from '../components/RecordingsTable';
import {RuleBuilder} from '../components/RuleBuilder';
import {ChatPanel} from '../components/ChatPanel';
import {AskPanel} from '../components/AskPanel';
import {Switch} from '@react-spectrum/s2/Switch';
import {SearchField} from '@react-spectrum/s2/SearchField';
import {Meter} from '@react-spectrum/s2/Meter';
import {Link} from '@react-spectrum/s2/Link';
import {useJob} from '../jobs';
import {JobProgress} from '../components/bits';
import {ago, clock} from '../format';
import {WordCloud} from '../components/WordCloud';
import {ErrorNote, Loading, Page, PageHeader, Section} from '../components/Page';
import {AINotes} from './file/AINotes';
import {VoiceRules} from '../components/VoiceRules';
import {download} from '../download';
import {NotifyMenu} from '../notify/NotifyMenu';
import {RulesPickFiles, Things} from '../collections/Things';
import {countWords, Things as Held} from '../collections/model';
import {HearMenu} from '../listen/HearMenu';

export default function CollectionPage({id}: {id: string}) {
  let [fromIndex, setFromIndex] = useState(false);
  let res = useApi<Collection & {items: any[]; first?: number; last?: number}>(`/api/collections/${id}`);
  let {params} = useLocation();
  let {info} = useInfo();
  let holds = useApi<Held>(`/api/collections/${id}/things?per=1`);
  let [tab, setTab] = useState(params.get('tab') || 'things');
  let graphBatch = useBatch();
  let c = res.data;
  let sort = params.get('sort') || 'newest';
  let page = Number(params.get('page') || 1);
  let per = perPage(params, 50);
  // what came into it since you last opened it is new on this visit (opening it marks it seen): bold, and first
  // unless you turn that off
  let since = useRef<number | null>(null);
  if (c && since.current === null) {
    since.current = c.seen_at ?? c.created ?? 0;
  }
  let newFirst = params.get('newfirst') !== '0';
  let search = c ? `/api/search${qs({'f.collection': c.name, sort, page, per, since: since.current ?? undefined,
    new_first: newFirst ? 1 : undefined})}` : null;
  let list = useApi<SearchResponse>(search);
  let everything = useMemo(() => ({collection: Number(id)}), [id]);
  // open: what came into it isn't new any more (the side bar's count), and again as more comes in while it's open
  let members = c?.members;
  useEffect(() => {
    if (members === undefined) {
      return;
    }
    post(`/api/collections/${id}/seen`).then(() => collectionsChanged()).catch(() => {});
  }, [id, members]);
  let [edit, setEdit] = useState<{name: string; description: string; text: string} | null>(null);

  if (res.error) {
    return <Page><ErrorNote error={res.error} onRetry={res.reload} /></Page>;
  }
  if (!c) {
    return <Loading />;
  }
  // (from what it is now: the rules answer a moment later, when the description may have been typed on)
  let change = (part: Partial<NonNullable<typeof edit>>) => setEdit(e => ({...(e ?? {name: c!.name, description: c!.description || '', text: c!.text || ''}), ...part}));
  let reload = () => {
    res.reload();
    list.reload();
    holds.reload();
  };

  return (
    <Page width="full">
      <PageHeader
        before={<Breadcrumbs><Breadcrumb href="/collections">Collections</Breadcrumb><Breadcrumb>{c.name}</Breadcrumb></Breadcrumbs>}
        title={c.name}
        description={<>
          {c.description && <div><Said text={c.description} /></div>}
          <div>{(holds.data && countWords(holds.data.counts)) || (holds.data ? 'Nothing in it yet' : plural(c.members, 'recording'))}{c.seconds ? `, ${hours(c.seconds)}` : ''}{c.first ? `, ${date(c.first)} to ${date(c.last)}` : ''}{c.excluded ? `; ${c.excluded} left out` : ''}</div>
        </>}
        actions={<>
          <HearMenu target={`c${c.id}`} name={c.name} />
          <NotifyMenu scope="collections" id={String(c.id)} kind="collection_new" what={c.name} />
          <ActionButton onPress={() => navigate(`/duplicates?scope=collections&c=${c!.id}`)}><Text>Find duplicates</Text></ActionButton>
          <DialogTrigger>
            <ActionButton><Duplicate /><Text>Find copies</Text></ActionButton>
            <CopiesDialog collection={c.id} rules={!!c.text} onDone={() => {
              collectionsChanged();
              reload();
            }} />
          </DialogTrigger>
          <ActionButton onPress={() => download(`/api/collections/${c!.id}/iiif?download=1`)}><Download /><Text>IIIF collection</Text></ActionButton>
          <DialogTrigger>
            <ActionButton aria-label="Delete the collection"><Delete /></ActionButton>
            <AlertDialog variant="destructive" title={`Delete ${c.name}?`} primaryActionLabel="Delete" onPrimaryAction={async () => {
              await del(`/api/collections/${c!.id}`);
              collectionsChanged();
              navigate('/collections');
            }}>What’s in it stays in Fusion; only the collection goes, with its order, columns, views, rules and AI notes.</AlertDialog>
          </DialogTrigger>
        </>} />
      {c.error && <ErrorNote error={`The rules don't work any more: ${c.error}`} />}
      <Tabs aria-label="The collection" selectedKey={tab} onSelectionChange={k => setTab(String(k))}>
        <TabList>
          <Tab id="things">Everything</Tab>
          <Tab id="recordings">Recordings</Tab>
          <Tab id="rules">Rules and details</Tab>
          <Tab id="summary">Summaries</Tab>
          <Tab id="ask">Chats</Tab>
          <Tab id="index">Index</Tab>
          <Tab id="words">Words</Tab>
          <Tab id="graph">Graph</Tab>
          <Tab id="voices">Voices</Tab>
          <Tab id="fields">Fields</Tab>
          <Tab id="page">Page</Tab>
        </TabList>
        <TabPanel id="things">
          <Things key={c.id} id={c.id} name={c.name} since={since.current} onChanged={reload} />
        </TabPanel>
        <TabPanel id="recordings">
          <section className="fu-section" data-attn="high" data-flush aria-label="Recordings" style={{marginTop: 16}}>
            <RecordingsTable
              label={`Recordings in ${c.name}`}
              rows={list.data?.results || []}
              loading={list.loading}
              total={list.data?.total || 0}
              sort={sort}
              onSort={s => setParams({sort: s, page: null})}
              everything={everything}
              onChanged={reload}
              emptyTitle="No recordings in it yet"
              emptyText="Add recordings from search (select them, then Add to collection), or give it rules."
              tools={(list.data?.new || 0) > 0 ? (
                <>
                  <span className="fu-newnote">{`${plural(list.data!.new!, 'new recording')} since you last opened it`}</span>
                  <Switch size="S" isSelected={newFirst} onChange={v => setParams({newfirst: v ? null : '0', page: null})}>New first</Switch>
                </>
              ) : undefined}
              extraActions={(target, count, clear) => [{
                label: c!.text ? 'Leave out' : 'Take out',
                icon: <RemoveCircle />,
                onPress: async () => {
                  try {
                    await post(`/api/collections/${c!.id}/items`, {...target, action: c!.text ? 'exclude' : 'remove'});
                    ToastQueue.positive(`${plural(count, 'recording')} ${c!.text ? 'left out' : 'taken out'}`, {timeout: 4000});
                    clear();
                    reload();
                  } catch (e: any) {
                    ToastQueue.negative(e.message);
                  }
                }
              }]} />
            {list.data && (
              <Pager page={page} per={per} total={list.data.total}
                note={`${hours(list.data.results.reduce((a, r) => a + (r.duration || 0), 0))} on this page`}
                onPage={n => {
                  setParams({page: n > 1 ? String(n) : null}, {replace: false});
                  window.scrollTo({top: 0});
                }}
                onPer={n => {
                  rememberPer(n);
                  setParams({per: String(n), page: null});
                }} />
            )}
          </section>
        </TabPanel>
        <TabPanel id="rules">
          <div className={style({paddingTop: 16, display: 'grid', gridTemplateColumns: {default: ['1fr'], lg: ['2fr', '1fr']}, gap: 32})}>
            <Section title="Rules" description="What matches joins by itself (and leaves when it stops matching); what you add by hand stays, what you leave out stays out.">
              <RuleBuilder text={c.text || ''} onChange={text => change({text})} />
              {!!c.text && <RulesPickFiles id={c.id} onChanged={reload} />}
            </Section>
            <Section title="Details">
              <Form onSubmit={e => e.preventDefault()}>
                <TextField label="Name" value={edit?.name ?? c.name} onChange={name => change({name})} />
                <MentionArea label="What it's for" value={edit?.description ?? (c.description || '')} onChange={description => change({description})} />
              </Form>
              <div className={style({display: 'flex', gap: 8})}>
                <Button variant="accent" isDisabled={!edit} onPress={async () => {
                  try {
                    await patch(`/api/collections/${c!.id}`, {name: edit!.name, description: edit!.description, text: edit!.text || null});
                    setEdit(null);
                    collectionsChanged();
                    reload();
                    ToastQueue.positive('Saved', {timeout: 3000});
                  } catch (e: any) {
                    ToastQueue.negative(e.message);
                  }
                }}>Save</Button>
                {edit && <Button variant="secondary" onPress={() => {
                  setEdit(null);
                  res.reload();
                }}>Discard</Button>}
              </div>
            </Section>
          </div>
        </TabPanel>
        <TabPanel id="summary">
          <div className={style({paddingTop: 16})}>
            <AINotes run={workflow => post('/api/ai/run', {collection_id: c!.id, workflow, use_summaries: true})}
              listUrl={`/api/docs?collection=${c.id}`} defaultWorkflow="collection_summary" onRan={res.reload} />
          </div>
        </TabPanel>
        <TabPanel id="ask">
          <div className={style({paddingTop: 16, display: 'flex', flexDirection: 'column', gap: 12})}>
            <Switch isSelected={fromIndex} onChange={setFromIndex}>
              Answer from the index (its recordings’ closest passages, one call: fast, cites them)
            </Switch>
            {fromIndex ? (
              <ChatPanel
                listUrl={`/api/chats?collection=${c.id}`}
                send={(question, chatId, opts) => post('/api/ai/ask', {question, chat_id: chatId, deep: opts.deep, report: opts.report, collection_id: c!.id, rag: true})}
                canGoDeep
                placeholder={`Ask about ${c.name}`}
                suggestions={['What do these recordings have in common?', 'Who talks most, and about what?', 'List every date, amount and decision mentioned.']}
                disabled={info && !info.ai.ready ? `Set up an AI provider in Settings first (${info.ai.problem}).` : undefined} />
            ) : (
              // Ask, kept to this collection: its own conversations, each with its own sources and settings
              <AskPanel
                key={c.id}
                scope={{collection_id: c.id}}
                placeholder={`Ask about ${c.name}`}
                suggestions={['What do these have in common?', 'What’s in here, and what is each about?', 'List every date, amount and decision mentioned.']}
                height={640} />
            )}
          </div>
        </TabPanel>
        <TabPanel id="index">
          <div className={style({paddingTop: 16})}><IndexPanel id={c.id} name={c.name} /></div>
        </TabPanel>
        <TabPanel id="voices">
          <VoiceRules collection={c.id} />
        </TabPanel>
        <TabPanel id="words">
          <div className={style({paddingTop: 16})}>
            <WordCloud source={`/api/words?collection=${c.id}`} caption="Pick a word to search for it within the collection."
              onWord={w => navigate(`/search?q=${encodeURIComponent(w)}&f.collection=${encodeURIComponent(c!.name)}`)} />
          </div>
        </TabPanel>
        <TabPanel id="fields">
          <div className={style({paddingTop: 16, display: 'grid', gridTemplateColumns: {default: ['minmax(0, 1fr)'], lg: ['minmax(0, 1fr)', 'minmax(0, 1fr)']}, gap: 24, alignItems: 'start'})}>
            <div className="fu-card fu-pad">
              <h2 className="fu-h2">This collection</h2>
              <FieldsPanel target={`c${c.id}`} />
            </div>
            <div className="fu-card fu-pad">
              <FieldDefs scope="recording" collectionId={c.id} title={<>
                <h2 className="fu-h2">Fields its recordings get</h2>
                <p className="fu-muted" style={{margin: 0}}>Every recording in {c.name} has these, beside the fields all recordings have. A default is what a recording shows until it has a value of its own.</p>
              </>} />
            </div>
          </div>
        </TabPanel>
        <TabPanel id="page">
          <div className={style({paddingTop: 16})}><NotesPage target={`c${c.id}`} title={c.name} /></div>
        </TabPanel>
        <TabPanel id="graph">
          <div className={style({paddingTop: 16, display: 'flex', flexDirection: 'column', gap: 12})}>
            <div>
              <Button size="S" variant="secondary" onPress={() => graphBatch.open('graph', {collection: c!.id}, c!.members ?? 0)}>Refine with AI…</Button>
            </div>
            <ScopedGraph scope="collection" refId={c.id} height={600} />
          </div>
          {graphBatch.dialogs}
        </TabPanel>
      </Tabs>
    </Page>
  );
}

interface IndexStatus {
  recordings: number;
  indexed: number;
  stale: number;
  missing: number;
  passages: number;
  model: string;
  problem: string;
  built: number | null;
  ready: boolean;
}
interface Passage {
  media_id: number;
  name: string;
  title: string | null;
  t0: number;
  t1: number;
  speakers: string;
  text: string;
  score: number;
}

// The collection's semantic index (LanceDB): build or bring it up to date, and search by meaning.
function IndexPanel({id, name}: {id: number; name: string}) {
  let st = useApi<IndexStatus>(`/api/collections/${id}/rag`);
  let job = useJob(() => st.reload());
  let [q, setQ] = useState('');
  let [hits, setHits] = useState<Passage[] | null>(null);
  let [busy, setBusy] = useState(false);
  let s = st.data;
  let search = async (text: string) => {
    if (!text.trim()) {
      return;
    }
    setBusy(true);
    try {
      setHits(await post(`/api/collections/${id}/rag/search`, {q: text, k: 12}));
    } catch (e: any) {
      ToastQueue.negative(e.message);
    } finally {
      setBusy(false);
    }
  };
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 16, maxWidth: 960})}>
      <ErrorNote error={st.error} onRetry={st.reload} />
      {s && (
        <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
          <Meter label={`${s.indexed} of ${plural(s.recordings, 'recording')} indexed`} value={s.recordings ? Math.round((s.indexed / s.recordings) * 100) : 0}
            valueLabel={`${plural(s.passages, 'passage')}${s.stale ? `, ${s.stale} changed since` : ''}`} styles={style({width: 'full'})} />
          <span className={style({font: 'body-sm', color: 'neutral-subdued'})}>
            {s.problem ? `Can't index yet: ${s.problem}.` : `Embeddings: ${s.model}.`}{s.built ? ` Last built ${ago(s.built)}.` : ''}
          </span>
          <div className={style({display: 'flex', gap: 8})}>
            <Button variant="accent" isDisabled={!!s.problem || job.running || !s.recordings} onPress={() => job.start(() => post(`/api/collections/${id}/rag/build`, {}))}>
              {s.indexed ? 'Bring it up to date' : 'Build the index'}
            </Button>
            {s.indexed > 0 && <Button variant="secondary" isDisabled={job.running} onPress={() => job.start(() => post(`/api/collections/${id}/rag/build`, {force: true}))}>Rebuild all</Button>}
          </div>
          <JobProgress job={job} title={`Indexing ${name}`} onCancel={job.cancel} />
        </div>
      )}
      <SearchField label="Search by meaning" placeholder="who talked about the launch budget" value={q} onChange={setQ} onSubmit={search}
        isDisabled={!s?.indexed} description="Finds passages close in meaning, not only the same words." styles={style({width: 'full'})} />
      {busy && <span className={style({font: 'body-sm', color: 'neutral-subdued'})}>Searching…</span>}
      {hits && (
        <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
          {hits.map((h, i) => (
            <div key={i} className={style({display: 'flex', flexDirection: 'column', gap: 4, padding: 12, borderRadius: 'lg', backgroundColor: 'layer-1'})}>
              <div className={style({display: 'flex', gap: 8, alignItems: 'baseline', flexWrap: 'wrap'})}>
                <Link href={`/file/${h.media_id}?t=${Math.floor(h.t0)}`}>{h.title || h.name}</Link>
                <span className={style({font: 'ui-xs', color: 'neutral-subdued'})}>{clock(h.t0)}–{clock(h.t1)} · {h.speakers} · likeness {h.score.toFixed(2)}</span>
              </div>
              <span className={style({font: 'body-sm', whiteSpace: 'pre-wrap'})}>{h.text.length > 600 ? h.text.slice(0, 600) + '…' : h.text}</span>
            </div>
          ))}
          {!hits.length && <span className={style({font: 'body-sm', color: 'neutral-subdued'})}>Nothing close.</span>}
        </div>
      )}
    </div>
  );
}
