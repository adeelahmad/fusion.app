// Your AI's turn: the six it's surest of, each with why it thinks so. Tap any that are wrong; one press answers all six.
import {useEffect, useState} from 'react';
import type {Question, Settled} from '../found/model';
import {say, undo} from '../found/model';
import type {YourAi} from './model';
import {n, questions, settledIt} from './model';
import {Cell} from './Odd';
import {Key, Stage} from './Round';
import {beep, tada} from './sound';

export const SURE = 'n=6&ask=is,person,name,link&by=sure';

export function Turn({ai, onClose, onAnswered}: {ai: YourAi; onClose: () => void; onAnswered: () => void}) {
  let [all, setAll] = useState<Question[] | null>(null);
  let [wrong, setWrong] = useState<string[]>([]);
  let [busy, setBusy] = useState(false);
  let [done, setDone] = useState<Settled[] | null>(null);
  let [says, setSays] = useState('Nothing counts until you say so.');
  let name = ai.name || 'Your AI';
  useEffect(() => {
    questions(SURE).then(r => setAll(r.questions), e => {
      setAll([]);
      setSays(e.message);
    });
  }, []);
  let save = async () => {
    if (!all || busy) {
      return;
    }
    setBusy(true);
    let out: Settled[] = [];
    let missed = 0;
    // (one after another: each is an answer of its own, and Undo takes all of them back)
    for (let q of all) {
      try {
        out.push(await say(q, {answer: wrong.includes(q.id) ? 'no' : 'yes', find: ['is', 'person', 'name'].includes(q.ask) ? q.clip.find : undefined}));
      } catch {
        missed++;
      }
    }
    let k = out.reduce((a, s) => a + s.settled, 0);
    let f = out.reduce((a, s) => a + s.files, 0);
    setSays(missed ? `${missed} changed since I asked, so ${missed === 1 ? 'it wasn’t' : 'they weren’t'} answered.`
      : wrong.length ? `${n(all.length - wrong.length)} right, ${n(wrong.length)} wrong. Now I know.` : `All ${n(all.length)} right. ${settledIt(k, f)}`);
    setDone(out);
    tada();
    setBusy(false);
    onAnswered();
  };
  let back = async () => {
    setBusy(true);
    try {
      for (let s of [...(done || [])].reverse()) {
        await undo(s);
      }
      setDone(null);
      setSays('Taken back. Everything it changed is as it was.');
      beep(260, 0.15);
      onAnswered();
    } catch (e: any) {
      setSays(e.message);
    }
    setBusy(false);
  };
  let settled = (done || []).reduce((a, s) => a + s.settled, 0);
  return (
    <Stage label={`${name}’s turn`} colour="#1A1F4B" ink="#fff" ai={ai} says={says} onClose={onClose}>
      {!all ? <p role="status">Picking the surest…</p> : done ? (
        <>
          <h2>{n(settled)} {settled === 1 ? 'find' : 'finds'} settled</h2>
          <div className="gm-acts">
            <button type="button" data-k="Enter" onClick={onClose}>Done</button>
            <button type="button" className="gm-quiet" data-k="z" onClick={back} disabled={busy}>Undo<Key k="Z" /></button>
          </div>
        </>
      ) : !all.length ? (
        <>
          <h2>Nothing I’m sure of yet</h2>
          <div className="gm-acts"><button type="button" data-k="Enter" onClick={onClose}>Done</button></div>
        </>
      ) : (
        <>
          <h2>{name}’s turn</h2>
          <p className="gm-sub">{all.length === 1 ? 'The one' : `The ${n(all.length)}`} it’s surest of. Tap any that are wrong.</p>
          <div className="gm-grid gm-of3 gm-turn">
            {all.map((q, i) => (
              <div key={q.id}>
                <Cell clip={q.clip} i={i} out={wrong.includes(q.id)} label={`${q.guess}. ${q.why}`} onPick={() => setWrong(l => (l.includes(q.id) ? l.filter(x => x !== q.id) : [...l, q.id]))}>
                  <span className="gm-lab">{q.guess}</span>
                </Cell>
                <small aria-hidden="true">{q.why}</small>
              </div>
            ))}
          </div>
          <div className="gm-acts">
            <button type="button" data-k="Enter" onClick={save} disabled={busy}>{busy ? 'Keeping…' : wrong.length ? `${n(wrong.length)} wrong, the rest right` : 'All right'}</button>
            <button type="button" className="gm-quiet" data-k="ArrowUp" onClick={onClose}>Not now<Key k="↑" /></button>
          </div>
        </>
      )}
    </Stage>
  );
}
