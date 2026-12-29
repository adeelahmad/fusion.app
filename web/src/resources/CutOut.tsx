// Cutting a thing out of a picture by drawing over it (MagicTouch on this computer, ADR-135). Each stroke is sent as
// places from 0 to 1 across and down; the answer is an outline (COCO run lengths), laid over the picture here and
// saved as a PNG with nothing behind it. By keyboard: the arrows move the cross, Enter adds a dot.
import {useRef, useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Button} from '@react-spectrum/s2/Button';
import {SegmentedControl, SegmentedControlItem} from '@react-spectrum/s2/SegmentedControl';
import {post} from '../api';
import {ErrorNote} from '../components/Page';

type Place = [number, number];
interface Stroke {
  on: boolean;
  places: Place[];
}
export interface Mask {
  size: [number, number];
  counts: number[];
}
interface Answer {
  cutout: {confidence: number; area: number; mask: Mask} | null;
}

const ON = '#16a34a';
const OFF = '#dc2626';

/** The outline as a picture of its own: `paint` where the thing is, nothing elsewhere. */
export function maskCanvas(mask: Mask, [r, g, b, a]: [number, number, number, number]): HTMLCanvasElement {
  let [h, w] = mask.size;
  let canvas = document.createElement('canvas');
  canvas.width = w;
  canvas.height = h;
  let ctx = canvas.getContext('2d');
  if (!ctx) {
    return canvas;
  }
  let data = ctx.createImageData(w, h);
  // (run lengths go down each column in turn, starting with what isn't the thing)
  let at = 0;
  let on = false;
  for (let n of mask.counts) {
    if (on) {
      for (let i = at; i < at + n; i++) {
        let p = ((i % h) * w + Math.floor(i / h)) * 4;
        data.data.set([r, g, b, a], p);
      }
    }
    at += n;
    on = !on;
  }
  ctx.putImageData(data, 0, 0);
  return canvas;
}

export function CutOut({resource, name}: {resource: string; name: string}) {
  let [strokes, setStrokes] = useState<Stroke[]>([]);
  let [on, setOn] = useState(true);
  let [cross, setCross] = useState<Place | null>(null);
  let [said, setSaid] = useState('');
  let [mask, setMask] = useState<Mask | null>(null);
  let [error, setError] = useState('');
  let picture = useRef<HTMLImageElement>(null);
  let over = useRef<HTMLCanvasElement>(null);
  let drawing = useRef<Stroke | null>(null);
  let asked = useRef(0);

  let draw = (all: Stroke[], outline: Mask | null, at: Place | null) => {
    let canvas = over.current;
    let ctx = canvas?.getContext('2d');
    if (!canvas || !ctx) {
      return;
    }
    let {width: w, height: h} = canvas;
    ctx.clearRect(0, 0, w, h);
    if (outline) {
      ctx.drawImage(maskCanvas(outline, [37, 99, 235, 130]), 0, 0, w, h);
    }
    let thick = Math.max(4, Math.min(w, h) / 90);
    for (let s of all) {
      ctx.strokeStyle = ctx.fillStyle = s.on ? ON : OFF;
      ctx.lineWidth = thick;
      ctx.lineCap = ctx.lineJoin = 'round';
      ctx.beginPath();
      s.places.forEach(([x, y], i) => (i ? ctx.lineTo(x * w, y * h) : ctx.moveTo(x * w, y * h)));
      if (s.places.length === 1) {
        ctx.arc(s.places[0][0] * w, s.places[0][1] * h, thick / 2, 0, 2 * Math.PI);
        ctx.fill();
      } else {
        ctx.stroke();
      }
    }
    if (at) {
      let [x, y] = [at[0] * w, at[1] * h];
      for (let [colour, wide] of [['#ffffff', 5], ['#111111', 2]] as const) {
        ctx.strokeStyle = colour;
        ctx.lineWidth = (wide * Math.max(w, 600)) / 600;
        ctx.beginPath();
        ctx.moveTo(x - 4 * thick, y);
        ctx.lineTo(x + 4 * thick, y);
        ctx.moveTo(x, y - 4 * thick);
        ctx.lineTo(x, y + 4 * thick);
        ctx.stroke();
      }
    }
  };

  let ask = async (all: Stroke[]) => {
    setStrokes(all);
    setError('');
    let mine = ++asked.current;
    if (!all.some(s => s.on)) {
      setMask(null);
      setSaid(all.length ? 'Now mark the thing itself.' : '');
      draw(all, null, cross);
      return;
    }
    draw(all, mask, cross);
    setSaid('Cutting out…');
    try {
      let got = await post<Answer>('/api/pictures/cutout', {resource, strokes: all});
      if (mine !== asked.current) {
        return;
      }
      let found = got.cutout?.mask ?? null;
      setMask(found);
      draw(all, found, cross);
      setSaid(got.cutout ? `Cut out: ${Math.max(1, Math.round(got.cutout.area * 100))}% of the picture.`
        : 'Nothing found there. Draw over more of the thing.');
    } catch (e: any) {
      if (mine === asked.current) {
        setSaid('');
        setError(e.message);
      }
    }
  };

  let placeOf = (e: React.PointerEvent): Place => {
    let box = e.currentTarget.getBoundingClientRect();
    let part = (v: number, from: number, long: number) => Math.min(1, Math.max(0, (v - from) / Math.max(1, long)));
    return [part(e.clientX, box.left, box.width), part(e.clientY, box.top, box.height)];
  };

  let save = () => {
    let img = picture.current;
    if (!img || !mask) {
      return;
    }
    let canvas = document.createElement('canvas');
    canvas.width = img.naturalWidth;
    canvas.height = img.naturalHeight;
    let ctx = canvas.getContext('2d');
    if (!ctx) {
      return;
    }
    ctx.imageSmoothingQuality = 'high';
    ctx.drawImage(maskCanvas(mask, [0, 0, 0, 255]), 0, 0, canvas.width, canvas.height);
    ctx.globalCompositeOperation = 'source-in';
    ctx.drawImage(img, 0, 0);
    canvas.toBlob(blob => {
      if (!blob) {
        setError('The cut-out couldn’t be saved: this picture is too large for the browser.');
        return;
      }
      let a = document.createElement('a');
      a.href = URL.createObjectURL(blob);
      a.download = `${name.replace(/\.[^.]+$/, '')} cut-out.png`;
      a.click();
      setTimeout(() => URL.revokeObjectURL(a.href), 10000);
    }, 'image/png');
  };

  let fit = () => {
    let img = picture.current;
    let canvas = over.current;
    if (img && canvas) {
      // (drawn no larger than needed to look sharp)
      let k = Math.min(1, 1600 / Math.max(img.naturalWidth, img.naturalHeight, 1));
      canvas.width = Math.max(1, Math.round(img.naturalWidth * k));
      canvas.height = Math.max(1, Math.round(img.naturalHeight * k));
      draw(strokes, mask, cross);
    }
  };

  let key = (e: React.KeyboardEvent) => {
    let step = e.shiftKey ? 0.1 : 0.02;
    let move: Record<string, Place> = {
      ArrowLeft: [-step, 0], ArrowRight: [step, 0], ArrowUp: [0, -step], ArrowDown: [0, step],
    };
    let at = cross || [0.5, 0.5];
    if (move[e.key]) {
      e.preventDefault();
      let to: Place = [Math.min(1, Math.max(0, at[0] + move[e.key][0])), Math.min(1, Math.max(0, at[1] + move[e.key][1]))];
      setCross(to);
      draw(strokes, mask, to);
      setSaid(`${Math.round(to[0] * 100)}% across, ${Math.round(to[1] * 100)}% down`);
    } else if (e.key === 'Enter' || e.key === ' ') {
      e.preventDefault();
      setCross(at);
      void ask([...strokes, {on, places: [at]}]);
    }
  };

  return (
    <div style={{display: 'flex', flexDirection: 'column', gap: 12}}>
      <div style={{display: 'flex', flexWrap: 'wrap', gap: 8, alignItems: 'center'}}>
        <SegmentedControl aria-label="What the next stroke marks" selectedKey={on ? 'on' : 'off'} onSelectionChange={k => setOn(k === 'on')}>
          <SegmentedControlItem id="on">The thing</SegmentedControlItem>
          <SegmentedControlItem id="off">Not the thing</SegmentedControlItem>
        </SegmentedControl>
        <ActionButton isDisabled={!strokes.length} onPress={() => ask(strokes.slice(0, -1))}>Undo</ActionButton>
        <ActionButton isDisabled={!strokes.length} onPress={() => ask([])}>Start again</ActionButton>
        <Button variant="accent" size="S" isDisabled={!mask} onPress={save}>Save as PNG</Button>
        <span role="status" className="fu-muted">{said}</span>
      </div>
      {error && <ErrorNote error={error} />}
      <div style={{position: 'relative', width: 'fit-content', maxWidth: '100%'}}>
        <img ref={picture} src={`/api/resources/${resource}/file`} alt="" draggable={false} onLoad={fit}
          onError={() => setError('This picture can’t be shown here, so it can’t be drawn on.')}
          style={{display: 'block', maxWidth: '100%', maxHeight: 560, borderRadius: 6}} />
        <canvas ref={over} tabIndex={0} role="application"
          aria-label="The picture to draw on. Arrow keys move the cross, Shift moves it further, Enter adds a dot."
          style={{position: 'absolute', inset: 0, width: '100%', height: '100%', cursor: 'crosshair', touchAction: 'none'}}
          onKeyDown={key}
          onPointerDown={e => {
            if (e.button !== 0) {
              return;
            }
            e.currentTarget.setPointerCapture(e.pointerId);
            drawing.current = {on, places: [placeOf(e)]};
            setCross(null);
            draw([...strokes, drawing.current], mask, null);
          }}
          onPointerMove={e => {
            let s = drawing.current;
            if (s) {
              let [p, last] = [placeOf(e), s.places[s.places.length - 1]];
              if (Math.hypot(p[0] - last[0], p[1] - last[1]) > 0.005) {
                s.places.push(p);
                draw([...strokes, s], mask, null);
              }
            }
          }}
          onPointerUp={() => {
            let s = drawing.current;
            drawing.current = null;
            if (s) {
              void ask([...strokes, s]);
            }
          }}
          onPointerCancel={() => {
            drawing.current = null;
            draw(strokes, mask, cross);
          }} />
      </div>
    </div>
  );
}
