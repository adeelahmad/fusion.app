// Search over one type of file (ADR-122): email, documents, pictures, videos or every file, by the words in them
// (an email's subject and text, a document's pages, text read from pictures) and by name, title or sender. Search
// shows recordings by default; the Type picker brings this view.
import {useEffect, useState} from 'react';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {SearchField} from '@react-spectrum/s2/SearchField';
import {Text} from '@react-spectrum/s2/Text';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {qs, useApi} from '../api';
import {date} from '../format';
import {navigate, setParams, useLocation} from '../router';
import {Empty, ErrorNote, Loading, Page, PageHeader, Section} from './Page';
import '../resources/resources.css';

/** The types Search looks in; `recordings` is the transcripts' own search. */
export const SEARCH_TYPES: [string, string][] = [
  ['recordings', 'Recordings'], ['everything', 'Everything, by meaning'], ['email', 'Email'], ['document', 'Documents'], ['image', 'Pictures'],
  ['video', 'Videos'], ['files', 'Every file']
];

/** Plural names people type in the address, as the kinds they mean. */
const ALIASES: Record<string, string> = {documents: 'document', pictures: 'image', photos: 'image', videos: 'video'};

export function TypePicker({value}: {value: string}) {
  return (
    <Picker label="Type" labelPosition="side" value={value} styles={style({width: 260})}
      onChange={k => setParams({type: k === 'recordings' ? null : String(k), page: null, like: null, t: null, kind: null, only: null})}>
      {SEARCH_TYPES.map(([id, label]) => <PickerItem key={id} id={id}>{label}</PickerItem>)}
    </Picker>
  );
}

interface Hit {ref: string; resource_id: number; kind: string; name: string | null; title: string | null; snippet: string | null;
  text_kind: string | null; page: number | null; match: string}
interface Row {ref: string; kind: string; name: string | null; title: string | null; dated: number | null}

const TEXT_KIND: Record<string, string> = {subject: 'subject', body: 'text', page: 'page', ocr: 'text in a picture',
  caption: 'caption', cell: 'cell', label: 'label'};

function open(ref: string) {
  return (e: React.MouseEvent) => {
    if (e.button === 0 && !e.metaKey && !e.ctrlKey) {
      e.preventDefault();
      navigate(`/resource/${ref}`);
    }
  };
}

/** `[a]` marks in a snippet as <mark>. */
function Snippet({text}: {text: string}) {
  let parts = text.split(/\[([^\]]*)\]/);
  return <>{parts.map((p, i) => i % 2 ? <mark key={i}>{p}</mark> : p)}</>;
}

export function FileSearch({type}: {type: string}) {
  let {params} = useLocation();
  let q = params.get('q') || '';
  let [text, setText] = useState(q);
  useEffect(() => setText(q), [q]);
  let kind = type === 'files' ? null : (ALIASES[type] || type);
  let label = SEARCH_TYPES.find(([id]) => id === type)?.[1] || 'Files';
  let hits = useApi<{hits: Hit[]; fts: boolean}>(q ? `/api/resources/search${qs({q, kind, limit: 200})}` : null);
  let list = useApi<{resources: Row[]}>(q ? null : `/api/resources${qs({kind, limit: 100})}`);
  // one row per file, its best match first
  let seen = new Set<string>();
  let rows = (hits.data?.hits || []).filter(h => !seen.has(h.ref) && !!seen.add(h.ref));
  return (
    <Page width="wide">
      <PageHeader title="Search"
        description={q ? `${label} with “${q}”` : `${label}: type words to look in them${type === 'email' ? '. Only email in your library is here; the Inbox has the rest.' : '.'}`}
        actions={type === 'email' ? <a href="/inbox" onClick={e => { e.preventDefault(); navigate('/inbox'); }}>Open the Inbox</a> : undefined} />
      <section className="fu-section" data-attn="high" aria-label="Search">
        <div className={style({display: 'flex', gap: 12, flexWrap: 'wrap', alignItems: 'end'})}>
          <SearchField aria-label={`Search ${label.toLowerCase()}`} placeholder="Words, a name or a sender" value={text}
            onChange={setText} onSubmit={v => setParams({q: v.trim() || null})} onClear={() => setParams({q: null})}
            size="L" styles={style({flexGrow: 1, minWidth: 240})} />
          <TypePicker value={ALIASES[type] || type} />
        </div>
      </section>
      <ErrorNote error={hits.error || list.error} onRetry={q ? hits.reload : list.reload} />
      <Section label="Results">
        {q ? (!hits.data ? <Loading /> : rows.length === 0 ? (
          <Empty title="Nothing found">{`No ${label.toLowerCase()} have these words. Try fewer words, or another type.`}</Empty>
        ) : (
          <ul className="fu-hits">
            {rows.map(h => (
              <li key={h.ref} className="fu-hit" style={{gridTemplateColumns: 'minmax(0, 2fr) minmax(0, 3fr)'}}>
                <a href={`/resource/${h.ref}`} onClick={open(h.ref)}>{h.title || h.name || h.ref}</a>
                <span>
                  {h.snippet ? <Snippet text={h.snippet} /> : <Text>{h.match === 'name' ? 'Its name, title or sender' : ''}</Text>}
                  {h.text_kind ? <span className="fu-muted">{` · in its ${TEXT_KIND[h.text_kind] || h.text_kind}${h.page ? ` ${h.page}` : ''}`}</span> : null}
                </span>
              </li>
            ))}
          </ul>
        )) : (!list.data ? <Loading /> : list.data.resources.length === 0 ? (
          <Empty title={`No ${label.toLowerCase()} yet`}>
            {type === 'email' ? 'Add an email account in Settings › Connected apps; relevant mail comes in by itself.' : 'Add a watched folder and Fusion takes them in.'}
          </Empty>
        ) : (
          <ul className="fu-hits">
            {list.data.resources.map(r => (
              <li key={r.ref} className="fu-hit" style={{gridTemplateColumns: 'minmax(0, 3fr) minmax(0, 1fr)'}}>
                <a href={`/resource/${r.ref}`} onClick={open(r.ref)}>{r.title || r.name || r.ref}</a>
                <span className="fu-muted">{r.dated ? date(r.dated) : ''}</span>
              </li>
            ))}
          </ul>
        ))}
      </Section>
    </Page>
  );
}
