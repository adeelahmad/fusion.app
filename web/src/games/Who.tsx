// Who's that: a voice or a face, and the people it may be. Now and then two clips side by side: which of them is the
// person? (A better match, never which looks better.)
import {useMemo, useState} from 'react';
import type {Question} from '../found/model';
import type {Game, Person, Play, Town} from './model';
import {from, n, settledIt, unsure} from './model';
import {ClipView} from './Clip';
import {Face} from './Face';
import {Key} from './Round';

const OFFERED = 4;

/** The guess and the people there's most of, in an order that says nothing about which it is. */
function offered(q: Question, town: Town): Person[] {
  let guess = town.people.filter(p => p.name === q.guess);
  let rest = town.people.filter(p => p.name !== q.guess);
  // (not always the same few: they turn with the question)
  let turn = Array.from(q.id).reduce((a, c) => a * 31 + c.charCodeAt(0), 7) >>> 0;
  let near = rest.slice(0, 6);
  let some = near.map((_, i) => near[(i + turn) % near.length]);
  return [...guess, ...some].slice(0, OFFERED).sort((a, b) => a.name.localeCompare(b.name));
}

/** Two pictures of what may be the same person, to pick between. */
const pair = (q: Question) => q.ask === 'person' && !!q.members && q.members.length > 1 && q.members.every(c => c.image) && q.covers.finds % 2 === 0;

function Board(p: Play) {
  return pair(p.q) ? <Pair {...p} /> : <Name {...p} />;
}

function Name({q, town, move}: Play) {
  let all = useMemo(() => offered(q, town), [q, town]);
  let [typing, setTyping] = useState(!all.length);
  let [name, setName] = useState('');
  let pick = (who: string) => {
    let right = q.guess === who;
    move(right
      ? {says: {answer: 'yes', find: q.clip.find}, words: who, then: (k, f) => `I thought so too. ${settledIt(k, f)}`, mood: 'yes'}
      : {says: {answer: 'other', value: who, find: q.clip.find}, words: who, mood: q.guess ? 'no' : 'yes',
        then: k => `${q.guess ? `I guessed ${q.guess}. ` : ''}Now I know ${who}: ${n(k)} ${q.guess ? 'fixed' : 'settled'}.`});
  };
  return (
    <>
      <h2>{q.clip.kind === 'sound' ? 'Whose voice is this?' : 'Who is this?'}</h2>
      <div className="gm-big"><ClipView clip={q.clip} /></div>
      <p className="gm-sub">{from(q.clip)}</p>
      {all.length > 0 && (
        <div className="gm-four">
          {all.map((p, i) => <button type="button" key={p.id} data-k={String(i + 1)} onClick={() => pick(p.name)}><i><Face who={p} name={p.name} /></i>{p.name}</button>)}
        </div>
      )}
      {typing ? (
        <form className="gm-acts" onSubmit={e => {
          e.preventDefault();
          if (name.trim()) {
            pick(name.trim());
          }
        }}>
          <input value={name} onChange={e => setName(e.target.value)} placeholder="Their name" aria-label="Their name" autoComplete="off" autoFocus />
          <button type="submit" disabled={!name.trim()}>Save</button>
          <button type="button" className="gm-quiet" onClick={() => move(unsure)}>Not sure</button>
        </form>
      ) : (
        <div className="gm-acts">
          <button type="button" className="gm-quiet" data-k={String(all.length + 1)} onClick={() => setTyping(true)}>Someone else<Key k={String(all.length + 1)} /></button>
          <button type="button" className="gm-quiet" data-k="ArrowUp" onClick={() => move(unsure)}>Not sure<Key k="↑" /></button>
        </div>
      )}
    </>
  );
}

function Pair({q, move}: Play) {
  let two = q.members!.slice(0, 2);
  let who = q.guess!;
  let [a, b] = two.map(c => c.find);
  // (the surer of the two is the second: a no to it is a no to both)
  let pick = (out: number[], words: string) => move({
    says: {answer: 'yes', find: a, leave_out: out}, words, mood: out.length ? 'no' : 'yes',
    then: (k, f) => (out.length ? `One isn’t ${who}, and I thought it was. ${settledIt(k, f)}` : `I thought so too. ${settledIt(k, f)}`)
  });
  return (
    <>
      <h2>Which of these is {who}?</h2>
      <div className="gm-two">
        {two.map((c, i) => (
          <button type="button" key={c.find} data-k={String(i + 1)} aria-label={`Picture ${i + 1}, ${from(c)}`} onClick={() => pick([i ? a : b], `Picture ${i + 1}`)}><ClipView clip={c} quiet /></button>
        ))}
      </div>
      <div className="gm-acts">
        <button type="button" className="gm-quiet" data-k="3" onClick={() => pick([], 'Both')}>Both<Key k="3" /></button>
        <button type="button" className="gm-quiet" data-k="4" onClick={() => move({says: {answer: 'no', find: b}, words: 'Neither', then: k => `Neither is ${who}. ${n(k)} fixed.`, mood: 'no'})}>Neither<Key k="4" /></button>
        <button type="button" className="gm-quiet" data-k="ArrowUp" onClick={() => move(unsure)}>Not sure<Key k="↑" /></button>
      </div>
    </>
  );
}

export const who: Game = {
  id: 'who', name: 'Who’s that?', how: 'Listen or look, then pick who it is.', colour: '#FF8A3D', ink: '#241000',
  ask: 'n=20&ask=voice,face,person&members=2', fits: () => true, Board,
  Sketch: ({q, town}) => <span className="gm-faces">{offered(q, town).slice(0, 3).map(p => <i key={p.id}><Face who={p} name={p.name} /></i>)}</span>
};
