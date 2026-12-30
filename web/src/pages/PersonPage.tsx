// A person: where they speak (a feed of recordings with their lines and timecodes, each playable), who they
// talk with, their words, how they sound (sentiment by month, warmest and hardest lines), and an AI profile.
import {useState} from 'react';
import {Tabs, TabList, Tab, TabPanel} from '@react-spectrum/s2/Tabs';
import {ScopedGraph} from './graph/ScopedGraph';
import {FieldsPanel} from '../fields/fields';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Button} from '@react-spectrum/s2/Button';
import {Link} from '@react-spectrum/s2/Link';
import {Text} from '@react-spectrum/s2/Text';
import {SearchField} from '@react-spectrum/s2/SearchField';
import {Dialog, DialogContainer} from '@react-spectrum/s2/Dialog';
import {TableView, TableHeader, TableBody, Column, Row, Cell} from '@react-spectrum/s2/TableView';
import {ActionBar} from '@react-spectrum/s2/ActionBar';
import {TextField} from '@react-spectrum/s2/TextField';
import {Heading} from '@react-spectrum/s2/Heading';
import {Content} from '@react-spectrum/s2/Content';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import type {Selection} from 'react-aria-components';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import Edit from '@react-spectrum/s2/icons/Edit';
import {post, qs, useApi} from '../api';
import {clock, date, duration, plural, stem} from '../format';
import {navigate} from '../router';
import {PlayFrom} from '../components/bits';
import {Columns, Diverging, RankBars} from '../components/Charts';
import {WordCloud} from '../components/WordCloud';
import {ErrorNote, Loading, Page, Section} from '../components/Page';
import {AINotes} from './file/AINotes';
import {ThingPage} from '../thing/ThingPage';
import {RenameDialog} from './PeoplePage';
import {ListenTo, VoiceSuggestions, type Clip} from '../people/Suggestions';
import {FaceEditor} from '../people/FaceEditor';
import {CatchUpPart} from '../people/CatchUp';
import {DatesPart} from '../people/Birthdays';
import {ContactPart} from '../people/Contacts';
import {FamilyPart} from '../people/Family';
import {DropHere, PapersLine, PersonPapers} from '../people/Papers';
import {HowKnown, PersonRank} from '../people/PeopleGraph';
import '../resources/resources.css';

interface Profile {
  voice: {id: number; name: string; auto: number};
  stats: {recordings: number; seconds: number; lines: number; first: number; last: number; talk_share: number};
  together: {name: string; auto: number; recordings: number; minutes: number}[];
  by_month: {month: string; recordings: number; minutes: number}[];
  recordings: {id: number; name: string; dated: number; duration: number; seconds: number; turns: number; label: string; lines: number}[];
}
interface Feed {
  total: number;
  page: number;
  per_page: number;
  recordings: {id: number; name: string; dated: number; duration: number; label: string; seconds: number; count: number;
    lines: {idx: number; t0: number; t1: number; text: string; translation: string | null}[]}[];
}
interface Sentiment {
  lines: number;
  average: number | null;
  vader: boolean;
  by_month: {month: string; average: number; lines: number; positive: number; negative: number}[];
  most_positive: {media_id: number; name: string; idx: number; t0: number; text: string; sentiment: number}[];
  most_negative: {media_id: number; name: string; idx: number; t0: number; text: string; sentiment: number}[];
}

export default function PersonPage({name}: {name: string}) {
  let res = useApi<Profile>(`/api/people/${encodeURIComponent(name)}`);
  let [tab, setTab] = useState(() => new URLSearchParams(window.location.search).get('tab') || 'feed');
  let [renaming, setRenaming] = useState(false);
  if (res.error) {
    return <Page><ErrorNote error={res.error} onRetry={res.reload} /></Page>;
  }
  let p = res.data;
  if (!p) {
    return <Loading />;
  }
  let goTab = (t: string) => {
    setTab(t);
    document.getElementById('person-more')?.scrollIntoView({behavior: 'smooth', block: 'start'});
  };
  return (
    <DropHere person={name} label={`Drop files or a folder: they’re ${name}’s.`} onDropped={() => goTab('papers')}>
      <ThingPage nid={`v${p.voice.id}`} title={name}
        crumbs={<><a href="/people" onClick={e => {
          e.preventDefault();
          navigate('/people');
        }}>People</a><span aria-hidden="true">›</span></>}
        actions={<ActionButton onPress={() => setRenaming(true)}><Edit /><Text>{p.voice.auto ? 'Name them' : 'Rename'}</Text></ActionButton>}
        about={(
          <>
            <CatchUpPart name={name} />
            {!p.voice.auto && <ContactPart name={name} id={p.voice.id} />}
            {!p.voice.auto && <DatesPart name={name} />}
            <FamilyPart name={name} />
            <PapersLine name={name} onOpen={() => goTab('papers')} />
            <FaceStrip name={name} onMore={() => goTab('faces')} />
            <div className={style({display: 'flex', gap: 8, flexWrap: 'wrap', font: 'ui-sm'})}>
              <span>{`${p.stats.lines.toLocaleString()} lines · ${Math.round(p.stats.talk_share)}% of the talking where they are`}</span>
            </div>
            <PersonRank name={name} />
            <HowKnown name={name} />
            <div className={style({display: 'flex', gap: 4, flexWrap: 'wrap'})}>
              <ActionButton size="S" onPress={() => goTab('voices')}><Text>Their voice</Text></ActionButton>
              <ActionButton size="S" onPress={() => goTab('faces')}><Text>Faces</Text></ActionButton>
              <ActionButton size="S" onPress={() => goTab('people')}><Text>With whom</Text></ActionButton>
              <ActionButton size="S" onPress={() => goTab('papers')}><Text>Documents</Text></ActionButton>
              <ActionButton size="S" onPress={() => goTab('resources')}><Text>Resources</Text></ActionButton>
            </div>
          </>
        )}
        below={(
          <section id="person-more" aria-label={`More about ${name}`}>
      <Tabs aria-label={`About ${name}`} selectedKey={tab} onSelectionChange={k => setTab(String(k))}>
        <TabList>
          <Tab id="feed">Where they speak</Tab>
          <Tab id="papers">Documents</Tab>
          <Tab id="resources">Resources</Tab>
          <Tab id="ai">AI profile</Tab>
          <Tab id="words">Topics and words</Tab>
          <Tab id="tone">Sentiment</Tab>
          <Tab id="people">With whom</Tab>
          <Tab id="graph">Map</Tab>
          <Tab id="voices">Voices</Tab>
          <Tab id="faces">Faces</Tab>
          <Tab id="fields">Fields</Tab>
        </TabList>
        <TabPanel id="feed"><div className={style({paddingTop: 16})}><PersonFeed name={name} /></div></TabPanel>
        <TabPanel id="papers"><div className={style({paddingTop: 16})}><PersonPapers name={name} /></div></TabPanel>
        <TabPanel id="resources"><div className={style({paddingTop: 16})}><PersonResources name={name} /></div></TabPanel>
        <TabPanel id="words">
          <div className={style({paddingTop: 16})}>
            <WordCloud source={`/api/words${qs({voice: name})}`} caption={`What ${name} says most, or more than everyone else (stand out). Pick a word to search for it in their lines.`}
              onWord={w => navigate(`/search?q=${encodeURIComponent(w)}&f.voice=${encodeURIComponent(name)}`)} />
          </div>
        </TabPanel>
        <TabPanel id="tone"><div className={style({paddingTop: 16})}><Tone name={name} /></div></TabPanel>
        <TabPanel id="graph">
          <div className={style({paddingTop: 16})}>
            <ScopedGraph scope="voice" refId={name} height={560}
              hint={`Who ${name} talks with, what they mention, and what others say about them.`} />
          </div>
        </TabPanel>
        <TabPanel id="people">
          <div className={style({paddingTop: 16, display: 'grid', gridTemplateColumns: {default: ['1fr'], lg: ['1fr', '1fr']}, gap: 32})}>
            <Section title="Talks with" description="People in the same recordings, by how often.">
              <RankBars items={p.together.map(t => ({label: t.name, value: t.recordings}))} valueLabel="recordings together"
                format={v => plural(v, 'recording')} onPick={n => navigate(`/people/${encodeURIComponent(n)}`)} />
            </Section>
            <Section title="By month" description="Minutes of their speech in each month's recordings.">
              <Columns data={p.by_month.map(m => ({label: m.month, value: m.minutes, detail: plural(m.recordings, 'recording')}))} valueLabel="minutes" height={200} />
            </Section>
          </div>
        </TabPanel>
        <TabPanel id="ai">
          <div className={style({paddingTop: 16})}>
            <AINotes run={() => post(`/api/people/${encodeURIComponent(name)}/profile`)} listUrl={`/api/docs?voice=${encodeURIComponent(name)}`}
              defaultWorkflow="person_profile" only={['person_profile']} />
          </div>
        </TabPanel>
        <TabPanel id="voices"><div className={style({paddingTop: 16})}><VoiceParts name={name} onChange={res.reload} /></div></TabPanel>
        <TabPanel id="faces"><div className={style({paddingTop: 16})}><PersonFaces name={name} /></div></TabPanel>
        <TabPanel id="fields"><div className={style({paddingTop: 16, maxWidth: 760})}><FieldsPanel target={`v${p.voice.id}`} /></div></TabPanel>
      </Tabs>
          </section>
        )} />
      <DialogContainer onDismiss={() => setRenaming(false)}>
        {renaming && <RenameDialog name={name} onDone={to => navigate(`/people/${encodeURIComponent(to)}`, {replace: true})} />}
      </DialogContainer>
    </DropHere>
  );
}

interface PersonResource {ref: string; resource_id: number; kind: string; name: string | null; title: string | null;
  dated: number | null; first_seen: number | null; how: string}
const KIND_NAME: Record<string, string> = {document: 'Document', email: 'Email', image: 'Picture', video: 'Video', audio: 'Audio',
  webpage: 'Web page', archive: 'Archive', other: 'File'};

// The documents and email about them (assigned on the file's page or in the Inbox) and the email they're in.
function PersonResources({name}: {name: string}) {
  let res = useApi<{total: number; items: PersonResource[]}>(`/api/people/${encodeURIComponent(name)}/resources${qs({limit: 500})}`);
  if (res.error) {
    return <ErrorNote error={res.error} onRetry={res.reload} />;
  }
  if (!res.data) {
    return <Loading />;
  }
  if (!res.data.items.length) {
    return (
      <Text>{`Nothing yet. Open a document or an email (in the Inbox) and assign it to ${name}; email from or to an address linked to them shows here too.`}</Text>
    );
  }
  return (
    <Section title={plural(res.data.total, 'resource')} description="Documents and email about them, files a workflow heard them in, and email they’re in, newest first.">
      <ul className="fu-hits">
        {res.data.items.map(r => (
          <li key={r.ref} className="fu-hit" style={{gridTemplateColumns: 'minmax(0, 3fr) minmax(0, 1fr) minmax(0, 1fr)'}}>
            <a href={`/resource/${r.ref}`} onClick={e => {
              if (e.button === 0 && !e.metaKey && !e.ctrlKey) {
                e.preventDefault();
                navigate(`/resource/${r.ref}`);
              }
            }}>{r.title || r.name || r.ref}</a>
            <span>{`${KIND_NAME[r.kind] || r.kind}${r.how === 'about' ? '' : r.how === 'heard in it' ? ' · heard in it' : ' · they’re in it'}`}</span>
            <span className="fu-muted">{r.dated || r.first_seen ? date((r.dated || r.first_seen)!) : ''}</span>
          </li>
        ))}
      </ul>
    </Section>
  );
}

// Their faces to take away, and faces to add: lookalikes above the bar, or another person's (ADR-091).
function PersonFaces({name}: {name: string}) {
  return <FaceEditor person={name} />;
}

function PersonFeed({name}: {name: string}) {
  let [q, setQ] = useState('');
  let [text, setText] = useState('');
  let [page, setPage] = useState(1);
  let feed = useApi<Feed>(`/api/people/${encodeURIComponent(name)}/feed${qs({page, per: 8, lines: 8, q})}`);
  let f = feed.data;
  let pages = f ? Math.max(1, Math.ceil(f.total / f.per_page)) : 1;
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 16})}>
      <SearchField aria-label={`Search ${name}'s lines`} placeholder={`Search what ${name} says`} value={text} onChange={setText}
        onSubmit={v => {
          setQ(v);
          setPage(1);
        }} onClear={() => {
          setQ('');
          setPage(1);
        }} styles={style({width: 360, maxWidth: 'full'})} />
      {!f ? <Loading /> : f.recordings.map(r => {
        let track = {id: r.id, name: r.name, duration: r.duration};
        return (
          <article key={r.id} className={style({display: 'flex', flexDirection: 'column', gap: 8, padding: 16, backgroundColor: 'base', borderRadius: 'lg', borderWidth: 1, borderStyle: 'solid', borderColor: 'gray-200'})}>
            <div className={style({display: 'flex', gap: 12, alignItems: 'baseline', flexWrap: 'wrap'})}>
              <Link href={`/file/${r.id}`} isQuiet><span className={style({font: 'heading-sm'})}>{stem(r.name)}</span></Link>
              <span className={style({font: 'body-sm', color: 'neutral-subdued'})}>{date(r.dated)}, {duration(r.duration)}; speaks {clock(r.seconds)} in {plural(r.count, 'line')} (as {r.label})</span>
            </div>
            {r.lines.map(l => (
              <div key={l.idx} className={style({display: 'flex', gap: 8, alignItems: 'start'})}>
                <PlayFrom track={track} at={l.t0} label={`${name} in ${r.name}`} />
                <div className={style({display: 'flex', flexDirection: 'column', paddingTop: 4})}>
                  <span className={style({font: 'body'})}>{l.text}</span>
                  {l.translation && <span className={style({font: 'body-sm', color: 'neutral-subdued'})}>{l.translation}</span>}
                </div>
              </div>
            ))}
            {r.count > r.lines.length && <Link href={`/file/${r.id}?q=`} isQuiet>{plural(r.count - r.lines.length, 'more line')}</Link>}
          </article>
        );
      })}
      {f && !f.recordings.length && <p className={style({font: 'body', color: 'neutral-subdued'})}>{q ? `${name} never says that.` : 'No lines.'}</p>}
      {pages > 1 && (
        <div className={style({display: 'flex', gap: 8, alignItems: 'center'})}>
          <Button variant="secondary" isDisabled={page <= 1} onPress={() => setPage(page - 1)}>Newer</Button>
          <span className={style({font: 'body-sm'})}>{page} of {pages}</span>
          <Button variant="secondary" isDisabled={page >= pages} onPress={() => setPage(page + 1)}>Older</Button>
        </div>
      )}
    </div>
  );
}

function Tone({name}: {name: string}) {
  let s = useApi<Sentiment>(`/api/people/${encodeURIComponent(name)}/sentiment`);
  if (!s.data) {
    return <Loading />;
  }
  let d = s.data;
  let line = (l: Sentiment['most_positive'][number]) => (
    <div key={`${l.media_id}-${l.idx}`} className={style({display: 'flex', gap: 8, alignItems: 'start'})}>
      <PlayFrom track={{id: l.media_id, name: l.name}} at={l.t0} />
      <div className={style({display: 'flex', flexDirection: 'column', paddingTop: 4})}>
        <span className={style({font: 'body'})}>{l.text}</span>
        <span className={style({font: 'body-xs', color: 'neutral-subdued'})}>{stem(l.name)}, {(l.sentiment > 0 ? '+' : '') + l.sentiment.toFixed(2)}</span>
      </div>
    </div>
  );
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 32})}>
      <Section title="By month" description={`Average ${d.average == null ? '—' : (d.average > 0 ? '+' : '') + d.average.toFixed(2)} over ${plural(d.lines, 'line')}. Read from words${d.vader ? ' (VADER for English and translations, a word list for Roman Urdu)' : ''}: a rough reading, not of the voice.`}>
        <Diverging data={d.by_month.map(m => ({label: m.month, value: m.average, detail: `${plural(m.lines, 'line')}, ${m.positive} warm, ${m.negative} hard`}))} valueLabel="tone" />
      </Section>
      <div className={style({display: 'grid', gridTemplateColumns: {default: ['1fr'], lg: ['1fr', '1fr']}, gap: 32})}>
        <Section title="Warmest lines">{d.most_positive.length ? d.most_positive.map(line) : <span className={style({font: 'body-sm'})}>None stand out.</span>}</Section>
        <Section title="Hardest lines">{d.most_negative.length ? d.most_negative.map(line) : <span className={style({font: 'body-sm'})}>None stand out.</span>}</Section>
      </div>
    </div>
  );
}

interface Merge {
  id: number;
  name: string;
  auto: boolean;
  into_name: string;
  at: number;
  speakers: number;
  still: number;
  recordings: number;
  seconds: number;
  links?: number;          // faces, tags, email addresses and graph entries it brought (ADR-093)
  links_still?: number;    // of those, still here to go back
}
interface SpeakerRow {
  id: number;
  media_id: number;
  file: string;
  dated: number | null;
  label: string;
  seconds: number;
  turns: number;
}

// What makes up a person: voices merged into them (each can be taken back out) and the recordings their
// voice was found in (move some to someone else, or say it isn't them).
function VoiceParts({name, onChange}: {name: string; onChange: () => void}) {
  let merges = useApi<Merge[]>(`/api/voices/${encodeURIComponent(name)}/merges`);
  let speakers = useApi<SpeakerRow[]>(`/api/speakers${qs({voice: name})}`);
  let clips = useApi<{clips: Record<string, Clip>}>(`/api/voices/${encodeURIComponent(name)}/clips`);
  let [selected, setSelected] = useState<Selection>(new Set());
  let [moving, setMoving] = useState(false);
  let ids = selected === 'all' ? (speakers.data || []).map(s => s.id) : [...selected].map(Number);
  let reload = () => {
    merges.reload();
    speakers.reload();
    clips.reload();
    onChange();
  };
  let act = async (fn: () => Promise<any>, done: string) => {
    try {
      await fn();
      ToastQueue.positive(done, {timeout: 4000});
      setSelected(new Set());
      reload();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    }
  };
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 32})}>
      <VoiceSuggestions name={name} onChange={reload} />
      <Section title="People merged into them" description="Each came from merging people, or naming or renaming one voice onto this name. Take one out to make it its own person again, with the recordings, faces, tags and names it brought.">
        <ErrorNote error={merges.error} onRetry={merges.reload} />
        {merges.data && merges.data.length === 0 && <p className={style({font: 'body', color: 'gray-600', margin: 0})}>Nothing merged into {name}.</p>}
        <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
          {(merges.data || []).map(m => (
            <div key={m.id} className={style({display: 'flex', alignItems: 'center', gap: 16, padding: 12, borderRadius: 'lg', backgroundColor: 'layer-1'})}>
              <div className={style({flexGrow: 1})}>
                <div className={style({font: 'title'})}>{m.name}</div>
                <div className={style({font: 'body-sm', color: 'gray-700'})}>
                  {m.auto ? 'A voice' : 'A name you gave'}, merged {date(m.at)}: {m.still === m.speakers ? plural(m.speakers, 'speaker') : `${m.still} of ${plural(m.speakers, 'speaker')} still here`} in {plural(m.recordings, 'recording')}, {duration(m.seconds)}
                  {m.links ? `; also ${plural(m.links, 'face, tag, address or graph entry', 'faces, tags, addresses and graph entries')}` : ''}
                </div>
              </div>
              <Button variant="secondary" isDisabled={!m.still && !m.links_still} onPress={() => act(() => post(`/api/merges/${m.id}/undo`, {}), `${m.name} is their own person again`)}>Take out</Button>
            </div>
          ))}
        </div>
      </Section>
      <Section title="Recordings with their voice" description="Listen to a clip of each. Pick the ones that aren't them: move those to someone else, or leave them unnamed.">
        <ErrorNote error={speakers.error} onRetry={speakers.reload} />
        <TableView aria-label={`Recordings with ${name}`} selectionMode="multiple" selectedKeys={selected} onSelectionChange={setSelected}
          styles={speakers.data?.length ? style({width: 'full'}) : style({width: 'full', height: 240})}
          renderActionBar={() => (
            <ActionBar>
              <ActionButton onPress={() => setMoving(true)}><Text>Move to someone else…</Text></ActionButton>
              <ActionButton onPress={() => act(async () => {
                // remembered, so they aren't suggested back
                await post(`/api/voices/${encodeURIComponent(name)}/reject`, {ids});
                await post('/api/speakers/unname', {ids});
              }, `${plural(ids.length, 'speaker')} no longer ${name}`)}>
                <Text>Not {name}</Text>
              </ActionButton>
            </ActionBar>
          )}>
          <TableHeader>
            <Column width={110}>Listen</Column>
            <Column isRowHeader>Recording</Column>
            <Column width={90}>Speaker</Column>
            <Column width={110} align="end">Talks for</Column>
            <Column width={90} align="end">Turns</Column>
            <Column width={130}>Recorded</Column>
          </TableHeader>
          <TableBody items={speakers.data || []}>
            {s => (
              <Row id={s.id}>
                <Cell><ListenTo media={s.media_id} file={s.file} clip={clips.data?.clips[String(s.id)]} who={name} /></Cell>
                <Cell><Link href={`/file/${s.media_id}`}>{s.file}</Link></Cell>
                <Cell>{s.label}</Cell>
                <Cell>{duration(s.seconds)}</Cell>
                <Cell>{s.turns}</Cell>
                <Cell>{s.dated ? date(s.dated) : ''}</Cell>
              </Row>
            )}
          </TableBody>
        </TableView>
      </Section>
      <DialogContainer onDismiss={() => setMoving(false)}>
        {moving && <MoveDialog count={ids.length} from={name} onMove={to => act(() => post('/api/speakers/name', {ids, name: to}), `Moved ${plural(ids.length, 'speaker')} to ${to}`)} />}
      </DialogContainer>
    </div>
  );
}

function MoveDialog({count, from, onMove}: {count: number; from: string; onMove: (to: string) => void}) {
  let [to, setTo] = useState('');
  return (
    <Dialog size="S">
      {({close}) => (
        <>
          <Heading slot="title">Move {plural(count, 'speaker')} from {from}</Heading>
          <Content>
            <TextField label="To" value={to} onChange={setTo} autoFocus styles={style({width: 'full'})}
              description="Someone's name. A new name makes a new person." />
          </Content>
          <ButtonGroup>
            <Button variant="secondary" onPress={close}>Cancel</Button>
            <Button variant="accent" isDisabled={!to.trim() || to.trim() === from} onPress={() => {
              close();
              onMove(to.trim());
            }}>Move</Button>
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}

/** A row of their faces (the clearest first), linking to all of them. */
function FaceStrip({name, onMore}: {name: string; onMore: () => void}) {
  let res = useApi<{prints: {id: number; image?: string | null}[]}>(`/api/faces/prints${qs({person: name, limit: 8})}`);
  let faces = (res.data?.prints || []).filter(f => f.image).slice(0, 8);
  if (!faces.length) {
    return null;
  }
  return (
    <button type="button" onClick={onMore} aria-label={`${name}’s faces`}
      className={style({display: 'flex', gap: 4, flexWrap: 'wrap', padding: 0, borderWidth: 0, backgroundColor: 'transparent', cursor: 'pointer'})}>
      {faces.map(f => <img key={f.id} src={f.image!} alt="" loading="lazy" width={40} height={40} style={{borderRadius: 8, objectFit: 'cover'}} />)}
    </button>
  );
}
