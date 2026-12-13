// Read-only SQL over the catalogue (Settings > Archive turns it on): one SELECT at a time, at most 1000 rows and five
// seconds; the tables and their columns to click into the query; the result as a table, or as CSV to download.
import {useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Button} from '@react-spectrum/s2/Button';
import {Link} from '@react-spectrum/s2/Link';
import {Text} from '@react-spectrum/s2/Text';
import {TextArea} from '@react-spectrum/s2/TextArea';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {ApiError, post, useApi} from '../api';
import {downloadText} from '../download';

interface Result {columns: string[]; rows: unknown[][]; truncated: boolean; ms: number}

const EXAMPLES = [
  'SELECT type, COUNT(*) AS n FROM kg_entities GROUP BY type ORDER BY n DESC',
  'SELECT e.name, COUNT(DISTINCT v.media_id) AS recordings FROM kg_evidence v JOIN kg_entities e ON e.id = v.entity_id GROUP BY e.id ORDER BY recordings DESC LIMIT 25',
  'SELECT r.type, a.name AS source, b.name AS target FROM kg_relations r JOIN kg_entities a ON a.id = r.src JOIN kg_entities b ON b.id = r.dst LIMIT 50'
];

function csv(r: Result) {
  let cell = (v: unknown) => {
    let s = v == null ? '' : String(v);
    return /[",\n]/.test(s) ? `"${s.replace(/"/g, '""')}"` : s;
  };
  return [r.columns.map(cell).join(','), ...r.rows.map(row => row.map(cell).join(','))].join('\n');
}

export function SqlConsole() {
  let tables = useApi<{tables: {name: string; columns: string[]}[]}>('/api/sql/tables');
  let [query, setQuery] = useState(EXAMPLES[0]);
  let [res, setRes] = useState<Result | null>(null);
  let [err, setErr] = useState<string | null>(null);
  let [busy, setBusy] = useState(false);
  let [open, setOpen] = useState<string | null>(null);
  if (tables.error?.status === 403) {
    return (
      <p className={style({font: 'body-sm', color: 'neutral-subdued', margin: 0})}>
        Off. <Link href="/settings?q=sql">Turn it on in Settings</Link> to run read-only queries over the catalogue here.
      </p>
    );
  }
  let run = async () => {
    setBusy(true);
    setErr(null);
    try {
      setRes(await post<Result>('/api/sql', {query}));
    } catch (e: any) {
      setRes(null);
      setErr(e instanceof ApiError ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <div className={style({display: 'grid', gridTemplateColumns: {default: ['minmax(0, 1fr)'], lg: ['220px', 'minmax(0, 1fr)']}, gap: 16})}>
      <div className={style({display: 'flex', flexDirection: 'column', gap: 2, maxHeight: 420, overflow: 'auto', font: 'ui-sm'})}>
        {(tables.data?.tables || []).map(t => (
          <div key={t.name}>
            <button type="button" className={tableName} onClick={() => setOpen(open === t.name ? null : t.name)}>{t.name}</button>
            {open === t.name && (
              <div className={style({display: 'flex', flexWrap: 'wrap', gap: 4, paddingStart: 8, paddingBottom: 4})}>
                {t.columns.map(c => (
                  <button key={c} type="button" className={colName} onClick={() => setQuery(q => `${q}${q.endsWith(' ') ? '' : ' '}${t.name}.${c}`)}>{c}</button>
                ))}
                <ActionButton size="XS" isQuiet onPress={() => setQuery(`SELECT * FROM ${t.name} LIMIT 50`)}><Text>First 50</Text></ActionButton>
              </div>
            )}
          </div>
        ))}
      </div>
      <div className={style({display: 'flex', flexDirection: 'column', gap: 8, minWidth: 0})}>
        <TextArea aria-label="Query" value={query} onChange={setQuery} styles={style({width: 'full'})}
          onKeyDown={e => {
            if ((e.metaKey || e.ctrlKey) && e.key === 'Enter') {
              e.preventDefault();
              void run();
            }
          }} />
        <div className={style({display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap'})}>
          <Button variant="accent" isPending={busy} onPress={run}>Run</Button>
          <span className={style({font: 'ui-xs', color: 'neutral-subdued'})}>Cmd or Ctrl + Enter · read-only · 1000 rows · 5 seconds</span>
          <span className={style({flexGrow: 1})} />
          {EXAMPLES.slice(1).map((x, i) => <ActionButton key={i} size="S" isQuiet onPress={() => setQuery(x)}><Text>{`Example ${i + 2}`}</Text></ActionButton>)}
          {res && res.rows.length > 0 && (
            <ActionButton size="S" onPress={() => downloadText(csv(res!), 'fusion-query.csv', 'text/csv')}><Text>CSV</Text></ActionButton>
          )}
        </div>
        {err && <p className={style({font: 'body-sm', color: 'negative', margin: 0})}>{err}</p>}
        {res && (
          <>
            <span className={style({font: 'ui-xs', color: 'neutral-subdued'})}>
              {`${res.rows.length}${res.truncated ? '+ (the first 1000)' : ''} row${res.rows.length === 1 ? '' : 's'} · ${res.ms} ms`}
            </span>
            <div className={style({overflow: 'auto', maxHeight: 480})}>
              <table className={style({borderCollapse: 'collapse', font: 'code-xs'})}>
                <thead>
                  <tr>{res.columns.map(c => <th key={c} className={th}>{c}</th>)}</tr>
                </thead>
                <tbody>
                  {res.rows.map((row, i) => (
                    <tr key={i}>{row.map((v, j) => <td key={j} className={td}>{v == null ? <i>null</i> : String(v)}</td>)}</tr>
                  ))}
                </tbody>
              </table>
            </div>
          </>
        )}
      </div>
    </div>
  );
}

const tableName = style({font: 'ui-sm', textAlign: 'start', backgroundColor: 'transparent', borderWidth: 0, padding: 2, cursor: 'pointer', color: 'neutral'});
const colName = style({font: 'code-xs', backgroundColor: 'gray-100', borderWidth: 0, borderRadius: 'sm', paddingX: 4, cursor: 'pointer', color: 'neutral'});
const th = style({textAlign: 'start', paddingX: 8, paddingY: 4, borderBottomWidth: 1, borderStyle: 'solid', borderColor: 'gray-300', whiteSpace: 'nowrap', position: 'sticky', top: 0, backgroundColor: 'layer-1'});
const td = style({paddingX: 8, paddingY: 2, borderBottomWidth: 1, borderStyle: 'solid', borderColor: 'gray-200', maxWidth: 420, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap'});
