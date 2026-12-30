// Somebody as the games show them: the best of the pictures the person said are them, else the first letter.
import {useState} from 'react';
import type {Person} from './model';
import {share} from './model';

const TINTS = ['#FFB59E', '#FFE08A', '#A9E3CF', '#C3D0FF', '#FFC9DD', '#D8C8FF'];

export function Face({who, name}: {who?: Person | null; name: string}) {
  let [gone, setGone] = useState(false);
  let tint = TINTS[Array.from(name).reduce((a, c) => a + c.charCodeAt(0), 0) % TINTS.length];
  return who?.face && !gone
    ? <img className="gm-pic" src={who.face} alt="" draggable={false} onError={() => setGone(true)} />
    : <span className="gm-letter" style={{background: tint}} aria-hidden="true">{Array.from(name.trim())[0]?.toUpperCase() || '?'}</span>;
}

/** Somebody with a ring around them: how much of them is confirmed. */
export function Ringed({who, full}: {who: Person; full?: number}) {
  return <span className="gm-ring" style={{'--p': full ?? share(who)} as React.CSSProperties}><i><Face who={who} name={who.name} /></i></span>;
}
