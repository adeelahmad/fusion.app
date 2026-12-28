// Examples from a table: a spreadsheet, CSV or JSON file in the library, a column picked for what someone asks and one
// for the answer (or a sentence with {Column} in it), three examples shown as they'd be, then added.
import {FormEvent, useId, useState} from 'react';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {get, post, qs} from '../api';
import {ErrorNote} from '../components/Page';
import {plural} from '../format';
import {Btn} from '../ui/fusion';
import type {Card, Found} from '../search/model';

const enc = encodeURIComponent;
const TYPES = ['xlsx', 'xls', 'ods', 'csv', 'tsv', 'json', 'jsonl'];

interface Sheet {name: string | null; columns: string[]; rows: number; cut: boolean; first: Record<string, unknown>[]}

/** The words an example gets from a row (the server fills them the same way). */
export function fill(text: string, row: Record<string, unknown>, columns: string[]) {
  let out = text;
  for (let c of [...columns].sort((a, b) => b.length - a.length)) {
    let v = row[c];
    out = out.split(`{${c}}`).join(v === null || v === undefined ? '' : typeof v === 'string' ? v.trim() : JSON.stringify(v));
  }
  return out.trim();
}

export default function FromTable({slug, onChanged}: {slug: string; onChanged: () => void}) {
  let id = useId();
  let [q, setQ] = useState('');
  let [found, setFound] = useState<Card[] | null>(null);
  let [file, setFile] = useState<Card | null>(null);
  let [sheets, setSheets] = useState<Sheet[]>([]);
  let [at, setAt] = useState(0);
  let [ask, setAsk] = useState('');
  let [reply, setReply] = useState('');
  let [error, setError] = useState('');
  let [busy, setBusy] = useState(false);
  let sheet = sheets[at];

  let look = async (e: FormEvent) => {
    e.preventDefault();
    setBusy(true);
    setError('');
    try {
      let lists = await Promise.all(TYPES.map(filetype => get<Found>(`/api/search/all${qs({q: q.trim(), filetype, per: 10, sort: q.trim() ? undefined : 'newest'})}`)));
      setFound(lists.flatMap(l => l.results).slice(0, 20));
      setFile(null);
    } catch (e: any) {
      setError(e.message);
    } finally {
      setBusy(false);
    }
  };
  let pickSheet = (s: Sheet | undefined) => {
    setAsk(s?.columns[0] ? `{${s.columns[0]}}` : '');
    setReply(s?.columns[1] ? `{${s.columns[1]}}` : '');
  };
  let open = async (c: Card) => {
    setBusy(true);
    setError('');
    try {
      let r = await get<{sheets: Sheet[]}>(`/api/resources/${enc(c.ref)}/table?rows=3`);
      let s = r.sheets.filter(x => x.rows);
      if (!s.length) {
        throw new Error('This file has no rows in it.');
      }
      setFile(c);
      setSheets(s);
      setAt(0);
      pickSheet(s[0]);
    } catch (e: any) {
      setError(e.message);
    } finally {
      setBusy(false);
    }
  };
  let add = async () => {
    setBusy(true);
    setError('');
    try {
      let r = await post<{added: number; already: number; empty: number}>(`/api/datasets/${enc(slug)}/table`,
        {resource: file!.ref, sheet: sheet.name || undefined, input: ask, output: reply});
      let rest = [r.already && `${r.already} were there already`, r.empty && `${plural(r.empty, 'row')} had nothing in one of them`].filter(Boolean).join(', ');
      ToastQueue.positive(`${r.added ? `Added ${plural(r.added, 'example')}` : 'Nothing new to add'}${rest ? ` (${rest})` : ''}`, {timeout: 5000});
      setFile(null);
      setFound(null);
      onChanged();
    } catch (e: any) {
      setError(e.message);
    } finally {
      setBusy(false);
    }
  };
  let column = (label: string, value: string, set: (v: string) => void, key: string) => (
    <div className="fu-tablefield">
      <label htmlFor={`${id}-${key}`}>{label}</label>
      <input id={`${id}-${key}`} className="fu-input" value={value} onChange={e => set(e.target.value)} />
      <div role="group" aria-label={`Columns for “${label}”`}>
        {sheet.columns.slice(0, 24).map(c => (
          <button key={c} type="button" className="fu-pick" aria-pressed={value.includes(`{${c}}`)}
            onClick={() => set(value.includes(`{${c}}`) ? value.split(`{${c}}`).join('').trim() : `${value} {${c}}`.trim())}>{c}</button>
        ))}
      </div>
    </div>
  );
  let shown = sheet?.first.map(r => ({ask: fill(ask, r, sheet.columns), reply: fill(reply, r, sheet.columns)})) || [];
  return (
    <section className="fu-section" data-attn="medium" aria-labelledby={`${id}-h`}>
      <div className="fu-sechead"><div>
        <h2 className="fu-h2" id={`${id}-h`}>From a table</h2>
        <span className="fu-secdesc">A spreadsheet, CSV or JSON file in your library: pick the columns, and each row becomes an example.</span>
      </div></div>
      <form className="fu-exbar" onSubmit={look}>
        <input className="fu-input fu-exsearch" aria-label="Find a table" value={q} onChange={e => setQ(e.target.value)} placeholder="Its name, or words in it" />
        <Btn type="submit" disabled={busy}>{q.trim() ? 'Find' : 'Show the newest'}</Btn>
      </form>
      {error && <ErrorNote error={error} />}
      {found && !file && (found.length ? (
        <ul className="fu-tablelist">
          {found.map(c => <li key={c.ref}><button type="button" disabled={busy} onClick={() => open(c)}><b>{c.title || c.name}</b><span className="fu-muted">{c.name}</span></button></li>)}
        </ul>
      ) : <span className="fu-muted">{q.trim() ? `No tables about “${q.trim()}”. Try other words.` : 'There are no spreadsheets, CSV or JSON files in your library yet.'}</span>)}
      {file && sheet && (
        <>
          <div className="fu-exbar">
            <b>{file.title || file.name}</b>
            {sheets.length > 1 && (
              <label className="fu-exsel"><span>Sheet</span>
                <select className="fu-input" value={at} onChange={e => { let n = Number(e.target.value); setAt(n); pickSheet(sheets[n]); }}>
                  {sheets.map((s, i) => <option key={i} value={i}>{s.name || `Sheet ${i + 1}`}</option>)}
                </select></label>
            )}
            <span className="fu-muted">{`${plural(sheet.rows, 'row')}${sheet.cut ? ', the first of more' : ''}`}</span>
          </div>
          {column('Someone asks', ask, setAsk, 'ask')}
          {column('A good answer', reply, setReply, 'reply')}
          <ul className="fu-tablelook" aria-label="The first examples">
            {shown.map((s, i) => <li key={i}><b>{s.ask || 'Nothing here'}</b><span>{s.reply || 'Nothing here'}</span></li>)}
          </ul>
          <div className="fu-exbar">
            <Btn primary disabled={busy || !ask.trim() || !reply.trim()} onPress={add}>{`Add ${plural(sheet.rows, 'example')}`}</Btn>
            <Btn disabled={busy} onPress={() => setFile(null)}>Another file</Btn>
          </div>
        </>
      )}
    </section>
  );
}
