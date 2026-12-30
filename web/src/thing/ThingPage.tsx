// One topic or person laid out in three panes (ADR-095). Left: what it is, what's said about it, its connections by
// kind, where it comes up (recordings and documents, with how many mentions each) and its quotes. Middle: a summary
// written from those quotes, then your own page (notes, boards, tables; @ and # link other things), then whatever the
// page adds (datasets about a topic, how a person sounds). Right: the source you clicked, read in full with every
// mention marked, stepped through one at a time. Simple by default; Advanced adds the graph's raw names, ids, where a
// quote came from, and the tools that change the graph.
import {useEffect, useMemo, useRef, useState, type ReactNode} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Button} from '@react-spectrum/s2/Button';
import {Link} from '@react-spectrum/s2/Link';
import {ProgressCircle} from '@react-spectrum/s2/ProgressCircle';
import {Switch} from '@react-spectrum/s2/Switch';
import {Text} from '@react-spectrum/s2/Text';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import ChevronUp from '@react-spectrum/s2/icons/ChevronUp';
import ChevronDown from '@react-spectrum/s2/icons/ChevronDown';
import ChevronRight from '@react-spectrum/s2/icons/ChevronRight';
import ChevronDoubleLeft from '@react-spectrum/s2/icons/ChevronDoubleLeft';
import ChevronDoubleRight from '@react-spectrum/s2/icons/ChevronDoubleRight';
import Close from '@react-spectrum/s2/icons/Close';
import {post, qs, useApi} from '../api';
import {clock, date as fmtDate, duration as fmtDuration, plural} from '../format';
import {navigate} from '../router';
import {PlayFrom} from '../components/bits';
import {TYPE_ONE} from '../graph/look';
import {NotesPage} from '../notes/NotesPage';
import {NodePanel} from '../pages/graph/NodePanel';
import {ClaimsAbout, ProfileSection, readProfile} from './Profile';
import {NotYet} from '../found/NotYet';
import {CleanUpNames, NameFix} from './NameFix';
import {HomeOf} from '../pages/HomesPage';
import {KindOf} from '../pages/KindsPage';
import {HearMenu} from '../listen/HearMenu';
import './thing.css';

export interface Source {
  media_id: number | null; resource_id: number | null; title: string; kind: string; dated: number | null; duration: number | null;
  speakers: number | null; lines: number | null; pages: number | null; mentions: number; first_t: number | null;
}
export interface Quote {
  id: number; media_id: number; idx: number; a: number | null; b: number | null; t: number | null; quote: string; origin: string;
  how: string | null; title: string; dated: number | null; said_by: string | null; line: string | null;
}
interface Paged<T> {total: number; page: number; per: number; items: T[]}
export interface Dossier {
  node: string; entity_id: number | null; voice_id: number | null; name: string; type: string;
  entity: Record<string, any> | null;
  voice: {id: number; name: string; auto: number; recordings: number; seconds: number | null} | null;
  aliases: {alias: string; origin: string}[];
  said: {text: string; from: string; other: string | null}[];
  connections: {type: string; reversed: boolean; n: number; items: {relation_id: number; node: string; name: string; type: string; description: string | null; origin: string; hidden: boolean; n: number}[]}[];
  sources: Paged<Source>;
  quotes: Paged<Quote>;
  said_by: {name: string; voice_id: number | null; n: number}[];
  people: {name: string; node: string; voice_id: number | null; roles: string[]; n: number;
    clip: {media_id: number; t0: number; t1: number | null; title: string} | null}[];
  places: {name: string; node: string; roles: string[]; n: number}[];
  counts: {connections: number; sources: number; quotes: number; first: number | null; last: number | null};
}
interface Reading {
  source: {media_id?: number; resource_id?: number; title: string; kind: string; dated?: number | null; duration?: number | null; speakers?: number | null};
  lines: {idx: number; t0: number | null; t1: number | null; who?: string | null; text: string; page?: number | null}[];
  marks: {id: number; idx: number; a: number | null; b: number | null; t?: number | null; origin: string}[];
}
type Open = {media_id?: number; resource_id?: number; mark?: number};

const ADVANCED = 'fu-pages-advanced';
const RAIL = 'fu-pages-rail';
const READER = 'fu-pages-reader';
const CARDS = 'fu-pages-cards';

/** A value of the topic and person pages kept in localStorage, so it is the same on the next visit. */
function useStored<T>(key: string, init: T, read: (v: string) => T, write: (v: T) => string): [T, (v: T) => void] {
  let [v, setV] = useState<T>(() => {
    try {
      let raw = localStorage.getItem(key);
      return raw == null ? init : read(raw);
    } catch {
      return init;
    }
  });
  return [v, (n: T) => {
    setV(n);
    try {
      localStorage.setItem(key, write(n));
    } catch {
      // a private window may refuse: it still works for this visit
    }
  }];
}

const bool = (v: string) => v === '1';
const bit = (v: boolean) => (v ? '1' : '0');

/** The Simple / Advanced switch of the topic and person pages, remembered. */
export function usePagesAdvanced(): [boolean, (on: boolean) => void] {
  return useStored(ADVANCED, false, bool, bit);
}

/** Which cards of the left side are folded, by card id, remembered for every topic and person page. */
function useFolded(): [Set<string>, (id: string) => void, (ids: string[], fold: boolean) => void] {
  let [ids, setIds] = useStored<string[]>(CARDS, [], v => {
    let a = JSON.parse(v);
    return Array.isArray(a) ? a.filter((x): x is string => typeof x === 'string') : [];
  }, v => JSON.stringify(v));
  let set = useMemo(() => new Set(ids), [ids]);
  let toggle = (id: string) => setIds(set.has(id) ? ids.filter(x => x !== id) : [...ids, id]);
  let all = (every: string[], fold: boolean) => setIds(fold ? Array.from(new Set([...ids, ...every])) : ids.filter(x => !every.includes(x)));
  return [set, toggle, all];
}

type Fold = {folded: Set<string>; toggle: (id: string) => void};

/** Every card of the left side, for Fold all and Open all. */
const CARD_IDS = ['about', 'people', 'places', 'said', 'connections', 'sources', 'quotes', 'change'];

/** How a quote was found, in words. */
const HOW_FOUND: Record<string, string> = {
  rules: 'said', llm: 'Fusion’s reading', user: 'you said so', metadata: 'file details', dbpedia: 'DBpedia'
};

/** A link type as a person reads it: lower case, underscores as spaces. */
function linkWords(t: string): string {
  return t.replace(/_/g, ' ').toLowerCase();
}

function kindWord(kind: string): string {
  return ({recording: 'Recording', video: 'Video', document: 'Document', email: 'Email', picture: 'Picture', webpage: 'Web page'} as Record<string, string>)[kind] || kind;
}

function sourceMeta(s: Source): string {
  return [
    s.dated ? fmtDate(s.dated) : null,
    s.duration ? fmtDuration(s.duration) : null,
    s.speakers ? plural(s.speakers, 'person', 'people') : null,
    s.pages ? plural(s.pages, 'page') : null,
    kindWord(s.kind).toLowerCase()
  ].filter(Boolean).join(' · ');
}

function Pager({p, onPage, label}: {p: Paged<unknown>; onPage: (n: number) => void; label: string}) {
  let pages = Math.max(1, Math.ceil(p.total / p.per));
  if (pages <= 1) {
    return null;
  }
  return (
    <div className="th-pager" role="group" aria-label={label}>
      <ActionButton size="S" isQuiet isDisabled={p.page <= 1} onPress={() => onPage(p.page - 1)}>Prev</ActionButton>
      <span>{`${p.page} / ${pages}`}</span>
      <ActionButton size="S" isQuiet isDisabled={p.page >= pages} onPress={() => onPage(p.page + 1)}>Next</ActionButton>
    </div>
  );
}

function Card({id, title, count, fold, children}: {id: string; title: ReactNode; count?: number; fold: Fold; children: ReactNode}) {
  let shut = fold.folded.has(id);
  return (
    <section className="th-card" aria-label={typeof title === 'string' ? title : id} data-folded={shut || undefined}>
      <h2 className="th-cardhead">
        <button type="button" className="th-fold" aria-expanded={!shut} onClick={() => fold.toggle(id)}
          title={shut ? 'Show this card' : 'Fold this card'}>
          <span className="th-chev" aria-hidden>{shut ? <ChevronRight /> : <ChevronDown />}</span>
          <span className="th-foldtitle">{title}{count != null && <span>{` (${count.toLocaleString()})`}</span>}</span>
        </button>
      </h2>
      {!shut && children}
    </section>
  );
}

function About({d, adv, extra, fold}: {d: Dossier; adv: boolean; extra?: ReactNode; fold: Fold}) {
  let e = d.entity;
  let facts: [string, ReactNode][] = [];
  if (d.aliases.length) {
    facts.push(['Also called', d.aliases.slice(0, 6).map(a => a.alias).join(', ')]);
  }
  facts.push(['Counts', `${plural(d.counts.connections, 'connection')} · ${plural(d.counts.sources, 'source')} · ${plural(d.counts.quotes, 'quote')}`]);
  if (d.counts.first) {
    facts.push(['When', d.counts.first === d.counts.last ? fmtDate(d.counts.first) : `${fmtDate(d.counts.first)} – ${fmtDate(d.counts.last)}`]);
  }
  if (d.voice?.seconds) {
    facts.push(['Talks for', `${fmtDuration(d.voice.seconds)} in ${plural(d.voice.recordings, 'recording')}`]);
  }
  if (d.said_by.length && d.type !== 'Person') {
    facts.push(['Said most by', d.said_by.slice(0, 3).map(b => b.name).join(', ')]);
  }
  if (adv) {
    facts.push(['Id', <code key="id">{[d.entity_id ? `e${d.entity_id}` : null, d.voice_id ? `v${d.voice_id}` : null].filter(Boolean).join(' · ')}</code>]);
    if (e) {
      facts.push(['DBpedia', e.uri ? <Link key="u" href={e.uri} target="_blank">{decodeURIComponent(String(e.uri).split('/').pop() || '')}</Link> : (e.link_state || 'not linked')]);
      facts.push(['Found by', e.origin || '—']);
    }
  }
  return (
    <Card id="about" fold={fold} title="About">
      <div className="th-about">
        <b className="th-aboutname">{d.name}</b>
        <span className="th-kind">{TYPE_ONE[d.type] || d.type}</span>
      </div>
      <dl className="th-facts">
        {facts.map(([k, v]) => <div key={k}><dt>{k}</dt><dd>{v}</dd></div>)}
      </dl>
      {extra}
    </Card>
  );
}

function Said({d, fold}: {d: Dossier; fold: Fold}) {
  let [all, setAll] = useState(false);
  if (!d.said.length) {
    return null;
  }
  let shown = all ? d.said : d.said.slice(0, 5);
  return (
    <Card id="said" fold={fold} title={`What’s said about ${d.type === 'Person' ? 'them' : 'it'}`}>
      <ul className="th-said">{shown.map((x, k) => <li key={k}>{x.text}</li>)}</ul>
      {d.said.length > 5 && (
        <ActionButton size="S" isQuiet onPress={() => setAll(!all)}>{all ? 'Show fewer' : `Show all ${d.said.length}`}</ActionButton>
      )}
    </Card>
  );
}

function Connections({d, adv, fold}: {d: Dossier; adv: boolean; fold: Fold}) {
  let [open, setOpen] = useState<Set<string>>(() => new Set(d.connections.slice(0, 3).map(c => c.type)));
  if (!d.connections.length) {
    return null;
  }
  return (
    <Card id="connections" fold={fold} title="Connections" count={d.counts.connections}>
      <div className="th-conns">
        {d.connections.map(c => {
          let key = `${c.reversed ? '<' : ''}${c.type}`;
          let isOpen = open.has(key);
          let items = adv ? c.items : c.items.filter(x => !x.hidden);
          return (
            <div key={key} className="th-conn">
              <button type="button" className="th-connhead" aria-expanded={isOpen} onClick={() => {
                let n = new Set(open);
                if (isOpen) {
                  n.delete(key);
                } else {
                  n.add(key);
                }
                setOpen(n);
              }}>
                <span aria-hidden="true">{isOpen ? '▾' : '▸'}</span>
                <b>{c.reversed ? `${linkWords(c.type)} (by)` : linkWords(c.type)}</b>
                {adv && <code>{c.type}</code>}
                <span className="th-n">{c.n}</span>
              </button>
              {isOpen && (
                <ul>
                  {items.map(x => (
                    <li key={x.relation_id}>
                      <a href={thingHref(x.node, x.name, x.type)} onClick={ev => {
                        ev.preventDefault();
                        navigate(thingHref(x.node, x.name, x.type));
                      }}>{x.name}</a>
                      {x.description && <span className="th-muted">{` · ${x.description}`}</span>}
                      {adv && <span className="th-muted">{` · ${x.origin}${x.n ? `, ${plural(x.n, 'quote')}` : ''}`}</span>}
                    </li>
                  ))}
                </ul>
              )}
            </div>
          );
        })}
      </div>
    </Card>
  );
}

/** A person's clearest face, when Fusion has one. */
function Face({name}: {name: string}) {
  let res = useApi<{prints: {id: number; image?: string | null}[]}>(`/api/faces/prints${qs({person: name, limit: 1})}`);
  let img = res.data?.prints.find(p => p.image)?.image;
  return img
    ? <img className="th-face" src={img} alt="" loading="lazy" width={36} height={36} />
    : <span className="th-face" aria-hidden="true">{name.split(/\s+/).map(w => w[0]).join('').slice(0, 2).toUpperCase()}</span>;
}

function People({d, fold, reload}: {d: Dossier; fold: Fold; reload: () => void}) {
  let [all, setAll] = useState(false);
  if (!d.people.length) {
    return null;
  }
  let shown = all ? d.people : d.people.slice(0, 8);
  return (
    <Card id="people" fold={fold} title="People" count={d.people.length}>
      <div className="th-people">
        {shown.map(p => {
          let href = thingHref(p.node, p.name, 'Person');
          return (
            <div key={p.node} className="th-person">
              {p.voice_id ? <Face name={p.name} /> : <span className="th-face" aria-hidden="true">{p.name.slice(0, 2).toUpperCase()}</span>}
              <span className="th-srcbody">
                <a href={href} onClick={e => {
                  e.preventDefault();
                  navigate(href);
                }}><b>{p.name}</b></a>
                <span className="th-muted">{p.roles.join(' · ')}</span>
              </span>
              {p.clip && (
                <PlayFrom track={{id: p.clip.media_id, name: p.clip.title}} at={p.clip.t0} label={`${p.name}’s voice`} />
              )}
              {!p.voice_id && p.node.startsWith('e') && (
                <NameFix eid={Number(p.node.slice(1))} name={p.name} type="Person" onDone={reload} />
              )}
            </div>
          );
        })}
      </div>
      {d.people.length > 8 && <ActionButton size="S" isQuiet onPress={() => setAll(!all)}>{all ? 'Show fewer' : `Show all ${d.people.length}`}</ActionButton>}
    </Card>
  );
}

function Places({d, fold, reload}: {d: Dossier; fold: Fold; reload: () => void}) {
  if (!d.places.length) {
    return null;
  }
  return (
    <Card id="places" fold={fold} title="Places" count={d.places.length}>
      <div className="th-chips">
        {d.places.map(p => {
          let href = thingHref(p.node, p.name, 'Location');
          return (
            <span key={p.node} className="th-chipwrap">
              <a className="th-chip" href={href} title={p.roles.join(' · ')} onClick={e => {
                e.preventDefault();
                navigate(href);
              }}>{p.name}<span className="th-n">{p.n}</span></a>
              <NameFix eid={Number(p.node.slice(1))} name={p.name} type="Location" onDone={reload} />
            </span>
          );
        })}
      </div>
    </Card>
  );
}

/** Where a thing of the graph opens: a person's page, a topic's page (the graph's node page for the rest). */
export function thingHref(node: string, name: string, type: string): string {
  if (node.startsWith('v') || type === 'Person') {
    return node.startsWith('v') ? `/people/${encodeURIComponent(name)}` : `/graph/node/${node}`;
  }
  return `/datasets/topic/${encodeURIComponent(node)}`;
}

function SourceIcon({kind}: {kind: string}) {
  let label = ({recording: 'REC', video: 'VID', document: 'DOC', email: 'MAIL', picture: 'PIC'} as Record<string, string>)[kind] || 'FILE';
  return <span className="th-srcicon" aria-hidden="true">{label}</span>;
}

function Sources({d, open, onOpen, onPage, fold}: {d: Dossier; fold: Fold; open: Open | null; onOpen: (o: Open) => void; onPage: (n: number) => void}) {
  if (!d.sources.total) {
    return null;
  }
  return (
    <Card id="sources" fold={fold} title="Where it comes up" count={d.sources.total}>
      <div className="th-srcs">
        {d.sources.items.map(s => {
          let on = (s.media_id != null && s.media_id === open?.media_id) || (s.resource_id != null && s.resource_id === open?.resource_id);
          return (
            <button key={`${s.media_id}-${s.resource_id}`} type="button" className="th-src" data-on={on || undefined}
              onClick={() => onOpen(s.media_id != null ? {media_id: s.media_id} : {resource_id: s.resource_id!})}>
              <SourceIcon kind={s.kind} />
              <span className="th-srcbody"><b>{s.title}</b><span className="th-muted">{sourceMeta(s)}</span></span>
              <span className="th-n">{plural(s.mentions, 'mention')}</span>
            </button>
          );
        })}
      </div>
      <Pager p={d.sources} onPage={onPage} label="Pages of sources" />
    </Card>
  );
}

function Quotes({d, adv, onOpen, onPage, fold}: {d: Dossier; adv: boolean; fold: Fold; onOpen: (o: Open) => void; onPage: (n: number) => void}) {
  if (!d.quotes.total) {
    return null;
  }
  return (
    <Card id="quotes" fold={fold} title="Quotes" count={d.quotes.total}>
      <div className="th-quotes">
        {d.quotes.items.map(q => (
          <button key={q.id} type="button" className="th-quote" onClick={() => onOpen({media_id: q.media_id, mark: q.id})}>
            <span>“{q.line || q.quote}”</span>
            <span className="th-muted">
              {[q.said_by, q.title, q.dated ? fmtDate(q.dated) : null, q.t != null ? clock(q.t) : null].filter(Boolean).join(' · ')}
              {adv && <span className="th-tag">{HOW_FOUND[q.origin] || q.origin}</span>}
            </span>
          </button>
        ))}
      </div>
      <Pager p={d.quotes} onPage={onPage} label="Pages of quotes" />
    </Card>
  );
}

/** One line with this thing's mentions in it marked; the current one stronger. */
function Marked({text, marks, current}: {text: string; marks: Reading['marks']; current: number | null}) {
  let spans = marks.filter(m => m.a != null && m.b != null && m.b > m.a && m.b <= text.length).sort((x, y) => x.a! - y.a!);
  if (!spans.length) {
    return <>{text}</>;
  }
  let out: ReactNode[] = [];
  let at = 0;
  for (let m of spans) {
    if (m.a! < at) {
      continue;
    }
    out.push(text.slice(at, m.a!));
    out.push(<mark key={m.id} className="th-mark" data-now={m.id === current || undefined}>{text.slice(m.a!, m.b!)}</mark>);
    at = m.b!;
  }
  out.push(text.slice(at));
  return <>{out}</>;
}

function Reader({nid, open, adv, onClose, onFold, onMark}: {nid: string; open: Open; adv: boolean; onClose: () => void; onFold: () => void; onMark: (id: number) => void}) {
  let url = `/api/graph/node/${encodeURIComponent(nid)}/reader${qs(open.media_id != null ? {media_id: open.media_id} : {resource_id: open.resource_id})}`;
  let res = useApi<Reading>(url);
  let body = useRef<HTMLDivElement>(null);
  let r = res.data;
  let k = useMemo(() => {
    if (!r?.marks.length) {
      return -1;
    }
    let at = open.mark != null ? r.marks.findIndex(m => m.id === open.mark) : -1;
    return at >= 0 ? at : 0;
  }, [r, open.mark]);
  let cur = k >= 0 && r ? r.marks[k] : null;
  useEffect(() => {
    if (!cur || !body.current) {
      return;
    }
    let el = body.current.querySelector(`[data-idx="${cur.idx}"]`);
    el?.scrollIntoView({block: 'center', behavior: 'smooth'});
  }, [cur]);
  let byIdx = useMemo(() => {
    let m = new Map<number, Reading['marks']>();
    for (let x of r?.marks || []) {
      m.set(x.idx, [...(m.get(x.idx) || []), x]);
    }
    return m;
  }, [r]);
  let step = (d: number) => {
    if (r && r.marks.length) {
      onMark(r.marks[(k + d + r.marks.length) % r.marks.length].id);
    }
  };
  let src = r?.source;
  let isRecording = src?.media_id != null;
  return (
    <section className="th-reader" aria-label="Reader">
      <div className="th-readerhead">
        <div className="th-row">
          <b className="th-readertitle">{src?.title || 'Loading…'}</b>
          <ActionButton size="S" isQuiet aria-label="Hide the reader" aria-keyshortcuts="]" onPress={onFold}><ChevronDoubleRight /></ActionButton>
          <ActionButton size="S" isQuiet aria-label="Close the reader" onPress={onClose}><Close /></ActionButton>
        </div>
        {src && (
          <div className="th-tags">
            {src.dated ? <span>{fmtDate(src.dated)}</span> : null}
            {src.duration ? <span>{fmtDuration(src.duration)}</span> : null}
            {src.speakers ? <span>{plural(src.speakers, 'person', 'people')}</span> : null}
            <span>{kindWord(src.kind)}</span>
            {isRecording && <Link href={`/file/${src.media_id}`} isQuiet>Open its page</Link>}
          </div>
        )}
        <div className="th-row">
          <ActionButton size="S" aria-label="The mention before" isDisabled={!r?.marks.length} onPress={() => step(-1)}><ChevronUp /></ActionButton>
          <ActionButton size="S" aria-label="The next mention" isDisabled={!r?.marks.length} onPress={() => step(1)}><ChevronDown /></ActionButton>
          <span className="th-muted">{r ? (r.marks.length ? `${k + 1} of ${r.marks.length}` : 'No mentions marked here') : ''}</span>
          <span style={{flex: 1}} />
          {isRecording && cur?.t != null && src?.media_id != null && (
            <PlayFrom track={{id: src.media_id, name: src.title, duration: src.duration, video: src.kind === 'video'}} at={cur.t} isQuiet={false} />
          )}
          {adv && isRecording && (
            <ActionButton size="S" onPress={async () => {
              await post('/api/graph/build', {ids: [src!.media_id], force: true});
              ToastQueue.info('Reading it again for the graph: the marks update when it’s done.', {timeout: 5000});
            }}><Text>Read it again</Text></ActionButton>
          )}
        </div>
      </div>
      <div className="th-readerbody" ref={body} tabIndex={0} role="region" aria-label="The text">
        {res.error && <p className="th-muted">{String(res.error.message || res.error)}</p>}
        {!r && !res.error && <ProgressCircle size="S" aria-label="Loading" isIndeterminate />}
        {r?.lines.map(l => {
          let ms = byIdx.get(l.idx) || [];
          let whole = ms.some(m => m.a == null);
          let here = cur?.idx === l.idx;
          return (
            <div key={l.idx} data-idx={l.idx} className="th-line" data-here={here || undefined} data-whole={whole || undefined}>
              <span className="th-when">{l.t0 != null ? clock(l.t0) : l.page != null ? `p${l.page}` : ''}</span>
              <div>
                {l.who && <span className="th-who">{l.who}</span>}
                <span><Marked text={l.text} marks={ms} current={cur?.id ?? null} /></span>
              </div>
            </div>
          );
        })}
      </div>
    </section>
  );
}

export interface ThingPageProps {
  nid: string;
  /** The way back, above the name (e.g. Datasets › Topics). */
  crumbs: ReactNode;
  /** Buttons at the top right (Generate dataset, Name them...). */
  actions?: ReactNode | ((d: Dossier | undefined) => ReactNode);
  /** More in the About card (a person's faces and voice). */
  about?: ReactNode;
  /** Under the page in the middle (datasets about a topic, how a person sounds...). */
  below?: ReactNode;
  /** The page's own title when the graph has no name for it yet. */
  title?: string;
}

/** The three-pane page of a topic or a person (see the top of this file). */
export function ThingPage({nid, crumbs, actions, about, below, title}: ThingPageProps) {
  let [adv, setAdv] = usePagesAdvanced();
  let [page, setPage] = useState(1);
  let [qpage, setQpage] = useState(1);
  let res = useApi<Dossier>(`/api/graph/node/${encodeURIComponent(nid)}/dossier${qs({page, per: 10, qpage, qper: 10})}`);
  let [open, setOpen] = useState<Open | null>(null);
  let [shut, setShut] = useState(false);
  let [railShut, setRailShut] = useStored(RAIL, false, bool, bit);
  let [readerShut, setReaderShut] = useStored(READER, false, bool, bit);
  let [folded, toggleCard, foldCards] = useFolded();
  let fold: Fold = {folded, toggle: toggleCard};
  // [ and ] hide or show the left side and the reader, unless you're typing
  let keys = useRef({rail: railShut, reader: readerShut, setRailShut, setReaderShut});
  keys.current = {rail: railShut, reader: readerShut, setRailShut, setReaderShut};
  useEffect(() => {
    let onKey = (e: KeyboardEvent) => {
      if ((e.key !== '[' && e.key !== ']') || e.ctrlKey || e.metaKey || e.altKey) {
        return;
      }
      let t = e.target as HTMLElement | null;
      if (t && (t.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(t.tagName) || t.closest('[contenteditable="true"]'))) {
        return;
      }
      let k = keys.current;
      if (e.key === '[') {
        k.setRailShut(!k.rail);
      } else {
        k.setReaderShut(!k.reader);
      }
      e.preventDefault();
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, []);
  let pick = (o: Open) => {
    setOpen(o);
    setShut(false);
    setReaderShut(false);
  };
  let d = res.data;
  // the reader opens the source with the most mentions until something else is picked
  let first = d?.sources.items[0];
  let showing: Open | null = open || (!shut && first ? (first.media_id != null ? {media_id: first.media_id} : {resource_id: first.resource_id!}) : null);
  let eid = d?.entity_id ?? null;
  // a person's page stays on their voice (where it always was); a thing's on its entity
  let notesTarget = d?.voice_id ? `v${d.voice_id}` : eid ? `e${eid}` : nid;
  return (
    <div className="th-page">
      <header className="th-top">
        <div className="th-crumbs">{crumbs}</div>
        <h1 className="th-name">{d?.name || title || nid}</h1>
        {d && <span className="th-kind">{TYPE_ONE[d.type] || d.type}</span>}
        {d && eid && !d.voice_id && <NameFix eid={eid} name={d.name} type={d.type} onDone={res.reload} label={`Change what ${d.name} is`} />}
        {d && !d.voice_id && <NotYet entity={d.entity} onDone={res.reload} />}
        {d && <HomeOf target={notesTarget} />}
        {d && <KindOf target={notesTarget} name={d.name} />}
        <span style={{flex: 1}} />
        <CleanUpNames onDone={res.reload} />
        <Switch isSelected={adv} onChange={setAdv}>Advanced</Switch>
        {d && <HearMenu target={nid} name={d.name || title || nid} />}
        {d && <ActionButton aria-label={`Graph: see ${d.name} in it`} onPress={() => navigate(`/graph?at=${encodeURIComponent(notesTarget)}`)}><Text>Graph</Text></ActionButton>}
        {typeof actions === 'function' ? actions(d) : actions}
      </header>
      {res.error && <p className="th-muted" style={{padding: 16}}>{String(res.error.message || res.error)}</p>}
      {!d && !res.error && <div style={{padding: 24}}><ProgressCircle aria-label="Loading" isIndeterminate /></div>}
      {d && (
        <div className="th-panes" data-rail={railShut ? 'folded' : undefined}
          data-reader={showing ? (readerShut ? 'folded' : 'open') : undefined}>
          {railShut ? (
            <aside className="th-rail th-strip" aria-label={`About ${d.name}`}>
              <ActionButton size="S" isQuiet aria-label="Show the left side" aria-keyshortcuts="[" onPress={() => setRailShut(false)}>
                <ChevronDoubleRight />
              </ActionButton>
              <button type="button" className="th-striplabel" onClick={() => setRailShut(false)}>About</button>
            </aside>
          ) : (
            <aside className="th-rail" aria-label={`About ${d.name}`}>
              <div className="th-railbar">
                <button type="button" className="th-linkbtn" onClick={() => foldCards(CARD_IDS, true)}>Fold all</button>
                <button type="button" className="th-linkbtn" onClick={() => foldCards(CARD_IDS, false)}>Open all</button>
                <span style={{flex: 1}} />
                <ActionButton size="S" isQuiet aria-label="Hide the left side" aria-keyshortcuts="[" onPress={() => setRailShut(true)}>
                  <ChevronDoubleLeft />
                </ActionButton>
              </div>
              <About d={d} adv={adv} extra={about} fold={fold} />
              <People d={d} fold={fold} reload={res.reload} />
              <Places d={d} fold={fold} reload={res.reload} />
              <Said d={d} fold={fold} />
              <Connections d={d} adv={adv} fold={fold} />
              <Sources d={d} open={showing} onOpen={pick} onPage={setPage} fold={fold} />
              <Quotes d={d} adv={adv} onOpen={pick} onPage={setQpage} fold={fold} />
              {adv && (eid || d.voice_id) && (
                <Card id="change" fold={fold} title="Change it">
                  <NodePanel id={eid ? `e${eid}` : `v${d.voice_id}`} onSelect={id => navigate(`/graph/node/${encodeURIComponent(id)}`)} onChanged={res.reload} />
                </Card>
              )}
            </aside>
          )}
          <div className="th-main">
            {eid && <ProfileSection eid={eid} profile={readProfile(d.entity || undefined)} onDone={res.reload} />}
            {eid && adv && <ClaimsAbout eid={eid} />}
            <div className="th-notes">
              <NotesPage target={notesTarget} title={d.name} height={560} />
            </div>
            {below}
            {!d.sources.total && (
              <p className="th-muted">
                {'Nothing is said about it in your recordings or documents yet. '}
                <Button size="S" variant="secondary" onPress={() => navigate('/graph')}>Open the graph</Button>
              </p>
            )}
          </div>
          {showing && readerShut && (
            <aside className="th-reader th-strip" aria-label="Reader">
              <ActionButton size="S" isQuiet aria-label="Show the reader" aria-keyshortcuts="]" onPress={() => setReaderShut(false)}>
                <ChevronDoubleLeft />
              </ActionButton>
              <button type="button" className="th-striplabel" onClick={() => setReaderShut(false)}>Reader</button>
            </aside>
          )}
          {showing && !readerShut && (
            <Reader key={`${showing.media_id ?? ''}-${showing.resource_id ?? ''}`} nid={nid} open={showing} adv={adv}
              onClose={() => {
                setOpen(null);
                setShut(true);
              }}
              onFold={() => setReaderShut(true)}
              onMark={id => setOpen({...showing!, mark: id})} />
          )}
        </div>
      )}
    </div>
  );
}
