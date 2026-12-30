// /games - Games: what Fusion found, confirmed by playing (ADR-224). A town of the people you know, each filling up as you
// confirm them; your own AI in the middle, growing with what you teach it; five short games, stories, and its turn.
import {useCallback, useEffect, useRef, useState} from 'react';
import {get} from '../api';
import type {Question, Questions} from '../found/model';
import {undo} from '../found/model';
import {useEvents} from '../events';
import {ErrorNote, Loading} from '../components/Page';
import {setParams, useLocation} from '../router';
import {GAMES} from './all';
import {Ringed} from './Face';
import {Maker} from './Maker';
import type {Game, Person, Town, YourAi} from './model';
import {mute, muted, n, share, TOPICS, where} from './model';
import {Pal} from './Pal';
import {fullness, Round} from './Round';
import {Story} from './Story';
import {SURE, Turn} from './Turn';
import './games.css';

interface Said {id: number; question: string; answer: string; value: string | null; settled: number; files: number; undone: number | null; at: number}
interface Hub {ai: YourAi; town: Town; next: Record<string, Question | null>; finds: number; reading: boolean; sure: number; said: Said[]}
type Open = {game: Game; key: number} | 'turn' | 'maker' | {story: Person} | null;

async function load(): Promise<Hub> {
  let [ai, town, sure, said, all, ...asked] = await Promise.all([
    get<YourAi>('/api/your-ai'), get<Town>('/api/questions/people'), get<Questions>(`/api/questions?${SURE}`), get<{answers: Said[]}>('/api/questions/answers?n=30'),
    get<Questions>('/api/questions?n=1'), ...GAMES.map(g => get<Questions>(`/api/questions?${g.ask}`))
  ]);
  return {
    ai, town, sure: sure.questions.length, finds: all.finds, reading: all.reading,
    said: said.answers.filter(a => !a.undone && a.settled > 0).slice(0, 6),
    next: Object.fromEntries(GAMES.map((g, i) => [g.id, asked[i].questions.find(q => g.fits(q, town)) || null]))
  };
}

/** Where each person stands, the best known in front: round the person's AI. */
const SPOTS: [number, number][] = [[50, 34], [30, 40], [70, 41], [16, 52], [85, 50], [27, 66], [74, 66], [10, 72], [90, 71]];

const WORDS: Record<string, string> = {yes: 'Yes', no: 'No'};

export default function GamesPage() {
  let [hub, setHub] = useState<Hub | null>(null);
  let [error, setError] = useState<string | null>(null);
  let [open, setOpen] = useState<Open>(null);
  let [quiet, setQuiet] = useState(muted());
  let loc = useLocation();
  let busy = useRef(false);
  let playing = useRef(false);
  let read = useCallback(() => {
    if (busy.current) {
      return;
    }
    busy.current = true;
    load().then(h => {
      setHub(h);
      setError(null);
    }, e => setError(e.message)).finally(() => {
      busy.current = false;
    });
  }, []);
  useEffect(read, [read]);
  playing.current = open != null;
  // (while a game is open its own answers come back as events: the page is read again when it closes)
  useEvents(e => {
    if (e.type === 'questions' && !playing.current) {
      read();
    }
  });
  let start = useCallback((g: Game) => setOpen({game: g, key: Date.now()}), []);
  // a game by its address: /games?play=odd (a shortcut, the assistant, a phone)
  let play = new URLSearchParams(loc.search).get('play');
  useEffect(() => {
    if (!hub || !play) {
      return;
    }
    let g = GAMES.find(x => x.id === play);
    play === 'turn' ? setOpen('turn') : play === 'name' ? setOpen('maker') : g && start(g);
    setParams({play: null}, {replace: true});
  }, [hub, play, start]);

  if (error && !hub) {
    return <ErrorNote error={error} onRetry={read} />;
  }
  if (!hub) {
    return <Loading />;
  }
  let {ai, town} = hub;
  let close = () => {
    setOpen(null);
    read();
  };
  let name = ai.name || 'your AI';
  let near = town.people.filter(p => p.waiting && p.question && p.known).sort((a, b) => a.waiting - b.waiting)[0];
  let shown = town.people.slice(0, SPOTS.length);
  let at = (id: number) => SPOTS[shown.findIndex(p => p.id === id)];
  let ready = GAMES.find(g => hub!.next[g.id]);
  return (
    <div className="gm">
      <div className="gm-head">
        <h1>Games</h1>
        <button type="button" aria-pressed={!quiet} onClick={() => {
          mute(!quiet);
          setQuiet(!quiet);
        }}>{quiet ? 'Sound off' : 'Sound on'}</button>
      </div>
      {town.people.some(p => p.waiting) && (
        <nav className="gm-stories" aria-label="Stories">
          {town.people.filter(p => p.waiting && p.question).slice(0, 12).map(p => (
            <button type="button" key={p.id} onClick={() => setOpen({story: p})}><span aria-hidden="true"><Ringed who={p} full={100} /></span>{p.name}<span className="fu-sr-only">{`: a story, ${n(p.waiting)} to look at`}</span></button>
          ))}
        </nav>
      )}
      <section className="gm-world" aria-label="What you’ve confirmed">
        <svg viewBox="0 0 100 100" preserveAspectRatio="none" aria-hidden="true">
          <path className="gm-hill" d="M0 34Q22 22 46 28T100 24V100H0Z" />
          <path className="gm-near" d="M0 60Q30 46 58 54T100 52V100H0Z" />
          {town.links.filter(l => at(l.a) && at(l.b)).map(l => {
            let [x, y] = at(l.a);
            let [u, v] = at(l.b);
            return <path key={l.link} className={l.known ? 'gm-road' : 'gm-road gm-maybe'} d={`M${x} ${y}Q${(x + u) / 2} ${Math.min(y, v) - 9} ${u} ${v}`} vectorEffect="non-scaling-stroke" />;
          })}
        </svg>
        <div className="gm-sky">
          <h2>{hub.finds ? `${n(hub.finds)} ${hub.finds === 1 ? 'find' : 'finds'} to confirm` : 'All confirmed'}</h2>
          <p>{ai.today.settled ? `${n(ai.today.settled)} settled today` : ai.knows ? `${n(ai.knows)} settled by you so far` : 'The most common comes first'}{hub.reading ? '. More are still being gathered.' : ''}</p>
        </div>
        <ul>
          {shown.map((p, i) => (
            <li key={p.id} className="gm-who" style={{left: `${SPOTS[i][0]}%`, top: `${SPOTS[i][1]}%`}}><Ringed who={p} />{p.name}<b>{share(p)}%</b></li>
          ))}
        </ul>
        <button type="button" className="gm-pal gm-mine" style={{width: 92 + (ai.size - 1) * 9}} aria-label={ai.name ? `${ai.name}, size ${ai.size} of ${ai.sizes}. Change its name and look` : 'Name your AI'} onClick={() => setOpen('maker')}>
          <Pal look={ai} full={fullness(ai)} />
        </button>
        <div className="gm-say gm-hubsay">
          {!ai.name ? <><span>I’m your AI. What’s my name?</span><button type="button" onClick={() => setOpen('maker')}>Name me</button></>
            : near ? <><span>{near.name} is {n(near.waiting)} {near.waiting === 1 ? 'find' : 'finds'} from done.</span><button type="button" onClick={() => setOpen({story: near})}>Finish</button></>
              : <><span>{ready ? (ai.next ? `${n(ai.next)} more and I grow.` : 'Teach me something?') : 'Nothing left to ask.'}</span>{ready && <button type="button" onClick={() => start(ready!)}>Play</button>}</>}
        </div>
      </section>
      <section className="gm-games" aria-label="Pick a game">
        {GAMES.map(g => {
          let q = hub!.next[g.id];
          return (
            <button type="button" key={g.id} disabled={!q} style={{'--g': g.colour, '--i': g.ink} as React.CSSProperties} onClick={() => start(g)}>
              <strong>{g.name}</strong>
              <span>{q ? (q.covers.finds > 1 ? `The next one settles ${n(q.covers.finds)}` : 'Ready') : 'All clear'}</span>
              <span className="gm-art" aria-hidden="true">{q && <g.Sketch q={q} town={town} />}</span>
            </button>
          );
        })}
      </section>
      <div className="gm-cols">
        <section>
          <h2>How often {name} is right</h2>
          <ul>
            {ai.right.map(r => (
              <li key={r.topic}><span>{TOPICS[r.topic]}</span><span className="gm-bar" aria-hidden="true"><i style={{width: `${r.right / Math.max(1, r.answered) * 100}%`}} /></span><b>{n(r.right)} of {n(r.answered)}</b></li>
            ))}
            {!ai.right.length && <li><span>Not known yet<small>Each answer you give says whether it was right.</small></span></li>}
            {hub.sure > 1 && <li><span>{ai.name || 'Your AI'} has {n(hub.sure)} it’s sure of<small>Its turn: you say which are wrong.</small></span><button type="button" onClick={() => setOpen('turn')}>Take a look</button></li>}
          </ul>
          {ai.better.slice(0, 3).map(b => (
            <p key={`${b.kind}${b.at}`} className="gm-sub">Grew by getting better at {b.kind}: {Math.round(b.was * 100)}% to {Math.round(b.now * 100)}% right on answers it hadn’t seen.</p>
          ))}
        </section>
        <section>
          <h2>Your answers</h2>
          <ul>
            {hub.said.map(a => (
              <li key={a.id}><span>{a.question} {a.value || WORDS[a.answer] || a.answer}<small>{where(a.settled, a.files)}</small></span>
                <button type="button" aria-label={`Undo: ${a.question} ${a.value || a.answer}`} onClick={() => undo({undo: a.id, settled: a.settled, files: a.files}).then(read, e => setError(e.message))}>Undo</button></li>
            ))}
            {!hub.said.length && <li><span>None yet<small>Each one can be undone from here, any time.</small></span></li>}
          </ul>
        </section>
      </div>
      <ErrorNote error={error} />
      {open === 'maker' ? <Maker ai={ai} onClose={close} />
        : open === 'turn' ? <Turn ai={ai} onClose={close} onAnswered={() => {}} />
          : open && 'story' in open ? <Story key={open.story.id} who={open.story} ai={ai} onClose={close} onAnswered={() => {}} />
            : open ? (
              <Round key={open.key} game={open.game} town={town} ai={ai} onClose={close}
                onAnswered={() => get<YourAi>('/api/your-ai').then(a => setHub(h => h && {...h, ai: a}), () => {})}
                onAnother={p => {
                  // (what's confirmed so far is what the next round starts from)
                  get<Town>('/api/questions/people').then(t => setHub(h => h && {...h, town: t}), () => {}).finally(() => (p ? setOpen({story: p}) : start((open as {game: Game}).game)));
                }} />
            ) : null}
    </div>
  );
}
