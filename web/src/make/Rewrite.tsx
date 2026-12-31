// Proofread or shorten a text you paste (POST /api/write, ADR-179): the words show as they are written, by a small
// model on this computer. Nothing is kept: copy what you want.
import {useEffect, useRef, useState} from 'react';
import {TextArea} from '@react-spectrum/s2/TextArea';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {Act} from '../place/parts';
import {Btn, Check, Pills} from '../ui/fusion';

export type Job = 'proofread' | 'short' | 'points';
export interface Piece {kind: 'same' | 'out' | 'in'; text: string}
export interface Model {name: string; from: string; local: boolean}
interface Said {type: string; text?: string; status?: string; message?: string; pieces?: Piece[]; model?: Model; language?: string | null; own?: string[]; marked?: string; swapped?: number; note?: string}

/** A POST answered as server-sent events, each given to `on` as it comes. */
export async function streamed(path: string, body: unknown, signal: AbortSignal, on: (v: Said) => void) {
  let r = await fetch(path, {method: 'POST', credentials: 'include', signal, headers: {'X-Fusion': '1', 'X-Pytts': '1', 'Content-Type': 'application/json', Accept: 'text/event-stream'}, body: JSON.stringify(body)});
  if (!r.ok || !r.body) {
    let e = await r.json().catch(() => null);
    throw new Error(e?.error || `It didn’t work (${r.status}). Try again.`);
  }
  let reader = r.body.pipeThrough(new TextDecoderStream()).getReader();
  let rest = '';
  for (;;) {
    let {value, done} = await reader.read();
    if (done) {
      return;
    }
    let events = (rest + value).split('\n\n');
    rest = events.pop()!;
    for (let e of events) {
      let data = e.split('\n').filter(l => l.startsWith('data:')).map(l => l.slice(5).trimStart()).join('\n');
      data && on(JSON.parse(data));
    }
  }
}

export function Rewrite() {
  let [job, setJob] = useState<Job>('proofread');
  let [text, setText] = useState('');
  let [own, setOwn] = useState(false);
  let [out, setOut] = useState<{text: string; pieces?: Piece[]; done?: boolean} | null>(null);
  let [by, setBy] = useState<{model: Model; language?: string | null} | null>(null);
  let [error, setError] = useState('');
  let [busy, setBusy] = useState(false);
  let stop = useRef<AbortController | null>(null);
  useEffect(() => () => stop.current?.abort(), []);

  async function go() {
    let end = stop.current = new AbortController();
    setBusy(true);
    setError('');
    setBy(null);
    setOut({text: ''});
    let ended = false;
    try {
      await streamed('/api/write', {job, text, ...(own ? {by: 'ai'} : {})}, end.signal, v => {
        if (v.type === 'model') {
          setBy({model: v.model!, language: v.language});
        } else if (v.type === 'text') {
          setOut(o => ({text: (o?.text || '') + v.text}));
        } else if (v.type === 'restart') {
          setOut({text: ''});
        } else if (v.type === 'end') {
          ended = true;
          if (v.status === 'done') {
            setOut({text: v.text || '', pieces: v.pieces, done: true});
          } else {
            setOut(null);
            setError(v.message || 'It stopped before it was done. Try again.');
          }
        }
      });
      if (!ended) {
        setError('It stopped before it was done. Try again.');
      }
    } catch (e: any) {
      if (!end.signal.aborted) {
        setOut(null);
        setError(e?.message || String(e));
      }
    } finally {
      if (stop.current === end) {
        setBusy(false);
      }
    }
  }
  let changed = out?.pieces?.filter(p => p.kind !== 'same').length;
  let model = by && `${by.model.name}${by.model.local ? ', on this computer' : ', not on this computer'}`;
  return (
    <form className="fu-makeform" onSubmit={e => {
      e.preventDefault();
      if (text.trim() && !busy) {
        void go();
      }
    }}>
      <Pills label="What to do with it" value={job} onChange={j => setJob(j as Job)} options={[['proofread', 'Proofread'], ['short', 'Say it in a sentence or two'], ['points', 'Key points']]} />
      <TextArea label="The text" description="English is read by Google’s small models on this computer. Any other language goes to your AI model from Settings › AI." value={text} onChange={setText} />
      <Check checked={own} onChange={setOwn}>Use my AI model for English too</Check>
      <div className="fu-makerow">
        {busy ? <Btn primary onPress={() => stop.current?.abort()}>Stop</Btn> : <Btn primary type="submit" disabled={!text.trim()}>{job === 'proofread' ? 'Proofread it' : 'Shorten it'}</Btn>}
      </div>
      {error && <p className="fu-makenote" data-bad role="alert">{error}</p>}
      {out && (
        <section className="fu-rewrite" aria-label="What came out" aria-busy={busy}>
          <pre className="fu-maketext" tabIndex={0} aria-label="What came out">
            {out.pieces && changed ? out.pieces.map((p, i) => (p.kind === 'same' ? <span key={i}>{p.text}</span> : p.kind === 'in' ? <ins key={i}>{p.text}</ins> : <del key={i}>{p.text}</del>)) : out.text || (busy ? 'Reading it. The first time, the model downloads' : '')}
          </pre>
          <p className="fu-makenote" role="status">
            {out.done ? (job !== 'proofread' ? 'Done. A small model can get a detail wrong: check names and numbers.' : changed ? 'Done. What was put in is underlined, what was taken out is crossed out.' : 'Done. Nothing to put right.') : busy ? 'Writing' : 'Stopped'}
            {model && ` · ${model}`}
            {by?.language && ` · the text looks like ${by.language}`}
          </p>
          {out.text && !busy && (
            <div className="fu-makerow">
              <Act main icon="clipboard" onPress={() => navigator.clipboard.writeText(out!.text).then(() => ToastQueue.positive('Copied', {timeout: 2000}), e => ToastQueue.negative(e?.message || String(e)))}>Copy</Act>
              <Act onPress={() => {
                setText(out!.text);
                setOut(null);
              }}>Go on from this</Act>
            </div>
          )}
        </section>
      )}
    </form>
  );
}
