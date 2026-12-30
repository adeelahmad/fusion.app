// /find - the results of one search over everything (ADR-141): the tabs with their counts, the Tools, the AI answer,
// one list of every kind of file, and on a wide window what Fusion knows about the one picked beside it. The address
// holds the whole search, so a link to it, Back and a reload all give the same page.
import {PictureSearch} from '../components/PictureSearch';
import {SoundSearch} from '../components/SoundSearch';
import {useEffect, useRef, useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Content} from '@react-spectrum/s2/Content';
import {Dialog, DialogContainer} from '@react-spectrum/s2/Dialog';
import {FullscreenDialog} from '@react-spectrum/s2/FullscreenDialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {get, logActivity, post, qs, useApi} from '../api';
import {collectionsChanged} from '../App';
import {useBatch} from '../components/Batch';
import {ErrorNote, Loading} from '../components/Page';
import {pageNumbers} from '../components/Pager';
import {buildQa} from '../datasets/buildqa';
import {plural} from '../format';
import {navigate, setParams, useLocation} from '../router';
import {go, useMedia} from '../shell/Shell';
import {Line} from '../shell/icons';
import {Answer} from './Answer';
import {DetailsPanel} from './DetailsPanel';
import {asOneLine, askedOf, Card, findHref, Found, mediaId, NARROW, useLanguage} from './model';
import {InChats} from './InChats';
import {OtherDevices} from './OtherDevices';
import {ResultRow, RowAction, Thumb, tracksOf} from './ResultRow';
import {usePlayList} from '../player';
import {RunOnFiles} from './RunOnFiles';
import {AddTo} from '../collections/AddTo';
import {TagFiles} from './TagFiles';
import {Tools} from './Tools';
import {WebResults} from './Web';
import './search.css';

const PER = 10;
const MOST = 500;

/** Every file this search finds, not only this page's (up to 500). */
async function allRefs(asked: Record<string, string>): Promise<string[]> {
  let out: string[] = [];
  for (let page = 1; out.length < MOST; page++) {
    let r = await get<Found>(`/api/search/all${qs({...asked, page, per: 100, quiet: 1})}`);
    out.push(...r.results.map(c => c.ref));
    if (!r.more) {
      break;
    }
  }
  return out.slice(0, MOST);
}

function KeepDialog({asked}: {asked: Record<string, string>}) {
  let line = asOneLine(asked);
  let [name, setName] = useState((asked.name || asked.q || '').replace(/["():]/g, ' ').replace(/\s+/g, ' ').trim().slice(0, 60));
  let [busy, setBusy] = useState(false);
  let [error, setError] = useState('');
  return (
    <Dialog size="S">
      {({close}) => (
        <>
          <Heading slot="title">Save as a collection</Heading>
          <Content>
            <p style={{marginTop: 0}}>The recordings that match this search now, and any that come in later and match it too.</p>
            <TextField label="Name" value={name} onChange={setName} autoFocus isRequired />
            <p className="fu-muted">Its rule: <code>{line}</code></p>
            <ErrorNote error={error} />
          </Content>
          <ButtonGroup>
            <Button variant="secondary" onPress={close}>Cancel</Button>
            <Button variant="accent" isPending={busy} isDisabled={!name.trim()} onPress={async () => {
              setBusy(true);
              try {
                let c = await post<{id: number; name: string}>('/api/collections', {name: name.trim(), text: line});
                collectionsChanged();
                ToastQueue.positive(`Saved as ${c.name || name.trim()}`, {timeout: 6000, actionLabel: 'Open', shouldCloseOnAction: true, onAction: () => navigate(`/collections/${c.id}`)});
                close();
              } catch (e: any) {
                setError(e.message);
              } finally {
                setBusy(false);
              }
            }}>Save</Button>
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}

/** People and things the words name: straight to their pages. */
function Named({d}: {d: Found}) {
  if (!d.people.length && !d.things.length) {
    return null;
  }
  return (
    <ul className="fu-named" aria-label="People and topics">
      {d.people.map(p => (
        <li key={p.href}><a href={p.href} onClick={e => go(e, p.href)}>
          <span className="fu-nameddisc" aria-hidden>{p.name.slice(0, 1).toUpperCase()}</span>
          <span><b>{p.name}</b><i>{['Person', p.recordings ? plural(p.recordings, 'recording') : '', p.files ? plural(p.files, 'file') : ''].filter(Boolean).join(', ')}</i></span>
        </a></li>
      ))}
      {d.things.map(t => (
        <li key={t.href}><a href={t.href} onClick={e => go(e, t.href)}>
          <span className="fu-nameddisc" data-thing aria-hidden><Line name="tag" size={18} /></span>
          <span><b>{t.name}</b><i>{t.description || t.type}</i></span>
        </a></li>
      ))}
    </ul>
  );
}

// (pictures by what they show and stretches by what they sound like are asked for beside the list: neither has words)
export default function FindPage() {
  let {params} = useLocation();
  let language = useLanguage();
  let asked = askedOf(params);
  let page = Math.max(1, Number(params.get('page')) || 1);
  let tab = asked.tab || 'all';
  let q = asked.q || '';
  let narrowed = NARROW.some(k => asked[k]);
  let anything = !!q || narrowed || tab !== 'all';
  let url = anything ? `/api/search/all${qs({...asked, page, per: tab === 'pictures' ? 40 : PER, quiet: 1})}` : null;
  let res = useApi<Found>(url);
  let wide = useMedia('(min-width: 1180px)');
  let [tools, setTools] = useState(narrowed || !!asked.sort || window.innerWidth >= 1180);
  let [picked, setPicked] = useState<string | null>(null);
  let [over, setOver] = useState<Card | null>(null);
  let [dialog, setDialog] = useState<{kind: 'keep'} | {kind: 'run' | 'tag'; one?: Card} | null>(null);
  let batch = useBatch(() => res.reload());
  let shown = useRef<Found | null>(null);
  if (res.data) {
    shown.current = res.data;
  }
  useEffect(() => {
    if (q) {
      logActivity('search', undefined, {q});  // (what the box suggests as your last searches)
    }
    document.title = q ? `${q} · Fusion` : 'Search · Fusion';
    return () => {
      document.title = 'Fusion';
    };
  }, [q]);
  useEffect(() => setPicked(null), [url]);
  // the last results stay, dimmed, while the next ones come
  let d = res.data || (res.loading && anything ? shown.current : null);
  usePlayList(tracksOf(d?.results || []));
  let base = Object.fromEntries(Object.entries(asked).filter(([k]) => k !== 'tab'));
  let current = d?.results.find(c => c.ref === picked) || d?.results[0] || null;
  let [collect, setCollect] = useState<Card | null>(null);
  let onAction = (a: RowAction, c: Card) => {
    let id = mediaId(c);
    if (a === 'details') {
      if (wide) {
        setPicked(c.ref);
      } else {
        setOver(c);
      }
    } else if (a === 'collection') {
      setCollect(c);
    } else if (a === 'run' || a === 'tag') {
      setDialog({kind: a, one: c});
    } else if (id != null) {
      batch.open(a, {ids: [id]}, 1);
    }
  };
  let recordings = async () => (await allRefs(asked)).filter(r => r.startsWith('m')).map(r => Number(r.slice(1)));
  let pics = tab === 'pictures';
  let strip = tab === 'all' && page === 1 && d ? d.results.filter(c => c.type === 'picture' && c.image) : [];
  let advanced = `/find/advanced${qs({...asked, tab: undefined})}`;
  let asTable = `/search${qs({q: q || undefined})}`;
  let pages = d ? Math.ceil(d.total / d.per) : 0;
  return (
    <div className="fu-find" data-side={wide && !!current && !pics || undefined}>
      <div className="fu-findtop">
        <nav className="fu-findtabs" aria-label="What to show">
          {(d?.tabs || language?.tabs || []).map((t: any) => {
            if (t.count === 0 && t.id !== 'all' && t.id !== tab) {
              return null;
            }
            let href = findHref(q, {...Object.fromEntries(Object.entries(base).filter(([k]) => k !== 'q')), ...(t.id === 'all' ? {} : {tab: t.id})});
            return <a key={t.id} href={href} aria-current={t.id === tab ? 'page' : undefined} onClick={e => go(e, href)}>{t.label}{t.id !== 'all' && t.count != null && <span>{` ${t.count.toLocaleString()}`}</span>}</a>;
          })}
        </nav>
        <button type="button" className="fu-toolbtn" aria-expanded={tools} onClick={() => setTools(!tools)}><Line name="tune" size={20} />Tools</button>
      </div>
      {tools && <Tools language={language} params={params} advanced={advanced} />}

      <div className="fu-findbody">
        <div className="fu-findlist" aria-busy={res.loading} data-old={res.loading && !!d || undefined}>
          <h1 className="fu-vh">{q ? `Results for ${q}` : 'Search'}</h1>
          {!anything && <p className="fu-findnone">Type what you’re looking for in the box above.</p>}
          {res.error && <ErrorNote error={res.error} onRetry={res.reload} />}
          {q && tab === 'all' && page === 1 && <Answer asked={asked} />}
          {!d && res.loading && <Loading label="Searching" />}
          {d && (
            <>
              {d.warning && <p className="fu-findnote">{d.warning}</p>}
              {d.meaning.closest && !d.any && <p className="fu-findnote">Nothing says this outright. These are only the closest by meaning, and may not be about it.</p>}
              {d.any && <p className="fu-findnote">No file has all of these words. These have some of them.</p>}
              {d.variants.length > 0 && <p className="fu-findnote">{`Other spellings were looked for too: ${d.variants.slice(0, 6).join(', ')}. `}
                <button type="button" className="fu-link" onClick={() => setParams({exact: '1', page: null}, {replace: false})}>Only the words as typed</button></p>}
              {d.chips.length > 0 && (
                <div className="fu-findchips" role="group" aria-label="Only these">
                  {d.chips.map((c, i) => (
                    <button key={i} type="button" aria-label={`Take off ${c.label || c.text}`} onClick={() => (c.param
                      ? setParams({[c.param]: null, page: null, ...(c.param === 'when' ? {from: null, to: null} : {})}, {replace: false})
                      : setParams({q: c.without || null, page: null, ...(c.sort ? {sort: c.sort} : {})}, {replace: false}))}>{c.label || c.text}<Line name="close" size={16} /></button>
                  ))}
                </div>
              )}
              {(tab === 'all' || tab === 'people') && page === 1 && <Named d={d} />}
              {tab !== 'people' && d.total > 0 && (
                <div className="fu-findacts">
                  <span role="status">{`${d.total.toLocaleString()} found`}</span>
                  <button type="button" className="fu-link" onClick={() => setDialog({kind: 'keep'})}>Save as a collection</button>
                  <button type="button" className="fu-link" onClick={async () => buildQa(await allRefs(asked))}>Make a dataset</button>
                  <button type="button" className="fu-link" onClick={() => setDialog({kind: 'tag'})}>Tag them</button>
                  <button type="button" className="fu-link" onClick={() => setDialog({kind: 'run'})}>Run a workflow</button>
                  <button type="button" className="fu-link" onClick={async () => {
                    let ids = await recordings();
                    if (ids.length) {
                      batch.open('export', {ids}, ids.length);
                    } else {
                      ToastQueue.info('Export writes transcripts, and none of these are recordings.', {timeout: 5000});
                    }
                  }}>Export</button>
                  {(tab === 'recordings' || tab === 'all') && <a className="fu-link" href={asTable} onClick={e => go(e, asTable)}>Recordings as a table, with every filter</a>}
                </div>
              )}
              {!d.total && !d.people.length && !d.things.length && (
                <div className="fu-findnone">
                  <p><b>Nothing found{q ? ` for “${q}”` : ''}.</b></p>
                  <p>Try fewer or other words{narrowed ? ', or take off a filter above' : ''}. A quoted phrase has to match word for word.</p>
                </div>
              )}
              {pics ? (
                <ul className="fu-picgrid">
                  {d.results.map(c => <li key={c.ref}><a href={c.href} onClick={e => go(e, c.href)}><Thumb c={c} /><span>{c.title}</span></a></li>)}
                </ul>
              ) : d.results.length > 0 && (
                <ul className="fu-results">
                  {d.results.map(c => <ResultRow key={c.ref} c={c} current={wide && c === current} onPick={wide ? () => setPicked(c.ref) : undefined} onAction={onAction} />)}
                </ul>
              )}
              {strip.length > 1 && (
                <section className="fu-strip" aria-label="Pictures">
                  <h2>Pictures</h2>
                  <ul className="fu-picgrid">
                    {strip.slice(0, 6).map(c => <li key={c.ref}><a href={c.href} onClick={e => go(e, c.href)}><Thumb c={c} /><span>{c.title}</span></a></li>)}
                  </ul>
                </section>
              )}
              {pages > 1 && (
                <nav className="fu-findpager" aria-label="Pages">
                  {pageNumbers(page, pages).map((n, i) => (n == null ? <span key={`g${i}`} aria-hidden>…</span>
                    : <a key={n} href={`/find${qs({...asked, page: n})}`} aria-current={n === page ? 'page' : undefined} aria-label={`Page ${n}`} onClick={e => go(e, `/find${qs({...asked, page: n})}`)}>{n}</a>))}
                </nav>
              )}
              {q && page === 1 && !narrowed && (tab === 'all' || pics) && <PictureSearch q={q} quiet={!pics} />}
              {q && page === 1 && !narrowed && (tab === 'all' || tab === 'recordings') && <SoundSearch q={q} quiet={tab === 'all'} />}
              {q && tab === 'all' && page === 1 && !narrowed && <InChats key={`c${q}`} q={q} />}
              {q && tab === 'all' && page === 1 && !narrowed && <OtherDevices key={q} q={q} />}
              {q && tab === 'all' && page === 1 && <WebResults q={q} when={asked.when} />}
            </>
          )}
        </div>
        {wide && current && !pics && <aside className="fu-details" aria-label={`About ${current.title}`}><DetailsPanel c={current} /></aside>}
      </div>
      {batch.dialogs}
      <DialogContainer onDismiss={() => setCollect(null)}>
        {collect && <AddTo refs={async () => [collect!.ref]} title={collect.title} onDone={res.reload} />}
      </DialogContainer>
      <DialogContainer onDismiss={() => setDialog(null)}>
        {dialog?.kind === 'keep' && <KeepDialog asked={d?.read ? {...asked, q: d.read, name: q} : asked} />}
        {dialog?.kind === 'tag' && <TagFiles onDone={res.reload} refs={async () => (dialog.one ? [dialog.one.ref] : allRefs(asked))}
          title={dialog.one ? dialog.one.title : `${d && d.total > MOST ? `The first ${MOST} of ` : 'The '}${plural(d?.total || 0, 'file')} this search found.`} />}
        {dialog?.kind === 'run' && (dialog.one
          ? <RunOnFiles refs={async () => [dialog.one!.ref]} title={dialog.one.title} />
          : <RunOnFiles refs={() => allRefs(asked)} title={`On ${d && d.total > MOST ? `the first ${MOST} of ` : 'the '}${plural(d?.total || 0, 'file')} this search found.`} />)}
      </DialogContainer>
      <DialogContainer onDismiss={() => setOver(null)}>
        {over && (
          <FullscreenDialog>
            {({close}) => (
              <>
                <Heading slot="title">About this file</Heading>
                <ButtonGroup><Button variant="secondary" onPress={close}>Close</Button></ButtonGroup>
                <Content><div className="fu-details fu-detailsover"><DetailsPanel c={over} /></div></Content>
              </>
            )}
          </FullscreenDialog>
        )}
      </DialogContainer>
    </div>
  );
}
