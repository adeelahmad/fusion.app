// Fix the line: a line of a recording with a word Fusion wasn't sure it heard. Play it, then keep the word or say what
// it was.
import {useState} from 'react';
import type {Game, Play} from './model';
import {from, n, settledIt, unsure} from './model';
import {PlayIcon} from './Clip';
import {Key} from './Round';
import {useClip} from './sound';

/** The line's words, and which of them is asked about. */
function words(text: string, word?: [number, number]) {
  let letters = Array.from(text);
  let out: {word: string; at: number; asked: boolean}[] = [];
  let i = 0;
  while (i < letters.length) {
    let j = i;
    while (j < letters.length && !/\s/.test(letters[j])) {
      j++;
    }
    if (j > i) {
      out.push({word: letters.slice(i, j).join(''), at: i / letters.length, asked: !!word && word[0] < j && word[1] > i});
    }
    i = j + 1;
  }
  return out;
}

function Board({q, move}: Play) {
  let sound = useClip(q.clip);
  let [own, setOwn] = useState<string | null>(null);
  let all = words(q.clip.text || q.guess || '', q.clip.word);
  let heard = q.guess || '';
  let right = (w: string) => move({says: {answer: 'other', value: w, find: q.clip.find}, words: `“${heard}” is “${w}”`, mood: 'no',
    then: (k, f) => `Got it: “${w}”. Fixed ${k > 1 ? `${n(k)} times in ${n(f)} ${f === 1 ? 'recording' : 'recordings'}` : 'here'}.`});
  return (
    <>
      <h2>What did they say?</h2>
      <div className="gm-said">
        <button type="button" className={`gm-playb${sound.on ? ' gm-on' : ''}`} data-k=" " aria-label={sound.on ? 'Stop' : 'Play the line'} onClick={sound.toggle}><PlayIcon on={sound.on} /></button>
        <p className="gm-sub">{from(q.clip)}{sound.failed && <><br /><span role="alert">It can’t be played here.</span></>}</p>
      </div>
      <p className="gm-line" dir="auto">
        {all.map((w, i) => {
          let next = all[i + 1]?.at ?? 1;
          let now = sound.on && sound.at >= w.at && sound.at < next;
          return <span key={i} className={w.asked ? 'gm-asked' : now ? 'gm-now' : ''}>{w.word}</span>;
        })}
      </p>
      {own != null ? (
        <form className="gm-acts" onSubmit={e => {
          e.preventDefault();
          if (own!.trim()) {
            right(own!.trim());
          }
        }}>
          <input value={own} onChange={e => setOwn(e.target.value)} placeholder="Type it" aria-label="The word that was said" autoComplete="off" autoFocus />
          <button type="submit" disabled={!own.trim() || own.trim() === heard}>Save</button>
          <button type="button" className="gm-quiet" onClick={() => setOwn(null)}>Back</button>
        </form>
      ) : (
        <>
          <div className="gm-acts">
            <button type="button" data-k="1" onClick={() => move({says: {answer: 'yes', find: q.clip.find}, words: `“${heard}” is right`, then: settledIt, mood: 'yes'})}>{heard}<Key k="1" /></button>
            {q.others.map((w, i) => <button type="button" key={w} data-k={String(i + 2)} onClick={() => right(w)}>{w}<Key k={String(i + 2)} /></button>)}
          </div>
          <div className="gm-acts">
            <button type="button" className="gm-quiet" data-k="t" onClick={() => setOwn('')}>Another word<Key k="T" /></button>
            <button type="button" className="gm-quiet" data-k="ArrowUp" onClick={() => move(unsure)}>Not sure<Key k="↑" /></button>
          </div>
        </>
      )}
    </>
  );
}

export const line: Game = {
  id: 'line', name: 'Fix the line', how: 'Play it, then pick the word you hear.', colour: '#FF8FB8', ink: '#33041A',
  ask: 'n=20&ask=word', fits: q => q.clip.kind === 'sound' || q.clip.kind === 'video', Board,
  Sketch: ({q}) => <span className="gm-heard">“{q.guess}”?</span>
};
