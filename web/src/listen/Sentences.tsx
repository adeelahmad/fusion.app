// The words being heard: a paragraph for each speaker or line, and each sentence a button that plays from there. One
// Tab stop for all of it: the arrow keys move between sentences.
import {ReactNode, useEffect, useRef, useState} from 'react';
import './listen.css';

export interface Sentence {text: string; who?: string; para?: number}

export function Sentences({all, now, onPress, label}: {all: Sentence[]; now: number; onPress: (i: number) => void; label: string}) {
  let [focus, setFocus] = useState(0);
  let box = useRef<HTMLDivElement>(null);
  let at = Math.min(focus, all.length - 1);
  useEffect(() => {
    if (now < 0) {
      return;
    }
    setFocus(now);
    let el = box.current?.querySelector<HTMLElement>(`[data-i="${now}"]`);
    let b = box.current;
    if (el && b) {
      // (only the box scrolls, never the page under someone who is reading elsewhere)
      let top = el.offsetTop - b.offsetTop;
      if (top < b.scrollTop || top + el.offsetHeight > b.scrollTop + b.clientHeight) {
        b.scrollTo({top: Math.max(0, top - b.clientHeight / 3)});
      }
    }
  }, [now]);
  let move = (to: number) => {
    let i = Math.max(0, Math.min(all.length - 1, to));
    setFocus(i);
    box.current?.querySelector<HTMLElement>(`[data-i="${i}"]`)?.focus();
  };
  let paras: {who?: string; name?: string; key: number; items: ReactNode[]}[] = [];
  all.forEach((s, i) => {
    let last = paras[paras.length - 1];
    let before = all[i - 1];
    if (!last || before.para !== s.para || before.who !== s.who) {
      last = {who: s.who, name: s.who && (!before || before.who !== s.who) ? s.who : undefined, key: i, items: []};
      paras.push(last);
    }
    last.items.push(
      <button key={i} type="button" data-i={i} tabIndex={i === at ? 0 : -1} aria-current={i === now || undefined} onClick={() => onPress(i)}
        onFocus={() => setFocus(i)}>{s.text}</button>, ' ');
  });
  return (
    <div className="fu-said" role="group" aria-label={label} dir="auto" ref={box} onKeyDown={e => {
      let step = {ArrowDown: 1, ArrowRight: 1, ArrowUp: -1, ArrowLeft: -1}[e.key];
      if (step) {
        e.preventDefault();
        move(at + step);
      } else if (e.key === 'Home' || e.key === 'End') {
        e.preventDefault();
        move(e.key === 'Home' ? 0 : all.length - 1);
      }
    }}>
      {paras.map(p => <p key={p.key} dir="auto">{p.name && <b>{p.name}</b>}{p.items}</p>)}
    </div>
  );
}

export const SPEEDS = [0.75, 1, 1.25, 1.5, 1.75, 2];
