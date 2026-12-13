// The recording's waveform, coloured by who is speaking (SoundCloud-style bars), with the speaker lanes
// (diarization: one row per speaker, a block wherever they talk) underneath. Click or drag to seek;
// arrow keys move 5 seconds.
import {useCallback, useEffect, useMemo, useRef, useState} from 'react';
import {useFocusRing} from 'react-aria';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {clock} from '../format';
import {usePalette} from '../theme';

export interface Turn {
  label: string;
  t0: number;
  t1: number;
}

interface Props {
  peaks: number[];
  duration: number;
  turns: Turn[];
  slots: Map<string, number>;
  names: Map<string, string>;
  time: number;
  audio?: HTMLAudioElement | null;
  playing?: boolean;
  onSeek: (t: number) => void;
  height?: number;
  marks?: number[];           // moments to point at (search matches, selected lines)
}

const waveStyle = style({position: 'relative', width: 'full', cursor: 'pointer', outlineStyle: {default: 'none', isFocusVisible: 'solid'}, outlineColor: 'focus-ring', outlineWidth: 2, outlineOffset: 2, borderRadius: 'sm', touchAction: 'none'});

function turnAt(turns: Turn[], t: number): Turn | null {
  let lo = 0;
  let hi = turns.length - 1;
  while (lo <= hi) {
    let mid = (lo + hi) >> 1;
    let tr = turns[mid];
    if (t < tr.t0) {
      hi = mid - 1;
    } else if (t > tr.t1) {
      lo = mid + 1;
    } else {
      return tr;
    }
  }
  return null;
}

function useWidth(ref: React.RefObject<HTMLElement | null>) {
  let [width, setWidth] = useState(0);
  useEffect(() => {
    let el = ref.current;
    if (!el) {
      return;
    }
    let ro = new ResizeObserver(entries => setWidth(Math.floor(entries[0].contentRect.width)));
    ro.observe(el);
    setWidth(Math.floor(el.getBoundingClientRect().width));
    return () => ro.disconnect();
  }, [ref]);
  return width;
}

export function Waveform({peaks, duration, turns, slots, names, time, audio, playing, onSeek, height = 112, marks}: Props) {
  let wrap = useRef<HTMLDivElement>(null);
  let canvas = useRef<HTMLCanvasElement>(null);
  let width = useWidth(wrap);
  let pal = usePalette();
  let [hover, setHover] = useState<{x: number; t: number} | null>(null);
  let dragging = useRef(false);
  let sorted = useMemo(() => [...turns].sort((a, b) => a.t0 - b.t0), [turns]);
  let {isFocusVisible, focusProps} = useFocusRing();

  let draw = useCallback((now: number) => {
    let c = canvas.current;
    if (!c || !width) {
      return;
    }
    let dpr = window.devicePixelRatio || 1;
    if (c.width !== width * dpr || c.height !== height * dpr) {
      c.width = width * dpr;
      c.height = height * dpr;
    }
    let g = c.getContext('2d')!;
    g.setTransform(dpr, 0, 0, dpr, 0, 0);
    g.clearRect(0, 0, width, height);
    let bar = 2;
    let gap = 1;
    let n = Math.max(1, Math.floor(width / (bar + gap)));
    let top = Math.round(height * 0.68);       // bars above the line, a quieter reflection below
    let bottom = height - top - 1;
    let played = duration ? now / duration : 0;
    for (let i = 0; i < n; i++) {
      let f0 = i / n;
      let p0 = Math.floor(f0 * peaks.length);
      let p1 = Math.max(p0 + 1, Math.floor(((i + 1) / n) * peaks.length));
      let v = 0;
      for (let j = p0; j < p1 && j < peaks.length; j++) {
        v = Math.max(v, peaks[j]);
      }
      let amp = Math.max(0.04, v / 255);
      let t = (f0 + 0.5 / n) * duration;
      let tr = turnAt(sorted, t);
      let color = tr ? pal.slot(slots.get(tr.label) ?? 99) : pal.ink.track;
      let x = i * (bar + gap);
      let past = f0 <= played;
      g.globalAlpha = past ? 1 : 0.42;
      g.fillStyle = color;
      let h = Math.max(1, amp * (top - 4));
      g.beginPath();
      g.roundRect(x, top - h, bar, h, [1, 1, 0, 0]);
      g.fill();
      g.globalAlpha = past ? 0.35 : 0.16;
      let r = Math.max(1, amp * (bottom - 2));
      g.fillRect(x, top + 1, bar, r);
    }
    g.globalAlpha = 1;
    if (marks?.length && duration) {
      g.fillStyle = pal.ink.primary;
      for (let m of marks) {
        let x = (m / duration) * width;
        g.beginPath();
        g.moveTo(x - 4, 0);
        g.lineTo(x + 4, 0);
        g.lineTo(x, 6);
        g.closePath();
        g.fill();
      }
    }
    if (duration) {
      let x = Math.round((now / duration) * width);
      g.fillStyle = pal.ink.primary;
      g.fillRect(x - 1, 0, 2, height);
    }
  }, [width, height, peaks, duration, sorted, slots, pal, marks]);

  useEffect(() => {
    draw(time);
  }, [draw, time]);

  useEffect(() => {
    if (!playing || !audio) {
      return;
    }
    let raf = 0;
    let loop = () => {
      draw(audio.currentTime);
      raf = requestAnimationFrame(loop);
    };
    raf = requestAnimationFrame(loop);
    return () => cancelAnimationFrame(raf);
  }, [playing, audio, draw]);

  let at = (clientX: number) => {
    let r = wrap.current!.getBoundingClientRect();
    let x = Math.max(0, Math.min(r.width, clientX - r.left));
    return {x, t: duration ? (x / r.width) * duration : 0};
  };

  let hoverTurn = hover ? turnAt(sorted, hover.t) : null;

  return (
    <div
      ref={wrap}
      role="slider"
      tabIndex={0}
      aria-label="Waveform: position in the recording"
      aria-valuemin={0}
      aria-valuemax={Math.round(duration)}
      aria-valuenow={Math.round(time)}
      aria-valuetext={`${clock(time)} of ${clock(duration)}`}
      {...focusProps}
      className={waveStyle({isFocusVisible})}
      style={{height}}
      onKeyDown={e => {
        if (e.key === 'ArrowRight' || e.key === 'ArrowLeft') {
          e.preventDefault();
          onSeek(Math.max(0, Math.min(duration, time + (e.key === 'ArrowRight' ? 5 : -5))));
        } else if (e.key === 'Home') {
          e.preventDefault();
          onSeek(0);
        }
      }}
      onPointerDown={e => {
        dragging.current = true;
        (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
        onSeek(at(e.clientX).t);
      }}
      onPointerMove={e => {
        let a = at(e.clientX);
        setHover(a);
        if (dragging.current) {
          onSeek(a.t);
        }
      }}
      onPointerUp={() => {
        dragging.current = false;
      }}
      onPointerLeave={() => setHover(null)}>
      <canvas ref={canvas} style={{width: '100%', height: '100%', display: 'block'}} aria-hidden />
      {hover && (
        <div
          className={style({position: 'absolute', top: -8, translateY: '-100%', paddingX: 8, paddingY: 4, borderRadius: 'default', backgroundColor: 'neutral', color: 'gray-25', font: 'ui-sm', whiteSpace: 'nowrap', pointerEvents: 'none', zIndex: 2})}
          style={{left: Math.min(Math.max(0, hover.x - 40), Math.max(0, width - 140))}}>
          <strong>{clock(hover.t)}</strong>
          {hoverTurn && <span> · {names.get(hoverTurn.label) || hoverTurn.label}</span>}
        </div>
      )}
    </div>
  );
}

/** Diarization: one lane per speaker, a block wherever they speak. Clicking a block plays from there. */
export function SpeakerLanes({turns, duration, slots, names, time, onSeek}: {
  turns: Turn[];
  duration: number;
  slots: Map<string, number>;
  names: Map<string, string>;
  time: number;
  onSeek: (t: number) => void;
}) {
  let pal = usePalette();
  let labels = useMemo(() => [...slots.keys()], [slots]);
  let talk = useMemo(() => {
    let m = new Map<string, number>();
    for (let t of turns) {
      m.set(t.label, (m.get(t.label) || 0) + (t.t1 - t.t0));
    }
    return m;
  }, [turns]);
  if (!duration || !labels.length) {
    return null;
  }
  return (
    <div className={style({display: 'grid', gridTemplateColumns: ['minmax(96px, max-content)', '1fr', 'auto'], columnGap: 12, rowGap: 8, alignItems: 'center'})} role="group" aria-label="Who speaks when">
      {labels.map(label => {
        let color = pal.slot(slots.get(label) ?? 99);
        let mine = turns.filter(t => t.label === label);
        return (
          <div key={label} className={style({display: 'contents'})}>
            <div className={style({display: 'flex', alignItems: 'center', gap: 8, font: 'ui-sm', minWidth: 0})}>
              <span aria-hidden style={{background: color}} className={style({width: 12, height: 4, borderRadius: 'full', flexShrink: 0})} />
              <span className={style({truncate: true})}>{names.get(label) || label}</span>
            </div>
            <div className={style({position: 'relative', height: 12, backgroundColor: 'gray-100', borderRadius: 'sm', overflow: 'hidden'})}>
              {mine.map((t, i) => (
                <button
                  key={i}
                  type="button"
                  aria-label={`${names.get(label) || label} at ${clock(t.t0)}`}
                  title={`${names.get(label) || label}: ${clock(t.t0)}–${clock(t.t1)}`}
                  onClick={() => onSeek(t.t0)}
                  className={style({position: 'absolute', top: 0, bottom: 0, padding: 0, borderWidth: 0, cursor: 'pointer', minWidth: 2})}
                  style={{left: `${(t.t0 / duration) * 100}%`, width: `${Math.max(0.15, ((t.t1 - t.t0) / duration) * 100)}%`, background: color}} />
              ))}
              <div aria-hidden className={style({position: 'absolute', top: 0, bottom: 0, width: 2, backgroundColor: 'neutral', pointerEvents: 'none'})} style={{left: `${(time / duration) * 100}%`}} />
            </div>
            <span className={style({font: 'code-xs', color: 'neutral-subdued', whiteSpace: 'nowrap'})}>{clock(talk.get(label) || 0)}</span>
          </div>
        );
      })}
    </div>
  );
}

/** A small waveform for a list row, with ticks where the search matched; clicking a tick plays from there. */
export function MiniWave({peaks, duration, marks, onPlay, width = 180, height = 28, label}: {
  peaks: number[] | null;
  duration: number | null;
  marks: number[];
  onPlay: (t: number) => void;
  width?: number;
  height?: number;
  label: string;
}) {
  let canvas = useRef<HTMLCanvasElement>(null);
  let pal = usePalette();
  useEffect(() => {
    let c = canvas.current;
    if (!c) {
      return;
    }
    let dpr = window.devicePixelRatio || 1;
    c.width = width * dpr;
    c.height = height * dpr;
    let g = c.getContext('2d')!;
    g.setTransform(dpr, 0, 0, dpr, 0, 0);
    g.clearRect(0, 0, width, height);
    let mid = height / 2;
    if (peaks?.length) {
      let n = Math.floor(width / 3);
      g.fillStyle = pal.ink.track;
      for (let i = 0; i < n; i++) {
        let p = peaks[Math.floor((i / n) * peaks.length)] / 255;
        let h = Math.max(1, p * (height - 6));
        g.fillRect(i * 3, mid - h / 2, 2, h);
      }
    } else {
      g.fillStyle = pal.ink.grid;
      g.fillRect(0, mid - 1, width, 2);
    }
    if (duration) {
      g.fillStyle = pal.slot(0);
      for (let m of marks) {
        let x = Math.round((m / duration) * (width - 2));
        g.fillRect(x, 1, 2, height - 2);
      }
    }
  }, [peaks, duration, marks, pal, width, height]);
  return (
    <div className={style({position: 'relative', flexShrink: 0})} style={{width, height}}>
      <canvas ref={canvas} style={{width, height, display: 'block'}} aria-hidden />
      {duration ? marks.map((m, i) => (
        <button
          key={i}
          type="button"
          aria-label={`Play ${label} from ${clock(m)}`}
          title={`Play from ${clock(m)}`}
          onClick={e => {
            e.stopPropagation();
            onPlay(m);
          }}
          className={style({position: 'absolute', top: 0, bottom: 0, width: 12, marginStart: -4, padding: 0, borderWidth: 0, backgroundColor: 'transparent', cursor: 'pointer'})}
          style={{left: `${(m / duration) * 100}%`}} />
      )) : null}
    </div>
  );
}
