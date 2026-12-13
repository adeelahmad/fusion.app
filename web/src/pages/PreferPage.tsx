// Better answer? (ADR-084): pick a topic from your graph, let several models write questions grounded in what your
// archive says about it and answer them, then pick the best and the worst answer, hot-or-not style. Each pick makes
// an SFT row (the question and the best answer) and a DPO row (the best and the worst) at once. Edit the best
// before it counts; say what's wrong with the worst to send it back to be written again. You judge blind: who wrote
// each answer shows after you pick.
import {useCallback, useEffect, useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Checkbox} from '@react-spectrum/s2/Checkbox';
import {CheckboxGroup} from '@react-spectrum/s2/CheckboxGroup';
import {NumberField} from '@react-spectrum/s2/NumberField';
import {SearchField} from '@react-spectrum/s2/SearchField';
import {Text} from '@react-spectrum/s2/Text';
import {TextArea} from '@react-spectrum/s2/TextArea';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {ProgressBar} from '@react-spectrum/s2/ProgressBar';
import ThumbUp from '@react-spectrum/s2/icons/ThumbUp';
import ThumbDown from '@react-spectrum/s2/icons/ThumbDown';
import Undo from '@react-spectrum/s2/icons/Undo';
import Edit from '@react-spectrum/s2/icons/Edit';
import {get, post, qs, useApi} from '../api';
import {useEvents} from '../events';
import {plural} from '../format';
import {navigate} from '../router';
import {Empty, ErrorNote, Loading, Page, PageHeader, Section} from '../components/Page';
import '../datasets/datasets.css';

type Model = {id: string; label: string; provider: string; model: string; local: boolean; problem: string};
type Job = {id: number; what: string; state: 'running' | 'done' | 'failed'; done: number; total: number; error: string; result: any};
type Counts = {prompts: number; waiting: number; picked: number; skipped: number; answers: number; picks: number};
type Status = {counts: Counts; models: Model[]; jobs: Job[]; running: boolean; datasets: {sft: string; dpo: string}; defaults: {n: number; passages: number}};
type Topic = {ref: string; topic: string; kind: string; prompts: number; picked: number};
type Passage = {n: number; ref: string; resource: number | null; text: string};
type Answer = {id: number; text: string; model: string; how: string; parent: number | null; feedback: string | null};
type Prompt = {id: number; topic: {ref: string; text: string}; prompt: string; passages: Passage[]; cites: number[]; model: string; picks: number; best: number | null; answers: Answer[]};

const LETTERS = ['A', 'B', 'C', 'D', 'E', 'F'];

function openRef(ref: string): string | undefined {
  let m = /^m(\d+):(\d+)/.exec(ref);
  if (m) {
    return `/file/${m[1]}?line=${m[2]}`;
  }
  m = /^x(\d+)/.exec(ref);
  return m ? `/resource/x${m[1]}` : undefined;
}

function Generate({status, reload}: {status: Status; reload: () => void}) {
  let [q, setQ] = useState('');
  let [topics, setTopics] = useState<Topic[] | null>(null);
  let [topic, setTopic] = useState<Topic | null>(null);
  let usable = status.models.filter(m => !m.problem).map(m => m.id);
  let [writers, setWriters] = useState<string[]>(usable);
  let [answerers, setAnswerers] = useState<string[]>(usable);
  let [n, setN] = useState(status.defaults.n);
  let [busy, setBusy] = useState(false);

  useEffect(() => {
    let stop = new AbortController();
    let t = setTimeout(() => {
      get<{topics: Topic[]}>(`/api/prefer/topics${qs({q, limit: 40})}`, stop.signal)
        .then(r => setTopics(r.topics))
        .catch(() => null);
    }, 200);
    return () => {
      clearTimeout(t);
      stop.abort();
    };
  }, [q, status.counts.prompts]);

  let go = async (ref: string) => {
    setBusy(true);
    try {
      await post('/api/prefer/generate', {topic: ref, writers, answerers, n});
      ToastQueue.info('Writing questions and answers: they show up below as they come', {timeout: 6000});
      reload();
    } catch (e: any) {
      ToastQueue.negative(e.message, {timeout: 9000});
    } finally {
      setBusy(false);
    }
  };

  let typed = q.trim();
  let running = status.jobs.filter(j => j.state === 'running');
  return (
    <Section title="Make questions" label="Make" attn="medium"
      description="Pick a topic: each model reads what your archive says about it and writes questions it answers; then each model answers them from the same passages.">
      {!usable.length && (
        <p className="fu-muted">No model can be used yet: set one up in <a href="/settings" onClick={e => { e.preventDefault(); navigate('/settings'); }}>Settings › AI</a>, and add more in Settings › Ask › Models.</p>
      )}
      <div style={{display: 'flex', gap: 24, flexWrap: 'wrap', alignItems: 'flex-start'}}>
        <div style={{flex: '2 1 360px', minWidth: 0, display: 'flex', flexDirection: 'column', gap: 8}}>
          <SearchField label="Topic" autoFocus value={q} onChange={setQ} placeholder="A thing, a place, an event… or your own words"
            onSubmit={() => (topic ? go(topic.ref) : typed && go(`w:${typed}`))} />
          <div role="listbox" aria-label="Topics" style={{display: 'flex', flexWrap: 'wrap', gap: 6, maxHeight: 200, overflow: 'auto'}}>
            {(topics || []).map(t => (
              <ActionButton key={t.ref} size="S" isQuiet={topic?.ref !== t.ref} onPress={() => setTopic(t)} aria-selected={topic?.ref === t.ref}>
                <Text>{t.topic.length > 60 ? `${t.topic.slice(0, 60)}…` : t.topic}{t.prompts ? ` · ${t.picked}/${t.prompts}` : ''}</Text>
              </ActionButton>
            ))}
            {topics && !topics.length && <span className="fu-muted">No topic in your graph has those words: “Use my words” searches your archive for them.</span>}
          </div>
        </div>
        <div style={{flex: '1 1 260px', display: 'flex', flexDirection: 'column', gap: 8}}>
          <CheckboxGroup label="Models that write questions" value={writers} onChange={setWriters}>
            {status.models.map(m => <Checkbox key={m.id} value={m.id} isDisabled={!!m.problem}>{m.label}: {m.model || 'no model'}{m.local ? ' (on your network)' : ''}</Checkbox>)}
          </CheckboxGroup>
          <CheckboxGroup label="Models that answer" value={answerers} onChange={setAnswerers}>
            {status.models.map(m => <Checkbox key={m.id} value={m.id} isDisabled={!!m.problem}>{m.label}: {m.model || 'no model'}</Checkbox>)}
          </CheckboxGroup>
          <NumberField label="Questions per model" minValue={1} maxValue={20} value={n} onChange={setN} />
        </div>
      </div>
      <ButtonGroup>
        <Button variant="accent" isPending={busy} isDisabled={!topic || !writers.length || !answerers.length} onPress={() => topic && go(topic.ref)}>
          <Text>{topic ? `Write about “${topic.topic.split(/[:(]/)[0].trim()}”` : 'Pick a topic'}</Text>
        </Button>
        <Button variant="secondary" isDisabled={!typed || busy || !writers.length || !answerers.length} onPress={() => go(`w:${typed}`)}>
          <Text>Use my words</Text>
        </Button>
      </ButtonGroup>
      {answerers.length === 1 && <p className="fu-muted" style={{fontSize: 13}}>With one model answering, it answers each question twice, differently.</p>}
      {running.map(j => (
        <ProgressBar key={j.id} label={j.what} value={j.total ? (100 * j.done) / j.total : undefined} isIndeterminate={!j.total}
          valueLabel={j.total ? `${j.done} of ${j.total}` : 'Starting'} styles={undefined} />
      ))}
      {status.jobs.filter(j => j.state === 'failed').slice(0, 1).map(j => <ErrorNote key={j.id} error={j.error} />)}
    </Section>
  );
}

export default function PreferPage() {
  let status = useApi<Status>('/api/prefer');
  let [queue, setQueue] = useState<Prompt[]>([]);
  let [loading, setLoading] = useState(true);
  let [best, setBest] = useState<number | null>(null);
  let [worst, setWorst] = useState<number | null>(null);
  let [editing, setEditing] = useState<string | null>(null);
  let [feedback, setFeedback] = useState('');
  let [history, setHistory] = useState<{pick: number; prompt: Prompt}[]>([]);
  let [sending, setSending] = useState(false);

  let fill = useCallback(async () => {
    try {
      let r = await get<{prompts: Prompt[]}>('/api/prefer/next?limit=20');
      setQueue(r.prompts);
    } catch (e: any) {
      ToastQueue.negative(e.message);
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    fill();
  }, [fill]);

  useEvents(ev => {
    if (ev?.type === 'prefer') {
      status.reload();
      if (ev.what !== 'pick') {
        fill();
      }
    }
  });

  let p = queue[0];
  let n = p?.answers.length ?? 0;
  let reset = () => {
    setBest(null);
    setWorst(null);
    setEditing(null);
    setFeedback('');
  };
  useEffect(reset, [p?.id]);

  let worstOf = (b: number | null) => worst ?? (n === 2 && b !== null ? p!.answers.find(a => a.id !== b)?.id ?? null : null);
  let edited = editing !== null && best !== null && editing.trim() !== p?.answers.find(a => a.id === best)?.text.trim();
  let ready = best !== null && (worstOf(best) !== null || edited);

  let send = async (bestId = best) => {
    if (!p || bestId === null) {
      return;
    }
    let w = worstOf(bestId);
    if (w === null && !(editing !== null && editing.trim())) {
      ToastQueue.info('Pick the worst answer too (or edit the best one)');
      return;
    }
    setSending(true);
    let shown = p;
    try {
      let r = await post<any>(`/api/prefer/prompts/${p.id}/pick`, {
        chosen: bestId, rejected: w, edited: editing ?? undefined, feedback: feedback.trim() || undefined, via: 'page'
      });
      let who = (id: number | null) => shown.answers.find(a => a.id === id)?.model || '';
      ToastQueue.positive(
        `Best: ${r.edited ? `your edit of ${who(bestId)}` : who(bestId)}${w ? ` · worst: ${who(w)}` : ''}${r.job ? ' · sent back to be written again' : ''}`,
        {timeout: 6000}
      );
      setHistory(h => [...h.slice(-49), {pick: r.pick, prompt: shown}]);
      setQueue(q => q.slice(1));
      status.reload();
      if (queue.length <= 3) {
        fill();
      }
    } catch (e: any) {
      ToastQueue.negative(e.message, {timeout: 9000});
    } finally {
      setSending(false);
    }
  };

  let skip = async () => {
    if (!p) {
      return;
    }
    let id = p.id;
    setQueue(q => q.slice(1));
    post(`/api/prefer/prompts/${id}/skip`, {skipped: true}).then(status.reload).catch((e: any) => ToastQueue.negative(e.message));
  };

  let undo = async () => {
    let last = history[history.length - 1];
    if (!last) {
      return;
    }
    setHistory(h => h.slice(0, -1));
    try {
      await post(`/api/prefer/picks/${last.pick}/undo`);
      setQueue(q => [last.prompt, ...q.filter(x => x.id !== last.prompt.id)]);
      status.reload();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    }
  };

  // keys: 1–6 best, Shift+1–6 worst (with two: ← or → picks the best and sends), E edits the best, Enter sends,
  // Space skips, Z undoes
  useEffect(() => {
    let onKey = (e: KeyboardEvent) => {
      let t = e.target as HTMLElement | null;
      if (e.metaKey || e.ctrlKey || e.altKey || (t && (t.tagName === 'INPUT' || t.tagName === 'TEXTAREA' || t.isContentEditable)) || !p) {
        return;
      }
      let k = e.key.toLowerCase();
      let digit = /^Digit([1-6])$/.exec(e.code);
      let act: (() => void) | null = null;
      if (digit && Number(digit[1]) <= n) {
        let id = p.answers[Number(digit[1]) - 1].id;
        act = e.shiftKey ? () => setWorst(id) : () => setBest(id);
      } else if (n === 2 && (k === 'arrowleft' || k === 'arrowright') && editing === null && !feedback) {
        act = () => send(p.answers[k === 'arrowleft' ? 0 : 1].id);
      } else if (k === 'e' && best !== null) {
        act = () => setEditing(p.answers.find(a => a.id === best)?.text ?? '');
      } else if (k === 'enter' && ready) {
        act = () => send();
      } else if (k === ' ' || k === 'k') {
        act = skip;
      } else if (k === 'z' || k === 'backspace' || k === 'u') {
        act = undo;
      }
      if (act) {
        e.preventDefault();
        act();
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  });

  let c = status.data?.counts;
  let ds = status.data?.datasets;
  let w = best !== null ? worstOf(best) : worst;
  return (
    <Page width="wide">
      <PageHeader title="Better answer?"
        description="Questions about your own archive, answered by several models: pick the best and the worst. Each pick is a fine-tuning row (SFT) and a preference row (DPO) at once. You judge blind; who wrote each answer shows after." />
      <ErrorNote error={status.error} onRetry={status.reload} />
      <Section label="Pick" attn="high">
        {loading ? <Loading /> : !p ? (
          <Empty title="Nothing to pick yet">{status.data?.running ? 'Models are writing questions and answers: they show up here as they come.' : 'Pick a topic below and let the models write questions and answers.'}</Empty>
        ) : (
          <div style={{display: 'flex', flexDirection: 'column', gap: 16}}>
            <div style={{textAlign: 'center'}}>
              <span className="fu-muted" style={{fontSize: 13}}>{p.topic.text.split(/[:(]/)[0].trim()}{p.picks ? ' · a rewrite against your best so far' : ''}</span>
              <h2 className="fu-h2" style={{margin: '4px 0 0'}}>{p.prompt}</h2>
            </div>
            <details>
              <summary className="fu-muted" style={{cursor: 'pointer'}}>What the answers may use ({plural(p.passages.length, 'passage')} from your archive)</summary>
              <ol style={{marginBlock: 8}}>
                {p.passages.map(x => (
                  <li key={x.n} value={x.n} style={{marginBottom: 8, whiteSpace: 'pre-wrap'}}>
                    {x.text}
                    {openRef(x.ref) && <> · <a href={openRef(x.ref)} onClick={e => { e.preventDefault(); navigate(openRef(x.ref)!); }}>open</a></>}
                  </li>
                ))}
              </ol>
            </details>
            <div style={{display: 'flex', gap: 16, flexWrap: 'wrap'}}>
              {p.answers.map((a, i) => {
                let isBest = best === a.id;
                let isWorst = w === a.id;
                return (
                  <div key={a.id} data-testid={`answer-${i + 1}`} style={{flex: '1 1 320px', minWidth: 0, display: 'flex', flexDirection: 'column', gap: 8, padding: 16, borderRadius: 16,
                    background: 'var(--fu-card, rgba(127,127,127,0.08))',
                    outline: isBest ? '3px solid var(--fu-positive, #2d9d78)' : isWorst ? '3px solid var(--fu-negative, #d7373f)' : 'none'}}>
                    <b>{LETTERS[i]}{isBest ? ' · best' : isWorst ? ' · worst' : ''}</b>
                    {isBest && editing !== null ? (
                      <TextArea aria-label="Your edit of the best answer" autoFocus value={editing} onChange={setEditing} styles={undefined} />
                    ) : (
                      <div style={{whiteSpace: 'pre-wrap', lineHeight: 1.5, maxHeight: 360, overflow: 'auto'}}>{a.text}</div>
                    )}
                    {isWorst && (
                      <TextField label="What's wrong with it? (optional: sends it back to be written again)" value={feedback} onChange={setFeedback}
                        onKeyDown={e => { if (e.key === 'Enter' && ready) { send(); } }} />
                    )}
                    <ButtonGroup>
                      <Button variant={isBest ? 'accent' : 'secondary'} size="M" onPress={() => { setBest(a.id); if (worst === a.id) { setWorst(null); } }} aria-keyshortcuts={String(i + 1)}>
                        <ThumbUp /><Text>Best ({i + 1})</Text>
                      </Button>
                      {n > 2 && (
                        <Button variant="secondary" size="M" fillStyle={isWorst ? 'fill' : 'outline'} onPress={() => { setWorst(a.id); if (best === a.id) { setBest(null); } }} aria-keyshortcuts={`Shift+${i + 1}`}>
                          <ThumbDown /><Text>Worst</Text>
                        </Button>
                      )}
                      {isBest && editing === null && (
                        <ActionButton isQuiet onPress={() => setEditing(a.text)} aria-keyshortcuts="E"><Edit /><Text>Edit (E)</Text></ActionButton>
                      )}
                    </ButtonGroup>
                  </div>
                );
              })}
            </div>
            <div style={{display: 'flex', gap: 12, justifyContent: 'center', alignItems: 'center', flexWrap: 'wrap'}}>
              <Button variant="accent" size="XL" isDisabled={!ready} isPending={sending} onPress={() => send()} aria-keyshortcuts="Enter">
                <Text>{edited ? 'Keep my edit (Enter)' : 'Send (Enter)'}</Text>
              </Button>
              <Button variant="secondary" size="L" fillStyle="outline" onPress={skip} aria-keyshortcuts="Space"><Text>Skip (Space)</Text></Button>
              <ActionButton isQuiet isDisabled={!history.length} onPress={undo} aria-keyshortcuts="Z Backspace"><Undo /><Text>Undo (Z)</Text></ActionButton>
            </div>
            <span className="fu-muted" style={{fontSize: 13, textAlign: 'center'}}>
              {n === 2 ? '← or → picks the best and sends · ' : '1–6 picks the best, Shift+1–6 the worst · '}
              {plural(queue.length, 'question')} ready
            </span>
          </div>
        )}
      </Section>
      {status.data && <Generate status={status.data} reload={status.reload} />}
      {c && ds && (
        <Section title="Your picks" label="Datasets" attn="low">
          <p className="fu-muted">
            {plural(c.picks, 'pick')} on {plural(c.picked, 'question')}, {c.waiting} waiting, {c.skipped} skipped.
            {' '}Rows go in <a href={`/datasets/${ds.sft}`} onClick={e => { e.preventDefault(); navigate(`/datasets/${ds.sft}`); }}>{ds.sft}</a> (question and best answer)
            {' '}and <a href={`/datasets/${ds.dpo}`} onClick={e => { e.preventDefault(); navigate(`/datasets/${ds.dpo}`); }}>{ds.dpo}</a> (best and worst).
            {' '}Freeze a version there, then fine-tune a chat model on it in Datasets › Fine-tune.
          </p>
        </Section>
      )}
      <Leaderboard />
    </Page>
  );
}

type Rank = {model: string; wins: number; losses: number; win_rate: number; elo: number};

// The arena: every blind pick is a match between the model that wrote the best answer and the one that wrote the
// worst. Ranked by Elo (from 1000, K 32), with wins, losses and win rate beside it.
function Leaderboard() {
  let board = useApi<{models: Rank[]; picks: number}>('/api/prefer/leaderboard');
  if (!board.data || board.data.models.length === 0) {
    return null;
  }
  return (
    <Section title="Leaderboard" label="Leaderboard" attn="low"
      description={`Models ranked by your ${plural(board.data.picks, 'blind pick')}. Each pick counts as a win for the best answer's model and a loss for the worst's.`}>
      <table className="fu-table">
        <thead><tr><th>#</th><th>Model</th><th>Elo</th><th>Wins</th><th>Losses</th><th>Win rate</th></tr></thead>
        <tbody>
          {board.data.models.map((r, i) => (
            <tr key={r.model}>
              <td>{i + 1}</td><td>{r.model}</td><td>{r.elo}</td><td>{r.wins}</td><td>{r.losses}</td>
              <td>{Math.round(r.win_rate * 100)}%</td>
            </tr>
          ))}
        </tbody>
      </table>
    </Section>
  );
}
