// Recording with this computer's (or phone's) microphone. It goes on while you move around the app, with a bar that
// says so; what's recorded is added like any other file when you stop.
import {useEffect, useState, useSyncExternalStore} from 'react';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {clock} from '../format';
import {Btn} from '../ui/fusion';
import {addFiles} from './add';

interface Rec {state: 'off' | 'asking' | 'on' | 'paused'; since: number; before: number}
const OFF: Rec = {state: 'off', since: 0, before: 0};
// (the first the browser can write; each is a kind of file the archive takes)
const TYPES: [string, string][] = [
  ['audio/mp4;codecs=mp4a.40.2', 'm4a'], ['audio/ogg;codecs=opus', 'ogg'], ['audio/webm;codecs=opus', 'weba'], ['audio/mp4', 'm4a']
];

let rec: Rec = OFF;
let recorder: MediaRecorder | null = null;
let keepIt = true;
const watchers = new Set<() => void>();
const set = (r: Rec) => {
  rec = r;
  watchers.forEach(f => f());
};

export const useRecording = () => useSyncExternalStore(f => {
  watchers.add(f);
  return () => watchers.delete(f);
}, () => rec);

const WHY: Record<string, string> = {
  NotAllowedError: 'The microphone isn’t allowed. Allow it for Fusion in the browser’s (or the system’s) settings, then try again.',
  NotFoundError: 'No microphone was found. Connect one, then try again.',
  NotReadableError: 'Another app is using the microphone. Close it there, then try again.'
};

export async function record() {
  if (rec.state !== 'off') {
    return;
  }
  if (!navigator.mediaDevices?.getUserMedia || typeof MediaRecorder === 'undefined') {
    ToastQueue.negative('This browser can’t record here. Open Fusion on this computer, or over https.');
    return;
  }
  set({...OFF, state: 'asking'});
  let sound: MediaStream;
  try {
    sound = await navigator.mediaDevices.getUserMedia({audio: true});
  } catch (e: any) {
    set(OFF);
    ToastQueue.negative(WHY[e?.name] || `The microphone didn’t start: ${e?.message || e}`);
    return;
  }
  let [type, ext] = TYPES.find(([t]) => MediaRecorder.isTypeSupported(t)) || ['', 'weba'];
  let parts: Blob[] = [];
  let began = new Date();
  recorder = new MediaRecorder(sound, type ? {mimeType: type} : undefined);
  recorder.ondataavailable = e => e.data.size && parts.push(e.data);
  recorder.onstop = () => {
    sound.getTracks().forEach(t => t.stop());
    recorder = null;
    set(OFF);
    if (keepIt && parts.length) {
      let two = (n: number) => String(n).padStart(2, '0');
      let name = `${began.getFullYear()}-${two(began.getMonth() + 1)}-${two(began.getDate())} ${two(began.getHours())}.${two(began.getMinutes())} Recording.${ext}`;
      void addFiles([new File(parts, name, {type, lastModified: began.getTime()})]);
    }
  };
  // (the microphone taken away ends it, with what was recorded kept)
  sound.getTracks().forEach(t => {
    t.onended = () => recorder?.state !== 'inactive' && recorder?.stop();
  });
  keepIt = true;
  recorder.start(1000);
  set({state: 'on', since: Date.now(), before: 0});
}

const lasted = (r: Rec) => r.before + (r.state === 'on' ? Date.now() - r.since : 0);

export function stopRecording(keep = true) {
  keepIt = keep;
  recorder?.stop();
}

function pause() {
  if (rec.state === 'on') {
    recorder?.pause();
    set({state: 'paused', since: 0, before: lasted(rec)});
  } else {
    recorder?.resume();
    set({state: 'on', since: Date.now(), before: rec.before});
  }
}

window.addEventListener('beforeunload', e => {
  if (rec.state !== 'off') {
    e.preventDefault();
  }
});

/** Said on every page while a recording goes. */
export function RecordBar() {
  let r = useRecording();
  let [, tick] = useState(0);
  let [sure, setSure] = useState(false);
  useEffect(() => {
    setSure(false);
    if (r.state !== 'on') {
      return;
    }
    let t = setInterval(() => tick(n => n + 1), 500);
    return () => clearInterval(t);
  }, [r.state]);
  if (r.state === 'off') {
    return null;
  }
  return (
    <div className="fu-recbar" role="region" aria-label="Recording">
      <span className="fu-recdot" data-on={r.state === 'on' || undefined} aria-hidden />
      <b role="status">{r.state === 'asking' ? 'Waiting for the microphone' : r.state === 'paused' ? 'Paused' : 'Recording'}</b>
      {r.state !== 'asking' && <span className="fu-rectime">{clock(lasted(r) / 1000)}</span>}
      {r.state !== 'asking' && (sure ? (
        <>
          <Btn onPress={() => stopRecording(false)}>Throw it away</Btn>
          <Btn onPress={() => setSure(false)}>Keep going</Btn>
        </>
      ) : (
        <>
          <Btn onPress={() => setSure(true)}>Cancel</Btn>
          <Btn onPress={pause}>{r.state === 'on' ? 'Pause' : 'Go on'}</Btn>
          <Btn primary onPress={() => stopRecording()}>Stop and save</Btn>
        </>
      ))}
    </div>
  );
}
