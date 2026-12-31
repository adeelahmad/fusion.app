// Odd one out: up to nine that Fusion took for the same thing. Tap those that aren't; the rest are settled at once.
import {useState} from 'react';
import type {Clip} from '../found/model';
import type {Game, Play} from './model';
import {from, n, settledIt, unsure} from './model';
import {ClipView, Wave} from './Clip';
import {Key} from './Round';
import {beep, useClip} from './sound';

export function Cell({clip, i, out, label, onPick, children}: {clip: Clip; i: number; out: boolean; label: string; onPick: () => void; children?: React.ReactNode}) {
  let sound = useClip(clip);
  let [heard, setHeard] = useState(false);
  let press = () => {
    // (a sound is heard first: the next press takes it out)
    if (clip.kind === 'sound' && !heard) {
      setHeard(true);
      sound.toggle();
      return;
    }
    if (sound.on) {
      sound.toggle();
    }
    beep(out ? 420 : 240, 0.07);
    onPick();
  };
  return (
    <button type="button" data-k={String(i + 1)} aria-pressed={out} onClick={press} className={sound.on ? 'gm-on' : ''}>
      <span className="fu-sr-only">{`${label}, ${from(clip)} `}</span>
      {clip.kind === 'sound' ? <span className={`gm-voice${sound.on ? ' gm-on' : ''}`}><Wave bars={9} seed={clip.find} /><b>{heard ? `Sound ${i + 1}` : 'Listen'}</b></span> : <ClipView clip={clip} quiet />}
      {children}
    </button>
  );
}

function Board({q, move}: Play) {
  let all = q.members!;
  let [out, setOut] = useState<number[]>([]);
  let toggle = (f: number) => setOut(l => (l.includes(f) ? l.filter(x => x !== f) : [...l, f]));
  let sounds = all[0].kind === 'sound';
  let what = q.guess || 'them';
  let save = () => {
    let left = out.length;
    if (left === all.length) {
      // (none of them: it isn't that at all)
      move({says: {answer: 'no', find: all[all.length - 1].find}, words: 'None of them', then: k => `None of them. ${n(k)} fixed.`, mood: 'no'});
      return;
    }
    move({
      says: {answer: 'yes', find: all[0].find, leave_out: out}, words: left ? `Left out ${left}` : 'All belong', mood: left ? 'no' : 'yes',
      then: (k, f) => (left ? `Out ${left === 1 ? 'it goes' : 'they go'}. ${settledIt(k, f)}` : settledIt(k, f))
    });
  };
  return (
    <>
      <h2>{q.ask === 'person' ? `Are these all ${what}?` : `${q.question.replace(/\?$/, '')}, every time?`}</h2>
      <p className="gm-sub">{sounds ? 'Tap to hear one. Tap again to take it out.' : 'Tap any that don’t belong.'}</p>
      <div className={`gm-grid gm-of${all.length <= 4 ? 2 : 3}`}>
        {all.map((c, i) => <Cell key={c.find} clip={c} i={i} out={out.includes(c.find)} label={String(i + 1)} onPick={() => toggle(c.find)} />)}
      </div>
      <div className="gm-acts">
        <button type="button" data-k="Enter" onClick={save}>{out.length === all.length ? 'None of them' : out.length ? `Leave out ${out.length}` : 'All belong'}</button>
        <button type="button" className="gm-quiet" data-k="ArrowUp" onClick={() => move(unsure)}>Not sure<Key k="↑" /></button>
      </div>
    </>
  );
}

export const odd: Game = {
  id: 'odd', name: 'Odd one out', how: 'Tap any that don’t belong. If they all do, press All belong.', colour: '#FFCB3D', ink: '#241900',
  ask: 'n=40&ask=is,person&members=9', fits: q => (q.members?.length || 0) >= 3, Board,
  Sketch: ({q}) => <span className="gm-faces">{(q.members || []).slice(0, 3).map(c => <i key={c.find}><ClipView clip={c} quiet /></i>)}</span>
};
