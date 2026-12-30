// The games' small sounds, made here rather than kept as files, and the one clip that plays at a time.
import {useEffect, useRef, useState} from 'react';
import {media, muted} from './model';
import type {Clip} from '../found/model';

let ac: AudioContext | null = null;
export function beep(pitch: number, long = 0.12, wait = 0) {
  if (muted()) {
    return;
  }
  try {
    ac ??= new AudioContext();
    let o = ac.createOscillator();
    let g = ac.createGain();
    let t = ac.currentTime + wait;
    o.type = 'triangle';
    o.frequency.value = pitch;
    g.gain.setValueAtTime(0.1, t);
    g.gain.exponentialRampToValueAtTime(0.001, t + long);
    o.connect(g).connect(ac.destination);
    o.start(t);
    o.stop(t + long);
  } catch {
    // (no sound here)
  }
}
/** Higher the further into the round. */
export const well = (step: number) => {
  beep(392 + step * 60);
  beep(588 + step * 80, 0.2, 0.08);
};
export const hmm = () => beep(300, 0.1);
export const tada = () => {
  beep(523, 0.15);
  beep(659, 0.15, 0.1);
  beep(784, 0.3, 0.2);
};

const LONGEST = 8;
let playing: {stop: () => void} | null = null;

/** Plays a clip's moment: whether it's on, how far it is (0 to 1), and what starts or stops it. */
export function useClip(c: Clip) {
  let [on, setOn] = useState(false);
  let [at, setAt] = useState(0);
  let [failed, setFailed] = useState(false);
  let el = useRef<HTMLAudioElement | null>(null);
  let stop = useRef(() => {});
  let from = c.t0 ?? 0;
  let to = Math.max(from + 0.6, Math.min(c.t1 ?? from + LONGEST, from + 30));
  stop.current = () => {
    el.current?.pause();
    setOn(false);
  };
  useEffect(() => () => {
    el.current?.pause();
    el.current = null;
  }, [c.ref, c.t0]);
  let toggle = () => {
    if (on) {
      stop.current();
      return;
    }
    playing?.stop();
    playing = {stop: () => stop.current()};
    let a = el.current ||= new Audio();
    a.src = `${media(c)}#t=${from},${to}`;
    a.ontimeupdate = () => {
      setAt(Math.min(1, Math.max(0, (a.currentTime - from) / (to - from))));
      if (a.currentTime >= to) {
        stop.current();
      }
    };
    a.onended = () => stop.current();
    a.onerror = () => {
      setFailed(true);
      stop.current();
    };
    setFailed(false);
    setOn(true);
    a.play().catch(() => stop.current());
  };
  return {on, at: on ? at : 0, failed, toggle};
}
