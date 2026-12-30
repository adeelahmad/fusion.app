// The AI answer over the results (ADR-141): a few sentences written from the files found, each with the number of the
// file it comes from. It's written while the results are read, and leaving the page stops it.
import {useEffect, useRef, useState} from 'react';
import {ProgressCircle} from '@react-spectrum/s2/ProgressCircle';
import {qs} from '../api';
import {clock} from '../format';
import {go} from '../shell/Shell';
import {speakableText, speakReply, stopSpeaking, useSpeaking} from '../voice/voice';

interface Source {n: number; ref: string; type: string; title: string; href: string; t0?: number | null; page?: number | null; snippet?: string}
interface Model {name?: string; from?: string; local?: boolean}
interface End {status: string; message?: string; detail?: string; answer?: string; cited?: number[]; seconds?: number; warning?: string; cut?: boolean; model?: Model}

const at = (s: Source) => (s.t0 != null ? clock(s.t0) : s.page ? `page ${s.page}` : '');
const hrefOf = (s: Source) => s.href + qs({t: s.t0 != null ? Math.floor(s.t0) : undefined});

/** The answer's words, each [1] a link to its file. */
function Cited({text, sources}: {text: string; sources: Source[]}) {
  return (
    <>
      {text.split(/\n{2,}/).filter(p => p.trim()).map((para, i) => (
        <p key={i}>
          {para.split(/(\[\d+(?:\s*,\s*\d+)*\])/).map((bit, j) => {
            let m = /^\[([\d\s,]+)\]$/.exec(bit);
            if (!m) {
              return bit.replace(/\*\*/g, '');
            }
            return m[1].split(',').map(n => sources.find(s => s.n === Number(n))).filter((s): s is Source => !!s).map(s => (
              <a key={`${j}-${s.n}`} href={hrefOf(s)} className="fu-cite" aria-label={`Source ${s.n}: ${s.title}`} title={s.title} onClick={e => go(e, hrefOf(s))}>{s.n}</a>
            ));
          })}
        </p>
      ))}
    </>
  );
}

export function Answer({asked}: {asked: Record<string, string>}) {
  let [forced, setForced] = useState(0);
  let [text, setText] = useState('');
  let [sources, setSources] = useState<Source[]>([]);
  let [model, setModel] = useState<Model | null>(null);
  let [end, setEnd] = useState<End | null>(null);
  let [busy, setBusy] = useState('');
  let [hidden, setHidden] = useState(false);
  let speaking = useSpeaking();
  let url = `/api/search/answer${qs({...asked, ask: forced ? 1 : undefined})}`;
  let latest = useRef('');
  useEffect(() => {
    latest.current = url;
    setText('');
    setSources([]);
    setModel(null);
    setEnd(null);
    setBusy('');
    let es = new EventSource(url, {withCredentials: true});
    es.onmessage = m => {
      let v: any;
      try {
        v = JSON.parse(m.data);
      } catch {
        return;
      }
      if (v.type === 'reading') {
        setModel(v.model);
        setBusy('Reading your files…');
      } else if (v.type === 'sources') {
        setSources(v.sources || []);
        setBusy('Writing an answer…');
      } else if (v.type === 'text') {
        setText(t => t + v.text);
      } else if (v.type === 'restart') {
        setText('');
      } else if (v.type === 'wait') {
        setBusy('Waiting for the model…');
      } else if (v.type === 'end') {
        es.close();
        setBusy('');
        setEnd(v);
      }
    };
    es.onerror = () => {  // (it would ask the model again by itself)
      es.close();
      setBusy('');
      setEnd(e => e || {status: 'failed', message: 'The answer stopped part way. Try again.'});
    };
    return () => {
      es.close();
      stopSpeaking();
    };
  }, [url, forced]);

  if (hidden || (!busy && !end)) {
    return null;
  }
  if (end && end.status === 'not_a_question') {
    return <button type="button" className="fu-link fu-askthis" onClick={() => setForced(1)}>Answer this with AI</button>;
  }
  if (end && end.status === 'off') {
    return null;
  }
  let words = end?.answer || text;
  let m = end?.model || model;
  let cited = end?.cited?.length ? sources.filter(s => end!.cited!.includes(s.n)) : [];
  let shown = cited.length ? cited : words ? sources.slice(0, 3) : [];
  return (
    <section className="fu-answer" aria-label="AI answer" aria-busy={!end}>
      <div className="fu-answerhead">
        <b>AI answer</b>
        {m && <span>{m.local === false ? `by ${m.name}, online` : 'made on this computer'}</span>}
        <button type="button" className="fu-answerlink" onClick={() => setHidden(true)}>Hide</button>
      </div>
      {words ? <div className="fu-answertext"><Cited text={words} sources={sources} /></div>
        : end ? <p className="fu-answernote">{end.message || 'No answer could be written.'}</p>
        : <p className="fu-answernote fu-answerbusy" role="status"><ProgressCircle isIndeterminate size="S" aria-label={busy} />{busy}</p>}
      {end?.warning && <p className="fu-answernote">{end.warning}</p>}
      {end?.cut && <p className="fu-answernote">The answer was cut short. Ask a follow-up for the rest.</p>}
      {shown.length > 0 && (
        <ul className="fu-sources" aria-label="Where it comes from">
          {shown.map(s => (
            <li key={s.n}><a href={hrefOf(s)} onClick={e => go(e, hrefOf(s))} title={s.snippet}><b>{s.n}</b><span>{s.title}</span><i>{at(s)}</i></a></li>
          ))}
        </ul>
      )}
      {end && (
        <div className="fu-answeracts">
          <a className="fu-btn fu-on" href={`/chats${qs({q: asked.q})}`} onClick={e => go(e, `/chats${qs({q: asked.q})}`)}>Ask a follow-up</a>
          {words && <button type="button" className="fu-answerlink" onClick={() => (speaking ? stopSpeaking() : speakReply(speakableText(words.replace(/\[[\d,\s]+\]/g, ''))))}>{speaking ? 'Stop reading' : 'Read aloud'}</button>}
          {['failed', 'getting_ready', 'stopped'].includes(end.status) && <button type="button" className="fu-answerlink" onClick={() => setForced(n => n + 1)}>Try again</button>}
          {['no_model', 'failed'].includes(end.status) && <a className="fu-answerlink" href="/settings#search-answers" onClick={e => go(e, '/settings#search-answers')}>Pick a model</a>}
        </div>
      )}
    </section>
  );
}
