// Swipe: one card, yes or no. Right, left, and up when you aren't sure. Two people can play: only when they agree does
// it count.
import {useRef, useState} from 'react';
import type {Question} from '../found/model';
import type {Game, Move, Play} from './model';
import {from, settledIt, unsure, where} from './model';
import {ClipView} from './Clip';
import {Key} from './Round';

const FAR = 90;
const yes: Move = {says: {answer: 'yes'}, words: 'Yes', then: settledIt, mood: 'yes'};
const no: Move = {says: {answer: 'no'}, words: 'No', then: (k, f) => (k > 1 ? `I had that wrong in ${where(k, f)}. Fixed.` : 'I had that wrong. Fixed.'), mood: 'no'};
/** An answer is about the clip that was shown. */
const about = (q: Question, m: Move): Move => ({...m, says: {...m.says, find: ['is', 'person', 'name'].includes(q.ask) ? q.clip.find : undefined}});

function Board({q, move, two, tell}: Play) {
  let card = useRef<HTMLDivElement>(null);
  let start = useRef<[number, number] | null>(null);
  let [at, setAt] = useState<[number, number]>([0, 0]);
  let [gone, setGone] = useState(false);
  let [said, setSaid] = useState<[boolean | null, boolean | null]>([null, null]);
  let up = -at[1] > Math.abs(at[0]);
  let far = Math.hypot(at[0], at[1]);
  let answer = (m: Move) => move(about(q, m));

  let let_go = () => {
    if (!start.current) {
      return;
    }
    start.current = null;
    if (up ? -at[1] > FAR : Math.abs(at[0]) > FAR) {
      setGone(true);
      setAt(up ? [0, -window.innerHeight] : [Math.sign(at[0]) * window.innerWidth, at[1]]);
      answer(up ? unsure : at[0] > 0 ? yes : no);
    } else {
      setAt([0, 0]);
    }
  };
  let one = (who: 0 | 1, v: boolean) => {
    let now: typeof said = who ? [said[0], v] : [v, said[1]];
    setSaid(now);
    if (now[0] == null || now[1] == null) {
      return;
    }
    if (now[0] === now[1]) {
      answer(now[0] ? {...yes, then: (k, f) => `You agree. ${settledIt(k, f)}`} : {...no, then: () => 'You agree, so I had that wrong. Fixed.'});
    } else {
      tell('You two disagree.');
      answer({...unsure, then: () => 'You two disagree. I’ll ask again later.'});
    }
  };
  let player = (who: 0 | 1, keys: [string, string], show: [string, string]) => (
    <div className={said[who] == null ? '' : 'gm-set'}>
      <b>Player {who + 1}</b>
      <button type="button" data-k={keys[0]} disabled={said[who] != null} onClick={() => one(who, false)}>No<Key k={show[0]} /></button>
      <button type="button" data-k={keys[1]} disabled={said[who] != null} onClick={() => one(who, true)}>Yes<Key k={show[1]} /></button>
    </div>
  );
  return (
    <>
      <h2>{q.question}</h2>
      <div className="gm-deck">
        <div className="gm-card gm-under" />
        <div ref={card} className={`gm-card${start.current ? '' : ' gm-ease'}`} data-testid="card"
          style={{transform: `translate(${at[0]}px, ${at[1]}px) rotate(${at[0] / 14}deg)`, opacity: gone ? 0 : 1}}
          onPointerDown={e => {
            if (two || (e.target as HTMLElement).closest('button, video')) {
              return;
            }
            start.current = [e.clientX, e.clientY];
            e.currentTarget.setPointerCapture(e.pointerId);
          }}
          onPointerMove={e => start.current && setAt([e.clientX - start.current[0], e.clientY - start.current[1]])}
          onPointerUp={let_go} onPointerCancel={let_go}>
          <span className="gm-stamp" aria-hidden="true" style={{opacity: gone ? 0 : Math.min(1, far / 80), [at[0] > 0 && !up ? 'left' : 'right']: 16}}>{up ? 'Not sure' : at[0] > 0 ? 'Yes' : 'No'}</span>
          <ClipView clip={q.clip} mark={q.guess} alt={q.question} />
          <div className="gm-from">{from(q.clip)}<br />{q.why}</div>
        </div>
      </div>
      {two ? <div className="gm-duo">{player(0, ['a', 'd'], ['A', 'D'])}{player(1, ['ArrowLeft', 'ArrowRight'], ['←', '→'])}</div> : (
        <div className="gm-acts">
          <button type="button" data-k="ArrowLeft" onClick={() => answer(no)}>No<Key k="←" /></button>
          <button type="button" className="gm-quiet" data-k="ArrowUp" onClick={() => answer(unsure)}>Not sure<Key k="↑" /></button>
          <button type="button" data-k="ArrowRight" onClick={() => answer(yes)}>Yes<Key k="→" /></button>
        </div>
      )}
    </>
  );
}

export const swipe: Game = {
  id: 'swipe', name: 'Swipe', how: 'Right for yes, left for no, up if you’re not sure.', colour: '#3355E8', ink: '#fff',
  ask: 'n=20&ask=is,person,name,link', fits: () => true, Board, pair: true, twice: true,
  Sketch: ({q}) => <span className="gm-fan"><i /><i /><i><ClipView clip={q.clip} mark={q.guess} quiet /></i></span>
};
