// Make › Voice studio: a script as lines, each with its own voice, pace and pause, heard one at a time or all
// together before it's made into a recording. What you're working on is kept in this browser until you clear it.
import {useEffect, useRef, useState} from 'react';
import {NumberField} from '@react-spectrum/s2/NumberField';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {TextArea} from '@react-spectrum/s2/TextArea';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {language} from '../format';
import {Act} from '../place/parts';

export interface Line {id: number; text: string; voice: string; pace: number; pause: number}
interface Voice {id: string; name: string; language: string}
const KEPT = 'fusion.studio';
let last = Date.now();
const line = (voice: string, text = ''): Line => ({id: ++last, text, voice, pace: 1, pause: 0.35});
export const linesAsk = (l: Line[]) => l.filter(x => x.text.trim()).map(({text, voice, pace, pause}) => ({text: text.trim(), voice, pace, pause}));

/** Lines from what was made before, or kept here. */
export const linesFrom = (v: any): Line[] => (Array.isArray(v) ? v : []).map(x => ({...line(String(x.voice || 'af_heart'), String(x.text || '')), pace: Number(x.pace) || 1, pause: x.pause == null ? 0.35 : Number(x.pause)}));
export function keptLines(): Line[] {
  try {
    let l = linesFrom(JSON.parse(localStorage.getItem(KEPT) || '[]'));
    return l.length ? l : [line('af_heart')];
  } catch {
    return [line('af_heart')];
  }
}

/** A script pasted whole: a line a paragraph, each name its own voice (`Sam: Hello`). */
export function split(text: string, voices: string[]): Line[] {
  let paras = text.split(/\n+/).map(p => p.trim()).filter(Boolean);
  let named = paras.map(p => p.match(/^\**([A-ZÀ-Þ][^\n:]{0,23}?)\**:\**\s*(.+)$/s));
  let script = named.filter(Boolean).length * 2 >= paras.length;
  let names: string[] = [];
  return paras.map((p, i) => {
    let m = script ? named[i] : null;
    if (m && !names.includes(m[1])) {
      names.push(m[1]);
    }
    return line(voices[Math.max(0, names.indexOf(m?.[1] || names[names.length - 1])) % voices.length], m ? m[2] : p);
  });
}

const heard = new Map<string, Blob>();
async function sound(l: Line, signal: AbortSignal): Promise<Blob> {
  let k = JSON.stringify([l.text, l.voice, l.pace]);
  let b = heard.get(k);
  if (!b) {
    let r = await fetch('/api/voice/speak', {
      method: 'POST', credentials: 'same-origin', signal, headers: {'X-Fusion': '1', 'Content-Type': 'application/json'},
      body: JSON.stringify({text: l.text, voice: l.voice, rate: l.pace, engine: 'kokoro'})
    });
    if (!r.ok) {
      throw new Error((await r.json().catch(() => null))?.error || 'That couldn’t be read aloud.');
    }
    b = await r.blob();
    if (heard.size > 60) {
      heard.clear();
    }
    heard.set(k, b);
  }
  return b;
}

export function StudioForm({lines, set, voices}: {lines: Line[]; set: (l: Line[]) => void; voices: Voice[]}) {
  let [now, setNow] = useState<number | null>(null);
  let stop = useRef<(() => void) | null>(null);
  useEffect(() => {
    try {
      localStorage.setItem(KEPT, JSON.stringify(linesAsk(lines)));
    } catch {
      // (a full or closed store: the lines stay on the page)
    }
  }, [lines]);
  useEffect(() => () => stop.current?.(), []);
  let play = async (which: Line[]) => {
    stop.current?.();
    let ended = new AbortController();
    let audio = new Audio();
    let timer: ReturnType<typeof setTimeout>;
    let wake = () => {};
    stop.current = () => {
      ended.abort();
      audio.pause();
      clearTimeout(timer);
      wake();
      setNow(null);
    };
    try {
      for (let l of which.filter(x => x.text.trim())) {
        setNow(l.id);
        let url = URL.createObjectURL(await sound(l, ended.signal));
        try {
          await new Promise<void>((ok, no) => {
            wake = ok;
            audio.onended = () => {
              timer = setTimeout(ok, which.length > 1 ? l.pause * 1000 : 0);
            };
            audio.onerror = () => no(new Error('This browser couldn’t play it.'));
            audio.src = url;
            audio.play().catch(no);
          });
        } finally {
          URL.revokeObjectURL(url);
        }
        if (ended.signal.aborted) {
          return;
        }
      }
      setNow(null);
    } catch (e: any) {
      if (!ended.signal.aborted) {
        setNow(null);
        ToastQueue.negative(e.message);
      }
    }
  };
  let change = (id: number, v: Partial<Line>) => set(lines.map(l => (l.id === id ? {...l, ...v} : l)));
  let after = (i: number, more: Line[]) => set([...lines.slice(0, i + 1), ...more, ...lines.slice(i + 1)]);
  let busy = now != null;
  return (
    <>
      <p className="fu-makenote">Each line has its own voice. Listen to one, change it, and listen again. The first time, a voice is downloaded. Paste a whole script into a line and split it: names such as Sam: get a voice each.</p>
      <ol className="fu-makelines" aria-label="Lines">
        {lines.map((l, i) => (
          <li key={l.id} data-now={now === l.id || undefined}>
            <TextArea label={`Line ${i + 1}`} value={l.text} onChange={text => change(l.id, {text})} />
            <div className="fu-makerow">
              <Picker label="Voice" value={l.voice} onChange={k => change(l.id, {voice: String(k)})}>
                {voices.map(v => <PickerItem key={v.id} id={v.id} textValue={v.name}>{v.language === 'mul' ? v.name : `${v.name}, ${language(v.language)}`}</PickerItem>)}
              </Picker>
              <NumberField label="Pace" value={l.pace} minValue={0.5} maxValue={2} step={0.05} onChange={pace => change(l.id, {pace})} />
              <NumberField label="Pause after (seconds)" value={l.pause} minValue={0} maxValue={30} step={0.05} onChange={pause => change(l.id, {pause})} />
            </div>
            <div className="fu-makerow">
              {now === l.id ? <Act onPress={() => stop.current?.()}>Stop</Act> : <Act icon="play" disabled={!l.text.trim()} onPress={() => play([l])}>Listen</Act>}
              {/\n/.test(l.text.trim()) && <Act onPress={() => set([...lines.slice(0, i), ...split(l.text, [l.voice, l.voice === 'am_michael' ? 'af_heart' : 'am_michael', 'bf_emma', 'bm_george']), ...lines.slice(i + 1)])}>Split into lines</Act>}
              <Act onPress={() => after(i, [line(l.voice)])}>Add a line after</Act>
              <Act disabled={i === 0} onPress={() => {
                let next = [...lines];
                next.splice(i - 1, 0, ...next.splice(i, 1));
                set(next);
              }}>Move up</Act>
              {lines.length > 1 && <Act icon="close" onPress={() => set(lines.filter(x => x.id !== l.id))}>Take out</Act>}
            </div>
          </li>
        ))}
      </ol>
      <div className="fu-makerow">
        {busy ? <Act onPress={() => stop.current?.()}>Stop</Act> : <Act icon="play" disabled={!linesAsk(lines).length} onPress={() => play(lines)}>Listen to all of it</Act>}
        <Act onPress={() => set([line(lines[0]?.voice || 'af_heart')])}>Start again</Act>
      </div>
    </>
  );
}
