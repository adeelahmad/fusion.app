// What a check is about: a text, a picture or a sound, typed, pasted, dropped or picked. Nothing is kept.
import {ReactNode, useEffect, useId, useRef, useState} from 'react';
import {TextArea} from '@react-spectrum/s2/TextArea';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {api} from '../api';
import {wavOf} from '../capture/sound';
import {Btn} from '../ui/fusion';

export interface Thing {text: string; image?: string; sound?: string; name?: string}
export const EMPTY: Thing = {text: ''};
export const given = (t: Thing) => !!(t.image || t.sound || t.text.trim());
export const sent = (t: Thing) => (t.image ? {image: t.image} : t.sound ? {sound: t.sound} : {text: t.text});

/** A picture as a JPEG, no side longer than `most`, the way up it is meant to be. */
export async function jpegOf(file: Blob, most = 1600): Promise<string> {
  let url = URL.createObjectURL(file);
  try {
    let img = new Image();
    img.src = url;
    await img.decode();
    return frameOf(img, img.naturalWidth, img.naturalHeight, most);
  } finally {
    URL.revokeObjectURL(url);
  }
}

export function frameOf(from: CanvasImageSource, w: number, h: number, most: number): string {
  let k = Math.min(1, most / Math.max(w, h));
  let c = document.createElement('canvas');
  c.width = Math.max(1, Math.round(w * k));
  c.height = Math.max(1, Math.round(h * k));
  let ctx = c.getContext('2d')!;
  ctx.fillStyle = '#fff';
  ctx.fillRect(0, 0, c.width, c.height);
  ctx.drawImage(from, 0, 0, c.width, c.height);
  return c.toDataURL('image/jpeg', 0.92);
}

export function ThingBox({label, value, onChange, sounds = true}: {label: string; value: Thing; onChange: (t: Thing) => void; sounds?: boolean}) {
  let pick = useRef<HTMLInputElement>(null);
  let id = useId();
  async function take(f?: File | null) {
    if (!f) {
      return;
    }
    try {
      if (f.type.startsWith('image/')) {
        onChange({text: '', image: await jpegOf(f), name: f.name});
      } else if (sounds && (f.type.startsWith('audio/') || f.type.startsWith('video/'))) {
        onChange({text: '', sound: await wavOf(f, 30), name: f.name});
      } else if (f.type.startsWith('text/')) {
        onChange({text: await f.text()});
      } else {
        ToastQueue.negative(sounds ? 'Pick a picture, a sound or a text file.' : 'Pick a picture or a text file.');
      }
    } catch {
      ToastQueue.negative(`${f.name} couldn’t be opened. Try a JPEG, PNG, MP3 or WAV file.`);
    }
  }
  return (
    <div className="fu-thing" role="group" aria-labelledby={id} onDragOver={e => e.preventDefault()} onDrop={e => {
      e.preventDefault();
      void take(e.dataTransfer.files[0]);
    }} onPaste={e => {
      let f = [...e.clipboardData.files][0];
      if (f) {
        e.preventDefault();
        void take(f);
      }
    }}>
      <span id={id} className="fu-sr-only">{label}</span>
      {value.image ? <img src={value.image} alt={value.name || 'The picture'} /> : value.sound ? <audio controls src={value.sound} aria-label={value.name || 'The sound'} /> : <TextArea label={label} value={value.text} onChange={text => onChange({text})} />}
      <div className="fu-makerow">
        <Btn onPress={() => pick.current?.click()}>{sounds ? 'Use a picture or a sound' : 'Use a picture'}</Btn>
        {(value.image || value.sound) && <Btn onPress={() => onChange(EMPTY)}>Write a text instead</Btn>}
        {value.sound && <span className="fu-makenote">Up to the first 30 seconds are read.</span>}
      </div>
      <input ref={pick} type="file" hidden accept={sounds ? 'image/*,audio/*,video/*,text/*' : 'image/*,text/*'} aria-label={`A file for: ${label}`} onChange={e => {
        void take(e.target.files?.[0]);
        e.target.value = '';
      }} />
    </div>
  );
}

/** Asks `path` again a moment after `body` changes, the last answer kept meanwhile; null: nothing to ask. */
export function useAnswer<T>(path: string, body: unknown): {data: T | null; error: string; busy: boolean} {
  let key = body == null ? '' : JSON.stringify(body);
  let [state, set] = useState<{data: T | null; error: string; busy: boolean}>({data: null, error: '', busy: false});
  useEffect(() => {
    if (!key) {
      set({data: null, error: '', busy: false});
      return;
    }
    let end = new AbortController();
    set(s => ({...s, busy: true}));
    let t = setTimeout(async () => {
      try {
        let data = await api<T>(path, {method: 'POST', body: JSON.parse(key), signal: end.signal});
        end.signal.aborted || set({data, error: '', busy: false});
      } catch (e: any) {
        end.signal.aborted || set({data: null, error: e?.message || String(e), busy: false});
      }
    }, 500);
    return () => {
      clearTimeout(t);
      end.abort();
    };
  }, [path, key]);
  return state;
}

export function Status({busy, error, first, children}: {busy: boolean; error: string; first: boolean; children?: ReactNode}) {
  return (
    <>
      {error && <p className="fu-makenote" data-bad role="alert">{error}</p>}
      <p className="fu-makenote" role="status">{busy ? (first ? 'Reading it. The first time, the model downloads' : 'Reading it again') : children}</p>
    </>
  );
}

export const percent = (n: number) => `${Math.round(n * 100)}%`;
export function Bar({name, value, on}: {name: string; value: number; on?: boolean}) {
  return <li data-on={on || undefined}><span>{name}</span><span className="fu-livebar" aria-hidden><i style={{width: percent(value)}} /></span><b>{percent(value)}</b></li>;
}
