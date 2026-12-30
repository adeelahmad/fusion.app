// A round: five questions of one game, then a natural place to stop. What every game shares is here: the pips, what's
// left, the keys (`data-k` on a button), Undo, the person's AI and what it says, and how the round ends.
import {ReactNode, useCallback, useEffect, useMemo, useRef, useState} from 'react';
import {get} from '../api';
import type {Question} from '../found/model';
import {say, undo as takeBack} from '../found/model';
import {small} from '../photos/model';
import {usePlayer} from '../player';
import type {Game, Mood, Move, Person, Town, YourAi} from './model';
import {n, PER_ROUND, questions, share, town as readTown} from './model';
import {Ringed} from './Face';
import {Pal} from './Pal';
import {beep, hmm, tada, well} from './sound';

export const Key = ({k}: {k: string}) => <kbd aria-hidden="true">{k}</kbd>;

const LESSONS_A_DAY = 12;
export const fullness = (ai: YourAi) => Math.min(1, ai.today.answers / LESSONS_A_DAY);

/** The full window a game is played in: the browser's own dialog, so what's behind can't be reached and Esc closes it. */
export function Stage({label, colour, ink, pips, left, ai, says, mood, onPoke, onClose, foot, children}: {
  label: string; colour: string; ink: string; pips?: [number, number]; left?: number | null; ai: YourAi; says: string; mood?: Mood | null;
  onPoke?: () => void; onClose: () => void; foot?: ReactNode; children: ReactNode;
}) {
  let ref = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    let d = ref.current;
    if (d && !d.open) {
      d.showModal();
      // (the browser goes to the first button, which closes it: the keys play from the window itself)
      if (document.activeElement?.matches('.gm-top button')) {
        d.focus();
      }
    }
    return () => d?.close();
  }, []);
  useEffect(() => {
    let key = (e: KeyboardEvent) => {
      if (e.metaKey || e.ctrlKey || e.altKey) {
        return;
      }
      let t = e.target as HTMLElement;
      if (t.closest?.('input, video') || ((e.key === 'Enter' || e.key === ' ') && t.closest?.('button'))) {
        return;
      }
      let all = Array.from(ref.current?.querySelectorAll<HTMLButtonElement>('[data-k]') || []);
      let b = all.find(x => !x.disabled && (x.dataset.k === e.key || x.dataset.k === e.key.toLowerCase()));
      if (b) {
        e.preventDefault();
        b.click();
      }
    };
    document.addEventListener('keydown', key);
    return () => document.removeEventListener('keydown', key);
  }, []);
  return (
    <dialog ref={ref} tabIndex={-1} className="gm-stage" aria-label={label} style={{'--g': colour, '--i': ink} as React.CSSProperties}
      onCancel={e => {
        e.preventDefault();
        onClose();
      }}>
      <div className="gm-top">
        <button type="button" onClick={onClose} aria-label="Close">×</button>
        <div className="gm-pips" aria-hidden="true">{pips && Array.from({length: pips[1]}, (_, i) => <i key={i} className={i < pips[0] ? 'gm-done' : ''} />)}</div>
        {left != null && <b>{n(left)} left</b>}
      </div>
      <div className="gm-main">{children}</div>
      <div className="gm-foot">
        <button type="button" className={`gm-pal${mood ? ` gm-${mood}` : ''}`} onClick={onPoke} disabled={!onPoke} aria-label={ai.name || 'Your AI'}><Pal look={ai} full={fullness(ai)} /></button>
        <div className="gm-say" role="status">{says}</div>
        {foot}
      </div>
    </dialog>
  );
}

interface Done {q: Question; move: Move; settled: number; files: number; undo: number}

/** Which rounds ask one question a second time: every other one. */
let rounds = 0;

export function Round({game, town, ai, onClose, onAnswered, onAnother}: {
  game: Game; town: Town; ai: YourAi; onClose: () => void; onAnswered: () => void; onAnother: (person?: Person) => void;
}) {
  let player = usePlayer();
  let [line, setLine] = useState<Question[] | null>(null);
  let [left, setLeft] = useState<number | null>(null);
  let [did, setDid] = useState<Done[]>([]);
  let [passed, setPassed] = useState(0);
  let [says, setSays] = useState(game.how);
  let [mood, setMood] = useState<Mood | null>(null);
  let [busy, setBusy] = useState(false);
  let [two, setTwo] = useState(false);
  let [again, setAgain] = useState<Done | null>(null);
  let [asked, setAsked] = useState(false);
  let [turn, setTurn] = useState(0);
  let twice = useMemo(() => game.twice && rounds++ % 2 === 1, [game]);
  let here = useRef(true);

  useEffect(() => {
    here.current = true;
    player.pause();
    questions(game.ask).then(r => {
      if (here.current) {
        setLine(r.questions.filter(q => game.fits(q, town)));
        setLeft(r.finds);
      }
    }, e => {
      setSays(e.message);
      setLine([]);
    });
    return () => {
      here.current = false;
    };
    // (once, as the round starts: what's asked stays in its order)
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [game]);

  let steps = did.length + passed;
  let over = line != null && !again && (steps >= PER_ROUND || !line.length);
  let q = again ? again.q : line?.[0];

  let on = (after: () => void, wait: number) => setTimeout(() => {
    if (here.current) {
      setBusy(false);
      setMood(null);
      setTurn(t => t + 1);
      after();
    }
  }, wait);

  let move = async (m: Move) => {
    if (busy || !q || !line) {
      return;
    }
    setBusy(true);
    if (again) {
      // (the same question a second time: the same answer stands, two different ones say it isn't sure)
      let same = m.says.answer === again.move.says.answer;
      let first = again;
      if (!same && m.says.answer !== 'unsure') {
        try {
          await takeBack(first);
          setDid(l => l.filter(d => d !== first));
          setPassed(k => k + 1);
          setLeft(k => (k ?? 0) + first.settled);
          onAnswered();
          setSays('You’ve given two answers to that one, so nothing changed. It’ll come back later.');
        } catch (e: any) {
          setSays(e.message);
        }
        setMood('hm');
      } else {
        setSays(same ? 'I asked that one twice, and you said the same. Steady.' : 'Your first answer stays. Undo it from the list if it’s wrong.');
        setMood('yes');
      }
      on(() => setAgain(null), 1100);
      return;
    }
    try {
      let r = await say(q, m.says);
      let d: Done = {q, move: m, settled: r.settled, files: r.files, undo: r.undo};
      if (!here.current) {
        return;
      }
      setSays(m.then(r.settled, r.files));
      setMood(m.mood);
      setLeft(k => Math.max(0, (k ?? 0) - r.settled));
      r.settled ? well(steps + 1) : hmm();
      onAnswered();
      let all = [...did, d];
      let first = all.find(x => ['yes', 'no'].includes(x.move.says.answer) && x.q.ask !== 'voice');
      on(() => {
        setDid(all);
        setLine(line!.slice(1));
        if (twice && !asked && !two && first && all.length + passed === PER_ROUND - 1) {
          setAsked(true);
          setAgain(first);
        }
      }, r.settled ? 750 : 500);
    } catch (e: any) {
      // (it was answered somewhere else since, or it can't be kept now: said, and the next one)
      setSays(e.message);
      setMood('hm');
      on(() => {
        if (e.status === 404 || e.status === 400) {
          setLine(line!.slice(1));
        }
      }, 1200);
    }
  };

  let last = did[did.length - 1];
  let undo = async () => {
    if (busy || !last) {
      return;
    }
    setBusy(true);
    try {
      await takeBack(last);
      beep(260, 0.15);
      setDid(did.slice(0, -1));
      setLine([last.q, ...(line || [])]);
      setLeft(k => (k ?? 0) + last.settled);
      setAgain(null);
      setSays('Taken back. Everything it changed is as it was.');
      onAnswered();
    } catch (e: any) {
      setSays(e.message);
    }
    setBusy(false);
    setTurn(t => t + 1);
  };

  return (
    <Stage label={game.name} colour={game.colour} ink={game.ink} pips={[Math.min(PER_ROUND, steps), PER_ROUND]} left={left} ai={ai} says={says} mood={mood} onClose={onClose}
      onPoke={() => {
        setSays(chat(ai));
        setMood('hm');
        beep(660, 0.08);
      }}
      foot={last && !again && <button type="button" data-k="z" onClick={undo} disabled={busy}>Undo<Key k="Z" /></button>}>
      {!line ? <p role="status">Getting the next ones…</p> : over
        ? <Over game={game} did={did} before={town} more={line.length > 0} onClose={onClose} onAnother={onAnother} tell={setSays} />
        : (
          <>
            {game.pair && (
              <div className="gm-seg" role="group" aria-label="Players">
                <button type="button" aria-pressed={!two} onClick={() => setTwo(false)}>Just me</button>
                <button type="button" aria-pressed={two} onClick={() => {
                  setTwo(true);
                  setSays('Each of you answers. It counts when you agree.');
                }}>Two players</button>
              </div>
            )}
            <game.Board key={`${q!.id} ${turn}`} q={q!} town={town} move={move} tell={setSays} two={two} />
          </>
        )}
    </Stage>
  );
}

let chats = 0;
function chat(ai: YourAi) {
  let all = [
    ai.today.settled ? `${n(ai.today.settled)} settled today.` : 'Every answer teaches me something.',
    ai.next ? `${n(ai.next)} more and I grow.` : 'I’m as big as I get.',
    'If you don’t know, say so. A guess teaches me the wrong thing.',
    'Nothing I find counts until you say so.'
  ];
  return all[chats++ % all.length];
}

/** The end of a round: what it settled, who got further, something of theirs they'd forgotten, and what's next. */
function Over({game, did, before, more, onClose, onAnother, tell}: {
  game: Game; did: Done[]; before: Town; more: boolean; onClose: () => void; onAnother: (person?: Person) => void; tell: (s: string) => void;
}) {
  let [after, setAfter] = useState<Town | null>(null);
  let settled = did.reduce((a, d) => a + d.settled, 0);
  let lessons = did.filter(d => d.settled).length;
  useEffect(() => {
    readTown().then(setAfter, () => {});
    tell(lessons ? `${lessons} new ${lessons === 1 ? 'lesson' : 'lessons'}. Thank you.` : did.length ? 'Nothing settled, and that’s fine.' : 'There’s nothing of this kind to ask now.');
    if (settled) {
      tada();
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  let was = (p: Person) => before.people.find(x => x.id === p.id);
  let up = (after?.people || []).filter(p => share(p) > (was(p) ? share(was(p)!) : 0)).slice(0, 4);
  let near = (after?.people || []).filter(p => p.waiting && p.question && p.known).sort((a, b) => a.waiting - b.waiting)[0];
  return (
    <>
      <h2 tabIndex={-1} ref={useCallback((e: HTMLElement | null) => e?.focus(), [])}>{settled ? `${n(settled)} ${settled === 1 ? 'find' : 'finds'} settled` : did.length ? 'Round over' : 'All clear'}</h2>
      {up.length > 0 && <div className="gm-acts">{up.map(p => <span key={p.id} className="gm-up"><Ringed who={p} />{p.name}<b>{share(p)}%</b></span>)}</div>}
      {settled > 0 && <Forgotten />}
      <div className="gm-acts">
        {more && <button type="button" data-k="Enter" onClick={() => onAnother()}>Another round</button>}
        {near && <button type="button" className="gm-quiet" onClick={() => onAnother(near)}>Finish {near.name}: {n(near.waiting)} to go</button>}
        <button type="button" className="gm-quiet" data-k="x" onClick={onClose}>Done for now</button>
      </div>
    </>
  );
}

/** A picture of theirs from more than a year ago, behind a flap: this day in another year when there is one. */
function Forgotten() {
  let [find, setFind] = useState<{src: string; says: string} | null>(null);
  let [open, setOpen] = useState(false);
  useEffect(() => {
    let on = true;
    pick().then(f => on && setFind(f), () => {});
    return () => {
      on = false;
    };
  }, []);
  if (!find) {
    return null;
  }
  if (!open) {
    return (
      <button type="button" className="gm-find" data-k="o" onClick={() => {
        setOpen(true);
        beep(880, 0.3);
      }}>Something you’d forgotten.<br />Tap to open</button>
    );
  }
  return (
    <figure className="gm-find gm-open">
      <img className="gm-pic" src={find.src} alt={find.says} />
      <figcaption>{find.says}</figcaption>
    </figure>
  );
}

async function pick() {
  let show = (p: {r: string; z: number}, day: number) => ({
    src: small(p as any, 640),
    says: new Date(Math.floor(day / 10000), Math.floor(day / 100) % 100 - 1, day % 100).toLocaleDateString(undefined, {day: 'numeric', month: 'long', year: 'numeric'})
  });
  let {years} = await get<{years: {day: number; cover: {r: string; z: number} | null}[]}>('/api/gallery/memories');
  let covers = years.filter(y => y.cover);
  if (covers.length) {
    let y = covers[Math.floor(Math.random() * covers.length)];
    return show(y.cover!, y.day);
  }
  let d = new Date();
  let to = (d.getFullYear() - 1) * 10000 + (d.getMonth() + 1) * 100 + d.getDate();
  let {days} = await get<{days: [number, number][]}>(`/api/gallery?kind=photo&to=${to}`);
  if (!days.length) {
    return null;
  }
  let [day, many] = days[Math.floor(Math.random() * days.length)];
  let {items} = await get<{items: {r: string; z: number}[]}>(`/api/gallery/items?kind=photo&from=${day}&to=${day}&limit=1&offset=${Math.floor(Math.random() * many)}`);
  return items.length ? show(items[0], day) : null;
}

