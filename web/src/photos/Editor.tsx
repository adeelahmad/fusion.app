// Simple edits: cut, turn, straighten, light and colour. Only what was changed is kept, never a changed file: the
// original stays as it was, and everything can be put back at any time.
import {KeyboardEvent, PointerEvent as Pointing, useEffect, useRef, useState} from 'react';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {ApiError, put, useApi} from '../api';
import {Line} from '../shell/icons';
import {Btn} from '../ui/fusion';
import {Photo} from './model';

export interface Change {turn: number; flip: boolean; angle: number; crop: [number, number, number, number] | null; auto: boolean; light: number; contrast: number; colour: number; warmth: number; grey: boolean}
const NONE: Change = {turn: 0, flip: false, angle: 0, crop: null, auto: false, light: 0, contrast: 0, colour: 0, warmth: 0, grey: false};
const same = (a: Change, b: Change) => JSON.stringify(a) === JSON.stringify(b);
const WHOLE: [number, number, number, number] = [0, 0, 1, 1];

const SHAPES: [string, string, number | null][] = [['free', 'Free', null], ['orig', 'Original', 0], ['1', 'Square', 1], ['4:3', '4:3', 4 / 3], ['16:9', '16:9', 16 / 9], ['3:4', '3:4', 3 / 4], ['9:16', '9:16', 9 / 16]];
const SLIDES: [('light' | 'contrast' | 'colour' | 'warmth'), string][] = [['light', 'Light'], ['contrast', 'Contrast'], ['colour', 'Colour'], ['warmth', 'Warmth']];

export function Editor({p, onClose}: {p: Photo; /** With how the photo is now, when it was changed. */ onClose: (now?: Partial<Photo>) => void}) {
  let kept = useApi<{edit?: Change | null}>(`/api/gallery/item/${p.r}?v=${p.z}`);
  if (kept.error) {
    return <div className="fu-vwstage"><p className="fu-vwbad">{kept.error.message} <button type="button" onClick={() => onClose()}>Back</button></p></div>;
  }
  return kept.data ? <Edits p={p} was={{...NONE, ...kept.data.edit}} onClose={onClose} /> : <div className="fu-vwstage" aria-busy />;
}

function Edits({p, was, onClose}: {p: Photo; was: Change; onClose: (now?: Partial<Photo>) => void}) {
  let [e, setE] = useState(was);
  let [tab, setTab] = useState<'cut' | 'look'>('cut');
  let [shape, setShape] = useState('free');
  let [before, setBefore] = useState(false);
  let [busy, setBusy] = useState(false);
  let [shown, setShown] = useState<{src: string; w: number; h: number} | null>(null);
  let first = useRef<HTMLButtonElement>(null);
  let change = (c: Partial<Change>) => setE(old => ({...old, ...c}));
  useEffect(() => first.current?.focus(), []);

  // what it looks like: made by Fusion exactly as it'll be saved, the newest wish only
  let want: Change = before ? NONE : tab === 'cut' ? {...e, crop: null} : e;
  let wish = JSON.stringify(want);
  let next = useRef<string | null>(null);
  let going = useRef(false);
  let gone = useRef(false);
  useEffect(() => {
    gone.current = false;
    return () => {
      gone.current = true;
    };
  }, []);
  useEffect(() => {
    next.current = wish;
    let run = async () => {
      if (going.current) {
        return;
      }
      going.current = true;
      while (next.current && !gone.current) {
        let ask: string = next.current;
        next.current = null;
        try {
          let side = Math.min(1600, Math.max(640, Math.round(window.innerWidth * Math.min(2, window.devicePixelRatio || 1))));
          let r = await fetch(`/api/gallery/look/${p.r}?side=${side}`, {
            method: 'POST', credentials: 'same-origin', headers: {'Content-Type': 'application/json', 'X-Fusion': '1'}, body: `{"edit":${ask}}`
          });
          if (!r.ok) {
            throw new ApiError((await r.json().catch(() => null))?.error || r.statusText, r.status, null);
          }
          let src = URL.createObjectURL(await r.blob());
          let img = new Image();
          img.src = src;
          await img.decode();
          let [w, h] = [img.naturalWidth, img.naturalHeight];
          setShown(old => {
            // (the one before is let go once the new one is on the screen)
            old && setTimeout(() => URL.revokeObjectURL(old.src), 1000);
            return {src, w, h};
          });
        } catch (err: any) {
          ToastQueue.negative(err.message);
        }
      }
      going.current = false;
    };
    void run();
  }, [wish, p.r]);

  let save = async (edit: Change | null) => {
    setBusy(true);
    try {
      let r = await put<{item: Photo | null}>(`/api/gallery/edit/${p.r}`, {edit: edit && same(edit, NONE) ? null : edit});
      onClose(r.item ?? {});
    } catch (err: any) {
      ToastQueue.negative(err.message);
      setBusy(false);
    }
  };
  let ratio = (id: string) => {
    let to = SHAPES.find(s => s[0] === id)?.[2];
    return to === null || to === undefined || !shown ? null : (to || shown.w / shown.h) / (shown.w / shown.h);
  };
  let pickShape = (id: string) => {
    setShape(id);
    let r = ratio(id);  // (width by height, as parts of this picture)
    if (r) {
      let w = Math.min(1, r);
      let h = w / r;
      change({crop: w === 1 && h === 1 ? null : [(1 - w) / 2, (1 - h) / 2, w, h]});
    }
  };
  let turn = (by: number) => {
    setShape('free');
    // (what was cut turns with it)
    let c = e.crop;
    change({turn: (e.turn + by + 4) % 4, crop: c && (by > 0 ? [1 - c[1] - c[3], c[0], c[3], c[2]] : [c[1], 1 - c[0] - c[2], c[3], c[2]])});
  };
  let changed = !same(e, was);
  return (
    <div className="fu-ed" onKeyDown={k => {
      if (k.key === 'Escape' && !k.defaultPrevented) {
        k.preventDefault();
        k.stopPropagation();
        onClose();
      }
    }}>
      <div className="fu-vwbar">
        <Btn quiet onPress={() => onClose()}>Cancel</Btn>
        <span className="fu-vwwhen"><b>Edit</b></span>
        <button type="button" className="fu-edlook" aria-pressed={before} onPointerDown={() => setBefore(true)} onPointerUp={() => setBefore(false)} onPointerLeave={() => setBefore(false)}
          onKeyDown={k => k.key === ' ' && setBefore(true)} onKeyUp={k => k.key === ' ' && setBefore(false)}>Hold to see the original</button>
        <Btn quiet disabled={same(e, NONE)} onPress={() => {
          setShape('free');
          setE(NONE);
        }}>Put all back</Btn>
        <Btn primary disabled={!changed || busy} onPress={() => save(e)}>Save</Btn>
      </div>
      <div className="fu-edstage">
        {shown ? (
          <div className="fu-edpic" style={{aspectRatio: `${shown.w} / ${shown.h}`, '--r': shown.w / shown.h} as React.CSSProperties}>
            <img src={shown.src} alt={before ? 'The original' : 'How it will look'} draggable={false} />
            {tab === 'cut' && !before && <Cut crop={e.crop || WHOLE} ratio={ratio(shape)} onChange={c => change({crop: c.every((v, i) => Math.abs(v - WHOLE[i]) < .002) ? null : c})} />}
          </div>
        ) : <p className="fu-vwbad" aria-busy>Opening…</p>}
      </div>
      <div className="fu-edtools">
        <div role="group" aria-label="What to change" className="fu-pills">
          <button ref={first} type="button" className="fu-pill" aria-pressed={tab === 'cut'} onClick={() => setTab('cut')}>Crop and turn</button>
          <button type="button" className="fu-pill" aria-pressed={tab === 'look'} onClick={() => setTab('look')}>Light and colour</button>
        </div>
        {tab === 'cut' ? (
          <div className="fu-edrow">
            <div role="group" aria-label="Shape" className="fu-edshapes">
              {SHAPES.map(([id, label]) => <button key={id} type="button" aria-pressed={shape === id} onClick={() => pickShape(id)}>{label}</button>)}
            </div>
            <button type="button" className="fu-vwtool" aria-label="Turn left" title="Turn left" onClick={() => turn(-1)}><span className="fu-mirror"><Line name="turn" size={22} /></span></button>
            <button type="button" className="fu-vwtool" aria-label="Turn right" title="Turn right" onClick={() => turn(1)}><Line name="turn" size={22} /></button>
            <button type="button" className="fu-vwtool" aria-label="Mirror" title="Mirror" aria-pressed={e.flip} onClick={() => change({flip: !e.flip, crop: e.crop && [1 - e.crop[0] - e.crop[2], e.crop[1], e.crop[2], e.crop[3]]})}><Line name="flip" size={22} /></button>
            <Slide label="Straighten" value={e.angle} most={45} step={.5} unit="°" onChange={angle => change({angle})} />
          </div>
        ) : (
          <div className="fu-edrow">
            <button type="button" className="fu-edauto" aria-pressed={e.auto} onClick={() => change({auto: !e.auto})}><Line name="bolt" size={18} />Auto</button>
            <button type="button" className="fu-edauto" aria-pressed={e.grey} onClick={() => change({grey: !e.grey})}>Black and white</button>
            {SLIDES.map(([k, label]) => <Slide key={k} label={label} value={e[k]} most={100} step={1} disabled={e.grey && k !== 'light' && k !== 'contrast'} onChange={v => change({[k]: v})} />)}
          </div>
        )}
      </div>
    </div>
  );
}

function Slide({label, value, most, step, unit = '', disabled, onChange}: {label: string; value: number; most: number; step: number; unit?: string; disabled?: boolean; onChange: (v: number) => void}) {
  return (
    <label className="fu-edslide" onDoubleClick={() => onChange(0)}>
      <span>{label}<b>{value > 0 ? '+' : ''}{value}{unit}</b></span>
      <input type="range" min={-most} max={most} step={step} value={value} disabled={disabled} onChange={e => onChange(Number(e.target.value))} />
    </label>
  );
}

const CORNERS: [string, string, number, number][] = [['nw', 'Top left corner', 0, 0], ['ne', 'Top right corner', 1, 0], ['sw', 'Bottom left corner', 0, 1], ['se', 'Bottom right corner', 1, 1]];
const LEAST = .05;

/** What's kept of the picture: a frame to move, with a corner to pull each way. */
function Cut({crop: c, ratio, onChange}: {crop: [number, number, number, number]; /** Width by height, as parts of the picture. */ ratio: number | null; onChange: (c: [number, number, number, number]) => void}) {
  let box = useRef<HTMLDivElement>(null);
  let held = useRef<{what: string; x: number; y: number; c: typeof c} | null>(null);
  let to = (what: string, from: typeof c, dx: number, dy: number) => {
    let [x, y, w, h] = from;
    if (what === 'all') {
      onChange([Math.max(0, Math.min(1 - w, x + dx)), Math.max(0, Math.min(1 - h, y + dy)), w, h]);
      return;
    }
    let left = what[1] === 'w';
    let up = what[0] === 'n';
    // the corner across stays where it is
    let ax = left ? x + w : x;
    let ay = up ? y + h : y;
    let mw = left ? ax : 1 - ax;
    let mh = up ? ay : 1 - ay;
    let nw = Math.max(LEAST, Math.min(mw, w + (left ? -dx : dx)));
    let nh = Math.max(LEAST, Math.min(mh, h + (up ? -dy : dy)));
    if (ratio) {
      nw = Math.min(Math.max(nw, nh * ratio), mw, mh * ratio);
      nh = nw / ratio;
    }
    onChange([left ? ax - nw : ax, up ? ay - nh : ay, nw, nh]);
  };
  let down = (what: string) => (e: Pointing) => {
    e.stopPropagation();
    e.preventDefault();
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
    (e.currentTarget as HTMLElement).focus({preventScroll: true});
    held.current = {what, x: e.clientX, y: e.clientY, c};
  };
  let move = (e: Pointing) => {
    let h = held.current;
    if (h) {
      let r = box.current!.getBoundingClientRect();
      to(h.what, h.c, (e.clientX - h.x) / r.width, (e.clientY - h.y) / r.height);
    }
  };
  let up = () => {
    held.current = null;
  };
  let keys = (what: string) => (e: KeyboardEvent) => {
    let by = e.shiftKey ? .05 : .01;
    let d = {ArrowLeft: [-by, 0], ArrowRight: [by, 0], ArrowUp: [0, -by], ArrowDown: [0, by]}[e.key];
    if (d) {
      e.preventDefault();
      e.stopPropagation();
      to(what, c, d[0], d[1]);
    }
  };
  let pc = (v: number) => `${v * 100}%`;
  return (
    <div className="fu-edcut" ref={box} onPointerMove={move} onPointerUp={up} onPointerCancel={up}>
      <div className="fu-edframe" role="group" tabIndex={0} aria-label="What’s kept. The arrows move it." style={{left: pc(c[0]), top: pc(c[1]), width: pc(c[2]), height: pc(c[3])}}
        onPointerDown={down('all')} onKeyDown={keys('all')}>
        {CORNERS.map(([id, label, x, y]) => <button key={id} type="button" aria-label={label} data-at={id} style={{left: pc(x), top: pc(y)}} onPointerDown={down(id)} onKeyDown={keys(id)} />)}
      </div>
    </div>
  );
}
