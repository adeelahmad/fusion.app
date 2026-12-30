// An answer drafted from what's in the library (ADR-221): each fact with the number of the file it comes from, shown
// here and left out of the letter. What no file says is marked to confirm, and the email won't go while one is left.
import {Fragment, useEffect, useId, useRef, useState} from 'react';
import {type Model, streamed} from '../make/Rewrite';

interface Source {n: number; ref: string; title: string; href: string; snippet: string}
interface Said {type: string; text?: string; status?: string; message?: string; model?: Model; sources?: Source[]; plain?: string; cited?: number[]; confirm?: string | null}

/** Text with its passages' numbers and what's left to confirm picked out. */
function Marked({text}: {text: string}) {
  return text.split(/(\[\d+\]|\[to confirm[^\]]*\])/i).map((p, i) => (/^\[\d+\]$/.test(p) ? <sup key={i}>{p.slice(1, -1)}</sup> : i % 2 ? <mark key={i}>{p}</mark> : <Fragment key={i}>{p}</Fragment>));
}

export function Drafted({draft, onUse, onClose}: {draft: number; onUse: (plain: string) => void; onClose: () => void}) {
  let [say, setSay] = useState('');
  let [text, setText] = useState('');
  let [end, setEnd] = useState<Said | null>(null);
  let [sources, setSources] = useState<Source[]>([]);
  let [by, setBy] = useState<Model | null>(null);
  let [busy, setBusy] = useState(false);
  let [error, setError] = useState('');
  let stop = useRef<AbortController | null>(null);
  let id = useId();
  useEffect(() => () => stop.current?.abort(), []);

  let go = async () => {
    stop.current?.abort();
    let mine = stop.current = new AbortController();
    setBusy(true);
    setError('');
    setText('');
    setEnd(null);
    setSources([]);
    let ended = false;
    try {
      await streamed(`/api/mail/drafts/${draft}/answer`, {say}, mine.signal, x => {
        let v = x as Said;
        if (v.type === 'model') {
          setBy(v.model || null);
        } else if (v.type === 'sources') {
          setSources(v.sources || []);
        } else if (v.type === 'restart') {
          setText('');
        } else if (v.type === 'text') {
          setText(t => t + v.text);
        } else if (v.type === 'end') {
          ended = true;
          if (v.status === 'done') {
            setText(v.text || '');
            setEnd(v);
          } else {
            setText('');
            setError(v.message || 'It stopped before it was done. Try again.');
          }
        }
      });
      if (!ended) {
        setError('It stopped before it was done. Try again.');
      }
    } catch (e: any) {
      if (!mine.signal.aborted) {
        setText('');
        setError(e?.message || String(e));
      }
    } finally {
      if (stop.current === mine) {
        setBusy(false);
      }
    }
  };
  let used = sources.filter(s => end?.cited?.includes(s.n));
  return (
    <section className="fu-maildrafting" aria-label="Draft an answer from your files" onKeyDown={e => {
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        onClose();
      }
    }}>
      <form onSubmit={e => { e.preventDefault(); e.stopPropagation(); go(); }}>
        <label htmlFor={`${id}-say`}>What should it say?</label>
        <button type="button" className="fu-link" onClick={onClose}>Close</button>
        <input id={`${id}-say`} value={say} autoFocus maxLength={2000} placeholder="A few words, or nothing to answer what they ask" onChange={e => setSay(e.target.value)} onKeyDown={e => e.key === 'Enter' && (e.metaKey || e.ctrlKey) && e.stopPropagation()} />
        {busy ? <button type="button" className="fu-btn fu-sm" onClick={() => { stop.current?.abort(); setBusy(false); setText(''); }}>Stop</button>
          : <button type="submit" className="fu-btn fu-sm fu-primary">{end ? 'Write another' : 'Draft it'}</button>}
      </form>
      {error && <p className="fu-mailwrong" role="alert">{error}</p>}
      {text && <div className="fu-maildrafted" tabIndex={0} role="group" aria-label="The draft" aria-busy={busy}><Marked text={text} /></div>}
      {used.length > 0 && (
        <ol className="fu-mailfrom" aria-label="Where it comes from">
          {used.map(s => <li key={s.n} value={s.n}><a href={s.href} target="_blank" rel="noreferrer" title={s.snippet}>{s.title}</a></li>)}
        </ol>
      )}
      <p className="fu-muted" role="status">
        {busy ? (text ? 'Writing.' : sources.length ? 'Reading what was found.' : 'Looking in your files. The first time, the model downloads.')
          : end ? `${end.confirm != null ? 'Fill in what’s marked before you send it.' : used.length ? 'The numbers don’t go in the email. Check the facts.' : 'Nothing here comes from your files. Check it before you send it.'}` : error ? '' : 'It’s written from your files, and nothing is sent.'}
        {by && (busy || end) ? ` ${by.name}${by.local ? ', on this computer.' : ', not on this computer.'}` : ''}
      </p>
      {end && <button type="button" className="fu-btn fu-sm fu-primary" onClick={() => onUse(end!.plain || '')}>Put it in the email</button>}
    </section>
  );
}
