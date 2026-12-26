// Voice chat (ADR-131): the microphone, what's said sent to Fusion's whisper.cpp, and replies spoken by the
// system's voices through Fusion (macOS) or by the browser's own. Shared by Ask and the assistant dock: mount
// <VoiceControls> by the composer and call speakReply(text) when an answer is done.
import {useSyncExternalStore} from 'react';
import {get, put, ApiError} from '../api';

export type VoiceMode = 'push-to-talk' | 'hands-free';

export interface VoiceSettings {
  voice: string;
  rate: number;
  mode: VoiceMode;
  speak_replies: boolean;
  language: string;
  engine: 'fusion' | 'browser' | 'kokoro';
}

export interface VoiceState {
  settings: VoiceSettings;
  system_voice: boolean;
  hearing: boolean;
  hearing_problem: string;
  hearing_model: string;
}

export interface SystemVoice {
  id: string;
  name: string;
  language: string;
  quality: 'default' | 'enhanced' | 'premium';
}

export const DEFAULT_SETTINGS: VoiceSettings = {voice: '', rate: 1, mode: 'push-to-talk', speak_replies: true, language: '', engine: 'fusion'};

// ---- settings, shared by every voice control on the page ----

let state: VoiceState | null = null;
let loading: Promise<VoiceState> | null = null;
const listeners = new Set<() => void>();
const changed = () => listeners.forEach(l => l());

export function loadVoice(force = false): Promise<VoiceState> {
  if (state && !force) {
    return Promise.resolve(state);
  }
  if (!loading || force) {
    loading = get<VoiceState>('/api/voice').then(v => {
      state = v;
      changed();
      return v;
    }).finally(() => {
      loading = null;
    });
  }
  return loading;
}

export async function saveVoice(change: Partial<VoiceSettings>): Promise<VoiceState> {
  state = await put<VoiceState>('/api/voice/settings', change);
  changed();
  return state;
}

export function useVoiceState(): VoiceState | null {
  return useSyncExternalStore(subscribe, () => state);
}

function subscribe(l: () => void) {
  listeners.add(l);
  return () => listeners.delete(l);
}

// ---- speaking ----

type Speaking = {on: boolean};
let speaking: Speaking = {on: false};
const speakListeners = new Set<() => void>();
const setSpeaking = (on: boolean) => {
  if (speaking.on !== on) {
    speaking = {on};
    speakListeners.forEach(l => l());
  }
};

/** Whether a reply is being spoken now. */
export function useSpeaking(): boolean {
  return useSyncExternalStore(l => {
    speakListeners.add(l);
    return () => speakListeners.delete(l);
  }, () => speaking.on);
}

let turn = 0;           // each reply a new turn: stopping ends every chunk of the one before
let audio: HTMLAudioElement | null = null;
let audioUrl = '';

/** An answer in sentences of up to ~300 characters, so the first is heard while the rest are made. */
export function chunks(text: string): string[] {
  let sentences = text.replace(/\s+/g, ' ').trim().match(/[^.!?。！？]+[.!?。！？]*["”’)]*\s*/g) || [];
  let out: string[] = [];
  let cur = '';
  for (let s of sentences) {
    if (cur && (cur.length + s.length > 300 || out.length === 0 && cur.length > 80)) {
      out.push(cur.trim());
      cur = '';
    }
    cur += s;
  }
  if (cur.trim()) {
    out.push(cur.trim());
  }
  return out;
}

/** Markdown to what's worth saying (the server does the same; this one is for the browser's voices). */
export function speakableText(md: string): string {
  return md
    .replace(/```[\s\S]*?```/g, ' ')
    .replace(/!\[([^\]]*)\]\([^)]*\)/g, '$1')
    .replace(/\[([^\]]+)\]\([^)]*\)/g, '$1')
    .replace(/\[(#|x\d)[^\]]*\]/g, '')
    .replace(/\[[\d,\s-]+\]/g, '')
    .replace(/https?:\/\/\S+/g, '')
    .replace(/^[ \t]*(#{1,6}|>|[-*+]|\d{1,3}[.)])[ \t]+/gm, '')
    .replace(/[*_`~|]+/g, ' ')
    .replace(/\s+/g, ' ')
    .trim();
}

/** Stop whatever is being said (a reply, a test). */
export function stopSpeaking() {
  turn++;
  if (audio) {
    audio.pause();
    audio.src = '';
    audio = null;
  }
  if (audioUrl) {
    URL.revokeObjectURL(audioUrl);
    audioUrl = '';
  }
  if (typeof speechSynthesis !== 'undefined') {
    speechSynthesis.cancel();
  }
  setSpeaking(false);
}

async function fusionAudio(text: string, s: VoiceSettings, signal?: AbortSignal): Promise<Blob> {
  let res = await fetch('/api/voice/speak', {
    method: 'POST',
    headers: {'X-Fusion': '1', 'X-Pytts': '1', 'Content-Type': 'application/json'},
    body: JSON.stringify({text, voice: s.voice, engine: s.engine, rate: s.rate, markdown: false}),
    credentials: 'same-origin',
    signal
  });
  if (!res.ok) {
    let data = await res.json().catch(() => null);
    throw new ApiError(data?.error || res.statusText, res.status, data);
  }
  return res.blob();
}

function playBlob(blob: Blob, mine: number): Promise<void> {
  return new Promise((resolve, reject) => {
    if (mine !== turn) {
      resolve();
      return;
    }
    audioUrl = URL.createObjectURL(blob);
    let a = new Audio(audioUrl);
    audio = a;
    a.onended = () => resolve();
    a.onerror = () => reject(new Error('The reply couldn’t be played.'));
    a.play().catch(reject);
  });
}

function browserSay(text: string, s: VoiceSettings, mine: number): Promise<void> {
  return new Promise(resolve => {
    if (typeof speechSynthesis === 'undefined' || mine !== turn) {
      resolve();
      return;
    }
    let u = new SpeechSynthesisUtterance(text);
    let v = speechSynthesis.getVoices().find(x => x.voiceURI === s.voice || x.name === s.voice);
    if (v) {
      u.voice = v;
    }
    u.rate = s.rate;
    u.onend = () => resolve();
    u.onerror = () => resolve();
    speechSynthesis.speak(u);
  });
}

/**
 * Say a reply aloud: the system's voices through Fusion when it can (made a few sentences at a time, the next
 * while one plays), else the browser's. Anything already being said stops first. Resolves when it's done or
 * stopped.
 */
export async function speakReply(markdown: string): Promise<void> {
  stopSpeaking();
  let v = state || await loadVoice().catch(() => null);
  let s = v?.settings || DEFAULT_SETTINGS;
  let parts = chunks(speakableText(markdown));
  if (!parts.length) {
    return;
  }
  let mine = ++turn;
  setSpeaking(true);
  let viaFusion = s.engine === 'kokoro' || (s.engine === 'fusion' && !!v?.system_voice);
  try {
    if (viaFusion) {
      let next: Promise<Blob> | null = fusionAudio(parts[0], s);
      for (let i = 0; i < parts.length && mine === turn; i++) {
        let blob: Blob;
        try {
          blob = await next!;
        } catch (e) {
          // Fusion can't speak here after all: the browser says the rest
          for (let p of parts.slice(i)) {
            await browserSay(p, s, mine);
          }
          return;
        }
        next = i + 1 < parts.length ? fusionAudio(parts[i + 1], s) : null;
        next?.catch(() => {});
        await playBlob(blob, mine);
      }
    } else {
      for (let p of parts) {
        await browserSay(p, s, mine);
      }
    }
  } finally {
    if (mine === turn) {
      setSpeaking(false);
    }
  }
}

// ---- hearing ----

/** 16 kHz mono 16-bit WAV from float samples at `rate`. */
export function wav16k(samples: Float32Array, rate: number): Blob {
  let ratio = rate / 16000;
  let n = Math.max(0, Math.floor(samples.length / ratio));
  let out = new DataView(new ArrayBuffer(44 + n * 2));
  let str = (o: number, t: string) => [...t].forEach((c, i) => out.setUint8(o + i, c.charCodeAt(0)));
  str(0, 'RIFF');
  out.setUint32(4, 36 + n * 2, true);
  str(8, 'WAVEfmt ');
  out.setUint32(16, 16, true);
  out.setUint16(20, 1, true);
  out.setUint16(22, 1, true);
  out.setUint32(24, 16000, true);
  out.setUint32(28, 32000, true);
  out.setUint16(32, 2, true);
  out.setUint16(34, 16, true);
  str(36, 'data');
  out.setUint32(40, n * 2, true);
  for (let i = 0; i < n; i++) {
    // the average of the samples this one stands for (a simple low-pass before dropping the rate)
    let a = Math.floor(i * ratio);
    let b = Math.max(a + 1, Math.floor((i + 1) * ratio));
    let sum = 0;
    for (let j = a; j < b && j < samples.length; j++) {
      sum += samples[j];
    }
    let v = Math.max(-1, Math.min(1, sum / (b - a)));
    out.setInt16(44 + i * 2, Math.round(v * 32767), true);
  }
  return new Blob([out.buffer], {type: 'audio/wav'});
}

export interface Heard {
  text: string;
  language: string;
  seconds: number;
  ms: number;
}

/** What was said, heard by Fusion's whisper.cpp. */
export async function transcribe(blob: Blob, language = ''): Promise<Heard> {
  let res = await fetch(`/api/voice/transcribe${language ? `?language=${encodeURIComponent(language)}` : ''}`, {
    method: 'POST',
    headers: {'X-Fusion': '1', 'X-Pytts': '1', 'Content-Type': 'audio/wav'},
    body: blob,
    credentials: 'same-origin'
  });
  let data = await res.json().catch(() => null);
  if (!res.ok) {
    throw new ApiError(data?.error || res.statusText, res.status, data);
  }
  return data as Heard;
}

let warmed = false;
/** Load the speech model ahead of the first thing said (once a page). */
export function warmUp() {
  if (!warmed) {
    warmed = true;
    fetch('/api/voice/warm', {method: 'POST', headers: {'X-Fusion': '1', 'X-Pytts': '1'}, credentials: 'same-origin'}).catch(() => {
      warmed = false;
    });
  }
}

/**
 * The microphone, open while voice is on: its level on every frame, and the samples kept while `collect` is
 * true (plus the 300 ms before, so the first word isn't clipped).
 */
export class Mic {
  ctx: AudioContext | null = null;
  stream: MediaStream | null = null;
  node: ScriptProcessorNode | null = null;
  rate = 48000;
  collect = false;
  chunks: Float32Array[] = [];
  pre: Float32Array[] = [];
  onFrame: (rms: number) => void = () => {};

  async open() {
    if (this.ctx) {
      return;
    }
    if (!navigator.mediaDevices?.getUserMedia) {
      throw new Error('This browser can’t use a microphone here. Open Fusion at localhost or over HTTPS.');
    }
    this.stream = await navigator.mediaDevices.getUserMedia({audio: {echoCancellation: true, noiseSuppression: true, autoGainControl: true, channelCount: 1}});
    let Ctx = window.AudioContext || (window as any).webkitAudioContext;
    this.ctx = new Ctx();
    this.rate = this.ctx.sampleRate;
    let src = this.ctx.createMediaStreamSource(this.stream);
    this.node = this.ctx.createScriptProcessor(2048, 1, 1);
    let preFrames = Math.ceil((0.3 * this.rate) / 2048);
    this.node.onaudioprocess = e => {
      let x = new Float32Array(e.inputBuffer.getChannelData(0));
      let sum = 0;
      for (let i = 0; i < x.length; i++) {
        sum += x[i] * x[i];
      }
      if (this.collect) {
        this.chunks.push(x);
      } else {
        this.pre.push(x);
        if (this.pre.length > preFrames) {
          this.pre.shift();
        }
      }
      this.onFrame(Math.sqrt(sum / x.length));
    };
    src.connect(this.node);
    // a ScriptProcessor only runs when it goes somewhere: a silent gain
    let mute = this.ctx.createGain();
    mute.gain.value = 0;
    this.node.connect(mute);
    mute.connect(this.ctx.destination);
  }

  begin() {
    this.chunks = [...this.pre];
    this.pre = [];
    this.collect = true;
  }

  /** What was kept since begin(), as 16 kHz WAV, and its length in seconds. */
  end(): {blob: Blob; seconds: number} {
    this.collect = false;
    let n = this.chunks.reduce((a, c) => a + c.length, 0);
    let all = new Float32Array(n);
    let at = 0;
    for (let c of this.chunks) {
      all.set(c, at);
      at += c.length;
    }
    this.chunks = [];
    return {blob: wav16k(all, this.rate), seconds: n / this.rate};
  }

  close() {
    this.collect = false;
    this.node?.disconnect();
    this.stream?.getTracks().forEach(t => t.stop());
    this.ctx?.close().catch(() => {});
    this.ctx = null;
    this.stream = null;
    this.node = null;
    this.chunks = [];
    this.pre = [];
  }
}
