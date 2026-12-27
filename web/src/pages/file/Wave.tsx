// The recording's player as a waveform (under the video for a video), with the people in it along the bottom at
// the times they're in it, the way comments sit on a music site's waveform: a person's face where Fusion has one
// (a face found on the video's keyframes, or the face of the person whose voice it is), else a round badge with
// their first letter in their speaker colour. Hover says who and when; a click plays from there.
// Who comes from the speakers (voices and voiceprints) and the faces matched on keyframes (GET /api/files/{id}/people);
// the waveform's peaks are worked out once and kept (GET /api/files/{id}/peaks), from the copy in a store when the
// file isn't here.
import {useEffect, useMemo, useRef, useState} from 'react';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {useApi} from '../../api';
import {clock} from '../../format';
import {personKey, usePalette} from '../../theme';
import {Waveform} from '../../components/Waveform';

export interface OnTimeline {
  faces: {t: number; person: string | null; group: number | null; image: string | null; id: number}[];
  voices: Record<string, string | null>;
}

export interface Marker {
  t: number;
  key: string;          // who: the same person has the same key
  name: string;
  image: string | null;
  color: string;
  how: 'voice' | 'face' | 'both';
}

interface Props {
  fileId: number;
  tick: number;
  duration: number;
  turns: {label: string; t0: number; t1: number}[];
  slots: Map<string, number>;
  names: Map<string, string>;
  time: number;
  audio: HTMLMediaElement | null;
  playing: boolean;
  onSeek: (t: number) => void;
}

/** A speaker's label the way people say it: SPEAKER_00 is "Speaker 1". */
export function display(label: string) {
  let m = /^SPEAKER_(\d+)$/i.exec(label);
  return m ? `Speaker ${Number(m[1]) + 1}` : label;
}

/** What goes in a badge without a face: the first letter of the name (the number of an unnamed speaker). */
export function initial(name: string) {
  let m = /^Speaker (\d+)$/.exec(name);
  if (m) {
    return m[1];
  }
  let c = [...name.trim()].find(ch => /\p{L}|\p{N}/u.test(ch));
  return c ? c.toUpperCase() : '?';
}

const SAME_STRETCH = 30;   // seconds: the same person heard or seen again within this is the same appearance
const MERGE_WITHIN = 3;    // seconds: a face and that person's voice this close are one marker

/** The markers: where each person starts speaking, and again at most every SAME_STRETCH while they keep talking; and
 * where their face shows and hadn't for SAME_STRETCH; a face and the same person's voice together
 * are one. A conversation going back and forth isn't a badge at every turn: the bars' colours show that. */
export function markers(turns: Props['turns'], names: Map<string, string>, slots: Map<string, number>, people: OnTimeline | null,
  slot: (i: number) => string): Marker[] {
  let out: Marker[] = [];
  let sorted = [...turns].sort((a, b) => a.t0 - b.t0);
  let lastHeard = new Map<string, number>();  // person (or unnamed speaker label): when their last marker was
  for (let tr of sorted) {
    let who = personKey(names.get(tr.label) || tr.label);
    let last = lastHeard.get(who);
    if (last == null || tr.t0 - last > SAME_STRETCH) {
      lastHeard.set(who, tr.t0);
      let name = display(names.get(tr.label) || tr.label);
      let voice = names.get(tr.label);
      out.push({t: tr.t0, key: voice && voice !== tr.label ? `p:${voice.toLowerCase()}` : `s:${tr.label}`, name,
        image: (voice && people?.voices[voice]) || null, color: slot(slots.get(tr.label) ?? 99), how: 'voice'});
    }
  }
  let colorOf = new Map(out.map(m => [m.key, m.color]));
  let seen = new Map<string, number>();
  for (let f of people?.faces || []) {
    let key = f.person ? `p:${f.person.toLowerCase()}` : f.group != null ? `g:${f.group}` : `f:${f.id}`;
    let last = seen.get(key);
    seen.set(key, f.t);
    if (last != null && f.t - last <= SAME_STRETCH) {
      continue;
    }
    let voiced = out.find(m => m.key === key && m.how === 'voice' && Math.abs(m.t - f.t) <= MERGE_WITHIN);
    if (voiced) {
      voiced.how = 'both';
      voiced.image = f.image || voiced.image;
      continue;
    }
    out.push({t: f.t, key, name: f.person || 'Someone not named yet', image: f.image, color: colorOf.get(key) || slot(99), how: 'face'});
  }
  return out.sort((a, b) => a.t - b.t);
}

const SIZE = 24;

/** Markers laid out on two rows across `width` pixels: one that would cover another goes on the second row, and
 * where both rows are taken it's left out (the count says how many). */
export function layout(ms: Marker[], duration: number, width: number) {
  let ends = [-Infinity, -Infinity];
  let placed: (Marker & {x: number; row: number})[] = [];
  let hidden = 0;
  for (let m of ms) {
    let x = Math.max(SIZE / 2, Math.min(width - SIZE / 2, duration ? (m.t / duration) * width : 0));  // whole, at both ends too
    let row = ends.findIndex(e => x - e >= SIZE + 6);
    if (row < 0) {
      hidden++;
      continue;
    }
    ends[row] = x;
    placed.push({...m, x, row});
  }
  return {placed, hidden};
}

export function PlayerWave({fileId, tick, duration, turns, slots, names, time, audio, playing, onSeek}: Props) {
  let pal = usePalette();
  let peaks = useApi<{n: number; peaks: number[]; duration: number | null}>(`/api/files/${fileId}/peaks?n=1600`);
  let people = useApi<OnTimeline>(`/api/files/${fileId}/people?v=${tick}`);
  let box = useRef<HTMLDivElement>(null);
  let [width, setWidth] = useState(0);
  let [hover, setHover] = useState<(Marker & {x: number}) | null>(null);
  useEffect(() => {
    let el = box.current;
    if (!el) {
      return;
    }
    let ro = new ResizeObserver(([e]) => setWidth(Math.floor(e.contentRect.width)));
    ro.observe(el);
    return () => ro.disconnect();
  }, []);
  let all = useMemo(() => markers(turns, names, slots, people.data ?? null, pal.slot), [turns, names, slots, people.data, pal]);
  let {placed, hidden} = useMemo(() => layout(all, duration, width), [all, duration, width]);
  // the marker playing now: the last one started (its badge is ringed)
  let now = -1;
  for (let i = 0; i < placed.length && placed[i].t <= time; i++) {
    now = i;
  }
  let flat = useMemo(() => new Array(400).fill(10), []);
  let got = peaks.data?.peaks?.length ? peaks.data.peaks : null;
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 4})}>
      <div className={style({position: 'relative'})}>
        <Waveform peaks={got || flat} duration={duration} turns={turns} slots={slots} names={names} time={time}
          audio={audio as HTMLAudioElement | null} playing={playing} onSeek={onSeek} height={88} />
        {!got && (
          <span className={style({position: 'absolute', top: 4, insetStart: 4, font: 'ui-xs', color: 'neutral-subdued', pointerEvents: 'none'})}>
            {peaks.loading ? 'Drawing the waveform…' : "The waveform can't be drawn (the recording isn't here, or there's no ffmpeg)"}
          </span>
        )}
      </div>
      <div ref={box} role="group" aria-label="People in the recording"
        className={style({position: 'relative', width: 'full'})} style={{height: placed.some(p => p.row === 1) ? SIZE * 2 + 4 : SIZE + 2}}>
        {placed.map((m, i) => (
          <button key={`${m.key}@${m.t}`} type="button" className="fu-pmark" data-on={i === now || undefined}
            aria-label={`${m.name} at ${clock(m.t)}: play from there`}
            style={{left: m.x - SIZE / 2, top: m.row * (SIZE + 4), width: SIZE, height: SIZE, background: m.image ? undefined : m.color,
              borderColor: m.color, zIndex: hover?.t === m.t ? 3 : 1}}
            onPointerEnter={() => setHover(m)} onPointerLeave={() => setHover(h => (h === m ? null : h))}
            onFocus={() => setHover(m)} onBlur={() => setHover(null)}
            onClick={() => onSeek(Math.max(0, m.t - 0.2))}>
            {m.image ? <img src={m.image} alt="" loading="lazy" draggable={false} /> : <span aria-hidden>{initial(m.name)}</span>}
          </button>
        ))}
        {hover && (
          <div role="tooltip" className="fu-pmark-tip" style={{left: Math.min(Math.max(0, hover.x - 70), Math.max(0, width - 180)), top: SIZE * 2 + 8}}>
            {hover.image && <img src={hover.image} alt="" />}
            <span>
              <strong>{hover.name}</strong>
              <span className={style({display: 'block', color: 'gray-400'})}>
                {`${clock(hover.t)} · ${hover.how === 'face' ? 'face seen' : hover.how === 'both' ? 'seen and heard' : 'speaking'}`}
              </span>
            </span>
          </div>
        )}
        {hidden > 0 && (
          <span className={style({position: 'absolute', insetEnd: 0, top: 0, font: 'ui-xs', color: 'neutral-subdued'})}
            title="Too close together to show at this width: widen the window to see them">{`+${hidden}`}</span>
        )}
      </div>
    </div>
  );
}
