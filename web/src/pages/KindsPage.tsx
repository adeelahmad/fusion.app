// Kinds of things (ADR-098): what each thing in the graph is. A kind (Person, Organisation, Place, Event, Project or
// one of your own) can sit under another (a Company is an Organisation); a thing has one kind or none (a "Thing").
// Relations say how things link (works on, member of, located in), each from one kind to another. "Needs a kind"
// lists the graph things no kind covers yet, with Fusion's guess. A home says where a thing belongs; a kind says what
// it is.
import {useEffect, useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Content} from '@react-spectrum/s2/Content';
import {Dialog, DialogTrigger} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {SearchField} from '@react-spectrum/s2/SearchField';
import {SegmentedControl, SegmentedControlItem} from '@react-spectrum/s2/SegmentedControl';
import {Text} from '@react-spectrum/s2/Text';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import Add from '@react-spectrum/s2/icons/Add';
import {del, get, patch, post, put, qs, useApi} from '../api';
import {plural} from '../format';
import {navigate} from '../router';
import {useEvents} from '../events';
import {runInBackground} from '../jobs';
import {Empty, ErrorNote, Page, PageHeader} from '../components/Page';
import './homes.css';

export interface KindRow {
  id: number;
  name: string;
  parent_id: number | null;
  definition: string | null;
  graph_types: string[];
  aliases: string[];
  examples: string[];
  dbpedia: string[];
  state: string;
  by: string | null;
  things: number;
  updated: number | null;
}

export interface Relation {
  id: number;
  name: string;
  domain_id: number | null;
  range_id: number | null;
  domain: string | null;
  range: string | null;
  definition: string | null;
  state: string;
  links: number;
}

interface Overview {
  classes: KindRow[];
  relations: Relation[];
  needs: number;
  seedable: boolean;
  graph_types: string[];
}

interface Need {
  target: string;
  name: string;
  type: string;
  href: string;
  guess: {class_id: number; name: string; how: string; score: number} | null;
}

interface Classed {target: string; class_id: number | null; before: number | null; type_before: string | null}

const row = style({display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap'});
const muted = style({font: 'body-sm', color: 'neutral-subdued'});
const card = style({display: 'flex', flexDirection: 'column', gap: 8, padding: 16, borderRadius: 'lg', backgroundColor: 'gray-50'});
const plain = style({listStyleType: 'none', padding: 0, margin: 0});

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

const words = (w: string) => w.replace(/_/g, ' ');
const an = (w: string) => (/^[aeiou]/i.test(w) ? 'an ' : 'a ') + w;
const kept = (ks: KindRow[]) => ks.filter(k => k.state !== 'rejected');

/** Gives things a kind (or none, with null), with Undo that puts each kind (and graph type) back. */
export async function classify(targets: string[], kind: {id: number; name: string} | null, done?: () => void) {
  try {
    let out = await put<{classed: Classed[]}>('/api/kinds/classify', {targets, class_id: kind?.id ?? null});
    done?.();
    let what = targets.length === 1 ? 'It' : plural(targets.length, 'thing');
    let one = targets.length === 1;
    ToastQueue.positive(kind ? `${what} ${one ? 'is' : 'are'} ${one ? an(kind.name) : kind.name} now` : `${what} ${one ? 'has' : 'have'} no kind of ${one ? 'its' : 'their'} own now`, {
      timeout: 6000, actionLabel: 'Undo', shouldCloseOnAction: true,
      onAction: async () => {
        for (let c of out.classed) {
          await put('/api/kinds/classify', {targets: [c.target], class_id: c.before, type: c.type_before}).catch(oops);
        }
        done?.();
      }
    });
  } catch (e) {
    oops(e);
  }
}

/** A picker of kinds, nested names shown with their parents. */
export function KindPicker({kinds, value, onChange, label = 'Kind', showLabel, exclude, none = 'No kind', width = 220}: {
  kinds: KindRow[]; value: number | null; onChange: (id: number | null) => void; label?: string; showLabel?: boolean;
  exclude?: number; none?: string; width?: number;
}) {
  let byId = new Map(kinds.map(k => [k.id, k]));
  let path = (k: KindRow) => {
    let names = [k.name];
    let seen = new Set([k.id]);
    let p = k.parent_id != null ? byId.get(k.parent_id) : undefined;
    while (p && !seen.has(p.id)) {
      names.unshift(p.name);
      seen.add(p.id);
      p = p.parent_id != null ? byId.get(p.parent_id) : undefined;
    }
    return names.join(' › ');
  };
  let list = kept(kinds).filter(k => k.id !== exclude).map(k => ({k, p: path(k)})).sort((a, b) => a.p.localeCompare(b.p));
  return (
    <Picker label={showLabel ? label : undefined} aria-label={label} placeholder={none} value={value == null ? 'none' : String(value)}
      onChange={k => onChange(k === 'none' || k == null ? null : Number(k))} styles={style({width: 220})} UNSAFE_style={{width}}>
      {[<PickerItem key="none" id="none">{none}</PickerItem>,
        ...list.map(({k, p}) => <PickerItem key={k.id} id={String(k.id)} textValue={p}>{p}</PickerItem>)]}
    </Picker>
  );
}

function Tree({kinds, current}: {kinds: KindRow[]; current: number | null}) {
  let shown = kept(kinds);
  let ids = new Set(shown.map(k => k.id));
  let kids = new Map<number, KindRow[]>();
  for (let k of shown) {
    if (k.parent_id != null && ids.has(k.parent_id)) {
      kids.set(k.parent_id, [...(kids.get(k.parent_id) || []), k]);
    }
  }
  let item = (k: KindRow, depth: number): React.ReactNode => (
    <li key={k.id}>
      <a href={`/kinds/${k.id}`} onClick={go(`/kinds/${k.id}`)} aria-current={current === k.id ? 'page' : undefined}
        className="fu-home-link" style={{paddingLeft: 8 + depth * 16}}>
        <span>{k.name}</span>
        <span className={muted}>{k.things ? k.things.toLocaleString() : ''}</span>
      </a>
      {(kids.get(k.id) || []).length > 0 && <ul>{kids.get(k.id)!.map(c => item(c, depth + 1))}</ul>}
    </li>
  );
  let top = shown.filter(k => k.parent_id == null || !ids.has(k.parent_id));
  return (
    <nav aria-label="Kinds" className="fu-home-tree">
      <h3>Kinds</h3>
      {top.length ? <ul>{top.map(k => item(k, 0))}</ul> : <p className={muted}>No kinds yet</p>}
    </nav>
  );
}

function NewKind({parent, onMade}: {parent?: KindRow; onMade: (k: KindRow) => void}) {
  let [name, setName] = useState('');
  let [busy, setBusy] = useState(false);
  let make = async () => {
    if (!name.trim()) {
      return;
    }
    setBusy(true);
    try {
      let k = await post<KindRow>('/api/kinds/classes', {name: name.trim(), parent_id: parent?.id});
      setName('');
      onMade(k);
    } catch (e) {
      oops(e);
    } finally {
      setBusy(false);
    }
  };
  return (
    <form className={row} onSubmit={e => { e.preventDefault(); make(); }}>
      <TextField aria-label="Name" placeholder={parent ? `A kind of ${parent.name}` : 'A new kind: its name'} value={name}
        onChange={setName} styles={style({flexGrow: 1, minWidth: 160})} />
      <Button variant="accent" type="submit" isPending={busy} isDisabled={!name.trim()}><Add /><Text>Add</Text></Button>
    </form>
  );
}

function KindView({id, all, onChanged}: {id: number; all: Overview; onChanged: () => void}) {
  let k = all.classes.find(x => x.id === id);
  let [name, setName] = useState('');
  let [definition, setDefinition] = useState('');
  let [aliases, setAliases] = useState('');
  let [examples, setExamples] = useState('');
  let [dbpedia, setDbpedia] = useState('');
  useEffect(() => {
    if (k) {
      setName(k.name);
      setDefinition(k.definition || '');
      setAliases(k.aliases.join(', '));
      setExamples(k.examples.join(', '));
      setDbpedia(k.dbpedia.join(', '));
    }
  }, [k?.id, k?.updated]); // eslint-disable-line react-hooks/exhaustive-deps
  if (!k) {
    return <Empty title="No such kind">It may have been deleted.</Empty>;
  }
  let save = (body: Record<string, unknown>) => patch(`/api/kinds/classes/${id}`, body).then(onChanged, oops);
  let parent = k.parent_id != null ? all.classes.find(x => x.id === k.parent_id) : undefined;
  let children = all.classes.filter(x => x.parent_id === id);
  let rels = all.relations.filter(r => r.domain_id === id || r.range_id === id);
  let remove = async () => {
    try {
      let gone = await del(`/api/kinds/classes/${id}`);
      onChanged();
      navigate('/kinds');
      ToastQueue.neutral(`${k!.name} deleted: its things follow their graph type again`, {
        timeout: 8000, actionLabel: 'Undo', shouldCloseOnAction: true,
        onAction: () => post<KindRow>('/api/kinds/restore', gone).then(back => { onChanged(); navigate(`/kinds/${back.id}`); }, oops)
      });
    } catch (e) {
      oops(e);
    }
  };
  let blurSave = (field: string, value: string, was: string) => () => value !== was && save({[field]: value});
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 16})}>
      <nav aria-label="Where it is" className={muted}>
        <Link href="/kinds">Kinds</Link>
        {parent && <span>{' › '}<Link href={`/kinds/${parent.id}`}>{parent.name}</Link></span>}
      </nav>
      <div className={row} style={{justifyContent: 'space-between'}}>
        <form className={row} onSubmit={e => { e.preventDefault(); if (name.trim() && name.trim() !== k!.name) save({name: name.trim()}); }}>
          <TextField aria-label="Name" value={name} onChange={setName} onBlur={() => name.trim() && name.trim() !== k!.name && save({name: name.trim()})}
            styles={style({width: 320})} />
          <span className={muted}>{plural(k.things, 'thing')}</span>
        </form>
        <ActionButton onPress={remove}>Delete</ActionButton>
      </div>
      <div className={row}>
        <KindPicker kinds={all.classes} label="A kind of" showLabel none="Nothing above it" value={k.parent_id} exclude={k.id}
          onChange={p => save({parent_id: p})} width={260} />
        <Picker label="Covers the graph type" value={k.graph_types[0] || 'none'} styles={style({width: 200})}
          onChange={t => save({graph_types: t === 'none' ? [] : [String(t)]})}>
          {[<PickerItem key="none" id="none">None of its own</PickerItem>,
            ...all.graph_types.filter(t => t !== 'Date').map(t => <PickerItem key={t} id={t}>{t}</PickerItem>)]}
        </Picker>
      </div>
      <TextField label="What it is" value={definition} onChange={setDefinition}
        onBlur={blurSave('definition', definition, k.definition || '')} styles={style({width: 'full'})} />
      <div className={row}>
        <TextField label="Other words for it" description="A thing with one of these in its name is guessed to be this kind"
          value={aliases} onChange={setAliases} onBlur={blurSave('aliases', aliases, k.aliases.join(', '))} styles={style({width: 300})} />
        <TextField label="DBpedia classes" description="Things DBpedia says are one of these are guessed to be this kind"
          value={dbpedia} onChange={setDbpedia} onBlur={blurSave('dbpedia', dbpedia, k.dbpedia.join(', '))} styles={style({width: 300})} />
        <TextField label="Examples" value={examples} onChange={setExamples}
          onBlur={blurSave('examples', examples, k.examples.join(', '))} styles={style({width: 300})} />
      </div>
      <section className={card}>
        <h3 className={style({font: 'title', margin: 0})}>Kinds of it</h3>
        {children.length > 0 && (
          <ul className={style({margin: 0})}>
            {children.map(c => <li key={c.id}><Link href={`/kinds/${c.id}`}>{c.name}</Link> <span className={muted}>{plural(c.things, 'thing')}</span></li>)}
          </ul>
        )}
        <NewKind parent={k} onMade={c => { onChanged(); navigate(`/kinds/${c.id}`); }} />
      </section>
      <section className={card}>
        <h3 className={style({font: 'title', margin: 0})}>Relations</h3>
        {rels.length === 0 ? <p className={muted}>No relation goes from or to this kind. Add one under Relations.</p>
          : <ul className={style({margin: 0})}>
              {rels.map(r => <li key={r.id}>{`${r.domain || 'Anything'} ${words(r.name)} ${r.range || 'anything'}`} <span className={muted}>{plural(r.links, 'link')}</span></li>)}
            </ul>}
      </section>
    </div>
  );
}

/** Asks the AI model about the things no cheap guess covers, in the background; its guesses show as buttons here. */
function AskAi({onEnd}: {onEnd: () => void}) {
  let [busy, setBusy] = useState(false);
  return (
    <ActionButton isPending={busy} onPress={async () => {
      setBusy(true);
      await runInBackground({
        title: 'Guessing kinds with AI',
        request: () => post('/api/kinds/ai'),
        done: job => `Guessing kinds with AI: ${plural(job.result?.guessed ?? 0, 'guess', 'guesses')} from ${plural(job.result?.asked ?? 0, 'thing')} asked about`,
        onEnd
      });
      setBusy(false);
    }}>Ask AI to guess</ActionButton>
  );
}

function Needs({all, onChanged}: {all: Overview; onChanged: () => void}) {
  let [page, setPage] = useState(0);
  let per = 50;
  let res = useApi<{total: number; items: Need[]}>(`/api/kinds/needs${qs({limit: per, offset: page * per})}`);
  let reload = () => { res.reload(); onChanged(); };
  let guessed = (res.data?.items || []).filter(t => t.guess).length;
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
      <ErrorNote error={res.error} onRetry={res.reload} />
      {res.data && res.data.total === 0 && (
        <Empty title="Everything has a kind">New names from the graph show up here when no kind covers their type.</Empty>
      )}
      {res.data && res.data.total > 0 && (
        <>
          <div className={row} style={{justifyContent: 'space-between'}}>
            <p className={muted}>{`${plural(res.data.total, 'thing')} with no kind, the most mentioned first.`}</p>
            <span className={row}>
            <AskAi onEnd={reload} />
            {guessed > 0 && (
              <Button variant="secondary" onPress={async () => {
                try {
                  let out = await post<{classed: Classed[]}>('/api/kinds/guesses', {limit: 500});
                  reload();
                  ToastQueue.positive(`${plural(out.classed.length, 'thing')} given the kind Fusion guessed`, {
                    timeout: 8000, actionLabel: 'Undo', shouldCloseOnAction: true,
                    onAction: () => put('/api/kinds/classify', {targets: out.classed.map(c => c.target), class_id: null}).then(reload, oops)
                  });
                } catch (e) {
                  oops(e);
                }
              }}>Take every guess</Button>
            )}
            </span>
          </div>
          <ul className={plain}>
            {res.data.items.map(t => (
              <li key={t.target} className={row} style={{justifyContent: 'space-between', padding: '6px 0', borderBottom: '1px solid var(--fu-line, #8882)'}}>
                <span className={row}>
                  <Link href={t.href}>{t.name}</Link>
                  <span className={muted}>{t.type}</span>
                </span>
                <span className={row}>
                  {t.guess && (
                    <ActionButton size="S" aria-label={`It's ${an(t.guess.name)} (guessed from ${t.guess.how === 'dbpedia' ? 'DBpedia' : t.guess.how === 'ai' ? 'the AI model' : 'its name'})`}
                      onPress={() => classify([t.target], {id: t.guess!.class_id, name: t.guess!.name}, reload)}>
                      {`It's ${an(t.guess.name)}`}
                    </ActionButton>
                  )}
                  <KindPicker kinds={all.classes} label={`What ${t.name} is`} value={null}
                    onChange={id => id != null && classify([t.target], all.classes.find(k => k.id === id) || null, reload)} />
                </span>
              </li>
            ))}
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

function Relations({all, onChanged}: {all: Overview; onChanged: () => void}) {
  let [name, setName] = useState('');
  let [from, setFrom] = useState<number | null>(null);
  let [to, setTo] = useState<number | null>(null);
  let add = async () => {
    if (!name.trim()) {
      return;
    }
    try {
      await post('/api/kinds/relations', {name: name.trim(), domain_id: from, range_id: to});
      setName('');
      onChanged();
    } catch (e) {
      oops(e);
    }
  };
  let remove = async (r: Relation) => {
    try {
      let gone = await del(`/api/kinds/relations/${r.id}`);
      onChanged();
      ToastQueue.neutral(`${words(r.name)} deleted${r.links ? `, with ${plural(r.links, 'link')}` : ''}`, {
        timeout: 8000, actionLabel: 'Undo', shouldCloseOnAction: true,
        onAction: () => post('/api/kinds/restore', gone).then(onChanged, oops)
      });
    } catch (e) {
      oops(e);
    }
  };
  let rels = all.relations.filter(r => r.state !== 'rejected');
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
      <p className={muted}>How things link: each relation goes from one kind to another. A thing with a kind can only link where its kind fits.</p>
      <form className={row} onSubmit={e => { e.preventDefault(); add(); }}>
        <KindPicker kinds={all.classes} label="From" none="Anything" value={from} onChange={setFrom} width={180} />
        <TextField aria-label="Relation" placeholder="works on" value={name} onChange={setName} styles={style({width: 180})} />
        <KindPicker kinds={all.classes} label="To" none="Anything" value={to} onChange={setTo} width={180} />
        <Button variant="accent" type="submit" isDisabled={!name.trim()}><Add /><Text>Add</Text></Button>
      </form>
      {rels.length === 0 ? <Empty title="No relations yet">Add one above, or start with the common kinds.</Empty> : (
        <ul className={plain}>
          {rels.map(r => (
            <li key={r.id} className={row} style={{justifyContent: 'space-between', padding: '6px 0', borderBottom: '1px solid var(--fu-line, #8882)'}}>
              <span className={row}>
                <KindPicker kinds={all.classes} label={`${words(r.name)} goes from`} none="Anything" value={r.domain_id} width={170}
                  onChange={v => patch(`/api/kinds/relations/${r.id}`, {domain_id: v}).then(onChanged, oops)} />
                <b>{words(r.name)}</b>
                <KindPicker kinds={all.classes} label={`${words(r.name)} goes to`} none="Anything" value={r.range_id} width={170}
                  onChange={v => patch(`/api/kinds/relations/${r.id}`, {range_id: v}).then(onChanged, oops)} />
                <span className={muted}>{plural(r.links, 'link')}</span>
              </span>
              <ActionButton size="S" onPress={() => remove(r)}>Delete</ActionButton>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

export default function KindsPage({id, view}: {id?: number; view?: 'needs' | 'relations'}) {
  let res = useApi<Overview>('/api/kinds');
  useEvents(ev => {
    if (ev?.type === 'kinds') {
      res.reload();
    }
  });
  let tab = id != null ? 'kind' : view || 'kinds';
  let all = res.data;
  let seed = async () => {
    try {
      let out = await post<{classes: string[]; relations: string[]}>('/api/kinds/seed');
      ToastQueue.positive(`${plural(out.classes.length, 'kind')} and ${plural(out.relations.length, 'relation')} added`, {timeout: 5000});
      res.reload();
    } catch (e) {
      oops(e);
    }
  };
  return (
    <Page width="full">
      <PageHeader title="Kinds" description="What each thing in your graph is (a person, a place, an organisation, an event, or a kind of your own) and how things link. A home says where a thing belongs; a kind says what it is."
        actions={
          <SegmentedControl aria-label="Show" selectedKey={tab === 'kind' ? 'kinds' : tab} onSelectionChange={k => navigate(k === 'kinds' ? '/kinds' : `/kinds/${k}`)}>
            <SegmentedControlItem id="kinds">Kinds</SegmentedControlItem>
            <SegmentedControlItem id="needs">{`Needs a kind${all?.needs ? ` (${all.needs.toLocaleString()})` : ''}`}</SegmentedControlItem>
            <SegmentedControlItem id="relations">Relations</SegmentedControlItem>
          </SegmentedControl>
        } />
      <ErrorNote error={res.error} onRetry={res.reload} />
      {all && (
        <div className="fu-homes">
          <aside className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
            <NewKind onMade={k => { res.reload(); navigate(`/kinds/${k.id}`); }} />
            <Tree kinds={all.classes} current={id ?? null} />
          </aside>
          <main>
            {all.seedable && tab !== 'kind' && (
              <div className={card} style={{marginBottom: 16}}>
                <Text>Start with the common kinds (Person, Organisation, Place, Project, Event, Product, Concept) and relations (works on, member of, located in, attended, knows, part of). Ones you already have stay as they are.</Text>
                <div className={row}><Button variant="accent" onPress={seed}>Add the common kinds</Button></div>
              </div>
            )}
            {tab === 'needs' && <Needs all={all} onChanged={res.reload} />}
            {tab === 'relations' && <Relations all={all} onChanged={res.reload} />}
            {tab === 'kind' && id != null && <KindView key={id} id={id} all={all} onChanged={res.reload} />}
            {tab === 'kinds' && (
              kept(all.classes).length === 0 ? (
                <Empty title="No kinds yet">Add the common kinds above, or your own on the left.</Empty>
              ) : (
                <div className="fu-home-cards">
                  {kept(all.classes).filter(k => k.parent_id == null).map(k => (
                    <a key={k.id} href={`/kinds/${k.id}`} onClick={go(`/kinds/${k.id}`)} className={card}>
                      <b>{k.name}</b>
                      <span className={muted}>{[plural(k.things, 'thing'), k.definition || ''].filter(Boolean).join(' · ')}</span>
                    </a>
                  ))}
                </div>
              )
            )}
          </main>
        </div>
      )}
    </Page>
  );
}

interface LinkRow {id: number; relation: string; relation_id: number; other: string; thing: {name: string; href: string} | null}
interface Suggested {src: string; relation_id: number; relation: string; dst: string; thing: {name: string; href: string}}

/** A thing's kind, with a picker, and its links in a dialog: for topic and person pages. */
export function KindOf({target, name}: {target: string; name: string}) {
  let [all, setAll] = useState<Overview | null>(null);
  let of = useApi<{kind: {id: number; name: string; path: string[]} | null; how: string | null}>(`/api/kinds/of${qs({target})}`);
  let links = useApi<{out: LinkRow[]; in: LinkRow[]; suggested?: Suggested[]}>(`/api/kinds/links${qs({target})}`);
  let load = () => get<Overview>('/api/kinds').then(setAll, () => setAll(null));
  useEffect(() => { load(); }, []); // eslint-disable-line react-hooks/exhaustive-deps
  useEvents(ev => {
    if (ev?.type === 'kinds') {
      of.reload();
      links.reload();
    }
  });
  if (!all || !of.data) {
    return null;
  }
  if (!kept(all.classes).length) {
    return <span className={muted}><Link href="/kinds">Kinds</Link>: none yet</span>;
  }
  let n = (links.data?.out.length || 0) + (links.data?.in.length || 0);
  return (
    <span className={row}>
      <KindPicker kinds={all.classes} label="Kind" none="A thing" value={of.data.kind?.id ?? null} width={200}
        onChange={id => classify([target], id == null ? null : all!.classes.find(k => k.id === id) || null, () => { of.reload(); })} />
      <DialogTrigger>
        <ActionButton size="S">{n ? `Links (${n})` : 'Links'}</ActionButton>
        <LinksDialog target={target} name={name} all={all} data={links.data} onChanged={links.reload} />
      </DialogTrigger>
    </span>
  );
}

function LinksDialog({target, name, all, data, onChanged}: {target: string; name: string; all: Overview; data?: {out: LinkRow[]; in: LinkRow[]; suggested?: Suggested[]}; onChanged: () => void}) {
  let rels = all.relations.filter(r => r.state !== 'rejected');
  let [rel, setRel] = useState<number | null>(rels[0]?.id ?? null);
  let [backwards, setBackwards] = useState(false);
  let [q, setQ] = useState('');
  let [hits, setHits] = useState<{id: number; name: string; type: string; mentions: number}[]>([]);
  useEffect(() => {
    if (q.trim().length < 2) {
      setHits([]);
      return;
    }
    let live = true;
    get<{id: number; name: string; type: string; mentions: number}[]>(`/api/graph/search?q=${encodeURIComponent(q)}`)
      .then(r => live && setHits(r.filter(h => `e${h.id}` !== target).slice(0, 8))).catch(() => {});
    return () => { live = false; };
  }, [q, target]);
  let make = async (other: string) => {
    let r = rels.find(x => x.id === rel);
    if (!r) {
      return;
    }
    try {
      await post('/api/kinds/links', backwards ? {src: other, relation_id: r.id, dst: target} : {src: target, relation_id: r.id, dst: other});
      setQ('');
      onChanged();
    } catch (e) {
      oops(e);
    }
  };
  let unlink = async (l: LinkRow) => {
    try {
      let gone = await del<{src: string; relation_id: number; dst: string}>(`/api/kinds/links/${l.id}`);
      onChanged();
      ToastQueue.neutral('Link taken away', {
        timeout: 6000, actionLabel: 'Undo', shouldCloseOnAction: true,
        onAction: () => post('/api/kinds/links', {src: gone.src, relation_id: gone.relation_id, dst: gone.dst}).then(onChanged, oops)
      });
    } catch (e) {
      oops(e);
    }
  };
  let line = (l: LinkRow, out: boolean) => (
    <li key={`${out}${l.id}`} className={row} style={{justifyContent: 'space-between'}}>
      <span>{out ? `${name} ${words(l.relation)} ` : ''}{l.thing ? <Link href={l.thing.href}>{l.thing.name}</Link> : l.other}{out ? '' : ` ${words(l.relation)} ${name}`}</span>
      <ActionButton size="S" isQuiet onPress={() => unlink(l)}>Take away</ActionButton>
    </li>
  );
  return (
    <Dialog size="M">
      <Heading slot="title">{`How ${name} links`}</Heading>
      <Content>
        <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
          {data && data.out.length + data.in.length > 0
            ? <ul className={plain}>{data.out.map(l => line(l, true))}{data.in.map(l => line(l, false))}</ul>
            : <p className={muted}>No links yet.</p>}
          {data?.suggested && data.suggested.length > 0 && (
            <>
              <Text>From the graph</Text>
              <ul className={plain}>
                {data.suggested.map(g => (
                  <li key={`${g.src}${g.relation_id}${g.dst}`} className={row} style={{justifyContent: 'space-between'}}>
                    <span>{g.src === target
                      ? <>{`${name} ${words(g.relation)} `}<Link href={g.thing.href}>{g.thing.name}</Link></>
                      : <><Link href={g.thing.href}>{g.thing.name}</Link>{` ${words(g.relation)} ${name}`}</>}</span>
                    <ActionButton size="S" onPress={() => post('/api/kinds/links', {src: g.src, relation_id: g.relation_id, dst: g.dst}).then(onChanged, oops)}>Link</ActionButton>
                  </li>
                ))}
              </ul>
            </>
          )}
          {rels.length === 0 ? <p className={muted}>Add relations on the <Link href="/kinds/relations">Kinds page</Link> first.</p> : (
            <>
              <div className={row}>
                <Picker aria-label="Which way" value={backwards ? 'in' : 'out'} onChange={k => setBackwards(k === 'in')} styles={style({width: 140})}>
                  <PickerItem id="out">{`${name}…`}</PickerItem>
                  <PickerItem id="in">{`…${name}`}</PickerItem>
                </Picker>
                <Picker aria-label="Relation" value={rel == null ? undefined : String(rel)} onChange={k => setRel(Number(k))} styles={style({width: 180})}>
                  {rels.map(r => <PickerItem key={r.id} id={String(r.id)} textValue={words(r.name)}>{words(r.name)}</PickerItem>)}
                </Picker>
              </div>
              <SearchField label={backwards ? 'Who or what links to it' : 'Links to'} value={q} onChange={setQ} />
              <ul className={plain}>
                {hits.map(h => (
                  <li key={h.id} className={row} style={{justifyContent: 'space-between'}}>
                    <span>{h.name} <span className={muted}>{`${h.type} · ${h.mentions}`}</span></span>
                    <ActionButton size="S" onPress={() => make(`e${h.id}`)}>Link</ActionButton>
                  </li>
                ))}
              </ul>
            </>
          )}
        </div>
      </Content>
    </Dialog>
  );
}
