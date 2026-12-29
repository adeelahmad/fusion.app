// Pressing on things in a video (ADR-179): play to a picture that shows them, press on each or draw a box round it,
// and say what to do with them. The copy is made by the `video-spotlight` workflow.
import {useRef, useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {Slider} from '@react-spectrum/s2/Slider';
import {Text} from '@react-spectrum/s2/Text';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {clock} from '../../format';

export interface Mark {t: number; places?: [number, number, boolean][]; box?: [number, number, number, number]}
export interface Spot {marks: Mark[]; how: string; size: string}
export const NO_SPOT: Spot = {marks: [], how: 'blur', size: 'quick'};

const HOWS: [string, string][] = [['blur', 'Blur it'], ['highlight', 'Dim everything else'], ['blur_rest', 'Blur everything else'], ['black', 'Only it, on black'], ['green', 'Only it, on green, for another video app']];
const muted = style({font: 'body-sm', color: 'neutral-subdued', margin: 0});
const row = style({display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap'});

export function Press({src, value, onChange}: {src: string; value: Spot; onChange: (s: Spot) => void}) {
  let video = useRef<HTMLVideoElement>(null);
  let [at, setAt] = useState(0);
  let [long, setLong] = useState(0);
  let [bad, setBad] = useState(false);
  let [drawn, setDrawn] = useState<[number, number, number, number] | null>(null);
  let {marks} = value;
  let place = (e: React.PointerEvent<HTMLElement>): [number, number] => {
    let r = e.currentTarget.getBoundingClientRect();
    let part = (v: number) => Math.round(Math.min(1, Math.max(0, v)) * 10000) / 10000;
    return [part((e.clientX - r.left) / r.width), part((e.clientY - r.top) / r.height)];
  };
  let go = (t: number) => {
    let v = video.current;
    if (v) {
      v.pause();
      v.currentTime = t;
      setAt(t);
    }
  };
  let add = (m: Omit<Mark, 't'>) => {
    let v = video.current;
    if (v && marks.length < 5) {
      v.pause();
      onChange({...value, marks: [...marks, {t: Math.round(v.currentTime * 1000) / 1000, ...m}]});
    }
  };
  let near = (m: Mark) => Math.abs(m.t - at) < 0.05;
  let pct = (n: number) => `${n * 100}%`;
  return (
    <>
      <p className={muted}>Go to a picture that shows it well, then press on the middle of it, or draw a box round it. Up to five things.</p>
      <div className={style({position: 'relative', width: 'full', overflow: 'hidden', borderRadius: 'default'})} style={{cursor: 'crosshair', touchAction: 'none', background: '#000'}}
        onPointerDown={e => {
          e.currentTarget.setPointerCapture(e.pointerId);
          video.current?.pause();
          let [x, y] = place(e);
          setDrawn([x, y, x, y]);
        }}
        onPointerMove={e => {
          if (drawn) {
            let [x, y] = place(e);
            setDrawn([drawn[0], drawn[1], x, y]);
          }
        }}
        onPointerCancel={() => setDrawn(null)}
        onPointerUp={() => {
          if (!drawn) {
            return;
          }
          let [x, y, x2, y2] = drawn;
          setDrawn(null);
          if (Math.abs(x - x2) > 0.03 && Math.abs(y - y2) > 0.03) {
            add({box: [Math.min(x, x2), Math.min(y, y2), Math.abs(x - x2), Math.abs(y - y2)]});
          } else {
            add({places: [[x, y, true]]});
          }
        }}>
        <video ref={video} src={src} muted playsInline preload="auto" aria-label="The video to press on" onError={() => setBad(true)}
          onLoadedMetadata={e => setLong(e.currentTarget.duration || 0)} onTimeUpdate={e => setAt(e.currentTarget.currentTime)} style={{display: 'block', width: '100%'}} />
        {marks.map((m, n) => near(m) && (m.box
          ? <i key={n} aria-hidden style={{position: 'absolute', left: pct(m.box[0]), top: pct(m.box[1]), width: pct(m.box[2]), height: pct(m.box[3]), border: '2px solid #fff', outline: '1px solid #000'}} />
          : m.places!.map(p => <i key={`${n} ${p}`} aria-hidden style={{position: 'absolute', left: pct(p[0]), top: pct(p[1]), width: 18, height: 18, margin: -9, borderRadius: 9, border: '3px solid #fff', background: '#2563EB', outline: '1px solid #000'}} />)))}
        {drawn && <i aria-hidden style={{position: 'absolute', left: pct(Math.min(drawn[0], drawn[2])), top: pct(Math.min(drawn[1], drawn[3])), width: pct(Math.abs(drawn[0] - drawn[2])), height: pct(Math.abs(drawn[1] - drawn[3])), border: '2px dashed #fff', outline: '1px solid #000'}} />}
      </div>
      {bad && <p className={muted}>This browser can't play this video. Make a copy as an MP4 first (Smaller, or another format), then press on things there.</p>}
      <div className={row}>
        <ActionButton size="S" onPress={() => {
          let v = video.current;
          if (v) {
            v.paused ? void v.play().catch(() => {}) : v.pause();
          }
        }}><Text>Play or pause</Text></ActionButton>
        <Slider label="Where in the video" value={at} onChange={go} minValue={0} maxValue={Math.max(long, 0.1)} step={0.04} formatOptions={{maximumFractionDigits: 1, style: 'unit', unit: 'second'}} styles={style({flexGrow: 1, minWidth: 160})} />
        <ActionButton size="S" onPress={() => add({places: [[0.5, 0.5, true]]})}><Text>Take what's in the middle</Text></ActionButton>
      </div>
      {marks.length > 0 && (
        <ul aria-label="Pressed on" className={style({display: 'flex', flexDirection: 'column', gap: 4, margin: 0, padding: 0, listStyleType: 'none'})}>
          {marks.map((m, n) => (
            <li key={n} className={row}>
              <ActionButton size="S" isQuiet onPress={() => go(m.t)}><Text>{`Thing ${n + 1}, at ${clock(m.t)}`}</Text></ActionButton>
              <ActionButton size="S" isQuiet aria-label={`Let go of thing ${n + 1}`} onPress={() => onChange({...value, marks: marks.filter((_, i) => i !== n)})}><Text>Let go</Text></ActionButton>
            </li>
          ))}
        </ul>
      )}
      <Picker label="What to do" value={value.how} onChange={k => onChange({...value, how: String(k)})} styles={style({width: 320})}>
        {HOWS.map(([k, l]) => <PickerItem key={k} id={k}>{l}</PickerItem>)}
      </Picker>
      <Picker label="Edges" value={value.size} onChange={k => onChange({...value, size: String(k)})} styles={style({width: 320})}>
        <PickerItem id="quick">Quick</PickerItem>
        <PickerItem id="fine">Cleaner, and slower</PickerItem>
      </Picker>
      <p className={muted}>It's followed from there to both ends of the video. That takes several times as long as the video plays. Watch the copy before you share it: it can lose a thing for a moment.</p>
    </>
  );
}
