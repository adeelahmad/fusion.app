// Who speaks when, one row per person (the five who talk most, then everyone else; two speakers named as one person share a row), with the chapters marked
// and numbered along the top, the playhead, and a time axis. Click or use the arrow keys to move through it.
import {memo, useMemo, useRef} from 'react';
import {useFocusRing} from 'react-aria';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {clock} from '../../format';
import {personKey, usePalette} from '../../theme';
import type {Chapter} from './Chapters';

interface Props {
  turns: {label: string; t0: number; t1: number}[];
  duration: number;
  slots: Map<string, number>;
  names: Map<string, string>;
  chapters: Chapter[];
  time: number;
  onSeek: (t: number) => void;
}

const LEGEND = 132;

function tickStep(d: number) {
  for (let s of [15, 30, 60, 120, 300, 600, 900, 1200, 1800, 3600, 7200]) {
    if (d / s <= 6) {
      return s;
    }
  }
  return 14400;
}

export const Timeline = memo(function Timeline({turns, duration, slots, names, chapters, time, onSeek}: Props) {
  let pal = usePalette();
  let track = useRef<HTMLDivElement>(null);
  let {focusProps, isFocusVisible} = useFocusRing();
  let d = Math.max(duration, 1);
  let rows = useMemo(() => {
    // one row per person: speakers named as the same person (one voice the diarizer split in two) share it
    let lane = (label: string) => personKey(names.get(label) || label);
    let talk = new Map<string, number>();
    let first = new Map<string, string>();  // a row's first speaker label: its name and colour
    for (let t of turns) {
      let k = lane(t.label);
      talk.set(k, (talk.get(k) || 0) + (t.t1 - t.t0));
      if (!first.has(k)) {
        first.set(k, t.label);
      }
    }
    let order = [...talk.keys()].sort((a, b) => (talk.get(b) || 0) - (talk.get(a) || 0));
    let top = order.slice(0, 5);
    let out = top.map(k => {
      let label = first.get(k) || k;
      return {key: k, name: names.get(label) || label, color: pal.slot(slots.get(label) ?? 99),
        turns: turns.filter(t => lane(t.label) === k), seconds: talk.get(k) || 0};
    });
    if (order.length > 5) {
      let rest = new Set(order.slice(5));
      let others = turns.filter(t => rest.has(lane(t.label)));
      out.push({key: '__others', name: `Others (${rest.size})`, color: pal.slot(99), turns: others,
        seconds: others.reduce((n, t) => n + t.t1 - t.t0, 0)});
    }
    return out;
  }, [turns, names, slots, pal]);
  let step = tickStep(d);
  let ticks: number[] = [];
  for (let t = 0; t < d - step * 0.4; t += step) {
    ticks.push(t);
  }
  ticks.push(d);
  let pct = (t: number) => `${Math.min(100, Math.max(0, (t / d) * 100))}%`;
  let seekAt = (clientX: number) => {
    let r = track.current?.getBoundingClientRect();
    if (r && r.width > 0) {
      onSeek(Math.max(0, Math.min(d, ((clientX - r.left) / r.width) * d)));
    }
  };
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 4, userSelect: 'none'})}>
      <div className={style({display: 'flex'})}>
        <div style={{width: LEGEND, flexShrink: 0}} />
        <div className={style({position: 'relative', height: 16, flexGrow: 1})} aria-hidden>
          {chapters.map((c, i) => (
            <button key={i} type="button" tabIndex={-1} onClick={() => onSeek(c.t)} title={`${i + 1} · ${c.title} (${clock(c.t)})`}
              className={chapterNumber} style={{left: pct(c.t)}}>{i + 1}</button>
          ))}
        </div>
      </div>
      <div className={style({display: 'flex'})}>
        <div style={{width: LEGEND, flexShrink: 0}} className={style({display: 'flex', flexDirection: 'column', gap: 4})}>
          {rows.map(r => (
            <div key={r.key} className={style({height: 16, display: 'flex', alignItems: 'center', gap: 8, font: 'ui-xs', color: 'neutral', minWidth: 0})}
              title={`${r.name}: ${clock(r.seconds)}`}>
              <span aria-hidden style={{background: r.color, width: 10, height: 10, borderRadius: 2, flexShrink: 0}} />
              <span className={style({overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap'})}>{r.name}</span>
            </div>
          ))}
        </div>
        <div ref={track} {...focusProps}
          role="slider" tabIndex={0} aria-label="Position in the recording" aria-valuemin={0} aria-valuemax={Math.round(d)}
          aria-valuenow={Math.round(time)} aria-valuetext={clock(time)}
          onPointerDown={e => {
            (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
            seekAt(e.clientX);
          }}
          onPointerMove={e => {
            if (e.buttons === 1) {
              seekAt(e.clientX);
            }
          }}
          onKeyDown={e => {
            let by = e.key === 'ArrowLeft' ? -5 : e.key === 'ArrowRight' ? 5 : e.key === 'PageUp' ? -60 : e.key === 'PageDown' ? 60 : 0;
            if (by) {
              e.preventDefault();
              onSeek(Math.max(0, Math.min(d, time + by)));
            }
          }}
          className={trackStyle({isFocusVisible})} style={{height: Math.max(1, rows.length) * 20 - 4}}>
          {rows.map((r, i) => (
            <div key={r.key} className={style({position: 'absolute', insetX: 0, height: 16})} style={{top: i * 20}}>
              {r.turns.map((t, j) => (
                <span key={j} title={`${r.name} · ${clock(t.t0)}–${clock(t.t1)}`}
                  style={{position: 'absolute', left: pct(t.t0), width: `max(2px, ${((t.t1 - t.t0) / d) * 100}%)`, top: 3, height: 10,
                    background: r.color, borderRadius: 2}} />
              ))}
            </div>
          ))}
          {chapters.map((c, i) => (
            <span key={`c${i}`} aria-hidden style={{left: pct(c.t)}} className={style({position: 'absolute', top: 0, bottom: 0, width: 1, backgroundColor: 'gray-400'})} />
          ))}
          <span aria-hidden style={{left: pct(time)}} className={style({position: 'absolute', top: -4, bottom: -4, width: 2, backgroundColor: 'neutral', borderRadius: 'full'})} />
        </div>
      </div>
      <div className={style({display: 'flex'})}>
        <div style={{width: LEGEND, flexShrink: 0}} />
        <div className={style({position: 'relative', height: 16, flexGrow: 1, font: 'ui-xs', color: 'neutral-subdued'})} aria-hidden>
          {ticks.map((t, i) => (
            <span key={i} style={{left: pct(t), transform: i === 0 ? 'none' : i === ticks.length - 1 ? 'translateX(-100%)' : 'translateX(-50%)'}}
              className={style({position: 'absolute', top: 0, whiteSpace: 'nowrap'})}>{clock(t)}</span>
          ))}
        </div>
      </div>
    </div>
  );
});

const trackStyle = style({
  position: 'relative',
  flexGrow: 1,
  minHeight: 16,
  cursor: 'pointer',
  outlineStyle: {default: 'none', isFocusVisible: 'solid'},
  outlineColor: 'focus-ring',
  outlineWidth: 2,
  borderRadius: 'sm'
});

const chapterNumber = style({
  position: 'absolute',
  top: 0,
  transform: 'translateX(-50%)',
  font: 'ui-xs',
  fontWeight: 'bold',
  color: 'neutral-subdued',
  backgroundColor: 'transparent',
  borderWidth: 0,
  padding: 0,
  cursor: 'pointer'
});
