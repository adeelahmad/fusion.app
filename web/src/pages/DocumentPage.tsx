// A document, an email or a web page, read like a recording's transcript (ADR-121): its pages down the left (as a
// recording's chapters), its text in the middle with the names it says marked (each one a link to the person's or the
// thing's page) and Find, and the same panels beside it as a recording's: people, what it mentions, a graph of the
// names said together, Ask, tags, notes, datasets, what the nodes found, language and details. No player on top.
import {Suspense, lazy, useEffect, useMemo, useRef, useState} from 'react';
import type {ReactNode} from 'react';
import {SegmentedControl, SegmentedControlItem} from '@react-spectrum/s2/SegmentedControl';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {SearchField} from '@react-spectrum/s2/SearchField';
import {ToggleButton} from '@react-spectrum/s2/ToggleButton';
import {Text} from '@react-spectrum/s2/Text';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import Chat from '@react-spectrum/s2/icons/Chat';
import {useApi} from '../api';
import {Days} from '../calendar/Days';
import {Linked} from '../mention/Linked';
import {date, plural} from '../format';
import {navigate, useLocation} from '../router';
import {ErrorNote, Loading} from '../components/Page';
import {DocView} from '../preview/DocView';
import {AskPanel} from '../components/AskPanel';
import {usePluginPanels} from '../plugins/PluginFrame';
import {PanelDeck, PanelTab} from '../components/PanelDeck';
import {GraphView, TYPE_LABEL} from '../components/GraphView';
import type {GraphData} from '../components/GraphView';
import {NotesPage} from '../notes/NotesPage';
import {TagsEditor} from '../resources/Tags';
import {AnalysisView} from '../resources/AnalysisView';
import {DatasetsPanel} from './file/UsedBy';
import {thingHref} from '../thing/ThingPage';
import {keep, kept} from '../kept';
import {isPdf, usePdfHighlights} from '../pdf/model';
import type {PdfHandle} from '../pdf/PdfView';
import '../resources/document.css';

// (pdf.js comes with them, so they're fetched when a PDF is opened)
const PdfView = lazy(() => import('../pdf/PdfView').then(m => ({default: m.PdfView})));
const PdfHighlightList = lazy(() => import('../pdf/PdfView').then(m => ({default: m.PdfHighlightList})));

export interface ReaderMark {a: number; b: number; key: string; type: string; quote: string}
export interface ReaderBlock {id: number; kind: string; page: number | null; t0: number | null; text: string; lang: string | null; marks: ReaderMark[]}
export interface ReaderName {key: string; type: string; said: number; first: number; entity_id: number | null; name: string}
export interface Reader {
  ref: string; resource_id: number; kind: string; title: string | null; name: string | null; mime: string | null; path: string | null;
  pages: number | null; author: string | null; dated: number | null; language: string | null; language_name: string | null;
  translations: string[]; parent_id: number | null; total: number; offset: number; blocks: ReaderBlock[]; names: ReaderName[];
}

const KIND: Record<string, string> = {document: 'Document', email: 'Email', webpage: 'Web page'};
const PANELS: PanelTab[] = [['people', 'People'], ['mentioned', 'Mentioned'], ['graph', 'Graph'], ['chat', 'Chats'], ['links', 'Links'], ['tags', 'Tags'],
  ['notes', 'Notes'], ['language', 'Language'], ['datasets', 'Datasets'], ['analysis', 'What the nodes found'], ['details', 'Details']]
  .map(([key, label]) => ({key, label}));
const FIRST_PANELS = ['people', 'mentioned', 'chat', 'notes', 'links'];
/** A PDF has its highlights beside it too, first, with the notes. */
const PDF_PANELS: PanelTab[] = [{key: 'highlights', label: 'Highlights'}, ...PANELS];
const FIRST_PDF_PANELS = ['highlights', 'notes', 'people', 'chat', 'links'];

function go(href: string) {
  return (e: React.MouseEvent) => {
    if (e.button === 0 && !e.metaKey && !e.ctrlKey) {
      e.preventDefault();
      navigate(href);
    }
  };
}

function nameHref(n: {entity_id: number | null; name: string; type: string}) {
  if (n.type === 'Person') {
    return `/people/${encodeURIComponent(n.name)}`;
  }
  return n.entity_id != null ? thingHref(`e${n.entity_id}`, n.name, n.type) : `/graph?q=${encodeURIComponent(n.name)}`;
}

/** Where a page's text starts: "Page 3", or the part it is (an email's subject, its body). */
function pageLabel(b: ReaderBlock) {
  if (b.kind === 'subject') {
    return 'Subject';
  }
  if (b.page != null && b.page > 0) {
    return `Page ${b.page}`;
  }
  return b.kind === 'body' ? 'Body' : 'Text';
}

/** The text of a piece, the names in it linked and what Find looks for marked. */
function Piece({b, names, find, showNames}: {b: ReaderBlock; names: Map<string, ReaderName>; find: string; showNames: boolean}) {
  let parts: ReactNode[] = [];
  let at = 0;
  let plain = (text: string, key: string) => {
    if (find.length < 2) {
      return [text];
    }
    let out: ReactNode[] = [];
    let lower = text.toLowerCase();
    let i = 0;
    let n = 0;
    for (let j = lower.indexOf(find); j >= 0; j = lower.indexOf(find, j + find.length)) {
      out.push(text.slice(i, j));
      out.push(<mark key={`${key}-f${n++}`} className="fu-doc-find">{text.slice(j, j + find.length)}</mark>);
      i = j + find.length;
    }
    out.push(text.slice(i));
    return out;
  };
  let marks = showNames ? b.marks.filter(m => m.a >= 0 && m.b > m.a && m.b <= b.text.length) : [];
  marks.forEach((m, i) => {
    if (m.a < at) {
      return;
    }
    parts.push(...plain(b.text.slice(at, m.a), `p${i}`));
    let n = names.get(m.key);
    let href = nameHref({entity_id: n?.entity_id ?? null, name: n?.name || m.quote, type: m.type});
    parts.push(
      <a key={`m${i}`} href={href} onClick={go(href)} className="fu-doc-name" data-type={m.type}
        title={`${TYPE_LABEL[m.type] || m.type}: ${n?.name || m.quote}`}>{b.text.slice(m.a, m.b)}</a>
    );
    at = m.b;
  });
  parts.push(...plain(b.text.slice(at), 'end'));
  return <>{parts}</>;
}

export function DocumentReader({target, about}: {target: string; about: ReactNode}) {
  let {params} = useLocation();
  let r = useApi<Reader>(`/api/resources/${target}/reader?limit=2000`);
  let [find, setFind] = useState(params.get('q') || '');
  let [findAt, setFindAt] = useState(0);
  let [showNames, setShowNames] = useState(true);
  let [want, setWant] = useState<{key: string; n: number} | null>(params.get('tab') ? {key: params.get('tab')!, n: 0} : null);
  let [width, setWidth] = useState(() => window.innerWidth);
  let body = useRef<HTMLDivElement>(null);
  useEffect(() => {
    let on = () => setWidth(window.innerWidth);
    window.addEventListener('resize', on);
    return () => window.removeEventListener('resize', on);
  }, []);
  let d = r.data;
  // a PDF opens as it looks; as text when that was picked last, or when it's opened at words that were searched for
  let pdf = !!d && isPdf(d);
  let at = Number(params.get('highlight')) || null;
  let [mode, setMode] = useState<'pdf' | 'text'>(() => (!at && (params.get('q') || kept('document.view') === 'text') ? 'text' : 'pdf'));
  useEffect(() => {
    if (at) {
      setMode('pdf');
    }
  }, [at]);
  // any other document shows as it looks too: laid out, its rows, or its words on a page
  let looks = !!d && !pdf && d.kind === 'document';
  let asPdf = pdf && mode === 'pdf';
  let asLook = looks && mode === 'pdf';
  let marked = usePdfHighlights(pdf ? d!.ref : null);
  let viewer = useRef<PdfHandle | null>(null);
  let later = useRef<((v: PdfHandle) => void) | null>(null);
  let inPdf = (go: (v: PdfHandle) => void) => {
    if (viewer.current) {
      go(viewer.current);
    } else {
      setMode('pdf');
      later.current = go;
    }
  };
  let plugged = usePluginPanels(d?.kind || 'document', target);
  let names = useMemo(() => new Map((d?.names || []).map(n => [n.key, n])), [d]);
  let needle = find.trim().toLowerCase();
  let found = useMemo(() => (needle.length >= 2 ? (d?.blocks || []).filter(b => b.text.toLowerCase().includes(needle)).map(b => b.id) : []), [d, needle]);
  useEffect(() => {
    if (!found.length) {
      return;
    }
    let id = found[((findAt % found.length) + found.length) % found.length];
    document.getElementById(`doc-piece-${id}`)?.scrollIntoView({block: 'center', behavior: 'smooth'});
  }, [findAt, found.join(',')]);
  let pages = useMemo(() => {
    let out: {label: string; id: number; page: number | null; preview: string}[] = [];
    for (let b of d?.blocks || []) {
      let label = pageLabel(b);
      if (!out.length || out[out.length - 1].label !== label) {
        out.push({label, id: b.id, page: b.page, preview: b.text.slice(0, 80)});
      }
    }
    return out;
  }, [d]);
  let graph = useMemo<GraphData>(() => {
    let nodes = (d?.names || []).slice(0, 80);
    let keep = new Set(nodes.map(n => n.key));
    let pairs = new Map<string, number>();
    for (let b of d?.blocks || []) {
      let here = [...new Set(b.marks.map(m => m.key).filter(k => keep.has(k)))].slice(0, 8);
      for (let i = 0; i < here.length; i++) {
        for (let j = i + 1; j < here.length; j++) {
          let k = [here[i], here[j]].sort().join('|');
          pairs.set(k, (pairs.get(k) || 0) + 1);
        }
      }
    }
    return {
      nodes: nodes.map(n => ({id: n.key, kind: 'entity', name: n.name, type: n.type, weight: n.said, links: 0, entity_id: n.entity_id ?? undefined, mentions: n.said})),
      edges: [...pairs].map(([k, w]) => {
        let [source, target] = k.split('|');
        return {source, target, kind: 'mention', label: 'said together', weight: w};
      }),
    };
  }, [d]);
  if (r.error) {
    return <ErrorNote error={r.error} onRetry={r.reload} />;
  }
  if (!d) {
    return <Loading />;
  }
  let wide = width >= 1180;
  let people = d.names.filter(n => n.type === 'Person');
  let mentioned = d.names.filter(n => n.type !== 'Person');
  let byType = new Map<string, ReaderName[]>();
  mentioned.forEach(n => byType.set(n.type, [...(byType.get(n.type) || []), n]));
  let docLang = d.language || undefined;
  let title = d.title || d.name || d.ref;
  let jump = (id: number) => {
    if (asLook) {
      setMode('text');
      setTimeout(() => document.getElementById(`doc-piece-${id}`)?.scrollIntoView({block: 'start'}), 60);
      return;
    }
    let page = asPdf ? d!.blocks.find(b => b.id === id)?.page : null;
    if (page && viewer.current) {
      viewer.current.page(page);
    } else {
      document.getElementById(`doc-piece-${id}`)?.scrollIntoView({block: 'start', behavior: 'smooth'});
    }
  };
  let modes = (pdf || looks) && (
    <SegmentedControl aria-label="Show it as" selectedKey={mode} onSelectionChange={k => {
      setMode(k as 'pdf' | 'text');
      keep('document.view', String(k));
    }}>
      <SegmentedControlItem id="pdf">{pdf ? 'PDF' : 'Document'}</SegmentedControlItem>
      <SegmentedControlItem id="text">Text</SegmentedControlItem>
    </SegmentedControl>
  );
  let nameList = (list: ReaderName[], empty: string) => list.length ? (
    <ul className="fu-doc-names">
      {list.map(n => (
        <li key={n.key}>
          <a href={nameHref(n)} onClick={go(nameHref(n))}>{n.name}</a>
          <span className="fu-muted">{`said ${n.said}×`}</span>
          <button type="button" className="fu-doc-jump" onClick={() => jump(n.first)} aria-label={`Where ${n.name} is first said`}>First</button>
        </li>
      ))}
    </ul>
  ) : <p className="fu-muted">{empty}</p>;
  let panel = (key: string): ReactNode => {
    switch (key) {
      case 'highlights':
        return marked.error ? <ErrorNote error={marked.error} onRetry={marked.reload} /> : (
          <Suspense fallback={<Loading />}>
            <PdfHighlightList all={marked.all} onShow={id => inPdf(v => v.show(id))} onOpen={(id, comment) => inPdf(v => v.open(id, comment))} />
          </Suspense>
        );
      case 'people':
        return nameList(people, 'No people found in it yet. Names are read as the document is taken in, or a few minutes after Fusion starts.');
      case 'mentioned':
        return byType.size ? [...byType].map(([t, list]) => (
          <div key={t} style={{marginBottom: 12}}>
            <h3 className="fu-doc-h3">{TYPE_LABEL[t] || t}</h3>
            {nameList(list, '')}
          </div>
        )) : <p className="fu-muted">Nothing else mentioned found yet.</p>;
      case 'graph':
        return graph.nodes.length ? (
          <>
            <p className="fu-muted">The names it says, linked when they're said in the same part. Select one to open it.</p>
            <GraphView data={graph} height={380} onSelect={id => {
              let n = id ? names.get(id) : null;
              if (n) {
                navigate(nameHref(n));
              }
            }} />
          </>
        ) : <p className="fu-muted">No names found in it yet.</p>;
      case 'chat':
        return <AskPanel height={520} placeholder={`Ask about ${title}`}
          suggestions={[`Summarise ${d.ref} in a few lines`, `Who is mentioned in ${d.ref}, and why?`, `What does ${d.ref} decide or ask for?`]} />;
      case 'links':
        return <Linked of={d.ref} heading={false} />;
      case 'tags':
        return <TagsEditor target={d.ref} />;
      case 'notes':
        return <NotesPage target={d.ref} title={title} height={420} compact />;
      case 'language':
        return (
          <dl className="fu-meta-grid">
            <div><dt>Its language</dt><dd>{d.language ? <>{d.language_name} <span className="fu-muted">({d.language})</span></> : 'Not known yet'}</dd></div>
            <div><dt>Translated into</dt><dd>{d.translations.length ? d.translations.join(', ') : 'No translations yet'}</dd></div>
            {d.language && (
              <div><dt>More in it</dt><dd><a href={`/resources?tab=all&language=${encodeURIComponent(d.language)}`}
                onClick={go(`/resources?tab=all&language=${encodeURIComponent(d.language)}`)}>{`Files in ${d.language_name}`}</a></dd></div>
            )}
          </dl>
        );
      case 'datasets':
        return <DatasetsPanel target={d.ref} tick={0} onSeek={() => {}} />;
      case 'analysis':
        return <AnalysisView target={d.ref} />;
      default:
        return about;
    }
  };
  let meta = [KIND[d.kind] || d.kind, d.pages ? plural(d.pages, 'page') : '', d.language_name || '', d.author || '', d.dated ? date(d.dated) : '',
    plural(d.names.length, 'name')].filter(Boolean).join(' · ');
  return (
    <div className="fu-doc" data-wide={wide || undefined}>
      {wide && !asPdf && !asLook && pages.length > 1 && (
        <nav className="fu-doc-pages" aria-label="Pages">
          <h2 className="fu-doc-h3">Pages</h2>
          <ol>
            {pages.map(p => (
              <li key={p.id}><button type="button" onClick={() => jump(p.id)}><b>{p.label}</b><span>{p.preview}</span></button></li>
            ))}
          </ol>
        </nav>
      )}
      {asPdf && (
        <Suspense fallback={<Loading />}>
          <PdfView key={d.ref} target={d.ref} name={d.name || title} all={marked.all} reload={marked.reload} handle={viewer} first={at} modes={modes} />
        </Suspense>
      )}
      {asLook && (
        <section className="fu-section fu-doc-read" data-attn="medium" aria-label="The document">
          <div className={style({display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap', paddingBottom: 8})}>
            {modes}
            <span className={style({font: 'ui-sm', color: 'neutral-subdued'})}>{meta}</span>
            <span className={style({flexGrow: 1})} />
            <a href={`/api/resources/${d.ref}/file`} target="_blank" rel="noreferrer">Open the file</a>
          </div>
          <DocView d={d} tall wide={1600} />
        </section>
      )}
      {!asPdf && !asLook && <section className="fu-section fu-doc-read" data-attn="medium" aria-label="The text">
        <div className={style({display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap', paddingBottom: 8})}>
          {modes || <span className={style({font: 'title'})}>Text</span>}
          <span className={style({font: 'ui-sm', color: 'neutral-subdued'})}>{meta}</span>
          <span className={style({flexGrow: 1})} />
          <SearchField aria-label="Find in the document" placeholder="Find" value={find} size="S" styles={style({width: 200})}
            onChange={v => {
              setFind(v);
              setFindAt(0);
            }} onSubmit={() => setFindAt(a => a + 1)} />
          {needle.length >= 2 && (
            <>
              <span className={style({font: 'ui-xs', color: 'neutral-subdued', minWidth: 48, textAlign: 'center'})} aria-live="polite">
                {found.length ? `${(((findAt % found.length) + found.length) % found.length) + 1} of ${found.length}` : 'none'}
              </span>
              <ActionButton size="S" isQuiet aria-label="Previous" isDisabled={!found.length} onPress={() => setFindAt(a => a - 1)}><Text>↑</Text></ActionButton>
              <ActionButton size="S" isQuiet aria-label="Next" isDisabled={!found.length} onPress={() => setFindAt(a => a + 1)}><Text>↓</Text></ActionButton>
            </>
          )}
          <ToggleButton size="S" isSelected={showNames} onChange={setShowNames}><Text>Names</Text></ToggleButton>
          <a href={`/api/resources/${d.ref}/file`} target="_blank" rel="noreferrer">Open the file</a>
        </div>
        {d.blocks.length === 0 ? (
          <p className="fu-muted">No text has been read in it yet. Its flow reads the text as it's taken in; run the Documents flow on it from Workflows if it was taken in before.</p>
        ) : (
          <div ref={body} className="fu-doc-body" lang={docLang}>
            {d.blocks.map((b, i) => {
              let label = pageLabel(b);
              let first = i === 0 || pageLabel(d.blocks[i - 1]) !== label;
              return (
                <div key={b.id}>
                  {first && <h3 className="fu-doc-page">{label}</h3>}
                  <p id={`doc-piece-${b.id}`} lang={b.lang && b.lang !== d.language ? b.lang : undefined}
                    data-found={found.includes(b.id) || undefined}>
                    <Piece b={b} names={names} find={needle} showNames={showNames} />
                  </p>
                </div>
              );
            })}
            {d.total > d.blocks.length && <p className="fu-muted">{`The first ${d.blocks.length} of ${d.total} parts. Open the file for the rest.`}</p>}
          </div>
        )}
      </section>}
      <div className="fu-doc-side">
        <Days target={d.ref} label="Days in this document" card />
        <PanelDeck key={plugged.tabs.length} tabs={[...(pdf ? PDF_PANELS : PANELS), ...plugged.tabs]} render={k => panel(k) ?? plugged.panel(k)} columns={1} slots={wide ? 2 : 2} defaults={pdf ? FIRST_PDF_PANELS : FIRST_PANELS} want={want}
          storageKey={pdf ? 'fusion.pdf.panels' : 'fusion.document.panels'} label="About this document" />
      </div>
      <button type="button" className="fu-doc-ask" onClick={() => setWant({key: 'chat', n: Date.now()})}><Chat /> Ask</button>
    </div>
  );
}
