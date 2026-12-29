// Homes (ADR-097): where things belong for you, the PARA way, organised just enough. A home is a project, an area
// or a resource; homes nest and hold nothing themselves: a home's page shows what's filed in it, the recordings about
// it (they mention its topics) and the people heard in them. "Needs a home" lists the topics, people, datasets and
// collections with no home yet, each with Fusion's guess; "Review" lists the projects due for a look.
import {useEffect, useRef, useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {SegmentedControl, SegmentedControlItem} from '@react-spectrum/s2/SegmentedControl';
import {Switch} from '@react-spectrum/s2/Switch';
import {Text} from '@react-spectrum/s2/Text';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import Add from '@react-spectrum/s2/icons/Add';
import {Linked} from '../mention/Linked';
import {MentionArea} from '../mention/MentionArea';
import {del, get, patch, post, put, qs, useApi} from '../api';
import {ago, date, plural} from '../format';
import {navigate} from '../router';
import {useEvents} from '../events';
import {runInBackground} from '../jobs';
import {Empty, ErrorNote, Page, PageHeader} from '../components/Page';
import {TodoList} from './TodosPage';
import './homes.css';

export type Kind = 'project' | 'area' | 'resource';

export interface Home {
  id: number;
  kind: Kind;
  name: string;
  parent_id: number | null;
  status: 'active' | 'paused' | 'done' | null;
  archived: boolean;
  review_every_days: number | null;
  last_reviewed: number | null;
  next_review: number | null;
  due: boolean;
  aliases: string[];
  note: string | null;
  by: string;
  created: number;
  updated: number;
  filed?: number;
  children?: number;
}

interface Overview {
  homes: Home[];
  needs: number;
  due: number;
  seed: {topics: number; projects: number};
}

interface Thing {
  target: string;
  name: string;
  kind: string;
  detail: string;
  href: string;
  weight?: number;
  by?: string;
  confirmed?: number;
  suggested?: {home_id: number; home: string; by: string; score: number; why: string} | null;
}

interface HomePageData {
  home: Home;
  path: {id: number; kind: Kind; name: string}[];
  children: Home[];
  filed: (Thing & {home_id: number; home: string})[];
  recordings: {id: number; name: string; mentions: number; created: string | null; target: string; href: string}[];
  people: {id: number; name: string; recordings: number; href: string}[];
}

export const KIND_WORDS: Record<Kind, [string, string]> = {
  project: ['Project', 'Projects'],
  area: ['Area', 'Areas'],
  resource: ['Resource', 'Resources']
};
const KIND_HELP: Record<Kind, string> = {
  project: 'Something you finish, with a status and a look every few days',
  area: 'A part of life or work you keep up, with no end',
  resource: 'A subject you collect things about'
};
const NEEDS_KINDS: [string, string][] = [['', 'Everything'], ['e', 'Topics'], ['t', 'Ontology topics'],
  ['g', 'Groups'], ['v', 'People'], ['d', 'Datasets'], ['c', 'Collections']];

const row = style({display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap'});
const muted = style({font: 'body-sm', color: 'neutral-subdued'});
const card = style({display: 'flex', flexDirection: 'column', gap: 8, padding: 16, borderRadius: 'lg', backgroundColor: 'gray-50'});

function go(href: string) {
  return (e: React.MouseEvent) => {
    if (e.button === 0 && !e.metaKey && !e.ctrlKey) {
      e.preventDefault();
      navigate(href);
    }
  };
}

function Link({href, children}: {href: string; children: React.ReactNode}) {
  return <a href={href} onClick={go(href)}>{children}</a>;
}

function oops(e: unknown) {
  ToastQueue.negative(e instanceof Error ? e.message : String(e));
}

/** Files things into a home (or takes them out, with null), with Undo. */
export async function fileInto(targets: string[], home: Home | {id: number; name: string} | null, done?: () => void) {
  try {
    let out = await put<{filed: {target: string; before: number | null}[]}>('/api/homes/file', {targets, home_id: home?.id ?? null});
    done?.();
    let what = targets.length === 1 ? 'It' : plural(targets.length, 'thing');
    ToastQueue.positive(home ? `${what} ${targets.length === 1 ? 'is' : 'are'} in ${home.name} now` : `${what} ${targets.length === 1 ? 'has' : 'have'} no home now`, {
      timeout: 6000, actionLabel: 'Undo', shouldCloseOnAction: true,
      onAction: async () => {
        // each back where it was
        let groups = new Map<number | null, string[]>();
        for (let f of out.filed) {
          groups.set(f.before, [...(groups.get(f.before) || []), f.target]);
        }
        for (let [before, ts] of groups) {
          await put('/api/homes/file', {targets: ts, home_id: before}).catch(oops);
        }
        done?.();
      }
    });
  } catch (e) {
    oops(e);
  }
}

/** A picker of homes (archived ones left out), for filing. */
export function HomePicker({homes, value, onChange, label = 'Home', exclude, showLabel}: {
  homes: Home[]; value: number | null; onChange: (id: number | null) => void; label?: string; exclude?: number; showLabel?: boolean;
}) {
  let open = homes.filter(h => !h.archived && h.id !== exclude);
  return (
    <Picker label={showLabel ? label : undefined} aria-label={label} placeholder="No home" value={value == null ? 'none' : String(value)}
      onChange={k => onChange(k === 'none' || k == null ? null : Number(k))} styles={style({width: 260})}>
      {[<PickerItem key="none" id="none">No home</PickerItem>,
        ...open.map(h => <PickerItem key={h.id} id={String(h.id)} textValue={h.name}>{`${h.name} (${KIND_WORDS[h.kind][0].toLowerCase()})`}</PickerItem>)]}
    </Picker>
  );
}

function NewHome({parent, onMade}: {parent?: Home; onMade: (h: Home) => void}) {
  let [kind, setKind] = useState<Kind>(parent?.kind === 'area' ? 'project' : parent?.kind || 'project');
  let [name, setName] = useState('');
  let [busy, setBusy] = useState(false);
  let make = async () => {
    if (!name.trim()) {
      return;
    }
    setBusy(true);
    try {
      let h = await post<Home>('/api/homes', {kind, name: name.trim(), parent_id: parent?.id});
      setName('');
      onMade(h);
    } catch (e) {
      oops(e);
    } finally {
      setBusy(false);
    }
  };
  return (
    <form className={row} onSubmit={e => { e.preventDefault(); make(); }}>
      <Picker aria-label="Kind" value={kind} onChange={k => setKind(k as Kind)} styles={style({width: 130})}>
        {(['project', 'area', 'resource'] as Kind[]).map(k => <PickerItem key={k} id={k} textValue={KIND_WORDS[k][0]}>{KIND_WORDS[k][0]}</PickerItem>)}
      </Picker>
      <TextField aria-label="Name" placeholder={parent ? `A new home in ${parent.name}` : 'A new home: its name'} value={name}
        onChange={setName} styles={style({flexGrow: 1, minWidth: 160})} />
      <Button variant="accent" type="submit" isPending={busy} isDisabled={!name.trim()}><Add /><Text>Add</Text></Button>
    </form>
  );
}

/** The homes, nested under their parents, by kind. */
function Tree({homes, current, showArchived}: {homes: Home[]; current: number | null; showArchived: boolean}) {
  let shown = homes.filter(h => showArchived || !h.archived);
  let ids = new Set(shown.map(h => h.id));
  let kids = new Map<number, Home[]>();
  for (let h of shown) {
    if (h.parent_id != null && ids.has(h.parent_id)) {
      kids.set(h.parent_id, [...(kids.get(h.parent_id) || []), h]);
    }
  }
  let item = (h: Home, depth: number): React.ReactNode => (
    <li key={h.id}>
      <a href={`/homes/${h.id}`} onClick={go(`/homes/${h.id}`)} aria-current={current === h.id ? 'page' : undefined}
        className="fu-home-link" style={{paddingLeft: 8 + depth * 16}}>
        <span>{h.name}</span>
        <span className={muted}>
          {h.archived ? 'archived' : h.due ? 'due for a look' : h.status && h.status !== 'active' ? h.status : (h.filed || 0) > 0 ? String(h.filed) : ''}
        </span>
      </a>
      {(kids.get(h.id) || []).length > 0 && <ul>{kids.get(h.id)!.map(k => item(k, depth + 1))}</ul>}
    </li>
  );
  return (
    <nav aria-label="Homes" className="fu-home-tree">
      {(['project', 'area', 'resource'] as Kind[]).map(k => {
        let top = shown.filter(h => h.kind === k && (h.parent_id == null || !ids.has(h.parent_id)));
        return (
          <section key={k}>
            <h3 title={KIND_HELP[k]}>{KIND_WORDS[k][1]}</h3>
            {top.length ? <ul>{top.map(h => item(h, 0))}</ul>
              : <p className={muted}>{shown.some(h => h.kind === k) ? 'All inside other homes' : `No ${KIND_WORDS[k][1].toLowerCase()} yet`}</p>}
          </section>
        );
      })}
    </nav>
  );
}

function ThingRow({t, homes, onChanged, here}: {t: Thing; homes: Home[]; onChanged: () => void; here?: Home}) {
  return (
    <li className={row} style={{justifyContent: 'space-between', padding: '6px 0', borderBottom: '1px solid var(--fu-line, #8882)'}}>
      <span className={row}>
        <span className="fu-chip">{t.kind}</span>
        <Link href={t.href}>{t.name || t.target}</Link>
        {t.detail && t.kind !== 'dataset' && <span className={muted}>{t.detail}</span>}
        {t.weight ? <span className={muted}>{plural(t.weight, 'mention')}</span> : null}
        {here && t.by && t.by !== 'you' && <span className={muted}>{`filed by ${t.by === 'upgrade' ? 'the upgrade' : `a guess (${t.by})`}`}</span>}
      </span>
      <span className={row}>
        {t.suggested && (
          <ActionButton size="S" aria-label={`Put in ${t.suggested.home}: ${t.suggested.why}`} onPress={() => fileInto([t.target], {id: t.suggested!.home_id, name: t.suggested!.home}, onChanged)}>
            {`Put in ${t.suggested.home}`}
          </ActionButton>
        )}
        <HomePicker homes={homes} label={here ? 'Move to' : 'File in'} value={here?.id ?? null} 
          onChange={id => fileInto([t.target], id == null ? null : homes.find(h => h.id === id) || null, onChanged)} />
      </span>
    </li>
  );
}

function Needs({homes, onChanged}: {homes: Home[]; onChanged: () => void}) {
  let [kind, setKind] = useState('');
  let [page, setPage] = useState(0);
  let per = 50;
  let res = useApi<{total: number; counts: Record<string, number>; items: Thing[]}>(`/api/homes/needs${qs({kind, limit: per, offset: page * per})}`);
  let reload = () => { res.reload(); onChanged(); };
  useEffect(() => setPage(0), [kind]);
  let guessed = (res.data?.items || []).filter(t => t.suggested).length;
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
      <div className={row} style={{justifyContent: 'space-between'}}>
        <Picker aria-label="What" value={kind || 'all'} onChange={k => setKind(k === 'all' ? '' : String(k))} styles={style({width: 220})}>
          {NEEDS_KINDS.map(([k, w]) => (
            <PickerItem key={k || 'all'} id={k || 'all'} textValue={w}>
              {k && res.data?.counts?.[k] != null ? `${w} (${res.data.counts[k].toLocaleString()})` : w}
            </PickerItem>
          ))}
        </Picker>
        <span className={row}>
        {homes.length > 0 && (
          <ActionButton onPress={() => runInBackground({
            title: 'Guessing homes with AI',
            request: () => post('/api/homes/ai'),
            done: job => `Guessing homes with AI: ${plural(job.result?.guessed ?? 0, 'guess', 'guesses')} from ${plural(job.result?.asked ?? 0, 'thing')} asked about`,
            onEnd: reload
          })}>Ask AI to guess</ActionButton>
        )}
        {guessed > 0 && (
          <Button variant="secondary" onPress={async () => {
            try {
              let out = await post<{filed: number}>('/api/homes/suggestions', {limit: 500});
              ToastQueue.positive(`${plural(out.filed, 'thing')} filed where Fusion guessed`, {timeout: 5000});
              reload();
            } catch (e) {
              oops(e);
            }
          }}>Put every guess in its home</Button>
        )}
        </span>
      </div>
      <ErrorNote error={res.error} onRetry={res.reload} />
      {res.data && res.data.total === 0 && (
        <Empty title="Everything has a home">New topics, people and datasets show up here until they're filed.</Empty>
      )}
      {res.data && res.data.total > 0 && (
        <>
          <p className={muted}>{`${plural(res.data.total, 'thing')} with no home, the most mentioned first.`}{homes.length ? '' : ' Make a home first (Homes, on the left).'}</p>
          <ul className={style({listStyleType: 'none', padding: 0, margin: 0})}>
            {res.data.items.map(t => <ThingRow key={t.target} t={t} homes={homes} onChanged={reload} />)}
          </ul>
          <div className={row}>
            <Button variant="secondary" isDisabled={page === 0} onPress={() => setPage(p => p - 1)}>Back</Button>
            <span className={muted}>{`${page * per + 1}–${Math.min((page + 1) * per, res.data.total)} of ${res.data.total.toLocaleString()}`}</span>
            <Button variant="secondary" isDisabled={(page + 1) * per >= res.data.total} onPress={() => setPage(p => p + 1)}>More</Button>
          </div>
        </>
      )}
    </div>
  );
}

function Review({homes, onChanged}: {homes: Home[]; onChanged: () => void}) {
  let due = homes.filter(h => h.due);
  let soon = homes.filter(h => !h.due && !h.archived && h.next_review).sort((a, b) => (a.next_review || 0) - (b.next_review || 0));
  let reviewed = async (h: Home) => {
    try {
      await post(`/api/homes/${h.id}/reviewed`);
      onChanged();
    } catch (e) {
      oops(e);
    }
  };
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
      {due.length === 0 && <Empty title="Nothing to look at now">Projects ask for a look every few days (7 unless you change it).</Empty>}
      {due.map(h => (
        <div key={h.id} className={card}>
          <div className={row} style={{justifyContent: 'space-between'}}>
            <span className={row}><Link href={`/homes/${h.id}`}><b>{h.name}</b></Link>
              <span className={muted}>{h.last_reviewed ? `last looked at ${ago(h.last_reviewed)}` : `made ${ago(h.created)}`}</span></span>
            <span className={row}>
              <Button variant="accent" onPress={() => reviewed(h)}>Looked at it</Button>
              <ActionButton onPress={() => patch(`/api/homes/${h.id}`, {status: 'done'}).then(onChanged, oops)}>It's done</ActionButton>
              <ActionButton onPress={() => patch(`/api/homes/${h.id}`, {archived: true}).then(onChanged, oops)}>Archive</ActionButton>
            </span>
          </div>
        </div>
      ))}
      {soon.length > 0 && <p className={muted}>{`Next: ${soon.slice(0, 5).map(h => `${h.name} ${date(h.next_review!)}`).join(', ')}`}</p>}
    </div>
  );
}

function HomeView({id, homes, onChanged}: {id: number; homes: Home[]; onChanged: () => void}) {
  let res = useApi<HomePageData>(`/api/homes/${id}`);
  let reload = () => { res.reload(); onChanged(); };
  useEvents(ev => {
    if (ev?.type === 'homes') {
      res.reload();
    }
  });
  let [name, setName] = useState('');
  let [aliases, setAliases] = useState('');
  let [note, setNote] = useState('');
  let [doneToo, setDoneToo] = useState(false);
  let h = res.data?.home;
  useEffect(() => {
    if (h) {
      setName(h.name);
      setAliases(h.aliases.join(', '));
      setNote(h.note || '');
    }
  }, [h?.id, h?.updated]); // eslint-disable-line react-hooks/exhaustive-deps
  if (res.error) {
    return <ErrorNote error={res.error} onRetry={res.reload} />;
  }
  if (!res.data || !h) {
    return <p className={muted}>Loading…</p>;
  }
  let d = res.data;
  let save = (body: Omit<Partial<Home>, 'aliases'> & {aliases?: string}) => patch(`/api/homes/${id}`, body).then(reload, oops);
  let remove = async () => {
    try {
      let gone = await del(`/api/homes/${id}`);
      onChanged();
      navigate('/homes');
      ToastQueue.neutral(`${h!.name} deleted: what was in it needs a home again`, {
        timeout: 8000, actionLabel: 'Undo', shouldCloseOnAction: true,
        onAction: () => post<Home>('/api/homes/restore', gone).then(back => { onChanged(); navigate(`/homes/${back.id}`); }, oops)
      });
    } catch (e) {
      oops(e);
    }
  };
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 16})}>
      <nav aria-label="Where it is" className={muted}>
        <Link href="/homes">Homes</Link>
        {d.path.map(p => <span key={p.id}>{' › '}<Link href={`/homes/${p.id}`}>{p.name}</Link></span>)}
      </nav>
      <div className={row} style={{justifyContent: 'space-between'}}>
        <form className={row} onSubmit={e => { e.preventDefault(); if (name.trim() && name.trim() !== h!.name) save({name: name.trim()}); }}>
          <span className="fu-chip">{KIND_WORDS[h.kind][0]}</span>
          <TextField aria-label="Name" value={name} onChange={setName} onBlur={() => name.trim() && name.trim() !== h!.name && save({name: name.trim()})}
            styles={style({width: 320})} />
          {h.archived && <span className="fu-status" data-tone="warn">Archived</span>}
          {h.due && <span className="fu-status" data-tone="info">Due for a look</span>}
        </form>
        <span className={row}>
          {h.kind === 'project' && (
            <Picker aria-label="Status" value={h.status || 'active'} onChange={k => save({status: k as Home['status']})} styles={style({width: 120})}>
              <PickerItem id="active">Active</PickerItem>
              <PickerItem id="paused">Paused</PickerItem>
              <PickerItem id="done">Done</PickerItem>
            </Picker>
          )}
          <ActionButton onPress={() => save({archived: !h!.archived})}>{h.archived ? 'Bring back' : 'Archive'}</ActionButton>
          <ActionButton onPress={remove}>Delete</ActionButton>
        </span>
      </div>
      <div className={row}>
        <Picker label="Kind" value={h.kind} onChange={k => save({kind: k as Kind})} styles={style({width: 140})}>
          {(['project', 'area', 'resource'] as Kind[]).map(k => <PickerItem key={k} id={k} textValue={KIND_WORDS[k][0]}>{KIND_WORDS[k][0]}</PickerItem>)}
        </Picker>
        <HomePicker homes={homes} label="Inside" showLabel value={h.parent_id} exclude={h.id} onChange={p => save({parent_id: p})} />
        <TextField label="Other words for it" description="Things with these words in their names are guessed to belong here"
          value={aliases} onChange={setAliases} onBlur={() => aliases !== h!.aliases.join(', ') && save({aliases})} styles={style({width: 300})} />
        {h.kind === 'project' && (
          <TextField label="Look again every (days)" value={h.review_every_days == null ? '' : String(h.review_every_days)}
            onChange={v => { if (/^\d*$/.test(v)) { save({review_every_days: v ? Number(v) : null}); } }} styles={style({width: 160})} />
        )}
      </div>
      <MentionArea line label="Note" value={note} onChange={setNote} onBlur={() => note !== (h!.note || '') && save({note})} />

      <section className={card}>
        <h3 className={style({font: 'title', margin: 0})}>To-dos</h3>
        <TodoList home={id} homes={homes} done={doneToo} onDone={setDoneToo} />
      </section>

      <section className={card}>
        <h3 className={style({font: 'title', margin: 0})}>Homes in it</h3>
        {d.children.length > 0 && (
          <ul className={style({margin: 0})}>
            {d.children.map(c => <li key={c.id}><Link href={`/homes/${c.id}`}>{c.name}</Link> <span className={muted}>{`${KIND_WORDS[c.kind][0].toLowerCase()}${c.filed ? `, ${plural(c.filed, 'thing')}` : ''}${c.archived ? ', archived' : ''}`}</span></li>)}
          </ul>
        )}
        <NewHome parent={h} onMade={reload} />
      </section>

      <section className={card}>
        <h3 className={style({font: 'title', margin: 0})}>{`Filed here (${d.filed.length})`}</h3>
        {d.filed.length === 0
          ? <p className={muted}>Nothing yet. File topics, people, datasets and collections from Needs a home, or from their own pages.</p>
          : <ul className={style({listStyleType: 'none', padding: 0, margin: 0})}>
              {d.filed.map(t => <ThingRow key={t.target} t={t} homes={homes} here={homes.find(x => x.id === t.home_id) || h} onChanged={reload} />)}
            </ul>}
      </section>

      <section className={card}>
        <h3 className={style({font: 'title', margin: 0})}>{`Recordings about it (${d.recordings.length})`}</h3>
        <p className={muted}>The recordings that mention the topics filed here, the most mentions first.</p>
        {d.recordings.length > 0 && (
          <ul className={style({margin: 0})}>
            {d.recordings.map(r => <li key={r.id}><Link href={r.href}>{r.name}</Link> <span className={muted}>{plural(r.mentions, 'mention')}</span></li>)}
          </ul>
        )}
      </section>

      {d.people.length > 0 && (
        <section className={card}>
          <h3 className={style({font: 'title', margin: 0})}>People heard in them</h3>
          <div className={row}>
            {d.people.map(p => <Link key={p.id} href={p.href}><span className="fu-chip">{`${p.name} · ${p.recordings}`}</span></Link>)}
          </div>
        </section>
      )}
      <section className={card}><Linked of={`h${id}`} /></section>
    </div>
  );
}

export default function HomesPage({id, view}: {id?: number; view?: 'needs' | 'review'}) {
  let res = useApi<Overview>('/api/homes');
  let [showArchived, setShowArchived] = useState(false);
  let tick = useRef(0);
  useEvents(ev => {
    if (ev?.type === 'homes') {
      res.reload();
    }
  });
  let homes = res.data?.homes || [];
  let tab = id != null ? 'home' : view || 'homes';
  let seed = res.data?.seed;
  let seedable = (seed?.topics || 0) + (seed?.projects || 0);
  let made = (h: Home) => { res.reload(); navigate(`/homes/${h.id}`); };
  return (
    <Page width="full">
      <PageHeader title="Homes" description="Where things belong for you: projects you finish, areas you keep up and resources you collect. Organise just enough: file a topic once and its recordings follow."
        actions={
          <SegmentedControl aria-label="Show" selectedKey={tab === 'home' ? 'homes' : tab} onSelectionChange={k => navigate(k === 'homes' ? '/homes' : `/homes/${k}`)}>
            <SegmentedControlItem id="homes">Homes</SegmentedControlItem>
            <SegmentedControlItem id="needs">{`Needs a home${res.data?.needs ? ` (${res.data.needs.toLocaleString()})` : ''}`}</SegmentedControlItem>
            <SegmentedControlItem id="review">{`Review${res.data?.due ? ` (${res.data.due})` : ''}`}</SegmentedControlItem>
          </SegmentedControl>
        } />
      <ErrorNote error={res.error} onRetry={res.reload} />
      <div className="fu-homes">
        <aside className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
          <NewHome onMade={made} />
          <Tree homes={homes} current={id ?? null} showArchived={showArchived} />
          {homes.some(h => h.archived) && <Switch isSelected={showArchived} onChange={setShowArchived}>Show archived</Switch>}
        </aside>
        <div key={tick.current}>
          {tab === 'needs' && <Needs homes={homes} onChanged={res.reload} />}
          {tab === 'review' && <Review homes={homes} onChanged={res.reload} />}
          {tab === 'home' && id != null && <HomeView key={id} id={id} homes={homes} onChanged={res.reload} />}
          {tab === 'homes' && (
            <div className={style({display: 'flex', flexDirection: 'column', gap: 16})}>
              {seedable > 0 && (
                <div className={card}>
                  <Text>{[seed!.topics ? `${plural(seed!.topics, 'topic')} marked project, area or resource` : '', seed!.projects ? `${plural(seed!.projects, 'project')} the graph found` : ''].filter(Boolean).join(' and ') + ' can become homes, each with its topic filed in it.'}</Text>
                  <div className={row}>
                    <Button variant="accent" onPress={async () => {
                      try {
                        let out = await post<{made: number; filed: number}>('/api/homes/seed');
                        ToastQueue.positive(`${plural(out.made, 'home')} made`, {timeout: 5000});
                        res.reload();
                      } catch (e) {
                        oops(e);
                      }
                    }}>Make these homes</Button>
                  </div>
                </div>
              )}
              {homes.length === 0 && !res.loading && (
                <Empty title="No homes yet">Add a project, an area or a resource on the left. Then file topics into them from Needs a home.</Empty>
              )}
              {homes.length > 0 && (
                <div className="fu-home-cards">
                  {homes.filter(h => !h.archived && h.parent_id == null).map(h => (
                    <a key={h.id} href={`/homes/${h.id}`} onClick={go(`/homes/${h.id}`)} className={card}>
                      <span className={row}><span className="fu-chip">{KIND_WORDS[h.kind][0]}</span><b>{h.name}</b></span>
                      <span className={muted}>{[plural(h.filed || 0, 'thing'), h.children ? plural(h.children, 'home') : '', h.due ? 'due for a look' : h.status && h.status !== 'active' ? h.status : ''].filter(Boolean).join(' · ')}</span>
                    </a>
                  ))}
                </div>
              )}
            </div>
          )}
        </div>
      </div>
    </Page>
  );
}

/** A thing's home, with a picker to file it: for topic, person, dataset and collection pages. */
export function HomeOf({target}: {target: string}) {
  let [homes, setHomes] = useState<Home[] | null>(null);
  let of = useApi<{home: Home | null; how: string | null}>(`/api/homes/of${qs({target})}`);
  useEffect(() => {
    get<Overview>('/api/homes').then(o => setHomes(o.homes), () => setHomes([]));
  }, []);
  useEvents(ev => {
    if (ev?.type === 'homes') {
      of.reload();
    }
  });
  if (!homes || !of.data) {
    return null;
  }
  if (!homes.length) {
    return <span className={muted}><Link href="/homes">Homes</Link>: none made yet</span>;
  }
  let h = of.data.home;
  return (
    <span className={row}>
      <HomePicker homes={homes} label="Home" value={of.data.how === 'filed' ? h?.id ?? null : null}
        onChange={id => fileInto([target], id == null ? null : homes.find(x => x.id === id) || null, of.reload)} />
      {h && <Link href={`/homes/${h.id}`}>{of.data.how === 'topics' ? `from its topics: ${h.name}` : 'Open its home'}</Link>}
    </span>
  );
}
