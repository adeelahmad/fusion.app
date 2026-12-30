// Stories: somebody's own clips, one after another, with an end. Each asks quietly whether it's them; what was said is
// kept together at the end, or not at all.
import {useEffect, useState} from 'react';
import type {Clip, Question, Settled} from '../found/model';
import {say, undo} from '../found/model';
import type {Person, YourAi} from './model';
import {from, n, questions, settledIt} from './model';
import {ClipView} from './Clip';
import {Ringed} from './Face';
import {Key, Stage} from './Round';
import {beep, well} from './sound';

export function Story({who, ai, onClose, onAnswered}: {who: Person; ai: YourAi; onClose: () => void; onAnswered: () => void}) {
  let [q, setQ] = useState<Question | null>(null);
  let [none, setNone] = useState(false);
  let [at, setAt] = useState(0);
  let [out, setOut] = useState<number[]>([]);
  let [skipped, setSkipped] = useState(false);
  let [done, setDone] = useState<Settled | null>(null);
  let [busy, setBusy] = useState(false);
  let [says, setSays] = useState(`Your own clips of ${who.name}. Is it them each time?`);
  useEffect(() => {
    questions('n=100&ask=person&members=6').then(r => {
      let mine = r.questions.filter(x => x.person === who.name);
      let first = mine.find(x => x.id === who.question) || mine[0];
      first ? setQ(first) : setNone(true);
    }, e => {
      setSays(e.message);
      setNone(true);
    });
  }, [who]);
  let clips: Clip[] = q ? q.members || [q.clip] : [];
  let next = (isnt?: number) => {
    if (isnt != null) {
      setOut(l => [...l.filter(x => x !== isnt), isnt]);
    }
    beep(isnt != null ? 240 : 420, 0.07);
    setAt(at + 1);
  };
  let save = async () => {
    if (!q || busy) {
      return;
    }
    setBusy(true);
    try {
      let nobody = out.length === clips.length;
      let r = await say(q, nobody ? {answer: 'no', find: clips[clips.length - 1].find} : {answer: 'yes', find: clips[0].find, leave_out: out});
      setDone(r);
      setSays(settledIt(r.settled, r.files));
      well(3);
      onAnswered();
    } catch (e: any) {
      setSays(e.message);
    }
    setBusy(false);
  };
  let back = async () => {
    if (done) {
      try {
        await undo(done);
        setDone(null);
        setSays('Taken back. Everything it changed is as it was.');
        onAnswered();
      } catch (e: any) {
        setSays(e.message);
      }
    }
  };
  let c = clips[at];
  let over = !!q && !c;
  let theirs = clips.length - out.length;
  return (
    <Stage label={`${who.name}’s story`} colour="#14141A" ink="#fff" pips={q ? [Math.min(at + 1, clips.length), clips.length] : undefined} ai={ai} says={says} onClose={onClose}>
      {none || done || skipped ? (
        <>
          <Ringed who={who} full={none || done ? 100 : undefined} />
          <h2>You’re all caught up</h2>
          <p className="gm-sub">{done ? `${n(done.settled)} settled for ${who.name}` : `Nothing changed for ${who.name}`}</p>
          <div className="gm-acts">
            <button type="button" data-k="Enter" onClick={onClose}>Done</button>
            {done && <button type="button" className="gm-quiet" data-k="z" onClick={back}>Undo<Key k="Z" /></button>}
          </div>
        </>
      ) : over ? (
        <>
          <Ringed who={who} />
          <h2>{out.length === clips.length ? `None of these are ${who.name}?` : out.length ? `${n(theirs)} of ${n(clips.length)} are ${who.name}?` : `All ${who.name}?`}</h2>
          <p className="gm-sub">{q!.covers.finds > clips.length && out.length < clips.length ? `Yes also settles ${n(q!.covers.finds - clips.length)} more that are even more like them.` : 'Nothing is kept until you say so.'}</p>
          <div className="gm-acts">
            <button type="button" data-k="Enter" onClick={save} disabled={busy}>Yes, keep it</button>
            <button type="button" className="gm-quiet" onClick={() => {
              setAt(0);
              setOut([]);
            }}>Look again</button>
            <button type="button" className="gm-quiet" data-k="ArrowUp" onClick={() => setSkipped(true)}>Not sure<Key k="↑" /></button>
          </div>
        </>
      ) : c ? (
        <div className="gm-story">
          <ClipView key={c.find} clip={c} alt={`Maybe ${who.name}`} />
          <div className="gm-st">
            <h2>{who.name}?</h2>
            <p>{from(c)}</p>
            <div className="gm-acts">
              <button type="button" className="gm-quiet" data-k="ArrowLeft" onClick={() => next(c.find)}>Not them<Key k="←" /></button>
              <button type="button" data-k="ArrowRight" onClick={() => next()}>It’s them<Key k="→" /></button>
            </div>
          </div>
        </div>
      ) : <p role="status">Getting their clips…</p>}
    </Stage>
  );
}
