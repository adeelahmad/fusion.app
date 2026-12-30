// Connect: something Fusion read about two people or places. Draw the line to who it's about, or tap the two; somebody
// else than Fusion thought is an answer too.
import {useMemo, useRef, useState} from 'react';
import type {End, Question} from '../found/model';
import type {Game, Person, Play, Town} from './model';
import {from, settledIt, unsure} from './model';
import {ClipView, Words} from './Clip';
import {Face} from './Face';
import {Key} from './Round';
import {beep} from './sound';

interface Node {id: number; name: string; who: Person | null; x: number; y: number}

/** The end that's asked for, and the one it's linked to. */
function sides(q: Question): {asked: End; other: End; first: boolean} {
  let {a, b} = q.link!;
  let second = a.person == null && b.person != null;
  return second ? {asked: b, other: a, first: false} : {asked: a, other: b, first: true};
}

const SPOTS: [number, number][] = [[17, 24], [50, 14], [83, 24], [17, 76], [83, 76]];

function board(q: Question, town: Town): Node[] {
  let {asked, other} = sides(q);
  let person = (e: End) => town.people.find(p => p.id === e.person) || null;
  let turn = q.link!.a.id * 7 + q.link!.b.id * 3;
  // (only somebody the graph knows can be in a link)
  let more = asked.person == null ? [] : town.people.filter(p => p.thing != null && p.id !== asked.person && p.id !== other.person).slice(0, 4);
  let round: Omit<Node, 'x' | 'y'>[] = [{id: asked.id, name: asked.name, who: person(asked)}, ...more.map(p => ({id: p.thing!, name: p.name, who: p}))];
  round.sort((a, b) => a.name.localeCompare(b.name));
  return [
    {id: other.id, name: other.name, who: person(other), x: 50, y: 50},
    ...round.map((e, i) => {
      let [x, y] = SPOTS[(i + turn) % SPOTS.length];
      return {...e, x, y};
    })
  ];
}

function Board({q, town, move, tell}: Play) {
  let {asked, other, first} = sides(q);
  // (some links are written without their verb: “parent of”)
  let what = q.link!.what.replace(/^(\p{L}+ of)$/iu, 'is the $1');
  let nodes = useMemo(() => board(q, town), [q, town]);
  let at = useRef<HTMLDivElement>(null);
  let down = useRef<Node | null>(null);
  let [pick, setPick] = useState<Node | null>(null);
  let [one, setOne] = useState<Node | null>(null);
  let [wire, setWire] = useState<[number, number, number, number] | null>(null);
  let [how, setHow] = useState<string | null>(null);
  let centre = nodes[0];
  let find = (id?: string) => nodes.find(n => String(n.id) === id) || null;

  let join = (a: Node, b: Node) => {
    let end = a === centre ? b : b === centre ? a : null;
    if (!end || a === b) {
      setWire(null);
      setOne(null);
      tell(`Draw it to ${other.name}.`);
      return;
    }
    beep(520, 0.1);
    setOne(null);
    setPick(end);
    setWire([centre.x, centre.y, end.x, end.y]);
  };
  let tap = (n: Node) => {
    if (!one) {
      // (a tap on somebody is enough: there's one place the line can go)
      n === centre ? setOne(n) : join(centre, n);
    } else {
      join(one, n);
    }
  };
  let says = (p: string) => (first ? <>{p} <u>{what}</u> {other.name}</> : <>{other.name} <u>{what}</u> {p}</>);
  let save = (as?: string) => {
    if (!pick) {
      return;
    }
    let same = pick.id === asked.id;
    let link = first ? `${pick.name} ${as || what} ${other.name}` : `${other.name} ${as || what} ${pick.name}`;
    if (same && !as) {
      move({says: {answer: 'yes'}, words: link, then: (k, f) => `I thought so too. ${settledIt(k, f)}`, mood: 'yes'});
    } else {
      move({says: {answer: 'other', value: as, who: same ? undefined : pick.id}, words: link, mood: 'no',
        then: () => (same ? 'So that’s how they’re linked. Fixed.' : `I thought it was ${asked.name}. Fixed.`)});
    }
  };
  return (
    <>
      <h2>{first ? `Who ${what} ${other.name}?` : `${other.name} ${what} who?`}</h2>
      <div className="gm-said">
        {q.clip.kind === 'sound' && <span className="gm-small"><ClipView clip={{...q.clip, text: null}} /></span>}
        <p className="gm-sub">{q.clip.text && <>“<Words clip={q.clip} />”<br /></>}{from(q.clip)}</p>
      </div>
      <div className="gm-board" ref={at}
        onPointerDown={e => {
          down.current = find((e.target as HTMLElement).closest<HTMLElement>('[data-n]')?.dataset.n);
        }}
        onPointerMove={e => {
          let r = at.current?.getBoundingClientRect();
          if (down.current && r && e.buttons) {
            setPick(null);
            setWire([down.current.x, down.current.y, (e.clientX - r.left) / r.width * 100, (e.clientY - r.top) / r.height * 100]);
          }
        }}
        onPointerUp={e => {
          let a = down.current;
          down.current = null;
          let b = find(document.elementFromPoint(e.clientX, e.clientY)?.closest<HTMLElement>('[data-n]')?.dataset.n);
          if (a && b && a !== b) {
            join(a, b);
          } else if (a && !b) {
            setWire(null);
          }
        }}
        onPointerCancel={() => {
          down.current = null;
          setWire(null);
        }}>
        <svg viewBox="0 0 100 100" preserveAspectRatio="none" aria-hidden="true">
          {wire && <line x1={wire[0]} y1={wire[1]} x2={wire[2]} y2={wire[3]} className={pick ? 'gm-firm' : ''} vectorEffect="non-scaling-stroke" />}
        </svg>
        {nodes.map((n, i) => (
          <button type="button" key={n.id} data-n={n.id} data-k={i ? String(i) : undefined} aria-pressed={n === pick || n === one}
            className={n === centre ? 'gm-node gm-centre' : 'gm-node'} style={{left: `${n.x}%`, top: `${n.y}%`}} onClick={() => tap(n)}>
            <i><Face who={n.who} name={n.name} /></i>{n.name}
          </button>
        ))}
      </div>
      {how != null ? (
        <form className="gm-acts" onSubmit={e => {
          e.preventDefault();
          if (how!.trim()) {
            save(how!.trim());
          }
        }}>
          <input value={how} onChange={e => setHow(e.target.value)} placeholder="is married to, works at…" aria-label={`How ${pick?.name} and ${other.name} are linked`} autoComplete="off" autoFocus />
          <button type="submit" disabled={!how.trim()}>Save</button>
        </form>
      ) : pick ? (
        <div className="gm-acts">
          <button type="button" data-k="Enter" onClick={() => save()}>{says(pick.name)}</button>
          <button type="button" className="gm-quiet" onClick={() => setHow('')}>Linked another way</button>
        </div>
      ) : null}
      <div className="gm-acts">
        <button type="button" className="gm-quiet" data-k="n" onClick={() => move({says: {answer: 'no'}, words: 'Not linked', then: () => 'I’ll keep those two apart.', mood: 'no'})}>They’re not linked<Key k="N" /></button>
        <button type="button" className="gm-quiet" data-k="ArrowUp" onClick={() => move(unsure)}>Not sure<Key k="↑" /></button>
      </div>
    </>
  );
}

export const connect: Game = {
  id: 'connect', name: 'Connect', how: 'Draw a line to who it’s about, or tap them.', colour: '#B79CFF', ink: '#1B0F3D',
  ask: 'n=20&ask=link', fits: q => !!q.link, Board,
  Sketch: ({q, town}) => {
    let {a, b} = q.link!;
    return <span className="gm-link"><i><Face who={town.people.find(p => p.id === a.person)} name={a.name} /></i><b /><i><Face who={town.people.find(p => p.id === b.person)} name={b.name} /></i></span>;
  }
};
