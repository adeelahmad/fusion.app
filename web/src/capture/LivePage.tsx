// /capture/live - what this computer sees and hears right now: a camera (or a video file) read frame by frame and the
// microphone second by second, by models on this computer (POST /api/live, ADR-179). Nothing is kept unless you save
// the picture yourself.
import {ReactNode, useCallback, useEffect, useRef, useState} from 'react';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {Slider} from '@react-spectrum/s2/Slider';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {api} from '../api';
import {PlacePage} from '../place/parts';
import {Mask, maskCanvas} from '../resources/CutOut';
import {Btn, Check, Pills} from '../ui/fusion';
import {addFiles} from './add';
import {base64, pcm16} from './sound';
import './live.css';

type Point = [number, number, number?];
interface Item {
  label: string; confidence?: number; box?: [number, number, number, number];
  points?: Record<string, Point>; mesh?: Point[]; mask?: Mask;
  side?: string; gesture?: string; movements?: Record<string, number>; head?: {pitch: number; yaw: number; roll: number};
  left_hand?: Item; right_hand?: Item; face?: Item;
}
interface Answer {items: Item[]; words: string; model: string; ms: number}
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
  {id: 'mark', label: 'What I press on', step: 'image.touch', at: 0, about: 'Press on something in the picture: it’s cut out, and stays cut out while it’s there.'}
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

/** Draws what was found over the picture (`flip`: the picture is shown as in a mirror). */
function draw(canvas: HTMLCanvasElement, video: HTMLVideoElement, items: Item[], flip: boolean, behind: Behind) {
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
    let [r, g, b] = COLOURS[n % COLOURS.length].map(v => Math.round(v * 0.85));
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

function Bars({items, label}: {items: {name: string; value: number}[]; label: string}) {
  return (
    <ul className="fu-livebars" aria-label={label}>
      {items.map(i => (
        <li key={i.name}><span>{i.name}</span><span className="fu-livebar" aria-hidden><i style={{width: percent(i.value)}} /></span><b>{percent(i.value)}</b></li>
      ))}
    </ul>
  );
}

function Watching() {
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
  let [mark, setMark] = useState<Point | null>(null);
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
  if (id === 'mark' && mark) {
    params.strokes = [{on: true, places: [mark]}];
  }
  let asked = JSON.stringify([look.step, params]);
  let shown = useRef({flip, behind});
  shown.current = {flip, behind};

  // one frame after another: the next is taken when the last is answered, so a slow computer only gets slower
  useEffect(() => {
    let canvas = over.current;
    canvas?.getContext('2d')?.clearRect(0, 0, canvas.width, canvas.height);
    setAnswer(null);
    if (!on || (id === 'mark' && !mark)) {
      return;
    }
    let end = new AbortController();
    let frame = document.createElement('canvas');
    let [step, settings] = JSON.parse(asked);
    let wait = (ms: number) => new Promise(r => setTimeout(r, ms));
    let last = 0;
    void (async () => {
      while (!end.signal.aborted) {
        let v = video.current;
        if (!v || !v.videoWidth || document.hidden) {
          await wait(200);
          continue;
        }
        let k = Math.min(1, 640 / Math.max(v.videoWidth, v.videoHeight));
        frame.width = Math.round(v.videoWidth * k);
        frame.height = Math.round(v.videoHeight * k);
        frame.getContext('2d')!.drawImage(v, 0, 0, frame.width, frame.height);
        try {
          let r = await api<Answer>('/api/live', {method: 'POST', signal: end.signal, body: {step, params: settings, picture: frame.toDataURL('image/jpeg', 0.85)}});
          if (end.signal.aborted) {
            return;
          }
          let now = performance.now();
          setPace(p => (last ? p * 0.7 + (1000 / (now - last)) * 0.3 : 0));
          last = now;
          setError('');
          setAnswer(r);
          if (over.current && video.current) {
            draw(over.current, video.current, r.items, shown.current.flip, shown.current.behind);
          }
        } catch (e: any) {
          if (end.signal.aborted) {
            return;
          }
          setError(e?.message || String(e));
          await wait(3000);
        }
      }
    })();
    return () => end.abort();
  }, [on, asked, id, mark]);

  function press(e: React.PointerEvent<HTMLElement>) {
    if (id !== 'mark' || !on) {
      return;
    }
    let r = e.currentTarget.getBoundingClientRect();
    let x = (e.clientX - r.left) / r.width;
    setMark([flip ? 1 - x : x, (e.clientY - r.top) / r.height]);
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
  let words = !on ? '' : id === 'mark' && !mark ? 'Press on something in the picture' : answer ? inWords(items) : error ? '' : 'Getting the model ready. The first time, it downloads';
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
            <div onPointerDown={press}>
              <video ref={video} muted playsInline data-flip={flip || undefined} aria-label="The camera" />
              <canvas ref={over} aria-hidden />
            </div>
            {!on && <p>The camera is off. The picture is read on this computer and not kept.</p>}
          </div>
          <p className="fu-livesay"><b>{words}</b>{on && answer && <span>{pace >= 0.1 ? `${pace.toFixed(1)} a second · ` : ''}{answer.ms} ms each · {answer.model}</span>}</p>
          <p className="fu-sr-only" role="status">{aloud}</p>
          {error && <p className="fu-livebad" role="alert">{error}</p>}
        </div>
        <div className="fu-liveside">
          <Picker label="Look for" selectedKey={id} onSelectionChange={k => { setId(String(k)); setMark(null); setOnly(''); setBehind('show'); }}>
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
          {id === 'people' && <Pills label="Behind them" value={behind} onChange={b => setBehind(b as Behind)} options={[['show', 'Show'], ['blur', 'Blur'], ['clear', 'Clear']]} />}
          {id === 'kinds' && <Bars label="What it is" items={items.map(i => ({name: i.label, value: i.confidence || 0}))} />}
          {head && <p>Head turned {Math.round(head.yaw)}° sideways, {Math.round(head.pitch)}° up or down, tilted {Math.round(head.roll)}°.</p>}
          {moves && <Bars label="Parts of the face that move most" items={Object.entries(moves).sort((a, b) => b[1] - a[1]).slice(0, 8).map(([name, value]) => ({name: name.replace(/([A-Z])/g, ' $1').toLowerCase(), value}))} />}
        </div>
      </div>
    </section>
  );
}

function Listening() {
  let [state, setState] = useState<'off' | 'asking' | 'on'>('off');
  let [heard, setHeard] = useState<Item[]>([]);
  let [log, setLog] = useState<{at: string; what: string}[]>([]);
  let [error, setError] = useState('');
  let end = useRef<(() => void) | null>(null);
  let [sure, setSure] = useState(0.3);
  let least = useRef(sure);
  least.current = sure;
  useEffect(() => () => end.current?.(), []);

  async function start() {
    if (!navigator.mediaDevices?.getUserMedia) {
      ToastQueue.negative('This browser can’t use the microphone here. Open Fusion on this computer, or over https.');
      return;
    }
    setState('asking');
    setError('');
    let sound: MediaStream;
    try {
      // (as it is: what a call takes away as noise is what this listens for)
      sound = await navigator.mediaDevices.getUserMedia({audio: {echoCancellation: false, noiseSuppression: false, autoGainControl: false}});
    } catch (e: any) {
      setState('off');
      ToastQueue.negative(WHY[e?.name] ? `The microphone ${WHY[e.name]}` : `The microphone didn’t start: ${e?.message || e}`);
      return;
    }
    let ctx = new AudioContext();
    let source = ctx.createMediaStreamSource(sound);
    let node = ctx.createScriptProcessor(4096, 1, 1);
    let quiet = ctx.createGain();
    quiet.gain.value = 0;
    let last = new Float32Array(Math.ceil(ctx.sampleRate));  // the last second
    node.onaudioprocess = e => {
      let x = e.inputBuffer.getChannelData(0);
      last.copyWithin(0, x.length);
      last.set(x, last.length - x.length);
    };
    source.connect(node);
    node.connect(quiet).connect(ctx.destination);
    let done = false;
    let stop = () => {
      done = true;
      end.current = null;
      sound.getTracks().forEach(t => t.stop());
      void ctx.close();
      setState('off');
      setHeard([]);
    };
    end.current = stop;
    sound.getTracks().forEach(t => {
      t.onended = stop;
    });
    setState('on');
    let before = '';
    let next = async () => {
      if (done) {
        return;
      }
      let began = performance.now();
      try {
        let sound = base64(new Uint8Array(pcm16(last, ctx.sampleRate).buffer));
        let r = await api<Answer>('/api/live', {method: 'POST', body: {step: 'sound.classify', params: {min_confidence: least.current, max: 5, never: ['Silence']}, sound}});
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
    setTimeout(next, 700);
  }

  return (
    <section className="fu-live" aria-labelledby="live-hear">
      <h2 id="live-hear">What it hears</h2>
      <div className="fu-liverow">
        {state === 'on' ? <Btn primary onPress={() => end.current?.()}>Turn off the microphone</Btn> : <Btn primary disabled={state === 'asking'} onPress={start}>{state === 'asking' ? 'Waiting for the microphone' : 'Turn on the microphone'}</Btn>}
      </div>
      {state !== 'on' ? <p>Names the sounds around you, of 521 kinds: speech, a dog, a doorbell, rain. It never says whose voice it is.</p> : (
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
      )}
    </section>
  );
}

export function LivePage(): ReactNode {
  return (
    <PlacePage title="Live" lead="What this computer sees and hears right now. Nothing is kept.">
      <Watching />
      <Listening />
    </PlacePage>
  );
}
