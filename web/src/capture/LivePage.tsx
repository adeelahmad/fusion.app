// /capture/live - what this computer sees and hears right now: a camera (or a video file) read frame by frame and the
// microphone second by second, by models on this computer (POST /api/live, ADR-179). Nothing is kept unless you save
// the picture or the words yourself.
import {ReactNode, useCallback, useEffect, useRef, useState} from 'react';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {Slider} from '@react-spectrum/s2/Slider';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {api} from '../api';
import {PlacePage} from '../place/parts';
import {language} from '../format';
import {Mask, maskCanvas} from '../resources/CutOut';
import {Btn, Check, Pills} from '../ui/fusion';
import {addFiles} from './add';
import {DOES, Does, GESTURES, GLOW, Glow, Held, Light, PUT_ON, PutOn, dark, glow, putOn} from './effects';
import {base64, pcm16} from './sound';
import './live.css';

type Point = [number, number, number?];
interface Item {
  id?: number;
  label: string; confidence?: number; box?: [number, number, number, number];
  points?: Record<string, Point>; mesh?: Point[]; mask?: Mask;
  side?: string; gesture?: string; movements?: Record<string, number>; head?: {pitch: number; yaw: number; roll: number};
  left_hand?: Item; right_hand?: Item; face?: Item;
}
interface Answer {items: Item[]; words: string; model: string; ms: number; lost?: number[]}
/** Something to follow: a place pressed on (or not on it), or a box drawn round it. */
interface Shown {id: number; label: string; places?: [number, number, boolean][]; box?: number[]}
type Setting = Record<string, unknown>;
interface Look {id: string; label: string; step: string; params?: Setting; at: number; lists?: string; sizes?: [string, string, string][]; size?: string; about: string}

const LOOKS: Look[] = [
  {id: 'things', label: 'Things', step: 'image.detect', at: 0.4, lists: 'dog, cup, laptop', size: 'model', sizes: [['efficientdet', 'EfficientDet', 'quickest'], ['yolox', 'YOLOX', ''], ['rf-detr', 'RF-DETR', 'small and crowded things']], about: '80 everyday things, each with its box.'},
  {id: 'hands', label: 'Hands and gestures', step: 'image.hands', at: 0.5, lists: 'thumb up, victory', about: '21 points on each hand, left or right, and eight gestures.'},
  {id: 'faces', label: 'Faces', step: 'image.face_boxes', params: {range: 'short'}, at: 0.5, about: 'Where faces are. Never whose they are.'},
  {id: 'mesh', label: 'Face mesh', step: 'image.face_mesh', params: {range: 'short', movements: true}, at: 0.5, about: '478 points on each face, how the head is turned, and which parts move. Never a mood.'},
  {id: 'pose', label: 'Body pose', step: 'image.pose3d', at: 0.5, size: 'size', sizes: [['lite', 'Lite', 'quickest'], ['full', 'Full', ''], ['heavy', 'Heavy', 'surest']], about: '33 points on each body.'},
  {id: 'whole', label: 'Whole body', step: 'image.whole_body', params: {mesh: true}, at: 0.5, size: 'size', sizes: [['lite', 'Lite', 'quickest'], ['full', 'Full', ''], ['heavy', 'Heavy', 'surest']], about: 'Body, hands and face together.'},
  {id: 'people', label: 'People cut out', step: 'image.cutout', params: {what: 'people'}, at: 0, about: 'Everyone, apart from what is behind them.'},
  {id: 'parts', label: 'Hair and clothes', step: 'image.cutout', params: {what: 'parts'}, at: 0, about: 'Hair, skin, clothes and accessories, each on its own.'},
  {id: 'kinds', label: 'What it is', step: 'image.classify', params: {max: 5}, at: 0.1, lists: 'violin, cup', about: 'Which of 1,000 kinds of thing fills the picture.'},
  {id: 'mark', label: 'What I press on', step: 'objects.follow', at: 0, size: 'size', sizes: [['quick', 'Quick', ''], ['fine', 'Fine', 'cleaner edges, slower']], about: 'Press on something, or draw a box round it: it’s cut out and followed as it moves, up to five things at once. If it goes out of sight, it’s picked up again when it’s back.'}
];
const COLOURS: [number, number, number][] = [[59, 130, 246], [22, 163, 74], [217, 119, 6], [219, 39, 119], [124, 58, 237], [13, 148, 136]];
const HAND = ['thumb base', 'thumb knuckle', 'thumb joint', 'thumb tip'];
const FINGERS = [HAND, ...['index', 'middle', 'ring', 'little'].map(f => [`${f} knuckle`, `${f} middle joint`, `${f} end joint`, `${f} tip`])].map(f => ['wrist', ...f]);
const BODY = [
  ['left wrist', 'left elbow', 'left shoulder', 'right shoulder', 'right elbow', 'right wrist'],
  ...['left', 'right'].map(s => [`${s} shoulder`, `${s} hip`, `${s} knee`, `${s} ankle`, `${s} heel`, `${s} foot`]),
  ['left hip', 'right hip'], ['mouth left', 'mouth right']
];
const WHY: Record<string, string> = {
  NotAllowedError: 'isn’t allowed. Allow it for Fusion in the browser’s (or the system’s) settings, then try again.',
  NotFoundError: 'wasn’t found. Connect one, then try again.',
  NotReadableError: 'is in use by another app. Close it there, then try again.'
};
const some = () => Math.random().toString(36).slice(2) + Date.now().toString(36);
const asList = (s: string) => s.split(',').map(x => x.trim()).filter(Boolean);
const percent = (n?: number) => (n == null ? '' : `${Math.round(n * 100)}%`);

/** What was found, in a few words, for the line under the picture and for a screen reader. */
export function inWords(items: Item[]): string {
  let count = new Map<string, number>();
  for (let i of items) {
    let name = i.gesture && i.gesture !== 'none' ? `${i.side} hand: ${i.gesture}` : i.side ? `${i.side} hand` : i.label;
    count.set(name, (count.get(name) || 0) + 1);
  }
  return [...count].map(([n, c]) => (c > 1 ? `${n} ×${c}` : n)).join(', ') || 'Nothing found';
}

type Behind = 'show' | 'blur' | 'clear';
/** What is drawn in place of the points: on faces, and from the hands. */
interface Effects {face: PutOn; hands: Glow; light: Light}

/** Draws what was found over the picture (`flip`: the picture is shown as in a mirror). */
function draw(canvas: HTMLCanvasElement, video: HTMLVideoElement, items: Item[], flip: boolean, behind: Behind, fx: Effects) {
  let ctx = canvas.getContext('2d');
  if (!ctx) {
    return;
  }
  let w = canvas.width = video.videoWidth;
  let h = canvas.height = video.videoHeight;
  ctx.clearRect(0, 0, w, h);
  let X = (x: number) => (flip ? 1 - x : x) * w;
  let thick = Math.max(2, w / 320);
  let masks = items.filter(i => i.mask);
  if (behind !== 'show' && masks.length) {
    // the frame again, over the live one: everything but the cut-outs blurred or gone
    let cut = document.createElement('canvas');
    cut.width = w;
    cut.height = h;
    let c = cut.getContext('2d')!;
    masks.forEach(i => c.drawImage(maskCanvas(i.mask!, [0, 0, 0, 255]), 0, 0, w, h));
    c.globalCompositeOperation = 'source-in';
    c.drawImage(video, 0, 0, w, h);
    ctx.save();
    if (flip) {
      ctx.translate(w, 0);
      ctx.scale(-1, 1);
    }
    if (behind === 'blur') {
      // (drawn small and stretched: every browser can, and it is quick)
      let small = document.createElement('canvas');
      small.width = Math.max(1, Math.round(w / 40));
      small.height = Math.max(1, Math.round(h / 40));
      small.getContext('2d')!.drawImage(video, 0, 0, small.width, small.height);
      ctx.imageSmoothingQuality = 'high';
      ctx.drawImage(small, 0, 0, w, h);
    } else {
      ctx.fillStyle = '#131313';
      ctx.fillRect(0, 0, w, h);
    }
    ctx.drawImage(cut, 0, 0);
    ctx.restore();
    return;
  }
  if (fx.face !== 'none' && items.some(i => i.mesh)) {
    items.forEach(i => i.mesh && putOn(ctx!, i.mesh, fx.face, X, h, i.movements));
    return;
  }
  if (fx.hands !== 'none' && (items.some(i => i.side) || fx.light.tips.length || fx.light.sparks.length)) {
    glow(ctx, items.filter(i => i.side), fx.hands, X, h, fx.light, performance.now());
    return;
  }
  let lines = (points: Record<string, Point>, chains: string[][]) => {
    for (let chain of chains) {
      let on = chain.map(n => points[n]).filter(Boolean);
      ctx.beginPath();
      on.forEach((p, i) => (i ? ctx.lineTo(X(p[0]), p[1] * h) : ctx.moveTo(X(p[0]), p[1] * h)));
      ctx.stroke();
    }
  };
  let dots = (points: Point[], r: number) => {
    for (let p of points) {
      ctx.beginPath();
      ctx.arc(X(p[0]), p[1] * h, r, 0, 7);
      ctx.fill();
    }
  };
  let one = (i: Item, colour: string, chains: string[][], name: boolean) => {
    ctx.strokeStyle = ctx.fillStyle = colour;
    ctx.lineWidth = thick;
    if (i.mesh) {
      dots(i.mesh, Math.max(1, thick / 2.5));
    }
    if (i.points) {
      lines(i.points, chains);
      dots(Object.values(i.points), thick * 1.4);
    }
    if (i.box && name) {
      let [x, y, bw, bh] = i.box;
      let left = flip ? 1 - x - bw : x;
      ctx.strokeRect(left * w, y * h, bw * w, bh * h);
      let text = [i.gesture && i.gesture !== 'none' ? i.gesture : i.side ? `${i.side} hand` : i.label, percent(i.confidence)].join(' ');
      let size = Math.max(13, Math.round(w / 45));
      ctx.font = `600 ${size}px system-ui, sans-serif`;
      let wide = ctx.measureText(text).width + size * 0.8;
      let top = Math.max(0, y * h - size * 1.5);
      ctx.fillRect(left * w - thick / 2, top, wide, size * 1.5);
      ctx.fillStyle = '#fff';
      ctx.fillText(text, left * w + size * 0.4, top + size * 1.08);
    }
  };
  items.forEach((i, n) => {
    let [r, g, b] = COLOURS[(i.id ? i.id - 1 : n) % COLOURS.length].map(v => Math.round(v * 0.85));
    let colour = `rgb(${r} ${g} ${b})`;
    if (i.mask) {
      ctx.save();
      if (flip) {
        ctx.translate(w, 0);
        ctx.scale(-1, 1);
      }
      ctx.drawImage(maskCanvas(i.mask, [r, g, b, 130]), 0, 0, w, h);
      ctx.restore();
    }
    one(i, colour, i.side ? FINGERS : BODY, true);
    for (let hand of [i.left_hand, i.right_hand]) {
      if (hand) {
        one(hand, colour, FINGERS, false);
      }
    }
    if (i.face) {
      one(i.face, colour, [], false);
    }
  });
}

const SIGNS = 'fusion.live.signs';
function keptSigns(): [string, Does][] {
  try {
    let kept = JSON.parse(localStorage.getItem(SIGNS) || '[]');
    return Array.isArray(kept) ? kept.filter(x => GESTURES.some(g => g[0] === x?.[0]) && DOES.some(d => d[0] === x?.[1])) : [];
  } catch {
    return [];
  }
}
function keepSigns(signs: [string, Does][]) {
  try {
    localStorage.setItem(SIGNS, JSON.stringify(signs));
  } catch {
    // (a browser that keeps nothing: they hold until the page is closed)
  }
}

/** What each sign made with a hand does. */
function Signs({signs, set}: {signs: [string, Does][]; set: (s: [string, Does][]) => void}) {
  let free = GESTURES.filter(g => !signs.some(s => s[0] === g[0]));
  return (
    <div className="fu-livesigns" role="group" aria-label="What a sign does">
      {signs.map(([g, does]) => (
        <div key={g} className="fu-liverow">
          <Picker label={GESTURES.find(x => x[0] === g)![1]} selectedKey={does} onSelectionChange={k => set(signs.map(s => (s[0] === g ? [g, k as Does] : s)))}>
            {DOES.map(([k, name]) => <PickerItem key={k} id={k}>{name}</PickerItem>)}
          </Picker>
          <Btn onPress={() => set(signs.filter(s => s[0] !== g))} label={`Remove ${g}`}>Remove</Btn>
        </div>
      ))}
      {free.length > 0 && (
        <Picker label="Make a sign do something" placeholder="Pick a sign" selectedKey={null} onSelectionChange={k => k && set([...signs, [String(k), 'soon']])}>
          {free.map(([k, name]) => <PickerItem key={k} id={k}>{name}</PickerItem>)}
        </Picker>
      )}
      <p>Hold the sign for about a second. Let go before you make it again.</p>
    </div>
  );
}

function Bars({items, label}: {items: {name: string; value: number}[]; label: string}) {
  return (
    <ul className="fu-livebars" aria-label={label}>
      {items.map(i => (
        <li key={i.name}><span>{i.name}</span><span className="fu-livebar" aria-hidden><i style={{width: percent(i.value)}} /></span><b>{percent(i.value)}</b></li>
      ))}
    </ul>
  );
}

function Watching({turnWords}: {turnWords: () => void}) {
  let video = useRef<HTMLVideoElement>(null);
  let over = useRef<HTMLCanvasElement>(null);
  let stream = useRef<MediaStream | null>(null);
  let file = useRef<string | null>(null);
  let pick = useRef<HTMLInputElement>(null);
  let [from, setFrom] = useState<'off' | 'asking' | 'camera' | 'file'>('off');
  let [cameras, setCameras] = useState<MediaDeviceInfo[]>([]);
  let [camera, setCamera] = useState('');
  let [flip, setFlip] = useState(true);
  let [id, setId] = useState('things');
  let look = LOOKS.find(l => l.id === id)!;
  let [size, setSize] = useState<Record<string, string>>({});
  let [at, setAt] = useState<Record<string, number>>({});
  let [only, setOnly] = useState('');
  let [behind, setBehind] = useState<Behind>('show');
  let [face, setFace] = useState<PutOn>('none');
  let [hands, setHands] = useState<Glow>('none');
  let light = useRef(dark());
  let [signs, setSigns] = useState<[string, Does][]>(keptSigns);
  let [count, setCount] = useState(0);  // seconds until a picture is saved
  let [things, setThings] = useState<{id: number; label: string}[]>([]);
  let [chosen, setChosen] = useState(0);  // the one a press adds to or takes from
  let [press, setPress] = useState<'new' | 'add' | 'less'>('new');
  let [drawn, setDrawn] = useState<{from: Point; to: Point} | null>(null);
  let next = useRef(1);
  let todo = useRef<{show: Shown[]; drop: number[]}>({show: [], drop: []});  // for the next frame
  let [answer, setAnswer] = useState<Answer | null>(null);
  let [pace, setPace] = useState(0);
  let [error, setError] = useState('');
  let on = from === 'camera' || from === 'file';
  let sure = at[id] ?? look.at;

  let stop = useCallback(() => {
    stream.current?.getTracks().forEach(t => t.stop());
    stream.current = null;
    if (file.current) {
      URL.revokeObjectURL(file.current);
      file.current = null;
    }
    if (video.current) {
      video.current.pause();
      video.current.srcObject = null;
      video.current.removeAttribute('src');
      video.current.load();
    }
    setFrom('off');
    setAnswer(null);
    setError('');
    setCount(0);
    light.current = dark();
  }, []);
  useEffect(() => stop, [stop]);

  async function start(which = camera) {
    if (!navigator.mediaDevices?.getUserMedia) {
      ToastQueue.negative('This browser can’t use the camera here. Open Fusion on this computer, or over https.');
      return;
    }
    stop();
    setFrom('asking');
    try {
      let s = await navigator.mediaDevices.getUserMedia({video: {width: {ideal: 1280}, height: {ideal: 720}, ...(which ? {deviceId: {exact: which}} : {})}});
      if (!video.current) {
        s.getTracks().forEach(t => t.stop());
        return;
      }
      stream.current = s;
      let track = s.getVideoTracks()[0];
      track.onended = stop;
      setFlip(track.getSettings().facingMode !== 'environment');
      setCamera(track.getSettings().deviceId || which);
      video.current.srcObject = s;
      await video.current.play();
      setFrom('camera');
      setCameras((await navigator.mediaDevices.enumerateDevices()).filter(d => d.kind === 'videoinput'));
    } catch (e: any) {
      stop();
      ToastQueue.negative(WHY[e?.name] ? `The camera ${WHY[e.name]}` : `The camera didn’t start: ${e?.message || e}`);
    }
  }
  async function play(f?: File) {
    if (!f || !video.current) {
      return;
    }
    stop();
    file.current = URL.createObjectURL(f);
    video.current.src = file.current;
    video.current.loop = true;
    setFlip(false);
    try {
      await video.current.play();
      setFrom('file');
    } catch {
      stop();
      ToastQueue.negative('This browser can’t play that video. An MP4 plays everywhere.');
    }
  }

  let params: Setting = {...look.params, ...(look.at ? {min_confidence: sure} : {})};
  if (look.sizes) {
    params[look.size!] = size[id] || look.sizes[0][0];
  }
  if (look.lists && only.trim()) {
    params.only = asList(only);
  }
  let asked = JSON.stringify([look.step, params]);
  let shown = useRef({flip, behind, face, hands});
  shown.current = {flip, behind, face, hands};
  // what a sign does, held for most of a second
  let held = useRef(new Held());
  let sign = useRef<(g: string) => void>(() => {});
  let wants = useRef<(g: string) => boolean>(() => false);
  wants.current = g => signs.some(([s, d]) => s === g && d !== 'none');
  sign.current = g => {
    let does = signs.find(([s]) => s === g)?.[1];
    ToastQueue.info(`${GESTURES.find(x => x[0] === g)?.[1]}: ${DOES.find(d => d[0] === does)?.[1].toLowerCase()}`, {timeout: 2500});
    if (does === 'save') {
      save();
    } else if (does === 'soon') {
      setCount(3);
    } else if (does === 'words') {
      turnWords();
    } else if (does === 'off') {
      stop();
    }
  };
  useEffect(() => {
    if (!count) {
      return;
    }
    let t = setTimeout(() => {
      setCount(count - 1);
      if (count === 1) {
        saving.current();
      }
    }, 1000);
    return () => clearTimeout(t);
  }, [count]);
  let saving = useRef(save);
  saving.current = save;

  // one frame after another: the next is taken when the last is answered, so a slow computer only gets slower
  useEffect(() => {
    let canvas = over.current;
    canvas?.getContext('2d')?.clearRect(0, 0, canvas.width, canvas.height);
    setAnswer(null);
    if (!on) {
      return;
    }
    let end = new AbortController();
    let frame = document.createElement('canvas');
    let [step, settings] = JSON.parse(asked);
    let wait = (ms: number) => new Promise(r => setTimeout(r, ms));
    let last = 0;
    let follows = step === 'objects.follow';
    let session = follows ? some() : undefined;
    let watched = 0;
    void (async () => {
      while (!end.signal.aborted) {
        let v = video.current;
        if (!v || !v.videoWidth || document.hidden) {
          await wait(200);
          continue;
        }
        let {show, drop} = todo.current;
        if (follows && !show.length && !drop.length && !watched) {
          await wait(80);
          continue;
        }
        todo.current = {show: [], drop: []};
        let k = Math.min(1, 640 / Math.max(v.videoWidth, v.videoHeight));
        frame.width = Math.round(v.videoWidth * k);
        frame.height = Math.round(v.videoHeight * k);
        frame.getContext('2d')!.drawImage(v, 0, 0, frame.width, frame.height);
        try {
          let r = await api<Answer>('/api/live', {method: 'POST', signal: end.signal, body: {step, params: settings, picture: frame.toDataURL('image/jpeg', 0.85), ...(follows ? {session, show, drop} : {})}});
          if (end.signal.aborted) {
            return;
          }
          if (follows) {
            let here = [...r.items.map(i => i.id!), ...(r.lost || [])];
            watched = here.length;
            // (nothing was at the place pressed on)
            let none = show.filter(s => !here.includes(s.id)).map(s => s.id);
            if (none.length) {
              setThings(t => t.filter(x => !none.includes(x.id)));
              ToastQueue.neutral('Nothing to follow there. Press on the middle of it, or draw a box round it.', {timeout: 4000});
            }
          }
          let now = performance.now();
          setPace(p => (last ? p * 0.7 + (1000 / (now - last)) * 0.3 : 0));
          last = now;
          setError('');
          setAnswer(r);
          if (over.current && video.current) {
            let {flip: f, behind: b, face: put, hands: from} = shown.current;
            draw(over.current, video.current, r.items, f, b, {face: put, hands: from, light: light.current});
          }
          let g = held.current.see(r.items.map(i => i.gesture || ''), now, wants.current);
          g && sign.current(g);
        } catch (e: any) {
          if (end.signal.aborted) {
            return;
          }
          setError(e?.message || String(e));
          await wait(3000);
        }
      }
    })();
    return () => {
      end.abort();
      todo.current = {show: [], drop: []};
      setThings([]);
      setChosen(0);
      setPress('new');
      if (session) {
        void api('/api/live', {method: 'POST', body: {step, session, end: true}}).catch(() => {});
      }
    };
  }, [on, asked, id]);

  // where in the picture (not in the mirror) a finger or the mouse is
  function place(e: React.PointerEvent<HTMLElement>): Point {
    let r = e.currentTarget.getBoundingClientRect();
    let part = (v: number) => Math.min(1, Math.max(0, v));
    let x = part((e.clientX - r.left) / r.width);
    return [flip ? 1 - x : x, part((e.clientY - r.top) / r.height)];
  }
  function follow(at: Point, to?: Point) {
    let box = to && [Math.min(at[0], to[0]), Math.min(at[1], to[1]), Math.abs(at[0] - to[0]), Math.abs(at[1] - to[1])];
    let old = things.find(t => t.id === chosen);
    if (!box && press !== 'new' && old) {
      todo.current.show.push({...old, places: [[at[0], at[1], press === 'add']]});
      return;
    }
    if (things.length >= 5) {
      ToastQueue.neutral('Five things are followed at once. Let go of one first.', {timeout: 4000});
      return;
    }
    let n = next.current++;
    let thing = {id: n, label: `Thing ${n}`};
    todo.current.show.push({...thing, ...(box ? {box} : {places: [[at[0], at[1], true]]})});
    setThings([...things, thing]);
    setChosen(n);
  }
  function letGo(gone: number) {
    todo.current.drop.push(gone);
    setThings(things.filter(t => t.id !== gone));
    if (chosen === gone) {
      setChosen(0);
      setPress('new');
    }
  }
  function save() {
    let v = video.current;
    if (!v || !over.current) {
      return;
    }
    let c = document.createElement('canvas');
    c.width = v.videoWidth;
    c.height = v.videoHeight;
    let ctx = c.getContext('2d')!;
    if (flip) {
      ctx.translate(c.width, 0);
      ctx.scale(-1, 1);
    }
    ctx.drawImage(v, 0, 0);
    ctx.setTransform(1, 0, 0, 1, 0, 0);
    ctx.drawImage(over.current, 0, 0, c.width, c.height);
    c.toBlob(b => b && void addFiles([new File([b], `Live ${new Date().toISOString().slice(0, 19).replace('T', ' ').replace(/:/g, '.')}.png`, {type: 'image/png', lastModified: Date.now()})]), 'image/png');
  }

  let items = answer?.items || [];
  let moves = items.map(i => i.movements).find(Boolean);
  let head = items.map(i => i.head).find(Boolean);
  let words = !on ? '' : id === 'mark' && !things.length ? 'Press on something in the picture' : id === 'mark' && answer?.lost?.length ? things.map(t => `${t.label}: ${answer!.lost!.includes(t.id) ? 'out of sight' : 'followed'}`).join(', ') : answer ? inWords(items) : error ? '' : 'Getting the model ready. The first time, it downloads';
  // said aloud when it changes, and at most every few seconds
  let [aloud, setAloud] = useState('');
  useEffect(() => {
    let t = setTimeout(() => setAloud(words), 1500);
    return () => clearTimeout(t);
  }, [words]);

  return (
    <section className="fu-live" aria-labelledby="live-see">
      <h2 id="live-see">What it sees</h2>
      <div className="fu-liverow">
        {!on ? <Btn primary disabled={from === 'asking'} onPress={() => start()}>{from === 'asking' ? 'Waiting for the camera' : 'Turn on the camera'}</Btn> : <Btn primary onPress={stop}>{from === 'file' ? 'Stop' : 'Turn off the camera'}</Btn>}
        <Btn onPress={() => pick.current?.click()}>Use a video file</Btn>
        <input ref={pick} type="file" accept="video/*" hidden aria-label="A video file" onChange={e => { void play(e.target.files?.[0]); e.target.value = ''; }} />
        {on && <Btn onPress={save}>Save this picture</Btn>}
        {on && <Check checked={flip} onChange={setFlip}>As in a mirror</Check>}
      </div>
      <div className="fu-livegrid">
        <div>
          <div className="fu-livepic" data-on={on || undefined} data-press={id === 'mark' || undefined}>
            <div onPointerDown={e => {
              if (id === 'mark' && on) {
                e.currentTarget.setPointerCapture(e.pointerId);
                let p = place(e);
                setDrawn({from: p, to: p});
              }
            }} onPointerMove={e => drawn && setDrawn({from: drawn.from, to: place(e)})} onPointerCancel={() => setDrawn(null)} onPointerUp={() => {
              if (drawn) {
                let {from: a, to: b} = drawn;
                setDrawn(null);
                follow(a, Math.abs(a[0] - b[0]) > 0.03 && Math.abs(a[1] - b[1]) > 0.03 ? b : undefined);
              }
            }}>
              <video ref={video} muted playsInline data-flip={flip || undefined} aria-label="The camera" />
              <canvas ref={over} aria-hidden />
              {count > 0 && <b className="fu-livecount" role="status">{count}</b>}
              {drawn && <i className="fu-livebox" style={{left: percent(flip ? 1 - Math.max(drawn.from[0], drawn.to[0]) : Math.min(drawn.from[0], drawn.to[0])), top: percent(Math.min(drawn.from[1], drawn.to[1])), width: percent(Math.abs(drawn.from[0] - drawn.to[0])), height: percent(Math.abs(drawn.from[1] - drawn.to[1]))}} />}
            </div>
            {!on && <p>The camera is off. The picture is read on this computer and not kept.</p>}
          </div>
          <p className="fu-livesay"><b>{words}</b>{on && answer && <span>{pace >= 0.1 ? `${pace.toFixed(1)} a second · ` : ''}{answer.ms} ms each · {answer.model}</span>}</p>
          <p className="fu-sr-only" role="status">{aloud}</p>
          {error && <p className="fu-livebad" role="alert">{error}</p>}
        </div>
        <div className="fu-liveside">
          <Picker label="Look for" selectedKey={id} onSelectionChange={k => { setId(String(k)); setOnly(''); setBehind('show'); }}>
            {LOOKS.map(l => <PickerItem key={l.id} id={l.id}>{l.label}</PickerItem>)}
          </Picker>
          <p>{look.about}</p>
          {cameras.length > 1 && from === 'camera' && (
            <Picker label="Camera" selectedKey={camera} onSelectionChange={k => void start(String(k))}>
              {cameras.map((c, n) => <PickerItem key={c.deviceId} id={c.deviceId}>{c.label || `Camera ${n + 1}`}</PickerItem>)}
            </Picker>
          )}
          {look.sizes && (
            <Picker label="Model" selectedKey={size[id] || look.sizes[0][0]} onSelectionChange={k => setSize({...size, [id]: String(k)})}>
              {look.sizes.map(([k, name, why]) => <PickerItem key={k} id={k} textValue={name}>{why ? `${name}: ${why}` : name}</PickerItem>)}
            </Picker>
          )}
          {!!look.at && <Slider label="At least this sure" minValue={0.05} maxValue={0.95} step={0.05} value={sure} formatOptions={{style: 'percent'}} onChange={v => setAt({...at, [id]: v})} />}
          {look.lists && <TextField label="Only these" description={`Such as ${look.lists}. Empty: all of them`} value={only} onChange={setOnly} />}
          {id === 'mark' && on && (
            <>
              <Btn onPress={() => follow([0.5, 0.5])}>Follow what’s in the middle</Btn>
              {things.length > 0 && (
                <>
                  <ul className="fu-livethings" aria-label="Followed">
                    {things.map(t => (
                      <li key={t.id}>
                        <button type="button" aria-pressed={chosen === t.id} onClick={() => setChosen(t.id)}><i style={{background: `rgb(${COLOURS[(t.id - 1) % COLOURS.length].join(' ')})`}} />{t.label}{answer?.lost?.includes(t.id) ? ', out of sight' : ''}</button>
                        <Btn small onPress={() => letGo(t.id)} label={`Let go of ${t.label}`}>Let go</Btn>
                      </li>
                    ))}
                  </ul>
                  <Pills label="A press" value={press} onChange={p => setPress(p as typeof press)} options={[['new', 'Follows another'], ['add', 'Adds to it'], ['less', 'Takes from it']]} />
                </>
              )}
            </>
          )}
          {id === 'mesh' && (
            <Picker label="Put on" selectedKey={face} onSelectionChange={k => setFace(k as PutOn)}>
              {PUT_ON.map(([k, name]) => <PickerItem key={k} id={k}>{name}</PickerItem>)}
            </Picker>
          )}
          {id === 'hands' && (
            <Picker label="From the fingertips" selectedKey={hands} onSelectionChange={k => { light.current = dark(); setHands(k as Glow); }}>
              {GLOW.map(([k, name]) => <PickerItem key={k} id={k}>{name}</PickerItem>)}
            </Picker>
          )}
          {id === 'hands' && <Signs signs={signs} set={to => { setSigns(to); keepSigns(to); }} />}
          {(id === 'people' || id === 'mark') && <Pills label={id === 'mark' ? 'Everything else' : 'Behind them'} value={behind} onChange={b => setBehind(b as Behind)} options={[['show', 'Show'], ['blur', 'Blur'], ['clear', 'Clear']]} />}
          {id === 'kinds' && <Bars label="What it is" items={items.map(i => ({name: i.label, value: i.confidence || 0}))} />}
          {head && <p>Head turned {Math.round(head.yaw)}° sideways, {Math.round(head.pitch)}° up or down, tilted {Math.round(head.roll)}°.</p>}
          {moves && <Bars label="Parts of the face that move most" items={Object.entries(moves).sort((a, b) => b[1] - a[1]).slice(0, 8).map(([name, value]) => ({name: name.replace(/([A-Z])/g, ' $1').toLowerCase(), value}))} />}
        </div>
      </div>
    </section>
  );
}

/** The microphone, its sound given to `on` as it comes; gives what turns it off. */
async function microphone(calm: boolean, on: (x: Float32Array, rate: number) => void, ended: () => void): Promise<() => void> {
  let sound = await navigator.mediaDevices.getUserMedia({audio: {echoCancellation: calm, noiseSuppression: calm, autoGainControl: calm}});
  let ctx = new AudioContext();
  let source = ctx.createMediaStreamSource(sound);
  let node = ctx.createScriptProcessor(4096, 1, 1);
  let quiet = ctx.createGain();
  quiet.gain.value = 0;
  node.onaudioprocess = e => on(e.inputBuffer.getChannelData(0), ctx.sampleRate);
  source.connect(node);
  node.connect(quiet).connect(ctx.destination);
  sound.getTracks().forEach(t => {
    t.onended = ended;
  });
  return () => {
    sound.getTracks().forEach(t => t.stop());
    node.disconnect();
    void ctx.close();
  };
}

const NO_MIC = 'This browser can’t use the microphone here. Open Fusion on this computer, or over https.';
const micSays = (e: any) => (WHY[e?.name] ? `The microphone ${WHY[e.name]}` : `The microphone didn’t start: ${e?.message || e}`);
const pcm64 = (x: Float32Array, rate: number) => base64(new Uint8Array(pcm16(x, rate).buffer));

function Sounds({off}: {off: () => void}) {
  let [heard, setHeard] = useState<Item[]>([]);
  let [log, setLog] = useState<{at: string; what: string}[]>([]);
  let [error, setError] = useState('');
  let [sure, setSure] = useState(0.3);
  let least = useRef(sure);
  least.current = sure;

  useEffect(() => {
    let done = false;
    let close = () => {};
    let last = new Float32Array(48000);  // the last second
    let rate = 48000;
    let before = '';
    let next = async () => {
      if (done) {
        return;
      }
      let began = performance.now();
      try {
        let r = await api<Answer>('/api/live', {method: 'POST', body: {step: 'sound.classify', params: {min_confidence: least.current, max: 5, never: ['Silence']}, sound: pcm64(last, rate)}});
        if (done) {
          return;
        }
        setError('');
        setHeard(r.items);
        let what = r.items[0]?.label || '';
        if (what && what !== before) {
          setLog(l => [{at: new Date().toLocaleTimeString([], {hour12: false}), what}, ...l].slice(0, 20));
        }
        before = what;
      } catch (e: any) {
        setError(e?.message || String(e));
      }
      setTimeout(next, Math.max(50, 500 - (performance.now() - began)));
    };
    // (as it is: what a call takes away as noise is what this listens for)
    microphone(false, (x, r) => {
      if (r !== rate) {
        rate = r;
        last = new Float32Array(Math.ceil(r));
      }
      last.copyWithin(0, x.length);
      last.set(x, last.length - x.length);
    }, off).then(c => {
      close = c;
      done ? c() : setTimeout(next, 700);
    }, e => {
      ToastQueue.negative(micSays(e));
      off();
    });
    return () => {
      done = true;
      close();
    };
  }, [off]);
  return (
    <div className="fu-livegrid">
      <div>
        {heard.length ? <Bars label="Heard now" items={heard.map(i => ({name: i.label, value: i.confidence || 0}))} /> : <p>Nothing it is sure of.</p>}
        {error && <p className="fu-livebad" role="alert">{error}</p>}
      </div>
      <div className="fu-liveside">
        <Slider label="At least this sure" minValue={0.05} maxValue={0.95} step={0.05} value={sure} formatOptions={{style: 'percent'}} onChange={setSure} />
        <ol className="fu-livelog" aria-label="Heard so far" aria-live="polite">{log.map((l, n) => <li key={l.at + n}><time>{l.at}</time> {l.what}</li>)}</ol>
      </div>
    </div>
  );
}

interface Line {start: number; end?: number; text: string}
interface Written {final: Line[]; now: Line | null; model: string; ms: number}
const clock = (s: number) => `${Math.floor(s / 60)}:${String(Math.floor(s % 60)).padStart(2, '0')}`;
/** What the speech model is asked to hear, by its code. */
const SPOKEN = ['pa', 'ur', 'hi', 'en', 'ar', 'bn', 'zh', 'fr', 'de', 'id', 'it', 'ja', 'ko', 'fa', 'pl', 'pt', 'ru', 'es', 'ta', 'tr', 'uk', 'vi'];

/** Words written as they are said: finished lines stay, the last one changes until the speaker rests. */
function Words({on, off, step, spoken, lines, setLines}: {on: boolean; off: () => void; step: string; spoken: string; lines: Line[]; setLines: (f: (l: Line[]) => Line[]) => void}) {
  let [now, setNow] = useState<Line | null>(null);
  let [by, setBy] = useState<{model: string; ms: number} | null>(null);
  let [error, setError] = useState('');

  useEffect(() => {
    if (!on) {
      return;
    }
    let session = some();
    let done = false;
    let close = () => {};
    let waiting: Float32Array[] = [];
    let held = 0;
    let rate = 48000;
    let ask = (end: boolean) => {
      let x = new Float32Array(held);
      let at = 0;
      for (let w of waiting) {
        x.set(w, at);
        at += w.length;
      }
      waiting = [];
      held = 0;
      return api<Written>('/api/live', {method: 'POST', body: {step, session, end, params: spoken ? {language: spoken} : {}, sound: pcm64(x, rate)}});
    };
    let add = (r: Written) => {
      if (r.final.length) {
        setLines(l => [...l, ...r.final]);
      }
      setNow(r.now);
      setError('');
      r.model && setBy({model: r.model, ms: r.ms});
    };
    let going: Promise<unknown> = Promise.resolve();
    let loop = async () => {
      while (!done) {
        if (held < rate * 0.4) {
          await new Promise(r => setTimeout(r, 100));
          continue;
        }
        try {
          add(await ask(false));
        } catch (e: any) {
          setError(e?.message || String(e));
          await new Promise(r => setTimeout(r, 3000));
        }
      }
    };
    microphone(true, (x, r) => {
      rate = r;
      waiting.push(x.slice());
      held += x.length;
      // (a model that is still downloading gets the last 50 seconds)
      while (held > 50 * r) {
        held -= waiting.shift()!.length;
      }
    }, off).then(c => {
      close = c;
      if (done) {
        c();
      } else {
        going = loop();
      }
    }, e => {
      ToastQueue.negative(micSays(e));
      off();
    });
    return () => {
      done = true;
      close();
      // the last words, once what was on its way is back
      void going.then(() => ask(true)).then(add, () => setNow(null));
    };
  }, [on, off, step, spoken, setLines]);

  return (
    <div>
      <div className="fu-livewords" tabIndex={0} aria-label="What is said">
        <div role="log" aria-live="polite">{lines.map((l, n) => <p key={n} dir="auto"><time>{clock(l.start)}</time>{l.text}</p>)}</div>
        {now && <p dir="auto" data-now><time>{clock(now.start)}</time>{now.text}</p>}
        {!lines.length && !now && <p>{!on ? '' : by ? 'Say something.' : 'Say something. The first words take a few seconds, or longer while the model downloads.'}</p>}
      </div>
      {by && <p className="fu-livesay"><span>{by.model} · {by.ms} ms each</span></p>}
      {error && <p className="fu-livebad" role="alert">{error}</p>}
    </div>
  );
}

function Listening({turn}: {turn: React.RefObject<() => void>}) {
  let [on, setOn] = useState(false);
  let [what, setWhat] = useState<'sounds' | 'words'>('sounds');
  let [step, setStep] = useState('asr.parakeet');
  let [spoken, setSpoken] = useState('');
  let [lines, setLines] = useState<Line[]>([]);
  let off = useCallback(() => setOn(false), []);
  // (a sign made to the camera starts and stops the words)
  turn.current = () => {
    if (on && what === 'words') {
      setOn(false);
    } else if (navigator.mediaDevices) {
      setWhat('words');
      setOn(true);
    }
  };
  let whole = () => lines.map(l => l.text).join('\n');
  return (
    <section className="fu-live" aria-labelledby="live-hear">
      <h2 id="live-hear">What it hears</h2>
      <div className="fu-liverow">
        <Pills label="Listen for" value={what} onChange={w => { setOn(false); setWhat(w as typeof what); }} options={[['sounds', 'Sounds'], ['words', 'Words']]} />
        {on ? <Btn primary onPress={off}>Turn off the microphone</Btn> : <Btn primary onPress={() => (navigator.mediaDevices ? setOn(true) : ToastQueue.negative(NO_MIC))}>Turn on the microphone</Btn>}
      </div>
      {what === 'sounds' ? (on ? <Sounds off={off} /> : <p>Names the sounds around you, of 521 kinds: speech, a dog, a doorbell, rain. It never says whose voice it is.</p>) : (
        <>
          <p>Writes down what is said, as it is said. Neither the sound nor the words are kept unless you save them.</p>
          <div className="fu-livegrid">
            <Words on={on} off={off} step={step} spoken={step === 'asr.whisper' ? spoken : ''} lines={lines} setLines={setLines} />
            <div className="fu-liveside">
              <Picker label="Model" selectedKey={step} onSelectionChange={k => { setOn(false); setStep(String(k)); }}>
                <PickerItem id="asr.parakeet" textValue="Parakeet">Parakeet: quick, 25 European languages</PickerItem>
                <PickerItem id="asr.whisper" textValue="Your speech model">Your speech model: Punjabi, Urdu and the rest, slower</PickerItem>
              </Picker>
              {step === 'asr.whisper' && (
                <Picker label="Language" selectedKey={spoken || 'auto'} onSelectionChange={k => { setOn(false); setSpoken(k === 'auto' ? '' : String(k)); }}>
                  {[<PickerItem key="auto" id="auto">It tells by itself</PickerItem>, ...SPOKEN.map(l => <PickerItem key={l} id={l}>{language(l)}</PickerItem>)]}
                </Picker>
              )}
              {lines.length > 0 && (
                <div className="fu-liverow">
                  <Btn onPress={() => void navigator.clipboard.writeText(whole()).then(() => ToastQueue.positive('Copied', {timeout: 2000}), e => ToastQueue.negative(e?.message || String(e)))}>Copy</Btn>
                  <Btn onPress={() => void addFiles([new File([whole() + '\n'], `Said ${new Date().toISOString().slice(0, 19).replace('T', ' ').replace(/:/g, '.')}.txt`, {type: 'text/plain', lastModified: Date.now()})])}>Save the words</Btn>
                  <Btn onPress={() => setLines([])}>Clear</Btn>
                </div>
              )}
            </div>
          </div>
        </>
      )}
    </section>
  );
}

export function LivePage(): ReactNode {
  let turn = useRef(() => {});
  return (
    <PlacePage title="Live" lead="What this computer sees and hears right now. Nothing is kept.">
      <Watching turnWords={() => turn.current()} />
      <Listening turn={turn} />
    </PlacePage>
  );
}
