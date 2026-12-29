// Datasets: examples to teach a model, made from your own recordings or written, brought in or generated. Left, every
// dataset; right, the one picked: its Examples (read as words, never as JSON: keep, fix or throw out each), Make more
// (write one, bring a file, or make them), and Finish and use (finish a version, download it, train on it). Simple by
// default (with Open in Label Studio in each dataset's header); Advanced (the switch top right, remembered) adds the table, filters, stats, raw text and the History.
// Topics and Fine-tune are this page's other tabs.
import {useEffect, useRef, useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Content} from '@react-spectrum/s2/Content';
import {Dialog, DialogContainer} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {Switch} from '@react-spectrum/s2/Switch';
import {Text} from '@react-spectrum/s2/Text';
import {TextArea} from '@react-spectrum/s2/TextArea';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import Add from '@react-spectrum/s2/icons/Add';
import Download from '@react-spectrum/s2/icons/Download';
import Play from '@react-spectrum/s2/icons/Play';
import {MentionedIn} from '../mention/Said';
import {del, patch, post, useApi} from '../api';
import {plural} from '../format';
import {download} from '../download';
import {useEvents} from '../events';
import {navigate, setParams, useLocation} from '../router';
import {ErrorNote, Loading} from '../components/Page';
import {PageHead} from '../ui/fusion';
import {BuiltinDataset, DatasetSummary, FIRST_FLOW, keywordsOf, Topic, TOPIC_STATES, VersionInfo} from '../datasets/model';
import Examples from '../datasets/Examples';
import MakeMore from '../datasets/MakeMore';
import Finish, {HistoryTab} from '../datasets/Finish';
import TuneTab from '../datasets/TuneTab';
import {StudioButton} from '../datasets/RefineTab';
import TopicsCloud, {runHref} from '../datasets/Topics';
import '../flows/flows.css';
import '../datasets/datasets.css';

const TABS: [string, string][] = [['datasets', 'Datasets'], ['topics', 'Topics'], ['tune', 'Fine-tune']];
const ADVANCED = 'fu-datasets-advanced';
const enc = encodeURIComponent;

type One = {dataset: DatasetSummary & {versions: VersionInfo[]}};
type List = {datasets: DatasetSummary[]; builtin: BuiltinDataset[]};

function useAdvanced(): [boolean, (on: boolean) => void] {
  let [on, setOn] = useState(() => {
    try {
      return localStorage.getItem(ADVANCED) === '1';
    } catch {
      return false;
    }
  });
  return [on, (v: boolean) => {
    setOn(v);
    try {
      localStorage.setItem(ADVANCED, v ? '1' : '0');
    } catch {
      // private windows may refuse: the switch still works for this visit
    }
  }];
}

export default function DatasetsPage({id}: {id?: string}) {
  let {pathname} = useLocation();
  // (/datasets/refine, the old Refine tab's address, shows the datasets: each one opens in OpenRefine from Finish and use)
  let tab = pathname === '/datasets/topics' ? 'topics' : pathname === '/datasets/tune' ? 'tune' : 'datasets';
  let [making, setMaking] = useState(false);
  let [advanced, setAdvanced] = useAdvanced();
  return (
    <div className="fu-page">
      <PageHead title="Datasets"
        sub="Examples that teach a model to do what you do. Read each one, keep the good ones, fix or throw out the rest, then finish a version and use it."
        tabs={TABS} tab={tab} onTab={k => navigate(k === 'datasets' ? '/datasets' : `/datasets/${k}`)}
        actions={tab === 'datasets' ? (
          <>
            <Switch isSelected={advanced} onChange={setAdvanced}>Advanced</Switch>
            <Button variant="secondary" onPress={() => setMaking(true)}><Add /><Text>New dataset</Text></Button>
          </>
        ) : undefined} />
      {tab === 'topics' ? <><TopicsCloud /><TopicsTab /></> : tab === 'tune' ? <TuneTab /> : <DatasetsTab id={id} advanced={advanced} onNew={() => setMaking(true)} />}
      <DialogContainer onDismiss={() => setMaking(false)}>
        {making && <NewDatasetDialog />}
      </DialogContainer>
    </div>
  );
}

function go(href: string) {
  return (e: React.MouseEvent) => {
    if (e.button === 0 && !e.metaKey && !e.ctrlKey) {
      e.preventDefault();
      navigate(href);
    }
  };
}

function DatasetsTab({id, advanced, onNew}: {id?: string; advanced: boolean; onNew: () => void}) {
  let list = useApi<List>('/api/datasets');
  let [find, setFind] = useState('');
  useEvents(ev => {
    if (ev?.type === 'dataset') {
      list.reload();
    }
  });
  if (!list.data) {
    return list.loading ? <Loading /> : <ErrorNote error={list.error} onRetry={list.reload} />;
  }
  let made = list.data.datasets;
  let first = list.data.builtin.find(b => !made.some(d => d.slug === b.slug));
  if (!made.length && !id) {
    return <Start first={first} onNew={onNew} />;
  }
  // the one waiting for you most, else the newest
  let open = id || (made.find(d => d.latest?.counts?.review) || made[0])?.slug;
  let words = find.trim().toLowerCase();
  let shown = words ? made.filter(d => `${d.title} ${d.slug} ${d.description || ''}`.toLowerCase().includes(words)) : made;
  return (
    <div className="fu-dspage">
      <nav className="fu-dsrail" aria-label="Your datasets">
        {made.length > 6 && (
          <input className="fu-input" type="search" placeholder="Find a dataset" aria-label="Find a dataset" value={find} onChange={e => setFind(e.target.value)} />
        )}
        {shown.map(d => {
          let c = d.latest?.counts;
          let href = `/datasets/${enc(d.slug)}`;
          return (
            <a key={d.id} href={href} onClick={go(href)} className="fu-dspick" aria-current={d.slug === open || String(d.id) === open ? 'page' : undefined}>
              <b>{d.title || d.slug}</b>
              <span className="fu-muted">
                {c ? [c.review ? `${c.review.toLocaleString()} to check` : null, `${c.kept.toLocaleString()} kept`].filter(Boolean).join(' · ') : 'Empty'}
              </span>
            </a>
          );
        })}
        {words && !shown.length && <span className="fu-muted">No dataset has those words.</span>}
        <button type="button" className="fu-dspick fu-dsnew" onClick={onNew}><Add /> New dataset</button>
        {first && <a className="fu-link" href={`/workflows/${FIRST_FLOW}`} onClick={go(`/workflows/${FIRST_FLOW}`)}>{`Make “${first.title}” from your recordings`}</a>}
      </nav>
      {open && <DatasetView key={open} id={open} advanced={advanced} />}
    </div>
  );
}

function Start({first, onNew}: {first: BuiltinDataset | undefined; onNew: () => void}) {
  return (
    <div className="fu-dslist">
      <section className="fu-section" data-attn="high" aria-label="Start a dataset">
        <div className="fu-sechead">
          <div>
            <h2 className="fu-h2">Start your first dataset</h2>
            <span className="fu-secdesc">A dataset is a set of examples: something someone asks, and a good answer. Write a few yourself, bring a file, or let Fusion make them from your recordings.</span>
          </div>
        </div>
        <ButtonGroup>
          <Button variant="accent" onPress={onNew}><Add /><Text>New dataset</Text></Button>
        </ButtonGroup>
      </section>
      {first && <FirstDataset b={first} />}
    </div>
  );
}

const TAB_WORDS: [string, string][] = [['examples', 'Examples'], ['more', 'Make more'], ['finish', 'Finish and use'], ['history', 'History']];

function DatasetView({id, advanced}: {id: string; advanced: boolean}) {
  let {params} = useLocation();
  let one = useApi<One>(`/api/datasets/${enc(id)}`);
  let d = one.data?.dataset;
  let versions = d?.versions || [];
  let draft = versions.find(v => v.state !== 'frozen');
  let asked = Number(params.get('v') || 0);
  let v = versions.find(x => x.version === asked) || draft || versions[0];
  let tab = params.get('tab') || 'examples';
  if (tab === 'history' && !advanced) {
    tab = 'examples';
  }
  let [tick, setTick] = useState(0);
  let timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  useEvents(ev => {
    if (ev?.type === 'dataset' && d && ev.dataset === d.slug && !timer.current) {
      timer.current = setTimeout(() => {
        timer.current = null;
        one.reload();
        setTick(t => t + 1);
      }, 600);
    }
  });
  useEffect(() => () => {
    timer.current && clearTimeout(timer.current);
  }, []);
  if (!d) {
    if (!one.loading && one.error?.status === 404) {
      // a dataset another page fills (Better answer?, Same or not?, Make data) is made with its first example
      return (
        <section className="fu-section" data-attn="medium">
          <b>{`Nothing in ${id} yet`}</b>
          <span className="fu-muted">Examples appear here once something puts them in this dataset: a pick on Better answer?, an answer on Same or not?, or a Make data run.</span>
        </section>
      );
    }
    return one.loading ? <Loading /> : <ErrorNote error={one.error} onRetry={one.reload} />;
  }
  let changed = () => {
    one.reload();
    setTick(t => t + 1);
  };
  let c = v?.counts;
  let tabs = TAB_WORDS.filter(([k]) => k !== 'history' || advanced)
    .map(([k, w]): [string, string] => [k, k === 'examples' && c?.review ? `${w} (${c.review.toLocaleString()} to check)` : w]);
  let shown = v ? tab : 'more';
  return (
    <div className="fu-dsmain">
      <div className="fu-dshead">
        <div style={{minWidth: 0}}>
          <h2 className="fu-h2">{d.title}</h2>
          <span className="fu-muted">
            {[
              c ? `${plural(c.kept, /^topic-sources-\d+$/.test(d.slug) ? 'passage' : 'example')} kept` : 'No examples yet',
              c?.review ? `${c.review.toLocaleString()} to check` : null,
              v ? (v.state === 'frozen' ? `version ${v.version}, finished` : `version ${v.version}, being made`) : null,
              advanced ? d.slug : null
            ].filter(Boolean).join(' · ')}
          </span>
          {d.description && <div className="fu-muted" style={{marginTop: 4, maxWidth: '75ch'}}>{d.description}</div>}
        </div>
        {v && c && (c.kept > 0 || c.review > 0) && (
          <div className="fu-row" style={{gap: 8, flexWrap: 'wrap', justifyContent: 'flex-end'}}>
            <StudioButton slug={d.slug} version={v.version} onBack={b => {
              changed();
              setParams({v: String(b.version.version), tab: null});
            }} />
          </div>
        )}
        {v && c && c.kept > 0 && (
          <Button variant="secondary" onPress={() => download(`/api/datasets/${enc(d.slug)}/versions/${v.version}/jsonl?state=kept`, `${d.slug}-v${v.version}.jsonl`)}>
            <Download /><Text>Download</Text>
          </Button>
        )}
      </div>
      {v && (
        <div role="tablist" className="fu-tabs">
          {tabs.map(([k, label]) => (
            <button key={k} type="button" role="tab" aria-selected={k === shown} className="fu-tab" onClick={() => setParams({tab: k === 'examples' ? null : k})}>{label}</button>
          ))}
        </div>
      )}
      <SourcesNote slug={d.slug} onChanged={changed} />
      {!v && (
        <section className="fu-dsnote" aria-label="No examples yet">
          <p><b>No examples yet.</b> Write one, bring a file, or let a model make some.</p>
          <Button variant="accent" onPress={() => setParams({tab: 'more'})}><Add /><Text>Make more</Text></Button>
        </section>
      )}
      {shown === 'examples' && v && <Examples key={`${v.version}-${tick}`} slug={d.slug} v={v} advanced={advanced} onChanged={changed} />}
      {shown === 'more' && <MakeMore slug={d.slug} advanced={advanced} onChanged={() => {
        changed();
        setParams({tab: null});
      }} />}
      {shown === 'finish' && v && <Finish key={`${v.version}-${tick}`} d={d} v={v} versions={versions} draft={draft} advanced={advanced} onChanged={changed} />}
      {shown === 'history' && <HistoryTab key={`h${tick}`} slug={d.slug} />}
      <MentionedIn of={`d${d.id}`} />
    </div>
  );
}

// A Topics run's "Sources" dataset holds the passages it found about its topics: what models are grounded in when
// they write examples, not examples to train on. Passages found before 10 Dec 2026 held only the topic's name.
function SourcesNote({slug, onChanged}: {slug: string; onChanged: () => void}) {
  let run = /^topic-sources-(\d+)$/.exec(slug)?.[1];
  let [busy, setBusy] = useState(false);
  if (!run) {
    return null;
  }
  let again = async () => {
    setBusy(true);
    try {
      let r = await post<{added: number; dropped: number}>(`/api/topic-data/runs/${run}/sources`, {});
      ToastQueue.positive(r.added || r.dropped
        ? `Found ${plural(r.added, 'new passage')}; threw out ${plural(r.dropped, 'old one')} that no longer fit`
        : 'The passages are already up to date', {timeout: 6000});
      onChanged();
    } catch (e: any) {
      ToastQueue.negative(`The passages weren’t found again: ${e.message}`);
    } finally {
      setBusy(false);
    }
  };
  return (
    <section className="fu-dsnote" aria-label="About these passages">
      <p>These are the <b>passages from your library</b> about this run’s topics: what a model reads before it writes examples.
        Keep the ones that are on topic, throw out the rest, then make examples from them.</p>
      <ButtonGroup>
        <Button variant="secondary" isPending={busy} onPress={again}><Text>Find the passages again</Text></Button>
        <Button variant="accent" onPress={() => navigate(runHref(Number(run)))}><Play /><Text>Make examples from them</Text></Button>
      </ButtonGroup>
    </section>
  );
}

function FirstDataset({b}: {b: BuiltinDataset}) {
  let [busy, setBusy] = useState(false);
  let start = async () => {
    setBusy(true);
    try {
      let r = await post<{run: string}>(`/api/flows/${FIRST_FLOW}/runs`, {scope: {by: 'all'}});
      ToastQueue.positive('The flow is running over your recordings: rows come here to be looked over as they’re made', {timeout: 6000});
      navigate(`/workflows/runs/${encodeURIComponent(r.run)}`);
    } catch (e: any) {
      ToastQueue.negative(`The flow didn’t start: ${e.message}`);
    } finally {
      setBusy(false);
    }
  };
  return (
    <section className="fu-section" data-attn="high" aria-label="Your first dataset">
      <div className="fu-sechead">
        <div>
          <h2 className="fu-h2">{b.title}</h2>
          <span className="fu-secdesc">{b.description}</span>
        </div>
      </div>
      <ol className="fu-muted" style={{margin: 0, paddingInlineStart: 20, lineHeight: 1.6}}>
        <li>Your lines in each recording (your voice: Settings › Map and fields › Your own names, and the People page). Until Fusion knows your voice, everyone’s lines are used, so it works on the demo too.</li>
        <li>Only recordings about work and technology (the topic “Work and tech”: change its words on the Topics tab).</li>
        <li>Cut into passages, with names, e-mail addresses, phone and card numbers and addresses masked before anything else sees them.</li>
        <li>A model writes questions and answers from each passage, and scores them; the weak ones are left out.</li>
        <li>Each recording’s rows go into one split, so nothing leaks between train, validation and test.</li>
        <li>You keep or drop each row here, then freeze the version and export it as JSON Lines.</li>
      </ol>
      <ButtonGroup>
        <Button variant="accent" isPending={busy} onPress={start}><Play /><Text>Run it over all recordings</Text></Button>
        <Button variant="secondary" onPress={() => navigate(`/workflows/${FIRST_FLOW}`)}>See the flow</Button>
      </ButtonGroup>
    </section>
  );
}

export function NewDatasetDialog() {
  let [title, setTitle] = useState('');
  let [slug, setSlug] = useState('');
  let [touched, setTouched] = useState(false);
  let auto = title.toLowerCase().normalize('NFKD').replace(/[^a-z0-9]+/g, '-').replace(/^-+|-+$/g, '').slice(0, 64);
  let name = touched ? slug : auto;
  let bad = name && !/^[a-z0-9][a-z0-9_-]{0,63}$/.test(name) ? 'Lower-case letters, digits, - and _ only' : '';
  let make = async (close: () => void) => {
    if (!name || bad) {
      return;
    }
    try {
      let r = await post<{dataset: DatasetSummary}>('/api/datasets', {slug: name, title: title.trim() || name});
      ToastQueue.positive(`Made ${r.dataset.title}. Now add its first examples.`, {timeout: 4000});
      close();
      navigate(`/datasets/${enc(r.dataset.slug)}`);
    } catch (e: any) {
      ToastQueue.negative(e.message);
    }
  };
  return (
    <Dialog>
      {({close}) => (
        <>
          <Heading>New dataset</Heading>
          <Content>
            <form style={{display: 'flex', flexDirection: 'column', gap: 12}} onSubmit={e => {
              e.preventDefault();
              make(close);
            }}>
              <TextField label="What it teaches" value={title} onChange={setTitle} autoFocus description="Like “Answering client e-mails” or “Using Fusion's tools”." />
              <TextField label="Short name" value={name} onChange={v => {
                setTouched(true);
                setSlug(v.trim().toLowerCase());
              }} isInvalid={!!bad} errorMessage={bad} description="Made from what it teaches. Workflows find the dataset by it, and it never changes." />
              <button type="submit" hidden />
            </form>
          </Content>
          <ButtonGroup>
            <Button variant="secondary" onPress={close}>Cancel</Button>
            <Button variant="accent" isDisabled={!name || !!bad} onPress={() => make(close)}>Make it</Button>
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}

// --------------------------------------------------------------------------------------------- topics

function TopicsTab() {
  let list = useApi<{items: Topic[]}>('/api/ontology/topics');
  let [adding, setAdding] = useState(false);
  let topics = list.data?.items || [];
  let set = async (t: Topic, change: Partial<Topic>, said: string) => {
    try {
      await patch(`/api/ontology/topics/${t.id}`, change);
      ToastQueue.positive(said, {timeout: 3000});
      list.reload();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    }
  };
  return (
    <section className="fu-section" data-attn="low" aria-label="Topics for flows">
      <div className="fu-sechead">
        <div>
          <h2 className="fu-h2">Topics for flows</h2>
          <span className="fu-secdesc">What a dataset’s recordings are about. A flow keeps to the topics it names, counting each topic’s words.
            A topic a flow names that isn’t here yet is proposed, with the flow’s words: accept it as it is, change its words, or reject it.</span>
        </div>
        <div className="fu-secactions"><Button variant="secondary" onPress={() => setAdding(true)}><Add /><Text>Add a topic</Text></Button></div>
      </div>
      <ErrorNote error={list.error} onRetry={list.reload} />
      {list.loading && !list.data && <Loading />}
      {list.data && !topics.length && <div className="fu-muted">No topics yet. Running the first dataset’s flow proposes “Work and tech”.</div>}
      <div className="fu-dslist">
        {topics.map(t => (
          <div key={t.id} className="fu-card fu-pad fu-topic">
            <div style={{minWidth: 0}}>
              <div className="fu-row" style={{gap: 8}}>
                <b style={{fontSize: '1.0625rem'}}>{t.name}</b>
                <span className="fu-status" data-tone={t.state === 'accepted' ? 'good' : t.state === 'proposed' ? 'warn' : undefined}>{TOPIC_STATES[t.state] || t.state}</span>
                {t.by && t.by !== 'owner' && <span className="fu-muted" style={{fontSize: '.875rem'}}>{`proposed by ${t.by}`}</span>}
              </div>
              {t.definition && <div className="fu-muted" style={{marginTop: 4}}>{t.definition}</div>}
              <div className="fu-topicwords">{keywordsOf(t.keywords).map(k => <span key={k}>{k}</span>)}</div>
            </div>
            <div className="fu-dsacts">
              {t.state !== 'accepted' && <Button size="S" variant="secondary" onPress={() => set(t, {state: 'accepted'}, `${t.name} accepted`)}>Accept</Button>}
              {t.state !== 'rejected' && <Button size="S" variant="secondary" onPress={() => set(t, {state: 'rejected'}, `${t.name} rejected: flows won’t use its words`)}>Reject</Button>}
              <Button size="S" variant="secondary" onPress={async () => {
                try {
                  await del(`/api/ontology/topics/${t.id}`);
                  list.reload();
                } catch (e: any) {
                  ToastQueue.negative(e.message);
                }
              }}>Delete</Button>
            </div>
          </div>
        ))}
      </div>
      <DialogContainer onDismiss={() => setAdding(false)}>
        {adding && <TopicDialog onDone={list.reload} />}
      </DialogContainer>
    </section>
  );
}

function TopicDialog({onDone}: {onDone: () => void}) {
  let [name, setName] = useState('');
  let [words, setWords] = useState('');
  let [definition, setDefinition] = useState('');
  return (
    <Dialog>
      {({close}) => (
        <>
          <Heading>Add a topic</Heading>
          <Content>
            <div style={{display: 'flex', flexDirection: 'column', gap: 12}}>
              <TextField label="Name" value={name} onChange={setName} autoFocus />
              <TextArea label="Words that mean it" value={words} onChange={setWords} description="Separated by commas: deploy, budget, client…" />
              <TextArea label="What it covers" value={definition} onChange={setDefinition} description="For a model deciding, when a flow asks one." />
            </div>
          </Content>
          <ButtonGroup>
            <Button variant="secondary" onPress={close}>Cancel</Button>
            <Button variant="accent" isDisabled={!name.trim()} onPress={async () => {
              try {
                await post('/api/ontology/topics', {
                  name: name.trim(), definition: definition.trim() || null,
                  keywords: words.split(',').map(w => w.trim()).filter(Boolean)
                });
                close();
                onDone();
              } catch (e: any) {
                ToastQueue.negative(e.message);
              }
            }}>Add it</Button>
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}
