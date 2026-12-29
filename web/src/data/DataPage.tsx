// /data - Data (ADR-189): the library, spreadsheets, SQLite files and GitHub repositories as tables to sort, filter,
// count, ask in SQL and take away. Everything about a view is in its address, so it can be kept, sent and gone back to.
import {lazy, type ReactNode, Suspense, useEffect, useMemo, useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {SearchField} from '@react-spectrum/s2/SearchField';
import {TextArea} from '@react-spectrum/s2/TextArea';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {api, del, post, put, useApi} from '../api';
import {pickFiles} from '../capture/add';
import {download} from '../download';
import {useEvents} from '../events';
import {ErrorNote, Loading} from '../components/Page';
import {ago, plural, size} from '../format';
import {Act, CardHead, Facts, List, PlacePage, Row, State} from '../place/parts';
import type {MapData} from '../graph/data';
import {navigate, useLocation} from '../router';
import {go} from '../shell/Shell';
import {alone, type All, type Answer, type Ask, askOf, type Cell, type Column, type Filter, GRAPH_ASKS, type GraphCell, hrefOf, nameOf, PER, placeOf, type Rows, said, sqlHref, type Table, type Test, TESTS, thingHref} from './model';
import './data.css';

const GraphMap = lazy(() => import('../graph/GraphMap').then(m => ({default: m.GraphMap})));

const n = (x: number) => x.toLocaleString();
const failed = (e: any) => {
  ToastQueue.negative(e?.message || String(e), {timeout: 8000});
};

/** What a POST answers with, asked again when what's asked changes. */
function useAnswer<T>(path: string, body: unknown, on = true) {
  let key = JSON.stringify(body);
  let [st, setSt] = useState<{key: string; data?: T; error?: any}>({key: ''});
  let [tick, setTick] = useState(0);
  useEffect(() => {
    if (!on) {
      return;
    }
    let ctl = new AbortController();
    api<T>(path, {method: 'POST', body: JSON.parse(key), signal: ctl.signal}).then(
      data => setSt({key, data}),
      error => error?.name !== 'AbortError' && setSt(s => ({...s, key, error}))
    );
    return () => ctl.abort();
  }, [path, key, on, tick]);
  return {data: st.data, error: st.key === key ? st.error : undefined, busy: on && st.key !== key, reload: () => setTick(t => t + 1)};
}

function Crumbs({source, here, all}: {source: string; here: string; all?: All}) {
  return (
    <nav className="fu-crumbs" aria-label="Where this is">
      <a href="/data" onClick={e => go(e, '/data')}>Data</a><span aria-hidden>›</span>
      <span>{nameOf(source, all)}</span><span aria-hidden>›</span><span aria-current="page">{here}</span>
    </nav>
  );
}

function Pick({label, value, options, onChange}: {label: string; value: string; options: [string, string][]; onChange: (v: string) => void}) {
  return (
    <label className="fu-datapick"><span>{label}</span>
      <select value={value} onChange={e => onChange(e.target.value)}>{options.map(([k, t]) => <option key={k} value={k}>{t}</option>)}</select>
    </label>
  );
}

const FORMATS: [string, string][] = [['csv', 'CSV, for a spreadsheet'], ['json', 'JSON'], ['ndjson', 'JSON, a line for each row'], ['sqlite', 'SQLite'], ['page', 'A page anyone can open']];

/** Takes what's on the screen away as a file. */
function Take({ask, name}: {ask: Record<string, unknown>; name: string}) {
  let [open, setOpen] = useState(false);
  let [format, setFormat] = useState('csv');
  let [about, setAbout] = useState({title: '', text: '', credit: '', licence: ''});
  let [busy, setBusy] = useState(false);
  let save = async () => {
    setBusy(true);
    try {
      let made = await post<{name: string; rows: number}>('/api/data/export', {...ask, ...about, title: about.title || name, format});
      await download(`/api/data/exports/${encodeURIComponent(made.name)}`, made.name);
      setOpen(false);
    } catch (e) {
      failed(e);
    } finally {
      setBusy(false);
    }
  };
  let field = (k: keyof typeof about, label: string, description?: string) =>
    <TextField label={label} description={description} value={about[k]} onChange={v => setAbout(a => ({...a, [k]: v}))} />;
  return (
    <div className="fu-datatake">
      <button type="button" className="fu-btn fu-sm" aria-expanded={open} onClick={() => setOpen(!open)}>Save as a file</button>
      {open && (
        <form className="fu-databox" onSubmit={e => {
          e.preventDefault();
          void save();
        }}>
          <Pick label="Kind of file" value={format} options={FORMATS} onChange={setFormat} />
          {format === 'page' && (
            <>
              <p>One HTML file with the rows in it. Whoever you give it to can search and sort them in any browser, with nothing to install.</p>
              {field('title', 'Title')}
              {field('text', 'What it is')}
              {field('credit', 'Where the data is from')}
              {field('licence', 'What others may do with it', 'Such as CC BY 4.0')}
            </>
          )}
          <Button type="submit" variant="accent" isPending={busy}>Save</Button>
        </form>
      )}
    </div>
  );
}

function Value({v, column, source, table, whole}: {v: GraphCell; column?: Column; source: string; table?: string; whole?: boolean}): ReactNode {
  if (v == null) {
    return <span className="fu-datanone" aria-label="Nothing">–</span>;
  }
  if (typeof v === 'boolean') {
    return v ? 'true' : 'false';
  }
  if (Array.isArray(v)) {
    // (a path reads as things with the links between them)
    return <span className="fu-datapath">{v.map((x, i) => <span key={i}><Value v={x} source={source} /></span>)}</span>;
  }
  if (typeof v === 'object') {
    if ('node' in v && typeof v.node === 'string') {
      let href = thingHref(v.node);
      return href ? <a href={href} title={String(v.label ?? '')} onClick={e => go(e, href!)}>{String(v.name)}</a> : String(v.name);
    }
    return 'link' in v && typeof v.link === 'string' ? <span className="fu-datatie">{v.link.toLowerCase().replaceAll('_', ' ')}</span> : JSON.stringify(v);
  }
  if (column?.links) {
    let [to, at] = column.links;
    let href = hrefOf(source, {table: to, filters: [{column: at, test: 'is', value: v}]});
    return <a href={href} aria-label={`${v}, in ${to}`} onClick={e => {
      e.stopPropagation();
      go(e, href);
    }}>{String(v)}</a>;
  }
  let place = table && column?.name === 'id' ? placeOf(source, table, v) : null;
  if (place) {
    return <a href={place} aria-label={`Open ${v}`} onClick={e => {
      e.stopPropagation();
      go(e, place!);
    }}>{v}</a>;
  }
  if (typeof v === 'number') {
    return Number.isInteger(v) ? String(v) : String(Math.round(v * 1e6) / 1e6);
  }
  if (/^https?:\/\/\S+$/.test(v) && !v.endsWith('…')) {
    return <a href={v} target="_blank" rel="noreferrer" onClick={e => e.stopPropagation()}>{whole ? v : v.replace(/^https?:\/\/(www\.)?/, '')}</a>;
  }
  return v;
}

function Grid({rows, columns, about, source, table, sort, desc, onSort, onOpen, open}: {
  rows: GraphCell[][]; columns: string[]; about?: Column[]; source: string; table?: string; sort?: string | null; desc?: boolean;
  onSort?: (c: string) => void; onOpen?: (i: number) => void; open?: number | null;
}) {
  let of = (c: string) => about?.find(a => a.name === c);
  return (
    <div className="fu-datawide" tabIndex={0} role="region" aria-label={table || 'Answer'}>
      <table>
        <thead><tr>
          {onOpen && <th scope="col"><span className="fu-hide">Row</span></th>}
          {columns.map(c => (
            <th key={c} scope="col" aria-sort={onSort ? (sort === c ? (desc ? 'descending' : 'ascending') : 'none') : undefined}>
              {onSort ? <button type="button" onClick={() => onSort(c)}>{c}<span aria-hidden>{sort === c ? (desc ? ' ↓' : ' ↑') : ''}</span></button> : c}
            </th>
          ))}
        </tr></thead>
        <tbody>
          {rows.map((r, i) => (
            <tr key={i} data-current={open === i || undefined}>
              {onOpen && <td><button type="button" className="fu-dataopen" aria-label={`See all of row ${i + 1}`} aria-pressed={open === i} onClick={() => onOpen(i)}>↗</button></td>}
              {r.map((v, j) => <td key={j} data-n={typeof v === 'number' || undefined}><div><Value v={v} column={of(columns[j])} source={source} table={table} /></div></td>)}
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

function AddFilter({columns, onAdd}: {columns: Column[]; onAdd: (f: Filter) => void}) {
  let [column, setColumn] = useState(columns[0]?.name || '');
  let [test, setTest] = useState<Test>('has');
  let [value, setValue] = useState('');
  let c = columns.some(x => x.name === column) ? column : columns[0]?.name || '';
  return (
    <form className="fu-databar" aria-label="Add a filter" onSubmit={e => {
      e.preventDefault();
      if (alone(test) || value.trim()) {
        onAdd({column: c, test, value: alone(test) ? null : value.trim()});
        setValue('');
      }
    }}>
      <Pick label="Only where" value={c} options={columns.map(x => [x.name, x.name])} onChange={setColumn} />
      <Pick label="Test" value={test} options={TESTS} onChange={v => setTest(v as Test)} />
      {!alone(test) && <TextField aria-label="Value" value={value} onChange={setValue} />}
      <Button type="submit" variant="secondary" isDisabled={!alone(test) && !value.trim()}>Add filter</Button>
    </form>
  );
}

function Tables({source, tables, table}: {source: string; tables: Table[]; table: string}) {
  return <Pick label="Table" value={table} options={tables.map(t => [t.name, t.rows == null ? t.name : `${t.name} (${n(t.rows)})`])} onChange={t => navigate(hrefOf(source, {table: t}))} />;
}

/** A table, as its address asks for it. */
function TableView({source, ask, all}: {source: string; ask: Ask; all?: All}) {
  let tables = useAnswer<{tables: Table[]}>('/api/data/tables', {source});
  let table = tables.data?.tables.find(t => t.name === ask.table);
  let body = {...ask, source, limit: PER};
  let {data, error, busy} = useAnswer<Rows>('/api/data/rows', body, !!table);
  let [words, setWords] = useState(ask.q);
  let [open, setOpen] = useState<number | null>(null);
  let key = JSON.stringify(ask);
  useEffect(() => {
    setWords(ask.q);
    setOpen(null);
  }, [key]);
  let to = (change: Partial<Ask>) => navigate(hrefOf(source, {...ask, offset: 0, ...change}), {keepScroll: true});
  let row = useAnswer<{cells: [string, Cell][]}>('/api/data/row', {...ask, source, offset: ask.offset + (open ?? 0)}, open != null);
  let of = (c: string) => table?.columns.find(x => x.name === c);
  let from = ask.offset + 1;
  let last = ask.offset + (data?.rows.length || 0);
  return (
    <PlacePage title={ask.table} lead={table?.about} onClose={() => setOpen(null)} about={open == null ? undefined : `row ${from + open}`}
      actions={<Act href={sqlHref(source, `SELECT * FROM "${ask.table.replaceAll('"', '""')}" LIMIT 100`)}>Ask in SQL</Act>}
      details={open != null && (
        <>
          <CardHead type={ask.table} title={`Row ${n(from + open)}`}><Act onPress={() => setOpen(null)}>Close</Act></CardHead>
          {row.busy ? <Loading /> : <ErrorNote error={row.error} />}
          {!row.busy && row.data && <Facts rows={row.data.cells.map(([c, v]) => [c, v == null ? '' : <span className="fu-datacell"><Value v={v} column={of(c)} source={source} table={ask.table} whole /></span>])} />}
        </>
      )}>
      <Crumbs source={source} here={ask.table} all={all} />
      <ErrorNote error={tables.error} onRetry={tables.reload} />
      {tables.data && !table && <p>There’s no table called {ask.table} here any more. <a href="/data" onClick={e => go(e, '/data')}>See what there is</a></p>}
      {table && (
        <>
          <div className="fu-databar">
            <Tables source={source} tables={tables.data!.tables} table={ask.table} />
            <SearchField aria-label={`Search ${ask.table}`} placeholder="Words anywhere in a row" value={words} onChange={setWords} onSubmit={q => to({q})} onClear={() => to({q: ''})} />
            <Take ask={{...ask, source}} name={ask.table} />
          </div>
          <AddFilter key={ask.table} columns={table.columns} onAdd={f => to({filters: [...ask.filters, f]})} />
          {!!ask.filters.length && (
            <ul className="fu-datachips" aria-label="Filters">
              {ask.filters.map((f, i) => (
                <li key={i}>{said(f)}<button type="button" aria-label={`Remove the filter ${said(f)}`} onClick={() => to({filters: ask.filters.filter((_, j) => j !== i)})}>×</button></li>
              ))}
              <li data-plain><button type="button" onClick={() => to({filters: []})}>Clear all</button></li>
            </ul>
          )}
          {!!(data?.suggested.length || ask.facets.length) && (
            <div className="fu-datacount" role="group" aria-label="Count by">
              <span>Count by</span>
              {[...new Set([...ask.facets, ...(data?.suggested || [])])].map(c => (
                <button key={c} type="button" className={`fu-btn fu-sm${ask.facets.includes(c) ? ' fu-on' : ''}`} aria-pressed={ask.facets.includes(c)}
                  onClick={() => to({facets: ask.facets.includes(c) ? ask.facets.filter(x => x !== c) : [...ask.facets, c]})}>{c}</button>
              ))}
            </div>
          )}
          {!!data?.facets.length && (
            <div className="fu-datafacets">
              {data.facets.map(f => (
                <section key={f.column} aria-label={`Counted by ${f.column}`}>
                  <h2>{f.column}</h2>
                  <ul>
                    {f.values.map(([v, k], i) => (
                      <li key={i}><button type="button" onClick={() => to({filters: [...ask.filters, {column: f.column, test: 'is', value: v}]})}>{v == null || v === '' ? 'Nothing' : String(v)}</button><span>{n(k)}</span></li>
                    ))}
                  </ul>
                  {f.more && <p>And more. Add a filter to see the rest.</p>}
                </section>
              ))}
            </div>
          )}
          <ErrorNote error={error} />
          {!data && busy && <Loading />}
          {data && (
            <div className="fu-datarows" aria-busy={busy}>
              <div className="fu-databar">
                <span role="status">{data.rows.length ? `${n(from)} to ${n(last)}${data.total == null ? '' : ` of ${n(data.total)}`} rows` : 'No rows match.'}</span>
                <Act disabled={!ask.offset} onPress={() => to({offset: Math.max(0, ask.offset - PER)})}>Back</Act>
                <Act disabled={!data.cut} onPress={() => to({offset: ask.offset + PER})}>Next</Act>
              </div>
              {!!data.rows.length && <Grid rows={data.rows} columns={data.columns} about={table.columns} source={source} table={ask.table} sort={ask.sort} desc={ask.desc}
                onSort={c => to(ask.sort !== c ? {sort: c, desc: false} : ask.desc ? {sort: null, desc: false} : {desc: true})} onOpen={i => setOpen(open === i ? null : i)} open={open} />}
            </div>
          )}
        </>
      )}
    </PlacePage>
  );
}

/** An answer's things and links, drawn. */
function Drawn({data}: {data: Answer}) {
  let [selected, setSelected] = useState<string | null>(null);
  let map = useMemo<MapData>(() => {
    let ends = (data.links || []).flatMap(l => [l.from, l.to]);
    let count = new Map<string, number>();
    ends.forEach(e => count.set(e, (count.get(e) || 0) + 1));
    return {
      nodes: (data.nodes || []).map(x => ({
        id: x.id, name: x.name, type: x.labels[0] || 'Other', weight: 1 + (count.get(x.id) || 0), links: count.get(x.id) || 0,
        kind: x.id[0] === 'v' ? 'voice' as const : x.id[0] === 'm' ? 'recording' as const : 'entity' as const, named: true
      })),
      edges: (data.links || []).map((l, i) => ({id: String(i), source: l.from, target: l.to, kind: 'relation', label: l.type.toLowerCase().replaceAll('_', ' '), weight: 1}))
    };
  }, [data]);
  return (
    <section aria-label="The answer, drawn">
      <Suspense fallback={<Loading />}>
        <GraphMap data={map} height={420} selected={selected} onSelect={setSelected} compact exportName="answer"
          onOpen={id => {
            let href = thingHref(id);
            if (href) {
              navigate(href);
            }
          }} />
      </Suspense>
    </section>
  );
}

/** SQL over a source, or Cypher over the graph, its blanks (`:year`, `$year`) filled in on the page. */
function QueryView({source, start, name, all, reload}: {source: string; start: string; name: string; all?: All; reload: () => void}) {
  let tables = useAnswer<{tables: Table[]}>('/api/data/tables', {source});
  let [sql, setSql] = useState(start.trim());
  let [given, setGiven] = useState<Record<string, string>>({});
  let [blanks, setBlanks] = useState<string[]>([]);
  let [ran, setRan] = useState<{sql: string; params: Record<string, string>; data: Answer} | null>(null);
  let [error, setError] = useState<any>(null);
  let [busy, setBusy] = useState(false);
  let [title, setTitle] = useState(name);
  let run = async () => {
    setBusy(true);
    setError(null);
    try {
      let params = given;
      let data = await post<Answer>('/api/data/query', {source, sql, params, limit: 1000, ask: true, draw: true});
      setBlanks(data.blanks || []);
      setRan(data.rows ? {sql, params, data} : null);
      navigate(sqlHref(source, sql, title), {replace: true});
    } catch (e) {
      setRan(null);
      setError(e);
    } finally {
      setBusy(false);
    }
  };
  let save = () => post('/api/data/queries', {source, sql, name: title, id: all?.queries.find(q => q.name === title && q.source === source)?.id}).then(() => {
    ToastQueue.positive('Saved.', {timeout: 5000});
    reload();
  }, failed);
  let graph = source === 'graph';
  let word = graph ? 'Cypher' : 'SQL';
  let missing = blanks.filter(b => given[b] == null || given[b] === '');
  return (
    <PlacePage title={name || (graph ? 'Ask the graph' : 'Ask in SQL')} lead={`${graph ? 'Find how people, topics and files are connected, in Cypher. ' : ''}A query only reads: nothing here can change your data. It’s stopped after 20 seconds.`}>
      <Crumbs source={source} here={name || word} all={all} />
      {graph && (
        <div className="fu-datacount" role="group" aria-label="Start from">
          <span>Start from</span>
          {GRAPH_ASKS.map(([t, q]) => <button key={t} type="button" className="fu-btn fu-sm" onClick={() => {
            setSql(q);
            setRan(null);
            setError(null);
            setBlanks([]);
          }}>{t}</button>)}
        </div>
      )}
      <form className="fu-dataquery" onSubmit={e => {
        e.preventDefault();
        void run();
      }}>
        <div onKeyDown={e => {
          if ((e.metaKey || e.ctrlKey) && e.key === 'Enter') {
            e.preventDefault();
            void run();
          }
        }}>
          <TextArea label="Query" value={sql} onChange={setSql} description={`Cmd or Ctrl + Enter runs it. Write ${graph ? '$name' : ':year'} to be asked for a value.`} />
        </div>
        {blanks.map(b => <TextField key={b} label={b} value={given[b] || ''} onChange={v => setGiven(g => ({...g, [b]: v}))} />)}
        <div className="fu-databar">
          <Button type="submit" variant="accent" isPending={busy} isDisabled={!sql.trim()}>Run</Button>
          <TextField aria-label="Name to save it under" placeholder="Name to save it under" value={title} onChange={setTitle} />
          <Button variant="secondary" isDisabled={!sql.trim() || !title.trim()} onPress={save}>Save query</Button>
        </div>
      </form>
      <ErrorNote error={error} />
      {!ran && !error && !!missing.length && <p role="status">{`Fill in ${missing.join(', ')}, then run it.`}</p>}
      {ran?.data.rows && (
        <div className="fu-datarows">
          <div className="fu-databar">
            <p role="status">{`${plural(ran.data.rows.length, 'row')}${ran.data.cut ? '. There are more: save it as a file to have them all.' : ''}`}</p>
            {!!ran.data.rows.length && <Take ask={{source, sql: ran.sql, params: ran.params}} name={title || 'Answer'} />}
          </div>
          {!!ran.data.links?.length && <Drawn data={ran.data} />}
          {!!ran.data.rows.length && <Grid rows={ran.data.rows} columns={ran.data.columns!} source={source} />}
        </div>
      )}
      {(graph ? [['Things', false], ['Links', true]] as const : [['Tables', false]] as const).map(([title, link]) => <List key={title} title={title}>
        {(tables.data?.tables || []).filter(t => !!t.link === link).map(t => (
          <Row key={t.name} title={t.name} href={graph ? undefined : hrefOf(source, {table: t.name})} meta={t.about} end={t.rows == null ? undefined : n(t.rows)}>
            <p className="fu-datacols">{t.columns.map(c => <button key={c.name} type="button" aria-label={`Add ${c.name} to the query`} onClick={() => setSql(s => `${s}${!s || /\s$/.test(s) ? '' : ' '}${c.name}`)}>{c.name}</button>)}</p>
          </Row>
        ))}
      </List>)}
    </PlacePage>
  );
}

const EVERY: [string, string][] = [['1', 'Every hour'], ['24', 'Every day'], ['168', 'Every week'], ['0', 'Only when I ask']];

function GitHub({all, reload}: {all: All; reload: () => void}) {
  let [what, setWhat] = useState('');
  let [every, setEvery] = useState('24');
  let [token, setToken] = useState('');
  let [busy, setBusy] = useState(false);
  let g = all.github;
  let act = async (f: () => Promise<unknown>) => {
    setBusy(true);
    try {
      await f();
      reload();
    } catch (e) {
      failed(e);
    } finally {
      setBusy(false);
    }
  };
  return (
    <List title="GitHub" note="Repositories with their issues, pull requests, comments, commits and releases"
      actions={!!g.follow.length && <Act disabled={busy || !!g.job} onPress={() => act(() => post('/api/data/github'))}>{g.job ? 'Looking…' : 'Look now'}</Act>}>
      <li className="fu-datafree">
        <form className="fu-databar" onSubmit={e => {
          e.preventDefault();
          void act(() => post('/api/data/github', {what, every: Number(every)}).then(() => setWhat('')));
        }}>
          <TextField label="What to bring in" placeholder="owner/name, a name, or an address" description="A name brings all of theirs. “stars of” a name brings what they starred." value={what} onChange={setWhat} />
          <Pick label="Look again" value={every} options={EVERY} onChange={setEvery} />
          <Button type="submit" variant="secondary" isDisabled={!what.trim() || busy}>Bring in</Button>
        </form>
        {!g.token && (
          <form className="fu-databar" onSubmit={e => {
            e.preventDefault();
            void act(() => put('/api/marketplace/github', {token}).then(() => setToken('')));
          }}>
            <TextField type="password" label="GitHub token (optional)" description="For private repositories, and for more than a few public ones: without a token GitHub answers 60 questions an hour. It needs to read only." value={token} onChange={setToken} />
            <Button type="submit" variant="secondary" isDisabled={!token.trim() || busy}>Save token</Button>
          </form>
        )}
      </li>
      {g.follow.map(f => (
        <Row key={f.id} icon="web" title={f.what}
          meta={f.error || (f.checked ? `Looked ${ago(f.checked)}${f.every ? `, ${EVERY.find(e => e[0] === String(f.every))?.[1].toLowerCase() || `every ${f.every} hours`}` : ''}` : 'Coming in now')}
          end={<>{f.error && <State tone={f.next ? 'wait' : 'bad'}>{f.next ? 'Waiting' : 'Failed'}</State>}<Act disabled={busy} onPress={() => act(() => del(`/api/data/github/${f.id}`))}>Stop</Act></>} />
      ))}
      {!!g.counts.repos && Object.entries(g.counts).filter(([, k]) => k).map(([t, k]) => <Row key={t} icon="data" title={t} href={hrefOf('github', {table: t})} end={n(k)} />)}
    </List>
  );
}

function Overview({all, error, reload}: {all?: All; error: any; reload: () => void}) {
  let library = useAnswer<{tables: Table[]}>('/api/data/tables', {source: 'library'});
  let tables = library.data?.tables || [];
  let [path, setPath] = useState('');
  let [busy, setBusy] = useState(false);
  let opened = (id: string) => {
    reload();
    navigate(`/data?source=${id}`);
  };
  let give = async (files: File[]) => {
    setBusy(true);
    try {
      for (let f of files) {
        let res = await fetch(`/api/data/upload?name=${encodeURIComponent(f.name)}`, {method: 'POST', headers: {'X-Fusion': '1', 'Content-Type': 'application/octet-stream'}, credentials: 'same-origin', body: f});
        let got = await res.json().catch(() => null);
        if (!res.ok) {
          throw new Error(got?.error || `${f.name} didn’t arrive. Try again.`);
        }
        opened(got.file.id);
      }
    } catch (e) {
      failed(e);
    } finally {
      setBusy(false);
    }
  };
  return (
    <PlacePage title="Data" lead="Look through your library, a spreadsheet, a database or a GitHub repository as tables: sort, filter, count, and save what you find."
      actions={<><Act href={sqlHref('graph')}>Ask the graph</Act><Act href={sqlHref('library')}>Ask in SQL</Act><Act main icon="add" disabled={busy} onPress={() => pickFiles(give)}>Open a file</Act></>}>
      <ErrorNote error={error} onRetry={reload} />
      {!all && !error && <Loading />}
      {!!all?.queries.length && (
        <List title="Saved queries">
          {all.queries.map(q => <Row key={q.id} icon="search" title={q.name} href={sqlHref(q.source, q.sql, q.name)} meta={nameOf(q.source, all)}
            end={<Act onPress={() => del(`/api/data/queries/${q.id}`).then(reload, failed)}>Delete</Act>} />)}
        </List>
      )}
      {all && (
        <List title="Files" note="Excel, CSV, JSON and SQLite">
          <li className="fu-datafree">
            <form className="fu-databar" onSubmit={e => {
              e.preventDefault();
              setBusy(true);
              post('/api/data/open', {path}).then(r => {
                setPath('');
                opened(r.file.id);
              }, failed).finally(() => setBusy(false));
            }}>
              <TextField label="Open one on this computer where it is" placeholder="Its full path" value={path} onChange={setPath} />
              <Button type="submit" variant="secondary" isDisabled={!path.trim() || busy}>Open</Button>
            </form>
          </li>
          {all.files.map(f => <Row key={f.id} icon="doc" title={f.name} href={`/data?source=${f.id}`} meta={f.here ? f.path : `${f.path} isn’t here now`}
            end={<>{f.size != null && size(f.size)}<Act onPress={() => del(`/api/data/files/${f.id}`).then(reload, failed)}>{f.sent ? 'Delete' : 'Remove'}</Act></>} />)}
          {all.library.map(f => <Row key={f.id} icon="doc" title={f.name} href={`/data?source=${f.id}`} meta="In your library" end={f.size == null ? undefined : size(f.size)} />)}
        </List>
      )}
      <List title="Your library" empty={library.error ? library.error.message : undefined}>
        {tables.filter(t => t.rows !== 0).map(t => <Row key={t.name} icon="data" title={t.name} href={hrefOf('library', {table: t.name})} meta={t.about} end={t.rows == null ? undefined : n(t.rows)} />)}
        {tables.some(t => t.rows === 0) && (
          <li className="fu-datafree"><p className="fu-dataempty">Nothing yet in {tables.filter(t => t.rows === 0).map((t, i, l) => (
            <span key={t.name}>{i ? (i === l.length - 1 ? ' and ' : ', ') : ''}<a href={hrefOf('library', {table: t.name})} title={t.about} onClick={e => go(e, hrefOf('library', {table: t.name}))}>{t.name}</a></span>
          ))}</p></li>
        )}
      </List>
      {all && <GitHub all={all} reload={reload} />}
    </PlacePage>
  );
}

/** A file: straight to its table when it has only one. */
function SourceView({source, all}: {source: string; all?: All}) {
  let {data, error, reload} = useAnswer<{tables: Table[]}>('/api/data/tables', {source});
  let only = data?.tables.length === 1 ? data.tables[0].name : null;
  useEffect(() => {
    if (only) {
      navigate(hrefOf(source, {table: only}), {replace: true});
    }
  }, [only, source]);
  return (
    <PlacePage title={nameOf(source, all)} actions={<Act href={sqlHref(source)}>Ask in SQL</Act>}>
      <Crumbs source={source} here="Tables" all={all} />
      <ErrorNote error={error} onRetry={reload} />
      {!data && !error && <Loading />}
      {data && !only && (
        <List title={plural(data.tables.length, 'table')}>
          {data.tables.map(t => <Row key={t.name} icon="data" title={t.name} href={hrefOf(source, {table: t.name})} meta={t.about || t.columns.map(c => c.name).join(', ')} end={t.rows == null ? undefined : n(t.rows)} />)}
        </List>
      )}
    </PlacePage>
  );
}

export default function DataPage() {
  let {params} = useLocation();
  let {data, error, reload} = useApi<All>('/api/data');
  useEvents(ev => {
    if (ev?.type === 'data') {
      reload();
    }
  });
  let job = data?.github.job;
  useEffect(() => {
    if (job) {
      let t = setInterval(reload, 3000);
      return () => clearInterval(t);
    }
  }, [job, reload]);
  let source = params.get('source');
  let sql = params.get('sql');
  if (source && sql != null) {
    return <QueryView key={`${source} ${params.get('name') || ''}`} source={source} start={sql} name={params.get('name') || ''} all={data} reload={reload} />;
  }
  if (source && params.get('table')) {
    return <TableView key={`${source} ${params.get('table')}`} source={source} ask={askOf(params)} all={data} />;
  }
  if (source) {
    return <SourceView key={source} source={source} all={data} />;
  }
  return <Overview all={data} error={error} reload={reload} />;
}
