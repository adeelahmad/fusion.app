// /resources?tab=all - Docs: every file, by the day it's from, as a list, pictures in a grid, a table or a
// timeline, one kind at a time from the sections beside it. /capture/new is the same list by when files came in.
// The rows and the card about one are the search results' own.
import {ReactNode, useEffect, useRef, useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {DialogContainer} from '@react-spectrum/s2/Dialog';
import {Menu, MenuItem, MenuTrigger} from '@react-spectrum/s2/Menu';
import {Text} from '@react-spectrum/s2/Text';
import {get, qs, useApi} from '../api';
import {pickFiles, useAdding} from '../capture/add';
import {useBatch} from '../components/Batch';
import {ErrorNote, Loading} from '../components/Page';
import {pageNumbers} from '../components/Pager';
import {lookAtPictures, lookAtVideos} from '../components/PictureSearch';
import {useEvents} from '../events';
import {clock, date, language as languageName, plural, size} from '../format';
import {keep, kept} from '../kept';
import {Act, List, PlacePage, usePicked} from '../place/parts';
import {setParams, useLocation} from '../router';
import {DetailsPanel} from '../search/DetailsPanel';
import {Card, Found, mediaId, TYPE} from '../search/model';
import {ResultRow, RowAction, Thumb, tracksOf} from '../search/ResultRow';
import {usePlayList} from '../player';
import {RunOnFiles} from '../search/RunOnFiles';
import {AddTo} from '../collections/AddTo';
import {TagFiles} from '../search/TagFiles';
import {go} from '../shell/Shell';
import {Pills} from '../ui/fusion';
import './library.css';

const KINDS: Record<string, {title: string; ask: Record<string, string>; none: string}> = {
  '': {title: 'Everything', ask: {}, none: 'Nothing here yet. Add files, or watch a folder in Capture, and they show here.'},
  audio: {title: 'Audio', ask: {tab: 'recordings'}, none: 'No audio yet.'},
  video: {title: 'Videos', ask: {tab: 'videos'}, none: 'No videos yet.'},
  image: {title: 'Images', ask: {tab: 'pictures'}, none: 'No images yet.'},
  pdf: {title: 'PDFs', ask: {filetype: 'pdf'}, none: 'No PDFs yet.'},
  document: {title: 'Documents', ask: {type: 'document'}, none: 'No documents yet.'},
  email: {title: 'Saved email', ask: {tab: 'email'}, none: 'No email yet. Add your mail account in Capture.'},
  webpage: {title: 'Web pages', ask: {type: 'page'}, none: 'No web pages yet. Paste a link in Capture.'}
};
type View = 'list' | 'grid' | 'table' | 'timeline';
const VIEWS: [View, string][] = [['list', 'List'], ['grid', 'Grid'], ['table', 'Table'], ['timeline', 'Timeline']];
const SORTS: [string, string][] = [['newest', 'Newest first'], ['oldest', 'Oldest first'], ['added', 'Just added first']];
const PER: Record<View, number> = {list: 30, grid: 60, table: 60, timeline: 100};

const whole = (at: number | null | undefined, how: Intl.DateTimeFormatOptions) => (at ? new Date(at * 1000).toLocaleDateString(undefined, how) : '');
interface Group {key: string; title: string; note: string; cards: Card[]}

/** The day a file belongs to: when it was made or, for one that doesn't say, when it was added (as the list is ordered). */
const dayOf = (c: Card) => c.dated ?? c.added ?? null;

/** The files of a page, day by day (or month by month), in the order they came. */
function groups(cards: Card[], when: (c: Card) => number | null | undefined, months = false): Group[] {
  let out: Group[] = [];
  for (let c of cards) {
    let at = when(c);
    let key = at ? whole(at, months ? {year: 'numeric', month: 'numeric'} : {year: 'numeric', month: 'numeric', day: 'numeric'}) : '';
    let last = out[out.length - 1];
    if (last?.key === key) {
      last.cards.push(c);
    } else {
      out.push({key, title: at ? whole(at, months ? {year: 'numeric', month: 'long'} : {year: 'numeric', month: 'long', day: 'numeric'}) : 'No date',
        note: at && !months ? whole(at, {weekday: 'long'}) : '', cards: [c]});
    }
  }
  return out;
}

function Table({cards, onPick, is}: {cards: Card[]; onPick: (c: Card) => void; is: (c: Card) => boolean}) {
  return (
    <div className="fu-libtable" tabIndex={0} role="region" aria-label="Files">
      <table>
        <thead><tr><th scope="col">Name</th><th scope="col">Kind</th><th scope="col">Date</th><th scope="col">Length</th><th scope="col">Size</th><th scope="col">People</th></tr></thead>
        <tbody>
          {cards.map(c => (
            <tr key={c.ref} data-current={is(c) || undefined} onClick={() => onPick(c)}>
              <th scope="row"><a href={c.href} onClick={e => {
                e.stopPropagation();
                go(e, c.href);
              }}>{c.title}</a></th>
              <td>{TYPE[c.type]?.label}</td>
              <td>{c.dated ? date(c.dated) : ''}</td>
              <td>{c.duration ? clock(c.duration) : c.pages ? plural(c.pages, 'page') : ''}</td>
              <td>{c.size ? size(c.size) : ''}</td>
              <td>{c.people.slice(0, 3).map(p => p.name).join(', ')}{c.people.length > 3 ? ` and ${c.people.length - 3} more` : ''}</td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

function Timeline({cards, onPick}: {cards: Card[]; onPick: (c: Card) => void}) {
  return (
    <>
      {groups(cards, dayOf, true).map(m => (
        <section key={m.key} className="fu-libmonth" aria-label={m.title}>
          <h2>{m.title}</h2>
          <ol>
            {groups(m.cards, dayOf).map(d => (
              <li key={d.key}>
                <span className="fu-libday">{dayOf(d.cards[0]) ? <><b>{whole(dayOf(d.cards[0])!, {day: 'numeric'})}</b>{whole(dayOf(d.cards[0])!, {weekday: 'short'})}</> : '–'}</span>
                <ul>
                  {d.cards.map(c => (
                    <li key={c.ref}><button type="button" onClick={() => onPick(c)}>
                      {c.image || c.type === 'document' ? <Thumb c={c} quiet /> : null}<span><b>{c.title}</b><i>{[TYPE[c.type]?.label, c.duration ? clock(c.duration) : ''].filter(Boolean).join(', ')}</i></span>
                    </button></li>
                  ))}
                </ul>
              </li>
            ))}
          </ol>
        </section>
      ))}
    </>
  );
}

function Grid({cards, onPick, is}: {cards: Card[]; onPick: (c: Card) => void; is: (c: Card) => boolean}) {
  return (
    <ul className="fu-picgrid">
      {cards.map(c => <li key={c.ref} data-current={is(c) || undefined}><a href={c.href} onClick={e => {
        if (e.button === 0 && !e.metaKey && !e.ctrlKey && !e.shiftKey) {
          e.preventDefault();
          onPick(c);
        }
      }}><Thumb c={c} quiet /><span>{c.title}</span></a></li>)}
    </ul>
  );
}

/** A day's files: rows, with several pictures of one day as a strip under them. */
function Day({cards, row, onPick, is}: {cards: Card[]; row: (c: Card) => ReactNode; onPick: (c: Card) => void; is: (c: Card) => boolean}) {
  let pics = cards.filter(c => c.type === 'picture' && c.image);
  if (pics.length < 3) {
    return <ul className="fu-results">{cards.map(row)}</ul>;
  }
  let rest = cards.filter(c => !pics.includes(c));
  return (
    <>
      {rest.length > 0 && <ul className="fu-results">{rest.map(row)}</ul>}
      <div className="fu-libstrip"><Grid cards={pics} onPick={onPick} is={is} /></div>
    </>
  );
}

export default function LibraryPage({added}: {added?: boolean}) {
  let {params} = useLocation();
  let kind = added ? '' : params.get('kind') || '';
  let about = KINDS[kind] || {title: kind[0].toUpperCase() + kind.slice(1), ask: {type: kind}, none: 'Nothing of this kind.'};
  let language = params.get('language') || '';
  let sort = added ? 'added' : params.get('sort') || 'newest';
  let view = (params.get('view') || kept('library.view') || 'list') as View;
  if (!PER[view]) {
    view = 'list';
  }
  let page = Math.max(1, Number(params.get('page')) || 1);
  let url = `/api/search/all${qs({...about.ask, every: 1, sort, lang: language, page, per: PER[view], quiet: 1})}`;
  let res = useApi<Found>(url);
  let languages = useApi<{languages: {tag: string; name: string; resources: number; recordings: number}[]}>('/api/languages');
  let spoken = (languages.data?.languages || []).filter(l => l.resources + l.recordings > 0);
  let [shown, setShown] = useState<Found | null>(null);
  useEffect(() => {
    if (res.data) {
      setShown(res.data);
    }
  }, [res.data]);
  let d = res.data || (res.loading ? shown : null);
  usePlayList(tracksOf(d?.results || []));
  let cards = d?.results || [];
  let picked = usePicked(cards, c => c.ref);
  let [run, setRun] = useState<Card | null>(null);
  let [tag, setTag] = useState<Card | 'all' | null>(null);
  let batch = useBatch(() => res.reload());
  useEffect(() => picked.clear(), [url]);
  let soon = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  useEvents(ev => {
    if (ev.type === 'watch.done' || ev.type === 'watch.file') {
      res.reload();
    } else if (ev.type === 'resource.added') {
      // (three hundred photos arrive as three hundred of these)
      soon.current ??= setTimeout(() => {
        soon.current = undefined;
        res.reload();
      }, 1500);
    }
  });
  useEffect(() => () => clearTimeout(soon.current), []);
  // what was just added shows once it's in
  let adding = useAdding();
  useEffect(() => {
    if (!adding.length) {
      let t = setTimeout(res.reload, 1500);
      return () => clearTimeout(t);
    }
  }, [adding.length]);
  let [collect, setCollect] = useState<Card | null>(null);
  let onAction = (a: RowAction, c: Card) => {
    let id = mediaId(c);
    if (a === 'details') {
      picked.pick(c);
    } else if (a === 'run') {
      setRun(c);
    } else if (a === 'collection') {
      setCollect(c);
    } else if (a === 'tag') {
      setTag(c);
    } else if (id != null) {
      batch.open(a, {ids: [id]}, 1);
    }
  };
  let when = (c: Card) => (sort === 'added' ? c.added : dayOf(c));
  let row = (c: Card) => <ResultRow key={c.ref} c={c} current={picked.is(c)} onPick={picked.wide ? () => picked.pick(c) : undefined} onAction={onAction} />;
  let pages = d ? Math.ceil(d.total / d.per) : 0;
  let everything = async () => {
    let r = await get<Found>(`/api/search/all${qs({...about.ask, every: 1, sort, lang: language, page: 1, per: 100, quiet: 1})}`);
    return r.results.map(c => c.ref);
  };
  let [runAll, setRunAll] = useState(false);
  let c = picked.current;
  return (
    <PlacePage title={added ? 'Just in' : about.title} lead={added ? 'What came in last, whatever brought it.' : undefined}
      roomy={kind === 'document' || kind === 'pdf'} about={c?.title} onClose={picked.clear} details={c ? <DetailsPanel key={c.ref} c={c} /> : null}
      actions={<>
        <Act icon="add" main onPress={() => pickFiles()}>Add files</Act>
        <MenuTrigger>
          <ActionButton isQuiet>More</ActionButton>
          <Menu onAction={k => {
            if (k === 'pictures') {
              void lookAtPictures();
            } else if (k === 'videos') {
              void lookAtVideos();
            } else if (k === 'tag') {
              setTag('all');
            } else {
              setRunAll(true);
            }
          }}>
            <MenuItem id="tag"><Text>Tag these…</Text></MenuItem>
            <MenuItem id="run"><Text>Run a workflow on these…</Text></MenuItem>
            <MenuItem id="pictures"><Text>Look at my pictures</Text><Text slot="description">Faces, things and words in every picture</Text></MenuItem>
            <MenuItem id="videos"><Text>Look at my videos</Text><Text slot="description">Scenes, faces and words in every video</Text></MenuItem>
          </Menu>
        </MenuTrigger>
      </>}>
      <div className="fu-find fu-lib" data-side={picked.wide || undefined}>
        <div className="fu-libbar">
          <Pills label="Show as" small value={view} onChange={v => {
            keep('library.view', v);
            setParams({view: v === 'list' ? null : v, page: null}, {replace: true});
          }} options={VIEWS} />
          <span className="fu-libsort">
            {!added && <label>Order<select value={sort} onChange={e => setParams({sort: e.target.value === 'newest' ? null : e.target.value, page: null}, {replace: true})}>
              {SORTS.map(([v, l]) => <option key={v} value={v}>{l}</option>)}</select></label>}
            {spoken.length > 0 && <label>Language<select value={language} onChange={e => setParams({language: e.target.value || null, page: null}, {replace: true})}>
              <option value="">Any</option>{spoken.map(l => <option key={l.tag} value={l.tag}>{languageName(l.tag) || l.name}</option>)}</select></label>}
          </span>
        </div>
        {res.error && <ErrorNote error={res.error} onRetry={res.reload} />}
        {!d && res.loading && <Loading label="Reading the library" />}
        {d && !cards.length && <List empty={<><p>{language ? 'Nothing in that language.' : about.none}</p>{!language && <Act icon="add" onPress={() => pickFiles()}>Add files</Act>}</>} />}
        {d && cards.length > 0 && (
          <div aria-busy={res.loading} className="fu-libbody">
            {view === 'table' ? <Table cards={cards} onPick={picked.pick} is={picked.is} />
              : view === 'timeline' ? <Timeline cards={cards} onPick={picked.pick} />
                : view === 'grid' ? <Grid cards={cards} onPick={picked.pick} is={picked.is} />
                  : groups(cards, when).map(g => (
                    <section key={g.key} aria-label={g.title}>
                      <div className="fu-placelisthead"><h2>{g.title}</h2><span>{[g.note, plural(g.cards.length, 'thing')].filter(Boolean).join(', ')}</span></div>
                      <Day cards={g.cards} row={row} onPick={picked.pick} is={picked.is} />
                    </section>
                  ))}
            {pages > 1 && (
              <nav className="fu-findpager" aria-label="Pages">
                {pageNumbers(page, pages).map((n, i) => {
                  if (n == null) {
                    return <span key={`g${i}`} aria-hidden>…</span>;
                  }
                  let to = new URLSearchParams(params);
                  to.set('page', String(n));
                  let href = `${window.location.pathname}?${to}`;
                  return <a key={n} href={href} aria-current={n === page ? 'page' : undefined} aria-label={`Page ${n}`} onClick={e => go(e, href)}>{n}</a>;
                })}
              </nav>
            )}
          </div>
        )}
      </div>
      {batch.dialogs}
      <DialogContainer onDismiss={() => setCollect(null)}>
        {collect && <AddTo refs={async () => [collect!.ref]} title={collect.title} onDone={res.reload} />}
      </DialogContainer>
      <DialogContainer onDismiss={() => setTag(null)}>
        {tag && <TagFiles onDone={res.reload} refs={tag === 'all' ? async () => cards.map(x => x.ref) : async () => [tag.ref]}
          title={tag === 'all' ? `The ${plural(cards.length, 'file')} on this page.` : tag.title} />}
      </DialogContainer>
      <DialogContainer onDismiss={() => {
        setRun(null);
        setRunAll(false);
      }}>
        {run ? <RunOnFiles refs={async () => [run!.ref]} title={run.title} />
          : runAll ? <RunOnFiles refs={everything} title={`On ${d && d.total > 100 ? 'the first 100 of ' : 'the '}${plural(d?.total || 0, 'file')} here.`} /> : null}
      </DialogContainer>
    </PlacePage>
  );
}
