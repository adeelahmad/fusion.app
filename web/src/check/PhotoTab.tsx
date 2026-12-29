// Would this photo do as a passport or badge photo? The camera is checked as you stand before it, and the photo takes
// itself when all is right (POST /api/photo, ADR-179). The face is measured, never recognised.
import {useCallback, useEffect, useRef, useState} from 'react';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {api} from '../api';
import {addFiles} from '../capture/add';
import {Act} from '../place/parts';
import {Btn, Check} from '../ui/fusion';
import {Status, frameOf, jpegOf, percent, useAnswer} from './thing';

interface Rule {name: string; say: string; fail: string}
interface Checked {ok: boolean; checks: {id: string; name: string; ok: boolean; fix?: string}[]; rules: {name: string; ok: boolean; sure: number}[]; part?: [number, number, number, number]; ms: number}

/** Width and height in pixels when saved (300 dots an inch, twice that for the smallest). */
const KINDS: {id: string; name: string; size: [number, number]; rules: string[]}[] = [
  {id: 'passport', name: 'Passport or ID, 35 × 45 mm', size: [827, 1063], rules: ['glasses', 'hat', 'ears']},
  {id: 'square', name: 'Passport or visa, 2 × 2 inches', size: [1200, 1200], rules: ['glasses', 'hat', 'ears']},
  {id: 'badge', name: 'Badge or profile', size: [800, 800], rules: ['dark']}
];
const RULES: Record<string, Rule> = {
  glasses: {name: 'No glasses', say: 'a person with bare eyes, wearing no glasses', fail: 'a person wearing glasses'},
  hat: {name: 'No hat', say: 'a person with a bare head', fail: 'a person wearing a hat or a cap'},
  ears: {name: 'No headphones', say: 'a person with nothing on their ears', fail: 'a person wearing headphones'},
  dark: {name: 'No sunglasses', say: 'a person whose eyes can be seen', fail: 'a person wearing dark sunglasses'}
};

function List({r, quick}: {r: Checked; quick?: boolean}) {
  return (
    <ul className="fu-checks" aria-label="What was checked">
      {r.checks.map(c => <li key={c.id} data-ok={c.ok}><b>{c.name}</b><span>{c.ok ? 'Right' : c.fix}</span></li>)}
      {!quick && r.rules.map(c => <li key={c.name} data-ok={c.ok}><b>{c.name}</b><span>{c.ok ? 'Right' : 'It doesn’t look so'}{c.sure < 0.7 ? '. It isn’t sure: look yourself' : ''}</span></li>)}
    </ul>
  );
}

export function PhotoTab() {
  let [id, setId] = useState('passport');
  let kind = KINDS.find(k => k.id === id)!;
  let [rules, setRules] = useState<Rule[]>(kind.rules.map(r => RULES[r]));
  let [say, setSay] = useState('');
  let [fail, setFail] = useState('');
  let [photo, setPhoto] = useState<string | null>(null);
  let [on, setOn] = useState<'off' | 'asking' | 'on'>('off');
  let [itself, setItself] = useState(true);
  let [now, setNow] = useState<Checked | null>(null);
  let [lost, setLost] = useState('');
  let video = useRef<HTMLVideoElement>(null);
  let stream = useRef<MediaStream | null>(null);
  let pick = useRef<HTMLInputElement>(null);
  let auto = useRef(itself);
  auto.current = itself;
  let {data, error, busy} = useAnswer<Checked>('/api/photo', photo ? {image: photo, kind: id, rules} : null);

  let stop = useCallback(() => {
    stream.current?.getTracks().forEach(t => t.stop());
    stream.current = null;
    setOn('off');
    setNow(null);
    setLost('');
  }, []);
  useEffect(() => stop, [stop]);
  let snap = useCallback(() => {
    let v = video.current;
    if (v?.videoWidth) {
      setPhoto(frameOf(v, v.videoWidth, v.videoHeight, 2400));
      stop();
    }
  }, [stop]);

  async function start() {
    if (!navigator.mediaDevices?.getUserMedia) {
      ToastQueue.negative('This browser can’t use the camera here. Open Fusion on this computer, or over https.');
      return;
    }
    setPhoto(null);
    setOn('asking');
    try {
      let s = await navigator.mediaDevices.getUserMedia({video: {width: {ideal: 1920}, height: {ideal: 1080}, facingMode: 'user'}});
      if (!video.current) {
        s.getTracks().forEach(t => t.stop());
        return;
      }
      stream.current = s;
      s.getVideoTracks()[0].onended = stop;
      video.current.srcObject = s;
      await video.current.play();
      setOn('on');
    } catch (e: any) {
      stop();
      ToastQueue.negative(e?.name === 'NotAllowedError' ? 'The camera isn’t allowed. Allow it for Fusion in the browser’s settings, then try again.' : e?.name === 'NotFoundError' ? 'No camera was found. Connect one, or use a photo you have.' : `The camera didn’t start: ${e?.message || e}`);
    }
  }

  useEffect(() => {
    if (on !== 'on') {
      return;
    }
    let end = new AbortController();
    let wait = (ms: number) => new Promise(r => setTimeout(r, ms));
    void (async () => {
      let right = 0;
      while (!end.signal.aborted) {
        let v = video.current;
        if (!v?.videoWidth || document.hidden) {
          await wait(200);
          continue;
        }
        try {
          let r = await api<Checked>('/api/photo', {method: 'POST', signal: end.signal, body: {image: frameOf(v, v.videoWidth, v.videoHeight, 1280), kind: id, quick: true}});
          if (end.signal.aborted) {
            return;
          }
          setLost('');
          setNow(r);
          // (twice in a row: not while the head is still moving)
          right = r.ok ? right + 1 : 0;
          if (right >= 2 && auto.current) {
            snap();
            return;
          }
        } catch (e: any) {
          if (end.signal.aborted) {
            return;
          }
          setLost(e?.message || String(e));
          await wait(3000);
        }
      }
    })();
    return () => end.abort();
  }, [on, id, snap]);

  async function cut(): Promise<Blob | null> {
    let [w, h] = kind.size;
    let img = new Image();
    img.src = photo!;
    await img.decode();
    let [x, y, pw, ph] = data!.part!;
    let c = document.createElement('canvas');
    c.width = w;
    c.height = h;
    let ctx = c.getContext('2d')!;
    ctx.fillStyle = '#fff';
    ctx.fillRect(0, 0, w, h);
    ctx.imageSmoothingQuality = 'high';
    ctx.drawImage(img, x * img.naturalWidth, y * img.naturalHeight, pw * img.naturalWidth, ph * img.naturalHeight, 0, 0, w, h);
    return new Promise(ok => c.toBlob(ok, 'image/jpeg', 0.95));
  }
  let title = `${id === 'badge' ? 'Badge' : 'Passport'} photo ${new Date().toISOString().slice(0, 10)}.jpg`;
  async function keep(to: 'fusion' | 'download') {
    try {
      let b = await cut();
      if (!b) {
        return;
      }
      if (to === 'fusion') {
        void addFiles([new File([b], title, {type: 'image/jpeg', lastModified: Date.now()})]);
        return;
      }
      let a = document.createElement('a');
      a.href = URL.createObjectURL(b);
      a.download = title;
      a.click();
      setTimeout(() => URL.revokeObjectURL(a.href), 10000);
    } catch (e: any) {
      ToastQueue.negative(e?.message || String(e));
    }
  }

  let first = now?.checks.find(c => !c.ok);
  let all = data ? [...data.checks, ...data.rules] : [];
  let good = all.filter(c => c.ok).length;
  return (
    <div className="fu-checkgrid">
      <div className="fu-makeform">
        <Picker label="What it is for" selectedKey={id} onSelectionChange={k => {
          let to = KINDS.find(x => x.id === k)!;
          setId(to.id);
          setRules(to.rules.map(r => RULES[r]));
        }}>
          {KINDS.map(k => <PickerItem key={k.id} id={k.id}>{k.name}</PickerItem>)}
        </Picker>
        <div className="fu-makerow">
          {on === 'on' ? <><Btn primary onPress={snap}>Take it now</Btn><Btn onPress={stop}>Turn off the camera</Btn></> : <Btn primary disabled={on === 'asking'} onPress={() => void start()}>{on === 'asking' ? 'Waiting for the camera' : photo ? 'Take another' : 'Use the camera'}</Btn>}
          <Btn onPress={() => pick.current?.click()}>Use a photo</Btn>
          <input ref={pick} type="file" accept="image/*" hidden aria-label="A photo" onChange={e => {
            let f = e.target.files?.[0];
            e.target.value = '';
            if (f) {
              stop();
              jpegOf(f, 2400).then(setPhoto, () => ToastQueue.negative(`${f!.name} couldn’t be opened. Try a JPEG or PNG.`));
            }
          }} />
        </div>
        <Check checked={itself} onChange={setItself}>Take it by itself when all is right</Check>
        <div className="fu-idphoto" data-on={on === 'on' || !!photo || undefined} data-kind={id}>
          <div hidden={on !== 'on'}>
            <video ref={video} muted playsInline aria-label="The camera" />
            <i aria-hidden data-ok={now?.ok || undefined} />
          </div>
          {photo && <div><img src={photo} alt="The photo" />{data?.part && <s aria-hidden style={{left: `${data.part[0] * 100}%`, top: `${data.part[1] * 100}%`, width: `${data.part[2] * 100}%`, height: `${data.part[3] * 100}%`}} />}</div>}
          {on !== 'on' && !photo && <p>Stand a step before a plain, light wall, with the light from the front. The photo is read on this computer and not kept.</p>}
        </div>
        <fieldset className="fu-rules">
          <legend>Also look for</legend>
          {rules.length > 0 && <ul className="fu-makefiles">{rules.map((r, n) => <li key={r.name + n}><Act icon="close" onPress={() => setRules(rules.filter((_, i) => i !== n))}>{r.name}</Act></li>)}</ul>}
          <TextField label="What must be so" description="In your own words, such as “a person in a blue shirt”" value={say} onChange={setSay} />
          <TextField label="What it looks like when it isn’t" description="Such as “a person in a shirt of another colour”. You can leave it out, but it is surer with it" value={fail} onChange={setFail} />
          <div><Btn disabled={!say.trim() || rules.length >= 20} onPress={() => {
            setRules([...rules, {name: say.trim(), say: say.trim(), fail: fail.trim()}]);
            setSay('');
            setFail('');
          }}>Add it</Btn></div>
        </fieldset>
      </div>
      <section className="fu-checkout" aria-label="How the photo does" aria-busy={busy}>
        {on === 'on' ? (
          <>
            <h2 role="status">{!now ? 'Getting ready' : first ? first.fix : itself ? 'Hold still' : 'All right: take it'}</h2>
            {now && <List r={now} quick />}
            {lost && <p className="fu-makenote" data-bad role="alert">{lost}</p>}
          </>
        ) : (
          <>
            {data && photo && (
              <>
                <h2>{data.ok ? 'This photo will do' : `${all.length - good} of ${all.length} to put right`}</h2>
                <ul className="fu-livebars" aria-label="Ready"><li><span>Ready</span><span className="fu-livebar" aria-hidden><i style={{width: percent(good / all.length)}} /></span><b>{percent(good / all.length)}</b></li></ul>
                <List r={data} />
                {data.part && (
                  <div className="fu-makerow">
                    <Btn primary={data.ok} onPress={() => void keep('download')}>Download it, cut to size</Btn>
                    <Btn onPress={() => void keep('fusion')}>Keep it in Fusion</Btn>
                  </div>
                )}
              </>
            )}
            <Status busy={busy} error={error} first={!data}>{!photo ? 'Take a photo, or use one you have.' : 'This is a help, not a promise: the office that takes the photo has the last word.'}</Status>
          </>
        )}
      </section>
    </div>
  );
}
