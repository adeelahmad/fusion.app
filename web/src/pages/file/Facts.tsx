// The Facts and Questions tabs of a recording's or file's page (ADR-118): what its text states and the questions it
// answers, found by two small local models (a question writer, and a reader that checks each question), read the
// first time the tab opens. Each one can be changed, added or taken out; every change is a new version, and its
// history says what it was before, who changed it and when (GET/POST /api/facts…).
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Badge} from '@react-spectrum/s2/Badge';
import {Button} from '@react-spectrum/s2/Button';
import {Checkbox} from '@react-spectrum/s2/Checkbox';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {useEffect, useRef, useState} from 'react';
import {api, post, useApi} from '../../api';
import {clock, plural} from '../../format';
import {navigate} from '../../router';

export interface FactItem {
  id: number;
  kind: 'fact' | 'question';
  text: string;
  answer: string | null;
  passage: string;
  context: string;
  quote: string | null;
  at: number | null;
  fact: number | null;
  score: number | null;
  source: 'model' | 'owner';
  model: string;
  state: 'auto' | 'edited' | 'added' | 'removed';
  version: number;
  updated: number;
}

export interface FactsDoc {
  resource: string;
  recording: string | null;
  facts: FactItem[];
  questions: FactItem[];
  read: {model: string; facts: number; questions: number; passages: number; note: string; at: number} | null;
  found?: {facts: number; questions: number; passages: number; same: boolean; note: string};
}

interface Change {
  version: number;
  action: string;
  before: Record<string, unknown> | null;
  after: Record<string, unknown> | null;
  by: string;
  via: string;
  at: number;
}

const muted = style({font: 'body-sm', color: 'neutral-subdued', margin: 0});
const card = style({display: 'flex', flexDirection: 'column', gap: 8, padding: 12, borderRadius: 'lg', backgroundColor: 'layer-1'});
const plain = style({font: 'body', margin: 0});
const struck = style({font: 'body', margin: 0, textDecoration: 'line-through'});
const row = style({display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap'});
const timeButton = style({font: 'detail-sm', color: 'accent', backgroundColor: 'transparent', borderStyle: 'none', padding: 0, cursor: 'pointer'});

const STATE: Record<FactItem['state'], [string, 'neutral' | 'informative' | 'positive' | 'notice']> = {
  auto: ['Found', 'neutral'], edited: ['Changed by you', 'informative'], added: ['Added by you', 'positive'], removed: ['Taken out', 'notice']
};

function when(t: number) {
  return new Date(t * 1000).toLocaleString(undefined, {dateStyle: 'medium', timeStyle: 'short', hour12: false});
}

function said(c: Change) {
  let words = (o: Record<string, unknown> | null) => o ? Object.entries(o).filter(([k]) => k === 'text' || k === 'answer' || k === 'state')
    .map(([k, v]) => `${k}: ${String(v ?? '')}`).join(', ') : '';
  let what = {made: 'Found', edited: 'Changed', added: 'Added', removed: 'Taken out', restored: 'Put back', replaced: 'Read again'}[c.action] || c.action;
  let who = c.by === 'owner' ? 'by you' : c.by === 'flow' ? 'by a flow' : `by ${c.by}`;
  let b = words(c.before);
  return `v${c.version} · ${what} ${who}, ${when(c.at)}${b ? ` · was ${b}` : ''}`;
}

/** One fact or question: its words (and a question's answer), the words of the text it came from, where, and its
 * actions. */
function Item({item, kind, seekable, onSeek, onChanged}: {
  item: FactItem; kind: 'fact' | 'question'; seekable: boolean; onSeek?: (t: number) => void; onChanged: () => void
}) {
  let [editing, setEditing] = useState(false);
  let [text, setText] = useState(item.text);
  let [answer, setAnswer] = useState(item.answer || '');
  let [history, setHistory] = useState<Change[] | null>(null);
  let [busy, setBusy] = useState(false);
  let [label, tone] = STATE[item.state];
  let act = async (f: () => Promise<unknown>, done?: string) => {
    setBusy(true);
    try {
      await f();
      if (done) {
        ToastQueue.positive(done, {timeout: 3000});
      }
      setHistory(null);
      onChanged();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    } finally {
      setBusy(false);
    }
  };
  let save = () => act(async () => {
    await api(`/api/facts/items/${item.id}`, {method: 'PATCH', body: kind === 'question' ? {text, answer} : {text}});
    setEditing(false);
  }, 'Saved as a new version');
  let showHistory = async () => {
    if (history) {
      setHistory(null);
      return;
    }
    try {
      setHistory((await api<{history: Change[]}>(`/api/facts/items/${item.id}/history`)).history);
    } catch (e: any) {
      ToastQueue.negative(e.message);
    }
  };
  let removed = item.state === 'removed';
  return (
    <li className={card} aria-label={item.text}>
      {editing ? (
        <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
          <TextField label={kind === 'fact' ? 'Fact' : 'Question'} value={text} onChange={setText} autoFocus />
          {kind === 'question' && <TextField label="Answer" value={answer} onChange={setAnswer} />}
          <div className={row}>
            <Button size="S" variant="accent" isPending={busy} isDisabled={!text.trim()} onPress={save}>Save</Button>
            <Button size="S" variant="secondary" onPress={() => {
              setEditing(false);
              setText(item.text);
              setAnswer(item.answer || '');
            }}>Cancel</Button>
          </div>
        </div>
      ) : (
        <>
          <p className={removed ? struck : plain}>{item.text}</p>
          {kind === 'question' && item.answer && <p className={style({font: 'body-sm', margin: 0})}>Answer: <strong>{item.answer}</strong></p>}
          {item.source === 'model' && item.context && (
            <p className={muted}>From: “{excerpt(item)}”</p>
          )}
        </>
      )}
      <div className={row}>
        <Badge variant={tone} size="S">{label}</Badge>
        {item.version > 1 && <span className={muted}>v{item.version}</span>}
        {kind === 'question' && item.score != null && item.source === 'model' && (
          <span className={muted} title="How sure the reader was that the text answers it">{`${Math.round(item.score * 100)}% sure`}</span>
        )}
        {seekable && item.at != null && onSeek && (
          <button type="button" className={timeButton} onClick={() => onSeek(item.at!)} aria-label={`Play from ${clock(item.at)}`}>{clock(item.at)}</button>
        )}
        {!seekable && item.at != null && <span className={muted}>{`Page ${item.at}`}</span>}
        <span className={style({flexGrow: 1})} />
        {!editing && !removed && <ActionButton size="S" isQuiet onPress={() => setEditing(true)}>Change</ActionButton>}
        {removed
          ? <ActionButton size="S" isQuiet isPending={busy} onPress={() => act(() => post(`/api/facts/items/${item.id}/restore`), 'Put back')}>Put back</ActionButton>
          : <ActionButton size="S" isQuiet isPending={busy} onPress={() => act(() => api(`/api/facts/items/${item.id}`, {method: 'DELETE'}), 'Taken out')}>Take out</ActionButton>}
        <ActionButton size="S" isQuiet onPress={showHistory} aria-expanded={!!history}>History</ActionButton>
        {kind === 'question' && !removed && (
          <ActionButton size="S" isQuiet onPress={() => act(async () => {
            try {
              await post('/api/facts/ranks', {questions: [item.id]});
            } catch (e: any) {
              // already put up: go and rank it anyway
              if (!/nothing new/.test(String(e.message))) {
                throw e;
              }
            }
            navigate('/rank');
          })}>Rank passages</ActionButton>
        )}
      </div>
      {history && (
        <ol className={style({margin: 0, paddingStart: 20, display: 'flex', flexDirection: 'column', gap: 4})} aria-label="Changes">
          {history.map((c, k) => <li key={k} className={muted}>{said(c)}</li>)}
        </ol>
      )}
    </li>
  );
}

/** The words around a fact or answer in the text it came from. */
function excerpt(item: FactItem) {
  let c = item.context;
  if (item.kind === 'fact') {
    return item.quote || item.text;
  }
  // the context is bytes-indexed on the server; find the answer's words instead
  let k = item.answer ? c.indexOf(item.answer) : -1;
  if (k < 0) {
    return c.length > 160 ? c.slice(0, 157) + '…' : c;
  }
  let from = Math.max(0, c.lastIndexOf('\n', k) + 1, k - 80);
  let to = Math.min(c.length, k + (item.answer?.length || 0) + 80);
  return (from > 0 ? '…' : '') + c.slice(from, to).trim() + (to < c.length ? '…' : '');
}

/** A resource's facts or its questions: `target` is `m<recording>` or `x<file>`. Read the first time it opens. */
export function FactsPanel({target, kind, tick = 0, onSeek}: {
  target: string; kind: 'facts' | 'questions'; tick?: number; onSeek?: (t: number) => void
}) {
  let [removed, setRemoved] = useState(false);
  let doc = useApi<FactsDoc>(`/api/facts/${target}?removed=${removed ? 1 : 0}&v=${tick}`);
  let [reading, setReading] = useState(false);
  let [text, setText] = useState('');
  let [answer, setAnswer] = useState('');
  let asked = useRef('');
  let one: 'fact' | 'question' = kind === 'facts' ? 'fact' : 'question';

  let read = async (force: boolean) => {
    setReading(true);
    try {
      let d = await post<FactsDoc>(`/api/facts/${target}/find`, {force});
      if (force && d.found) {
        ToastQueue.positive(d.found.note || `Found ${plural(d.found.facts, 'fact')} and ${plural(d.found.questions, 'question')}`, {timeout: 5000});
      }
      doc.reload();
    } catch (e: any) {
      ToastQueue.negative(e.message, {timeout: 8000});
    } finally {
      setReading(false);
    }
  };
  // the first time a resource's tab opens: read it
  useEffect(() => {
    if (doc.data && !doc.data.read && asked.current !== target) {
      asked.current = target;
      read(false);
    }
  }, [doc.data, target]); // eslint-disable-line react-hooks/exhaustive-deps

  let toDataset = async () => {
    try {
      let r = await post<{added: number; dropped: number}>('/api/facts/dataset', {resources: [target], wait: true});
      ToastQueue.positive(`Grounded Q&A: ${plural(r.added, 'question')} added${r.dropped ? `, ${r.dropped} changed` : ''}`, {
        timeout: 8000, actionLabel: 'Open', shouldCloseOnAction: true, onAction: () => navigate('/datasets/grounded-qa')
      });
    } catch (e: any) {
      ToastQueue.negative(e.message);
    }
  };
  let add = async () => {
    try {
      await post(`/api/facts/${target}/items`, {kind: one, text, answer: kind === 'questions' ? answer || null : null});
      setText('');
      setAnswer('');
      ToastQueue.positive(`Your ${one} is added`, {timeout: 3000});
      doc.reload();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    }
  };

  if (doc.loading && !doc.data) {
    return <p className={muted}>Loading…</p>;
  }
  if (doc.error) {
    return <p className={muted}>{`The ${kind} couldn't be read: ${doc.error.message}`}</p>;
  }
  let d = doc.data!;
  let items = kind === 'facts' ? d.facts : d.questions;
  let note = d.read?.note;
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
      <div className={row}>
        <p className={muted} role="status">
          {reading ? 'Reading the text… The first time, the two models (about 570 MB) download first.'
            : !d.read ? 'Not read yet.'
            : items.length ? `${plural(items.length, one)}, found by local models and checked against the text.`
            : note || `No ${kind} found.`}
        </p>
        <span className={style({flexGrow: 1})} />
        <Button size="S" variant="secondary" isPending={reading} onPress={() => read(true)}>{d.read ? 'Read again' : 'Find them'}</Button>
        {kind === 'questions' && items.length > 0 && <Button size="S" variant="secondary" onPress={toDataset}>Add to Q&amp;A dataset</Button>}
      </div>
      <Checkbox size="S" isSelected={removed} onChange={setRemoved}>Show the ones taken out</Checkbox>
      {items.length > 0 && (
        <ul className={style({listStyleType: 'none', margin: 0, padding: 0, display: 'flex', flexDirection: 'column', gap: 8})} aria-label={kind}>
          {items.map(it => <Item key={`${it.id}:${it.version}`} item={it} kind={one} seekable={!!d.recording} onSeek={onSeek} onChanged={doc.reload} />)}
        </ul>
      )}
      <form className={style({display: 'flex', flexDirection: 'column', gap: 8})} onSubmit={e => {
        e.preventDefault();
        if (text.trim()) {
          add();
        }
      }}>
        <TextField label={`Add a ${one}`} value={text} onChange={setText} />
        {kind === 'questions' && <TextField label="Its answer" value={answer} onChange={setAnswer} />}
        <div><Button size="S" variant="secondary" type="submit" isDisabled={!text.trim()}>Add</Button></div>
      </form>
    </div>
  );
}
