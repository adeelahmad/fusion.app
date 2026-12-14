// A dataset's examples (the Datasets page's first tab). Simple, the default: one search, To check / Kept / Thrown out /
// All, and each example as words with Keep, Throw out and Fix it. Advanced adds the numbers (kinds, splits, lengths,
// broken answers), filters by kind, split and what made them, a table with bulk keep, throw out and move, the raw
// text, and keys: ↑ ↓ to move, K keep, D throw out, E fix.
import {useEffect, useMemo, useRef, useState} from 'react';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {get, post, qs, useApi} from '../api';
import {plural} from '../format';
import {ErrorNote, Loading} from '../components/Page';
import {Btn, Pills} from '../ui/fusion';
import {RowInfo, SPLIT_WORDS, VersionInfo} from './model';
import {ExampleCard, Masked, madeWords} from './Example';
import {check, kindWords, readable, toolWords} from './readable';
import {download} from '../download';

const enc = encodeURIComponent;

export type Stats = {
  rows: number;
  states: Record<string, number>;
  kinds: {kind: string; rows: number}[];
  splits: Record<string, number>;
  made: Record<string, number>;
  words: {input: number; output: number};
  bad_json: number;
};

const MADE_WORDS: Record<string, string> = {flow: 'A workflow', build: 'Make more', hand: 'You, by hand', import: 'A file'};

/** Decide rows: keep or throw out, by digest, in batches the route takes. */
export async function decideRows(slug: string, version: number, digests: string[], keep: boolean): Promise<number> {
  let n = 0;
  for (let i = 0; i < digests.length; i += 400) {
    let r = await post<{changed: number}>(`/api/datasets/${enc(slug)}/review`, {
      version, decisions: digests.slice(i, i + 400).map(row => ({row, keep}))
    });
    n += r.changed || 0;
  }
  return n;
}

export default function Examples({slug, v, advanced, onChanged}: {slug: string; v: VersionInfo; advanced: boolean; onChanged: () => void}) {
  let draft = v.state !== 'frozen';
  let c = v.counts;
  // what needs a look first; otherwise what's kept (thrown-out rows never lead the page)
  let [state, setState] = useState<string>(draft && c.review > 0 ? 'review' : c.kept > 0 ? 'kept' : 'all');
  let [q, setQ] = useState('');
  let [typed, setTyped] = useState('');
  let [kind, setKind] = useState('');
  let [split, setSplit] = useState('');
  let [made, setMade] = useState('');
  let [view, setView] = useState<'cards' | 'table'>('cards');
  let [after, setAfter] = useState(0);
  let [rows, setRows] = useState<RowInfo[]>([]);
  let [busy, setBusy] = useState(false);
  useEffect(() => {
    let t = setTimeout(() => setQ(typed.trim()), 250);
    return () => clearTimeout(t);
  }, [typed]);
  let filter = {
    state: state === 'all' ? null : state, q: q || null,
    kind: advanced ? kind || null : null, split: advanced ? split || null : null, made: advanced ? made || null : null
  };
  let key = JSON.stringify(filter);
  useEffect(() => {
    setAfter(0);
  }, [key, v.version]);
  let page = useApi<{rows: RowInfo[]; next: number | null; total: number}>(
    `/api/datasets/${enc(slug)}/versions/${v.version}/rows${qs({...filter, after, limit: 50})}`);
  useEffect(() => {
    if (page.data) {
      setRows(rs => (after ? [...rs, ...page.data!.rows] : page.data!.rows));
    }
  }, [page.data, after]);
  let stats = useApi<{stats: Stats}>(advanced ? `/api/datasets/${enc(slug)}/versions/${v.version}/stats` : null);
  let refresh = () => {
    setAfter(0);
    page.reload();
    stats.reload();
    onChanged();
  };
  let decide = async (r: RowInfo, keep: boolean) => {
    try {
      await decideRows(slug, v.version, [r.digest], keep);
      // (the row leaves a filtered list at once; the counts follow)
      setRows(rs => (state === 'all' ? rs.map(x => x.digest === r.digest ? {...x, state: keep ? 'kept' : 'dropped'} : x) : rs.filter(x => x.digest !== r.digest)));
      onChanged();
      stats.reload();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    }
  };
  let saved = (old: RowInfo, now: RowInfo) => {
    setRows(rs => rs.map(x => x.digest === old.digest ? now : x));
    stats.reload();
  };
  let keepAllWaiting = async () => {
    setBusy(true);
    try {
      let digests: string[] = [];
      let from = 0;
      for (;;) {
        let p = await get<{rows: RowInfo[]; next: number | null}>(
          `/api/datasets/${enc(slug)}/versions/${v.version}/rows${qs({state: 'review', q: q || null, after: from, limit: 500})}`);
        digests.push(...p.rows.map(r => r.digest));
        if (p.next == null) {
          break;
        }
        from = p.next;
      }
      let n = await decideRows(slug, v.version, digests, true);
      ToastQueue.positive(`Kept ${plural(n, 'example')}`, {timeout: 3000});
      refresh();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    } finally {
      setBusy(false);
    }
  };
  let total = page.data?.total ?? 0;
  let chips: [string, string][] = [
    ...(draft ? [['review', `To check (${c.review.toLocaleString()})`] as [string, string]] : []),
    ['kept', `Kept (${c.kept.toLocaleString()})`], ['dropped', `Thrown out (${c.dropped.toLocaleString()})`], ['all', 'All']
  ];
  let fileQuery = qs({...filter, after: null});
  return (
    <div className="fu-dslist">
      {advanced && <StatsTiles s={stats.data?.stats} />}
      <div className="fu-exbar">
        <input className="fu-input fu-exsearch" type="search" placeholder="Search the examples" aria-label="Search the examples" value={typed}
          onChange={e => setTyped(e.target.value)} />
        <Pills label="Which examples" small value={state} onChange={setState} options={chips} />
      </div>
      {advanced && (
        <div className="fu-exbar">
          <label className="fu-exsel"><span>Kind</span>
            <select className="fu-input" value={kind} onChange={e => setKind(e.target.value)}>
              <option value="">Every kind</option>
              {(stats.data?.stats.kinds || []).map(k => <option key={k.kind} value={k.kind}>{`${kindWords(k.kind)} (${k.rows})`}</option>)}
            </select>
          </label>
          <label className="fu-exsel"><span>Part</span>
            <select className="fu-input" value={split} onChange={e => setSplit(e.target.value)}>
              <option value="">Every part</option>
              {Object.entries(SPLIT_WORDS).map(([k, w]) => <option key={k} value={k}>{w}</option>)}
            </select>
          </label>
          <label className="fu-exsel"><span>Made by</span>
            <select className="fu-input" value={made} onChange={e => setMade(e.target.value)}>
              <option value="">Anything</option>
              {Object.entries(MADE_WORDS).map(([k, w]) => <option key={k} value={k}>{w}</option>)}
            </select>
          </label>
          <span style={{flex: 1}} />
          <Pills label="Show as" small value={view} onChange={x => setView(x as 'cards' | 'table')} options={[['cards', 'Cards'], ['table', 'Table']]} />
          <Btn small onPress={async () => {
            try {
              let text = await fetch(`/api/datasets/${enc(slug)}/versions/${v.version}/jsonl${fileQuery}`, {credentials: 'same-origin'}).then(r => r.text());
              await navigator.clipboard.writeText(text);
              ToastQueue.positive(`Copied ${plural(text.split('\n').filter(Boolean).length, 'line')} of JSON Lines`, {timeout: 3000});
            } catch (e: any) {
              ToastQueue.negative(`Not copied: ${e.message}`);
            }
          }}>Copy JSONL</Btn>
          <Btn small onPress={() => download(`/api/datasets/${enc(slug)}/versions/${v.version}/jsonl${fileQuery}`, `${slug}-v${v.version}${draft ? '-draft' : ''}.jsonl`)}>
            Download JSONL
          </Btn>
        </div>
      )}
      {draft && state === 'review' && c.review > 0 && (
        <div className="fu-waitnote" role="note">
          <span>Read each one. Keep it if it’s right, throw it out if not. Fixing a small mistake is fine too.</span>
          <Btn small disabled={busy} onPress={keepAllWaiting}>{q ? `Keep all ${total.toLocaleString()} found` : `Keep all ${c.review.toLocaleString()}`}</Btn>
        </div>
      )}
      {!draft && <div className="fu-muted">This version is finished, so its examples don’t change. Start a new version under Finish and use to change them.</div>}
      <ErrorNote error={page.error} onRetry={page.reload} />
      {page.loading && !rows.length && <Loading />}
      {!page.loading && !rows.length && (
        <div className="fu-muted">{q ? `Nothing matches “${q}”.` : state === 'review' ? 'Nothing is waiting for you.' : 'No examples here yet: Make more adds some.'}</div>
      )}
      {(view === 'cards' || !advanced) && rows.map(r => (
        <ExampleCard key={r.digest} slug={slug} r={r} draft={draft} advanced={advanced} onDecide={decide} onSaved={saved} />
      ))}
      {advanced && view === 'table' && rows.length > 0 && (
        <ExampleTable slug={slug} v={v} rows={rows} draft={draft} onDecide={decide} onSaved={saved} onBulk={refresh} />
      )}
      {page.data?.next != null && (
        <Btn onPress={() => setAfter(page.data!.next!)}>{`Show more (${(total - rows.length).toLocaleString()} left)`}</Btn>
      )}
    </div>
  );
}

function StatsTiles({s}: {s: Stats | undefined}) {
  if (!s) {
    return null;
  }
  let palette = ['var(--fu-accent)', 'var(--fu-music)', 'var(--fu-notice)', 'var(--fu-positive)', 'var(--fu-ink-3)'];
  let top = s.kinds.slice(0, 4);
  let rest = s.kinds.slice(4).reduce((a, k) => a + k.rows, 0);
  let parts = [...top.map(k => ({label: kindWords(k.kind), n: k.rows})), ...(rest ? [{label: 'other', n: rest}] : [])];
  return (
    <div className="fu-dskpis">
      <div className="fu-kpi"><span className="fu-kpilabel">Examples</span><span className="fu-kpinum">{s.rows.toLocaleString()}</span>
        <span className="fu-kpidetail">{`${(s.states.kept || 0).toLocaleString()} kept · ${(s.states.review || 0).toLocaleString()} to check · ${(s.states.dropped || 0).toLocaleString()} thrown out`}</span></div>
      <div className="fu-kpi"><span className="fu-kpilabel">Kinds</span>
        <div className="fu-exkinds" aria-hidden>{parts.map((p, i) => <span key={p.label} style={{flexGrow: p.n, background: palette[i]}} />)}</div>
        <span className="fu-kpidetail">{parts.map(p => `${p.label} ${p.n}`).join(' · ') || 'none yet'}</span></div>
      <div className="fu-kpi"><span className="fu-kpilabel">Parts (kept)</span>
        <span className="fu-kpidetail" style={{fontSize: '1rem', color: 'var(--fu-ink)'}}>{Object.entries(s.splits).map(([k, n]) => `${SPLIT_WORDS[k] || k} ${n}`).join(' · ') || 'none yet'}</span>
        <span className="fu-kpidetail">Train is practice; validation and test check it</span></div>
      <div className="fu-kpi"><span className="fu-kpilabel">Length (middle)</span>
        <span className="fu-kpidetail" style={{fontSize: '1rem', color: 'var(--fu-ink)'}}>{`Asks ${s.words.input} words · Answers ${s.words.output}`}</span>
        <span className="fu-kpidetail" style={s.bad_json ? {color: 'var(--fu-notice)'} : undefined}>{s.bad_json ? `${plural(s.bad_json, 'answer')} cut off or broken` : 'No broken answers'}</span></div>
    </div>
  );
}

function short(r: RowInfo): string {
  let rd = readable(r.output);
  if (rd.kind === 'calls') {
    return rd.calls.map(c => [c.title, ...c.fields.map(f => `${f.label} ${f.value}`)].join(' · ')).join(' → ');
  }
  if (rd.kind === 'steps') {
    return rd.steps.map(s => s.title).join(' → ');
  }
  if (rd.kind === 'ask') {
    return `${rd.title}${rd.detail ? ` · ${rd.detail}` : ''}`;
  }
  if (rd.kind === 'fields') {
    return rd.fields.map(f => `${f.label} ${f.value}`).join(' · ');
  }
  if (rd.kind === 'broken') {
    return 'Broken answer';
  }
  return rd.text;
}

function ExampleTable({slug, v, rows, draft, onDecide, onSaved, onBulk}: {
  slug: string; v: VersionInfo; rows: RowInfo[]; draft: boolean;
  onDecide: (r: RowInfo, keep: boolean) => void; onSaved: (old: RowInfo, now: RowInfo) => void; onBulk: () => void;
}) {
  let [sel, setSel] = useState<Set<string>>(new Set());
  let [at, setAt] = useState(0);
  let box = useRef<HTMLDivElement>(null);
  let cur = rows[Math.min(at, rows.length - 1)];
  let all = sel.size === rows.length && rows.length > 0;
  let picked = useMemo(() => rows.filter(r => sel.has(r.digest)).map(r => r.digest), [rows, sel]);
  let bulk = async (keep: boolean) => {
    try {
      let n = await decideRows(slug, v.version, picked, keep);
      ToastQueue.positive(`${keep ? 'Kept' : 'Threw out'} ${plural(n, 'example')}`, {timeout: 3000});
      setSel(new Set());
      onBulk();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    }
  };
  let move = async (split: string) => {
    try {
      let r = await post<{moved: number}>(`/api/datasets/${enc(slug)}/split`, {rows: picked, split});
      ToastQueue.positive(`Moved ${plural(r.moved, 'example')} to ${SPLIT_WORDS[split]}`, {timeout: 3000});
      setSel(new Set());
      onBulk();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    }
  };
  return (
    <div className="fu-extable">
      <div className="fu-card" style={{overflowX: 'auto'}} ref={box} tabIndex={0} aria-label="Examples, ↑ ↓ to move, K keep, D throw out"
        onKeyDown={e => {
          if (e.target instanceof HTMLInputElement || e.target instanceof HTMLTextAreaElement || e.target instanceof HTMLSelectElement) {
            return;
          }
          if (e.key === 'ArrowDown' || e.key === 'j') {
            e.preventDefault();
            setAt(a => Math.min(a + 1, rows.length - 1));
          } else if (e.key === 'ArrowUp') {
            e.preventDefault();
            setAt(a => Math.max(a - 1, 0));
          } else if (draft && cur && (e.key === 'k' || e.key === 'K')) {
            onDecide(cur, true);
          } else if (draft && cur && (e.key === 'd' || e.key === 'D')) {
            onDecide(cur, false);
          }
        }}>
        {draft && sel.size > 0 && (
          <div className="fu-exbar" style={{padding: '8px 12px'}}>
            <b>{`${sel.size} picked`}</b>
            <Btn small onPress={() => bulk(true)}>Keep</Btn>
            <Btn small onPress={() => bulk(false)}>Throw out</Btn>
            <label className="fu-exsel"><span className="fu-sr">Move to</span>
              <select className="fu-input" value="" onChange={e => e.target.value && move(e.target.value)}>
                <option value="">Move to…</option>
                {Object.entries(SPLIT_WORDS).map(([k, w]) => <option key={k} value={k}>{w}</option>)}
              </select>
            </label>
          </div>
        )}
        <table className="fu-items" aria-label="Examples">
          <colgroup><col style={{width: 40}} /><col /><col /><col style={{width: 96}} /></colgroup>
          <thead><tr>
            <th>{draft && <input type="checkbox" aria-label="Pick all shown" checked={all} onChange={() => setSel(all ? new Set() : new Set(rows.map(r => r.digest)))} />}</th>
            <th>Someone asks</th><th>Answer</th><th>State</th>
          </tr></thead>
          <tbody>
            {rows.map((r, i) => {
              let ok = check(readable(r.output));
              return (
                <tr key={r.digest} aria-selected={i === at} onClick={() => setAt(i)} style={{cursor: 'pointer'}} tabIndex={0}
                  onKeyDown={e => { if (e.target === e.currentTarget && (e.key === 'Enter' || e.key === ' ')) { e.preventDefault(); setAt(i); } }}>
                  <td onClick={e => e.stopPropagation()}>{draft && <input type="checkbox" aria-label={`Pick example ${i + 1}`} checked={sel.has(r.digest)} onChange={() => setSel(s => {
                    let n = new Set(s);
                    n.has(r.digest) ? n.delete(r.digest) : n.add(r.digest);
                    return n;
                  })} />}</td>
                  <td className="fu-exone"><Masked text={r.input} /></td>
                  <td className="fu-exone" style={ok && !ok.ok ? {color: 'var(--fu-notice)'} : undefined}>{short(r)}</td>
                  <td>{({review: 'To check', kept: 'Kept', dropped: 'Thrown out'} as Record<string, string>)[r.state] || r.state}</td>
                </tr>
              );
            })}
          </tbody>
        </table>
      </div>
      {cur && (
        <aside aria-label="The example" className="fu-exside">
          <div className="fu-muted" style={{marginBottom: 6}}>{`Example ${at + 1} of ${rows.length} shown · ${madeWords(cur)}`}</div>
          <ExampleCard key={cur.digest} slug={slug} r={cur} draft={draft} advanced onDecide={onDecide} onSaved={onSaved} />
          <div className="fu-muted" style={{fontSize: '.8125rem', marginTop: 6}}>Keys in the table: ↑ ↓ move · K keep · D throw out</div>
        </aside>
      )}
    </div>
  );
}

export {toolWords};
